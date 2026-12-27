//! A window of its own for a download: how far it is, its speed limit, and what
//! happens when it is finished. It can go to the tray while the download runs.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, Context, CursorIcon, Id, Layout, PointerButton, Pos2, Rect, ScrollArea,
    Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
    pos2, vec2,
};
use mdm_core::{Job, JobKind, JobState, Parts};
use reqwest::Method;
use serde_json::{Value, json};

use crate::anim;
use crate::app::{App, Speed, ToastAction};
use crate::backend::Reply;
use crate::floating;
use crate::fmt;
use crate::icons::{self, Icon};
use crate::theme::{self, Pal, RADIUS, bold, regular, semibold};
use crate::widgets::{self as w, Btn, Tab};

const WIDTH: f32 = 560.0;
const BAR: f32 = 36.0;
const PAD: f32 = 16.0;
const PART_ROW: f32 = 22.0;
/// More at once are a playlist or a restored list, which gets no windows.
const SINGLES: usize = 3;
/// So long the user can still keep the computer on.
const COUNTDOWN: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Status,
    Limit,
    After,
}

/// What to do when the download is finished.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct After {
    pub open_file: bool,
    pub open_folder: bool,
    pub quit: bool,
    pub turn_off: bool,
}

pub struct Win {
    pub id: String,
    pub page: Page,
    pub details: bool,
    /// Not in the tray.
    pub shown: bool,
    pub after: After,
    pub parts: Option<Parts>,
    asked: Option<Instant>,
    speed: VecDeque<f32>,
    limited: bool,
    /// KB/s
    limit: u32,
    /// Asking whether the download should go.
    removing: bool,
    /// Come to the front.
    raise: bool,
    start: Option<Pos2>,
    at: Option<Pos2>,
}

impl Win {
    fn new(job: &Job) -> Win {
        Win {
            id: job.id.clone(),
            page: Page::Status,
            details: false,
            shown: true,
            after: After::default(),
            parts: None,
            asked: None,
            speed: std::iter::repeat_n(0.0, Speed::LEN).collect(),
            limited: job.speed_limit > 0,
            limit: if job.speed_limit > 0 { (job.speed_limit / 1024).max(1) as u32 } else { 1024 },
            removing: false,
            raise: false,
            start: None,
            at: None,
        }
    }

    fn size(&self, job: &Job) -> Vec2 {
        let tall = match job.state {
            JobState::Done => 236.0,
            _ if self.details && self.page == Page::Status => 672.0,
            _ => 470.0,
        };
        vec2(WIDTH, tall)
    }

    fn hide(&mut self) {
        self.shown = false;
        self.removing = false;
        self.start = self.at.or(self.start);
    }
}

#[derive(Default)]
pub struct State {
    pub wins: Vec<Win>,
    /// Added a moment ago; how many come together decides about windows.
    fresh: Vec<(Instant, String)>,
    /// Get a window when they start.
    wanted: HashSet<String>,
    quit_when_idle: bool,
    off_when_idle: bool,
    off_at: Option<Instant>,
}

impl App {
    // --- when they open and close ----------------------------------------------

    /// A download that was not in the list before.
    pub fn note_new_job(&mut self, job: &Job) {
        if self.cfg.progress_window && matches!(job.state, JobState::Queued | JobState::Running) {
            self.windows.fresh.push((Instant::now(), job.id.clone()));
        }
    }

    pub fn open_window(&mut self, id: &str) {
        let Some(job) = self.jobs.iter().find(|j| j.id == id) else { return };
        match self.windows.wins.iter_mut().find(|w| w.id == id) {
            Some(win) => {
                win.raise = win.shown;
                win.shown = true;
            }
            None => self.windows.wins.push(Win::new(job)),
        }
    }

