//! yt-dlp engine: spawn the extractor, stream progress, kill cleanly on cancel.

#[cfg(windows)]
mod certs;
mod parse;
mod runner;
mod signal;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use mdm_core::{
    bin_path, cookie_file, is_socks_proxy, Config, Engine, EngineCtx, EngineKind, Job, JobDone,
    JobError, JobPatch, JobState, Result,
};
use tokio::io::AsyncReadExt;
use tracing::{debug, warn};

pub struct Ytdlp {
    bin: Option<PathBuf>,
    /// job_id -> yt-dlp child pid (for out-of-band kills on remove()).
    children: Mutex<HashMap<String, u32>>,
}

/// Errors that will not get better by retrying.
const FATAL_PATTERNS: [&str; 6] = [
    "Unsupported URL",
    "not a valid URL",
    "Private video",
    "Sign in to confirm",
    "HTTP Error 404",
    "HTTP Error 403",
];

fn is_fatal(msg: &str) -> bool {
    FATAL_PATTERNS.iter().any(|p| msg.contains(p))
}

/// Puts a sentence people understand before an error about the proxy: the one
/// from the settings, or the one of the system, often an ad blocker or a virus
/// scanner. The original text follows on the next line.
pub(crate) fn explain(msg: String, cfg: &Config) -> String {
    let has = |parts: &[&str]| parts.iter().any(|p| msg.contains(p));
    if !has(&["ProxyError", "over proxy", "CONNECT tunnel failed", "Proxy CONNECT aborted"]) {
        return msg;
    }
    let own = cfg.proxy.as_deref().is_some_and(|p| !p.trim().is_empty());
    let who = if own { "The proxy in mDm's settings" } else { "Your proxy or web filter (such as AdGuard)" };
    let what = if has(&["failed: 407", "response 407"]) {
        "asks for a login. Add the name and password to the proxy address in mDm's settings."
    } else if has(&["NewConnectionError", "over proxy", "ConnectTimeout"]) {
        "does not answer. Start it, or switch the proxy off, then try again."
    } else if own {
        "refused the connection to this site. Check the proxy or remove it, then try again."
    } else {
        "refused the connection to this site. Allow the site there or pause the filter, then try again."
    };
    format!("{who} {what}\n{msg}")
}

pub use runner::probe;

impl Ytdlp {
    async fn run_once(
        &self,
        job: &Job,
        ctx: &EngineCtx,
        offload: bool,
        embed_thumbnail: bool,
    ) -> std::result::Result<JobDone, JobError> {
        let bin = self
            .resolve_bin(&ctx.cfg)
            // Retried: on the first start it may still be downloading.
            .map_err(|e| JobError::Retry(e.to_string()))?;
        let args = build_args(job, offload, &ctx.cfg, embed_thumbnail);
        debug!("yt-dlp args: {args:?}");

        std::fs::create_dir_all(job.work_dir()).map_err(|e| {
            JobError::Fatal(format!("cannot create {}: {e}", job.work_dir().display()))
        })?;
        let mut child = runner::command(&bin, &ctx.cfg)
            .current_dir(job.work_dir())
            .args(&args)
            .spawn()
            .map_err(|e| JobError::Fatal(format!("spawn yt-dlp: {e}")))?;
        let pid = child.id().unwrap_or(0);
        self.children().insert(job.id.clone(), pid);
        let result = self.supervise(job, ctx, &mut child, pid).await;
        self.children().remove(&job.id);
        result
    }

