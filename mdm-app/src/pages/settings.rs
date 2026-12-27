//! All preferences. Edits are collected in a draft and saved together.

use eframe::egui::{
    self, Color32, CursorIcon, Id, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    Role, pos2, vec2,
};
use mdm_core::{Config, WIDGET_SHAPES};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::anim;
use crate::app::{App, Speed, Totals};
use crate::backend::Reply;
use crate::floating;
use crate::fmt;
use crate::icons::{self, Icon};
use crate::theme::{self, CONTROL, Pal, mono, regular, semibold};
use crate::widgets::{self as w, Btn, Tab};

pub const ACCENTS: [(&str, &str); 8] = [
    ("#e8934a", "Amber Orange"),
    ("#10b981", "Emerald Green"),
    ("#3b82f6", "Electric Blue"),
    ("#8b5cf6", "Violet Purple"),
    ("#ef4444", "Crimson Ruby"),
    ("#ec4899", "Rose Pink"),
    ("#f59e0b", "Golden Sunset"),
    ("#06b6d4", "Cyan Teal"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    All,
    General,
    Network,
    Aria2,
    Media,
    Appearance,
    Extension,
}

const SECTIONS: [(Section, &str, Icon); 7] = [
    (Section::All, "All", Icon::List),
    (Section::General, "General", Icon::Settings),
    (Section::Network, "Network", Icon::Network),
    (Section::Aria2, "aria2", Icon::Bolt),
    (Section::Media, "yt-dlp", Icon::Video),
    (Section::Appearance, "Appearance", Icon::Palette),
    (Section::Extension, "Browser", Icon::Puzzle),
];

/// The settings being edited. Fields that are text on screen are text here.
#[derive(Clone)]
pub struct Draft {
    pub cfg: Config,
    pub output_dir: String,
    /// Empty for the usual one.
    pub temp_dir: String,
    speed_limit: String,
    proxy: String,
}

impl Draft {
    pub fn new(cfg: &Config) -> Draft {
        Draft {
            output_dir: cfg.output_dir.to_string_lossy().into_owned(),
            temp_dir: cfg.temp_dir.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
            speed_limit: cfg.speed_limit.clone().unwrap_or_default(),
            proxy: cfg.proxy.clone().unwrap_or_default(),
            cfg: cfg.clone(),
        }
    }

    /// Body for `PUT /api/config`, with everything this page can change.
    pub fn body(&self) -> Value {
        let c = &self.cfg;
        let text = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        json!({
            "output_dir": self.output_dir.trim(),
            "temp_dir": text(&self.temp_dir),
            "progress_window": c.progress_window,
            "speed_limit": text(&self.speed_limit),
            "proxy": text(&self.proxy),
            "max_concurrent": c.max_concurrent,
            "max_retries": c.max_retries,
            "seed_minutes": c.seed_minutes,
            "write_subtitles": c.write_subtitles,
            "write_auto_subs": c.write_auto_subs,
            "embed_metadata": c.embed_metadata,
            "embed_thumbnail": c.embed_thumbnail,
            "aria2_offload": c.aria2_offload,
            "aria2_fallback": c.aria2_fallback,
            "aria2_connections": c.aria2_connections,
            "aria2_splits": c.aria2_splits,
            "aria2_connect_timeout": c.aria2_connect_timeout,
            "aria2_disk_cache": c.aria2_disk_cache,
            "aria2_file_allocation": c.aria2_file_allocation,
            "aria2_min_split_size": c.aria2_min_split_size,
            "aria2_max_tries": c.aria2_max_tries,
            "aria2_retry_wait": c.aria2_retry_wait,
            "aria2_lowest_speed_limit": c.aria2_lowest_speed_limit,
            "aria2_bt_max_peers": c.aria2_bt_max_peers,
            "aria2_user_agent": text(&c.aria2_user_agent),
            "aria2_custom_tracker_url": text(&c.aria2_custom_tracker_url),
            "ytdlp_max_height": c.ytdlp_max_height,
            "ytdlp_merge_format": c.ytdlp_merge_format,
            "ytdlp_audio_format": c.ytdlp_audio_format,
            "ytdlp_cookies_from_browser": c.ytdlp_cookies_from_browser,
            "ytdlp_fragments": c.ytdlp_fragments,
            "ytdlp_embed_subs": c.ytdlp_embed_subs,
            "ytdlp_auto_update": c.ytdlp_auto_update,
            "ytdlp_update_channel": c.ytdlp_update_channel,
            "check_updates": c.check_updates,
            "theme": c.theme,
            "accent_color": c.accent_color,
            "widget_shape": c.widget_shape,
            "notifications_enabled": c.notifications_enabled,
            "notification_sound": c.notification_sound,
            "autostart": c.autostart,
        })
    }
}

pub fn body_of(cfg: &Config) -> Value {
    Draft::new(cfg).body()
}

/// One entry of `/api/bins/status`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Engine {
    pub version: Option<String>,
    pub note: String,
    pub bad: bool,
    pub busy: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct Browser {
    id: String,
    name: String,
    installed: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Extension {
    folder_path: Option<String>,
    manifest_exists: bool,
    version: Option<String>,
    browsers: Vec<Browser>,
}

/// "ffmpeg version 9.0-essentials_build-www.… Copyright …" is just "9.0" here.
fn short_version(text: &str) -> String {
    let number = text.split_once("version ").map_or(text, |(_, rest)| rest);
    let number = number.split_whitespace().next().unwrap_or(number);
    number.split("-essentials").next().unwrap_or(number).to_string()
}

pub struct State {
    pub draft: Draft,
    pub section: Section,
    pub saving: bool,
    pub engines: std::collections::BTreeMap<String, Engine>,
    pub extension: Option<Extension>,
}

impl State {
    pub fn new(cfg: &Config) -> State {
        State {
            draft: Draft::new(cfg),
            section: Section::default(),
            saving: false,
            engines: Default::default(),
            extension: None,
        }
    }

    pub fn dirty(&self, cfg: &Config) -> bool {
        self.draft.body() != body_of(cfg)
    }

    /// The settings were changed elsewhere; own edits are not thrown away.
    pub fn follow(&mut self, old: &Config, new: &Config) {
        if !self.dirty(old) {
            self.draft = Draft::new(new);
        }
    }

    fn engine(&mut self, name: &str) -> &mut Engine {
        self.engines.entry(name.to_string()).or_default()
    }
}

/// One tile for each design of the speed widget, with its outline and name.
fn designs(ui: &mut Ui, shape: &mut String) {
    let p = Pal::of(ui.ctx());
    let gap = 8.0;
    let columns = if ui.available_width() < 400.0 { 2 } else { 4 };
    let tile = vec2((ui.available_width() - gap * (columns as f32 - 1.0)) / columns as f32, 74.0);
    let current = floating::look(shape).0;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for row in WIDGET_SHAPES.chunks(columns) {
            ui.horizontal(|ui| {
                for name in row {
                    let (text, size) = floating::look(name);
                    let on = text == current;
                    let (r, resp) = ui.allocate_exact_size(tile, Sense::click());
                    resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, text));
                    let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
                    let chosen = anim::switch(ui.ctx(), resp.id, on);
                    let fill = theme::mix(theme::mix(p.raised, p.hover, hot), p.tint(p.accent), chosen);
                    let edge = Stroke::new(1.0 + 0.5 * chosen, theme::mix(p.line, p.accent, chosen));
                    ui.painter().rect(r, theme::RADIUS, fill, edge, StrokeKind::Inside);
                    let ink = theme::mix(theme::mix(p.muted, p.text, hot), p.accent_text, chosen);
                    let scale = 0.24;
                    let small = Rect::from_center_size(r.center_top() + vec2(0.0, 27.0), size * scale);
                    let round = (floating::radius(name) * scale).ceil() as u8;
                    ui.painter().rect(small, round, ink.gamma_multiply(0.18), Stroke::new(1.4, ink), StrokeKind::Inside);
                    let g = w::galley(ui, text, semibold(12.0), ink, tile.x - 8.0, 1);
                    ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, r.bottom() - 9.0 - g.size().y), g, ink);
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        *shape = (*name).into();
                    }
                }
            });
        }
    });
}

