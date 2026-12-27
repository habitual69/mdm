use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::events::EventTx;
use crate::model::{EngineKind, Job, JobPatch};

/// Outcome reported by an engine when a job run loop ends.
#[derive(Debug, Clone, Default)]
pub struct JobDone {
    pub output_path: Option<PathBuf>,
    /// Set by the queue when it moved the file to another folder.
    pub output_dir: Option<PathBuf>,
    pub title: Option<String>,
}

#[derive(Debug, Clone)]
pub enum JobError {
    /// User-initiated pause -> job lands in Paused (or Deleted on removal).
    Cancelled,
    /// Transient; queue will retry up to `max_retries` with backoff.
    Retry(String),
    /// Permanent; no retry.
    Fatal(String),
}

impl JobError {
    pub fn message(&self) -> String {
        match self {
            JobError::Cancelled => "cancelled".into(),
            JobError::Retry(m) => m.clone(),
            JobError::Fatal(m) => m.clone(),
        }
    }
}

/// Best-effort metadata before/at run start.
#[derive(Debug, Clone, Default)]
pub struct ResolveInfo {
    pub title: Option<String>,
    pub n_items: Option<u64>,
}

/// Per-job message stream back to the queue manager.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)] // short-lived messages, nearly all of them patches
pub enum RunnerMsg {
    Patch { job_id: String, patch: JobPatch },
    Done { job_id: String, result: std::result::Result<JobDone, JobError> },
}

pub type RunnerTx = tokio::sync::mpsc::UnboundedSender<RunnerMsg>;
pub type RunnerRx = tokio::sync::mpsc::UnboundedReceiver<RunnerMsg>;

/// What an engine needs to run one job.
#[derive(Clone)]
pub struct EngineCtx {
    pub cfg: Config,
    pub cancel: CancellationToken,
    pub runner_tx: RunnerTx,
    pub events: EventTx,
}

impl EngineCtx {
    /// A context without a queue behind it: drive an engine directly and read
    /// what it reports from the receiver.
    pub fn detached(cfg: Config) -> (EngineCtx, RunnerRx) {
        let (runner_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (events, _) = tokio::sync::broadcast::channel(16);
        (EngineCtx { cfg, cancel: CancellationToken::new(), runner_tx, events }, rx)
    }

    pub fn send_patch(&self, job_id: impl Into<String>, patch: JobPatch) {
        let _ = self.runner_tx.send(RunnerMsg::Patch { job_id: job_id.into(), patch });
    }
}

/// One binary-backed download engine (yt-dlp or aria2).
#[async_trait]
pub trait Engine: Send + Sync + 'static {
    fn engine_kind(&self) -> EngineKind;

    /// Best-effort metadata fetch; default returns nothing.
    async fn resolve(&self, _job: &Job, _ctx: &EngineCtx) -> Result<ResolveInfo> {
        Ok(ResolveInfo::default())
    }

    /// Live progress of one job to completion. Must observe `ctx.cancel`.
    async fn run(&self, job: Job, ctx: EngineCtx) -> std::result::Result<JobDone, JobError>;

    /// Adopt `job.speed_limit` for a running job. `false`: it has to be started
    /// again for that.
    async fn set_limit(&self, _job: &Job) -> bool {
        false
    }

    /// Best-effort kill while the job is running (used on job removal).
    async fn remove(&self, _job: &Job) {}

    /// Adopt configuration changes live (settings hot-swap). Default: no-op;
    /// engines that read a fresh config per run don't need this.
    async fn update_config(&self, _cfg: &Config) {}

    /// Queue stop, after every job was cancelled: shut engine-owned
    /// daemons/processes down.
    async fn shutdown(&self) {}
}

// ---------------------------------------------------------------------------
// Binary discovery
// ---------------------------------------------------------------------------

fn is_exec(p: &PathBuf) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match std::fs::metadata(p) {
            Ok(m) => m.is_file() && (m.permissions().mode() & 0o111 != 0),
            Err(_) => false,
        }
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
    }
}

