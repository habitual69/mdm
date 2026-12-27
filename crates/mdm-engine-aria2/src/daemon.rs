//! Spawn and lifecycle-manage the local aria2c daemon (RPC mode).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use mdm_core::{Config, Error, Result, bin_path, write_private};
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::rpc::Aria2Rpc;

pub struct Aria2Daemon {
    pub(crate) rpc: Aria2Rpc,
    child: Mutex<Option<tokio::process::Child>>,
}

fn free_port() -> std::io::Result<u16> {
    std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()
        .map(|a| a.port())
}

fn daemon_args(cfg: &Config, port: u16, session: &Path, log: &Path, conf: &Path) -> Vec<String> {
    let mut args: Vec<String> = vec![
        // Holds the RPC secret, which must not show up in process listings.
        format!("--conf-path={}", conf.display()),
        "--enable-rpc".into(),
        format!("--rpc-listen-port={port}"),
        "--rpc-listen-all=false".into(),
        // Never outlive mDm, even when it crashes.
        format!("--stop-with-process={}", std::process::id()),
        format!("--dir={}", cfg.output_dir.display()),
        "--continue=true".into(),
        // Seconds; its notes about the parts are shown in the window of the download.
        "--auto-save-interval=2".into(),
        "--always-resume=true".into(),
        "--auto-file-renaming=false".into(),
        "--use-head=false".into(),
        format!("--save-session={}", session.display()),
        "--save-session-interval=30".into(),
        format!("--input-file={}", session.display()),
        format!("--seed-time={}", cfg.seed_minutes),
        "--console-log-level=warn".into(),
        format!("--log={}", log.display()),
        "--log-level=notice".into(),
        "--enable-dht=true".into(),
        "--bt-stop-timeout=0".into(),
        // Only affects torrents: existing files are verified, not refused.
        "--check-integrity=true".into(),
    ];

    // Tunables from the aria2 settings card (modeled on P3TERX's
    // aria2.conf): disk cache, preallocation, split sizing, retries,
    // slow-connection cutoff, BT peers and UA masquerade.
    if cfg.aria2_disk_cache > 0 {
        args.push(format!("--disk-cache={}M", cfg.aria2_disk_cache.min(1024)));
    }
    args.push(format!("--file-allocation={}", cfg.aria2_file_allocation));
    args.push(format!("--min-split-size={}M", cfg.aria2_min_split_size.clamp(1, 1024)));
    args.push(format!("--max-tries={}", cfg.aria2_max_tries.min(20)));
    args.push(format!("--retry-wait={}", cfg.aria2_retry_wait.min(60)));
    if cfg.aria2_lowest_speed_limit > 0 {
        args.push(format!("--lowest-speed-limit={}K", cfg.aria2_lowest_speed_limit.min(10240)));
    }
    args.push(format!("--bt-max-peers={}", cfg.aria2_bt_max_peers.min(500)));
    let ua = cfg.aria2_user_agent.trim();
    if !ua.is_empty() && !ua.contains("146.0.0.0") {
        args.push(format!("--user-agent={ua}"));
    }
    if !cfg.aria2_custom_tracker_url.trim().is_empty() {
        args.push(format!("--bt-tracker={}", cfg.aria2_custom_tracker_url.trim()));
    }
    args
}

impl Aria2Daemon {
    pub async fn spawn(cfg: &Config, data_dir: &Path) -> Result<Arc<Aria2Daemon>> {
        let bin = bin_path("aria2c", cfg)?;
        let port = free_port().map_err(|e| Error::Engine(format!("free port: {e}")))?;
        let secret = uuid::Uuid::new_v4().simple().to_string();
        std::fs::create_dir_all(data_dir)?;
        let session = data_dir.join("aria2.session");
        if !session.exists() {
            std::fs::write(&session, b"")?;
        }
        let conf = data_dir.join(format!("aria2-{port}.conf"));
        write_private(&conf, format!("rpc-secret={secret}\n").as_bytes())?;

        let mut cmd = tokio::process::Command::new(&bin);
        cmd.args(daemon_args(cfg, port, &session, &data_dir.join("aria2.log"), &conf))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

        let rpc = Aria2Rpc::new(format!("127.0.0.1:{port}"), secret);
        let started = match cmd.spawn() {
            Ok(child) => wait_ready(child, &rpc).await,
            Err(e) => Err(Error::BinMissing { name: "aria2c".into(), hint: e.to_string() }),
        };
        let _ = std::fs::remove_file(&conf);
        let child = started?;
        info!("aria2 daemon up on port {port} (session {})", session.display());
        Ok(Arc::new(Aria2Daemon { rpc, child: Mutex::new(Some(child)) }))
    }

