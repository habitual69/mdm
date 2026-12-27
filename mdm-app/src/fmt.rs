//! How downloads are described on screen.

use mdm_core::{Config, EngineKind, Job, JobKind, JobState};

use crate::icons::Icon;

pub fn bytes(n: i64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n.max(0) as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    let digits = usize::from(v < 100.0 && u > 0);
    format!("{v:.digits$} {}", UNITS[u])
}

pub fn speed(bps: i64) -> String {
    format!("{}/s", bytes(bps))
}

pub fn pct(p: f32) -> String {
    // 100 % is only shown when everything has arrived.
    format!("{}%", p.clamp(0.0, 100.0).floor())
}

pub fn duration(sec: i64) -> String {
    match sec.max(0) {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min {:02} s", s / 60, s % 60),
        s if s < 86_400 => format!("{} h {:02} min", s / 3600, s / 60 % 60),
        s => format!("{} d {} h", s / 86_400, s / 3600 % 24),
    }
}

/// Why a download in the queue does not run yet.
pub fn waiting(job: &Job, now_ms: i64) -> String {
    let left = job.retry_at.map_or(0, |at| at - now_ms);
    if left <= 0 {
        return "Waiting for a free slot".into();
    }
    let why = job.error.as_deref().unwrap_or("The download failed");
    let why = why.lines().next().unwrap_or_default();
    let why = why.split_once("ERROR: ").map_or(why, |(_, text)| text);
    format!("Trying again in {}: {why}", duration((left + 999) / 1000))
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Shortens in the middle: the drive and the file name both say something.
pub fn middle(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max || max < 5 {
        return s.to_string();
    }
    let tail = (max - 1) * 2 / 3;
    let head = max - 1 - tail;
    let start: String = s.chars().take(head).collect();
    let end: String = s.chars().skip(n - tail).collect();
    format!("{start}…{end}")
}

pub fn name(job: &Job) -> String {
    if let Some(t) = job.title.as_deref().filter(|t| !t.trim().is_empty()) {
        return t.to_string();
    }
    if let Some(n) = job.output_path.as_ref().and_then(|p| p.file_name()) {
        return n.to_string_lossy().into_owned();
    }
    if job.kind == JobKind::Magnet {
        return "Magnet link".into();
    }
    let path = job.url.split(['?', '#']).next().unwrap_or(&job.url).trim_end_matches(['/', '\\']);
    let last = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if last.contains('.') && last != host(&job.url) { last.into() } else { job.url.clone() }
}

fn host(url: &str) -> &str {
    let Some((_, rest)) = url.split_once("://") else { return "" };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = if host.starts_with('[') { host } else { host.split(':').next().unwrap_or("") };
    host.strip_prefix("www.").unwrap_or(host)
}

pub fn site(url: &str, kind: JobKind) -> String {
    match kind {
        JobKind::Magnet => return "Magnet link".into(),
        JobKind::Torrent => return "Torrent".into(),
        _ => {}
    }
    let host = host(url);
    let known = [
        ("youtube.com", "YouTube"), ("youtu.be", "YouTube"), ("instagram.com", "Instagram"),
        ("tiktok.com", "TikTok"), ("reddit.com", "Reddit"), ("twitter.com", "X"), ("x.com", "X"),
        ("soundcloud.com", "SoundCloud"), ("vimeo.com", "Vimeo"), ("twitch.tv", "Twitch"),
        ("facebook.com", "Facebook"),
    ];
    known
        .iter()
        .find(|(d, _)| host == *d || host.strip_suffix(d).is_some_and(|h| h.ends_with('.')))
        .map_or_else(|| if host.is_empty() { "Link".into() } else { host.to_string() }, |(_, n)| (*n).into())
}

fn extension(name: &str) -> Option<String> {
    let path = name.split(['?', '#']).next()?;
    let last = path.rsplit(['/', '\\']).next()?;
    let (stem, ext) = last.rsplit_once('.')?;
    let ok = !stem.is_empty() && (1..=8).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric());
    ok.then(|| ext.to_ascii_lowercase())
}

fn job_extension(job: &Job) -> Option<String> {
    let path = job.output_path.as_ref().map(|p| p.to_string_lossy().into_owned());
    path.as_deref().and_then(extension).or_else(|| job.title.as_deref().and_then(extension)).or_else(|| {
        // "https://example.io" has no file extension.
        let rest = job.url.split_once("://").map_or(job.url.as_str(), |(_, r)| r);
        rest.split_once('/').and_then(|(_, path)| extension(path))
    })
}

