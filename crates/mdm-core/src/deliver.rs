//! The temporary folder of a download, and the way out of it: a file only shows
//! up in its folder when it is complete.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use tracing::warn;

use crate::config::Config;
use crate::model::{Job, JobKind, category_of_finished, is_category_folder};

/// Where a finished download is now.
#[derive(Debug, PartialEq)]
pub struct Delivered {
    pub path: PathBuf,
    pub dir: PathBuf,
}

/// A folder of its own for a new job. `None` for torrents that are shared
/// afterwards: aria2 goes on reading their files where it has written them.
pub fn temp_dir_for(job: &Job, cfg: &Config) -> Option<PathBuf> {
    if matches!(job.kind, JobKind::Torrent | JobKind::Magnet) && cfg.seed_minutes > 0 {
        return None;
    }
    let root = cfg.temp_root();
    let short = root.join(job.short_id());
    Some(if short.exists() { root.join(&job.id) } else { short })
}

/// Drop what is left of a job. Only ever a folder that is named after it.
pub fn discard(job: &Job) {
    let Some(dir) = &job.temp_dir else { return };
    let ours = dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n == job.short_id() || n == job.id);
    if !ours {
        warn!("not deleting {}: not a folder of job {}", dir.display(), job.short_id());
        return;
    }
    // The program that wrote there may need a moment to let go.
    for wait in [100, 400, 1500, 0] {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => break,
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) if wait == 0 => warn!("cannot delete {}: {e}", dir.display()),
            Err(_) => std::thread::sleep(Duration::from_millis(wait)),
        }
    }
}

/// Move a finished download to the folder for its type. `found` is the file the
/// engine named. Blocks, for as long as it takes to copy the file to another drive.
///
/// An error means that it stays where it is, which is no reason to load it again.
pub fn deliver(job: &Job, main_dir: &Path, found: Option<PathBuf>) -> Result<Option<Delivered>, String> {
    // One at a time, so that two files with one name do not take the same place.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());

    let from = job.work_dir();
    let mut items = match &job.temp_dir {
        Some(temp) => finished_in(temp, job.kind).map_err(|e| format!("cannot read {}: {e}", temp.display()))?,
        // Next to other files, so nothing but this one is known to be ours.
        None => found.iter().filter(|p| p.parent() == Some(from)).cloned().collect(),
    };
    let Some(main) = found.filter(|p| p.starts_with(from) && p.exists()).or_else(|| largest(&items)) else {
        return Ok(None);
    };
    let (Ok(inside), Some(name)) = (main.strip_prefix(from), main.file_name()) else { return Ok(None) };
    let Some(Component::Normal(first)) = inside.components().next() else { return Ok(None) };
    let top = from.join(first);
    let dir = folder_for(job, main_dir, &name.to_string_lossy());
    if dir == from {
        return Ok(None);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;

    if job.temp_dir.is_some() && !items.contains(&top) {
        items.push(top.clone());
    }
    items.sort_by_key(|p| *p != top);
    let mut path = main.clone();
    let mut renamed: Option<(String, String)> = None;
    let mut complete = true;
    for item in items {
        let Some(name) = item.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        let wanted = match &renamed {
            // "Film.en.vtt" belongs to "Film.mp4", also when that is now "Film (2).mp4".
            Some((old, new)) => name.strip_prefix(old.as_str()).map(|rest| format!("{new}{rest}")).unwrap_or(name),
            None => name,
        };
        let is_dir = item.is_dir();
        match move_patiently(&item, &dir, &wanted, is_dir) {
            Ok(target) if item == top => {
                let rest = main.strip_prefix(&top).unwrap_or(Path::new(""));
                path = if rest.as_os_str().is_empty() { target.clone() } else { target.join(rest) };
                let stem = |p: &Path| {
                    let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    if is_dir { name } else { split_name(&name).0.to_string() }
                };
                renamed = Some((stem(&item), stem(&target)));
            }
            Ok(_) => {}
            Err(e) if item == top => return Err(format!("{wanted} stays in {}: {e}", from.display())),
            Err(e) => {
                warn!("{wanted} stays in {}: {e}", from.display());
                complete = false;
            }
        }
    }
    if complete {
        discard(job);
    }
    Ok(Some(Delivered { path, dir }))
}

/// The folder was chosen before the server had told the name of the file.
fn folder_for(job: &Job, main_dir: &Path, name: &str) -> PathBuf {
    let chosen = job.output_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match category_of_finished(name, job.kind) {
        Some(category) if category != chosen && is_category_folder(&chosen) => {
            // The main folder itself may be called "Videos".
            let base = if job.output_dir == main_dir { main_dir } else { job.output_dir.parent().unwrap_or(main_dir) };
            base.join(category)
        }
        _ => job.output_dir.clone(),
    }
}

/// What a program has left in the temporary folder, without its own notes and
/// the halves of earlier attempts.
fn finished_in(dir: &Path, kind: JobKind) -> io::Result<Vec<PathBuf>> {
    let torrent = matches!(kind, JobKind::Torrent | JobKind::Magnet);
    let mut items = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        let unfinished = [".part", ".ytdl", ".aria2", ".aria2__temp"].iter().any(|end| name.ends_with(end))
            || name.contains(".part-frag")
            || name.contains(".temp.")
            // aria2 stores the .torrent it was sent to next to the content.
            || (torrent && name.ends_with(".torrent"));
        if !unfinished {
            items.push(path);
        }
    }
    items.sort();
    Ok(items)
}

