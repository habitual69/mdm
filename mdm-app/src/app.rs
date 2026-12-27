//! State of the window and everything around the pages: title bar, sidebar,
//! messages. The pages themselves are in `pages/`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Area, Color32, CursorIcon, Event, Frame, IconData, Id, Key, KeyboardShortcut, Modifiers,
    Order, PointerButton, Pos2, Rect, ResizeDirection, Sense, Stroke, StrokeKind, Ui,
    ViewportCommand, WidgetInfo, Role, pos2, vec2,
};
use mdm_core::{Config, Job, JobState};
use mdm_server::WindowAction;
use serde_json::Value;

use crate::anim;
use crate::backend::{Backend, Msg, Reply, TrayCmd};
use crate::fmt::{self, Category};
use crate::icons::{self, Icon};
use crate::job_window;
use crate::pages::{downloads, home, settings};
use crate::playlist;
use crate::{again, update};
use crate::theme::{self, Pal, regular, semibold};
use crate::thumbs::Thumbs;
use crate::widgets::{self as w, Btn};

pub const TITLE: &str = "mDm — Media Download Manager";
const TITLEBAR: f32 = 36.0;
/// Width of the sidebar with names, and with icons only.
const OPEN: f32 = 216.0;
const CLOSED: f32 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Downloads,
    Settings,
    About,
}

/// Transfer rates of the last minute, one value per second.
#[derive(Clone)]
pub struct Speed {
    pub down: VecDeque<f32>,
    pub up: VecDeque<f32>,
}

impl Speed {
    pub const LEN: usize = 60;

    pub fn push(&mut self, down: i64, up: i64) {
        for (line, v) in [(&mut self.down, down), (&mut self.up, up)] {
            line.pop_front();
            line.push_back(v as f32);
        }
    }

    pub fn quiet(&self) -> bool {
        self.down.iter().chain(&self.up).all(|v| *v == 0.0)
    }
}

impl Default for Speed {
    fn default() -> Self {
        let zero = || std::iter::repeat_n(0.0, Self::LEN).collect();
        Speed { down: zero(), up: zero() }
    }
}

/// The running downloads added up.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Totals {
    pub running: usize,
    pub down: i64,
    pub up: i64,
    /// Average of the running downloads, 0..=100.
    pub progress: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToastAction {
    OpenFolder(String),
    Resume(String),
    /// Show the new version.
    Update,
    /// Do not turn off the computer.
    KeepOn,
}

pub struct Toast {
    id: u64,
    pub good: bool,
    pub title: String,
    pub text: String,
    pub action: Option<ToastAction>,
    until: Instant,
    /// On its way out.
    gone: bool,
}

pub struct App {
    pub backend: Backend,
    inbox: Receiver<Msg>,
    /// Newest first.
    pub jobs: Vec<Job>,
    pub cfg: Config,
    pub page: Page,
    pub category: Option<Category>,
    pub collapsed: bool,
    /// This file is there while the sidebar is closed.
    sidebar_file: Option<PathBuf>,
    /// The window is too small for an open sidebar; it then lies over the page.
    narrow: bool,
    pub drawer: bool,
    pub speed: Speed,
    pub totals: Totals,
    next_sample: Instant,
    pub toasts: Vec<Toast>,
    toast_count: u64,
    pub thumbs: Thumbs,
    pub home: home::State,
    pub downloads: downloads::State,
    pub settings: settings::State,
    pub playlist: Option<playlist::State>,
    pub playlist_seq: u64,
    pub again: Option<again::State>,
    pub update: update::State,
    pub windows: job_window::State,
    /// Of all windows.
    pub icon: Arc<IconData>,
    applied_look: Option<(String, Color32)>,
    /// What the window should do; carried out by the shell.
    pub visible: bool,
    pub widget_open: bool,
    pub widget_start: Option<Pos2>,
    /// Where the open widget is now, and how large.
    pub widget_rect: Option<Rect>,
    pub widget_plain: bool,
    pub quit: bool,
    /// Turn off the computer, and quit.
    pub turn_off: bool,
    pub autostart: Option<bool>,
    commands: Vec<ViewportCommand>,
    toggle_maximized: bool,
}

impl App {
    pub fn new(backend: Backend, inbox: Receiver<Msg>, cfg: Config) -> App {
        App {
            backend,
            inbox,
            jobs: Vec::new(),
            page: Page::Home,
            category: None,
            collapsed: false,
            sidebar_file: None,
            narrow: false,
            drawer: false,
            speed: Speed::default(),
            totals: Totals::default(),
            next_sample: Instant::now(),
            toasts: Vec::new(),
            toast_count: 0,
            thumbs: Thumbs::default(),
            home: home::State::default(),
            downloads: downloads::State::default(),
            settings: settings::State::new(&cfg),
            playlist: None,
            playlist_seq: 0,
            again: None,
            update: update::State::default(),
            windows: job_window::State::default(),
            icon: Arc::default(),
            applied_look: None,
            visible: true,
            widget_open: false,
            widget_start: None,
            widget_rect: None,
            widget_plain: false,
            quit: false,
            turn_off: false,
            autostart: None,
            commands: Vec::new(),
            toggle_maximized: false,
            cfg,
        }
    }