    /// A daemon somebody else runs (tests).
    #[cfg(test)]
    pub(crate) fn external(rpc: Aria2Rpc) -> Arc<Aria2Daemon> {
        Arc::new(Aria2Daemon { rpc, child: Mutex::new(None) })
    }

    async fn is_alive(&self) -> bool {
        match self.child.lock().await.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => cfg!(test),
        }
    }

    pub async fn shutdown(&self) {
        let _ = self.rpc.save_session().await;
        let _ = self.rpc.force_shutdown().await;
        let Some(mut child) = self.child.lock().await.take() else { return };
        // It writes the session file on the way out: only kill it if stuck.
        if tokio::time::timeout(Duration::from_secs(4), child.wait()).await.is_err() {
            warn!("aria2 did not exit in time; killing it");
            let _ = child.kill().await;
        }
    }
}

async fn wait_ready(
    mut child: tokio::process::Child,
    rpc: &Aria2Rpc,
) -> Result<tokio::process::Child> {
    for _ in 0..100 {
        if rpc.version().await.is_ok() {
            return Ok(child);
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(Error::Engine(format!("aria2c exited right after start ({status})")));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _ = child.kill().await;
    Err(Error::Engine("aria2c did not answer within 10 s".into()))
}

/// Spawns the daemon the first time a job needs it, shares it between jobs,
/// and replaces it when it has died.
pub struct DaemonHandle {
    current: Mutex<Option<Arc<Aria2Daemon>>>,
    cfg: RwLock<Config>,
    data_dir: PathBuf,
}

impl DaemonHandle {
    pub fn new(cfg: Config, data_dir: PathBuf) -> DaemonHandle {
        DaemonHandle { current: Mutex::new(None), cfg: RwLock::new(cfg), data_dir }
    }

    #[cfg(test)]
    pub(crate) fn with_daemon(cfg: Config, daemon: Arc<Aria2Daemon>) -> DaemonHandle {
        DaemonHandle {
            current: Mutex::new(Some(daemon)),
            cfg: RwLock::new(cfg),
            data_dir: PathBuf::new(),
        }
    }

    /// Settings for the next daemon start.
    pub fn set_config(&self, cfg: Config) {
        *self.cfg.write().unwrap_or_else(|e| e.into_inner()) = cfg;
    }

    pub async fn get(&self) -> Result<Arc<Aria2Daemon>> {
        let mut current = self.current.lock().await;
        if let Some(daemon) = current.as_ref() {
            if daemon.is_alive().await {
                return Ok(daemon.clone());
            }
            warn!("aria2 daemon is gone; starting a new one");
            *current = None;
        }
        let cfg = self.cfg.read().unwrap_or_else(|e| e.into_inner()).clone();
        let daemon = Aria2Daemon::spawn(&cfg, &self.data_dir).await?;
        *current = Some(daemon.clone());
        Ok(daemon)
    }

    /// Returns the running daemon without spawning one.
    pub async fn peek(&self) -> Option<Arc<Aria2Daemon>> {
        self.current.lock().await.clone()
    }

    /// Give up on a daemon that runs but no longer answers.
    pub async fn discard(&self, dead: &Arc<Aria2Daemon>) {
        let mut current = self.current.lock().await;
        if current.as_ref().is_some_and(|d| Arc::ptr_eq(d, dead)) {
            *current = None;
            if let Some(mut child) = dead.child.lock().await.take() {
                let _ = child.kill().await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_is_not_on_the_command_line() {
        let p = Path::new("x");
        let args = daemon_args(&Config::default(), 1, p, p, p);
        assert!(!args.iter().any(|a| a.contains("secret")));
        assert!(args.iter().any(|a| a == &format!("--stop-with-process={}", std::process::id())));
    }

    #[tokio::test]
    async fn a_discarded_daemon_is_forgotten() {
        let daemon = Aria2Daemon::external(Aria2Rpc::new("127.0.0.1:1".into(), "x".into()));
        let handle = DaemonHandle::with_daemon(Config::default(), daemon.clone());
        handle.discard(&daemon).await;
        assert!(handle.peek().await.is_none());
    }
}