    /// Everything about the windows that goes by the clock.
    pub fn tick_windows(&mut self, ctx: &Context, second: bool) {
        let now = Instant::now();
        let s = &mut self.windows;
        s.wins.retain(|w| self.jobs.iter().any(|j| j.id == w.id));
        if let Some((first, _)) = s.fresh.first() {
            let wait = Duration::from_millis(400).saturating_sub(now - *first);
            if wait.is_zero() {
                let fresh = std::mem::take(&mut s.fresh);
                if fresh.len() <= SINGLES {
                    s.wanted.extend(fresh.into_iter().map(|(_, id)| id));
                }
            } else {
                ctx.request_repaint_after(wait);
            }
        }
        if !s.wanted.is_empty() {
            let mut start = Vec::new();
            s.wanted.retain(|id| match self.jobs.iter().find(|j| j.id == *id).map(|j| j.state) {
                Some(JobState::Queued) => true,
                Some(JobState::Running) => {
                    start.push(id.clone());
                    false
                }
                _ => false,
            });
            for id in start {
                self.open_window(&id);
            }
        }
        for win in &mut self.windows.wins {
            let Some(job) = self.jobs.iter().find(|j| j.id == win.id) else { continue };
            if second {
                win.speed.pop_front();
                win.speed.push_back(if job.state == JobState::Running { job.speed_bps.unwrap_or(0) as f32 } else { 0.0 });
            }
            let old = match win.asked {
                None => true,
                Some(at) => job.state == JobState::Running && now - at >= Duration::from_secs(1),
            };
            if win.shown && win.page == Page::Status && !job.state.is_terminal() && old {
                win.asked = Some(now);
                self.backend.get(&format!("/api/jobs/{}/parts", win.id), Reply::Parts { id: win.id.clone() });
            }
        }
        self.end_when_idle(ctx, now);
    }

    pub fn on_parts(&mut self, id: &str, parts: Option<Parts>) {
        if let Some(win) = self.windows.wins.iter_mut().find(|w| w.id == id) {
            // Between two files, or between two notes, there is nothing for a moment.
            if parts.is_some() || self.jobs.iter().any(|j| j.id == id && j.state != JobState::Running) {
                win.parts = parts;
            }
        }
    }

    /// The download has come to its end, well or not.
    pub fn after_download(&mut self, job: &Job) {
        let Some(i) = self.windows.wins.iter().position(|w| w.id == job.id) else { return };
        let after = self.windows.wins[i].after;
        // Also after a failure: nobody may be there to see it.
        self.windows.quit_when_idle |= after.quit;
        self.windows.off_when_idle |= after.turn_off;
        if job.state != JobState::Done {
            return;
        }
        if after.open_folder {
            self.job_action(&job.id, "open-folder");
        }
        if after.open_file
            && let Some(path) = &job.output_path
        {
            self.open_file(path);
        }
        let win = &mut self.windows.wins[i];
        win.removing = false;
        win.parts = None;
        if !win.shown || after.open_file || after.open_folder {
            self.windows.wins.remove(i);
        }
    }

