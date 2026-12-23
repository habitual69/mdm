//! Paste a link, pick what you want from it, download.

use std::path::Path;

use eframe::egui::{
    self, Align, Id, Key, Layout, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, ViewportCommand,
    pos2, vec2,
};
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use mdm_core::{Config, JobKind, JobState};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::anim;
use crate::app::{App, Page};
use crate::backend::Reply;
use crate::fmt;
use crate::icons::{self, Icon};
use crate::pages::downloads::Filter;
use crate::theme::{Pal, regular, semibold};
use crate::widgets::{self as w, Btn, Tab};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Auto,
    Audio,
    Silent,
}

#[derive(Debug, Deserialize)]
pub struct TorrentFile {
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Deserialize)]
pub struct Torrent {
    pub name: String,
    pub files: Vec<TorrentFile>,
    #[serde(skip)]
    pub picked: Vec<bool>,
}

#[derive(Default)]
pub struct State {
    url: String,
    pub output: Option<String>,
    pub mode: Mode,
    pub kind: String,
    pub format: String,
    advanced: bool,
    pub busy: bool,
    /// The file that `torrent` belongs to, or was asked for.
    torrent_path: String,
    torrent: Option<Result<Torrent, String>>,
    focused: bool,
}

pub fn url_id() -> Id {
    Id::unique("home-url")
}

impl State {
    pub fn url(&self) -> &str {
        self.url.trim()
    }

    pub fn set_url(&mut self, url: String) {
        // A link copied from a mail may be broken over two lines.
        self.url = url.lines().map(str::trim).collect();
        self.focused = false;
    }

    /// The link was accepted; the choices stay for the next one.
    pub fn added(&mut self) {
        self.busy = false;
        self.url.clear();
        self.format.clear();
        self.kind.clear();
        self.torrent = None;
        self.torrent_path.clear();
    }

    pub fn on_torrent(&mut self, path: &str, result: Result<Value, String>) {
        if path != self.torrent_path {
            return; // the link has changed since
        }
        self.torrent = Some(result.and_then(|v| serde_json::from_value::<Torrent>(v).map_err(|e| e.to_string())).map(|mut t| {
            t.picked = vec![true; t.files.len()];
            t
        }));
    }

    pub fn job_kind(&self) -> JobKind {
        JobKind::parse(&self.kind).unwrap_or_else(|| JobKind::detect(self.url()))
    }

    fn is_media(&self) -> bool {
        matches!(self.job_kind(), JobKind::Video | JobKind::Audio)
    }

    fn picked(&self) -> Option<(usize, &Torrent)> {
        let t = self.torrent.as_ref()?.as_ref().ok()?;
        Some((t.picked.iter().filter(|p| **p).count(), t))
    }

    /// Body for `POST /api/jobs`.
    pub fn request(&self, cfg: &Config) -> Value {
        let mut kind = self.job_kind();
        let mut format = match self.format.trim() {
            "" => "best".to_string(),
            f => f.to_string(),
        };
        if self.is_media() {
            match self.mode {
                Mode::Auto => {}
                Mode::Audio => {
                    kind = JobKind::Audio;
                    format = fmt::audio_format(cfg).to_string();
                }
                Mode::Silent => {
                    kind = JobKind::Video;
                    format = "bestvideo/best".into();
                }
            }
        }
        let mut body = json!({ "url": self.url(), "kind": kind.as_str(), "format": format });
        if let Some(dir) = self.output.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            body["output_dir"] = json!(dir);
        }
        if let Some((n, t)) = self.picked()
            && n < t.files.len()
        {
            let files: Vec<usize> = (1..).zip(&t.picked).filter(|(_, p)| **p).map(|(i, _)| i).collect();
            body["select_files"] = json!(files);
        }
        body
    }
}

fn is_local_torrent(url: &str) -> bool {
    !url.contains("://") && Path::new(url).extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent"))
}