    pub fn remember_sidebar_in(&mut self, file: PathBuf) {
        self.collapsed = file.exists();
        self.sidebar_file = Some(file);
    }

    pub fn toggle_sidebar(&mut self) {
        if self.narrow {
            self.drawer = !self.drawer;
            return;
        }
        self.collapsed = !self.collapsed;
        if let Some(file) = &self.sidebar_file {
            let saved = if self.collapsed { std::fs::write(file, "") } else { std::fs::remove_file(file) };
            if let Err(e) = saved {
                tracing::warn!("the sidebar will not be remembered: {e}");
            }
        }
    }

    pub fn take_commands(&mut self) -> Vec<ViewportCommand> {
        std::mem::take(&mut self.commands)
    }

    // --- events --------------------------------------------------------------

    /// Everything that must also go on while the window is hidden.
    pub fn tick(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.inbox.try_recv() {
            self.on_msg(ctx, msg);
        }
        self.refresh_config();
        self.totals = totals(&self.jobs);
        self.check_for_updates(ctx);
        let now = Instant::now();
        let second = now >= self.next_sample;
        self.tick_windows(ctx, second);
        if second {
            self.speed.push(self.totals.down, self.totals.up);
            // After a pause the graph goes on from now, without catching up.
            self.next_sample = (self.next_sample + Duration::from_secs(1)).max(now + Duration::from_millis(500));
        }
        if self.totals.running > 0 || !self.speed.quiet() {
            ctx.request_repaint_after(self.next_sample.saturating_duration_since(now));
        }
    }

    fn refresh_config(&mut self) {
        if let Some(cfg) = self.backend.config()
            && settings::body_of(&cfg) != settings::body_of(&self.cfg)
        {
            self.settings.follow(&self.cfg, &cfg);
            self.cfg = cfg;
        }
    }

    pub fn on_msg(&mut self, ctx: &egui::Context, msg: Msg) {
        match msg {
            Msg::Snapshot(jobs) => self.jobs = jobs,
            Msg::Job(job) => self.on_job(*job),
            Msg::Removed(id) => self.jobs.retain(|j| j.id != id),
            Msg::Window(action) => self.on_window(action),
            Msg::Tray(TrayCmd::Open) => self.show(),
            Msg::Tray(TrayCmd::Toggle) if self.visible => self.hide(),
            Msg::Tray(TrayCmd::Toggle) => self.show(),
            Msg::Tray(TrayCmd::Job(id)) => self.open_window(&id),
            Msg::Tray(TrayCmd::Widget) => self.widget_open = !self.widget_open,
            Msg::Tray(TrayCmd::Quit) | Msg::ServerStopped => self.quit = true,
            Msg::Api(reply, result) => self.on_reply(ctx, reply, result),
            Msg::OutputFolder(path) => {
                let path = path.to_string_lossy().into_owned();
                if self.page == Page::Settings {
                    self.settings.draft.output_dir = path;
                } else {
                    self.home.output = Some(path);
                }
            }
            Msg::TempFolder(path) => self.settings.draft.temp_dir = path.to_string_lossy().into_owned(),
            Msg::TorrentFile(path) => self.open_torrent(path),
            Msg::UpdateProgress(done, total) => self.on_update_progress(done, total),
            Msg::UpdateReady(result) => self.on_update_ready(result),
            Msg::Picture(url, image) => self.thumbs.arrived(ctx, url, image),
        }
    }

    fn on_job(&mut self, job: Job) {
        let Some(old) = self.jobs.iter_mut().find(|j| j.id == job.id) else {
            self.note_new_job(&job);
            self.jobs.insert(0, job);
            return;
        };
        let before = std::mem::replace(old, job.clone()).state;
        if before == job.state || before.is_terminal() {
            return;
        }
        let name = fmt::name(&job);
        if job.state.is_terminal() {
            self.after_download(&job);
        }
        match job.state {
            JobState::Done => {
                self.toast(true, "Download complete", name, Some(ToastAction::OpenFolder(job.id)), 6.5);
            }
            JobState::Failed => {
                self.toast(false, "Download failed", name, Some(ToastAction::Resume(job.id)), 8.0);
            }
            _ => return,
        }
        if self.cfg.notification_sound {
            crate::sound::chime(job.state == JobState::Done);
        }
    }

