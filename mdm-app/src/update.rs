//! A new version of mDm: told about, shown, and installed after a click.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Context, Id, Layout, Modal, OpenUrl, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use serde::Deserialize;
use serde_json::Value;

use crate::app::{App, ToastAction};
use crate::backend::Reply;
use crate::fmt;
use crate::icons::Icon;
use crate::theme::{Pal, bold, regular, semibold};
use crate::widgets::{self as w, Btn};

/// Name of the program in the Windows packages.
const WINDOWS_EXE: &str = "mDm Media Download Manager.exe";

// --- how this copy came here ----------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Install {
    /// By the Windows installer, into this folder.
    Setup(PathBuf),
    /// Unpacked from the ZIP into this folder.
    Portable(PathBuf),
    AppImage(PathBuf),
    /// By a package manager, by hand, or built here: not ours to replace.
    Manual,
}

impl Install {
    pub fn find() -> Install {
        let exe = std::env::current_exe().unwrap_or_default();
        Install::of(&exe, std::env::var_os("APPIMAGE").map(PathBuf::from))
    }

    fn of(exe: &Path, appimage: Option<PathBuf>) -> Install {
        if cfg!(target_os = "linux")
            && let Some(path) = appimage.filter(|p| p.is_file())
        {
            return Install::AppImage(path);
        }
        let dir = exe.parent().unwrap_or(Path::new(""));
        if !cfg!(windows) || exe.file_name().is_none_or(|n| n != WINDOWS_EXE) {
            Install::Manual
        } else if dir.join("uninstall.exe").is_file() {
            Install::Setup(dir.into())
        } else if dir.join("bin").is_dir() && mdm_core::is_dir_writable(dir) {
            Install::Portable(dir.into())
        } else {
            Install::Manual
        }
    }

    /// The file of a release that belongs to this copy.
    fn package(&self, version: &str) -> Option<String> {
        match self {
            Install::Setup(_) => Some(format!("mDm_Setup_{version}_x64.exe")),
            Install::Portable(_) => Some(format!("mDm_Portable_{version}_x64.zip")),
            Install::AppImage(_) if cfg!(target_arch = "x86_64") => Some(format!("mDm_{version}_amd64.AppImage")),
            _ => None,
        }
    }
}

/// Downloaded and checked; installed when mDm has ended.
pub struct Prepared {
    install: Install,
    /// The package, or the folder it was unpacked into.
    package: PathBuf,
}

fn downloads_dir() -> PathBuf {
    mdm_core::data_dir().join("updates")
}

pub async fn prepare(
    install: Install,
    version: String,
    proxy: Option<String>,
    progress: impl Fn(u64, u64),
) -> Result<Prepared, String> {
    let name = install.package(&version).ok_or("There is no package for this computer.")?;
    let up = mdm_bins::app_update::Updater::new(proxy.as_deref()).map_err(|e| e.to_string())?;
    let mut package = up.download(&version, &name, &downloads_dir(), progress).await.map_err(|e| e.to_string())?;
    if let Install::Portable(dir) = &install {
        // Next to the program: moving files from there cannot run out of space.
        let staged = dir.join(".mdm-update");
        let zip = std::mem::replace(&mut package, staged.clone());
        tokio::task::spawn_blocking(move || unpack(&zip, &staged)).await.map_err(|e| e.to_string())??;
    }
    Ok(Prepared { install, package })
}

fn unpack(zip: &Path, to: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    mdm_bins::app_update::unpack(zip, to).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(zip);
    if to.join(WINDOWS_EXE).is_file() { Ok(()) } else { Err("The package has other contents than expected.".into()) }
}

impl Prepared {
    /// Replace this copy and start the new one. Nothing of mDm may run any more.
    pub fn install(self) -> io::Result<()> {
        match &self.install {
            Install::Setup(dir) => run_setup(&self.package, dir),
            Install::Portable(dir) => {
                let swapped = swap(&self.package, dir);
                let _ = std::fs::remove_dir_all(&self.package);
                swapped?;
                Command::new(dir.join(WINDOWS_EXE)).spawn().map(drop)
            }
            Install::AppImage(path) => {
                // First beside the old one: the data folder may be on another disk.
                let new = path.with_extension("AppImage.new");
                std::fs::copy(&self.package, &new)?;
                std::fs::set_permissions(&new, std::fs::metadata(path)?.permissions())?;
                std::fs::rename(&new, path)?;
                Command::new(path).spawn().map(drop)
            }
            Install::Manual => Err(io::Error::other("this copy of mDm is updated by hand")),
        }
    }
}

