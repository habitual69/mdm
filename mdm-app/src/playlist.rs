//! Dialog to choose videos of a playlist.

use eframe::egui::{
    self, Align, Color32, Context, Id, Layout, Modal, Rect, ScrollArea, Sense, Stroke, StrokeKind,
    Ui, pos2, vec2,
};
use mdm_core::Config;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::App;
use crate::backend::Reply;
use crate::fmt;
use crate::icons::Icon;
use crate::pages::home::Mode;
use crate::theme::{self, Pal, bold, regular, semibold};
use crate::widgets::{self as w, Btn};

#[derive(Clone, Debug, Deserialize)]
pub struct Entry {
    #[serde(default)]
    pub index: u32,
    #[serde(default)]
    pub title: Option<String>,
    pub url: String,
    #[serde(default)]
    pub duration_string: Option<String>,
    #[serde(default)]
    pub uploader: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Info {
    is_playlist: bool,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    uploader: Option<String>,
    #[serde(default)]
    single_video_url: Option<String>,
    #[serde(default)]
    single_video_title: Option<String>,
    #[serde(default)]
    entries: Vec<Entry>,
}

pub struct State {
    seq: u64,
    /// Request for the link itself, if it turns out to be a single video.
    single: Value,
    info: Option<Result<Info, String>>,
    picked: Vec<bool>,
    filter: String,
    format: String,
    pub busy: bool,
}

const FORMATS: [(&str, &str); 7] = [
    ("auto", "Video, best quality"),
    ("1080", "Video, up to 1080p"),
    ("720", "Video, up to 720p"),
    ("audio", "Audio, as in the settings"),
    ("mp3", "Audio, MP3"),
    ("m4a", "Audio, M4A"),
    ("flac", "Audio, FLAC"),
];

/// (kind, format) for the API.
fn format_of(choice: &str, cfg: &Config) -> (&'static str, String) {
    match choice {
        "1080" | "720" => {
            let h = choice;
            ("video", format!("bv*[height<={h}]+ba/b[height<={h}][acodec!=none]/best"))
        }
        "audio" => ("audio", fmt::audio_format(cfg).into()),
        "mp3" | "m4a" | "flac" => ("audio", choice.into()),
        _ => ("video", "best".into()),
    }
}

impl State {
    fn matching(&self, info: &Info) -> Vec<usize> {
        let f = self.filter.trim().to_lowercase();
        let fits = |e: &Entry| f.is_empty() || e.title.as_deref().unwrap_or(&e.url).to_lowercase().contains(&f);
        info.entries.iter().enumerate().filter(|(_, e)| fits(e)).map(|(i, _)| i).collect()
    }

    fn jobs(&self, info: &Info, cfg: &Config) -> Vec<Value> {
        let (kind, format) = format_of(&self.format, cfg);
        let chosen = info.entries.iter().zip(&self.picked).filter(|(_, p)| **p);
        chosen
            .map(|(e, _)| {
                let mut job = json!({ "url": e.url, "title": e.title, "kind": kind, "format": format });
                if let Some(dir) = self.single.get("output_dir") {
                    job["output_dir"] = dir.clone();
                }
                job
            })
            .collect()
    }
}

impl App {
    pub fn open_playlist(&mut self) {
        self.playlist_seq += 1;
        let seq = self.playlist_seq;
        let url = self.home.url().to_string();
        let format = if self.home.mode == Mode::Audio { "audio" } else { "auto" };
        self.playlist = Some(State {
            seq,
            single: self.home.request(&self.cfg),
            info: None,
            picked: Vec::new(),
            filter: String::new(),
            format: format.into(),
            busy: false,
        });
        self.backend.post("/api/playlist-info", json!({ "url": url }), Reply::Playlist { seq });
    }

    pub fn on_playlist(&mut self, seq: u64, result: Result<Value, String>) {
        let Some(state) = self.playlist.as_mut().filter(|p| p.seq == seq) else { return };
        let info = result.and_then(|v| serde_json::from_value::<Info>(v).map_err(|e| e.to_string()));
        if let Ok(info) = &info
            && !info.is_playlist
        {
            let request = state.single.clone();
            self.playlist = None;
            self.home.busy = true;
            self.backend.post("/api/jobs", request, Reply::Added);
            return;
        }
        state.picked = vec![true; info.as_ref().map_or(0, |i| i.entries.len())];
        state.info = Some(info);
    }

