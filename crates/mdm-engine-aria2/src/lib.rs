//! aria2 engine: torrent / magnet / direct downloads through the RPC daemon.

mod daemon;
mod rpc;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use mdm_core::{
    Config, Engine, EngineCtx, EngineKind, Job, JobDone, JobError, JobKind, JobPatch, JobState,
    is_socks_proxy, safe_file_name,
};
use serde_json::{Value, json};
use tracing::warn;

pub mod torrent;

pub use daemon::{Aria2Daemon, DaemonHandle};
pub use rpc::RpcError;
pub use torrent::{TorrentInfo, torrent_info, torrent_info_from_bytes};

/// How often a running download is polled.
const POLL: Duration = Duration::from_millis(900);
/// Polls without any answer before the daemon counts as dead.
const MAX_SILENT_POLLS: u32 = 5;

/// job id -> gid currently carrying it.
type Gids = Arc<Mutex<HashMap<String, String>>>;

pub struct Aria2Engine {
    pub daemon: DaemonHandle,
    active_gids: Gids,
    poll: Duration,
}

impl Aria2Engine {
    pub fn new(cfg: Config, data_dir: PathBuf) -> Aria2Engine {
        Aria2Engine {
            daemon: DaemonHandle::new(cfg, data_dir),
            active_gids: Gids::default(),
            poll: POLL,
        }
    }

    async fn add_job(
        &self,
        rpc: &rpc::Aria2Rpc,
        job: &Job,
        cfg: &Config,
    ) -> Result<String, JobError> {
        let options = job_options(job, cfg);
        let gid = if job.kind == JobKind::Torrent && Path::new(&job.url).is_file() {
            let bytes = tokio::fs::read(&job.url)
                .await
                .map_err(|e| JobError::Fatal(format!("read torrent: {e}")))?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            rpc.add_torrent(&b64, options).await
        } else {
            rpc.add_uri(&job.url, options).await
        };
        gid.map_err(map_rpc_err)
    }

    /// Continue the download this job already has in aria2, or start one.
    async fn reattach_or_add(
        &self,
        rpc: &rpc::Aria2Rpc,
        job: &Job,
        cfg: &Config,
    ) -> Result<String, JobError> {
        if let Some(gid) = &job.external_id
            && let Ok(v) = rpc.tell_status(gid).await
        {
            match str_of(&v, "status").unwrap_or("") {
                "active" | "waiting" | "complete" => return Ok(gid.clone()),
                "paused" if rpc.unpause(gid).await.is_ok() => return Ok(gid.clone()),
                // Failed or removed: clear it, or aria2 refuses the re-add.
                _ => rpc.forget(gid).await,
            }
        }
        self.add_job(rpc, job, cfg).await
    }

    /// Push app-level speed cap / proxy to aria2's global options. Empty
    /// strings clear existing limits ("0" = unlimited download rate).
    async fn apply_globals(&self, rpc: &rpc::Aria2Rpc, cfg: &Config) -> Result<(), RpcError> {
        let limit = trimmed(&cfg.speed_limit).unwrap_or("0");
        let proxy = trimmed(&cfg.proxy).unwrap_or("");
        rpc.change_global(limit, proxy).await
    }

    fn track(&self, job: &Job, gid: &str, ctx: &EngineCtx) {
        lock(&self.active_gids).insert(job.id.clone(), gid.to_string());
        // Persisted right away so a crash keeps the linkage.
        ctx.send_patch(
            &job.id,
            JobPatch { external_id: Some(gid.to_string()), ..Default::default() },
        );
    }

