use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

impl Config {
    /// Where clients on this computer reach the API. A server bound to all
    /// interfaces (`0.0.0.0`) is contacted through loopback.
    pub fn client_addr(&self) -> String {
        match self.api_addr.parse::<std::net::SocketAddr>() {
            Ok(a) if a.ip().is_unspecified() => format!("127.0.0.1:{}", a.port()),
            _ => self.api_addr.clone(),
        }
    }
}

/// Application data dir: ~/.local/share/mdm on Linux, %APPDATA%\mdm on
/// Windows, ~/Library/Application Support/mdm on macOS. `MDM_DATA_DIR`
/// overrides it (portable setups, tests).
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MDM_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    // Unit tests must never touch a real installation.
    #[cfg(test)]
    return std::env::temp_dir().join(format!("mdm-core-tests-{}", std::process::id()));
    #[cfg(not(test))]
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(crate::APP_NAME)
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.toml")
}

/// "500K", "5M" or "1G" in bytes per second.
pub fn parse_speed(text: &str) -> Option<i64> {
    let text = text.trim().to_ascii_uppercase();
    let (number, unit) = match text.strip_suffix(['K', 'M', 'G']) {
        Some(number) => (number, match text.as_bytes()[text.len() - 1] {
            b'K' => 1 << 10,
            b'M' => 1 << 20,
            _ => 1 << 30,
        }),
        None => (text.as_str(), 1),
    };
    let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    number.parse::<i64>().ok().filter(|_| digits)?.checked_mul(unit)
}