    /// Stream progress until the process ends or the job is cancelled.
    async fn supervise(
        &self,
        job: &Job,
        ctx: &EngineCtx,
        child: &mut tokio::process::Child,
        pid: u32,
    ) -> std::result::Result<JobDone, JobError> {
        let mut stdout = child.stdout.take().expect("stdout piped");
        let stderr = child.stderr.take().expect("stderr piped");
        let stderr_task = tokio::spawn(read_tail(stderr));

        let mut out = OutputReader::new(job, ctx);
        let mut chunk = [0u8; 4096];
        let mut open = true;
        let status = loop {
            tokio::select! {
                biased;
                _ = ctx.cancel.cancelled() => {
                    // The tree first: once the parent is gone its children
                    // (the real yt-dlp, aria2c) can no longer be found.
                    let _ = tokio::task::spawn_blocking(move || signal::kill_tree(pid)).await;
                    let _ = child.start_kill();
                    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                    return Err(JobError::Cancelled);
                }
                n = stdout.read(&mut chunk), if open => match n {
                    Ok(0) => open = false,
                    Ok(n) => out.push(&chunk[..n]),
                    Err(e) => {
                        warn!("stdout read error: {e}");
                        open = false;
                    }
                },
                status = child.wait() => break status,
            }
        };
        // Drain what is left; a stray grandchild may keep the pipe open.
        while open {
            match tokio::time::timeout(Duration::from_millis(500), stdout.read(&mut chunk)).await {
                Ok(Ok(n)) if n > 0 => out.push(&chunk[..n]),
                _ => open = false,
            }
        }
        out.finish();
        let final_path = out.final_path;
        let stderr_tail = match tokio::time::timeout(Duration::from_secs(2), stderr_task).await {
            Ok(Ok(tail)) => tail,
            _ => String::new(),
        };

        let status = status.map_err(|e| JobError::Retry(format!("yt-dlp wait error: {e}")))?;
        if status.success() {
            return Ok(done(final_path));
        }
        let msg = format!(
            "yt-dlp exited with code {}: {}",
            status.code().unwrap_or(-1),
            last_lines(&stderr_tail, 12)
        );
        // Postprocessing (thumbnail conversion / cover art) may fail after the
        // media itself was completely downloaded: accept the file.
        if (msg.contains("Postprocessing")
            || msg.contains("ThumbnailsConvertor")
            || msg.contains("EmbedThumbnail"))
            && let Some(p) = final_path.filter(|p| is_media_file(p)).or_else(|| find_media(job))
        {
            warn!("yt-dlp postprocessing failed; keeping downloaded media {}", p.display());
            return Ok(done(Some(p)));
        }
        let fatal = is_fatal(&msg);
        let msg = explain(msg, &ctx.cfg);
        Err(if fatal { JobError::Fatal(msg) } else { JobError::Retry(msg) })
    }

    pub fn from_config(cfg: &Config) -> Result<Ytdlp> {
        let bin = bin_path("yt-dlp", cfg).ok();
        Ok(Ytdlp { bin, children: Mutex::new(HashMap::new()) })
    }

    fn resolve_bin(&self, cfg: &Config) -> Result<PathBuf> {
        bin_path("yt-dlp", cfg).or_else(|e| {
            self.bin
                .as_ref()
                .filter(|p| p.is_file())
                .cloned()
                .ok_or(e)
        })
    }

    fn children(&self) -> std::sync::MutexGuard<'_, HashMap<String, u32>> {
        self.children.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn done(path: Option<PathBuf>) -> JobDone {
    let title = path
        .as_ref()
        .and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy().into_owned());
    JobDone { output_path: path, title, ..Default::default() }
}