/// `/UPDATE` starts mDm again in the end. `/D` has to be last, without quotes.
#[cfg(windows)]
fn run_setup(setup: &Path, dir: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    Command::new(setup).raw_arg(format!("/S /UPDATE /D={}", dir.display())).spawn().map(drop)
}

#[cfg(not(windows))]
fn run_setup(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

fn old_name(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".mdm-old");
    name.into()
}

/// Move everything in `from` to the same place in `to`: all of it or nothing.
/// Files in use can be renamed on Windows, but not overwritten.
fn swap(from: &Path, to: &Path) -> io::Result<()> {
    fn files(dir: &Path, all: &mut Vec<PathBuf>) -> io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() { files(&path, all)? } else { all.push(path) }
        }
        Ok(())
    }
    let mut all = Vec::new();
    files(from, &mut all)?;
    let mut done: Vec<(PathBuf, bool)> = Vec::new();
    let mut step = |new: &Path| {
        let target = to.join(new.strip_prefix(from).map_err(io::Error::other)?);
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let there = target.exists();
        if there {
            let _ = std::fs::remove_file(old_name(&target));
            std::fs::rename(&target, old_name(&target))?;
        }
        done.push((target.clone(), there));
        std::fs::rename(new, &target)
    };
    if let Err(e) = all.iter().try_for_each(|f| step(f)) {
        for (target, there) in done.iter().rev() {
            let _ = std::fs::remove_file(target);
            if *there {
                let _ = std::fs::rename(old_name(target), target);
            }
        }
        return Err(e);
    }
    for (target, _) in &done {
        let _ = std::fs::remove_file(old_name(target));
    }
    Ok(())
}

/// Remove what the last update could not remove while it was in use.
pub fn clean_up() {
    let _ = std::fs::remove_dir_all(downloads_dir());
    if let Install::Portable(dir) = Install::find() {
        let _ = std::fs::remove_file(old_name(&dir.join(WINDOWS_EXE)));
        let _ = std::fs::remove_dir_all(dir.join(".mdm-update"));
    }
}

// --- in the window ----------------------------------------------------------------

/// Answer of `/api/app/update`.
#[derive(Clone, Debug, Deserialize)]
pub struct Info {
    pub version: String,
    pub available: bool,
    pub notes: String,
    pub page: String,
}

pub enum Step {
    Idle,
    Loading { done: u64, total: u64, task: Option<tokio::task::AbortHandle> },
    Failed(String),
}

pub struct State {
    pub info: Option<Info>,
    pub install: Install,
    pub step: Step,
    pub open: bool,
    checking: bool,
    error: Option<String>,
    next_check: Instant,
    /// Tell about it when somebody looks at the window.
    announce: bool,
    /// Names the version that was already announced.
    pub seen_file: Option<PathBuf>,
    pub prepared: Option<Prepared>,
}

impl Default for State {
    fn default() -> State {
        State {
            info: None,
            install: Install::find(),
            step: Step::Idle,
            open: false,
            checking: false,
            error: None,
            // The start has enough to do.
            next_check: Instant::now() + Duration::from_secs(8),
            announce: false,
            seen_file: None,
            prepared: None,
        }
    }
}

impl State {
    pub fn available(&self) -> Option<&Info> {
        self.info.as_ref().filter(|i| i.available)
    }
}

impl App {
    /// Once a day, also while the window is hidden.
    pub fn check_for_updates(&mut self, ctx: &Context) {
        if !self.cfg.check_updates {
            return;
        }
        let now = Instant::now();
        if now >= self.update.next_check {
            self.update.next_check = now + Duration::from_secs(24 * 3600);
            self.backend.get("/api/app/update", Reply::Update { asked: false });
        }
        ctx.request_repaint_after(self.update.next_check.saturating_duration_since(now));
    }

    fn check_now(&mut self) {
        self.update.checking = true;
        self.update.error = None;
        self.backend.get("/api/app/update?refresh=true", Reply::Update { asked: true });
    }