    async fn follow(
        &self,
        daemon: &Arc<Aria2Daemon>,
        job: &Job,
        mut gid: String,
        ctx: &EngineCtx,
    ) -> Result<JobDone, JobError> {
        let rpc = &daemon.rpc;
        let mut silent_polls = 0;
        let mut interval = tokio::time::interval(self.poll);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        interval.tick().await; // first tick immediate
        loop {
            tokio::select! {
                biased;
                _ = ctx.cancel.cancelled() => {
                    let _ = rpc.force_pause(&gid).await;
                    return Err(JobError::Cancelled);
                }
                _ = interval.tick() => {}
            }

            let status = match rpc.tell_status(&gid).await {
                Ok(v) => v,
                Err(RpcError::Http(e)) => {
                    silent_polls += 1;
                    warn!("job {}: aria2 not answering ({e})", job.short_id());
                    if silent_polls < MAX_SILENT_POLLS {
                        continue;
                    }
                    self.daemon.discard(daemon).await;
                    return Err(JobError::Retry("aria2 stopped responding".into()));
                }
                // The daemon no longer knows this download. Start over: with
                // `--continue` the finished part of the file is kept.
                Err(e) => return Err(map_rpc_err(e)),
            };
            silent_polls = 0;

            // Magnet links and .torrent URLs hand off to a child download.
            if let Some(child) = followed_by(&status).next().filter(|c| *c != gid) {
                gid = child.to_string();
                self.track(job, &gid, ctx);
                continue;
            }

            match step(&status) {
                Step::Running(patch) => ctx.send_patch(&job.id, *patch),
                Step::Done { path, total } => {
                    rpc.forget(&gid).await;
                    ctx.send_patch(
                        &job.id,
                        JobPatch {
                            progress: Some(100.0),
                            downloaded_bytes: Some(total),
                            total_bytes: Some(total),
                            speed_bps: Some(0),
                            upload_speed_bps: Some(0),
                            ..Default::default()
                        },
                    );
                    return Ok(JobDone { output_path: path, title: job.title.clone(), ..Default::default() });
                }
                Step::Paused => {
                    ctx.send_patch(
                        &job.id,
                        JobPatch { state: Some(JobState::Paused), ..Default::default() },
                    );
                    return Err(JobError::Cancelled);
                }
                Step::Removed => return Err(JobError::Cancelled),
                Step::Failed { msg, fatal } => {
                    rpc.forget(&gid).await;
                    return Err(if fatal { JobError::Fatal(msg) } else { JobError::Retry(msg) });
                }
            }
        }
    }
}

/// What one `tellStatus` answer means for the job.
#[derive(Debug)]
enum Step {
    Running(Box<JobPatch>),
    /// aria2 reports `complete` only when it is really finished; a seeding
    /// torrent stays `active` until `seed-time` is over.
    Done { path: Option<PathBuf>, total: i64 },
    Paused,
    Removed,
    Failed { msg: String, fatal: bool },
}

/// aria2 exit codes that no retry will fix: not found, disk full, file exists,
/// file system errors, bad credentials, unusable torrent, bad option.
const FATAL_CODES: [&str; 11] =
    ["3", "9", "13", "14", "15", "16", "17", "18", "24", "26", "28"];

fn step(status: &Value) -> Step {
    let total = int_of(status, "totalLength");
    let done = int_of(status, "completedLength");
    let speed = int_of(status, "downloadSpeed");
    match str_of(status, "status").unwrap_or("") {
        "active" | "waiting" => Step::Running(Box::new(JobPatch {
            state: Some(JobState::Running),
            // Total is 0 while metadata is fetched or the size is unknown.
            progress: Some(if total > 0 { (done as f64 / total as f64 * 100.0) as f32 } else { 0.0 }),
            downloaded_bytes: Some(done),
            total_bytes: Some(total),
            speed_bps: Some(speed),
            upload_speed_bps: Some(int_of(status, "uploadSpeed")),
            eta_sec: (speed > 0 && total > done).then(|| (total - done) / speed),
            ..Default::default()
        })),
        "complete" => Step::Done { path: main_file(status), total },
        "paused" => Step::Paused,
        "removed" => Step::Removed,
        "error" => {
            let code = str_of(status, "errorCode").unwrap_or("?");
            let msg = str_of(status, "errorMessage").filter(|m| !m.is_empty());
            Step::Failed {
                msg: format!("aria2 error {code}: {}", msg.unwrap_or("download error")),
                fatal: FATAL_CODES.contains(&code),
            }
        }
        other => Step::Failed { msg: format!("aria2 status '{other}'"), fatal: false },
    }
}

/// Per-download options: target, file selection (1-based `select-file=3,7`)
/// and the network knobs from settings.
fn job_options(job: &Job, cfg: &Config) -> Value {
    let mut o = json!({
        "dir": job.work_dir().display().to_string(),
        "max-download-limit": job.speed_limit.max(0).to_string(),
        "max-connection-per-server": cfg.aria2_connections.clamp(1, 16).to_string(),
        "split": cfg.aria2_splits.clamp(1, 16).to_string(),
        "connect-timeout": cfg.aria2_connect_timeout.clamp(5, 300).to_string(),
        "use-head": "false",
    });
    if let Some(list) = job.select_files.as_ref().filter(|l| !l.is_empty()) {
        o["select-file"] = json!(list.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(","));
    }
    if job.kind == JobKind::Direct {
        // The title comes from a web page: reduce it to a plain file name, so
        // it can never point outside `dir`.
        if let Some(title) = job.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            o["out"] = json!(safe_file_name(title));
        }
    } else {
        o["seed-time"] = json!(cfg.seed_minutes.to_string());
    }
    let ua = cfg.aria2_user_agent.trim();
    if !ua.is_empty() && !ua.contains("146.0.0.0") {
        o["user-agent"] = json!(ua);
    }
    o
}