    fn end_when_idle(&mut self, ctx: &Context, now: Instant) {
        let s = &mut self.windows;
        if !s.quit_when_idle && !s.off_when_idle {
            return;
        }
        if self.jobs.iter().any(|j| matches!(j.state, JobState::Running | JobState::Queued)) {
            s.off_at = None;
            return;
        }
        if !s.off_when_idle {
            s.quit_when_idle = false;
            self.quit = true;
            return;
        }
        match s.off_at {
            None => {
                s.off_at = Some(now + COUNTDOWN);
                self.show();
                self.toast(
                    true,
                    "The computer turns off in a minute",
                    "All downloads have ended.".into(),
                    Some(ToastAction::KeepOn),
                    COUNTDOWN.as_secs_f32(),
                );
            }
            Some(at) if now >= at => {
                (s.off_when_idle, s.quit_when_idle) = (false, false);
                self.turn_off = true;
            }
            Some(_) => {}
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    pub fn keep_on(&mut self) {
        let s = &mut self.windows;
        (s.off_when_idle, s.quit_when_idle, s.off_at) = (false, false, None);
    }

    // --- drawing -----------------------------------------------------------------

    /// Shows the windows; call it in the main window's pass.
    pub fn job_windows(&mut self, ctx: &Context) {
        let mut wins = std::mem::take(&mut self.windows.wins);
        let monitor = ctx.input(|i| i.viewport().monitor_size);
        for (n, win) in wins.iter_mut().filter(|w| w.shown).enumerate() {
            let Some(job) = self.jobs.iter().find(|j| j.id == win.id).cloned() else { continue };
            let size = win.size(&job);
            let mut builder = ViewportBuilder::default()
                .with_title(title(&job))
                .with_app_id("mdm")
                .with_icon(self.icon.clone())
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false)
                .with_maximize_button(false)
                .with_inner_size(size);
            // In the middle, each one a little lower than the one before.
            if win.start.is_none() {
                let step = 32.0 * (n % 8) as f32;
                win.start = monitor.map(|m| ((m - vec2(WIDTH, 560.0)) / 2.0 + Vec2::splat(step)).max(Vec2::ZERO).to_pos2());
            }
            if let Some(pos) = win.start {
                builder = builder.with_position(pos);
            }
            let id = ViewportId::from_hash_of(("download", &win.id));
            if std::mem::take(&mut win.raise) {
                ctx.send_viewport_cmd_to(id, ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd_to(id, ViewportCommand::Focus);
            }
            ctx.show_viewport_immediate(id, builder, |ui, _| {
                let (at, closed) = ui.input(|i| (i.viewport().outer_rect.map(|r| r.min), i.viewport().close_requested()));
                win.at = at.or(win.at);
                self.job_window(ui, win, &job);
                if closed {
                    win.hide();
                }
            });
            if !win.shown {
                ctx.request_repaint();
            }
        }
        // Closed and finished: nothing to come back to.
        wins.retain(|w| w.shown || self.jobs.iter().any(|j| j.id == w.id && j.state != JobState::Done));
        // One may have been opened from another one meanwhile.
        wins.append(&mut self.windows.wins);
        self.windows.wins = wins;
    }

    /// The contents of one window.
    pub fn job_window(&mut self, ui: &mut Ui, win: &mut Win, job: &Job) {
        let p = Pal::of(ui.ctx());
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, p.panel);
        let id = Id::unique(("window", &win.id));
        self.window_bar(ui, Rect::from_min_size(full.min, vec2(full.width(), BAR)), id, win, job);
        let body = Rect::from_min_max(full.min + vec2(PAD, BAR + 14.0), full.max - vec2(PAD, PAD));
        ui.push_id(id, |ui| {
            let head = Rect::from_min_size(body.min, vec2(body.width(), 40.0));
            self.window_head(ui, head, job, &p);
            let foot = Rect::from_min_max(pos2(body.left(), body.bottom() - theme::CONTROL), body.max);
            let rest = Rect::from_min_max(pos2(body.left(), head.bottom() + 14.0), pos2(body.right(), foot.top() - 14.0));
            if job.state == JobState::Done {
                self.window_done(ui, rest, foot, win, job, &p);
                return;
            }
            let mut inner = ui.new_child(UiBuilder::new().max_rect(rest).layout(Layout::top_down(Align::Min)));
            let tab = |text, icon| Tab { text, icon: Some(icon), count: None };
            let tabs = [tab("Status", Icon::Download), tab("Speed limit", Icon::Bolt), tab("When finished", Icon::Check)];
            let pages = [Page::Status, Page::Limit, Page::After];
            let on = pages.iter().position(|t| *t == win.page).unwrap_or(0);
            if let Some(i) = w::segments(&mut inner, "window-tabs", &tabs, on, true) {
                win.page = pages[i];
            }
            inner.add_space(6.0);
            let t = anim::enter(inner.ctx(), id.with("page"), on);
            inner.multiply_opacity(t);
            match win.page {
                Page::Status => self.window_status(&mut inner, id, win, job, &p),
                Page::Limit => self.window_limit(&mut inner, id, win, job),
                Page::After => self.window_after(&mut inner, win),
            }
            self.window_foot(ui, foot, id, win, job, &p);
        });
        ui.painter().rect_stroke(full, 0, Stroke::new(1.0, p.line), StrokeKind::Inside);
    }

    fn window_bar(&mut self, ui: &mut Ui, bar: Rect, id: Id, win: &mut Win, job: &Job) {
        let p = Pal::of(ui.ctx());
        ui.painter().rect_filled(bar, 0, p.bg);
        ui.painter().hline(bar.x_range(), bar.bottom(), Stroke::new(1.0, p.line));
        let drag = ui.interact(bar, id.with("bar"), Sense::click_and_drag());
        if drag.drag_started_by(PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        icons::mascot(ui, bar.left_center() + vec2(22.0, 0.0), 18.0);
        w::text_at(ui, bar.left_center() + vec2(38.0, 0.0), &title(job), semibold(12.5), p.muted, bar.width() - 122.0);
        let close = if job.state == JobState::Done { "Close" } else { "Hide in the tray" };
        for (i, (icon, name)) in [(Icon::Close, close), (Icon::Minus, "Minimize")].into_iter().enumerate() {
            let r = Rect::from_center_size(bar.right_center() - vec2(20.0 + 34.0 * i as f32, 0.0), vec2(30.0, 28.0));
            if w::icon_btn_at(ui, r, id.with(("bar", i)), icon, name, false).clicked() {
                if i == 0 {
                    win.hide();
                } else {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
                }
            }
        }
    }

    fn window_head(&mut self, ui: &mut Ui, r: Rect, job: &Job, p: &Pal) {
        let icon = Rect::from_min_size(r.min, vec2(40.0, 40.0));
        ui.painter().rect_filled(icon, RADIUS, p.tint(p.accent));
        icons::paint(ui, fmt::icon(job), icon.center(), 22.0, p.accent_text);
        let x = icon.right() + 12.0;
        let width = r.right() - x;
        let name = fmt::name(job);
        let g = w::galley(ui, &name, semibold(14.5), p.text, width, 1);
        let cut = g.elided;
        let area = Rect::from_min_size(pos2(x, r.top()), g.size());
        ui.painter().galley(area.min, g, p.text);
        if cut {
            ui.interact(area, ui.scope_id().with("name"), Sense::hover()).on_hover_text(&name);
        }
        let about = [Some(fmt::site(&job.url, job.kind)), fmt::format(job, &self.cfg), Some(fmt::engine(job, &self.cfg).into())];
        let about = about.into_iter().flatten().collect::<Vec<_>>().join("  ·  ");
        w::text_at(ui, pos2(x, r.bottom() - 8.0), &about, regular(12.5), p.muted, width);
    }

    fn window_status(&mut self, ui: &mut Ui, id: Id, win: &mut Win, job: &Job, p: &Pal) {
        let width = ui.available_width();
        // How far it is.
        let (r, _) = ui.allocate_exact_size(vec2(width, 42.0), Sense::hover());
        let running = job.state == JobState::Running;
        let color = match job.state {
            JobState::Failed => p.bad,
            _ if running => p.accent,
            _ => p.muted,
        };
        w::text_at(ui, pos2(r.left(), r.top() + 14.0), &fmt::pct(job.progress), bold(22.0), p.text, 120.0);
        let size = w::galley(ui, &fmt::size(job).unwrap_or_else(|| "Size not known yet".into()), semibold(13.0), p.muted, 300.0, 1);
        ui.painter().galley(pos2(r.right() - size.size().x, r.top() + 8.0), size, p.muted);
        let done = anim::glide(ui.ctx(), id.with("done"), job.progress / 100.0, 8.0);
        w::progress(ui, Rect::from_min_max(pos2(r.left(), r.bottom() - 8.0), r.max), done, color);
        ui.add_space(4.0);

        let down = job.speed_bps.unwrap_or(0).max(0);
        let none = || "–".to_string();
        let (state, ink) = state_of(job, p);
        let up = job.upload_speed_bps.unwrap_or(0);
        let speed = if up > 0 { format!("↓ {}  ↑ {}", fmt::speed(down), fmt::speed(up)) } else { fmt::speed(down) };
        let left = job.eta_sec.filter(|e| *e > 0 && running && down > 0).map_or_else(none, fmt::duration);
        let lines = win.parts.as_ref().map(|parts| parts.active.len()).filter(|n| *n > 0 && running);
        let resumes = match job.kind {
            JobKind::Direct if win.parts.as_ref().is_none_or(|parts| parts.active.len() < 2) => "Not known",
            _ => "Yes",
        };
        let limit = if job.speed_limit > 0 { fmt::speed(job.speed_limit) } else { "None".into() };
        let half = (width - 20.0) / 2.0;
        let pairs = [
            [("Status", state, ink), ("Speed", if running { speed } else { none() }, p.text)],
            [("Time left", left, p.text), ("Connections", lines.map_or_else(none, |n| n.to_string()), p.text)],
            [("Can be resumed", resumes.into(), p.text), ("Speed limit", limit, p.text)],
        ];
        ui.spacing_mut().item_spacing.y = 3.0;
        for pair in pairs {
            let (r, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
            for (i, (name, value, ink)) in pair.into_iter().enumerate() {
                let x = r.left() + i as f32 * (half + 20.0);
                fact(ui, Rect::from_min_size(pos2(x, r.top()), vec2(half, r.height())), name, &value, ink, p);
            }
        }
        let (r, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
        fact(ui, r.with_max_x(r.right() - 32.0), "Link", &fmt::middle(&job.url, 64), p.text, p);
        let copy = Rect::from_center_size(pos2(r.right() - 12.0, r.center().y), vec2(24.0, 22.0));
        if w::icon_btn_at(ui, copy, id.with("copy"), Icon::Copy, "Copy link", false).clicked() {
            ui.ctx().copy_text(job.url.clone());
        }
        let (r, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
        fact(ui, r, "Goes to", &fmt::middle(&job.output_dir.to_string_lossy(), 64), p.text, p);
        ui.add_space(6.0);

        // The error takes the place of the graph.
        let (r, _) = ui.allocate_exact_size(vec2(width, 46.0), Sense::hover());
        let error = job.error.as_deref().map(str::trim).filter(|e| !e.is_empty() && !running);
        if let Some(error) = error {
            let g = w::galley(ui, error, regular(12.5), p.bad, r.width(), 3);
            ui.painter().galley(r.min, g, p.bad);
            ui.interact(r, id.with("error"), Sense::hover()).on_hover_text(error);
        } else {
            ui.painter().rect(r, RADIUS, p.bg, Stroke::new(1.0, p.line), StrokeKind::Inside);
            let top = win.speed.iter().copied().fold(64.0 * 1024.0, f32::max) * 1.15;
            floating::curve(ui, r.shrink2(vec2(1.0, 3.0)), &win.speed, top, p.accent_text);
        }
        if win.details {
            ui.add_space(12.0);
            details(ui, id, win, job, p);
        }
    }

    fn window_limit(&mut self, ui: &mut Ui, id: Id, win: &mut Win, job: &Job) {
        w::row(ui, "Limit this download", "The others go on at full speed.", 44.0, |ui| {
            w::toggle(ui, &mut win.limited, "Limit this download")
        });
        ui.add_enabled_ui(win.limited, |ui| {
            if !win.limited {
                ui.multiply_opacity(0.45);
            }
            w::row(ui, "Highest speed (KB/s)", "1024 KB/s are 1 MB/s.", 128.0, |ui| {
                w::stepper(ui, id.with("limit"), &mut win.limit, 1..=999_999, 128, "Highest speed (KB/s)")
            });
            ui.horizontal(|ui| {
                for (name, kb) in [("256 KB/s", 256), ("512 KB/s", 512), ("1 MB/s", 1024), ("2 MB/s", 2048), ("5 MB/s", 5120)] {
                    if Btn::secondary(name).height(30.0).enabled(win.limited).show(ui).clicked() {
                        win.limit = kb;
                    }
                }
            });
        });
        ui.add_space(10.0);
        let speed = if win.limited { i64::from(win.limit) * 1024 } else { 0 };
        ui.horizontal(|ui| {
            if Btn::primary("Apply").icon(Icon::Check).enabled(speed != job.speed_limit).show(ui).clicked() {
                let path = format!("/api/jobs/{}/limit", job.id);
                self.backend.post(&path, json!({ "speed": speed }), Reply::Say(String::new()));
            }
            ui.add_space(4.0);
            w::note(ui, if job.speed_limit > 0 { format!("In use: {}", fmt::speed(job.speed_limit)) } else { "In use: no limit".into() });
        });
        ui.add_space(6.0);
        if matches!(job.kind, JobKind::Video | JobKind::Audio) {
            w::note(ui, "Videos stop for a few seconds to take on another limit, and go on where they were.");
        }
        if let Some(all) = self.cfg.speed_limit.as_deref().filter(|l| !l.trim().is_empty()) {
            w::note(ui, format!("All downloads together are limited to {all} in the settings."));
        }
    }

    fn window_after(&mut self, ui: &mut Ui, win: &mut Win) {
        let a = &mut win.after;
        let mut switch = |title: &str, help: &str, on: &mut bool| {
            w::row(ui, title, help, 44.0, |ui| w::toggle(ui, on, title).changed())
        };
        switch("Open the file", "", &mut a.open_file);
        switch("Show it in its folder", "", &mut a.open_folder);
        switch("Close mDm", "As soon as nothing else is downloading.", &mut a.quit);
        switch("Turn off the computer", "As soon as nothing else is downloading. You get a minute to stop it.", &mut a.turn_off);
        let mut always = self.cfg.progress_window;
        if switch("Open this window for new downloads", "Not for playlists. You can always open it from the list.", &mut always) {
            self.cfg.progress_window = always;
            let body = json!({ "progress_window": always });
            self.backend.call(Method::PUT, "/api/config", body, Reply::Say(String::new()));
        }
    }

    fn window_foot(&mut self, ui: &mut Ui, r: Rect, id: Id, win: &mut Win, job: &Job, p: &Pal) {
        let mut right = ui.new_child(UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)));
        if win.removing {
            if Btn::primary("Remove").icon(Icon::Trash).show(&mut right).clicked() {
                self.backend.call(Method::DELETE, &format!("/api/jobs/{}", job.id), Value::Null, Reply::Say(String::new()));
                win.hide();
            }
            if Btn::secondary("Keep").show(&mut right).clicked() {
                win.removing = false;
            }
            w::text_at(ui, r.left_center(), "Remove it? Its progress will be lost.", semibold(13.0), p.text, r.width() - 190.0);
            return;
        }
        if Btn::secondary("Cancel").icon(Icon::Close).show(&mut right).clicked() {
            win.removing = true;
        }
        let (icon, name, action) = match job.state {
            JobState::Running | JobState::Queued => (Icon::Pause, "Pause", "pause"),
            JobState::Failed => (Icon::Retry, "Try again", "resume"),
            _ => (Icon::Play, "Resume", "resume"),
        };
        if Btn::primary(name).icon(icon).show(&mut right).clicked() {
            self.job_action(&job.id, action);
        }
        let hide = Btn::secondary("Hide in tray").icon(Icon::Tray).show(&mut right);
        if hide.on_hover_text("The download goes on. Open this window again from the tray icon or the list.").clicked() {
            win.hide();
        }
        if win.page == Page::Status {
            let name = if win.details { "Hide details" } else { "Show details" };
            let text = w::galley(ui, name, semibold(13.0), p.muted, 200.0, 1);
            let area = Rect::from_min_size(r.min, vec2(text.size().x + 30.0, r.height()));
            let resp = ui.interact(area, id.with("details"), Sense::click());
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::DisclosureTriangle, true, win.details, name));
            let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
            let ink = theme::mix(p.muted, p.text, hot);
            let turn = anim::switch(ui.ctx(), resp.id.with("turn"), win.details);
            icons::paint_turned(ui, Icon::ChevronRight, area.left_center() + vec2(8.0, 0.0), 14.0, ink, turn);
            w::text_at(ui, area.left_center() + vec2(20.0, 0.0), name, semibold(13.0), ink, 200.0);
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                win.details = !win.details;
            }
        }
    }

