//! mdm — Media Download Manager CLI + local daemon.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use mdm_core::{JobKind, JobState};
use reqwest::Method;
use serde_json::json;

#[derive(Parser)]
#[command(name = "mdm", version, about = "Media Download Manager: CLI and local daemon")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum KindArg {
    Video,
    Audio,
    Direct,
    Torrent,
    Magnet,
}

impl KindArg {
    fn to_kind(self) -> JobKind {
        match self {
            KindArg::Video => JobKind::Video,
            KindArg::Audio => JobKind::Audio,
            KindArg::Direct => JobKind::Direct,
            KindArg::Torrent => JobKind::Torrent,
            KindArg::Magnet => JobKind::Magnet,
        }
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Ensure yt-dlp / aria2c / ffmpeg exist (installs missing ones, no root).
    Setup {
        #[arg(long, help = "reinstall/update even when present")]
        force: bool,
        #[arg(long, help = "restrict to one engine (yt-dlp|aria2c|ffmpeg)")]
        only: Option<String>,
    },
    /// Check for and install updates to yt-dlp / aria2c / ffmpeg.
    Update {
        #[arg(long, help = "restrict to one engine (yt-dlp|aria2c|ffmpeg)")]
        only: Option<String>,
    },
    /// Queue URL(s). Starts the daemon if it is not running.
    Add {
        urls: Vec<String>,
        #[arg(short = 'f', long, help = "yt-dlp format selector (default: best)")]
        format: Option<String>,
        #[arg(short = 'k', long, help = "override auto-detection")]
        kind: Option<KindArg>,
        #[arg(short = 'o', long = "out", help = "override output dir")]
        out: Option<PathBuf>,
        #[arg(long, help = "download again what is already there")]
        again: bool,
    },
    /// List jobs (live with --watch).
    Ls {
        #[arg(long)]
        watch: bool,
    },
    /// Pause a job by (prefix of) id.
    Pause { id: String },
    /// Resume a job by (prefix of) id.
    Resume { id: String },
    /// Put a waiting job, by (prefix of) id, at the front of the queue.
    Next { id: String },
    /// Remove a job (files stay on disk).
    Rm { id: String },
    /// Stream live queue updates (Ctrl-C to stop).
    Watch,
    /// Foreground daemon: queue engine + local REST/WS API.
    Daemon,
    /// Engine + server health report.
    Doctor,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    dispatch(cli.cmd).await
}

async fn dispatch(cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Daemon => run_daemon().await,
        Cmd::Setup { force, only } => run_setup(force, only).await,
        Cmd::Update { only } => run_setup(true, only.or_else(|| Some("yt-dlp".to_string()))).await,
        Cmd::Add { urls, format, kind, out, again } => {
            if urls.is_empty() {
                bail!("add: give at least one URL");
            }
            let api = Api::connect().await?;
            // The daemon has another working directory.
            let out = out.map(std::path::absolute).transpose().context("output dir")?;
            for url in urls {
                let url = local_torrent(&url).unwrap_or(url);
                let body = json!({
                    "url": url,
                    "kind": kind.map(|k| k.to_kind().as_str()),
                    "format": format,
                    "output_dir": out,
                    "check_duplicate": !again,
                });
                let answer: serde_json::Value =
                    api.call(Method::POST, "api/jobs", Some(&body)).await.with_context(|| format!("add {url}"))?;
                let known = answer.get("duplicate").is_some();
                let job = if known { answer["duplicate"].clone() } else { answer };
                let job: mdm_core::Job = serde_json::from_value(job).context("unexpected answer from the mDm daemon")?;
                if known {
                    let place = job.output_path.as_ref().map(|p| format!(": {}", p.display())).unwrap_or_default();
                    println!("skipped {}  is already there ({}{place}); use --again for another copy", short(&job.id), job.state.as_str());
                } else {
                    println!("queued {}  {}", short(&job.id), job.url);
                }
            }
            println!("watch: mdm ls --watch");
            Ok(())
        }
        Cmd::Ls { watch: false } => {
            print_table(&Api::connect().await?.jobs().await?);
            Ok(())
        }
        Cmd::Ls { watch: true } | Cmd::Watch => watch().await,
        Cmd::Pause { id } => job_action("pause", &id).await,
        Cmd::Resume { id } => job_action("resume", &id).await,
        Cmd::Next { id } => job_action("next", &id).await,
        Cmd::Rm { id } => job_action("remove", &id).await,
        Cmd::Doctor => doctor().await,
    }
}

