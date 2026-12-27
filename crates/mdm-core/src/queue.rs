use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::config::Config;
use crate::db::{Db, Place};
use crate::engine::{Engine, EngineCtx, JobDone, JobError, RunnerMsg, RunnerTx};
use crate::error::{Error, Result};
use crate::events::Event;
use crate::deliver::{self, split_name};
use crate::model::{EngineKind, Job, JobKind, JobPatch, JobState, now_millis};
use crate::parts::Parts;
use crate::security::{cookie_file, normalize_url, safe_file_name, write_private};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct NewJobReq {
    pub url: String,
    /// Auto-detects when None.
    pub kind: Option<JobKind>,
    /// Engine format selector (yt-dlp `-f`), default "best".
    pub format: Option<String>,
    /// Torrent file selection (1-based indices into the .torrent metadata).
    #[serde(default)]
    pub select_files: Option<Vec<i64>>,
    /// Overrides cfg.output_dir.
    pub output_dir: Option<PathBuf>,
    /// Netscape-format cookie content passed from the browser extension or user.
    #[serde(default)]
    pub cookies: Option<String>,
    /// Optional filename or display title (from extension or user).
    #[serde(default)]
    pub title: Option<String>,
    /// Add without starting ("download later").
    #[serde(default)]
    pub paused: bool,
    /// Refuse with [`Error::Duplicate`] what is already there. Without it, a
    /// second copy is downloaded.
    #[serde(default)]
    pub check_duplicate: bool,
}

enum Cmd {
    Pause { id: String, reply: oneshot::Sender<Result<()>> },
    Resume { id: String, reply: oneshot::Sender<Result<()>> },
    Remove { id: String, reply: oneshot::Sender<Result<()>> },
    Limit { id: String, speed: i64, reply: oneshot::Sender<Result<()>> },
    Wake,
    Shutdown { reply: oneshot::Sender<()> },
}

struct Inner {
    db: Db,
    cfg: RwLock<Config>,
    engines: HashMap<EngineKind, Arc<dyn Engine>>,
    events: broadcast::Sender<Event>,
    runner_tx: RunnerTx,
    cmd_tx: mpsc::UnboundedSender<Cmd>,
}

/// Owned cloneable handle to the queue.
#[derive(Clone)]
pub struct Queue {
    inner: Arc<Inner>,
}

impl Queue {
    /// Builds the queue, demotes stale running rows from prior sessions, and
    /// starts the async manager loop.
    pub fn new(cfg: Config, engines: Vec<Arc<dyn Engine>>) -> Result<Arc<Queue>> {
        let db = Db::open_default()?;
        Self::new_with_db(cfg, engines, db)
    }

