//! The one place that knows how to launch yt-dlp: shared by downloads,
//! metadata probes and playlist listings.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use mdm_core::{Config, Error, Result, bin_path, find_js_runtime};
use tokio::io::AsyncReadExt;

use crate::signal;

/// A yt-dlp command with everything but its arguments: hidden window, own
/// process group, and a PATH on which it finds aria2c, ffmpeg and node.
pub(crate) fn command(bin: &Path, cfg: &Config) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(bin);
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    if let Ok(path) = std::env::join_paths(search_path(bin, cfg)) {
        cmd.env("PATH", path);
    }
    // Whoever has set it already knows better.
    #[cfg(windows)]
    if std::env::var_os("CURL_CA_BUNDLE").is_none()
        && let Some(file) = crate::certs::file()
    {
        cmd.env("CURL_CA_BUNDLE", file);
    }
    cmd.env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

fn search_path(bin: &Path, cfg: &Config) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut add = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    if let Some(parent) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        add(parent.join("bin"));
        add(parent.join("resources").join("bin"));
        add(parent.to_path_buf());
    }
    let tools = [
        Some(bin.to_path_buf()),
        bin_path("aria2c", cfg).ok(),
        bin_path("ffmpeg", cfg).ok(),
        find_js_runtime(),
    ];
    for parent in tools.iter().flatten().filter_map(|p| p.parent()) {
        add(parent.to_path_buf());
    }
    add(mdm_core::data_dir().join("bin"));
    if let Some(path) = std::env::var_os("PATH") {
        std::env::split_paths(&path).for_each(add);
    }
    dirs
}

/// Options every invocation needs, whatever it does with the URL.
pub(crate) fn common_args(url: &str, cfg: &Config) -> Vec<String> {
    let mut args: Vec<String> =
        ["--no-config", "--no-warnings", "--encoding", "utf-8"].map(String::from).into();
    if cfg.ytdlp_no_check_certificates {
        args.push("--no-check-certificates".into());
    }
    // Trust what Windows trusts. yt-dlp's bundled list rejects valid chains on
    // some computers and knows no certificates installed by the user. The part
    // that imitates browsers ignores this; see certs.rs.
    if cfg!(windows) {
        args.extend(["--compat-options".into(), "no-certifi".into()]);
    }
    if url.contains("youtube.com") || url.contains("youtu.be") {
        args.push("--extractor-args".into());
        args.push("youtube:player_client=default,web,android".into());
    }
    if let Some(proxy) = cfg.proxy.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        args.extend(["--proxy".into(), proxy.to_string()]);
    }
    // JavaScript runtime for YouTube's n-challenge / signature solver.
    if let Some(js) = find_js_runtime() {
        let name = js.file_stem().and_then(|s| s.to_str()).unwrap_or("node");
        args.extend(["--js-runtimes".into(), format!("{name}:{}", js.display())]);
    }
    args
}

/// Run yt-dlp for its JSON description of `url`. The URL is validated and
/// passed after `--`, so it can never be read as an option. The whole process
/// tree is killed when `timeout` passes or the caller goes away.
pub async fn probe(url: &str, cfg: &Config, extra: &[&str], timeout: Duration) -> Result<serde_json::Value> {
    let url = mdm_core::normalize_url(url)?;
    let bin = bin_path("yt-dlp", cfg)?;
    let mut cmd = command(&bin, cfg);
    cmd.args(common_args(&url, cfg)).arg("--dump-single-json").args(extra).arg("--").arg(&url);

    let mut child = cmd.spawn().map_err(|e| Error::Engine(format!("spawn yt-dlp: {e}")))?;
    let mut guard = TreeGuard(child.id());
    let mut stdout = child.stdout.take().expect("stdout piped");
    let mut stderr = child.stderr.take().expect("stderr piped");
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let work = async {
        let (a, b, status) =
            tokio::join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err), child.wait());
        a?;
        b?;
        status
    };
    let status = tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| Error::Engine(format!("yt-dlp gave no answer within {} s", timeout.as_secs())))??;
    guard.0 = None;

    if !status.success() {
        let msg = String::from_utf8_lossy(&err);
        let msg = format!("yt-dlp failed: {}", crate::last_lines(&msg, 3));
        return Err(Error::Engine(crate::explain(msg, cfg)));
    }
    Ok(serde_json::from_slice(&out)?)
}

/// Kills the process tree unless disarmed. Covers timeouts as well as a
/// dropped future (HTTP client disconnected).
struct TreeGuard(Option<u32>);

impl Drop for TreeGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            signal::kill_tree(pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_certificates_are_used_and_checked() {
        let args = common_args("https://a.example/v", &Config::default());
        assert_eq!(args.iter().any(|a| a == "no-certifi"), cfg!(windows));
        assert!(!args.iter().any(|a| a == "--no-check-certificates"));
    }
}