fn largest(items: &[PathBuf]) -> Option<PathBuf> {
    let size = |p: &PathBuf| p.metadata().ok().filter(|m| m.is_file()).map(|m| m.len());
    items.iter().filter_map(|p| Some((size(p)?, p))).max_by_key(|(n, _)| *n).map(|(_, p)| p.clone())
}

/// A virus scanner may still hold a new file for a moment.
fn move_patiently(item: &Path, dir: &Path, name: &str, is_dir: bool) -> io::Result<PathBuf> {
    let mut waits = [100, 300, 800, 2000].into_iter();
    loop {
        let target = free_name(dir, name, is_dir);
        match move_entry(item, &target) {
            Ok(()) => return Ok(target),
            Err(e) if matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::NotFound) => return Err(e),
            Err(e) => match waits.next() {
                Some(ms) => std::thread::sleep(Duration::from_millis(ms)),
                None => return Err(e),
            },
        }
    }
}

fn move_entry(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
        done => return done,
    }
    // To another drive. Until it is complete it has a name that says so.
    let mut half = to.as_os_str().to_owned();
    half.push(".part");
    let half = PathBuf::from(half);
    let copied = copy_all(from, &half).and_then(|()| std::fs::rename(&half, to));
    if let Err(e) = copied {
        let _ = if half.is_dir() { std::fs::remove_dir_all(&half) } else { std::fs::remove_file(&half) };
        return Err(e);
    }
    // It has arrived; what cannot be deleted here goes with the folder.
    let _ = if from.is_dir() { std::fs::remove_dir_all(from) } else { std::fs::remove_file(from) };
    Ok(())
}