impl App {
    pub fn submit(&mut self) {
        if self.home.url().is_empty() || self.home.busy {
            return;
        }
        if self.home.picked().is_some_and(|(n, t)| n == 0 && !t.files.is_empty()) {
            self.fail("Nothing selected", "Choose at least one file of the torrent.".into());
            return;
        }
        if fmt::is_playlist(self.home.url()) {
            self.open_playlist();
            return;
        }
        self.home.busy = true;
        self.backend.post("/api/jobs", self.home.request(&self.cfg), Reply::Added);
    }

    pub fn home_page(&mut self, ui: &mut Ui) {
        let p = Pal::of(ui.ctx());
        let url = self.home.url().to_string();
        if self.home.torrent_path != url && is_local_torrent(&url) {
            self.home.torrent = None;
            self.home.torrent_path = url.clone();
            self.backend.post("/api/torrent-info", json!({ "path": url }), Reply::Torrent { path: url.clone() });
        } else if self.home.torrent_path != url {
            self.home.torrent = None;
            self.home.torrent_path.clear();
        }

        let area = ui.max_rect();
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let m = super::margin(ui);
            let width = (area.width() - 2.0 * m).min(640.0);
            let left = area.left() + (area.width() - width) / 2.0;
            let column = Rect::from_min_size(pos2(left, ui.cursor().top()), vec2(width, f32::INFINITY));
            ui.scope_builder(egui::UiBuilder::new().max_rect(column).layout(Layout::top_down(Align::Min)), |ui| {
                ui.set_width(width);
                // The start screen stands in the middle; the form begins higher.
                let t = anim::glide(ui.ctx(), Id::unique("home-form"), f32::from(u8::from(!url.is_empty())), anim::SOFT).clamp(0.0, 1.0);
                let idle_top = ((area.height() - 330.0) * 0.42).max(20.0);
                ui.add_space(egui::lerp(idle_top..=(area.height() * 0.05).clamp(12.0, 40.0), t));
                let size = egui::lerp(112.0..=72.0, t);
                let (r, _) = ui.allocate_exact_size(vec2(width, size + 8.0), Sense::hover());
                w::glow(ui, r.center(), size * 1.25, p.accent.gamma_multiply(if p.dark { 0.20 } else { 0.16 }));
                icons::mascot(ui, r.center(), size);
                ui.add_space(egui::lerp(22.0..=14.0, t));
                self.paste_bar(ui, width);
                ui.add_space(10.0);
                ui.multiply_opacity(anim::enter(ui.ctx(), Id::unique("home-part"), url.is_empty()));
                if url.is_empty() {
                    self.start_hints(ui);
                } else {
                    self.add_card(ui);
                }
                ui.add_space(24.0);
            });
        });
    }

    fn paste_bar(&mut self, ui: &mut Ui, width: f32) {
        let p = Pal::of(ui.ctx());
        let (rect, _) = ui.allocate_exact_size(vec2(width, 52.0), Sense::hover());
        let focused = ui.memory(|m| m.has_focus(url_id()));
        let line = if focused { Stroke::new(1.5, p.accent_text) } else { Stroke::new(1.0, p.line) };
        ui.painter().rect(rect, 26, p.raised, line, StrokeKind::Inside);

        let mut right = rect.right() - 10.0;
        let slot = |right: &mut f32, w: f32| {
            let r = Rect::from_min_max(pos2(*right - w, rect.center().y - 17.0), pos2(*right, rect.center().y + 17.0));
            *right -= w + 4.0;
            r
        };
        let r = slot(&mut right, 92.0);
        let paste = ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
            Btn::secondary("Paste").icon(Icon::Clipboard).width(92.0).show(ui)
        });
        if paste.inner.on_hover_text("Paste a link (Ctrl+V)").clicked() {
            // Without focus, the pasted text replaces the whole link.
            ui.memory_mut(|m| m.surrender_focus(url_id()));
            self.home.url.clear();
            ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
        }
        let r = slot(&mut right, 34.0);
        if w::icon_btn_at(ui, r, Id::unique("pick-torrent"), Icon::Magnet, "Open a .torrent file", false).clicked() {
            self.backend.pick_torrent();
        }
        if !self.home.url.is_empty() {
            let r = slot(&mut right, 34.0);
            if w::icon_btn_at(ui, r, Id::unique("clear-url"), Icon::Close, "Clear", false).clicked() {
                self.home.url.clear();
                self.home.focused = false;
            }
        }
        let icon = if self.home.url().is_empty() { Icon::Download } else { kind_icon(self.home.job_kind()) };
        icons::paint(ui, icon, rect.left_center() + vec2(26.0, 0.0), 19.0, if focused { p.accent_text } else { p.muted });
        let field = Rect::from_min_max(pos2(rect.left() + 46.0, rect.top() + 6.0), pos2(right - 4.0, rect.bottom() - 6.0));
        let resp = w::bare_input(ui, field, url_id(), &mut self.home.url, "Paste a link, magnet or torrent", "Link", 15.0);
        if !std::mem::replace(&mut self.home.focused, true) {
            resp.request_focus();
            // Behind the link, so that typing goes on there.
            let mut edit = TextEditState::load(ui.ctx(), url_id()).unwrap_or_default();
            let end = CCursor::new(self.home.url.chars().count());
            edit.cursor.set_char_range(Some(CCursorRange::one(end)));
            edit.store(ui.ctx(), url_id());
        }
        if resp.lost_focus() {
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                self.submit();
            } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                self.home.url.clear();
            }
        }
    }

    fn start_hints(&mut self, ui: &mut Ui) {
        let p = Pal::of(ui.ctx());
        ui.vertical_centered(|ui| {
            w::label(
                ui,
                "Works with YouTube, Instagram, TikTok and 1,000+ other sites.\nTorrents and magnets run through aria2.",
                regular(13.0),
                p.muted,
            );
        });
        ui.add_space(14.0);
        let n = |s: JobState| self.jobs.iter().filter(|j| j.state == s).count();
        let stats = [
            (n(JobState::Running), "running", Filter::Active),
            (n(JobState::Queued), "queued", Filter::Active),
            (n(JobState::Done), "finished", Filter::Downloaded),
        ];
        let each = 104.0;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
        let x0 = rect.center().x - each * 1.5 - 8.0;
        for (i, (count, word, filter)) in stats.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(x0 + i as f32 * (each + 8.0), rect.top()), vec2(each, 58.0));
            let resp = ui.interact(r, Id::unique(("stat", i)), Sense::click());
            let name = format!("{count} {word}");
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &name));
            let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
            ui.painter().rect(r, 10, p.bg.lerp_to_gamma(p.hover, hot), Stroke::new(1.0, p.line), StrokeKind::Inside);
            let ink = if count > 0 && i == 0 { p.accent_text } else { p.text };
            w::center_text(ui, r.center() - vec2(0.0, 9.0), &count.to_string(), semibold(18.0), ink);
            w::center_text(ui, r.center() + vec2(0.0, 13.0), word, regular(12.0), p.muted);
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.downloads.filter = filter;
                self.category = None;
                self.go(Page::Downloads);
            }
        }
    }

    fn add_card(&mut self, ui: &mut Ui) {
        let p = Pal::of(ui.ctx());
        let kind = self.home.job_kind();
        let playlist = fmt::is_playlist(self.home.url());
        w::card(ui, |ui| {
            let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            icons::paint(ui, kind_icon(kind), head.left_center() + vec2(9.0, 0.0), 18.0, p.accent_text);
            let site = fmt::site(self.home.url(), kind);
            let used = w::text_at(ui, head.left_center() + vec2(27.0, 0.0), &site, semibold(14.5), p.text, head.width() - 120.0);
            let what = if playlist { "Playlist" } else { kind_name(kind) };
            if site != what {
                w::text_at(ui, head.left_center() + vec2(35.0 + used, 0.5), what, regular(13.0), p.muted, 110.0);
            }

            if let Some(t) = &mut self.home.torrent {
                ui.add_space(4.0);
                torrent_files(ui, t);
            } else if !self.home.torrent_path.is_empty() {
                w::note(ui, "Reading the torrent…");
            }

            if self.home.is_media() && !playlist {
                ui.add_space(2.0);
                let tabs = [
                    Tab { text: "Auto", icon: Some(Icon::Spark), count: None },
                    Tab { text: "Audio only", icon: Some(Icon::Audio), count: None },
                    Tab { text: "Video, no sound", icon: Some(Icon::Muted), count: None },
                ];
                if let Some(i) = w::segments(ui, "mode", &tabs, self.home.mode as usize, true) {
                    self.home.mode = [Mode::Auto, Mode::Audio, Mode::Silent][i];
                }
                let height = match self.cfg.ytdlp_max_height {
                    0 => "Best quality available".to_string(),
                    h => format!("Best quality up to {h}p"),
                };
                w::note(ui, match self.home.mode {
                    Mode::Auto => format!("{height}, saved as {}.", self.cfg.ytdlp_merge_format.to_uppercase()),
                    Mode::Audio => format!("Only the sound, saved as {}.", fmt::audio_format(&self.cfg).to_uppercase()),
                    Mode::Silent => format!("{height}, without the sound."),
                });
            }

            ui.add_space(2.0);
            let verb = match (playlist, kind) {
                (true, _) => "Choose videos…".to_string(),
                (_, JobKind::Video) if self.home.mode == Mode::Audio => "Download audio".into(),
                _ => format!("Download {}", kind_name(kind).to_lowercase()),
            };
            let btn = Btn::primary(&verb).icon(if playlist { Icon::List } else { Icon::Download });
            if btn.width(ui.available_width()).height(44.0).busy(self.home.busy).show(ui).clicked() {
                self.submit();
            }

            ui.add_space(2.0);
            w::label(ui, "Save to", semibold(12.5), p.muted);
            let mut dir = self.home.output.clone().unwrap_or_else(|| self.cfg.output_dir.to_string_lossy().into_owned());
            ui.horizontal(|ui| {
                let width = ui.available_width() - 34.0 - 8.0;
                let field = w::input(ui, Id::unique("home-output"), &mut dir, "Download folder", "Download folder", width, None);
                if field.changed() {
                    self.home.output = Some(dir.clone());
                }
                if Btn::secondary("").icon(Icon::Folder).width(34.0).show(ui).on_hover_text("Choose a folder").clicked() {
                    self.backend.pick_folder(dir.clone().into());
                }
            });
            if self.home.output.is_none() {
                w::note(ui, "Files are sorted into folders such as Videos, Audios and Document.");
            }

            let mut open = self.home.advanced;
            w::fold(ui, "Advanced", &mut open, |ui| {
                w::row(ui, "Type", "How the link is downloaded.", 190.0, |ui| {
                    let types = [
                        ("", "Detect"), ("video", "Video"), ("audio", "Audio"), ("direct", "File"),
                        ("magnet", "Magnet"), ("torrent", "Torrent"),
                    ];
                    w::select(ui, Id::unique("home-kind"), &mut self.home.kind, &types, 190.0, "Type");
                });
                if self.home.is_media() && self.home.mode == Mode::Auto {
                    w::row(ui, "Format selector", "For yt-dlp, for example “bv*[height<=720]+ba/b”.", 240.0, |ui| {
                        let id = Id::unique("home-format");
                        w::input(ui, id, &mut self.home.format, "best", "Format selector", ui.available_width().min(240.0), None);
                    });
                }
            });
            self.home.advanced = open;
        });
    }
}