    fn on_window(&mut self, action: WindowAction) {
        match action {
            WindowAction::Show => self.show(),
            WindowAction::Close => self.hide(),
            WindowAction::Minimize => self.commands.push(ViewportCommand::Minimized(true)),
            WindowAction::ToggleMaximize if !self.visible => self.show(),
            WindowAction::ToggleMaximize => self.toggle_maximized = true,
            WindowAction::ToggleFloating => self.widget_open = !self.widget_open,
            // Only for a web page as widget; the native one knows its size.
            WindowAction::ResizeFloating { .. } => {}
            WindowAction::SetAutostart { enabled } => self.autostart = Some(enabled),
        }
    }

    pub fn show(&mut self) {
        self.visible = true;
        self.commands.extend([
            ViewportCommand::Visible(true),
            ViewportCommand::Minimized(false),
            ViewportCommand::Focus,
        ]);
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.commands.push(ViewportCommand::Visible(false));
    }

    fn on_reply(&mut self, ctx: &egui::Context, reply: Reply, result: Result<Value, String>) {
        match (reply, result) {
            (Reply::Playlist { seq }, result) => self.on_playlist(seq, result),
            (Reply::Torrent { path }, result) => self.home.on_torrent(&path, result),
            (Reply::Saved, result) => {
                self.settings.saving = false;
                match result {
                    Ok(v) => {
                        if let Ok(cfg) = serde_json::from_value::<Config>(v) {
                            self.cfg = cfg;
                        }
                        self.settings.draft = settings::Draft::new(&self.cfg);
                        self.say("Settings saved", String::new());
                    }
                    Err(e) => self.fail("Settings were not saved", e),
                }
            }
            (r @ (Reply::Engines | Reply::YtdlpStatus | Reply::Engine { .. } | Reply::Extension), result) => {
                self.on_settings_reply(r, result);
            }
            (Reply::Browser { name }, Ok(_)) => {
                self.say(&format!("{name} is open"), "Follow the installation steps to load the extension.".into());
            }
            (Reply::Browser { .. }, Err(e)) => self.fail("The browser did not open", e),
            (Reply::Say(text), Ok(_)) => {
                if !text.is_empty() {
                    self.say(&text, String::new());
                }
            }
            (Reply::Say(_), Err(e)) => self.fail("That did not work", e),
            (Reply::Parts { id }, result) => {
                self.on_parts(&id, result.ok().and_then(|v| serde_json::from_value(v).ok().flatten()));
            }
            (Reply::Update { asked }, result) => self.on_update_info(asked, result),
            (Reply::Moved, Ok(_)) => {}
            (Reply::Moved, Err(e)) => {
                self.fail("The order was not changed", e);
                self.backend.get("/api/jobs", Reply::Jobs);
            }
            (Reply::Jobs, result) => {
                if let Some(jobs) = result.ok().and_then(|v| serde_json::from_value(v).ok()) {
                    self.jobs = jobs;
                }
            }
            (Reply::Added { request }, Ok(v)) => self.on_added(request, &v),
            (Reply::Added { .. }, Err(e)) => {
                self.home.busy = false;
                self.fail("The download was not added", e);
            }
            (Reply::Batch { requests }, Ok(v)) => self.on_batch(&requests, &v),
            (Reply::Batch { .. }, Err(e)) => {
                if let Some(p) = &mut self.playlist {
                    p.busy = false;
                }
                self.fail("The playlist was not added", e);
            }
        }
        ctx.request_repaint();
    }

    pub fn show_new_downloads(&mut self) {
        self.home.added();
        self.go(Page::Downloads);
        self.category = None;
        self.downloads.filter = downloads::Filter::Active;
    }

    pub fn open_torrent(&mut self, path: PathBuf) {
        self.show_page(Page::Home);
        self.home.set_url(path.to_string_lossy().into_owned());
    }

    pub fn toast(&mut self, good: bool, title: &str, text: String, action: Option<ToastAction>, seconds: f32) {
        self.toast_count += 1;
        if self.toasts.len() >= 3 {
            self.toasts.remove(0);
        }
        self.toasts.push(Toast {
            id: self.toast_count,
            good,
            title: title.into(),
            text,
            action,
            until: Instant::now() + Duration::from_secs_f32(seconds),
            gone: false,
        });
    }

    pub fn say(&mut self, title: &str, text: String) {
        self.toast(true, title, text, None, 4.0);
    }

    pub fn fail(&mut self, title: &str, text: String) {
        self.toast(false, title, text, None, 9.0);
    }

    pub fn go(&mut self, page: Page) {
        self.page = page;
        self.drawer = false;
        if page == Page::Settings || page == Page::About {
            self.load_engines();
        }
    }