    pub fn new_with_db(cfg: Config, engines: Vec<Arc<dyn Engine>>, db: Db) -> Result<Arc<Queue>> {
        let stale = db.reset_stale_running()?;
        if stale > 0 {
            info!("resumed {stale} unfinished job(s) from previous session");
        }
        remove_orphaned_cookies(&db);

        let mut map = HashMap::new();
        for e in engines {
            map.insert(e.engine_kind(), e);
        }
        for k in [EngineKind::Ytdlp, EngineKind::Aria2] {
            if !map.contains_key(&k) {
                return Err(Error::Engine(format!("engine '{}' not registered", k.as_str())));
            }
        }

        let (events, _) = broadcast::channel::<Event>(256);
        let (runner_tx, mut runner_rx) = mpsc::unbounded_channel::<RunnerMsg>();
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Cmd>();

        let inner = Arc::new(Inner {
            db,
            cfg: RwLock::new(cfg),
            engines: map,
            events,
            runner_tx,
            cmd_tx,
        });

        let state = ManagerShared {
            inner: inner.clone(),
            running: HashMap::new(),
            removals: HashSet::new(),
            restarts: HashSet::new(),
            idle: false,
        };
        tokio::spawn(async move {
            manager_loop(state, &mut runner_rx, &mut cmd_rx).await;
        });

        Ok(Arc::new(Queue { inner }))
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    pub fn config(&self) -> Config {
        self.inner.config()
    }

    /// Hot-swaps the in-memory config (settings page); callers persist to
    /// disk separately.
    pub fn replace_config(&self, cfg: Config) {
        *self.inner.cfg.write().unwrap_or_else(|e| e.into_inner()) = cfg;
    }

    /// Push a swapped config to engines that own long-lived state (aria2
    /// globals). Per-run engines pick `ctx.cfg` up automatically.
    pub async fn notify_engines(&self, cfg: &Config) {
        for e in self.inner.engines.values() {
            e.update_config(cfg).await;
        }
    }

    pub fn db(&self) -> &Db {
        &self.inner.db
    }

    pub fn add(&self, mut req: NewJobReq) -> Result<Job> {
        req.url = normalize_url(&req.url)?;
        if req.output_dir.as_ref().is_some_and(|d| !d.is_absolute()) {
            return Err(Error::Invalid("output_dir must be an absolute path".into()));
        }
        let kind = req.kind.unwrap_or_else(|| {
            if let Some(ref fmt) = req.format {
                let f_low = fmt.to_ascii_lowercase();
                if f_low.contains("bestaudio")
                    || f_low.contains("audio")
                    || matches!(f_low.as_str(), "mp3" | "flac" | "m4a" | "opus" | "wav" | "aac" | "vorbis")
                {
                    return JobKind::Audio;
                }
            }
            if let Some(t) = req.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let detected = JobKind::detect(t);
                if detected != JobKind::Video {
                    return detected;
                }
            }
            JobKind::detect(&req.url)
        });

        // Ensure binaries, executables, packages and archives never route to media engines (yt-dlp/ffmpeg)
        let kind = match kind {
            JobKind::Video | JobKind::Audio => {
                let lower = req.url.to_ascii_lowercase();
                let path_part = lower.split('?').next().unwrap_or(&lower);
                let ext = path_part.rsplit('.').next().unwrap_or("");
                if matches!(
                    ext,
                    "exe" | "msi" | "apk" | "appimage" | "deb" | "rpm" | "dmg" | "pkg" | "bin" | "zip" | "7z" | "rar" | "tar" | "gz" | "iso"
                ) {
                    JobKind::Direct
                } else {
                    kind
                }
            }
            _ => kind,
        };

        let cfg = self.inner.config();
        let base_dir = req.output_dir.unwrap_or_else(|| cfg.output_dir.clone());
        let category = crate::model::category_for_with_title(&req.url, req.title.as_deref(), kind);
        let final_dir = if base_dir.ends_with(category) {
            base_dir
        } else {
            base_dir.join(category)
        };
        let initial_format = match kind {
            JobKind::Audio => {
                let raw_fmt = req.format.as_deref().unwrap_or("").trim().to_ascii_lowercase();
                let stripped = raw_fmt.strip_prefix("audio:").unwrap_or(&raw_fmt).trim();
                if matches!(stripped, "flac" | "mp3" | "m4a" | "opus" | "wav" | "aac" | "vorbis") {
                    stripped.to_string()
                } else if !cfg.ytdlp_audio_format.is_empty() && !matches!(cfg.ytdlp_audio_format.as_str(), "best" | "original") {
                    cfg.ytdlp_audio_format.clone()
                } else {
                    "mp3".into()
                }
            }
            _ => req.format.unwrap_or_else(|| "best".into()),
        };
        let mut job = Job::new(req.url, kind, final_dir, initial_format);
        if req.paused {
            job.state = JobState::Paused;
        }
        job.select_files = req.select_files.clone().filter(|l| !l.is_empty());
        if let Some(t) = req.title.clone().filter(|s| !s.trim().is_empty()) {
            job.title = Some(t.trim().to_string());
        }
        let same = self.inner.db.same_as(&job)?;
        if let Some(known) = already_there(&same) {
            if req.check_duplicate {
                return Err(Error::Duplicate(Box::new(known.clone())));
            }
            name_copy(&mut job, known, &same);
        }
        job.temp_dir = deliver::temp_dir_for(&job, &cfg);
        let _ = std::fs::create_dir_all(job.work_dir());

        if let Some(cookie_data) = req.cookies.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            // Only yt-dlp reads cookie jars; don't store secrets nobody uses.
            if job.engine == EngineKind::Ytdlp {
                let path = cookie_file(&job.id);
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                write_private(&path, cookie_data.as_bytes())?;
            }
        }

        job.position = self.inner.db.insert_job(&job).inspect_err(|_| forget_cookies(&job.id))?;
        let _ = self.inner.events.send(Event::JobUpdated { job: Box::new(job.clone()) });
        let _ = self.inner.cmd_tx.send(Cmd::Wake);
        Ok(job)
    }

    pub fn get(&self, id: &str) -> Result<Option<Job>> {
        self.inner.db.get_job(id)
    }

    pub fn list(&self, states: Option<&[JobState]>) -> Result<Vec<Job>> {
        self.inner.db.list_jobs(states)
    }

    pub fn list_page(
        &self,
        states: Option<&[JobState]>,
        limit: Option<u32>,
        offset: u32,
    ) -> Result<Vec<Job>> {
        self.inner.db.list_jobs_page(states, limit, offset)
    }

    pub async fn pause(&self, id: &str) -> Result<()> {
        self.cmd(|reply| Cmd::Pause { id: id.into(), reply }).await
    }

    pub async fn resume(&self, id: &str) -> Result<()> {
        self.cmd(|reply| Cmd::Resume { id: id.into(), reply }).await
    }

    pub async fn pause_all(&self) -> Result<usize> {
        let mut active = self.inner.db.list_jobs(Some(&[JobState::Running, JobState::Queued]))?;
        // Or a waiting one would start in the place of each that is stopped.
        active.sort_by_key(|j| j.state == JobState::Running);
        let mut count = 0;
        for j in active {
            if self.pause(&j.id).await.is_ok() {
                count += 1;
            }
        }
        Ok(count)
    }

    pub async fn resume_all(&self) -> Result<usize> {
        let mut paused_or_failed = self.inner.db.list_jobs(Some(&[JobState::Paused, JobState::Failed]))?;
        paused_or_failed.sort_by_key(|j| j.position);
        let mut count = 0;
        for j in paused_or_failed {
            if self.resume(&j.id).await.is_ok() {
                count += 1;
            }
        }
        Ok(count)
    }

    /// Give a waiting download another place in the queue.
    pub fn move_job(&self, id: &str, place: &Place) -> Result<()> {
        if !self.inner.db.move_queued(id, place)? {
            return Err(Error::Invalid("The queue has changed. Please try again.".into()));
        }
        let _ = self.inner.events.send(Event::QueueReordered);
        let _ = self.inner.cmd_tx.send(Cmd::Wake);
        Ok(())
    }

    pub async fn remove(&self, id: &str) -> Result<()> {
        self.cmd(|reply| Cmd::Remove { id: id.into(), reply }).await
    }

    /// Bytes per second for this download, 0 for no limit of its own. Also
    /// while it runs.
    pub async fn limit(&self, id: &str, speed: i64) -> Result<()> {
        if speed < 0 {
            return Err(Error::Invalid("The speed limit must not be negative.".into()));
        }
        self.cmd(|reply| Cmd::Limit { id: id.into(), speed, reply }).await
    }

    /// Which parts of an unfinished file are there. `None` when that is not
    /// known, as for small files and live streams.
    pub fn parts(&self, id: &str) -> Result<Option<Parts>> {
        let Some(job) = self.inner.db.get_job(id)? else { return Ok(None) };
        if job.state.is_terminal() {
            return Ok(None);
        }
        // Next to files of other downloads, it takes the name to tell.
        let name = job.title.as_deref().map(safe_file_name);
        let name = if job.temp_dir.is_some() { None } else { Some(name.unwrap_or_default()) };
        Ok(crate::parts::read(job.work_dir(), name.as_deref()))
    }

    /// Stop every job, then the engines. Interrupted jobs keep their `running`
    /// row and are picked up again on the next start.
    pub async fn shutdown(&self) {
        let (tx, rx) = oneshot::channel();
        let _ = self.inner.cmd_tx.send(Cmd::Shutdown { reply: tx });
        let _ = tokio::time::timeout(Duration::from_secs(6), rx).await;
        for e in self.inner.engines.values() {
            e.shutdown().await;
        }
    }

    async fn cmd(&self, mk: impl FnOnce(oneshot::Sender<Result<()>>) -> Cmd) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .cmd_tx
            .send(mk(tx))
            .map_err(|_| Error::Engine("queue manager stopped".into()))?;
        rx.await
            .map_err(|_| Error::Engine("queue manager dropped reply".into()))?
    }
}