pub fn file_icon(name: &str) -> Icon {
    match extension(name).as_deref() {
        Some("mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "ts" | "wmv" | "flv" | "mpg" | "mpeg" | "3gp") => Icon::Video,
        Some("mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a" | "aac" | "wma") => Icon::Audio,
        Some("jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "avif" | "heic" | "tiff" | "psd") => Icon::Image,
        Some("zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" | "zst" | "tgz" | "cab" | "iso" | "img" | "exe" | "msi" | "appimage" | "deb" | "rpm" | "dmg" | "apk") => Icon::Archive,
        Some("pdf" | "doc" | "docx" | "rtf" | "txt" | "md" | "epub" | "mobi" | "csv" | "xls" | "xlsx" | "ppt" | "pptx" | "odt") => Icon::Document,
        Some("torrent") => Icon::Magnet,
        _ => Icon::File,
    }
}

pub fn icon(job: &Job) -> Icon {
    match job.kind {
        JobKind::Magnet | JobKind::Torrent => Icon::Magnet,
        JobKind::Video => Icon::Video,
        JobKind::Audio => Icon::Audio,
        JobKind::Direct => job_extension(job).map_or(Icon::File, |e| file_icon(&format!("f.{e}"))),
    }
}

pub fn engine(job: &Job, cfg: &Config) -> &'static str {
    match job.engine {
        EngineKind::Ytdlp if cfg.aria2_offload => "yt-dlp + aria2",
        EngineKind::Ytdlp => "yt-dlp",
        EngineKind::Aria2 => "aria2",
    }
}

pub fn audio_format(cfg: &Config) -> &str {
    match cfg.ytdlp_audio_format.as_str() {
        "" | "best" => "mp3",
        f => f,
    }
}

/// Short label for the chosen quality or file type.
pub fn format(job: &Job, cfg: &Config) -> Option<String> {
    let f = job.format.trim().to_ascii_lowercase();
    match job.kind {
        JobKind::Audio => {
            let known = ["flac", "mp3", "m4a", "opus", "wav", "vorbis"];
            let own = known.iter().find(|k| f.contains(**k)).copied();
            Some(own.unwrap_or_else(|| audio_format(cfg)).to_ascii_uppercase())
        }
        JobKind::Video => {
            let limit = f.split("height<").nth(1).map(|r| {
                r.trim_start_matches('=').chars().take_while(char::is_ascii_digit).collect::<String>()
            });
            Some(match (limit.filter(|l| !l.is_empty()), f.as_str()) {
                (Some(l), _) => format!("Up to {l}p"),
                (None, "bestvideo/best" | "bestvideo") => "No sound".into(),
                (None, "" | "best") if cfg.ytdlp_max_height > 0 => format!("Up to {}p", cfg.ytdlp_max_height),
                (None, "" | "best") => "Best quality".into(),
                (None, _) => middle(&job.format, 20),
            })
        }
        JobKind::Direct => job_extension(job).map(|e| e.to_ascii_uppercase()),
        _ => None,
    }
}

pub fn size(job: &Job) -> Option<String> {
    let done = job.downloaded_bytes.filter(|n| *n > 0);
    let total = job.total_bytes.filter(|n| *n > 0);
    match (job.state, done, total) {
        (JobState::Done, d, t) => d.max(t).map(bytes),
        (_, d, Some(t)) => Some(format!("{} of {}", bytes(d.unwrap_or(0)), bytes(t))),
        (_, d, None) => d.map(bytes),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Video,
    Audio,
    Compressed,
    Documents,
    Torrents,
    Misc,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Category::Video,
        Category::Audio,
        Category::Compressed,
        Category::Documents,
        Category::Torrents,
        Category::Misc,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Video => "Video",
            Category::Audio => "Audio",
            Category::Compressed => "Compressed",
            Category::Documents => "Documents",
            Category::Torrents => "Torrents",
            Category::Misc => "Miscellaneous",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Category::Video => Icon::Video,
            Category::Audio => Icon::Audio,
            Category::Compressed => Icon::Archive,
            Category::Documents => Icon::Document,
            Category::Torrents => Icon::Magnet,
            Category::Misc => Icon::Misc,
        }
    }

    fn from_folder(name: &str) -> Option<Category> {
        Some(match name {
            "Videos" => Category::Video,
            "Audios" => Category::Audio,
            "Compress" => Category::Compressed,
            "Documents" | "Document" => Category::Documents,
            "Torrents" => Category::Torrents,
            "Miscellaneous" => Category::Misc,
            _ => return None,
        })
    }

    /// The folder the core sorted it into decides; other folders go by type.
    pub fn of(job: &Job) -> Category {
        let folder = job.output_dir.file_name().map(|f| f.to_string_lossy().into_owned());
        folder
            .and_then(|f| Category::from_folder(&f))
            .or_else(|| Category::from_folder(mdm_core::category_for_with_title(&job.url, job.title.as_deref(), job.kind)))
            .unwrap_or(Category::Misc)
    }
}

pub fn youtube_id(url: &str) -> Option<&str> {
    let host = host(url);
    let rest = url.split_once("://")?.1.split_once('/')?.1;
    let id = if host == "youtu.be" {
        rest
    } else if host == "youtube.com" || host.ends_with(".youtube.com") {
        match rest.split_once('/') {
            Some(("shorts" | "embed" | "live", id)) => id,
            _ => rest.split_once('?')?.1.split('&').find_map(|p| p.strip_prefix("v="))?,
        }
    } else {
        return None;
    };
    let id = id.split(['?', '&', '#', '/']).next()?;
    let ok = id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then_some(id)
}