    pub fn on_update_info(&mut self, asked: bool, result: Result<Value, String>) {
        let result = result.and_then(|v| serde_json::from_value::<Info>(v).map_err(|e| e.to_string()));
        let u = &mut self.update;
        if asked {
            u.checking = false;
        }
        match result {
            Ok(info) => {
                u.error = None;
                let seen = u.seen_file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
                u.announce = info.available && !asked && seen.as_deref() != Some(&info.version);
                u.open |= info.available && asked;
                u.info = Some(info);
            }
            Err(e) if asked => u.error = Some(e),
            Err(e) => {
                tracing::info!("no answer about new versions: {e}");
                u.next_check = Instant::now() + Duration::from_secs(3600);
            }
        }
    }

    /// Once for every version, in a message that does not get in the way.
    pub fn announce_update(&mut self) {
        if !std::mem::take(&mut self.update.announce) {
            return;
        }
        let Some(version) = self.update.available().map(|i| i.version.clone()) else { return };
        if let Some(file) = &self.update.seen_file {
            let _ = std::fs::write(file, &version);
        }
        self.toast(true, &format!("mDm {version} is available"), "You find it later under About.".into(), Some(ToastAction::Update), 12.0);
    }

    pub fn on_update_progress(&mut self, done: u64, total: u64) {
        if let Step::Loading { done: d, total: t, .. } = &mut self.update.step {
            (*d, *t) = (done, total);
        }
    }

    pub fn on_update_ready(&mut self, result: Result<Prepared, String>) {
        if !matches!(self.update.step, Step::Loading { .. }) {
            return; // cancelled
        }
        match result {
            Ok(prepared) => {
                self.update.prepared = Some(prepared);
                self.quit = true;
            }
            Err(e) => self.update.step = Step::Failed(e),
        }
    }

    fn start_update(&mut self) {
        let Some(info) = self.update.available() else { return };
        let task = self.backend.fetch_update(self.update.install.clone(), info.version.clone());
        self.update.step = Step::Loading { done: 0, total: 0, task };
    }

    /// Card on the About page.
    pub fn update_card(&mut self, ui: &mut Ui) {
        w::card(ui, |ui| {
            let u = &self.update;
            let new = u.available().is_some();
            let text = match (&u.error, &u.info) {
                (Some(e), _) => format!("GitHub did not answer: {e}"),
                (_, Some(i)) if i.available => format!("mDm {} is available. You have {}.", i.version, env!("CARGO_PKG_VERSION")),
                (_, Some(_)) => "This is the newest version.".into(),
                _ if self.cfg.check_updates => "mDm looks for new versions once a day.".into(),
                _ => "Automatic checks are off in the settings.".into(),
            };
            let checking = u.checking;
            let (mut show, mut check) = (false, false);
            w::row(ui, "Updates", &text, 190.0, |ui| {
                if new {
                    show = Btn::primary("What is new").icon(Icon::Spark).show(ui).clicked();
                } else {
                    check = Btn::secondary("Check now").icon(Icon::Retry).busy(checking).show(ui).clicked();
                }
            });
            self.update.open |= show;
            if check {
                self.check_now();
            }
        });
    }

