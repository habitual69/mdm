//! Download + verify engine binaries into mdm's bin dir (no root needed).

pub mod app_update;
mod pinned;
mod util;

use std::path::PathBuf;

use mdm_core::{bin_path, Config, Error, Result};
use serde::Serialize;
use tracing::{info, warn};

pub struct Installer {
    pub bin_dir: PathBuf,
    http: reqwest::Client,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "action")]
pub enum BinAction {
    AlreadyOk { version: String, path: String },
    Installed { version: String, path: String },
    Skipped { reason: String },
    Failed { error: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct BinStatus {
    pub name: &'static str,
    #[serde(flatten)]
    pub action: BinAction,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateCheckInfo {
    pub name: &'static str,
    pub channel: String,
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub path: Option<String>,
    pub error: Option<String>,
}

struct ReleaseAsset {
    tag: String,
    asset_url: String,
    sums_url: Option<String>,
}

enum InstallOutcome {
    AlreadyOk { path: PathBuf, version: String },
    Installed { path: PathBuf, version: String },
}

const ENGINES: [&str; 3] = ["yt-dlp", "aria2c", "ffmpeg"];

pub fn ytdlp_repo_for_channel(channel: &str) -> (&'static str, &'static str) {
    if channel.trim().eq_ignore_ascii_case("nightly") {
        ("nightly", "yt-dlp/yt-dlp-nightly-builds")
    } else {
        ("stable", "yt-dlp/yt-dlp")
    }
}

fn ytdlp_asset_name() -> &'static str {
    #[cfg(target_os = "windows")]
    { "yt-dlp.exe" }
    #[cfg(target_os = "macos")]
    { "yt-dlp_macos" }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    { "yt-dlp_linux" }
}

impl Installer {
    pub fn effective_bin_dir(cfg: &Config) -> PathBuf {
        if let Some(ref d) = cfg.bin_dir {
            return d.clone();
        }
        // If running in an installed application directory, prefer the application's bin dir if writable
        if let Ok(exe) = std::env::current_exe()
            && let Some(parent) = exe.parent() {
                let candidate = if parent.file_name().and_then(|n| n.to_str()) == Some("bin") {
                    parent.to_path_buf()
                } else {
                    parent.join("bin")
                };
                if mdm_core::is_dir_writable(&candidate) {
                    return candidate;
                }
            }
        mdm_core::data_dir().join("bin")
    }

    pub fn new(cfg: &Config) -> Installer {
        let bin_dir = Self::effective_bin_dir(cfg);
        let _ = std::fs::create_dir_all(&bin_dir);
        Installer {
            bin_dir,
            http: reqwest::Client::builder()
                .user_agent(concat!("mdm-installer/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(std::time::Duration::from_secs(15))
                // Per read, not in total: ffmpeg is large and lines are slow.
                .read_timeout(std::time::Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
        }
    }

    /// Ensure every engine binary exists (PATH or our bin dir); install the missing.
    pub async fn ensure_all(&self, cfg: &Config) -> Vec<BinStatus> {
        for name in ENGINES {
            if bin_path(name, cfg).is_ok() {
                continue;
            }
            let status = self.install_with_cfg(name, cfg).await;
            info!("setup {name}: {:?}", status.action);
            if let BinAction::Failed { error } = &status.action {
                warn!("setup {name} failed: {error}");
            }
        }
        self.status_all(cfg).await
    }

    /// Report on each binary without installing.
    pub async fn status_all(&self, cfg: &Config) -> Vec<BinStatus> {
        let mut out = Vec::new();
        for name in ENGINES {
            match bin_path(name, cfg) {
                Ok(p) => {
                    let version = util::run_version(&p).await;
                    out.push(BinStatus {
                        name,
                        action: BinAction::AlreadyOk {
                            version,
                            path: p.display().to_string(),
                        },
                    });
                }
                Err(_) => out.push(BinStatus {
                    name,
                    action: BinAction::Skipped { reason: "still missing".into() },
                }),
            }
        }
        out
    }

    /// Install or update one binary using settings from `cfg` (e.g. update channel).
    pub async fn install_with_cfg(&self, name: &str, cfg: &Config) -> BinStatus {
        // One at a time: startup, the updater and the settings page may ask
        // for the same binary at once.
        static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _installing = INSTALLING.lock().await;
        let res = match name {
            "yt-dlp" => self.install_ytdlp(cfg).await,
            "ffmpeg" => self.install_pinned(name, pinned::ffmpeg()).await,
            "aria2c" => self.install_pinned(name, pinned::aria2()).await,
            other => Err(Error::Engine(format!("unknown engine '{other}'"))),
        };
        let status_name = ENGINES.iter().find(|e| **e == name).copied().unwrap_or("?");
        match res {
            Ok(InstallOutcome::AlreadyOk { path, version }) => BinStatus {
                name: status_name,
                action: BinAction::AlreadyOk {
                    path: path.display().to_string(),
                    version,
                },
            },
            Ok(InstallOutcome::Installed { path, version }) => BinStatus {
                name: status_name,
                action: BinAction::Installed {
                    path: path.display().to_string(),
                    version,
                },
            },
            Err(e) => BinStatus {
                name: status_name,
                action: BinAction::Failed { error: e.to_string() },
            },
        }
    }

    /// Check whether a newer yt-dlp release is available without downloading it.
    pub async fn check_ytdlp_update(&self, cfg: &Config) -> UpdateCheckInfo {
        let (channel, repo) = ytdlp_repo_for_channel(&cfg.ytdlp_update_channel);
        let current_path = bin_path("yt-dlp", cfg).ok();
        let current_version = match current_path.as_ref() {
            Some(p) => {
                let v = util::run_version(p).await;
                if v.is_empty() { None } else { Some(v) }
            }
            None => None,
        };

        match self.fetch_ytdlp_release(repo, ytdlp_asset_name()).await {
            Ok(rel) => {
                let update_available = match current_version.as_deref() {
                    Some(cur) => cur.trim() != rel.tag.trim(),
                    None => true,
                };
                UpdateCheckInfo {
                    name: "yt-dlp",
                    channel: channel.to_string(),
                    current_version,
                    latest_version: Some(rel.tag),
                    update_available,
                    path: current_path.map(|p| p.display().to_string()),
                    error: None,
                }
            }
            Err(e) => UpdateCheckInfo {
                name: "yt-dlp",
                channel: channel.to_string(),
                current_version,
                latest_version: None,
                update_available: false,
                path: current_path.map(|p| p.display().to_string()),
                error: Some(e.to_string()),
            },
        }
    }

    /// Update yt-dlp using the configured release channel, returning AlreadyOk if current.
    pub async fn update_ytdlp(&self, cfg: &Config) -> BinStatus {
        self.install_with_cfg("yt-dlp", cfg).await
    }

    /// Download and verify. Nothing unverified is ever written to disk.
    async fn fetch_verified(&self, urls: &[&str], sha256: &str) -> Result<Vec<u8>> {
        let mut last = Error::Engine("no download location".into());
        for url in urls {
            match util::fetch_bytes(&self.http, url).await.and_then(|b| util::verify(b, sha256, url)) {
                Ok(bytes) => return Ok(bytes),
                Err(e) => {
                    warn!("{e}");
                    last = e;
                }
            }
        }
        Err(last)
    }

    // --- yt-dlp ------------------------------------------------------------

    async fn fetch_ytdlp_release(&self, repo: &str, asset_name: &str) -> Result<ReleaseAsset> {
        let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
        if let Ok(rel) = self.http.get(&api_url).send().await
            && rel.status().is_success()
                && let Ok(v) = rel.json::<serde_json::Value>().await
                    && let Some(tag) = v.get("tag_name").and_then(|t| t.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
                        let mut asset_url = None;
                        let mut sums_url = None;
                        for a in v
                            .get("assets")
                            .and_then(|a| a.as_array())
                            .map(|a| a.as_slice())
                            .unwrap_or(&[])
                        {
                            let n = a.get("name").and_then(|n| n.as_str()).unwrap_or("");
                            let u = a
                                .get("browser_download_url")
                                .and_then(|u| u.as_str())
                                .unwrap_or("");
                            if n == asset_name && !u.is_empty() {
                                asset_url = Some(u.to_string());
                            }
                            if n == "SHA2-256SUMS" && !u.is_empty() {
                                sums_url = Some(u.to_string());
                            }
                        }
                        if let Some(asset_url) = asset_url {
                            return Ok(ReleaseAsset {
                                tag: tag.to_string(),
                                asset_url,
                                sums_url,
                            });
                        }
                    }

        // Fallback via standard GitHub /releases/latest redirect (avoids unauthenticated REST API rate limits).
        let web_url = format!("https://github.com/{repo}/releases/latest");
        let resp = self
            .http
            .head(&web_url)
            .send()
            .await
            .map_err(|e| Error::Engine(format!("github release lookup: {e}")))?;
        if !resp.status().is_success() {
            return Err(Error::Engine(format!(
                "github release lookup: HTTP {}",
                resp.status()
            )));
        }
        let final_url = resp.url().as_str().to_string();
        let tag = util::parse_release_tag_from_url(&final_url)
            .ok_or_else(|| Error::Engine(format!("cannot parse release tag from {final_url}")))?;

        Ok(ReleaseAsset {
            tag: tag.clone(),
            asset_url: format!("https://github.com/{repo}/releases/download/{tag}/{asset_name}"),
            sums_url: Some(format!("https://github.com/{repo}/releases/download/{tag}/SHA2-256SUMS")),
        })
    }

    async fn install_ytdlp(&self, cfg: &Config) -> Result<InstallOutcome> {
        let bin_name = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" };
        let target = self.bin_dir.join(bin_name);
        let asset_name = ytdlp_asset_name();
        let (_channel, repo) = ytdlp_repo_for_channel(&cfg.ytdlp_update_channel);

        let release = self.fetch_ytdlp_release(repo, asset_name).await?;

        // Check if target (or active yt-dlp binary) already matches the latest release tag.
        let check_path = if target.is_file() {
            Some(target.clone())
        } else {
            bin_path("yt-dlp", cfg).ok()
        };
        if let Some(ref p) = check_path {
            let cur_ver = util::run_version(p).await;
            if !cur_ver.is_empty() && cur_ver.trim() == release.tag.trim() {
                return Ok(InstallOutcome::AlreadyOk {
                    path: p.clone(),
                    version: cur_ver,
                });
            }
        }

        let sums_url = release
            .sums_url
            .ok_or_else(|| Error::Engine("yt-dlp release has no SHA2-256SUMS; not installing".into()))?;
        let sums = util::fetch_text(&self.http, &sums_url).await?;
        let want = util::sha_line(&sums, asset_name).ok_or_else(|| {
            Error::Engine(format!("no checksum published for {asset_name}; not installing"))
        })?;
        let bytes = self.fetch_verified(&[&release.asset_url], &want).await?;
        util::atomic_write_bin(&bytes, &target)?;
        let version = util::run_version(&target).await;
        if version.is_empty() {
            return Err(Error::Engine("yt-dlp run-check failed after install".into()));
        }
        Ok(InstallOutcome::Installed {
            path: target,
            version,
        })
    }

    // --- aria2 / ffmpeg ------------------------------------------------------

    async fn install_pinned(
        &self,
        name: &str,
        release: Option<&'static pinned::Release>,
    ) -> Result<InstallOutcome> {
        let release = release.ok_or_else(|| {
            Error::Engine(format!(
                "no verified {name} build for this platform; install it with your package manager"
            ))
        })?;
        let target = self.bin_dir.join(exe(name));
        if target.is_file() {
            let version = util::run_version(&target).await;
            if util::at_least(&version, release.version) {
                return Ok(InstallOutcome::AlreadyOk { path: target, version });
            }
        }

        let work = tempfile::tempdir()?;
        for file in release.files {
            let bytes = self.fetch_verified(file.urls, file.sha256).await?;
            let (dir, provides) = (work.path().to_path_buf(), file.provides);
            // Unpacking 100 MB takes seconds: keep it off the async threads.
            tokio::task::spawn_blocking(move || util::unpack(&bytes, &dir, provides))
                .await
                .map_err(|e| Error::Engine(format!("unpack: {e}")))??;
            for binary in provides {
                let found = util::find_extracted(work.path(), &exe(binary))
                    .ok_or_else(|| Error::Engine(format!("{binary} not found in archive")))?;
                util::atomic_move_bin(&found, &self.bin_dir.join(exe(binary)))?;
            }
        }
        let version = util::run_version(&target).await;
        if version.is_empty() {
            return Err(Error::Engine(format!("{name} run-check failed after install")));
        }
        Ok(InstallOutcome::Installed { path: target, version })
    }
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_release_tag_from_github_redirect() {
        assert_eq!(
            util::parse_release_tag_from_url("https://github.com/yt-dlp/yt-dlp/releases/tag/2026.12.01"),
            Some("2026.12.01".to_string())
        );
        assert_eq!(
            util::parse_release_tag_from_url("https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/tag/2026.12.12.232912/"),
            Some("2026.12.12.232912".to_string())
        );
        assert_eq!(util::parse_release_tag_from_url("https://github.com/yt-dlp/yt-dlp/releases/latest"), None);
    }

    #[test]
    fn maps_channels_to_expected_repos() {
        assert_eq!(ytdlp_repo_for_channel("stable"), ("stable", "yt-dlp/yt-dlp"));
        assert_eq!(ytdlp_repo_for_channel("nightly"), ("nightly", "yt-dlp/yt-dlp-nightly-builds"));
        assert_eq!(ytdlp_repo_for_channel("NIGHTLY"), ("nightly", "yt-dlp/yt-dlp-nightly-builds"));
    }

    #[test]
    fn atomic_write_bin_replaces_existing_binary() {
        let dir = std::env::temp_dir().join(format!("mdm_atomic_bin_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join(if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" });

        util::atomic_write_bin(b"v1", &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"v1");

        util::atomic_write_bin(b"v2-updated", &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"v2-updated");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn downloads_that_do_not_match_are_refused() {
        let good = util::sha256_bytes(b"data");
        assert!(util::verify(b"data".to_vec(), &good.to_uppercase(), "u").is_ok());
        assert!(util::verify(b"evil".to_vec(), &good, "u").is_err());
        assert!(util::verify(b"data".to_vec(), "", "u").is_err());
    }

    #[test]
    fn checksum_lookup_needs_the_exact_file() {
        let h = "a".repeat(64);
        let sums = format!("junk\n\n{h}  yt-dlp_linux_aarch64\n{h} *yt-dlp.exe\nshort  yt-dlp_linux\n");
        assert_eq!(util::sha_line(&sums, "yt-dlp.exe"), Some(h));
        assert_eq!(util::sha_line(&sums, "yt-dlp_linux"), None);
    }

    #[test]
    fn an_update_never_downgrades() {
        assert!(util::at_least("ffmpeg version 9.1-essentials_build-www.gyan.dev", "9.1"));
        assert!(util::at_least("ffmpeg version n10.0.1", "9.1"));
        assert!(util::at_least("aria2 version 1.37.0", "1.37.0"));
        assert!(!util::at_least("ffmpeg version 9.0.2-essentials", "9.1"));
        assert!(!util::at_least("", "9.1"));
        assert!(!util::at_least("ffmpeg version N-1234-gabcdef", "9.1"));
    }

    #[test]
    fn pinned_hashes_are_well_formed() {
        for release in pinned::ALL {
            for f in release.files {
                assert!(f.sha256.len() == 64 && f.sha256.chars().all(|c| c.is_ascii_hexdigit()));
                assert!(!f.urls.is_empty() && f.urls.iter().all(|u| u.starts_with("https://")));
            }
        }
    }

    #[test]
    fn unpacks_zip_and_gz() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(b"tool").unwrap();
        util::unpack(&gz.finish().unwrap(), dir.path(), &["mytool"]).unwrap();
        let found = util::find_extracted(dir.path(), &exe("mytool")).unwrap();
        assert_eq!(std::fs::read(found).unwrap(), b"tool");

        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("a/bin/other", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"zipped").unwrap();
        util::unpack(&zip.finish().unwrap().into_inner(), dir.path(), &["other"]).unwrap();
        assert!(util::find_extracted(dir.path(), "other").is_some());
        assert!(util::unpack(b"neither", dir.path(), &["x"]).is_err());
    }

    /// Really downloads every pin: `cargo test -p mdm-bins -- --ignored`.
    #[tokio::test]
    #[ignore = "downloads several hundred MB"]
    async fn pinned_downloads_match_their_hashes() {
        let installer = Installer::new(&Config { bin_dir: Some(std::env::temp_dir()), ..Config::default() });
        for f in pinned::ALL.iter().flat_map(|r| r.files) {
            for url in f.urls {
                installer.fetch_verified(&[url], f.sha256).await.unwrap();
            }
        }
    }
}