    fn show_page(&mut self, page: Page) {
        if self.page != page {
            self.go(page);
        }
    }

    // --- drawing ---------------------------------------------------------------

    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.apply_look(&ctx);
        self.shortcuts(&ctx);
        let p = Pal::of(&ctx);
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, p.bg);

        let bar = Rect::from_min_size(full.min, vec2(full.width(), TITLEBAR));
        self.titlebar(ui, bar);

        self.narrow = full.width() < 820.0;
        self.drawer &= self.narrow;
        let below = Rect::from_min_max(pos2(full.left(), bar.bottom()), full.max);
        let wide = if self.collapsed || self.narrow { CLOSED } else { OPEN };
        let wide = anim::glide(&ctx, Id::unique("sidebar"), wide, anim::SOFT).round();
        let side = below.with_max_x(full.left() + wide);
        let drawer = anim::switch(&ctx, Id::unique("drawer"), self.drawer);
        if drawer == 0.0 {
            self.sidebar(ui, side);
        }

        let content = below.with_min_x(side.right());
        ui.painter().rect_filled(content, 0, p.panel);
        ui.painter().vline(content.left(), content.y_range(), Stroke::new(1.0, p.line));
        ui.painter().hline(full.x_range(), content.top(), Stroke::new(1.0, p.line));

        // Another page fades in and comes up a little.
        let t = anim::enter(&ctx, Id::unique("page"), (self.page as usize, self.category));
        let place = content.translate(vec2(0.0, (10.0 * (1.0 - t)).round()));
        let mut page = ui.new_child(egui::UiBuilder::new().id_salt(self.page as usize).max_rect(place));
        page.set_clip_rect(content);
        page.multiply_opacity(t);
        match self.page {
            Page::Home => self.home_page(&mut page),
            Page::Downloads => self.downloads_page(&mut page),
            Page::Settings => self.settings_page(&mut page),
            Page::About => self.about_page(&mut page),
        }
        if drawer > 0.0 {
            self.drawer(&ctx, below, drawer);
        }
        self.playlist_dialog(&ctx);
        self.again_dialog(&ctx);
        self.update_dialog(&ctx);
        self.announce_update();
        self.confirm_dialog(&ctx);
        self.show_toasts(&ctx);
        self.drop_target(ui, content);
        self.resize_edges(ui, full);
        ui.painter().rect_stroke(full, 0, Stroke::new(1.0, p.line), StrokeKind::Inside);
    }

    /// Unsaved appearance settings are previewed on their page only.
    pub fn apply_look(&mut self, ctx: &egui::Context) {
        let (theme, accent) = if self.page == Page::Settings {
            let d = &self.settings.draft.cfg;
            (d.theme.clone(), d.accent_color.clone())
        } else {
            (self.cfg.theme.clone(), self.cfg.accent_color.clone())
        };
        let look = (theme, theme::parse_hex(&accent).unwrap_or(theme::DEFAULT_ACCENT));
        if self.applied_look.as_ref() != Some(&look) {
            theme::apply(ctx, &look.0, look.1);
            self.applied_look = Some(look);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |m, k| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::S) {
            self.toggle_sidebar();
        }
        if self.drawer && pressed(Modifiers::NONE, Key::Escape) {
            self.drawer = false;
        }
        if pressed(Modifiers::COMMAND, Key::S) && self.page == Page::Settings {
            self.save_settings();
        }
        if pressed(Modifiers::COMMAND, Key::F) {
            self.show_page(Page::Downloads);
            ctx.memory_mut(|m| m.request_focus(downloads::search_id()));
        }
        if self.playlist.is_some() || self.downloads.confirm.is_some() || self.again.is_some() || self.update.open {
            return;
        }
        // Pasting a link works wherever nothing else takes the text.
        if !ctx.egui_wants_keyboard_input() {
            let pasted = ctx.input(|i| {
                i.events.iter().find_map(|e| if let Event::Paste(t) = e { Some(t.clone()) } else { None })
            });
            if let Some(text) = pasted.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
                self.show_page(Page::Home);
                self.home.set_url(text);
            }
        }
    }

    fn titlebar(&mut self, ui: &mut Ui, bar: Rect) {
        let p = Pal::of(ui.ctx());
        let drag = ui.interact(bar, Id::unique("titlebar"), Sense::click_and_drag());
        if drag.drag_started_by(PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        if drag.double_clicked() || std::mem::take(&mut self.toggle_maximized) {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        let open = if self.narrow { self.drawer } else { !self.collapsed };
        let name = if open { "Close sidebar" } else { "Open sidebar" };
        let r = Rect::from_center_size(bar.left_center() + vec2(30.0, 0.0), vec2(34.0, 28.0));
        let resp = w::icon_btn_at(ui, r, Id::unique("sidebar-switch"), Icon::Sidebar, name, false);
        if resp.on_hover_text("Ctrl+Shift+S").clicked() {
            self.toggle_sidebar();
        }
        icons::mascot(ui, bar.left_center() + vec2(66.0, 0.0), 18.0);
        w::text_at(ui, bar.left_center() + vec2(82.0, 0.0), TITLE, semibold(12.5), p.muted, bar.width() - 234.0);

        let buttons = [
            (Icon::Close, "Close to tray", 0),
            (if maximized { Icon::Restore } else { Icon::Maximize }, if maximized { "Restore" } else { "Maximize" }, 1),
            (Icon::Minus, "Minimize", 2),
        ];
        for (icon, name, i) in buttons {
            let r = Rect::from_min_size(pos2(bar.right() - 46.0 * (i + 1) as f32, bar.top()), vec2(46.0, bar.height()));
            let resp = ui.interact(r, Id::unique(("window", i)), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
            let close = i == 0;
            let hot = ui.ctx().animate_bool(resp.id, resp.hovered());
            let fill = if close { Color32::from_rgb(0xc4, 0x2b, 0x1c) } else { p.hover };
            ui.painter().rect_filled(r, 0, fill.gamma_multiply(hot));
            let ink = theme::mix(p.muted, if close { Color32::WHITE } else { p.text }, hot);
            icons::paint(ui, icon, r.center(), 15.0, ink);
            if resp.on_hover_text(name).clicked() {
                match i {
                    0 => self.hide(),
                    1 => ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized)),
                    _ => ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true)),
                }
            }
        }
    }

    /// The open sidebar over the page of a small window.
    fn drawer(&mut self, ctx: &egui::Context, below: Rect, t: f32) {
        Area::new(Id::unique("drawer-layer")).order(Order::Middle).fixed_pos(below.min).constrain(false).fade_in(false).show(ctx, |ui| {
            let around = ui.allocate_rect(below, Sense::click());
            ui.painter().rect_filled(below, 0, Color32::from_black_alpha((120.0 * t) as u8));
            let side = below.with_max_x(below.left() + egui::lerp(CLOSED..=OPEN, t).round());
            let p = Pal::of(ctx);
            ui.painter().add(theme::shadow(&p, 24, 0).as_shape(side, 0));
            // Clicks between the entries do not go to the page or close it.
            ui.interact(side, Id::unique("drawer-body"), Sense::click());
            ui.painter().rect_filled(side, 0, p.bg);
            self.sidebar(ui, side);
            if around.clicked() {
                self.drawer = false;
            }
        });
    }

    fn sidebar(&mut self, ui: &mut Ui, rect: Rect) {
        let p = Pal::of(ui.ctx());
        // 0 with icons only, 1 with names; in between while it moves.
        let open = ((rect.width() - CLOSED) / (OPEN - CLOSED)).clamp(0.0, 1.0);
        let foot = 38.0;
        // Rows get closer before anything is cut off.
        let label = egui::lerp(12.0..=28.0, open);
        let row = ((rect.height() - foot - 20.0 - 2.0 * label) / 11.0).clamp(26.0, 38.0);

        let active = self.jobs.iter().filter(|j| JobState::ACTIVE.contains(&j.state)).count();
        let all = self.page == Page::Downloads && self.category.is_none();
        let item = |icon, name, on, go| Line::Item(Nav { icon, name, on, count: None, dot: None, go });
        let mut lines = vec![
            item(Icon::Home, "Home", self.page == Page::Home, Go::Page(Page::Home)),
            Line::Item(Nav {
                icon: Icon::Download,
                name: "Downloads",
                on: all,
                count: (active > 0).then_some(active),
                dot: None,
                go: Go::Page(Page::Downloads),
            }),
            Line::Group("Categories"),
        ];
        lines.extend(Category::ALL.map(|c| {
            item(c.icon(), c.label(), self.page == Page::Downloads && self.category == Some(c), Go::Category(c))
        }));
        lines.extend([
            Line::Group("App"),
            Line::Item(Nav {
                icon: Icon::Settings,
                name: "Settings",
                on: self.page == Page::Settings,
                count: None,
                dot: self.settings.dirty(&self.cfg).then_some(p.warn),
                go: Go::Page(Page::Settings),
            }),
            Line::Item(Nav {
                icon: Icon::Widget,
                name: "Speed widget",
                on: false,
                count: None,
                dot: self.widget_open.then_some(p.ok),
                go: Go::Widget,
            }),
            Line::Item(Nav {
                icon: Icon::Info,
                name: "About",
                on: self.page == Page::About,
                count: None,
                dot: self.update.available().map(|_| p.accent),
                go: Go::Page(Page::About),
            }),
        ]);

        let mut y = rect.top() + 10.0;
        let places: Vec<Rect> = lines
            .iter()
            .map(|l| {
                let h = if matches!(l, Line::Item(_)) { row } else { label };
                let r = Rect::from_min_size(pos2(rect.left() + 8.0, y), vec2(rect.width() - 16.0, h));
                y += h;
                r
            })
            .collect();

        // One mark for the page, which glides from entry to entry.
        if let Some(i) = lines.iter().position(|l| matches!(l, Line::Item(n) if n.on)) {
            let top = anim::glide(ui.ctx(), Id::unique("nav-mark"), places[i].top() - rect.top(), anim::QUICK);
            let r = Rect::from_min_size(pos2(places[i].left(), rect.top() + top), places[i].size()).shrink2(vec2(0.0, 1.0));
            ui.painter().rect_filled(r, theme::RADIUS, theme::mix(p.bg, p.accent, 0.13));
            let bar = Rect::from_min_size(pos2(r.left(), r.center().y - 8.0), vec2(3.0, 16.0));
            ui.painter().rect_filled(bar, 2, p.accent);
        }
        let mut chosen = None;
        for (line, r) in lines.iter().zip(&places) {
            match line {
                Line::Group(name) => group(ui, *r, name, open),
                Line::Item(n) => {
                    if nav(ui, *r, n, open) {
                        chosen = Some(n.go);
                    }
                }
            }
        }
        match chosen {
            Some(Go::Page(page)) => {
                self.category = None;
                self.go(page);
            }
            Some(Go::Category(c)) => {
                self.category = Some(c);
                self.downloads.filter = downloads::Filter::All;
                self.go(Page::Downloads);
            }
            Some(Go::Widget) => self.widget_open = !self.widget_open,
            None => {}
        }

        // Bottom: what is going on.
        let (dot, text) = if self.totals.running > 0 {
            (p.ok, format!("{} active · {}", self.totals.running, fmt::speed(self.totals.down)))
        } else {
            (p.muted, "Idle".to_string())
        };
        let line = Rect::from_min_max(pos2(rect.left() + 8.0, rect.bottom() - foot), pos2(rect.right() - 8.0, rect.bottom() - 8.0));
        ui.painter().circle_filled(line.left_center() + vec2(icon_x(open), 0.0), 4.0, dot);
        if open == 0.0 {
            ui.interact(line, Id::unique("status"), Sense::hover()).on_hover_text(text);
        } else {
            w::text_at(ui, line.left_center() + vec2(38.0, 0.0), &text, regular(12.5), p.muted.gamma_multiply(open), line.width() - 44.0);
        }
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let hovered = ctx.data(|d| d.get_temp::<bool>(Id::unique("toast-hover"))).unwrap_or(false);
        if !hovered {
            self.toasts.iter_mut().filter(|t| t.until <= now).for_each(|t| t.gone = true);
        }
        if let Some(next) = self.toasts.iter().filter(|t| !t.gone).map(|t| t.until).min() {
            ctx.request_repaint_after(next.saturating_duration_since(now).max(Duration::from_millis(50)));
        }
        let p = Pal::of(ctx);
        let width = (ctx.content_rect().width() - 32.0).min(348.0);
        let mut y = if self.page == Page::Downloads { -56.0 } else { -16.0 };
        let (mut closed, mut acted, mut any_hover) = (None, None, false);
        let mut left = Vec::new();
        for t in self.toasts.iter().rev() {
            // They come in from the side and leave the same way.
            let id = Id::unique(("toast", t.id));
            let there = anim::presence(ctx, id, !t.gone);
            if t.gone && there < 0.02 {
                left.push(t.id);
                continue;
            }
            let at = anim::glide(ctx, id.with("y"), y, anim::SOFT);
            let color = if t.good { p.ok } else { p.bad };
            let shown = Area::new(id)
                .order(Order::Foreground)
                .fade_in(false)
                .constrain(false)
                .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0 + 48.0 * (1.0 - there), at))
                .show(ctx, |ui| {
                    ui.multiply_opacity(there);
                    Frame::new()
                        .fill(if p.dark { p.raised } else { p.bg })
                        .stroke(Stroke::new(1.0, theme::mix(p.line, color, 0.45)))
                        .corner_radius(theme::CARD_RADIUS)
                        .shadow(theme::shadow(&p, 24, 6))
                        .inner_margin(egui::Margin { left: 14, right: 8, top: 10, bottom: 12 })
                        .show(ui, |ui| {
                            ui.set_width(width - 24.0);
                            ui.horizontal_top(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(24.0, 28.0), Sense::hover());
                                icons::paint(ui, if t.good { Icon::Check } else { Icon::Alert }, r.center(), 18.0, color);
                                ui.vertical(|ui| {
                                    ui.set_width(width - 24.0 - 24.0 - 30.0 - 16.0);
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.add_space(4.0);
                                    w::label(ui, &t.title, semibold(13.5), p.text);
                                    if !t.text.is_empty() {
                                        let g = w::galley(ui, &t.text, regular(12.5), p.muted, ui.available_width(), 3);
                                        ui.add(egui::Label::new(g)).on_hover_text(&t.text);
                                    }
                                    if let Some(a) = &t.action {
                                        ui.add_space(3.0);
                                        let (icon, name) = match a {
                                            ToastAction::OpenFolder(_) => (Icon::Folder, "Show in folder"),
                                            ToastAction::Resume(_) => (Icon::Retry, "Try again"),
                                            ToastAction::Update => (Icon::Spark, "What is new"),
                                            ToastAction::KeepOn => (Icon::Power, "Keep it on"),
                                        };
                                        if Btn::secondary(name).icon(icon).height(28.0).show(ui).clicked() {
                                            acted = Some((t.id, a.clone()));
                                        }
                                    }
                                });
                                if w::icon_btn(ui, Icon::Close, "Dismiss").clicked() {
                                    closed = Some(t.id);
                                }
                            });
                        });
                });
            any_hover |= shown.response.contains_pointer();
            if !t.gone {
                y -= shown.response.rect.height() + 10.0;
            }
        }
        self.toasts.retain(|t| !left.contains(&t.id));
        ctx.data_mut(|d| d.insert_temp(Id::unique("toast-hover"), any_hover));
        if let Some((id, action)) = acted {
            closed = Some(id);
            match action {
                ToastAction::OpenFolder(id) => self.job_action(&id, "open-folder"),
                ToastAction::Resume(id) => self.job_action(&id, "resume"),
                ToastAction::Update => self.update.open = true,
                ToastAction::KeepOn => self.keep_on(),
            }
        }
        if let Some(id) = closed {
            self.toasts.iter_mut().filter(|t| t.id == id).for_each(|t| t.gone = true);
            ctx.request_repaint();
        }
    }

    pub fn job_action(&self, id: &str, action: &str) {
        self.backend.post(&format!("/api/jobs/{id}/{action}"), Value::Null, Reply::Say(String::new()));
    }

    /// A .torrent file can be dropped anywhere on the window.
    fn drop_target(&mut self, ui: &Ui, area: Rect) {
        let torrent = |p: &PathBuf| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent"));
        let (hovering, dropped) = ui.input(|i| {
            let dropped: Vec<PathBuf> = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect();
            (!i.raw.hovered_files.is_empty(), dropped)
        });
        if hovering {
            let p = Pal::of(ui.ctx());
            let r = area.shrink(12.0);
            ui.painter().rect(r, 14, p.bg.gamma_multiply(0.92), Stroke::new(2.0, p.accent_text), StrokeKind::Inside);
            icons::paint(ui, Icon::Magnet, r.center() - vec2(0.0, 24.0), 40.0, p.accent_text);
            w::center_text(ui, r.center() + vec2(0.0, 18.0), "Drop a .torrent file to open it", semibold(16.0), p.text);
        }
        match dropped.iter().find(|p| torrent(p)) {
            Some(path) => self.open_torrent(path.clone()),
            None if !dropped.is_empty() => self.fail("This file cannot be opened", "Only .torrent files can be dropped here.".into()),
            None => {}
        }
    }

    /// The window has no system frame, so its edges are made here.
    fn resize_edges(&self, ui: &Ui, full: Rect) {
        if ui.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)) {
            return;
        }
        let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else { return };
        let Some(dir) = edge(full, pos) else { return };
        use ResizeDirection as D;
        let cursor = match dir {
            D::North | D::South => CursorIcon::ResizeVertical,
            D::East | D::West => CursorIcon::ResizeHorizontal,
            D::NorthWest | D::SouthEast => CursorIcon::ResizeNwSe,
            D::NorthEast | D::SouthWest => CursorIcon::ResizeNeSw,
        };
        ui.ctx().set_cursor_icon(cursor);
        if ui.input(|i| i.pointer.primary_pressed()) {
            ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
}