impl App {
    pub fn load_engines(&self) {
        self.backend.get("/api/bins/status", Reply::Engines);
        self.backend.get("/api/bins/ytdlp-status", Reply::YtdlpStatus);
        self.backend.get("/api/extension/status", Reply::Extension);
    }

    pub fn save_settings(&mut self) {
        if self.settings.saving || !self.settings.dirty(&self.cfg) {
            return;
        }
        if self.settings.draft.output_dir.trim().is_empty() {
            self.fail("Settings were not saved", "The download folder is empty.".into());
            return;
        }
        self.settings.saving = true;
        self.backend.call(Method::PUT, "/api/config", self.settings.draft.body(), Reply::Saved);
    }

    pub fn on_settings_reply(&mut self, reply: Reply, result: Result<Value, String>) {
        let s = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
        match (reply, result) {
            (Reply::Engines, Ok(Value::Array(list))) => {
                for v in list {
                    let Some(name) = s(&v["name"]) else { continue };
                    let e = self.settings.engine(&name);
                    e.version = s(&v["version"]).map(|v| short_version(&v));
                    let problem = s(&v["error"]).or_else(|| s(&v["reason"]));
                    e.bad = problem.is_some();
                    if let Some(text) = problem {
                        e.note = text;
                    }
                }
            }
            (Reply::YtdlpStatus, Ok(v)) => {
                let e = self.settings.engine("yt-dlp");
                e.version = s(&v["current_version"]).or(e.version.take());
                e.bad = s(&v["last_error"]).is_some();
                e.note = s(&v["last_error"]).or_else(|| s(&v["last_message"])).unwrap_or_default();
            }
            (Reply::Engine { name }, result) => {
                let e = self.settings.engine(name);
                e.busy = false;
                match result {
                    Ok(v) => {
                        e.bad = v["ok"] == false;
                        e.note = s(&v["message"]).unwrap_or_default();
                        e.version = s(&v["version"]).or_else(|| s(&v["current_version"])).or(e.version.take());
                    }
                    Err(text) => (e.bad, e.note) = (true, text),
                }
            }
            (Reply::Extension, Ok(v)) => self.settings.extension = serde_json::from_value(v).ok(),
            (reply, Err(e)) => tracing::warn!("{reply:?}: {e}"),
            _ => {}
        }
    }