fn torrent_files(ui: &mut Ui, torrent: &mut Result<Torrent, String>) {
    let p = Pal::of(ui.ctx());
    let t = match torrent {
        Ok(t) => t,
        Err(e) => {
            w::label(ui, format!("This torrent cannot be read: {e}"), regular(13.0), p.bad);
            return;
        }
    };
    w::label(ui, &t.name, regular(13.0), p.text);
    let picked = t.picked.iter().filter(|x| **x).count();
    let size: u64 = t.files.iter().zip(&t.picked).filter(|(_, x)| **x).map(|(f, _)| f.size).sum();
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let all = if picked == t.files.len() { Some(true) } else if picked == 0 { Some(false) } else { None };
    if w::checkbox_at(ui, r.left_center() + vec2(11.0, 0.0), Id::unique("torrent-all"), all, "All files").clicked() {
        t.picked.fill(all != Some(true));
    }
    let text = format!("{picked} of {} · {}", fmt::count(t.files.len(), "file", "files"), fmt::bytes(size as i64));
    w::text_at(ui, r.left_center() + vec2(30.0, 0.0), &text, semibold(12.5), p.muted, r.width() - 30.0);
    w::separator(ui);
    let row = 28.0;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical().id_salt("torrent-files").max_height(200.0).auto_shrink([false, true]).show_rows(ui, row, t.files.len(), |ui, range| {
            for i in range {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::click());
                let file = &t.files[i];
                if resp.hovered() {
                    ui.painter().rect_filled(r, 6, p.hover);
                }
                let id = Id::unique(("torrent-file", i));
                let boxed = w::checkbox_at(ui, r.left_center() + vec2(11.0, 0.0), id, Some(t.picked[i]), &file.name);
                if boxed.clicked() || resp.clicked() {
                    t.picked[i] = !t.picked[i];
                }
                icons::paint(ui, fmt::file_icon(&file.name), r.left_center() + vec2(38.0, 0.0), 16.0, p.muted);
                let size = w::galley(ui, &fmt::bytes(file.size as i64), regular(12.0), p.muted, 90.0, 1);
                let sx = r.right() - size.size().x - 10.0;
                ui.painter().galley(pos2(sx, r.center().y - size.size().y / 2.0), size, p.muted);
                let max = sx - r.left() - 62.0;
                let ink = if t.picked[i] { p.text } else { p.muted };
                w::text_at(ui, r.left_center() + vec2(52.0, 0.0), &fmt::middle(&file.name, (max / 6.6) as usize), regular(13.0), ink, max);
            }
        });
    });
}