/// The designs of the floating speed widget.
pub const WIDGET_SHAPES: [&str; 8] =
    ["pill", "card", "minimalistic", "graph", "dashboard", "ring", "gauge", "tower"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Max concurrently running downloads.
    pub max_concurrent: u32,
    /// Default directory for finished files.
    pub output_dir: PathBuf,
    /// Where unfinished files are. `None`: in "Temp" in `output_dir`, from where
    /// they move to their place without being copied.
    pub temp_dir: Option<PathBuf>,
    /// Extra directory to search for engine binaries (Phase 2: auto-download lands here).
    pub bin_dir: Option<PathBuf>,
    /// Minutes to keep seeding finished torrents (0 = stop immediately).
    pub seed_minutes: u32,
    /// Local REST/WS listener (127.0.0.1 only in Phase 1).
    pub api_addr: String,
    /// Automatic retries per job before it fails permanently.
    pub max_retries: u32,
    /// Overall download speed cap shown as "5M"/"500K"/"1G" (None = unlimited).
    pub speed_limit: Option<String>,
    /// Proxy URL applied to every download engine (http:// or socks5://).
    pub proxy: Option<String>,
    /// yt-dlp: write subtitles next to / into the output file.
    pub write_subtitles: bool,
    /// yt-dlp: also write machine-generated captions.
    pub write_auto_subs: bool,
    /// yt-dlp: embed media metadata (tags, chapters) into the file.
    pub embed_metadata: bool,
    /// yt-dlp: embed the thumbnail as cover art.
    pub embed_thumbnail: bool,
    /// yt-dlp: hand media/direct downloads to the bundled aria2c
    /// (segmented, multi-connection) instead of yt-dlp's native downloader.
    pub aria2_offload: bool,
    /// aria2: max connections per server for HTTP downloads (1..=16).
    pub aria2_connections: u32,
    /// aria2: segments per download (HTTP), 1..=16.
    pub aria2_splits: u32,
    /// aria2: seconds before a stalled connection gives up (5..=300).
    pub aria2_connect_timeout: u32,
    /// aria2 offload failed -> retry the yt-dlp job with yt-dlp's own
    /// downloader so downloads still complete on networks that block
    /// aria2's transfer path.
    pub aria2_fallback: bool,
    /// aria2: RAM disk cache in MB before flushes to disk (P3TERX style).
    /// 0 = disabled.
    pub aria2_disk_cache: u32,
    /// aria2: file preallocation mode (none | prealloc | trunc | falloc).
    /// falloc suits spinning HDDs; leave `none` on SSDs.
    pub aria2_file_allocation: String,
    /// aria2: smallest piece a download is divided into, in MB (1..=1024).
    pub aria2_min_split_size: u32,
    /// aria2: attempts per URI before giving up. 0 = unlimited.
    pub aria2_max_tries: u32,
    /// aria2: pause between retry attempts, seconds (0..=60).
    pub aria2_retry_wait: u32,
    /// aria2: drop connections slower than this KiB/s (0 = off). Retry
    /// builds reconnect instead of stalling.
    pub aria2_lowest_speed_limit: u32,
    /// aria2: max peers per torrent (0 = unlimited).
    pub aria2_bt_max_peers: u32,
    /// aria2: HTTP user agent for direct downloads. Empty = aria2 default.
    /// Browser-like agents dodge "aria2/*" server bans.
    pub aria2_user_agent: String,
    /// aria2: custom BitTorrent tracker announce URLs (comma-separated).
    pub aria2_custom_tracker_url: String,
    /// yt-dlp: cap video height in px for "best" requests. 0 = no cap.
    pub ytdlp_max_height: u32,
    /// yt-dlp: container used when merging separate streams (mkv|mp4|webm).
    pub ytdlp_merge_format: String,
    /// yt-dlp: audio conversion target for audio jobs
    /// (mp3|m4a|opus|flac|wav|vorbis|best). "best" keeps the source codec.
    pub ytdlp_audio_format: String,
    /// yt-dlp: parallel fragment downloads for its native downloader,
    /// 1..=16 (the aria2 fallback path uses this).
    pub ytdlp_fragments: u32,
    /// yt-dlp: pack downloaded subtitles into the output file (needs ffmpeg).
    pub ytdlp_embed_subs: bool,
    /// yt-dlp: automatically check and update yt-dlp in the background on startup.
    pub ytdlp_auto_update: bool,
    /// Look for new versions of mDm at the start and once a day.
    pub check_updates: bool,
    /// yt-dlp: release channel ("stable" | "nightly"). Default: "stable".
    pub ytdlp_update_channel: String,
    /// UI theme mode: "dark" | "light" | "system". Default: "dark".
    pub theme: String,
    /// UI accent color hex. Default: "#e8934a" (Amber Orange).
    pub accent_color: String,
    /// Floating desktop widget style: one of `WIDGET_SHAPES`. Default: "pill".
    pub widget_shape: String,
    /// yt-dlp: extract cookies from an installed browser (chrome|brave|firefox|edge|chromium|opera|vivaldi|safari|"").
    pub ytdlp_cookies_from_browser: String,
    /// yt-dlp: skip TLS certificate checks. Only for networks that intercept
    /// TLS with a private CA; leave off otherwise. Config file only.
    pub ytdlp_no_check_certificates: bool,
    /// Desktop app: a window of its own for each new download.
    pub progress_window: bool,
    /// Desktop notifications enabled (system toast on download complete/failed).
    pub notifications_enabled: bool,
    /// Notification sound chime enabled.
    pub notification_sound: bool,
    /// Launch mDm automatically at login (Linux autostart entry / Windows Run key).
    pub autostart: bool,
}

impl Config {
    pub fn temp_root(&self) -> PathBuf {
        self.temp_dir.clone().unwrap_or_else(|| self.output_dir.join("Temp"))
    }
}