    pub fn settings_page(&mut self, ui: &mut Ui) {
        let p = Pal::of(ui.ctx());
        let area = ui.max_rect();
        let m = super::margin(ui);
        let width = (area.width() - 2.0 * m).min(860.0);
        let left = area.left() + (area.width() - width) / 2.0;
        let body = Rect::from_min_max(pos2(left, area.top() + 16.0), pos2(left + width, area.bottom()));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)));
        let ui = &mut ui;

        let dirty = self.settings.dirty(&self.cfg);
        super::header(ui, "Settings", "", |ui| {
            let save = Btn::primary("Save").icon(Icon::Check).enabled(dirty).busy(self.settings.saving);
            if save.show(ui).on_hover_text("Save (Ctrl+S)").clicked() {
                self.save_settings();
            }
            if dirty {
                if Btn::ghost("Discard").show(ui).clicked() {
                    self.settings.draft = Draft::new(&self.cfg);
                }
                if ui.available_width() > 230.0 {
                    w::tag(ui, "Unsaved changes", p.warn, p.tint(p.warn));
                }
            }
        });
        ui.add_space(4.0);
        let tabs = SECTIONS.map(|(_, text, icon)| Tab { text, icon: Some(icon), count: None });
        let on = SECTIONS.iter().position(|(s, ..)| *s == self.settings.section).unwrap_or(0);
        if let Some(i) = w::segments(ui, "settings", &tabs, on, true) {
            self.settings.section = SECTIONS[i].0;
        }
        ui.add_space(4.0);

        let section = self.settings.section;
        let shows = |s: Section| section == Section::All || section == s;
        let outer = ui.available_rect_before_wrap();
        let outer = Rect::from_min_max(outer.min, pos2(outer.right() + 10.0, outer.bottom()));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(outer));
        let t = anim::enter(ui.ctx(), Id::unique("settings-part"), section as u8);
        ui.multiply_opacity(t);
        ScrollArea::vertical().id_salt(("settings", section as u8)).auto_shrink([false, false]).show(&mut ui, |ui| {
            ui.set_max_width(width);
            ui.spacing_mut().item_spacing.y = 10.0;
            if shows(Section::General) {
                self.general(ui);
            }
            if shows(Section::Network) {
                self.network(ui);
            }
            if shows(Section::Aria2) {
                self.aria2(ui);
            }
            if shows(Section::Media) {
                self.media(ui);
            }
            if shows(Section::Appearance) {
                self.appearance(ui);
            }
            if shows(Section::Extension) {
                self.extension(ui);
            }
            ui.add_space(20.0);
        });
    }

    fn general(&mut self, ui: &mut Ui) {
        w::card(ui, |ui| {
            w::card_title(ui, Icon::Settings, "General", "Folder, queue and notifications");
            ui.add_space(6.0);
            let p = Pal::of(ui.ctx());
            w::label(ui, "Download folder", regular(13.5), p.text);
            ui.horizontal(|ui| {
                let width = ui.available_width() - 34.0 - 8.0;
                let dir = &mut self.settings.draft.output_dir;
                w::input(ui, Id::unique("set-output"), dir, "Folder", "Download folder", width, None);
                if Btn::secondary("").icon(Icon::Folder).width(34.0).show(ui).on_hover_text("Choose a folder").clicked() {
                    self.backend.pick_folder(self.settings.draft.output_dir.clone().into());
                }
            });
            w::note(ui, "For new downloads. Files are sorted into folders by type.");
            ui.add_space(6.0);
            w::label(ui, "Temporary folder", regular(13.5), p.text);
            ui.horizontal(|ui| {
                let width = ui.available_width() - 34.0 - 8.0;
                let d = &mut self.settings.draft;
                let usual = Config { output_dir: d.output_dir.trim().into(), temp_dir: None, ..Config::default() }.temp_root();
                w::input(ui, Id::unique("set-temp"), &mut d.temp_dir, &usual.to_string_lossy(), "Temporary folder", width, None);
                if Btn::secondary("").icon(Icon::Folder).width(34.0).show(ui).on_hover_text("Choose a temporary folder").clicked() {
                    let start = if d.temp_dir.trim().is_empty() { d.output_dir.trim() } else { d.temp_dir.trim() };
                    self.backend.pick_temp_folder(start.into());
                }
            });
            w::note(ui, "Files stay here until they are complete. On the drive of the download folder they move at once, from another one they are copied.");
            ui.add_space(6.0);
            let c = &mut self.settings.draft.cfg;
            number(ui, "Downloads at the same time", "The others wait in the queue.", &mut c.max_concurrent, 1..=16, 1);
            number(ui, "Retries per download", "0 gives up at the first error.", &mut c.max_retries, 0..=10, 1);
            switch(ui, "Start with the computer", "mDm opens in the tray when you sign in.", &mut c.autostart);
            switch(ui, "Look for new versions", "Asks GitHub once a day. Nothing is installed without your click.", &mut c.check_updates);
            switch(ui, "Window for each download", "Opens when a download starts, with its progress, speed limit and details. Not for playlists.", &mut c.progress_window);
            switch(ui, "Desktop notifications", "When a download finishes or fails.", &mut c.notifications_enabled);
            switch(ui, "Notification sound", "A short chime when a download finishes or fails.", &mut c.notification_sound);
            w::note(ui, format!("Settings file: {}", mdm_core::config_path().display()));
        });
    }

    fn network(&mut self, ui: &mut Ui) {
        w::card(ui, |ui| {
            w::card_title(ui, Icon::Network, "Network", "Speed, proxy and seeding");
            ui.add_space(6.0);
            let d = &mut self.settings.draft;
            field(ui, "Speed limit", "For all downloads together. Empty means no limit.", &mut d.speed_limit, "for example 5M or 500K", 220.0);
            field(ui, "Proxy", "HTTP or SOCKS5 address. Empty connects directly.", &mut d.proxy, "http://127.0.0.1:8080", 260.0);
            number(ui, "Keep seeding torrents", "Minutes after a torrent is complete. 0 stops at once.", &mut d.cfg.seed_minutes, 0..=10080, 5);
        });
    }

    fn aria2(&mut self, ui: &mut Ui) {
        w::card(ui, |ui| {
            w::card_title(ui, Icon::Bolt, "aria2", "Fast downloads over several connections, and torrents");
            ui.add_space(6.0);
            let c = &mut self.settings.draft.cfg;
            switch(ui, "Use aria2 for videos", "yt-dlp finds the files, aria2 downloads them over several connections.", &mut c.aria2_offload);
            switch(ui, "Fall back to yt-dlp", "If aria2 fails, yt-dlp downloads the file itself.", &mut c.aria2_fallback);
            let mut prealloc = c.aria2_file_allocation != "none";
            if switch(ui, "Reserve disk space first", "Less fragmentation on hard disks. Not needed on SSDs.", &mut prealloc) {
                c.aria2_file_allocation = if prealloc { "falloc" } else { "none" }.into();
            }
            subhead(ui, "Transfer");
            number(ui, "Connections per server", "", &mut c.aria2_connections, 1..=16, 1);
            number(ui, "Parts per download", "", &mut c.aria2_splits, 1..=16, 1);
            number(ui, "Smallest part (MB)", "Smaller files use one connection.", &mut c.aria2_min_split_size, 1..=1024, 1);
            number(ui, "Memory cache (MB)", "0 writes straight to disk.", &mut c.aria2_disk_cache, 0..=1024, 32);
            subhead(ui, "Reliability");
            number(ui, "Connection timeout (seconds)", "", &mut c.aria2_connect_timeout, 5..=300, 5);
            number(ui, "Attempts per transfer", "0 keeps trying.", &mut c.aria2_max_tries, 0..=20, 1);
            number(ui, "Wait between attempts (seconds)", "", &mut c.aria2_retry_wait, 0..=60, 5);
            number(ui, "Drop connections below (KB/s)", "0 keeps slow connections.", &mut c.aria2_lowest_speed_limit, 0..=10240, 64);
            subhead(ui, "Torrents and identity");
            number(ui, "Peers per torrent", "0 means unlimited.", &mut c.aria2_bt_max_peers, 0..=500, 16);
            field(ui, "User agent", "Some servers refuse download programs. Empty uses the one of aria2.", &mut c.aria2_user_agent, "Mozilla/5.0 …", 260.0);
            field(ui, "Additional trackers", "Separated by commas. They help to find more peers.", &mut c.aria2_custom_tracker_url, "udp://tracker.example:1337/announce", 260.0);
            self.engine_row(ui, "aria2c", "Downloads files and torrents");
        });
    }

    fn media(&mut self, ui: &mut Ui) {
        w::card(ui, |ui| {
            w::card_title(ui, Icon::Video, "Video and audio", "Quality and file types");
            ui.add_space(6.0);
            let c = &mut self.settings.draft.cfg;
            let mut height = c.ytdlp_max_height.to_string();
            let heights = [
                ("0", "Best available"), ("2160", "Up to 2160p (4K)"), ("1440", "Up to 1440p (2K)"),
                ("1080", "Up to 1080p (Full HD)"), ("720", "Up to 720p (HD)"), ("480", "Up to 480p"),
                ("360", "Up to 360p"),
            ];
            if choice(ui, "Video quality", "The best version that is not larger than this.", &mut height, &heights) {
                c.ytdlp_max_height = height.parse().unwrap_or(0);
            }
            let containers = [("mkv", "MKV (fits everything)"), ("mp4", "MP4"), ("webm", "WebM")];
            choice(ui, "Video file type", "Used when picture and sound come separately.", &mut c.ytdlp_merge_format, &containers);
            let audio = [
                ("mp3", "MP3"), ("m4a", "M4A (AAC)"), ("opus", "Opus"), ("flac", "FLAC (lossless)"),
                ("wav", "WAV"), ("vorbis", "Vorbis"), ("best", "Original, not converted"),
            ];
            choice(ui, "Audio file type", "For “Audio only” downloads.", &mut c.ytdlp_audio_format, &audio);
            let mut browsers = vec![
                ("", "None"), ("chrome", "Google Chrome"), ("brave", "Brave"), ("firefox", "Firefox"),
                ("edge", "Microsoft Edge"), ("chromium", "Chromium"), ("opera", "Opera"), ("vivaldi", "Vivaldi"),
            ];
            if cfg!(target_os = "macos") {
                browsers.push(("safari", "Safari"));
            }
            choice(ui, "Sign in with the cookies of", "For videos that only signed-in users can see.", &mut c.ytdlp_cookies_from_browser, &browsers);
            number(ui, "Fragments at the same time", "When yt-dlp downloads without aria2.", &mut c.ytdlp_fragments, 1..=16, 1);
            subhead(ui, "Subtitles and tags");
            switch(ui, "Download subtitles", "", &mut c.write_subtitles);
            switch(ui, "Include automatic captions", "When there are no real subtitles.", &mut c.write_auto_subs);
            switch(ui, "Put subtitles into the video file", "", &mut c.ytdlp_embed_subs);
            switch(ui, "Save title, artist and chapters", "", &mut c.embed_metadata);
            switch(ui, "Use the preview picture as cover", "", &mut c.embed_thumbnail);
            subhead(ui, "yt-dlp updates");
            let channels = [("stable", "Stable"), ("nightly", "Nightly (newest fixes)")];
            choice(ui, "Release channel", "Nightly versions support changed websites sooner.", &mut c.ytdlp_update_channel, &channels);
            switch(ui, "Update automatically", "Looks for a new yt-dlp when mDm starts.", &mut c.ytdlp_auto_update);
            self.engine_row(ui, "yt-dlp", "Finds videos on websites");
            self.engine_row(ui, "ffmpeg", "Joins and converts video and audio");
        });
    }

    fn engine_row(&mut self, ui: &mut Ui, name: &'static str, what: &str) {
        let p = Pal::of(ui.ctx());
        let e = self.settings.engines.get(name).cloned().unwrap_or_default();
        egui::Frame::new().fill(p.raised).corner_radius(theme::RADIUS).inner_margin(12).show(ui, |ui| {
            let full = ui.available_width();
            ui.horizontal(|ui| {
                let buttons = if name == "yt-dlp" { 190.0 } else { 100.0 };
                ui.vertical(|ui| {
                    ui.set_width((full - buttons - 16.0).max(120.0));
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let version = match &e.version {
                        Some(v) => format!("{name}  {v}"),
                        None if e.bad => format!("{name} is missing"),
                        None => name.to_string(),
                    };
                    w::label(ui, version, semibold(13.5), p.text);
                    let note = if e.note.is_empty() { what } else { &e.note };
                    w::label(ui, note, regular(12.0), if e.bad { p.bad } else { p.muted });
                });
                if name == "yt-dlp" && Btn::ghost("Check").enabled(!e.busy).show(ui).clicked() {
                    self.settings.engine(name).busy = true;
                    self.backend.post("/api/bins/check", json!({ "name": name }), Reply::Engine { name });
                }
                let label = if e.version.is_none() && e.bad { "Install" } else { "Update" };
                if Btn::secondary(label).icon(Icon::Download).busy(e.busy).show(ui).clicked() {
                    self.settings.engine(name).busy = true;
                    self.backend.post("/api/bins/update", json!({ "name": name }), Reply::Engine { name });
                }
            });
        });
    }

    fn appearance(&mut self, ui: &mut Ui) {
        w::card(ui, |ui| {
            let p = Pal::of(ui.ctx());
            w::card_title(ui, Icon::Palette, "Appearance", "Shown at once, kept when you save");
            ui.add_space(6.0);
            let c = &mut self.settings.draft.cfg;
            w::row(ui, "Theme", "", 300.0, |ui| {
                let names = ["light", "dark", "system"];
                let tabs = [
                    Tab { text: "Light", icon: Some(Icon::Sun), count: None },
                    Tab { text: "Dark", icon: Some(Icon::Moon), count: None },
                    Tab { text: "System", icon: Some(Icon::Monitor), count: None },
                ];
                let on = names.iter().position(|n| *n == c.theme).unwrap_or(1);
                if let Some(i) = w::segments(ui, "theme", &tabs, on, true) {
                    c.theme = names[i].into();
                }
            });
            let named = ACCENTS.iter().find(|(hex, _)| *hex == c.accent_color).map_or("Custom", |(_, n)| n);
            w::label(ui, "Accent color", regular(13.5), p.text);
            w::note(ui, format!("{named} ({})", c.accent_color));
            ui.horizontal_wrapped(|ui| {
                for (hex, name) in ACCENTS {
                    let on = c.accent_color == hex;
                    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
                    resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, name));
                    let color = theme::parse_hex(hex).unwrap_or(theme::DEFAULT_ACCENT);
                    ui.painter().circle_filled(r.center(), 12.0, color);
                    if on {
                        ui.painter().circle_stroke(r.center(), 15.0, Stroke::new(2.0, color));
                        icons::paint(ui, Icon::Check, r.center(), 14.0, Pal::new(ui.ctx().theme(), color).on_accent);
                    } else if resp.hovered() || resp.has_focus() {
                        ui.painter().circle_stroke(r.center(), 15.0, Stroke::new(1.5, p.muted));
                    }
                    if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(name).clicked() {
                        c.accent_color = hex.into();
                    }
                }
                let color = theme::parse_hex(&c.accent_color).unwrap_or(theme::DEFAULT_ACCENT);
                let mut rgb = [color.r(), color.g(), color.b()];
                ui.spacing_mut().interact_size = vec2(40.0, 26.0);
                if ui.color_edit_button_srgb(&mut rgb).on_hover_text("Custom color").changed() {
                    c.accent_color = theme::to_hex(Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                }
            });
            ui.add_space(4.0);
            w::label(ui, "Speed widget", regular(13.5), p.text);
            w::note(ui, "A small window that stays on top of the others.");
            let (stage, _) = ui.allocate_exact_size(vec2(ui.available_width(), 172.0), Sense::hover());
            ui.painter().rect(stage, theme::RADIUS, p.panel, Stroke::new(1.0, p.line), StrokeKind::Inside);
            let mut speed = Speed::default();
            for i in 0..Speed::LEN {
                let t = i as f32 / 8.0;
                speed.push(((9.0 + 4.0 * t.sin() + 2.0 * (t * 2.3).cos()) * 1_048_576.0) as i64, 900_000);
            }
            let totals = Totals { running: 2, down: 15_518_924, up: 839_680, progress: 68.0 };
            let size = floating::size(&c.widget_shape);
            floating::paint(ui, Rect::from_center_size(stage.center(), size), &c.widget_shape, &totals, &speed);
            designs(ui, &mut c.widget_shape);
        });
    }

    fn extension(&mut self, ui: &mut Ui) {
        let p = Pal::of(ui.ctx());
        w::card(ui, |ui| {
            w::card_title(ui, Icon::Puzzle, "Browser extension", "Sends links and downloads from your browser to mDm");
            ui.add_space(6.0);
            let Some(ext) = self.settings.extension.clone() else {
                w::note(ui, "Looking for browsers…");
                return;
            };
            match (&ext.folder_path, ext.manifest_exists) {
                (Some(path), true) => {
                    let version = ext.version.as_deref().unwrap_or("");
                    w::label(ui, format!("Extension folder  ·  version {version}"), semibold(13.0), p.text);
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), CONTROL), Sense::hover());
                    ui.painter().rect_filled(r, theme::RADIUS, p.raised);
                    let text = fmt::middle(path, ((r.width() - 24.0) / 7.2) as usize);
                    w::text_at(ui, r.left_center() + vec2(12.0, 0.0), &text, mono(12.5), p.text, r.width() - 24.0);
                    ui.horizontal(|ui| {
                        if Btn::secondary("Copy path").icon(Icon::Copy).show(ui).clicked() {
                            ui.ctx().copy_text(path.clone());
                            self.say("Path copied", String::new());
                        }
                        if Btn::secondary("Open folder").icon(Icon::Folder).show(ui).clicked() {
                            self.backend.post("/api/extension/open-folder", Value::Null, Reply::Say(String::new()));
                        }
                    });
                }
                _ => {
                    w::label(ui, "The extension folder was not found. Please install mDm again.", regular(13.0), p.bad);
                }
            }
            subhead(ui, "Your browsers");
            let mut found = false;
            for b in ext.browsers.iter().filter(|b| b.installed) {
                found = true;
                w::row(ui, &b.name, "", 180.0, |ui| {
                    if Btn::secondary("Add extension").icon(Icon::External).show(ui).clicked() {
                        let reply = Reply::Browser { name: b.name.clone() };
                        self.backend.post("/api/extension/open-browser", json!({ "browser": b.id }), reply);
                    }
                });
            }
            if !found {
                w::note(ui, "No supported browser was found. You can load the extension by hand.");
            }
            subhead(ui, "How to install it");
            let steps = [
                "Press “Add extension”. The extensions page of the browser opens (chrome://extensions, edge://extensions or about:debugging in Firefox).",
                "Switch on “Developer mode”. In Firefox, choose “This Firefox” instead.",
                "Press “Load unpacked” and choose the extension folder. In Firefox, press “Load Temporary Add-on” and choose manifest.json.",
                "Pin the mDm icon. From then on, right-click a link and choose “Download with mDm”.",
            ];
            for (i, step) in steps.iter().enumerate() {
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(24.0, 22.0), Sense::hover());
                    w::count_at(ui, r.center(), i + 1, p.accent_text, p.tint(p.accent));
                    ui.add_space(2.0);
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        w::label(ui, *step, regular(13.0), p.text);
                    });
                });
            }
            ui.add_space(4.0);
            w::note(ui, format!(
                "The extension talks to mDm on this computer only ({}), protected by an access key. mDm must be running, the tray is enough.",
                self.cfg.client_addr()
            ));
        });
    }
}

