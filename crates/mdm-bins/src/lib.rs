//! Download + verify engine binaries into mdm's bin dir (no root needed).

mod util;

use std::path::{Path, PathBuf};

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
    Installed { version: String, path: String, sha_ok: Option<bool> },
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
    Installed { path: PathBuf, version: String, sha_ok: Option<bool> },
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
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                let candidate = if parent.file_name().and_then(|n| n.to_str()) == Some("bin") {
                    parent.to_path_buf()
                } else {
                    parent.join("bin")
                };
                if mdm_core::is_dir_writable(&candidate) {
                    return candidate;
                }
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
                .user_agent("mdm-installer/0.1.0")
                .connect_timeout(std::time::Duration::from_secs(15))
                .timeout(std::time::Duration::from_secs(180))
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
            let status = self.install(name).await;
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

    /// Force-install or update one binary into the bin dir.
    pub async fn install(&self, name: &str) -> BinStatus {
        let cfg = Config::default();
        self.install_with_cfg(name, &cfg).await
    }

    /// Install or update one binary using settings from `cfg` (e.g. update channel).
    pub async fn install_with_cfg(&self, name: &str, cfg: &Config) -> BinStatus {
        let res = match name {
            "yt-dlp" => self.install_ytdlp(cfg).await,
            "ffmpeg" => self.install_ffmpeg().await.map(|(path, version, sha_ok)| {
                InstallOutcome::Installed { path, version, sha_ok }
            }),
            "aria2c" => self.install_aria2().await,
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
            Ok(InstallOutcome::Installed { path, version, sha_ok }) => BinStatus {
                name: status_name,
                action: BinAction::Installed {
                    path: path.display().to_string(),
                    version,
                    sha_ok,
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

    /// Download, sha-verify (when wanted), atomically swap into place.
    async fn fetch_bin(
        &self,
        url: &str,
        target: &Path,
        expected_sha: Option<&str>,
    ) -> Result<Option<bool>> {
        let bytes = util::fetch_bytes(&self.http, url).await?;
        let mut sha_ok: Option<bool> = None;
        if let Some(expected) = expected_sha {
            let actual = util::sha256_bytes(&bytes);
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(Error::Engine(format!(
                    "sha256 mismatch for {url}: expected {expected}, got {actual}"
                )));
            }
            sha_ok = Some(true);
        }
        util::atomic_write_bin(&bytes, target)?;
        Ok(sha_ok)
    }

    // --- yt-dlp ------------------------------------------------------------

    async fn fetch_ytdlp_release(&self, repo: &str, asset_name: &str) -> Result<ReleaseAsset> {
        let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
        if let Ok(rel) = self.http.get(&api_url).send().await {
            if rel.status().is_success() {
                if let Ok(v) = rel.json::<serde_json::Value>().await {
                    if let Some(tag) = v.get("tag_name").and_then(|t| t.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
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
                }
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

        let want: Option<String> = match release.sums_url {
            Some(ref sums) => match util::fetch_text(&self.http, sums).await {
                Ok(text) => util::sha_line(&text, asset_name),
                Err(_) => None,
            },
            None => None,
        };

        let sha_ok = self
            .fetch_bin(&release.asset_url, &target, want.as_deref())
            .await?;
        let version = util::run_version(&target).await;
        if version.is_empty() {
            return Err(Error::Engine("yt-dlp run-check failed after install".into()));
        }
        Ok(InstallOutcome::Installed {
            path: target,
            version,
            sha_ok,
        })
    }

    // --- ffmpeg ------------------------------------------------------------

    async fn install_ffmpeg(&self) -> Result<(PathBuf, String, Option<bool>)> {
        #[cfg(target_os = "windows")]
        {
            return self
                .install_from_zip(
                    "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip",
                    "bin/ffmpeg.exe",
                    "ffmpeg.exe",
                )
                .await;
        }
        #[cfg(target_os = "macos")]
        {
            return self
                .install_from_zip(
                    "https://evermeet.cx/ffmpeg/getrelease/zip",
                    "ffmpeg",
                    "ffmpeg",
                )
                .await;
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let archive_url =
                "https://johnvansickle.com/ffmpeg/releases/ffmpeg-release-amd64-static.tar.xz";
            let sha_url = format!("{archive_url}.sha256");

            let bytes = util::fetch_bytes(&self.http, archive_url).await?;
            let mut sha_ok: Option<bool> = None;
            if let Ok(text) = util::fetch_text(&self.http, &sha_url).await
                && let Some(exp) = text
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().next())
                    .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
            {
                let actual = util::sha256_bytes(&bytes);
                if !actual.eq_ignore_ascii_case(exp) {
                    return Err(Error::Engine(format!(
                        "ffmpeg sha256 mismatch: expected {exp}, got {actual}"
                    )));
                }
                sha_ok = Some(true);
            }

            let tmp = std::env::temp_dir().join("mdm_ffmpeg.tar.xz");
            std::fs::write(&tmp, &bytes)?;
            let workdir = std::env::temp_dir().join("mdm_ffmpeg_extract");
            let _ = std::fs::remove_dir_all(&workdir);
            std::fs::create_dir_all(&workdir)?;
            util::extract_tar(&tmp, &workdir)?;
            let _ = std::fs::remove_file(&tmp);

            for name in ["ffmpeg", "ffprobe"] {
                let found = util::find_extracted(&workdir, name)
                    .ok_or_else(|| Error::Engine(format!("{name} not found in archive")))?;
                let target = self.bin_dir.join(name);
                std::fs::rename(&found, &target).unwrap_or_else(|_| {
                    let _ = std::fs::copy(&found, &target);
                    let _ = std::fs::remove_file(&found);
                });
                util::chmod_x(&target)?;
            }
            let _ = std::fs::remove_dir_all(&workdir);
            let target = self.bin_dir.join("ffmpeg");
            let version = util::run_version(&target).await;
            Ok((target, version, sha_ok))
        }
    }

    // --- aria2 -------------------------------------------------------------

    async fn install_aria2(&self) -> Result<InstallOutcome> {
        // Static official-style builds (no root); checksums unavailable, so
        // executability is verified with `aria2c --version` afterwards.
        //
        // Linux: P3TERX/aria2-builder static builds (tar.gz). Windows/macOS:
        // official aria2 releases.
        let (api, suffix, is_zip): (&str, &str, bool) = if cfg!(target_os = "windows") {
            (
                "https://api.github.com/repos/aria2/aria2/releases/latest",
                "win-64bit-build1.zip",
                true,
            )
        } else if cfg!(target_os = "macos") {
            (
                "https://api.github.com/repos/aria2/aria2/releases/latest",
                "osx",
                false,
            )
        } else {
            let arch = if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "amd64"
            };
            (
                "https://api.github.com/repos/P3TERX/aria2-builder/releases/latest",
                &format!("-static-linux-{arch}.tar.gz"),
                false,
            )
        };
        let rel = self
            .http
            .get(api)
            .send()
            .await
            .map_err(|e| Error::Engine(format!("github api: {e}")))?;
        let v: serde_json::Value = rel
            .json()
            .await
            .map_err(|e| Error::Engine(format!("release JSON: {e}")))?;

        let bin_name = if cfg!(windows) { "aria2c.exe" } else { "aria2c" };
        let target = self.bin_dir.join(bin_name);
        if let Some(tag) = v.get("tag_name").and_then(|t| t.as_str()) {
            let tag_ver = tag.strip_prefix("release-").unwrap_or(tag).trim();
            if target.is_file() && !tag_ver.is_empty() {
                let cur_ver = util::run_version(&target).await;
                if !cur_ver.is_empty() && cur_ver.contains(tag_ver) {
                    return Ok(InstallOutcome::AlreadyOk {
                        path: target,
                        version: cur_ver,
                    });
                }
            }
        }

        let asset = v
            .get("assets")
            .and_then(|a| a.as_array())
            .map(|a| a.as_slice())
            .unwrap_or(&[])
            .iter()
            .find(|a| {
                let n = a.get("name").and_then(|n| n.as_str()).unwrap_or("");
                n.starts_with("aria2-") && n.ends_with(suffix)
            })
            .and_then(|a| a.get("browser_download_url").and_then(|u| u.as_str()))
            .map(String::from)
            .ok_or_else(|| Error::Engine(format!("aria2 static build ({suffix}) not found")))?;

        let bytes = util::fetch_bytes(&self.http, &asset).await?;
        let tmp = std::env::temp_dir().join(if is_zip {
            "mdm_aria2.zip"
        } else {
            "mdm_aria2.tar.gz"
        });
        std::fs::write(&tmp, &bytes)?;

        let workdir = std::env::temp_dir().join("mdm_aria2_extract");
        let _ = std::fs::remove_dir_all(&workdir);
        std::fs::create_dir_all(&workdir)?;
        if is_zip {
            util::extract_zip(&tmp, &workdir)?;
        } else {
            util::extract_tar(&tmp, &workdir)?;
        }
        let found = util::find_extracted(&workdir, bin_name)
            .ok_or_else(|| Error::Engine("aria2c binary not found".into()))?;
        util::atomic_move_bin(&found, &target)?;
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_dir_all(&workdir);
        let version = util::run_version(&target).await;
        if version.is_empty() {
            return Err(Error::Engine("aria2c run-check failed after install".into()));
        }
        Ok(InstallOutcome::Installed {
            path: target,
            version,
            sha_ok: None,
        })
    }

    // --- shared zip path (windows/mac ffmpeg) ------------------------------

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    async fn install_from_zip(
        &self,
        url: &str,
        inner_match: &str,
        target_name: &str,
    ) -> Result<(PathBuf, String, Option<bool>)> {
        let bytes = util::fetch_bytes(&self.http, url).await?;
        let tmp = std::env::temp_dir().join("mdm_archive.zip");
        std::fs::write(&tmp, &bytes)?;
        let stage = std::env::temp_dir().join("mdm_inner_extract");
        let _ = std::fs::remove_dir_all(&stage);
        std::fs::create_dir_all(&stage)?;
        util::extract_zip(&tmp, &stage)?;
        let _ = std::fs::remove_file(&tmp);

        let found = util::find_extracted(&stage, inner_match.split('/').next_back().unwrap_or(""))
            .ok_or_else(|| Error::Engine(format!("{inner_match} not found in archive")))?;
        let target = self.bin_dir.join(target_name);
        util::atomic_move_bin(&found, &target)?;
        let _ = std::fs::remove_dir_all(&stage);
        let version = util::run_version(&target).await;
        Ok((target, version, None))
    }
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
}