fn kind_icon(kind: JobKind) -> Icon {
    match kind {
        JobKind::Video => Icon::Video,
        JobKind::Audio => Icon::Audio,
        JobKind::Direct => Icon::File,
        JobKind::Magnet | JobKind::Torrent => Icon::Magnet,
    }
}

fn kind_name(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Video => "Video",
        JobKind::Audio => "Audio",
        JobKind::Direct => "File",
        JobKind::Magnet | JobKind::Torrent => "Torrent",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(url: &str) -> State {
        let mut s = State::default();
        s.set_url(url.into());
        s
    }

    #[test]
    fn what_is_asked_for_is_what_is_sent() {
        let cfg = Config { ytdlp_audio_format: "best".into(), ..Config::default() };
        let mut s = state(" https://youtu.be/dQw4w9WgXcQ \n");
        assert_eq!(s.request(&cfg), json!({ "url": "https://youtu.be/dQw4w9WgXcQ", "kind": "video", "format": "best" }));
        s.mode = Mode::Audio;
        assert_eq!(s.request(&cfg)["kind"], "audio");
        assert_eq!(s.request(&cfg)["format"], "mp3");
        s.mode = Mode::Silent;
        s.output = Some("D:/x".into());
        assert_eq!(s.request(&cfg)["format"], "bestvideo/best");
        assert_eq!(s.request(&cfg)["output_dir"], "D:/x");
        // The choice for videos does not touch other downloads.
        let mut s = state("https://e.com/a.zip");
        s.mode = Mode::Audio;
        assert_eq!(s.request(&cfg)["kind"], "direct");
    }

    #[test]
    fn torrent_selection_counts_from_one() {
        let cfg = Config::default();
        let mut s = state("C:/a.torrent");
        s.torrent_path = "C:/a.torrent".into();
        let info = json!({ "name": "a", "total": 3, "files": [{ "name": "x", "size": 1 }, { "name": "y", "size": 2 }] });
        s.on_torrent("C:/other.torrent", Ok(info.clone()));
        assert!(s.torrent.is_none(), "answer for another file");
        s.on_torrent("C:/a.torrent", Ok(info));
        assert_eq!(s.request(&cfg).get("select_files"), None, "all files");
        s.torrent.as_mut().unwrap().as_mut().unwrap().picked[0] = false;
        assert_eq!(s.request(&cfg)["select_files"], json!([2]));
    }

    #[test]
    fn local_torrents() {
        assert!(is_local_torrent(r"C:\dl\a.TORRENT"));
        assert!(!is_local_torrent("https://e.com/a.torrent"));
        assert!(!is_local_torrent("magnet:?xt=1"));
    }
}