fn subhead(ui: &mut Ui, text: &str) {
    let p = Pal::of(ui.ctx());
    w::separator(ui);
    w::label(ui, text, semibold(12.5), p.accent_text);
}

fn switch(ui: &mut Ui, title: &str, help: &str, on: &mut bool) -> bool {
    w::row(ui, title, help, 44.0, |ui| w::toggle(ui, on, title).changed())
}

fn number(ui: &mut Ui, title: &str, help: &str, value: &mut u32, range: std::ops::RangeInclusive<u32>, step: u32) {
    w::row(ui, title, help, 128.0, |ui| w::stepper(ui, Id::unique(("set", title)), value, range, step, title));
}

fn field(ui: &mut Ui, title: &str, help: &str, value: &mut String, hint: &str, width: f32) {
    w::row(ui, title, help, width, |ui| {
        let width = ui.available_width().min(width);
        w::input(ui, Id::unique(("set", title)), value, hint, title, width, None)
    });
}

fn choice(ui: &mut Ui, title: &str, help: &str, value: &mut String, options: &[(&str, &str)]) -> bool {
    w::row(ui, title, help, 220.0, |ui| w::select(ui, Id::unique(("set", title)), value, options, 220.0, title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_numbers() {
        assert_eq!(short_version("aria2 version 1.37.0"), "1.37.0");
        assert_eq!(short_version("ffmpeg version 9.0.2-essentials_build-www.gyan.dev Copyright (c)"), "9.0.2");
        assert_eq!(short_version("2026.10.21"), "2026.10.21");
    }

    #[test]
    fn unsaved_edits_survive_a_change_from_outside() {
        let old = Config::default();
        let new = Config { max_concurrent: 9, ..old.clone() };
        let mut s = State::new(&old);
        assert!(!s.dirty(&old));
        s.follow(&old, &new);
        assert_eq!(s.draft.cfg.max_concurrent, 9);
        s.draft.speed_limit = "5M".into();
        assert!(s.dirty(&new));
        s.follow(&new, &old);
        assert_eq!(s.draft.speed_limit, "5M");
        // Spaces alone are no change.
        s.draft = Draft::new(&old);
        s.draft.proxy = "  ".into();
        assert!(!s.dirty(&old));
    }
}