impl Default for Config {
    fn default() -> Self {
        let output_dir = dirs::download_dir()
            .unwrap_or_else(data_dir)
            .join(crate::APP_NAME);
        Config {
            max_concurrent: 3,
            output_dir,
            temp_dir: None,
            bin_dir: None,
            seed_minutes: 5,
            api_addr: "127.0.0.1:5757".into(),
            max_retries: 2,
            speed_limit: None,
            proxy: None,
            write_subtitles: false,
            write_auto_subs: false,
            embed_metadata: true,
            embed_thumbnail: true,
            aria2_offload: true,
            aria2_connections: 4,
            aria2_splits: 4,
            aria2_connect_timeout: 30,
            aria2_fallback: true,
            aria2_disk_cache: 64,
            aria2_file_allocation: "none".into(),
            aria2_min_split_size: 4,
            aria2_max_tries: 3,
            aria2_retry_wait: 5,
            aria2_lowest_speed_limit: 0,
            aria2_bt_max_peers: 128,
            aria2_user_agent: String::new(),
            aria2_custom_tracker_url: String::new(),
            ytdlp_max_height: 0,
            ytdlp_merge_format: "mkv".into(),
            ytdlp_audio_format: "mp3".into(),
            ytdlp_fragments: 4,
            ytdlp_embed_subs: false,
            ytdlp_auto_update: true,
            check_updates: true,
            ytdlp_update_channel: "stable".into(),
            theme: "dark".into(),
            accent_color: "#e8934a".into(),
            widget_shape: "pill".into(),
            ytdlp_cookies_from_browser: String::new(),
            ytdlp_no_check_certificates: false,
            progress_window: true,
            notifications_enabled: true,
            notification_sound: true,
            autostart: false,
        }
    }
}

pub fn load_config() -> Result<Config> {
    load_config_from(&config_path())
}

/// A config that no longer parses is set aside as `config.toml.invalid` and
/// replaced by defaults, so a damaged file can never keep the app from
/// starting.
pub fn load_config_from(path: &Path) -> Result<Config> {
    if path.exists() {
        let raw = fs::read_to_string(path)?;
        match toml::from_str(&raw) {
            Ok(cfg) => return Ok(cfg),
            Err(e) => {
                let kept = path.with_extension("toml.invalid");
                fs::rename(path, &kept)?;
                tracing::error!(
                    "{} is not valid ({e}); kept as {} and starting with defaults",
                    path.display(),
                    kept.display()
                );
            }
        }
    }
    let cfg = Config::default();
    save_config_to(&cfg, path)?;
    Ok(cfg)
}

pub fn save_config(cfg: &Config) -> Result<()> {
    save_config_to(cfg, &config_path())
}

/// Write-then-rename: readers see the old file or the new one, never half.
pub fn save_config_to(cfg: &Config, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let raw = toml::to_string_pretty(cfg)
        .map_err(|e| Error::Config(format!("serialize: {}", e)))?;
    let tmp = path.with_extension(format!("tmp{}", uuid::Uuid::new_v4().simple()));
    // The proxy setting may embed credentials: keep the file private.
    crate::security::write_private(&tmp, raw.as_bytes())?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Retrieve an existing directory, creating it if missing.
#[allow(dead_code)] // used by mdm-cli (daemon bootstrap)
pub fn ensure_dir(p: &Path) -> Result<PathBuf> {
    fs::create_dir_all(p)?;
    Ok(p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrips_without_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut cfg = load_config_from(&path).unwrap();
        cfg.max_concurrent = 7;
        save_config_to(&cfg, &path).unwrap();
        assert_eq!(load_config_from(&path).unwrap().max_concurrent, 7);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn speeds() {
        assert_eq!(parse_speed(" 500k "), Some(512_000));
        assert_eq!(parse_speed("5M"), Some(5 << 20));
        assert_eq!(parse_speed("12"), Some(12));
        for bad in ["", "K", "5MM", "-1K", "+5", "1.5M", "99999999999999G"] {
            assert_eq!(parse_speed(bad), None, "{bad}");
        }
    }

    #[test]
    fn clients_use_loopback() {
        let addr = |a: &str| Config { api_addr: a.into(), ..Config::default() }.client_addr();
        assert_eq!(addr("0.0.0.0:5757"), "127.0.0.1:5757");
        assert_eq!(addr("127.0.0.1:6000"), "127.0.0.1:6000");
        assert_eq!(addr("localhost:5757"), "localhost:5757");
    }

    #[test]
    fn damaged_config_is_set_aside_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "max_concurrent = [oops").unwrap();
        assert_eq!(load_config_from(&path).unwrap().max_concurrent, 3);
        let kept = fs::read_to_string(dir.path().join("config.toml.invalid")).unwrap();
        assert_eq!(kept, "max_concurrent = [oops");
    }
}