async fn job_action(action: &str, prefix: &str) -> Result<()> {
    let api = Api::connect().await?;
    let id = resolve_prefix(&api.jobs().await?, prefix)?;
    let (method, path, done) = match action {
        "remove" => (Method::DELETE, format!("api/jobs/{id}"), "removed"),
        "pause" => (Method::POST, format!("api/jobs/{id}/pause"), "paused"),
        "next" => (Method::POST, format!("api/jobs/{id}/move"), "next:"),
        _ => (Method::POST, format!("api/jobs/{id}/resume"), "resumed"),
    };
    let body = (action == "next").then(|| json!({ "first": true }));
    api.call::<serde_json::Value>(method, &path, body.as_ref()).await?;
    println!("{done} {}{}", short(&id), if action == "remove" { " (files on disk untouched)" } else { "" });
    Ok(())
}

// --- API client --------------------------------------------------------------

struct Api {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl Api {
    /// Connect to the running daemon, starting one when nothing answers.
    async fn connect() -> Result<Api> {
        let cfg = mdm_core::load_config()?;
        let addr = cfg.client_addr();
        let http = mdm_server::local_client(Duration::from_secs(30));
        if !mdm_server::is_mdm(&http, &addr).await {
            if tokio::net::TcpStream::connect(&addr).await.is_ok() {
                bail!("{addr} is used by another program (or an outdated mDm); change api_addr in {}",
                    mdm_core::config_path().display());
            }
            spawn_detached_daemon()?;
            let mut tries = 0;
            while !mdm_server::is_mdm(&http, &addr).await {
                tries += 1;
                if tries > 60 {
                    bail!("daemon did not start; run `mdm daemon` for details");
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        }
        let token = mdm_core::load_or_create_token(&mdm_core::token_path())?;
        Ok(Api { base: format!("http://{addr}"), token, http })
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<T> {
        let mut req =
            self.http.request(method, format!("{}/{path}", self.base)).bearer_auth(&self.token);
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = req.send().await.context("request to the mDm daemon")?;
        let status = resp.status();
        let text = resp.text().await?;
        // A conflict is a duplicate, and says which one.
        if !status.is_success() && status != reqwest::StatusCode::CONFLICT {
            bail!("{text} ({status})");
        }
        serde_json::from_str(&text).context("unexpected answer from the mDm daemon")
    }

    async fn jobs(&self) -> Result<Vec<mdm_core::Job>> {
        self.call(Method::GET, "api/jobs", None).await
    }
}

async fn watch() -> Result<()> {
    let api = Api::connect().await?;
    loop {
        let jobs = api.jobs().await?;
        print!("\x1b[2J\x1b[H");
        print_table(&jobs);
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// Absolute path when `arg` names a .torrent file on disk.
fn local_torrent(arg: &str) -> Option<String> {
    let path = std::path::Path::new(arg);
    let is_torrent = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent"));
    if !is_torrent || !path.is_file() {
        return None;
    }
    std::path::absolute(path).ok().map(|p| p.display().to_string())
}

fn resolve_prefix(jobs: &[mdm_core::Job], prefix: &str) -> Result<String> {
    if prefix.is_empty() {
        bail!("give (the start of) a job id");
    }
    let matches: Vec<&mdm_core::Job> = jobs.iter().filter(|j| j.id.starts_with(prefix)).collect();
    match matches.as_slice() {
        [] => bail!("no job matches prefix {prefix}"),
        [job] => Ok(job.id.clone()),
        many => bail!("prefix {prefix} matches {} jobs; be more specific", many.len()),
    }
}

fn spawn_detached_daemon() -> Result<()> {
    let exe = std::env::current_exe().context("locate mdm binary")?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("daemon").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        keep_std_handles();
    }
    cmd.spawn().context("spawn daemon")?;
    Ok(())
}

async fn run_setup(force: bool, only: Option<String>) -> Result<()> {
    let cfg = mdm_core::load_config()?;
    let installer = mdm_bins::Installer::new(&cfg);
    let targets: Vec<&str> = match only.as_deref() {
        Some(o) => vec![match o {
            "aria2" | "aria2c" => "aria2c",
            "ffmpeg" => "ffmpeg",
            "ytdlp" | "yt-dlp" => "yt-dlp",
            other => bail!("unknown engine {other}; use yt-dlp|aria2c|ffmpeg"),
        }],
        None => vec!["yt-dlp", "aria2c", "ffmpeg"],
    };
    let mut failed = false;
    for name in targets {
        if !force && mdm_core::bin_path(name, &cfg).is_ok() {
            continue;
        }
        let st = installer.install_with_cfg(name, &cfg).await;
        match st.action {
            mdm_bins::BinAction::Installed { path, version } => {
                println!("installed {name} {version} -> {path}  [sha256 ok]");
            }
            mdm_bins::BinAction::AlreadyOk { path, version } => {
                println!("{name} {version} is already up to date -> {path}");
            }
            mdm_bins::BinAction::Failed { error } => {
                failed = true;
                println!("FAILED {name}: {error}");
            }
            other => println!("{name}: {other:?}"),
        }
    }
    println!("state after setup:");
    for st in installer.status_all(&cfg).await {
        match st.action {
            mdm_bins::BinAction::AlreadyOk { version, path } => {
                println!("  {:<8} OK   {ver}\n          -> {path}", st.name, ver = version);
            }
            mdm_bins::BinAction::Skipped { reason } => {
                println!("  {:<8} MISSING ({reason})", st.name);
            }
            other => println!("  {:<8} {:?}", st.name, other),
        }
    }
    if failed {
        bail!("not everything could be installed");
    }
    Ok(())
}

async fn run_daemon() -> Result<()> {
    let cfg = mdm_core::load_config()?;
    let data_dir = mdm_core::ensure_dir(&mdm_core::data_dir())?;

    // File logging; console stays free for the user's terminal.
    let log_path = data_dir.join("mdm.log");
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("info".parse().unwrap()),
        )
        .with_writer(std::sync::Mutex::new(log_file))
        .with_ansi(false)
        .init();

    println!("mdm daemon -> config {}, log {}", mdm_core::config_path().display(), log_path.display());

    let listener = match mdm_server::bind(&cfg.api_addr).await {
        Ok(l) => l,
        Err(e) => bail!("cannot listen on {}: {e} (is mDm already running?)", cfg.api_addr),
    };
    let queue = mdm_server::build_queue(cfg).context("build queue")?;

    let shutdown = tokio_util::sync::CancellationToken::new();
    let on_signal = shutdown.clone();
    tokio::spawn(async move {
        let ctrl_c = tokio::signal::ctrl_c();
        #[cfg(unix)]
        {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("sigterm handler");
            tokio::select! { _ = ctrl_c => {}, _ = term.recv() => {} }
        }
        #[cfg(not(unix))]
        let _ = ctrl_c.await;
        on_signal.cancel();
    });
    // Missing engines are installed in the background; jobs wait for them.
    mdm_server::serve(queue, listener, None, shutdown).await?;
    Ok(())
}

fn human_bytes(b: Option<i64>) -> String {
    match b {
        None => "-".into(),
        Some(n) if n <= 0 => "-".into(),
        Some(n) => {
            let units = ["B", "KiB", "MiB", "GiB", "TiB"];
            let mut v = n as f64;
            let mut idx = 0;
            while v >= 1024.0 && idx < units.len() - 1 {
                v /= 1024.0;
                idx += 1;
            }
            if idx == 0 {
                format!("{v:.0}{u}", u = units[idx])
            } else {
                format!("{v:.1}{u}", u = units[idx])
            }
        }
    }
}

fn eta_text(eta: Option<i64>) -> String {
    match eta {
        None => "-".into(),
        Some(s) if s <= 0 => "-".into(),
        Some(s) => {
            let h = s / 3600;
            let m = (s % 3600) / 60;
            let sec = s % 60;
            if h > 0 {
                format!("{h}:{m:02}:{sec:02}")
            } else {
                format!("{m}:{sec:02}")
            }
        }
    }
}

fn print_table(jobs: &[mdm_core::Job]) {
    println!(
        "{:<9} {:<7} {:<8} {:>6} {:>9} {:>10} {:>6}  NAME",
        "ID", "KIND", "STATE", "PCT", "SIZE", "SPEED", "ETA"
    );
    for j in jobs {
        let name = j
            .title
            .clone()
            .or_else(|| Some(j.url.clone()))
            .unwrap_or_default();
        let name: String = name
            .chars()
            .take(52)
            .collect::<String>()
            .replace('\n', " ");
        println!(
            "{:<9} {:<7} {:<8} {:>6} {:>9} {:>10} {:>6}  {}",
            short(&j.id),
            j.kind.as_str(),
            j.state.as_str(),
            format!("{:.0}%", j.progress),
            human_bytes(j.total_bytes),
            if j.state == JobState::Running {
                format!("{}/s", human_bytes(j.speed_bps))
            } else {
                "-".into()
            },
            eta_text(j.eta_sec),
            name
        );
    }
    println!(
        "count: {}",
        jobs.len()
    );
}

async fn doctor() -> Result<()> {
    let cfg = mdm_core::load_config()?;
    println!("config:    {}", mdm_core::config_path().display());
    println!("data dir:  {}", mdm_core::data_dir().display());
    println!("output:    {}", cfg.output_dir.display());
    println!("api addr:  {}", cfg.api_addr);

    for bin in ["yt-dlp", "aria2c", "ffmpeg"] {
        let found = mdm_core::bin_path(bin, &cfg);
        match found {
            Ok(p) => {
                let mut cmd = tokio::process::Command::new(&p);
                #[cfg(windows)]
                cmd.creation_flags(0x0800_0000);
                let ver = cmd
                    .arg("--version")
                    .output()
                    .await
                    .ok()
                    .map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").to_string())
                    .unwrap_or_default();
                println!(
                    "bin {bin:<7} OK   {}  ({ver})",
                    p.display()
                );
            }
            Err(e) => println!("bin {bin:<7} MISSING ({e})"),
        }
    }

    let http = mdm_server::local_client(Duration::from_secs(3));
    let daemon_up = mdm_server::is_mdm(&http, &cfg.client_addr()).await;
    println!(
        "daemon:    {}",
        if daemon_up { "running" } else { "not running (mdm add starts it)" }
    );
    Ok(())
}

/// Child processes inherit our stdout even when given another one. The daemon
/// would keep it open, and `mdm ls | more` or a script would wait forever.
#[cfg(windows)]
fn keep_std_handles() {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetHandleInformation(handle: RawHandle, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    let handles = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    for handle in handles {
        // SAFETY: only changes a flag; a missing or invalid handle makes it fail.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str) -> mdm_core::Job {
        let mut j = mdm_core::Job::new("https://a.example", JobKind::Direct, "/d".into(), "best".into());
        j.id = id.into();
        j
    }

    #[test]
    fn prefixes_must_be_unambiguous() {
        let jobs = [job("abc1"), job("abd2")];
        assert_eq!(resolve_prefix(&jobs, "abc").unwrap(), "abc1");
        assert!(resolve_prefix(&jobs, "ab").is_err());
        assert!(resolve_prefix(&jobs, "x").is_err());
        assert!(resolve_prefix(&jobs, "").is_err());
    }

    #[test]
    fn table_helpers() {
        assert_eq!(human_bytes(Some(1536)), "1.5KiB");
        assert_eq!(eta_text(Some(3723)), "1:02:03");
        assert_eq!(short("日本語"), "日本語");
    }

    #[test]
    fn torrent_arguments_become_absolute() {
        assert_eq!(local_torrent("https://a.example/x.torrent"), None);
        assert_eq!(local_torrent("missing.torrent"), None);
    }
}