fn copy_all(from: &Path, to: &Path) -> io::Result<()> {
    if !from.is_dir() {
        return std::fs::copy(from, to).map(drop);
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        copy_all(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

/// `name` in `dir`, with a number when there is such a file already.
fn free_name(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let (stem, ext) = if is_dir { (name, "") } else { split_name(name) };
    let mut path = dir.join(name);
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    path
}

/// `a.zip` as `a` and `.zip`.
pub fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(root: &Path, kind: JobKind, folder: &str) -> Job {
        let mut job = Job::new("https://a.com/x", kind, root.join(folder), "best".into());
        let cfg = Config { output_dir: root.into(), seed_minutes: 0, ..Config::default() };
        job.temp_dir = temp_dir_for(&job, &cfg);
        std::fs::create_dir_all(job.work_dir()).unwrap();
        job
    }

    fn put(job: &Job, names: &[&str]) {
        for name in names {
            let path = job.work_dir().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, name).unwrap();
        }
    }

    fn list(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_video_leaves_with_its_subtitles_and_without_rubbish() {
        let root = tempfile::tempdir().unwrap();
        for (n, video) in [(1, "Film.mp4"), (2, "Film (2).mp4")] {
            let job = job(root.path(), JobKind::Video, "Videos");
            put(&job, &["Film.mp4", "Film.en.vtt", "Film.f137.mp4.part", "Film.mp4.aria2", "Film.f1.mp4.part-Frag3"]);
            let done = deliver(&job, root.path(), Some(job.work_dir().join("Film.mp4"))).unwrap().unwrap();
            assert_eq!(done, Delivered { path: root.path().join("Videos").join(video), dir: root.path().join("Videos") });
            assert_eq!(list(&done.dir).len(), 2 * n);
        }
        assert_eq!(list(&root.path().join("Videos")), ["Film (2).en.vtt", "Film (2).mp4", "Film.en.vtt", "Film.mp4"]);
        assert_eq!(list(&root.path().join("Temp")), [""; 0]);
    }

    #[test]
    fn a_torrent_moves_as_a_whole() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("Torrents/Show 1.0")).unwrap();
        let job = job(root.path(), JobKind::Magnet, "Torrents");
        put(&job, &["Show 1.0/a/1.mkv", "Show 1.0/read.txt", "abc.torrent"]);
        let done = deliver(&job, root.path(), Some(job.work_dir().join("Show 1.0/a/1.mkv"))).unwrap().unwrap();
        assert_eq!(done.path, root.path().join("Torrents").join("Show 1.0 (2)").join("a").join("1.mkv"));
        assert!(done.path.is_file() && done.dir.join("Show 1.0 (2)/read.txt").is_file());
        assert!(!job.work_dir().exists());
    }

    #[test]
    fn a_file_without_a_known_name_is_found() {
        let root = tempfile::tempdir().unwrap();
        let job = job(root.path(), JobKind::Direct, "Miscellaneous");
        put(&job, &["small", "the longest name.zip"]);
        let done = deliver(&job, root.path(), None).unwrap().unwrap();
        assert_eq!(done.path, root.path().join("Compress").join("the longest name.zip"));
    }

    #[test]
    fn without_a_temporary_folder_only_the_file_itself_moves() {
        let root = tempfile::tempdir().unwrap();
        let mut job = job(root.path(), JobKind::Direct, "Miscellaneous");
        discard(&job);
        job.temp_dir = None;
        put(&job, &["song.mp3", "of somebody else.mp3"]);
        let done = deliver(&job, root.path(), Some(job.output_dir.join("song.mp3"))).unwrap().unwrap();
        assert_eq!(done.path, root.path().join("Audios").join("song.mp3"));
        assert_eq!(list(&job.output_dir), ["of somebody else.mp3"]);
        assert_eq!(deliver(&job, root.path(), Some(job.output_dir.join("gone.bin"))), Ok(None));
    }

    #[test]
    fn only_the_folder_of_the_job_is_deleted() {
        let root = tempfile::tempdir().unwrap();
        let mut job = job(root.path(), JobKind::Direct, "Documents");
        put(&job, &["half.pdf"]);
        discard(&job);
        assert!(!job.work_dir().exists());
        std::fs::create_dir_all(&job.output_dir).unwrap();
        job.temp_dir = Some(job.output_dir.clone());
        discard(&job);
        assert!(job.output_dir.is_dir());
    }

    #[test]
    fn shared_torrents_are_written_to_their_place() {
        let cfg = Config { seed_minutes: 5, ..Config::default() };
        let new = |kind| Job::new("magnet:?xt=urn:btih:abc", kind, "C:/dl".into(), "best".into());
        assert_eq!(temp_dir_for(&new(JobKind::Magnet), &cfg), None);
        let job = new(JobKind::Direct);
        assert_eq!(temp_dir_for(&job, &cfg), Some(cfg.output_dir.join("Temp").join(job.short_id())));
    }

    #[test]
    fn copies_to_another_drive_are_complete_or_not_there() {
        let root = tempfile::tempdir().unwrap();
        let from = root.path().join("a");
        std::fs::create_dir_all(from.join("b")).unwrap();
        std::fs::write(from.join("b/c.txt"), "text").unwrap();
        copy_all(&from, &root.path().join("z")).unwrap();
        assert_eq!(std::fs::read_to_string(root.path().join("z/b/c.txt")).unwrap(), "text");
    }
}