fn edge(full: Rect, pos: Pos2) -> Option<ResizeDirection> {
    use ResizeDirection as D;
    const EDGE: f32 = 4.0;
    // Corners are easier to hit than the sides.
    const CORNER: f32 = 12.0;
    if !full.contains(pos) || full.shrink(EDGE).contains(pos) {
        return None;
    }
    let (left, right) = (pos.x - full.left(), full.right() - pos.x);
    let (top, bottom) = (pos.y - full.top(), full.bottom() - pos.y);
    Some(if top < CORNER && left < CORNER {
        D::NorthWest
    } else if top < CORNER && right < CORNER {
        D::NorthEast
    } else if bottom < CORNER && left < CORNER {
        D::SouthWest
    } else if bottom < CORNER && right < CORNER {
        D::SouthEast
    } else if top < EDGE {
        D::North
    } else if bottom < EDGE {
        D::South
    } else if left < EDGE {
        D::West
    } else {
        D::East
    })
}

#[derive(Clone, Copy)]
enum Go {
    Page(Page),
    Category(Category),
    Widget,
}

struct Nav {
    icon: Icon,
    name: &'static str,
    on: bool,
    count: Option<usize>,
    dot: Option<Color32>,
    go: Go,
}

enum Line {
    Item(Nav),
    Group(&'static str),
}

/// Middle of the icons, from the left edge of an entry.
fn icon_x(open: f32) -> f32 {
    egui::lerp((CLOSED - 16.0) / 2.0..=19.0, open)
}

fn nav(ui: &Ui, area: Rect, n: &Nav, open: f32) -> bool {
    let p = Pal::of(ui.ctx());
    let r = area.shrink2(vec2(0.0, 1.0));
    let resp = ui.interact(r, Id::unique(("nav", n.name)), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Tab, true, n.on, n.name));
    let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    let on = anim::switch(ui.ctx(), resp.id, n.on);
    ui.painter().rect_filled(r, theme::RADIUS, p.hover.gamma_multiply(hot * 0.7 * (1.0 - on)));
    let ink = theme::mix(p.muted, p.text, hot.max(on));
    let y = r.center().y;
    icons::paint(ui, n.icon, pos2(r.left() + icon_x(open), y), 18.0, theme::mix(ink, p.accent_text, on));
    if open > 0.0 {
        let font = if n.on { semibold(13.5) } else { regular(13.5) };
        w::text_at(ui, pos2(r.left() + 38.0, y), n.name, font, ink.gamma_multiply(open), r.width() - 72.0);
    }
    // At the corner of the icon, or at the end of the line.
    let mark = |end: f32| (r.right_top() + vec2(-9.0, 9.0)).lerp(pos2(r.right() - end, y), open);
    if let Some(count) = n.count {
        w::count_at(ui, mark(18.0), count, p.on_accent, p.accent);
    }
    let dot = anim::switch(ui.ctx(), resp.id.with("dot"), n.dot.is_some());
    if dot > 0.0 {
        ui.painter().circle_filled(mark(14.0), 3.5 * dot, n.dot.unwrap_or(p.muted));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(r, theme::RADIUS, Stroke::new(1.5, p.accent_text), StrokeKind::Inside);
    }
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let clicked = resp.clicked();
    if open == 0.0 {
        resp.on_hover_text(n.name);
    }
    clicked
}