    pub fn update_dialog(&mut self, ctx: &Context) {
        if !self.update.open {
            return;
        }
        let Some(info) = self.update.available().cloned() else {
            self.update.open = false;
            return;
        };
        let p = Pal::of(ctx);
        let screen = ctx.content_rect();
        let (mut close, mut start, mut cancel) = (false, false, false);
        let manual = self.update.install.package(&info.version).is_none();
        let modal = Modal::new(Id::unique("update")).frame(w::dialog_frame(&p)).backdrop_color(Color32::from_black_alpha(140)).show(ctx, |ui| {
            ui.set_width((screen.width() - 60.0).min(540.0));
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
            w::text_at(ui, pos2(r.left(), r.top() + 13.0), &format!("mDm {} is available", info.version), bold(18.0), p.text, r.width() - 48.0);
            let have = format!("You have version {}.", env!("CARGO_PKG_VERSION"));
            w::text_at(ui, pos2(r.left(), r.top() + 35.0), &have, regular(12.5), p.muted, r.width() - 48.0);
            let x = Rect::from_min_size(pos2(r.right() - 32.0, r.top()), vec2(32.0, 32.0));
            close |= w::icon_btn_at(ui, x, Id::unique("update-close"), Icon::Close, "Close", false).clicked();
            ui.add_space(4.0);
            w::separator(ui);
            ScrollArea::vertical().id_salt("update-notes").max_height((screen.height() - 270.0).clamp(80.0, 340.0)).auto_shrink([false, true]).show(ui, |ui| {
                ui.set_max_width(ui.available_width() - 12.0);
                notes(ui, &p, &info.notes);
                ui.add_space(8.0);
            });
            w::separator(ui);
            ui.add_space(4.0);

            match &self.update.step {
                Step::Loading { done, total, .. } => {
                    let text = match total {
                        0 => "Downloading…".into(),
                        t if done == t => "Almost ready…".into(),
                        t => format!("Downloading: {} of {}", fmt::bytes(*done as i64), fmt::bytes(*t as i64)),
                    };
                    w::label(ui, text, regular(13.0), p.text);
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
                    w::progress(ui, r.shrink2(vec2(0.0, 1.0)), *done as f32 / (*total).max(1) as f32, p.accent);
                }
                Step::Failed(e) => {
                    let g = w::galley(ui, &format!("The update did not work: {e}"), regular(13.0), p.bad, ui.available_width(), 3);
                    ui.add(egui::Label::new(g)).on_hover_text(e);
                }
                Step::Idle if manual => {
                    w::label(ui, "This copy was not installed by the mDm installer, so please download the new version yourself.", regular(13.0), p.muted);
                }
                Step::Idle => {
                    let n = self.totals.running;
                    let running = match n {
                        0 => String::new(),
                        _ => format!(" {} will stop and go on after that.", fmt::count(n, "running download", "running downloads")),
                    };
                    w::label(ui, format!("mDm downloads the update, closes and opens again.{running}"), regular(13.0), p.muted);
                }
            }
            ui.add_space(4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match &self.update.step {
                Step::Loading { .. } => cancel = Btn::secondary("Cancel").show(ui).clicked(),
                step => {
                    let again = matches!(step, Step::Failed(_));
                    let label = match (manual, again) {
                        (true, _) => "Open the download page",
                        (_, true) => "Try again",
                        _ => "Update and restart",
                    };
                    if Btn::primary(label).icon(if manual { Icon::External } else { Icon::Download }).show(ui).clicked() {
                        if manual {
                            ui.ctx().open_url(OpenUrl::new_tab(&info.page));
                            close = true;
                        } else {
                            start = true;
                        }
                    }
                    close |= Btn::secondary("Later").show(ui).clicked();
                }
            });
        });
        if start {
            self.start_update();
        }
        close |= modal.should_close();
        if cancel || close {
            if let Step::Loading { task: Some(task), .. } = &self.update.step {
                task.abort();
            }
            self.update.step = Step::Idle;
        }
        self.update.open = !close;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    Head,
    Point,
    Text,
}

/// Enough of Markdown to read release notes: links show their text, pictures
/// and raw HTML are left out.
fn simplify(markdown: &str) -> Vec<(Line, String)> {
    let mut out = Vec::new();
    for line in markdown.lines().map(str::trim) {
        let (kind, text) = if line.starts_with('#') {
            (Line::Head, line.trim_start_matches('#'))
        } else if let Some(t) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            (Line::Point, t)
        } else {
            (Line::Text, line)
        };
        let text = text.trim().replace("**", "").replace('`', "");
        // *one* or _more words_: only around whole words, as names have both.
        let mut text = text.split(' ').map(plain).collect::<Vec<_>>().join(" ");
        if text.starts_with('<') || text.starts_with("![") {
            continue;
        }
        while let Some(mid) = text.find("](") {
            let (Some(start), Some(end)) = (text[..mid].rfind('['), text[mid..].find(')')) else { break };
            text = format!("{}{}{}", &text[..start], &text[start + 1..mid], &text[mid + end + 1..]);
        }
        if !text.is_empty() {
            out.push((kind, text));
        }
    }
    out
}

/// A word without the `*` or `_` around it.
fn plain(word: &str) -> String {
    let start = word.trim_start_matches(['*', '_']);
    let tail = start.trim_end_matches(['.', ',', ':', ';', '!', '?', ')']);
    format!("{}{}", tail.trim_end_matches(['*', '_']), &start[tail.len()..])
}