fn candidates(name: &str, extra: Option<&[PathBuf]>, include_path: bool) -> Vec<PathBuf> {
    let exe_names: Vec<String> = if cfg!(windows) {
        vec![format!("{name}.exe"), name.to_string()]
    } else {
        vec![name.to_string()]
    };

    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(list) = extra {
        dirs.extend(list.iter().cloned());
    }
    if include_path
        && let Ok(path) = std::env::var("PATH") {
            dirs.extend(std::env::split_paths(&path));
        }

    let mut out = Vec::new();
    for d in dirs {
        for n in &exe_names {
            let p = d.join(n);
            if is_exec(&p) && !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

static PERM_PROBE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Check whether `dir` exists and is writable by the current user without racing.
/// The answer is remembered per directory: this runs on every binary lookup
/// and must not write to disk each time.
pub fn is_dir_writable(dir: &Path) -> bool {
    static KNOWN: Mutex<BTreeMap<PathBuf, bool>> = Mutex::new(BTreeMap::new());
    if !dir.is_dir() {
        return false;
    }
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&writable) = known.get(dir) {
        return writable;
    }
    let writable = probe_dir_writable(dir);
    known.insert(dir.to_path_buf(), writable);
    writable
}

fn probe_dir_writable(dir: &Path) -> bool {
    let seq = PERM_PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let test_file = dir.join(format!(".mdm_perm_{}_{}", std::process::id(), seq));
    if std::fs::write(&test_file, b"").is_ok() {
        let _ = std::fs::remove_file(&test_file);
        return true;
    }
    false
}

/// Locate an engine binary:
/// 1. Explicit `extra` dirs (`cfg.bin_dir`)
/// 2. Writable application `bin` dir (when installed into a user-writable dir)
/// 3. Application data bin dir (`~/.local/share/mdm/bin` or `%APPDATA%/mdm/bin`)
/// 4. Bundled directories relative to the executable & dev workspace roots
/// 5. System `PATH` as fallback only.
pub fn find_bin(name: &str, extra: Option<&[PathBuf]>) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let data_bin = crate::config::data_dir().join("bin");

    // 1. Add extra dirs from config (cfg.bin_dir)
    if let Some(list) = extra {
        dirs.extend(list.iter().cloned());
    }

    let mut bundled_dirs: Vec<PathBuf> = Vec::new();
    let mut writable_app_bin: Option<PathBuf> = None;

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent() {
            let app_bin = if dir.file_name().and_then(|n| n.to_str()) == Some("bin") {
                dir.to_path_buf()
            } else {
                dir.join("bin")
            };
            if is_dir_writable(&app_bin) {
                writable_app_bin = Some(app_bin);
            }

            bundled_dirs.push(dir.to_path_buf());
            bundled_dirs.push(dir.join("bin"));
            bundled_dirs.push(dir.join("resources").join("bin"));
            bundled_dirs.push(dir.join("resources"));
            // If running in development (target/debug or target/release), also inspect the workspace
            if let Some(target_dir) = dir.parent()
                && let Some(ws_root) = target_dir.parent() {
                    bundled_dirs.push(ws_root.join("mdm-app").join("bin"));
                }
        }

    // 2. If app bin dir is writable (effective_bin_dir updates go there), check it first
    if let Some(app_bin) = writable_app_bin {
        dirs.push(app_bin);
    }

    // 3. User data directory (~/.local/share/mdm/bin or %APPDATA%/mdm/bin)
    //    Checked before read-only bundled dirs so user/auto-updates override bundled binaries.
    dirs.push(data_bin);

    // 4. Bundled & workspace fallback directories
    for d in bundled_dirs {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }

    // Check application-managed and bundled directories first (NO system PATH)
    if let Some(found) = candidates(name, Some(&dirs), false).into_iter().next() {
        return Some(found);
    }

    // 5. Fallback to system PATH only if no bundled or user-installed binary was found
    candidates(name, None, true).into_iter().next()
}

/// Locate a JavaScript runtime (node, bun, deno, quickjs) needed by yt-dlp to solve
/// YouTube signature and player challenges.
pub fn find_js_runtime() -> Option<PathBuf> {
    // 1. Check for bundled or installed JS runtimes (node, bun, deno, quickjs)
    for js in ["node", "deno", "bun", "qjs"] {
        if let Some(p) = find_bin(js, None) {
            return Some(p);
        }
    }

    // 2. Check helper bin directory with platform extension
    let mdm_node = if cfg!(windows) {
        crate::config::data_dir().join("bin/node.exe")
    } else {
        crate::config::data_dir().join("bin/node")
    };
    if mdm_node.is_file() {
        return Some(mdm_node);
    }

    // 3. Scan user environments (NVM, fnm, asdf, bun, deno)
    if let Some(home) = dirs::home_dir() {
        let nvm_pattern = home.join(".nvm/versions/node");
        if let Ok(entries) = std::fs::read_dir(&nvm_pattern) {
            for entry in entries.flatten() {
                let candidate = if cfg!(windows) {
                    entry.path().join("bin").join("node.exe")
                } else {
                    entry.path().join("bin").join("node")
                };
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        let common = [
            home.join(".fnm/current/bin/node"),
            home.join(".fnm/current/bin/node.exe"),
            home.join(".asdf/shims/node"),
            home.join(".bun/bin/bun"),
            home.join(".bun/bin/bun.exe"),
            home.join(".deno/bin/deno"),
            home.join(".deno/bin/deno.exe"),
            home.join(".local/bin/node"),
            PathBuf::from("/usr/local/bin/node"),
            PathBuf::from("/usr/bin/node"),
            PathBuf::from(r"C:\Program Files\nodejs\node.exe"),
            PathBuf::from(r"C:\Program Files (x86)\nodejs\node.exe"),
        ];
        for c in common {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

pub fn bin_path(name: &str, cfg: &Config) -> Result<PathBuf> {
    let extra: Option<Vec<PathBuf>> = cfg.bin_dir.as_ref().map(|d| vec![d.clone()]);
    find_bin(name, extra.as_deref()).ok_or_else(|| Error::BinMissing {
        name: name.to_string(),
        hint: format!(
            "not on PATH and not in {}; install it (e.g. `mdm doctor` shows how) or set bin_dir in config",
            cfg.bin_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "any bin_dir".into())
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writable_dir_probe_works_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("mdm_writable_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!is_dir_writable(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(is_dir_writable(&dir));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bin_path_prefers_configured_extra_dir() {
        let dir = std::env::temp_dir().join(format!("mdm_findbin_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin_name = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" };
        let fake = dir.join(bin_name);
        std::fs::write(&fake, b"stub").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&fake).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&fake, perms).unwrap();
        }
        let cfg = Config { bin_dir: Some(dir.clone()), ..Config::default() };
        let resolved = bin_path("yt-dlp", &cfg).unwrap();
        assert_eq!(resolved, fake);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