    pub fn on_batch(&mut self, total: usize, v: &Value) {
        self.playlist = None;
        let added = v["added"].as_u64().unwrap_or(0) as usize;
        let refused = v["errors"].as_array().and_then(|e| e.first()).and_then(Value::as_str).unwrap_or("");
        if added > 0 {
            self.show_new_downloads();
        }
        if added < total {
            self.fail(&format!("{added} of {total} were added"), refused.to_string());
        } else {
            self.say(&format!("{} added", fmt::count(added, "download", "downloads")), String::new());
        }
    }

    pub fn playlist_dialog(&mut self, ctx: &Context) {
        let Some(mut state) = self.playlist.take() else { return };
        let p = Pal::of(ctx);
        let screen = ctx.content_rect();
        let size = vec2((screen.width() - 48.0).min(760.0), (screen.height() - 72.0).min(620.0));
        let mut close = false;
        let modal = Modal::new(Id::unique("playlist")).frame(w::dialog_frame(&p)).backdrop_color(Color32::from_black_alpha(140)).show(ctx, |ui| {
            let inner = size - vec2(42.0, 42.0);
            ui.set_width(inner.x);
            ui.set_height(match &state.info {
                Some(Ok(_)) => inner.y,
                _ => 190.0,
            });
            let (title, sub) = match &state.info {
                None => ("Reading the playlist…".to_string(), "This can take a moment for long lists.".to_string()),
                Some(Err(_)) => ("The playlist cannot be read".into(), String::new()),
                Some(Ok(i)) => (
                    i.title.clone().unwrap_or_else(|| "Playlist".into()),
                    [i.uploader.clone(), Some(fmt::count(i.entries.len(), "video", "videos"))]
                        .into_iter()
                        .flatten()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · "),
                ),
            };
            let (r, _) = ui.allocate_exact_size(vec2(inner.x, 44.0), Sense::hover());
            w::text_at(ui, pos2(r.left(), r.top() + 13.0), &title, bold(18.0), p.text, r.width() - 48.0);
            w::text_at(ui, pos2(r.left(), r.top() + 35.0), &sub, regular(12.5), p.muted, r.width() - 48.0);
            let x = Rect::from_min_size(pos2(r.right() - 32.0, r.top()), vec2(32.0, 32.0));
            close |= w::icon_btn_at(ui, x, Id::unique("playlist-close"), Icon::Close, "Close", false).clicked();
            ui.add_space(6.0);

            match state.info.clone() {
                None => {
                    let (r, _) = ui.allocate_exact_size(vec2(inner.x, 70.0), Sense::hover());
                    w::spinner(ui, r.center(), 14.0, p.accent_text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close |= Btn::secondary("Cancel").show(ui).clicked();
                    });
                }
                Some(Err(e)) => {
                    let g = w::galley(ui, &e, regular(13.0), p.bad, inner.x, 4);
                    ui.add(egui::Label::new(g)).on_hover_text(&e);
                    ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
                        close |= Btn::secondary("Close").show(ui).clicked();
                    });
                }
                Some(Ok(info)) => self.playlist_body(ui, &mut state, &info, &mut close),
            }
        });
        if !(close || modal.should_close()) && self.playlist.is_none() && !self.home.busy {
            self.playlist = Some(state);
        }
    }

    fn playlist_body(&mut self, ui: &mut Ui, state: &mut State, info: &Info, close: &mut bool) {
        let p = Pal::of(ui.ctx());
        ui.horizontal(|ui| {
            let format_w = 220.0_f32.min(ui.available_width() * 0.45);
            let width = ui.available_width() - format_w - 8.0;
            w::input(ui, Id::unique("playlist-filter"), &mut state.filter, "Search", "Search in the playlist", width, Some(Icon::Search));
            w::select(ui, Id::unique("playlist-format"), &mut state.format, &FORMATS, format_w, "Format");
        });
        let shown = state.matching(info);
        let on = shown.iter().filter(|i| state.picked[**i]).count();
        let all = if shown.is_empty() || on == 0 { Some(false) } else if on == shown.len() { Some(true) } else { None };
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
        let boxed = w::checkbox_at(ui, r.left_center() + vec2(21.0, 0.0), Id::unique("playlist-all"), all, "Select all");
        if boxed.clicked() || resp.clicked() {
            for i in &shown {
                state.picked[*i] = all != Some(true);
            }
        }
        let total = state.picked.iter().filter(|x| **x).count();
        let text = format!("{total} of {} selected", info.entries.len());
        w::text_at(ui, r.left_center() + vec2(42.0, 0.0), &text, semibold(13.0), p.text, r.width() - 50.0);
        w::separator(ui);

        let foot = 50.0;
        let list_h = ui.available_height() - foot;
        let row = 60.0;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ScrollArea::vertical().id_salt("playlist-rows").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, false]).show_rows(ui, row, shown.len(), |ui, range| {
                for n in range {
                    let i = shown[n];
                    let e = &info.entries[i];
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::click());
                    let r = r.shrink2(vec2(0.0, 2.0));
                    let title = e.title.as_deref().unwrap_or(&e.url);
                    let on = state.picked[i];
                    if on || resp.hovered() {
                        let fill = if resp.hovered() { p.hover } else { theme::mix(p.bg, p.accent, 0.07) };
                        ui.painter().rect(r, theme::RADIUS, fill, Stroke::NONE, StrokeKind::Inside);
                    }
                    let boxed = w::checkbox_at(ui, r.left_center() + vec2(21.0, 0.0), Id::unique(("entry", i)), Some(on), title);
                    if boxed.clicked() || resp.clicked() {
                        state.picked[i] = !on;
                    }
                    let number = if e.index > 0 { e.index.to_string() } else { (i + 1).to_string() };
                    w::center_text(ui, r.left_center() + vec2(54.0, 0.0), &number, regular(12.0), p.muted);
                    let thumb = Rect::from_min_size(pos2(r.left() + 74.0, r.center().y - 22.0), vec2(78.0, 44.0));
                    let url = e.thumbnail.clone().or_else(|| crate::thumbs::url_for(&e.url));
                    self.thumbs.paint(ui, &self.backend, url.as_deref(), thumb, Icon::Video);
                    let mut right = r.right() - 12.0;
                    if let Some(d) = e.duration_string.as_deref().filter(|d| !d.is_empty()) {
                        let g = w::galley(ui, d, regular(12.5), p.muted, 80.0, 1);
                        right -= g.size().x;
                        ui.painter().galley(pos2(right, r.center().y - g.size().y / 2.0), g, p.muted);
                        right -= 12.0;
                    }
                    let x = thumb.right() + 12.0;
                    let by = e.uploader.as_deref().unwrap_or("");
                    let dy = if by.is_empty() { 0.0 } else { 9.0 };
                    let ink = if on { p.text } else { p.muted };
                    w::text_at(ui, pos2(x, r.center().y - dy), title, semibold(13.0), ink, right - x);
                    w::text_at(ui, pos2(x, r.center().y + dy), by, regular(12.0), p.muted, right - x);
                }
            });
            if shown.is_empty() {
                w::note(ui, "No video matches your search.");
            }
        });
        ui.add_space(4.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if total == 0 { "Download".to_string() } else { format!("Download {total}") };
            if Btn::primary(&label).icon(Icon::Download).enabled(total > 0).busy(state.busy).show(ui).clicked() {
                state.busy = true;
                self.backend.post("/api/jobs/batch", json!({ "jobs": state.jobs(info, &self.cfg) }), Reply::Batch { total });
            }
            *close |= Btn::secondary("Cancel").show(ui).clicked();
            if let Some(url) = &info.single_video_url {
                let one = Btn::ghost("Only this video").icon(Icon::Video).enabled(!state.busy);
                if one.show(ui).on_hover_text(info.single_video_title.as_deref().unwrap_or(url)).clicked() {
                    let (kind, format) = format_of(&state.format, &self.cfg);
                    let mut job = json!({ "url": url, "title": info.single_video_title, "kind": kind, "format": format });
                    if let Some(dir) = state.single.get("output_dir") {
                        job["output_dir"] = dir.clone();
                    }
                    self.home.busy = true;
                    self.backend.post("/api/jobs", job, Reply::Added);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let cfg = Config::default();
        assert_eq!(format_of("auto", &cfg), ("video", "best".into()));
        assert_eq!(format_of("720", &cfg).1, "bv*[height<=720]+ba/b[height<=720][acodec!=none]/best");
        assert_eq!(format_of("flac", &cfg), ("audio", "flac".into()));
        for (value, _) in FORMATS {
            assert!(!format_of(value, &cfg).1.is_empty());
        }
    }
}