fn notes(ui: &mut Ui, p: &Pal, markdown: &str) {
    let lines = simplify(markdown);
    if lines.is_empty() {
        w::note(ui, "There are no notes for this version.");
    }
    for (kind, text) in lines {
        match kind {
            Line::Head => {
                ui.add_space(6.0);
                w::label(ui, text, semibold(14.5), p.text);
            }
            Line::Text => {
                w::label(ui, text, regular(13.0), p.text);
            }
            Line::Point => {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 17.0), Sense::hover());
                    ui.painter().circle_filled(r.center() - vec2(2.0, 0.0), 2.0, p.accent_text);
                    ui.vertical(|ui| w::label(ui, text, regular(13.0), p.text));
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_notes_become_readable() {
        let md = "## New\n\n- **Fast:** see [the docs](https://e.com/a) or `mdm`\n<img src=x>\n![p](x.png)\nText [a](b) and [c](d), a_b, *not now*.\nBroken [x](y";
        let expect = [
            (Line::Head, "New"),
            (Line::Point, "Fast: see the docs or mdm"),
            (Line::Text, "Text a and c, a_b, not now."),
            (Line::Text, "Broken [x](y"),
        ];
        assert_eq!(simplify(md), expect.map(|(k, t)| (k, t.to_string())));
    }

    /// The scripts that make the packages decide about the names.
    #[test]
    fn package_names_are_those_of_the_release() {
        let windows = include_str!("../../scripts/package-windows.ps1");
        let nsi = include_str!("../../scripts/installer.nsi");
        let linux = include_str!("../../scripts/package-linux.sh");
        assert!(nsi.contains(&format!(r"dist\{}", Install::Setup("x".into()).package("${PRODUCT_VERSION}").unwrap())));
        assert!(nsi.contains(&format!("MAIN_EXE \"{WINDOWS_EXE}\"")) && nsi.contains("/UPDATE"));
        assert!(windows.contains(&Install::Portable("x".into()).package("${Version}").unwrap()));
        assert!(windows.contains(&format!("$PackageDir \"{WINDOWS_EXE}\"")));
        assert!(linux.contains("mDm_${version}_${arch}.AppImage"));
    }

    #[test]
    fn every_kind_of_copy_is_recognized() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join(WINDOWS_EXE);
        assert_eq!(Install::of(&dir.path().join("mdm-app.exe"), None), Install::Manual);
        assert_eq!(Install::of(&exe, None), Install::Manual, "alone in a folder");
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        let on_windows = |i| if cfg!(windows) { i } else { Install::Manual };
        assert_eq!(Install::of(&exe, None), on_windows(Install::Portable(dir.path().into())));
        std::fs::write(dir.path().join("uninstall.exe"), "").unwrap();
        assert_eq!(Install::of(&exe, None), on_windows(Install::Setup(dir.path().into())));
        assert_eq!(Install::Manual.package("1.0.0"), None);
    }

    #[test]
    fn a_portable_copy_is_replaced_completely_or_not_at_all() {
        let dir = tempfile::tempdir().unwrap();
        let (new, app) = (dir.path().join("new"), dir.path().join("app"));
        let write = |p: PathBuf, text: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        let read = |p: &str| std::fs::read_to_string(app.join(p)).unwrap_or_default();
        let fill = || {
            write(new.join("a.exe"), "new");
            write(new.join("bin/b.exe"), "new");
            write(new.join("ext/c.js"), "new");
        };
        write(app.join("a.exe"), "old");
        write(app.join("bin/b.exe"), "old");
        write(app.join("mine.txt"), "mine");

        // A folder is in the way of the last file.
        fill();
        write(app.join("ext/c.js/x"), "");
        write(app.join("ext/c.js.mdm-old/x"), "");
        assert!(swap(&new, &app).is_err());
        assert_eq!((read("a.exe"), read("bin/b.exe")), ("old".into(), "old".into()));

        std::fs::remove_dir_all(app.join("ext")).unwrap();
        let _ = std::fs::remove_dir_all(&new);
        fill();
        swap(&new, &app).unwrap();
        assert_eq!((read("a.exe"), read("bin/b.exe"), read("ext/c.js")), ("new".into(), "new".into(), "new".into()));
        assert_eq!(read("mine.txt"), "mine");
        assert!(!app.join("a.exe.mdm-old").exists());
    }
}