fn is_media_file(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
    matches!(ext, "mp4" | "mkv" | "webm" | "mp3" | "m4a" | "opus" | "flac" | "wav" | "ogg")
        && p.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Finished media of this job where yt-dlp has put it: the name carries the
/// title or the video id from the URL.
fn find_media(job: &Job) -> Option<PathBuf> {
    let title = job.title.as_deref().filter(|t| !t.is_empty());
    let ids: Vec<&str> =
        job.url.split(['/', '=', '?', '&']).skip(3).filter(|s| s.len() >= 6).collect();
    std::fs::read_dir(job.work_dir()).ok()?.flatten().map(|e| e.path()).find(|p| {
        let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        is_media_file(p)
            && (title.is_some_and(|t| stem.contains(t)) || ids.iter().any(|id| stem.contains(id)))
    })
}

/// Last part of a stream, for error reporting.
async fn read_tail(mut stream: impl tokio::io::AsyncRead + Unpin) -> String {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    while let Ok(n) = stream.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 16_000 {
            buf.drain(..buf.len() - 8_000);
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// Splits raw output into lines (yt-dlp and aria2c also use bare \r). Works on
/// bytes, so a character cut in half by a read boundary survives.
struct OutputReader<'a> {
    job: &'a Job,
    ctx: &'a EngineCtx,
    pending: Vec<u8>,
    final_path: Option<PathBuf>,
    last_emit: Option<tokio::time::Instant>,
}

impl<'a> OutputReader<'a> {
    fn new(job: &'a Job, ctx: &'a EngineCtx) -> Self {
        OutputReader { job, ctx, pending: Vec::new(), final_path: None, last_emit: None }
    }

    fn push(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        while let Some(idx) = self.pending.iter().position(|b| matches!(b, b'\r' | b'\n')) {
            let line: Vec<u8> = self.pending.drain(..=idx).collect();
            self.line(&line);
        }
    }

    fn finish(&mut self) {
        let rest = std::mem::take(&mut self.pending);
        self.line(&rest);
    }

    fn line(&mut self, raw: &[u8]) {
        let text = String::from_utf8_lossy(raw);
        let text = text.trim();
        if !text.is_empty() {
            handle_line(text, self.job, self.ctx, &mut self.final_path, &mut self.last_emit);
        }
    }
}

pub(crate) fn last_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

fn handle_line(
    line: &str,
    job: &Job,
    ctx: &EngineCtx,
    final_path: &mut Option<PathBuf>,
    last_emit: &mut Option<tokio::time::Instant>,
) {
    match parse::classify(line) {
        parse::Line::Progress { pct, downloaded, total, speed, eta } => {
            let now = tokio::time::Instant::now();
            if last_emit.is_none_or(|t| now - t >= Duration::from_millis(200)) || pct >= 100.0 {
                *last_emit = Some(now);
                let mut patch = JobPatch::for_id(&job.id, JobState::Running);
                patch.progress = Some(pct);
                patch.total_bytes = total;
                patch.speed_bps = speed;
                patch.eta_sec = eta;
                patch.downloaded_bytes = downloaded.or_else(|| {
                    total.map(|t| ((pct as f64 / 100.0).clamp(0.0, 1.0) * t as f64) as i64)
                });
                ctx.send_patch(&job.id, patch);
            }
        }
        parse::Line::Item { .. } => {
            // Playlist item boundary: per-item progress resets; acceptable Phase 1.
        }
        parse::Line::Destination(p) => {
            if final_path.is_none() {
                *final_path = Some(p);
            }
        }
        parse::Line::FinalPath(p) => {
            *final_path = Some(p);
        }
        parse::Line::Title(title) => {
            if !title.is_empty() {
                let mut patch = JobPatch::for_id(&job.id, JobState::Running);
                patch.title = Some(title);
                ctx.send_patch(&job.id, patch);
            }
        }
        parse::Line::PostProcess(tag) => {
            debug!("job {} postprocess: {tag}", job.short_id());
        }
        parse::Line::Ignore => {}
    }
}

#[async_trait]
impl Engine for Ytdlp {
    fn engine_kind(&self) -> EngineKind {
        EngineKind::Ytdlp
    }

    async fn resolve(&self, job: &Job, ctx: &EngineCtx) -> Result<mdm_core::ResolveInfo> {
        let v = probe(&job.url, &ctx.cfg, &["--flat-playlist"], Duration::from_secs(60)).await?;
        let title = v.get("title").and_then(|t| t.as_str()).map(String::from);
        if v.get("_type").and_then(|t| t.as_str()) == Some("playlist") {
            let count = v
                .get("playlist_count")
                .and_then(|c| c.as_u64())
                .or_else(|| v.get("entries").and_then(|e| e.as_array()).map(|a| a.len() as u64));
            Ok(mdm_core::ResolveInfo { title, n_items: count })
        } else {
            Ok(mdm_core::ResolveInfo { title, n_items: None })
        }
    }

    async fn run(&self, job: Job, ctx: EngineCtx) -> std::result::Result<JobDone, JobError> {
        // aria2 cannot use SOCKS proxies and would silently go direct.
        let offload = ctx.cfg.aria2_offload
            && !is_socks_proxy(ctx.cfg.proxy.as_deref())
            && bin_path("aria2c", &ctx.cfg).is_ok();
        let mut result = self.run_once(&job, &ctx, offload, ctx.cfg.embed_thumbnail).await;

        // If browser cookie extraction failed (e.g. Chrome cookie database locked or App-Bound encryption),
        // retry immediately without browser cookies so the download proceeds normally.
        if let Err(ref e) = result {
            let msg = match e {
                JobError::Retry(m) | JobError::Fatal(m) => m.as_str(),
                JobError::Cancelled => "",
            };
            let lower = msg.to_lowercase();
            if lower.contains("cookie database")
                || lower.contains("could not copy")
                || lower.contains("could not extract cookies")
                || lower.contains("cookies-from-browser")
            {
                warn!(
                    "job {}: browser cookie extraction failed — retrying cleanly without browser cookies",
                    job.short_id()
                );
                let mut fallback_ctx = ctx.clone();
                fallback_ctx.cfg.ytdlp_cookies_from_browser = String::new();
                result = self.run_once(&job, &fallback_ctx, offload, ctx.cfg.embed_thumbnail).await;
            }
        }

        match result {
            // Postprocessing / thumbnail error -> retry cleanly without thumbnail embedding
            Err(JobError::Retry(ref msg)) | Err(JobError::Fatal(ref msg))
                if msg.contains("Postprocessing") || msg.contains("ThumbnailsConvertor") =>
            {
                warn!(
                    "job {}: thumbnail postprocessing failed — retrying cleanly without thumbnail embedding",
                    job.short_id()
                );
                let mut fallback_ctx = ctx.clone();
                fallback_ctx.cfg.ytdlp_cookies_from_browser = String::new();
                self.run_once(&job, &fallback_ctx, false, false).await
            }
            // aria2 offload failed -> let yt-dlp download natively so the
            // job still completes on networks that block aria2's path (or return 403).
            Err(e) if offload && ctx.cfg.aria2_fallback && !matches!(e, JobError::Cancelled) => {
                warn!(
                    "job {}: aria2 offload failed ({e:?}) — retrying with yt-dlp's native downloader",
                    job.short_id()
                );
                let mut fallback_ctx = ctx.clone();
                fallback_ctx.cfg.ytdlp_cookies_from_browser = String::new();
                self.run_once(&job, &fallback_ctx, false, ctx.cfg.embed_thumbnail).await
            }
            // Format unavailable error -> retry with universal best selector
            Err(JobError::Retry(ref msg)) | Err(JobError::Fatal(ref msg))
                if msg.to_lowercase().contains("requested format is not available")
                    || msg.to_lowercase().contains("no suitable format") =>
            {
                warn!(
                    "job {}: format unavailable — retrying with universal auto format",
                    job.short_id()
                );
                let mut fallback_job = job.clone();
                fallback_job.format = "bv*+ba/b[acodec!=none]/best".into();
                let mut fallback_ctx = ctx.clone();
                fallback_ctx.cfg.ytdlp_max_height = 0;
                fallback_ctx.cfg.ytdlp_cookies_from_browser = String::new();
                self.run_once(&fallback_job, &fallback_ctx, false, ctx.cfg.embed_thumbnail).await
            }
            other => other,
        }
    }

    async fn remove(&self, job: &Job) {
        let pid = self.children().remove(&job.id);
        if let Some(pid) = pid {
            let _ = tokio::task::spawn_blocking(move || signal::kill_tree(pid)).await;
        }
    }
}

fn build_args(job: &Job, offload: bool, cfg: &Config, embed_thumbnail: bool) -> Vec<String> {
    let out = job.work_dir().display().to_string();
    let mut args = runner::common_args(&job.url, cfg);
    args.extend([
        "--newline".into(),
        "--progress".into(),
        "--continue".into(),
        "--extractor-retries".into(),
        "3".into(),
        "--print".into(),
        "after_move:filepath".into(),
        // Early title line for the queue card (parsed as mdm_title:).
        "--print".into(),
        "mdm_title:%(title)s".into(),
        "-P".into(),
        out,
        "--trim-filenames".into(),
        "120".into(),
        "--windows-filenames".into(),
        "-o".into(),
        // The number is in front of the id, which --trim-filenames may cut off.
        match job.copy {
            0 => "%(title).100B [%(id).30B].%(ext)s".into(),
            n => format!("%(title).100B ({n}) [%(id).30B].%(ext)s"),
        },
    ]);

    // The limit of this download, unless the one for all is lower.
    let all = cfg.speed_limit.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let own = Some(job.speed_limit).filter(|n| *n > 0);
    if let Some(own) = own.filter(|own| all.and_then(mdm_core::parse_speed).is_none_or(|all| *own < all)) {
        args.extend(["--limit-rate".into(), own.to_string()]);
    } else if let Some(all) = all {
        args.extend(["--limit-rate".into(), all.to_string()]);
    }

    // Cookies the browser extension sent with this very job, else (opt-in)
    // the ones of a local browser profile.
    let cookies = cookie_file(&job.id);
    if cookies.is_file() {
        args.extend(["--cookies".into(), cookies.display().to_string()]);
    } else {
        let browser = cfg.ytdlp_cookies_from_browser.trim();
        if !browser.is_empty() && browser != "none" {
            args.extend(["--cookies-from-browser".into(), browser.to_string()]);
        }
    }

    // Offload: when enabled, yt-dlp hands the byte transfers to the bundled
    // aria2c (segmented, multi-connection). A connect/read timeout keeps
    // dead hosts from hanging the job forever.
    if offload {
        let timeout = cfg.aria2_connect_timeout.clamp(5, 300);
        let mut dl_args = format!(
            "-x {} -s {} --connect-timeout {} --timeout {} --max-tries {} --retry-wait {} --summary-interval=1 --console-log-level=warn --use-head=false",
            cfg.aria2_connections.clamp(1, 16).max(1),
            cfg.aria2_splits.clamp(1, 16).max(1),
            timeout,
            timeout.max(60),
            cfg.aria2_max_tries.min(20),
            cfg.aria2_retry_wait.min(60),
        );
        // Transfer-tuning from the aria2 card. The user agent is left alone:
        // yt-dlp supplies its own headers/cookies for media URLs.
        if cfg.aria2_disk_cache > 0 {
            dl_args.push_str(&format!(" --disk-cache={}M", cfg.aria2_disk_cache.min(1024)));
        }
        dl_args.push_str(&format!(
            // Its notes about the parts are shown in the window of the download.
            " --auto-save-interval=2 --min-split-size={}M --file-allocation={}",
            cfg.aria2_min_split_size.clamp(1, 1024),
            cfg.aria2_file_allocation,
        ));
        if cfg.aria2_lowest_speed_limit > 0 {
            dl_args.push_str(&format!(
                " --lowest-speed-limit={}K",
                cfg.aria2_lowest_speed_limit.min(10240)
            ));
        }
        args.extend([
            "--external-downloader".into(),
            "aria2c".into(),
            "--external-downloader-args".into(),
            format!("aria2c:{dl_args}"),
        ]);
    }

    // Media extras: subtitles + embedding. Embeds need ffmpeg on hand.
    let have_ffmpeg = bin_path("ffmpeg", cfg).is_ok();
    if let Ok(ref ffmpeg_path) = bin_path("ffmpeg", cfg) {
        if let Some(parent) = ffmpeg_path.parent() {
            args.extend(["--ffmpeg-location".into(), parent.display().to_string()]);
        } else {
            args.extend(["--ffmpeg-location".into(), ffmpeg_path.display().to_string()]);
        }
    }
    if cfg.write_subtitles {
        args.push("--write-subs".into());
    }
    if cfg.write_auto_subs {
        args.push("--write-auto-subs".into());
    }
    if have_ffmpeg {
        let should_embed_meta = cfg.embed_metadata || job.kind == mdm_core::JobKind::Audio;
        let should_embed_thumb = embed_thumbnail || job.kind == mdm_core::JobKind::Audio;
        if should_embed_meta {
            args.push("--embed-metadata".into());
        }
        if should_embed_thumb {
            args.push("--embed-thumbnail".into());
            args.extend(["--convert-thumbnails".into(), "jpg".into()]);
        }
        if cfg.ytdlp_embed_subs && (cfg.write_subtitles || cfg.write_auto_subs) {
            args.push("--embed-subs".into());
        }
    }

    // yt-dlp engine card: parallel native-downloader fragments and the
    // merge container. Fragments only bite when the native downloader runs
    // (aria2 fallback); the merger flag applies to split video+audio jobs.
    if matches!(job.kind, mdm_core::JobKind::Video | mdm_core::JobKind::Audio) {
        args.extend([
            "--concurrent-fragments".into(),
            cfg.ytdlp_fragments.clamp(1, 16).to_string(),
        ]);
    }
    if job.kind == mdm_core::JobKind::Video && cfg.ytdlp_merge_format != "mkv" {
        args.extend(["--merge-output-format".into(), cfg.ytdlp_merge_format.clone()]);
    }

    match job.kind {
        mdm_core::JobKind::Video => {
            // "best" is yt-dlp's default; passing -f best is rejected in
            // recent releases.
            if job.format != "best" {
                args.extend(["-f".into(), job.format.clone()]);
            } else if cfg.ytdlp_max_height > 0 {
                // Settings page quality cap applies to default "best" jobs.
                // Always require audio alongside video and support multi-language dubbed tracks.
                let h = cfg.ytdlp_max_height.min(2160);
                args.extend([
                    "-f".into(),
                    format!("bv*[height<={h}]+ba/b[height<={h}][acodec!=none]/bv*+ba/b[acodec!=none]/best"),
                ]);
            } else {
                args.extend([
                    "-f".into(),
                    "bv*+ba/b[acodec!=none]/best".into(),
                ]);
            }
        }
        mdm_core::JobKind::Audio => {
            args.extend([
                "-f".into(),
                "ba*/bestaudio/b".into(),
                "--extract-audio".into(),
            ]);
            let mut target_fmt = "";
            let job_f = job.format.trim().to_ascii_lowercase();
            let stripped = job_f.strip_prefix("audio:").unwrap_or(&job_f).trim();
            if matches!(stripped, "flac" | "mp3" | "m4a" | "opus" | "wav" | "aac" | "vorbis") {
                target_fmt = stripped;
            } else if !cfg.ytdlp_audio_format.is_empty() && !matches!(cfg.ytdlp_audio_format.as_str(), "best" | "original") {
                target_fmt = cfg.ytdlp_audio_format.as_str();
            }
            let final_fmt = if target_fmt.is_empty() { "mp3" } else { target_fmt };
            args.extend([
                "--audio-format".into(),
                final_fmt.to_string(),
                "--audio-quality".into(),
                "0".into(),
            ]);

            // Embed rich metadata & album art tags:
            // 1. Fallback artist to uploader/channel if missing
            // 2. Extract clean artist and song title from "Artist - Title" strings
            // 3. Set album to playlist title, album, or uploader
            // 4. Set track number from playlist index if part of a playlist
            args.extend([
                "--parse-metadata".into(),
                "%(artist,creator,uploader,channel)s:%(artist)s".into(),
                "--parse-metadata".into(),
                "title:(?P<artist>.+?)\\s*-\\s*(?P<title>.+)".into(),
                "--parse-metadata".into(),
                "%(album,playlist_title,uploader)s:%(album)s".into(),
                "--parse-metadata".into(),
                "%(playlist_index&{}|)s:%(track_number)s".into(),
            ]);
        }
        // Direct/torrent kinds never route here in Phase 1.
        _ => {
            args.extend(["-f".into(), job.format.clone()]);
        }
    }

    // `--` ends option parsing: whatever follows is only ever a URL.
    args.push("--".into());
    args.push(job.url.clone());
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdm_core::JobKind;

    fn job(url: &str, kind: JobKind) -> Job {
        Job::new(url, kind, std::env::temp_dir(), "best".into())
    }

    fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter().position(|a| a == flag).map(|i| args[i + 1].as_str())
    }

    #[test]
    fn url_is_always_the_last_argument_after_a_separator() {
        for kind in [JobKind::Video, JobKind::Audio] {
            let hostile = "--exec=calc.exe";
            let args = build_args(&job(hostile, kind), true, &Config::default(), true);
            assert_eq!(args[args.len() - 2..], ["--".to_string(), hostile.to_string()]);
            assert_eq!(args.iter().filter(|a| *a == "--").count(), 1);
        }
    }

    #[test]
    fn proxy_errors_are_explained() {
        let mut cfg = Config::default();
        // As yt-dlp 2026.12.12 prints them, with and without --impersonate.
        let refused = [
            "('Unable to connect to proxy', RemoteDisconnected('Remote end closed connection without response')) (caused by ProxyError(",
            "('Unable to connect to proxy', OSError('Tunnel connection failed: 403 Forbidden')) (caused by ProxyError(",
            "curl: (56) Proxy CONNECT aborted. See",
            "curl: (7) CONNECT tunnel failed, response 403. See",
        ];
        let dead = [
            "('Unable to connect to proxy', NewConnectionError(\"HTTPSConnection(host='127.0.0.1', port=9): Failed to establish a new connection\")) (caused by ProxyError(",
            "curl: (7) Failed to connect to example.com:443 over proxy 127.0.0.1 after 10 ms: Could not connect to server.",
        ];
        let login = [
            "('Unable to connect to proxy', OSError('Tunnel connection failed: 407 Proxy Authentication Required')) (caused by ProxyError(",
            "curl: (7) CONNECT tunnel failed, response 407. See",
        ];
        for (raw, part) in refused.map(|r| (r, "refused")).into_iter().chain(dead.map(|r| (r, "does not answer"))).chain(login.map(|r| (r, "login"))) {
            let text = explain(raw.into(), &cfg);
            let (first, rest) = text.split_once('\n').expect(raw);
            assert!(first.starts_with("Your proxy") && first.contains(part), "{text}");
            assert_eq!(rest, raw);
        }
        cfg.proxy = Some("http://10.0.0.1:3128".into());
        assert!(explain(refused[0].into(), &cfg).starts_with("The proxy in mDm's settings refused"));
        for other in ["HTTP Error 403: Forbidden", "('Connection aborted.', RemoteDisconnected('x'))"] {
            assert_eq!(explain(other.into(), &cfg), other);
        }
    }

    #[test]
    fn certificates_are_checked_unless_opted_out() {
        let j = job("https://a.com/v", JobKind::Video);
        let mut cfg = Config::default();
        let has = |cfg: &Config| {
            build_args(&j, false, cfg, false).iter().any(|a| a == "--no-check-certificates")
        };
        assert!(!has(&cfg));
        cfg.ytdlp_no_check_certificates = true;
        assert!(has(&cfg));
    }

    #[test]
    fn network_settings_are_passed_on() {
        let cfg = Config {
            proxy: Some("socks5://127.0.0.1:9050".into()),
            speed_limit: Some("5M".into()),
            ..Config::default()
        };
        let args = build_args(&job("https://a.com/v", JobKind::Video), false, &cfg, false);
        assert_eq!(value_after(&args, "--proxy"), Some("socks5://127.0.0.1:9050"));
        assert_eq!(value_after(&args, "--limit-rate"), Some("5M"));
        assert_eq!(value_after(&args, "--external-downloader"), None);
    }

    fn collect(chunks: &[&[u8]]) -> (Vec<JobPatch>, Option<PathBuf>) {
        let j = job("https://a.com/v", JobKind::Video);
        let (ctx, mut rx) = EngineCtx::detached(Config::default());
        let mut out = OutputReader::new(&j, &ctx);
        for c in chunks {
            out.push(c);
        }
        out.finish();
        let path = out.final_path.take();
        let mut patches = Vec::new();
        while let Ok(mdm_core::RunnerMsg::Patch { patch: p, .. }) = rx.try_recv() {
            patches.push(p);
        }
        (patches, path)
    }

    #[test]
    fn progress_reports_real_byte_counts() {
        let (patches, _) = collect(&[b"[download]  50.0% of   10.00MiB at    1.00MiB/s ETA 00:05\r"]);
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].total_bytes, Some(10 * 1024 * 1024));
        assert_eq!(patches[0].downloaded_bytes, Some(5 * 1024 * 1024));
    }

    #[test]
    fn characters_split_across_reads_survive() {
        let bytes = "mdm_title:日本語\n".as_bytes();
        let (patches, _) = collect(&[&bytes[..11], &bytes[11..]]);
        assert_eq!(patches[0].title.as_deref(), Some("日本語"));
    }

    #[test]
    fn last_line_without_newline_counts() {
        let p = std::env::temp_dir().join("clip.mp4");
        let (_, path) = collect(&[p.to_str().unwrap().as_bytes()]);
        assert_eq!(path, Some(p));
    }

    #[tokio::test]
    async fn probe_refuses_options_before_looking_for_a_binary() {
        let err = probe("--exec=x:", &Config::default(), &[], Duration::from_secs(1)).await;
        assert!(matches!(err, Err(mdm_core::Error::Invalid(_))));
    }
}