fn map_rpc_err(e: RpcError) -> JobError {
    JobError::Retry(format!("aria2 {e}"))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn trimmed(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// aria2 sends numbers as strings.
fn int_of(v: &Value, key: &str) -> i64 {
    str_of(v, key).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn followed_by(status: &Value) -> impl Iterator<Item = &str> {
    status.get("followedBy").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str)
}

/// First file that was actually selected for download.
fn main_file(status: &Value) -> Option<PathBuf> {
    status
        .get("files")?
        .as_array()?
        .iter()
        .filter(|f| str_of(f, "selected") != Some("false"))
        .find_map(|f| str_of(f, "path").filter(|p| !p.is_empty()))
        .map(PathBuf::from)
}

#[async_trait]
impl Engine for Aria2Engine {
    fn engine_kind(&self) -> EngineKind {
        EngineKind::Aria2
    }

    async fn update_config(&self, cfg: &Config) {
        self.daemon.set_config(cfg.clone());
        // Nothing to update (and no reason to start it) while it isn't running.
        if let Some(daemon) = self.daemon.peek().await
            && !is_socks_proxy(cfg.proxy.as_deref())
            && let Err(e) = self.apply_globals(&daemon.rpc, cfg).await
        {
            warn!("aria2 global options not applied: {e}");
        }
    }

    async fn run(&self, job: Job, ctx: EngineCtx) -> Result<JobDone, JobError> {
        if is_socks_proxy(ctx.cfg.proxy.as_deref()) {
            // Going direct would expose the address the proxy is meant to hide.
            return Err(JobError::Fatal(
                "aria2 does not support SOCKS proxies; use an http:// proxy for direct and torrent downloads"
                    .into(),
            ));
        }
        let daemon = self.daemon.get().await.map_err(|e| JobError::Retry(e.to_string()))?;
        // Must succeed: without it the download would bypass proxy and cap.
        self.apply_globals(&daemon.rpc, &ctx.cfg).await.map_err(map_rpc_err)?;

        // Local .torrent file: surface the display name as the job title.
        if job.kind == JobKind::Torrent
            && job.title.is_none()
            && let Ok(info) = torrent_info(Path::new(&job.url))
            && !info.name.is_empty()
        {
            ctx.send_patch(&job.id, JobPatch { title: Some(info.name), ..Default::default() });
        }

        let gid = self.reattach_or_add(&daemon.rpc, &job, &ctx.cfg).await?;
        self.track(&job, &gid, &ctx);
        // An earlier start of it may have had another one.
        if let Err(e) = daemon.rpc.limit(&gid, job.speed_limit).await {
            warn!("job {}: speed limit not applied: {e}", job.short_id());
        }
        let result = self.follow(&daemon, &job, gid, &ctx).await;
        lock(&self.active_gids).remove(&job.id);
        result
    }

    async fn set_limit(&self, job: &Job) -> bool {
        let gid = lock(&self.active_gids).get(&job.id).cloned();
        match (gid, self.daemon.peek().await) {
            (Some(gid), Some(daemon)) => daemon.rpc.limit(&gid, job.speed_limit).await.is_ok(),
            _ => false,
        }
    }

    async fn remove(&self, job: &Job) {
        let mut gids: Vec<String> = lock(&self.active_gids).get(&job.id).cloned().into_iter().collect();
        gids.extend(job.external_id.clone().filter(|g| !gids.contains(g)));
        if gids.is_empty() {
            return;
        }
        // Started if necessary: the saved session would revive the download.
        let Ok(daemon) = self.daemon.get().await else { return };
        for gid in &gids {
            if let Ok(status) = daemon.rpc.tell_status(gid).await {
                for child in followed_by(&status) {
                    daemon.rpc.forget(child).await;
                }
            }
            daemon.rpc.forget(gid).await;
        }
        let _ = daemon.rpc.save_session().await;
    }

    async fn shutdown(&self) {
        if let Some(daemon) = self.daemon.peek().await {
            daemon.shutdown().await;
        }
    }
}