pub fn is_playlist(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return false;
    }
    let host = host(&lower);
    let youtube = host == "youtu.be" || host == "youtube.com" || host.ends_with(".youtube.com");
    let (path, query) = lower.split_once('?').unwrap_or((&lower, ""));
    (youtube && query.split('&').any(|p| p.len() > 5 && p.starts_with("list=")))
        || path.contains("/playlist")
        || path.contains("/sets/")
}

#[cfg(test)]
pub fn sample(url: &str, kind: JobKind, state: JobState) -> Job {
    let mut job = Job::new(url, kind, "C:/dl".into(), "best".into());
    job.state = state;
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(-5), "0 B");
        assert_eq!(bytes(1536), "1.5 KB");
        assert_eq!(bytes(150 * 1024 * 1024), "150 MB");
        assert_eq!(speed(9_800_000), "9.3 MB/s");
        assert_eq!(pct(99.9), "99%");
        assert_eq!(duration(59), "59 s");
        assert_eq!(duration(61), "1 min 01 s");
        assert_eq!(duration(3700), "1 h 01 min");
        assert_eq!(duration(90_000), "1 d 1 h");
    }

    #[test]
    fn middle_keeps_both_ends_and_handles_unicode() {
        assert_eq!(middle("short", 10), "short");
        let m = middle("C:\\Users\\me\\Downloads\\видео-с-длинным-именем.mp4", 20);
        assert_eq!(m.chars().count(), 20);
        assert!(m.starts_with("C:\\") && m.ends_with(".mp4"), "{m}");
    }

    #[test]
    fn names_and_sites() {
        let j = |u, k| sample(u, k, JobState::Queued);
        assert_eq!(name(&j("https://e.com/a/file.zip?x=1", JobKind::Direct)), "file.zip");
        assert_eq!(name(&j("https://example.io", JobKind::Video)), "https://example.io");
        assert_eq!(name(&j("magnet:?xt=urn:btih:abc", JobKind::Magnet)), "Magnet link");
        assert_eq!(site("https://m.youtube.com/watch?v=1", JobKind::Video), "YouTube");
        assert_eq!(site("https://notyoutube.com/", JobKind::Video), "notyoutube.com");
        assert_eq!(site("https://user:pw@www.example.com:8080/x", JobKind::Direct), "example.com");
        assert_eq!(icon(&j("https://example.zip", JobKind::Direct)), Icon::File);
        assert_eq!(icon(&j("https://e.com/x.pdf", JobKind::Direct)), Icon::Document);
    }

    #[test]
    fn a_download_that_failed_says_so_while_it_waits() {
        let mut job = sample("https://e.com/v", JobKind::Video, JobState::Queued);
        assert_eq!(waiting(&job, 1000), "Waiting for a free slot");
        job.error = Some("yt-dlp exited with code 1: ERROR: [Instagram] x: No connection".into());
        job.retry_at = Some(31_000);
        assert_eq!(waiting(&job, 1000), "Trying again in 30 s: [Instagram] x: No connection");
        assert_eq!(waiting(&job, 31_000), "Waiting for a free slot");
        job.error = Some("Your proxy refused it.\nyt-dlp exited with code 1: ERROR: long".into());
        assert_eq!(waiting(&job, 1000), "Trying again in 30 s: Your proxy refused it.");
    }

    #[test]
    fn youtube_ids() {
        for u in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=3",
            "https://youtu.be/dQw4w9WgXcQ?si=1",
            "https://youtube.com/shorts/dQw4w9WgXcQ",
            "https://music.youtube.com/watch?list=x&v=dQw4w9WgXcQ",
        ] {
            assert_eq!(youtube_id(u), Some("dQw4w9WgXcQ"), "{u}");
        }
        for u in ["https://youtube.com/watch?v=../../evil", "https://evil.com/watch?v=dQw4w9WgXcQ", "magnet:?v=1", ""] {
            assert_eq!(youtube_id(u), None, "{u}");
        }
    }

    #[test]
    fn playlists() {
        assert!(is_playlist("https://www.youtube.com/watch?v=abc&list=PL123"));
        assert!(is_playlist("https://soundcloud.com/a/sets/b"));
        assert!(!is_playlist("https://www.youtube.com/watch?v=abc"));
        assert!(!is_playlist("https://example.com/?list=PL123"));
        assert!(!is_playlist("C:/playlist/x.torrent"));
    }

    #[test]
    fn labels_follow_the_job() {
        let cfg = Config::default();
        let mut j = sample("https://youtu.be/dQw4w9WgXcQ", JobKind::Video, JobState::Running);
        assert_eq!(format(&j, &cfg).unwrap(), "Best quality");
        j.format = "bv*[height<=1080]+ba/b".into();
        assert_eq!(format(&j, &cfg).unwrap(), "Up to 1080p");
        assert_eq!(size(&j), None);
        j.total_bytes = Some(2048);
        assert_eq!(size(&j).unwrap(), "0 B of 2.0 KB");
        j.output_dir = "C:/dl/Audios".into();
        assert_eq!(Category::of(&j), Category::Audio);
        j.output_dir = "C:/dl".into();
        assert_eq!(Category::of(&j), Category::Video);
    }
}