    fn window_done(&mut self, ui: &mut Ui, r: Rect, foot: Rect, win: &mut Win, job: &Job, p: &Pal) {
        let c = pos2(r.left() + 20.0, r.top() + 20.0);
        ui.painter().circle_filled(c, 15.0, p.tint(p.ok));
        icons::paint(ui, Icon::Check, c, 17.0, p.ok);
        let x = r.left() + 52.0;
        let size = fmt::size(job).map(|s| format!("  ·  {s}")).unwrap_or_default();
        w::text_at(ui, pos2(x, r.top() + 11.0), &format!("Download complete{size}"), semibold(14.0), p.text, r.right() - x);
        let path = job.output_path.as_ref().unwrap_or(&job.output_dir).to_string_lossy().into_owned();
        let line = Rect::from_min_max(pos2(x, r.top() + 22.0), pos2(r.right(), r.top() + 42.0));
        w::text_at(ui, line.left_center(), &fmt::middle(&path, 70), regular(12.5), p.muted, line.width());
        ui.interact(line, ui.scope_id().with("path"), Sense::hover()).on_hover_text(path);

        let mut right = ui.new_child(UiBuilder::new().max_rect(foot).layout(Layout::right_to_left(Align::Center)));
        if let Some(file) = &job.output_path
            && Btn::primary("Open").icon(Icon::External).show(&mut right).clicked()
        {
            self.open_file(file);
            win.hide();
        }
        if Btn::secondary("Show in folder").icon(Icon::Folder).show(&mut right).clicked() {
            self.job_action(&job.id, "open-folder");
            win.hide();
        }
        if Btn::secondary("Close").show(&mut right).clicked() {
            win.hide();
        }
    }
}