impl Inner {
    fn config(&self) -> Config {
        self.cfg.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// The unfinished one of `same`, or one whose file still exists.
fn already_there(same: &[Job]) -> Option<&Job> {
    let on_disk = |j: &&Job| j.state == JobState::Done && j.output_path.as_ref().is_some_and(|p| p.exists());
    same.iter().find(|j| !j.state.is_terminal()).or_else(|| same.iter().find(on_disk))
}

/// Without a name of its own, a second copy would find the first file and be
/// "finished" at once, or be refused.
fn name_copy(job: &mut Job, known: &Job, same: &[Job]) {
    let mut n = same.iter().map(|j| j.copy.max(1)).max().unwrap_or(1) + 1;
    if job.kind == JobKind::Direct {
        let originals = same.iter().filter(|j| j.copy == 0).chain([known]);
        let there = originals.filter_map(|j| j.output_path.as_ref()?.file_name()).next().map(|n| n.to_string_lossy().into_owned());
        let Some(name) = job.title.clone().or(there).map(|n| safe_file_name(&n)) else { return };
        if !job.output_dir.join(&name).exists() {
            return;
        }
        let (stem, ext) = split_name(&name);
        while job.output_dir.join(format!("{stem} ({n}){ext}")).exists() {
            n += 1;
        }
        job.title = Some(format!("{stem} ({n}){ext}"));
    }
    job.copy = n;
}

fn forget_cookies(job_id: &str) {
    let _ = std::fs::remove_file(cookie_file(job_id));
}

/// Drop jars whose job is finished or gone (crash between the two steps).
/// Only files named like a job id are ours to delete.
fn remove_orphaned_cookies(db: &Db) {
    let Ok(entries) = std::fs::read_dir(crate::config::data_dir().join("cookies")) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        if uuid::Uuid::parse_str(id).is_err() {
            continue;
        }
        let needed = !matches!(db.get_job(id), Ok(None) | Ok(Some(Job { state: JobState::Done, .. })));
        if !needed {
            let _ = std::fs::remove_file(&path);
        }
    }
}

struct ManagerShared {
    inner: Arc<Inner>,
    running: HashMap<String, CancellationToken>,
    removals: HashSet<String>,
    /// Stopped only to go on with another speed limit.
    restarts: HashSet<String>,
    /// Last announced idle state, so `QueueIdle` fires once per transition.
    idle: bool,
}

impl ManagerShared {
    fn emit(&self, ev: Event) {
        let _ = self.inner.events.send(ev);
    }
}

async fn manager_loop(
    mut st: ManagerShared,
    runner_rx: &mut mpsc::UnboundedReceiver<RunnerMsg>,
    cmd_rx: &mut mpsc::UnboundedReceiver<Cmd>,
) {
    let mut tick = tokio::time::interval(Duration::from_millis(400));
    loop {
        tokio::select! {
            biased;
            msg = runner_rx.recv() => {
                match msg {
                    Some(RunnerMsg::Patch { job_id, patch }) => {
                        let mut patch = patch;
                        patch.id = job_id;
                        if let Ok(Some(job)) = st.inner.db.apply_patch(&patch) {
                            st.emit(Event::JobUpdated { job: Box::new(job) });
                        }
                    }
                    Some(RunnerMsg::Done { job_id, result }) => {
                        finalize(&mut st, &job_id, result);
                        admit(&mut st).await;
                    }
                    None => break, // runner channel closed -> queue dropped
                }
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(Cmd::Shutdown { reply }) => {
                        stop_running(&mut st, runner_rx).await;
                        let _ = reply.send(());
                        break;
                    }
                    Some(c) => handle_cmd(&mut st, c).await,
                    None => break,
                }
            }
            _ = tick.tick() => {
                admit(&mut st).await;
            }
        }
    }
    debug!("queue manager stopped");
}