/// Its name in the open sidebar, a line in the closed one.
fn group(ui: &Ui, r: Rect, name: &str, open: f32) {
    let p = Pal::of(ui.ctx());
    if open < 1.0 {
        let line = p.line.gamma_multiply(1.0 - open);
        ui.painter().hline(r.shrink2(vec2(10.0, 0.0)).x_range(), r.center().y, Stroke::new(1.0, line));
    }
    if open > 0.0 {
        w::text_at(ui, r.left_center() + vec2(11.0, 3.0), name, semibold(11.5), p.muted.gamma_multiply(open), r.width());
    }
}

pub fn totals(jobs: &[Job]) -> Totals {
    let mut t = Totals::default();
    let mut progress = 0.0;
    for j in jobs {
        // Seeding torrents are running too, with only an upload.
        if j.state == JobState::Running {
            t.running += 1;
            t.down += j.speed_bps.unwrap_or(0).max(0);
            t.up += j.upload_speed_bps.unwrap_or(0).max(0);
            progress += j.progress.clamp(0.0, 100.0);
        }
    }
    if t.running > 0 {
        t.progress = progress / t.running as f32;
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_edges() {
        let w = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 400.0));
        use ResizeDirection as D;
        for (x, y, d) in [
            (250.0, 200.0, None), (1.0, 200.0, Some(D::West)), (499.0, 200.0, Some(D::East)),
            (250.0, 1.0, Some(D::North)), (250.0, 399.0, Some(D::South)), (2.0, 9.0, Some(D::NorthWest)),
            (491.0, 399.0, Some(D::SouthEast)), (900.0, 1.0, None),
        ] {
            assert_eq!(edge(w, pos2(x, y)), d, "{x},{y}");
        }
    }
}