pub fn title(job: &Job) -> String {
    let name = fmt::name(job);
    match job.state {
        JobState::Done => format!("Complete – {name}"),
        _ => format!("{} – {name}", fmt::pct(job.progress)),
    }
}

fn state_of(job: &Job, p: &Pal) -> (String, Color32) {
    let down = job.speed_bps.unwrap_or(0) > 0;
    match job.state {
        JobState::Running if down => ("Receiving data".into(), p.ok),
        JobState::Running if job.progress >= 100.0 && job.upload_speed_bps.unwrap_or(0) > 0 => ("Seeding".into(), p.ok),
        JobState::Running if job.progress >= 100.0 => ("Finishing".into(), p.text),
        JobState::Running if job.progress > 0.0 => ("Waiting for data".into(), p.text),
        JobState::Running => ("Connecting".into(), p.text),
        JobState::Paused => ("Paused".into(), p.warn),
        JobState::Failed => ("Failed".into(), p.bad),
        JobState::Done => ("Complete".into(), p.ok),
        JobState::Queued => {
            let text = fmt::waiting(job, mdm_core::now_millis());
            (text.split_once(": ").map_or(text.clone(), |(when, _)| when.into()), p.muted)
        }
    }
}

fn fact(ui: &mut Ui, r: Rect, name: &str, value: &str, ink: Color32, p: &Pal) {
    w::text_at(ui, r.left_center(), name, regular(12.5), p.muted, 104.0);
    w::text_at(ui, r.left_center() + vec2(108.0, 0.0), value, semibold(12.5), ink, r.width() - 108.0);
}