/// Cancel all jobs and wait until their processes are really gone. A job that
/// completes in this window is still recorded; cancelled ones stay `running`.
async fn stop_running(st: &mut ManagerShared, runner_rx: &mut mpsc::UnboundedReceiver<RunnerMsg>) {
    for token in st.running.values() {
        token.cancel();
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !st.running.is_empty() {
        match tokio::time::timeout_at(deadline, runner_rx.recv()).await {
            Ok(Some(RunnerMsg::Done { job_id, result: Err(_) })) if !st.removals.contains(&job_id) => {
                st.running.remove(&job_id);
            }
            Ok(Some(RunnerMsg::Done { job_id, result })) => finalize(st, &job_id, result),
            Ok(Some(RunnerMsg::Patch { .. })) => {}
            Ok(None) => break,
            Err(_) => {
                warn!("{} job(s) did not stop in time", st.running.len());
                break;
            }
        }
    }
}

fn resolve_engine(st: &ManagerShared, job: &Job) -> Arc<dyn Engine> {
    let kind = EngineKind::from_job_kind(job.kind);
    st.inner.engines[&kind].clone()
}

async fn admit(st: &mut ManagerShared) {
    let max = st.inner.config().max_concurrent.max(1) as usize;
    while st.running.len() < max {
        let job = match st.inner.db.claim_next_queued() {
            Ok(Some(j)) => j,
            Ok(None) => break,
            Err(e) => {
                warn!("claim_next_queued failed: {e}");
                break;
            }
        };

        let engine = resolve_engine(st, &job);
        let token = CancellationToken::new();
        st.running.insert(job.id.clone(), token.clone());
        let ctx = EngineCtx {
            cfg: st.inner.config(),
            cancel: token,
            runner_tx: st.inner.runner_tx.clone(),
            events: st.inner.events.clone(),
        };
        debug!("starting job {} via {}", job.short_id(), job.engine.as_str());
        let runner_tx = st.inner.runner_tx.clone();
        let job_id = job.id.clone();
        let main_dir = st.inner.config().output_dir;
        tokio::spawn(async move {
            let mut result = engine.run(job.clone(), ctx).await;
            if let Ok(done) = &mut result {
                let found = done.output_path.clone();
                match tokio::task::spawn_blocking(move || deliver::deliver(&job, &main_dir, found)).await {
                    Ok(Ok(Some(at))) => (done.output_path, done.output_dir) = (Some(at.path), Some(at.dir)),
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => warn!("{e}"),
                    Err(e) => warn!("moving a finished file: {e}"),
                }
            }
            let _ = runner_tx.send(RunnerMsg::Done { job_id, result });
        });
    }

    let idle = st.running.is_empty() && st.inner.db.count_queued().unwrap_or(0) == 0;
    if idle && !st.idle {
        st.emit(Event::QueueIdle);
    }
    st.idle = idle;
}

fn finalize(st: &mut ManagerShared, job_id: &str, result: std::result::Result<JobDone, JobError>) {
    st.running.remove(job_id);
    let removal_requested = st.removals.remove(job_id);
    let restart = st.restarts.remove(job_id);

    if removal_requested {
        if let Ok(Some(job)) = st.inner.db.get_job(job_id) {
            let engine = resolve_engine(st, &job);
            tokio::spawn(async move {
                engine.remove(&job).await;
                let _ = tokio::task::spawn_blocking(move || deliver::discard(&job)).await;
            });
        }
        delete_and_emit(st, job_id);
        return;
    }

    match result {
        Ok(done) => {
            let mut patch = JobPatch::for_id(job_id, JobState::Done);
            patch.progress = Some(100.0);
            patch.output_path = done.output_path;
            patch.output_dir = done.output_dir;
            patch.title = done.title;
            patch.clear_error = true;
            apply_and_emit(st, patch);
            forget_cookies(job_id);
        }
        Err(JobError::Cancelled) => {
            if let Ok(Some(job)) = st.inner.db.get_job(job_id)
                && job.state == JobState::Running
            {
                let next = if restart { JobState::Queued } else { JobState::Paused };
                apply_and_emit(st, JobPatch::for_id(job_id, next));
            }
        }
        Err(err) => {
            let retries = st
                .inner
                .db
                .get_job(job_id)
                .ok()
                .flatten()
                .map(|j| j.retries)
                .unwrap_or(0);
            let max = st.inner.config().max_retries as i64;
            let msg = err.message();
            match err {
                JobError::Retry(_) if retries < max => {
                    warn!("job {job_id} retryable: {msg} (attempt {}/{})", retries + 1, max);
                    let mut patch = JobPatch::for_id(job_id, JobState::Queued);
                    let backoff_secs: u64 =
                        30u64.saturating_mul(1 << (retries as u32).min(4)).min(600);
                    patch.retry_at = Some(Some(now_millis() + backoff_secs as i64 * 1000));
                    patch.bump_retries = true;
                    patch.error = Some(msg);
                    apply_and_emit(st, patch);
                }
                other => {
                    warn!("job {job_id} failed permanently: {}", other.message());
                    let mut patch = JobPatch::for_id(job_id, JobState::Failed);
                    patch.error = Some(other.message().chars().take(600).collect());
                    apply_and_emit(st, patch);
                }
            }
        }
    }
}

fn delete_and_emit(st: &mut ManagerShared, job_id: &str) {
    if let Err(e) = st.inner.db.delete_job(job_id) {
        warn!("db delete failed: {e}");
    }
    forget_cookies(job_id);
    st.emit(Event::JobRemoved { id: job_id.into() });
}

fn apply_and_emit(st: &mut ManagerShared, patch: JobPatch) {
    match st.inner.db.apply_patch(&patch) {
        Ok(Some(job)) => st.emit(Event::JobUpdated { job: Box::new(job) }),
        Ok(None) => {}
        Err(e) => warn!("db patch failed: {e}"),
    }
}

async fn handle_cmd(st: &mut ManagerShared, cmd: Cmd) {
    match cmd {
        Cmd::Wake => admit(st).await,
        Cmd::Shutdown { .. } => unreachable!("handled by manager_loop"),
        Cmd::Pause { id, reply } => {
            let result = pause(st, &id).await;
            let _ = reply.send(result);
        }
        Cmd::Resume { id, reply } => {
            let result = resume(st, &id);
            let ok = result.is_ok();
            let _ = reply.send(result);
            if ok {
                admit(st).await;
            }
        }
        Cmd::Limit { id, speed, reply } => {
            let result = limit(st, &id, speed).await;
            let _ = reply.send(result);
        }
        Cmd::Remove { id, reply } => {
            let result = remove(st, &id).await;
            let ok = result.is_ok();
            let _ = reply.send(result);
            if ok {
                admit(st).await;
            }
        }
    }
}

async fn pause(st: &mut ManagerShared, id: &str) -> Result<()> {
    let job = st
        .inner
        .db
        .get_job(id)?
        .ok_or_else(|| Error::Engine(format!("job {id} not found")))?;
    match job.state {
        JobState::Running => {
            if let Some(token) = st.running.get(id) {
                token.cancel();
                st.restarts.remove(id);
            } else {
                warn!("pause: job {id} running without registry entry; demoting");
                apply_and_emit(st, JobPatch::for_id(id, JobState::Paused));
            }
        }
        JobState::Queued => {
            apply_and_emit(st, JobPatch::for_id(id, JobState::Paused));
        }
        _ => {}
    }
    Ok(())
}

async fn limit(st: &mut ManagerShared, id: &str, speed: i64) -> Result<()> {
    let mut job = st.inner.db.get_job(id)?.ok_or_else(|| Error::Engine(format!("job {id} not found")))?;
    if job.speed_limit == speed {
        return Ok(());
    }
    apply_and_emit(st, JobPatch { id: id.into(), speed_limit: Some(speed), ..Default::default() });
    job.speed_limit = speed;
    if let Some(token) = st.running.get(id).filter(|t| !t.is_cancelled()).cloned()
        && !resolve_engine(st, &job).set_limit(&job).await
    {
        st.restarts.insert(id.to_string());
        token.cancel();
    }
    Ok(())
}

fn resume(st: &mut ManagerShared, id: &str) -> Result<()> {
    let job = st
        .inner
        .db
        .get_job(id)?
        .ok_or_else(|| Error::Engine(format!("job {id} not found")))?;
    match job.state {
        JobState::Paused | JobState::Failed => {
            let mut patch = JobPatch::for_id(id, JobState::Queued);
            patch.retries = Some(0);
            patch.retry_at = Some(None);
            patch.clear_error = true;
            apply_and_emit(st, patch);
            Ok(())
        }
        _ => Err(Error::Engine(format!(
            "job {} is {} (not resumable)",
            job.short_id(),
            job.state.as_str()
        ))),
    }
}

async fn remove(st: &mut ManagerShared, id: &str) -> Result<()> {
    let job = st
        .inner
        .db
        .get_job(id)?
        .ok_or_else(|| Error::Engine(format!("job {id} not found")))?;

    if let Some(token) = st.running.get(id) {
        // Still owned by its runner: cancel, and let `finalize` clean up the
        // engine side and the row once the runner has let go.
        st.removals.insert(id.to_string());
        token.cancel();
    } else {
        let engine = resolve_engine(st, &job);
        engine.remove(&job).await;
        tokio::task::spawn_blocking(move || deliver::discard(&job));
        delete_and_emit(st, id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestEngine {
        kind: EngineKind,
        removed: Arc<AtomicBool>,
    }

    #[async_trait]
    impl Engine for TestEngine {
        fn engine_kind(&self) -> EngineKind {
            self.kind
        }

        async fn run(&self, _job: Job, ctx: EngineCtx) -> std::result::Result<JobDone, JobError> {
            let _ = ctx.cancel.cancelled().await;
            Err(JobError::Cancelled)
        }

        async fn remove(&self, _job: &Job) {
            self.removed.store(true, Ordering::SeqCst);
        }
    }

    fn tmp_db(tag: &str) -> Db {
        let mut name = format!("mdm_queue_test_{}_", tag);
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        name.push_str(&seed.to_string());
        Db::open(&std::env::temp_dir().join(name)).unwrap()
    }

    #[tokio::test]
    async fn remove_paused_or_queued_invokes_engine_remove() {
        let db = tmp_db("paused_remove");
        let removed_ytdlp = Arc::new(AtomicBool::new(false));
        let removed_aria2 = Arc::new(AtomicBool::new(false));

        let e1 = Arc::new(TestEngine {
            kind: EngineKind::Ytdlp,
            removed: removed_ytdlp.clone(),
        });
        let e2 = Arc::new(TestEngine {
            kind: EngineKind::Aria2,
            removed: removed_aria2.clone(),
        });

        let cfg = Config { max_concurrent: 0, output_dir: test_out(), ..Config::default() }; // Prevent auto-admitting so it stays queued
        let q = Queue::new_with_db(cfg, vec![e1, e2], db).unwrap();

        let job = q
            .add(NewJobReq {
                url: "https://example.com/file.zip".into(),
                kind: Some(JobKind::Direct),
                format: None,
                select_files: None,
                output_dir: None,
                cookies: None,
                title: None,
                paused: false,
                check_duplicate: false,
            })
            .unwrap();
        let job_id = job.id;

        // Ensure job exists
        assert!(q.get(&job_id).unwrap().is_some());

        // Remove the queued job
        q.remove(&job_id).await.unwrap();

        // Verify engine.remove was called
        assert!(removed_aria2.load(Ordering::SeqCst));
        // Verify job is removed from queue/db
        assert!(q.get(&job_id).unwrap().is_none());
    }

    #[tokio::test]
    async fn remove_running_job_stops_and_removes_from_engine() {
        let db = tmp_db("running_remove");
        let removed_ytdlp = Arc::new(AtomicBool::new(false));
        let removed_aria2 = Arc::new(AtomicBool::new(false));

        let e1 = Arc::new(TestEngine {
            kind: EngineKind::Ytdlp,
            removed: removed_ytdlp.clone(),
        });
        let e2 = Arc::new(TestEngine {
            kind: EngineKind::Aria2,
            removed: removed_aria2.clone(),
        });

        let cfg = Config { max_concurrent: 1, output_dir: test_out(), ..Config::default() };
        let q = Queue::new_with_db(cfg, vec![e1, e2], db).unwrap();

        let job = q
            .add(NewJobReq {
                url: "https://example.com/video.mp4".into(),
                kind: Some(JobKind::Video),
                format: None,
                select_files: None,
                output_dir: None,
                cookies: None,
                title: None,
                paused: false,
                check_duplicate: false,
            })
            .unwrap();
        let job_id = job.id;

        // Wait briefly for job to be admitted and start running
        tokio::time::sleep(Duration::from_millis(50)).await;

        // Remove the running job
        q.remove(&job_id).await.unwrap();

        // The runner is cancelled first; finalize then cleans up.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(removed_ytdlp.load(Ordering::SeqCst));
        assert!(q.get(&job_id).unwrap().is_none());
    }

    /// Finishes, fails or hangs depending on the URL.
    struct ScriptedEngine(EngineKind);

    #[async_trait]
    impl Engine for ScriptedEngine {
        fn engine_kind(&self) -> EngineKind {
            self.0
        }

        async fn run(&self, job: Job, ctx: EngineCtx) -> std::result::Result<JobDone, JobError> {
            if let Some((_, name)) = job.url.split_once("saves-as=") {
                assert!(job.work_dir().parent().unwrap().ends_with("Temp"), "{:?}", job.temp_dir);
                let path = job.work_dir().join(name);
                std::fs::write(&path, "x").unwrap();
                return Ok(JobDone { output_path: Some(path), ..Default::default() });
            }
            if job.url.contains("ok") {
                return Ok(JobDone::default());
            }
            if job.url.contains("flaky") {
                return Err(JobError::Retry("try again".into()));
            }
            ctx.cancel.cancelled().await;
            tokio::time::sleep(Duration::from_millis(80)).await;
            Err(JobError::Cancelled)
        }
    }

    fn scripted(tag: &str) -> Arc<Queue> {
        let engines: Vec<Arc<dyn Engine>> = vec![
            Arc::new(ScriptedEngine(EngineKind::Ytdlp)),
            Arc::new(ScriptedEngine(EngineKind::Aria2)),
        ];
        let cfg = Config { output_dir: test_out(), ..Config::default() };
        Queue::new_with_db(cfg, engines, tmp_db(tag)).unwrap()
    }

    fn test_out() -> PathBuf {
        std::env::temp_dir().join("mdm_queue_test_out")
    }

    fn req(url: &str) -> NewJobReq {
        NewJobReq {
            url: url.into(),
            kind: Some(JobKind::Video),
            format: None,
            select_files: None,
            output_dir: Some(std::env::temp_dir().join("mdm_queue_test_out")),
            cookies: None,
            title: None,
            paused: false,
            check_duplicate: false,
        }
    }

    async fn wait_state(q: &Queue, id: &str, want: JobState) -> Job {
        for _ in 0..100 {
            let job = q.get(id).unwrap().unwrap();
            if job.state == want {
                return job;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("job never became {want:?}: {:?}", q.get(id).unwrap());
    }

    #[tokio::test]
    async fn hostile_requests_are_refused() {
        let q = scripted("hostile");
        assert!(q.add(req("--exec=calc.exe & rem :")).is_err());
        assert!(q.add(req("file:///c:/windows/win.ini")).is_err());
        let relative = NewJobReq { output_dir: Some("../up".into()), ..req("https://a.com/ok") };
        assert!(q.add(relative).is_err());
        assert!(q.list(None).unwrap().is_empty());
    }

    #[tokio::test]
    async fn paused_jobs_never_start_until_resumed() {
        let q = scripted("later");
        let job = q.add(NewJobReq { paused: true, ..req("https://a.com/ok") }).unwrap();
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(q.get(&job.id).unwrap().unwrap().state, JobState::Paused);
        q.resume(&job.id).await.unwrap();
        wait_state(&q, &job.id, JobState::Done).await;
    }

    #[tokio::test]
    async fn finished_files_are_in_the_folder_for_their_type() {
        let q = scripted("sorted");
        let dir = std::env::temp_dir().join(format!("mdm_sorted_{}", uuid::Uuid::new_v4()));
        let run = async |url: &str, kind| {
            let new = NewJobReq { kind: Some(kind), output_dir: Some(dir.clone()), ..req(url) };
            let job = wait_state(&q, &q.add(new).unwrap().id, JobState::Done).await;
            let path = job.output_path.unwrap();
            assert!(path.is_file());
            assert_eq!(path.parent(), Some(&*job.output_dir));
            path.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/")
        };
        // Only the server knew the name.
        assert_eq!(run("https://a.com/get/1#saves-as=report", JobKind::Direct).await, "Miscellaneous/report");
        assert_eq!(run("https://a.com/view.php?saves-as=film.mp4", JobKind::Video).await, "Videos/film.mp4");
        assert_eq!(run("https://a.com/track?saves-as=song.mp3", JobKind::Video).await, "Audios/song.mp3");
        assert_eq!(run("https://a.com/a.pdf?saves-as=all.7z", JobKind::Direct).await, "Compress/all.7z");
        // Another file with this name stays.
        assert_eq!(run("https://b.com/a.pdf?saves-as=all.7z", JobKind::Direct).await, "Compress/all (2).7z");
        assert_eq!(run("https://a.com/x?saves-as=setup.exe", JobKind::Direct).await, "Miscellaneous/setup.exe");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn unfinished_files_go_with_the_job() {
        let q = scripted("temp");
        let job = q.add(req("https://a.com/hangs.zip")).unwrap();
        let temp = job.temp_dir.clone().unwrap();
        assert!(temp.starts_with(test_out().join("Temp")));
        std::fs::write(temp.join("hangs.zip"), "half").unwrap();
        wait_state(&q, &job.id, JobState::Running).await;
        // It is still there after a pause, and goes when the job goes.
        q.pause(&job.id).await.unwrap();
        wait_state(&q, &job.id, JobState::Paused).await;
        assert!(temp.join("hangs.zip").exists());
        q.remove(&job.id).await.unwrap();
        for _ in 0..50 {
            if !temp.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        panic!("{} is still there", temp.display());
    }

    #[tokio::test]
    async fn a_new_speed_limit_starts_the_download_again() {
        let q = scripted("limit");
        let job = q.add(req("https://a.com/hangs")).unwrap();
        wait_state(&q, &job.id, JobState::Running).await;
        let mut events = q.subscribe_events();
        q.limit(&job.id, 5000).await.unwrap();
        let mut seen = Vec::new();
        while !seen.contains(&JobState::Queued) {
            match tokio::time::timeout(Duration::from_secs(5), events.recv()).await.unwrap().unwrap() {
                Event::JobUpdated { job } => {
                    assert_eq!(job.speed_limit, 5000);
                    seen.push(job.state);
                }
                _ => continue,
            }
        }
        assert!(!seen.contains(&JobState::Paused), "{seen:?}");
        wait_state(&q, &job.id, JobState::Running).await;
        // A pause right after it is a pause.
        q.limit(&job.id, 0).await.unwrap();
        q.pause(&job.id).await.unwrap();
        wait_state(&q, &job.id, JobState::Paused).await;
        assert!(q.limit(&job.id, -1).await.is_err());
        assert!(q.limit("nobody", 1).await.is_err());
        q.remove(&job.id).await.unwrap();
    }

    #[tokio::test]
    async fn the_same_file_twice() {
        let q = scripted("twice");
        let dir = std::env::temp_dir().join(format!("mdm_twice_{}", uuid::Uuid::new_v4()));
        let ask = |url: &str, kind| NewJobReq {
            kind: Some(kind),
            output_dir: Some(dir.clone()),
            check_duplicate: true,
            ..req(url)
        };
        let known = |r: Result<Job>| match r {
            Err(Error::Duplicate(job)) => job.id,
            other => panic!("{other:?}"),
        };
        // Still on its way, under another address.
        let video = q.add(ask("https://youtu.be/dQw4w9WgXcQ", JobKind::Video)).unwrap();
        assert_eq!(known(q.add(ask("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=3", JobKind::Video))), video.id);
        assert!(q.add(ask("https://youtu.be/dQw4w9WgXcQ", JobKind::Audio)).is_ok(), "only the sound is something else");

        // Finished, and the file is there.
        let first = q.add(ask("https://a.com/ok.zip", JobKind::Direct)).unwrap();
        wait_state(&q, &first.id, JobState::Done).await;
        let path = first.output_dir.join("ok.zip");
        std::fs::create_dir_all(&first.output_dir).unwrap();
        q.db().apply_patch(&JobPatch { id: first.id.clone(), output_path: Some(path.clone()), ..Default::default() }).unwrap();
        assert!(!path.exists());
        assert!(q.add(ask("https://a.com/ok.zip", JobKind::Direct)).is_ok(), "the file was deleted");
        std::fs::write(&path, "x").unwrap();
        assert!(q.list(None).unwrap().iter().any(|j| j.id == known(q.add(ask("https://a.com/ok.zip", JobKind::Direct)))));

        // Again on purpose: with a name of its own.
        std::fs::write(first.output_dir.join("ok (3).zip"), "x").unwrap();
        let again = NewJobReq { check_duplicate: false, ..ask("https://a.com/ok.zip", JobKind::Direct) };
        assert_eq!(q.add(again.clone()).unwrap().title.as_deref(), Some("ok (2).zip"));
        assert_eq!(q.add(again).unwrap().title.as_deref(), Some("ok (4).zip"));
        let again = q.add(NewJobReq { check_duplicate: false, ..ask("https://youtu.be/dQw4w9WgXcQ", JobKind::Video) }).unwrap();
        assert_eq!(again.copy, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn retryable_failures_are_requeued_with_backoff() {
        let q = scripted("flaky");
        let job = q.add(req("https://a.com/flaky")).unwrap();
        for _ in 0..100 {
            if q.get(&job.id).unwrap().unwrap().retries == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let job = q.get(&job.id).unwrap().unwrap();
        assert_eq!((job.state, job.retries), (JobState::Queued, 1));
        assert!(job.retry_at.unwrap() > now_millis() + 20_000);
    }

    #[tokio::test]
    async fn shutdown_waits_for_runners_and_keeps_jobs_resumable() {
        let q = scripted("shutdown");
        let job = q.add(req("https://a.com/hang")).unwrap();
        wait_state(&q, &job.id, JobState::Running).await;
        let t = std::time::Instant::now();
        q.shutdown().await;
        assert!(t.elapsed() >= Duration::from_millis(80), "must wait for the runner");
        assert!(t.elapsed() < Duration::from_secs(3));
        assert_eq!(q.get(&job.id).unwrap().unwrap().state, JobState::Running);
        assert_eq!(q.db().reset_stale_running().unwrap(), 1);
    }

    #[tokio::test]
    async fn idle_is_announced_once() {
        let q = scripted("idle");
        let mut rx = q.subscribe_events();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let mut idle = 0;
        while let Ok(ev) = rx.try_recv() {
            idle += matches!(ev, Event::QueueIdle) as u32;
        }
        assert!(idle <= 1, "got {idle} idle events");
    }

    #[tokio::test]
    async fn pause_all_and_resume_all_updates_jobs() {
        let db = tmp_db("pause_resume_all");
        let removed_ytdlp = Arc::new(AtomicBool::new(false));
        let removed_aria2 = Arc::new(AtomicBool::new(false));

        let e1 = Arc::new(TestEngine {
            kind: EngineKind::Ytdlp,
            removed: removed_ytdlp.clone(),
        });
        let e2 = Arc::new(TestEngine {
            kind: EngineKind::Aria2,
            removed: removed_aria2.clone(),
        });

        let cfg = Config { max_concurrent: 0, output_dir: test_out(), ..Config::default() }; // Keep queued
        let q = Queue::new_with_db(cfg, vec![e1, e2], db).unwrap();

        let job1 = q
            .add(NewJobReq {
                url: "https://example.com/f1.zip".into(),
                kind: Some(JobKind::Direct),
                format: None,
                select_files: None,
                output_dir: None,
                cookies: None,
                title: None,
                paused: false,
                check_duplicate: false,
            })
            .unwrap();

        let job2 = q
            .add(NewJobReq {
                url: "https://example.com/f2.zip".into(),
                kind: Some(JobKind::Direct),
                format: None,
                select_files: None,
                output_dir: None,
                cookies: None,
                title: None,
                paused: false,
                check_duplicate: false,
            })
            .unwrap();

        assert_eq!(q.get(&job1.id).unwrap().unwrap().state, JobState::Queued);
        assert_eq!(q.get(&job2.id).unwrap().unwrap().state, JobState::Queued);

        let paused_count = q.pause_all().await.unwrap();
        assert_eq!(paused_count, 2);

        assert_eq!(q.get(&job1.id).unwrap().unwrap().state, JobState::Paused);
        assert_eq!(q.get(&job2.id).unwrap().unwrap().state, JobState::Paused);

        let resumed_count = q.resume_all().await.unwrap();
        assert_eq!(resumed_count, 2);

        let s1 = q.get(&job1.id).unwrap().unwrap().state;
        let s2 = q.get(&job2.id).unwrap().unwrap().state;
        assert!(matches!(s1, JobState::Queued | JobState::Running));
        assert!(matches!(s2, JobState::Queued | JobState::Running));
    }
}