/// Which parts of the file are there, and the ones on their way.
fn details(ui: &mut Ui, id: Id, win: &Win, job: &Job, p: &Pal) {
    let width = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    w::text_at(ui, r.left_center(), "Parts of the file", semibold(12.5), p.text, 200.0);
    let Some(parts) = &win.parts else {
        let why = match job.kind {
            JobKind::Video | JobKind::Audio => "Nothing is known about them. yt-dlp loads small files and streams itself.",
            _ => "Nothing is known about them yet. Small files come in one piece.",
        };
        w::note(ui, why);
        return;
    };
    let file = w::galley(ui, &format!("{}  ·  {}", fmt::middle(&parts.file, 44), fmt::bytes(parts.total as i64)), regular(12.0), p.muted, width - 130.0, 1);
    ui.painter().galley(pos2(r.right() - file.size().x, r.center().y - file.size().y / 2.0), file, p.muted);

    let (r, _) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
    let empty = theme::mix(p.bg, p.muted, 0.22);
    ui.painter().rect_filled(r, 3, empty);
    let n = parts.stripes.len().max(1) as f32;
    let x = |i: usize| r.left() + r.width() * i as f32 / n;
    let mut from = 0;
    for i in 1..=parts.stripes.len() {
        // Equal neighbours are drawn as one, without lines between them.
        if i == parts.stripes.len() || parts.stripes[i] != parts.stripes[from] {
            if parts.stripes[from] > 0 {
                let fill = theme::mix(empty, p.accent, f32::from(parts.stripes[from]) / 100.0);
                ui.painter().rect_filled(Rect::from_x_y_ranges(x(from)..=x(i), r.y_range()), 0, fill);
            }
            from = i;
        }
    }
    let total = parts.total.max(1) as f32;
    for part in &parts.active {
        let x = r.left() + r.width() * (part.start + part.loaded) as f32 / total;
        ui.painter().vline(x.min(r.right() - 1.0), r.y_range(), Stroke::new(2.0, p.text));
    }
    ui.add_space(4.0);

    let columns = [0.0, 44.0, 170.0];
    let (r, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
    for (x, name) in columns.into_iter().zip(["No.", "Starts at", "Loaded"]) {
        w::text_at(ui, r.left_center() + vec2(x, 0.0), name, semibold(12.0), p.muted, 120.0);
    }
    ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, p.line));
    ScrollArea::vertical().id_salt(id.with("parts")).max_height(ui.available_height()).auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, part) in parts.active.iter().enumerate() {
            let (r, _) = ui.allocate_exact_size(vec2(width, PART_ROW), Sense::hover());
            let c = r.left_center();
            w::text_at(ui, c, &(i + 1).to_string(), regular(12.5), p.muted, 40.0);
            w::text_at(ui, c + vec2(columns[1], 0.0), &fmt::bytes(part.start as i64), regular(12.5), p.text, 120.0);
            let text = format!("{} of {}", fmt::bytes(part.loaded as i64), fmt::bytes(part.length as i64));
            w::text_at(ui, c + vec2(columns[2], 0.0), &text, regular(12.5), p.text, 150.0);
            let bar = Rect::from_min_max(pos2(c.x + 330.0, c.y - 2.5), pos2(r.right() - 10.0, c.y + 2.5));
            w::progress(ui, bar, part.loaded as f32 / part.length.max(1) as f32, p.accent);
        }
        if parts.active.is_empty() {
            w::note(ui, "No part is on its way at the moment.");
        }
    });
}
