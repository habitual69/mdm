//! The list of downloads with live progress.

use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui::{
    self, Align, Color32, CursorIcon, Id, Key, Layout, Modal, Rect, ScrollArea, Sense, Shape,
    Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, Role, pos2, vec2,
};
use mdm_core::{Config, Job, JobState};
use reqwest::Method;
use serde_json::{Value, json};

use crate::anim;
use crate::app::{App, Page, Speed};
use crate::backend::Reply;
use crate::fmt::{self, Category};
use crate::icons::{self, Icon};
use crate::theme::{self, CARD_RADIUS, Pal, bold, mono, regular, semibold};
use crate::thumbs;
use crate::widgets::{self as w, Btn, Tab};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    Active,
    Downloaded,
    Failed,
    All,
}

impl Filter {
    const ALL: [Filter; 4] = [Filter::Active, Filter::Downloaded, Filter::Failed, Filter::All];

    fn accepts(self, s: JobState) -> bool {
        match self {
            // Paused downloads are not finished either; they belong here.
            Filter::Active => !s.is_terminal(),
            Filter::Downloaded => s == JobState::Done,
            Filter::Failed => s == JobState::Failed,
            Filter::All => true,
        }
    }
}

#[derive(Default)]
pub struct State {
    pub filter: Filter,
    pub search: String,
    /// Failed download whose whole error text is shown.
    open_error: Option<String>,
    /// Unfinished download that is about to be removed.
    pub confirm: Option<(String, String)>,
    drag: Option<Drag>,
}

/// A waiting download on its way to another place in the queue.
struct Drag {
    id: String,
    /// Where the pointer holds the card, from its top.
    grab: f32,
}

pub fn search_id() -> Id {
    Id::unique("downloads-search")
}

const GROUPS: [(JobState, &str); 5] = [
    (JobState::Running, "Downloading"),
    (JobState::Queued, "Queued"),
    (JobState::Paused, "Paused"),
    (JobState::Done, "Finished"),
    (JobState::Failed, "Failed"),
];

/// Indices of the jobs to show, by group.
fn grouped(jobs: &[Job], filter: Filter, category: Option<Category>, search: &str) -> Vec<(JobState, Vec<usize>)> {
    let search = search.trim().to_lowercase();
    let mut groups: Vec<(JobState, Vec<usize>)> = GROUPS.iter().map(|(s, _)| (*s, Vec::new())).collect();
    for (i, j) in jobs.iter().enumerate() {
        let fits = filter.accepts(j.state)
            && category.is_none_or(|c| Category::of(j) == c)
            && (search.is_empty()
                || fmt::name(j).to_lowercase().contains(&search)
                || j.url.to_lowercase().contains(&search));
        if fits && let Some(g) = groups.iter_mut().find(|(s, _)| *s == j.state) {
            g.1.push(i);
        }
    }
    // The next one to start is on top; everything else is newest first.
    groups[1].1.sort_by_key(|i| jobs[*i].position);
    groups.retain(|(_, list)| !list.is_empty());
    groups
}

/// The waiting downloads, next one first.
fn waiting(jobs: &[Job]) -> Vec<String> {
    let mut list: Vec<&Job> = jobs.iter().filter(|j| j.state == JobState::Queued).collect();
    list.sort_by_key(|j| j.position);
    list.into_iter().map(|j| j.id.clone()).collect()
}

/// Which download `id` has to go before when it was dropped at its place in
/// `shown`. Others may be hidden by the search: it then stays behind the one
/// that is shown above it.
fn before(queue: &[String], shown: &[&str], id: &str) -> Option<String> {
    let at = shown.iter().position(|s| *s == id)?;
    if let Some(next) = shown.get(at + 1) {
        return Some(next.to_string());
    }
    let above = shown.get(at.checked_sub(1)?)?;
    let mut rest = queue.iter().filter(|q| *q != id).skip_while(|q| q != above);
    rest.nth(1).cloned()
}

/// What the server is about to do, so that nothing jumps back meanwhile.
fn reorder(jobs: &mut [Job], id: &str, before: Option<&str>) {
    let old = waiting(jobs);
    let mut places: Vec<i64> = jobs.iter().filter(|j| j.state == JobState::Queued).map(|j| j.position).collect();
    places.sort_unstable();
    let mut new: Vec<&String> = old.iter().filter(|q| *q != id).collect();
    let Some(own) = old.iter().find(|q| *q == id) else { return };
    let to = before.and_then(|b| new.iter().position(|q| *q == b)).unwrap_or(new.len());
    new.insert(to, own);
    for (q, place) in new.iter().zip(places) {
        if let Some(job) = jobs.iter_mut().find(|j| j.id == **q) {
            job.position = place;
        }
    }
}

pub fn ago(job: &Job) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    match now - job.updated_at.timestamp() {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3600),
        s => format!("{} ago", fmt::count((s / 86_400) as usize, "day", "days")),
    }
}

impl App {
    pub fn downloads_page(&mut self, ui: &mut Ui) {
        let p = Pal::of(ui.ctx());
        let area = ui.max_rect();
        let m = super::margin(ui);
        let footer = Rect::from_min_max(pos2(area.left(), area.bottom() - 40.0), area.max);
        self.footer(ui, footer, m);

        let body = Rect::from_min_max(area.min + vec2(m, 16.0), pos2(area.right() - m, footer.top()));
        let mut ui = ui.new_child(UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
        let ui = &mut ui;
        ui.set_width(body.width());

        let title = self.category.map_or("Downloads", Category::label);
        let narrow = body.width() < 560.0;
        super::header(ui, title, "", |ui| {
            if Btn::primary(if narrow { "" } else { "Add link" }).icon(Icon::Plus).show(ui).on_hover_text("Add a download").clicked() {
                self.home.set_url(self.home.url().to_string());
                self.go(Page::Home);
            }
            let width = (ui.available_width() - 150.0).clamp(110.0, 240.0);
            let search = w::input(ui, search_id(), &mut self.downloads.search, "Search", "Search downloads", width, Some(Icon::Search));
            if search.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                self.downloads.search.clear();
            }
        });
        ui.add_space(4.0);
        if body.height() > 400.0 && self.category.is_none() {
            graph(ui, &self.speed, self.totals.down, self.totals.up);
            ui.add_space(4.0);
        }

        let in_category = |j: &&Job| self.category.is_none_or(|c| Category::of(j) == c);
        let count = |f: Filter| self.jobs.iter().filter(in_category).filter(|j| f.accepts(j.state)).count();
        let tabs = Filter::ALL.map(|f| Tab {
            text: match f {
                Filter::Active => "Active",
                Filter::Downloaded => "Downloaded",
                Filter::Failed => "Failed",
                Filter::All => "All",
            },
            icon: Some(match f {
                Filter::Active => Icon::Bolt,
                Filter::Downloaded => Icon::Check,
                Filter::Failed => Icon::Alert,
                Filter::All => Icon::List,
            }),
            count: Some(count(f)),
        });
        let resumable = self.jobs.iter().any(|j| matches!(j.state, JobState::Paused));
        let pausable = self.jobs.iter().any(|j| JobState::ACTIVE.contains(&j.state));
        let on = Filter::ALL.iter().position(|f| *f == self.downloads.filter).unwrap_or(0);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), theme::CONTROL + 4.0), Layout::right_to_left(Align::Center), |ui| {
            let small = body.width() < 720.0;
            let pause = Btn::secondary(if small { "" } else { "Pause all" }).icon(Icon::Pause).enabled(pausable);
            if pause.show(ui).on_hover_text("Pause all").clicked() {
                self.backend.post("/api/jobs/pause-all", Value::Null, Reply::Say(String::new()));
            }
            let resume = Btn::secondary(if small { "" } else { "Resume all" }).icon(Icon::Play).enabled(resumable);
            if resume.show(ui).on_hover_text("Resume all").clicked() {
                self.backend.post("/api/jobs/resume-all", Value::Null, Reply::Say(String::new()));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if let Some(i) = w::segments(ui, "filter", &tabs, on, false) {
                    self.downloads.filter = Filter::ALL[i];
                }
            });
        });
        ui.add_space(2.0);

        let groups = grouped(&self.jobs, self.downloads.filter, self.category, &self.downloads.search);
        if groups.is_empty() {
            let (icon, title, text) = if !self.downloads.search.trim().is_empty() {
                (Icon::Search, "Nothing found", "No download matches your search.")
            } else {
                match self.downloads.filter {
                    Filter::Active => (Icon::Download, "Nothing is downloading", "Paste a link on the Home page to start."),
                    Filter::Downloaded => (Icon::Folder, "No finished downloads", "Files appear here when they are complete."),
                    Filter::Failed => (Icon::Check, "Nothing has failed", "Downloads that need attention appear here."),
                    Filter::All => (Icon::Download, "No downloads yet", "Paste a link on the Home page to start."),
                }
            };
            w::empty(ui, icon, title, text);
            return;
        }
        self.list(ui, &groups, p);
    }

    /// Only the visible cards are drawn, so long lists stay fast.
    fn list(&mut self, ui: &mut Ui, groups: &[(JobState, Vec<usize>)], p: Pal) {
        const HEAD: f32 = 30.0;
        const GAP: f32 = 8.0;
        const STEP: f32 = QUEUED + GAP;
        let width = ui.available_width();
        let mut action = None;
        let mut dropped = None;
        let queue = waiting(&self.jobs);
        let first = queue.first();
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let held = self.downloads.drag.as_ref().map(|d| (d.id.clone(), d.grab));
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // The scroll bar runs in the margin, beside the cards.
            let outer = ui.available_rect_before_wrap();
            let outer = Rect::from_min_max(outer.min, pos2(outer.right() + 10.0, outer.bottom()));
            let mut ui = ui.new_child(UiBuilder::new().max_rect(outer));
            let key = (self.downloads.filter as u8, self.category);
            ui.multiply_opacity(anim::enter(ui.ctx(), Id::unique("jobs-part"), key));
            ScrollArea::vertical().id_salt(("jobs", self.downloads.filter as u8)).auto_shrink([false, false]).show_viewport(&mut ui, |ui, view| {
                let origin = ui.max_rect().min;
                let mut y = 0.0;
                // Everything glides to a new place, but not after a change of what is listed.
                let place = Id::unique(("place", key, &self.downloads.search));
                let visible = |y: f32, h: f32| y + h >= view.top() && y <= view.bottom();
                let mut lifted = None;
                for (state, list) in groups {
                    if visible(y, HEAD) {
                        let y = anim::glide(ui.ctx(), place.with(state.as_str()), y, anim::SOFT);
                        let name = GROUPS.iter().find(|(s, _)| s == state).map_or("", |(_, n)| n);
                        let c = origin + vec2(2.0, y + HEAD / 2.0);
                        let used = w::text_at(ui, c, name, semibold(12.5), p.muted, width);
                        w::text_at(ui, c + vec2(used + 7.0, 0.0), &list.len().to_string(), regular(12.5), p.muted.gamma_multiply(0.8), 60.0);
                    }
                    y += HEAD;
                    // The held card follows the pointer, and the others make room.
                    let mut list = list.clone();
                    if *state == JobState::Queued
                        && let Some((id, grab)) = &held
                        && let Some(from) = list.iter().position(|i| self.jobs[*i].id == *id)
                        && let Some(pointer) = pointer
                    {
                        let top = (pointer.y - origin.y - grab).clamp(y, y + STEP * (list.len() - 1) as f32);
                        let i = list.remove(from);
                        list.insert(((top - y) / STEP).round() as usize, i);
                        lifted = Some((i, top));
                        let shown: Vec<&str> = list.iter().map(|i| self.jobs[*i].id.as_str()).collect();
                        dropped = Some(before(&queue, &shown, id));
                    }
                    for i in &list {
                        if lifted.is_some_and(|(l, _)| l == *i) {
                            y += STEP;
                            continue;
                        }
                        let job = &self.jobs[*i];
                        let error = (job.state == JobState::Failed).then(|| {
                            let open = self.downloads.open_error.as_deref() == Some(job.id.as_str());
                            let text = job.error.as_deref().unwrap_or("Unknown error").trim();
                            w::galley(ui, text, regular(12.5), p.bad, text_width(width), if open { 40 } else { 2 })
                        });
                        let h = card_height(job, error.as_ref().map(|g| g.size().y));
                        if visible(y, h) {
                            let id = place.with(&job.id);
                            let y = anim::glide(ui.ctx(), id, y, anim::SOFT);
                            let tall = anim::glide(ui.ctx(), id.with("height"), h, anim::SOFT);
                            let r = Rect::from_min_size(origin + vec2(0.0, y), vec2(width, tall));
                            let url = thumbs::url_for(&job.url);
                            let act = job_card(ui, r, job, &self.cfg, error, first == Some(&job.id), &p);
                            self.thumbs.paint(ui, &self.backend, url.as_deref(), thumb_rect(r), fmt::icon(job));
                            if let Some(a) = act {
                                action = Some((*i, a));
                            }
                        }
                        y += h + GAP;
                    }
                    y += 4.0;
                }
                if let Some((i, top)) = lifted {
                    let job = &self.jobs[i];
                    // Nearly at once, so that it glides to its place from here.
                    let top = anim::glide(ui.ctx(), place.with(&job.id), top, 400.0);
                    let r = Rect::from_min_size(origin + vec2(0.0, top), vec2(width, QUEUED));
                    ui.painter().add(theme::shadow(&p, 24, 8).as_shape(r, CARD_RADIUS));
                    job_card(ui, r, job, &self.cfg, None, true, &p);
                    let url = thumbs::url_for(&job.url);
                    self.thumbs.paint(ui, &self.backend, url.as_deref(), thumb_rect(r), fmt::icon(job));
                    ui.painter().rect_stroke(r, CARD_RADIUS, Stroke::new(1.5, p.accent), StrokeKind::Inside);
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    // At the edge of the list, it goes on.
                    let clip = ui.clip_rect();
                    let past = pointer.map_or(0.0, |m| (clip.top() + 40.0 - m.y).max(0.0) - (m.y - clip.bottom() + 40.0).max(0.0));
                    if past != 0.0 {
                        let dt = ui.input(|i| i.stable_dt).min(0.05);
                        ui.scroll_with_delta(vec2(0.0, past.clamp(-60.0, 60.0) * 12.0 * dt));
                        ui.ctx().request_repaint();
                    }
                }
                ui.allocate_rect(Rect::from_min_size(origin, vec2(width, y + 8.0)), Sense::hover());
            });
        });
        if let Some((id, _)) = held
            && !ui.ctx().is_being_dragged(card_id(&id))
        {
            self.downloads.drag = None;
            // Not with Escape, and not when it has started meanwhile.
            if ui.input(|i| i.pointer.any_released())
                && let Some(before) = dropped
            {
                self.move_job(&id, before.as_deref());
            }
        }
        if let Some((i, a)) = action {
            let job = self.jobs[i].clone();
            self.on_card(ui.ctx(), &job, a);
        }
    }

    fn move_job(&mut self, id: &str, before: Option<&str>) {
        let queue = waiting(&self.jobs);
        let at = queue.iter().position(|q| q == id);
        if at.is_none_or(|i| queue.get(i + 1).map(String::as_str) == before) {
            return;
        }
        reorder(&mut self.jobs, id, before);
        self.backend.post(&format!("/api/jobs/{id}/move"), json!({ "before": before }), Reply::Moved);
    }

    fn on_card(&mut self, ctx: &egui::Context, job: &Job, action: Act) {
        match action {
            Act::Lift(grab) => self.downloads.drag = Some(Drag { id: job.id.clone(), grab }),
            Act::Next => {
                let first = waiting(&self.jobs).into_iter().next();
                reorder(&mut self.jobs, &job.id, first.as_deref().filter(|f| *f != job.id));
                self.backend.post(&format!("/api/jobs/{}/move", job.id), json!({ "first": true }), Reply::Moved);
            }
            Act::Window => self.open_window(&job.id),
            Act::Pause => self.job_action(&job.id, "pause"),
            Act::Resume => self.job_action(&job.id, "resume"),
            Act::Folder => self.job_action(&job.id, "open-folder"),
            Act::CopyLink => {
                ctx.copy_text(job.url.clone());
                self.say("Link copied", String::new());
            }
            Act::CopyPath => {
                if let Some(path) = &job.output_path {
                    ctx.copy_text(path.to_string_lossy().into_owned());
                    self.say("Path copied", String::new());
                }
            }
            Act::CopyError => {
                ctx.copy_text(job.error.clone().unwrap_or_default());
                self.say("Error text copied", String::new());
            }
            Act::ToggleError => {
                let open = self.downloads.open_error.as_deref() == Some(job.id.as_str());
                self.downloads.open_error = (!open).then(|| job.id.clone());
            }
            Act::Remove if job.state.is_terminal() => self.remove(&job.id),
            Act::Remove => self.downloads.confirm = Some((job.id.clone(), fmt::name(job))),
        }
    }

    fn remove(&mut self, id: &str) {
        self.backend.call(Method::DELETE, &format!("/api/jobs/{id}"), Value::Null, Reply::Say(String::new()));
    }

    pub fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some((id, name)) = self.downloads.confirm.clone() else { return };
        let p = Pal::of(ctx);
        let modal = Modal::new(Id::unique("confirm")).frame(w::dialog_frame(&p)).backdrop_color(Color32::from_black_alpha(140)).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).min(380.0));
            ui.add_space(4.0);
            w::label(ui, "Remove this download?", semibold(16.0), p.text);
            w::label(ui, format!("“{}” is not finished yet. Its progress will be lost.", fmt::middle(&name, 80)), regular(13.0), p.muted);
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let remove = Btn::primary("Remove").icon(Icon::Trash).show(ui).clicked();
                let keep = Btn::secondary("Keep").show(ui).clicked();
                (remove, keep)
            })
            .inner
        });
        let (remove, keep) = modal.inner;
        if remove {
            self.remove(&id);
        }
        if remove || keep || modal.should_close() {
            self.downloads.confirm = None;
        }
    }

    fn footer(&self, ui: &Ui, r: Rect, m: f32) {
        let p = Pal::of(ui.ctx());
        ui.painter().rect_filled(r, 0, p.bg);
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, p.line));
        let r = r.shrink2(vec2(m, 0.0));
        let t = self.totals;
        let text = if t.running == 0 {
            let queued = self.jobs.iter().filter(|j| j.state == JobState::Queued).count();
            if queued > 0 { format!("{queued} waiting") } else { "Nothing is downloading".into() }
        } else {
            let up = if t.up > 0 { format!(" · ↑ {}", fmt::speed(t.up)) } else { String::new() };
            format!("{} downloading · ↓ {}{up}", t.running, fmt::speed(t.down))
        };
        let used = w::text_at(ui, r.left_center(), &text, regular(12.5), p.muted, r.width());
        if t.running > 0 && r.width() - used > 160.0 {
            let pct = w::galley(ui, &fmt::pct(t.progress), semibold(12.5), p.text, 50.0, 1);
            ui.painter().galley(pos2(r.right() - pct.size().x, r.center().y - pct.size().y / 2.0), pct, p.text);
            let right = r.right() - 46.0;
            let left = (r.left() + used + 20.0).max(right - 320.0);
            let done = anim::glide(ui.ctx(), Id::unique("total-progress"), t.progress / 100.0, 8.0);
            w::progress(ui, Rect::from_min_max(pos2(left, r.center().y - 2.5), pos2(right, r.center().y + 2.5)), done, p.accent);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    /// Picked up by the mouse, this far below its top.
    Lift(f32),
    Window,
    Next,
    Pause,
    Resume,
    Folder,
    CopyLink,
    CopyPath,
    CopyError,
    ToggleError,
    Remove,
}

const PAD: f32 = 12.0;
/// Height of a waiting download. All are equal, which makes them easy to sort.
const QUEUED: f32 = 82.0;

fn card_id(job: &str) -> Id {
    Id::unique(("job", job))
}

fn thumb_size(card_width: f32) -> egui::Vec2 {
    if card_width < 560.0 { vec2(52.0, 52.0) } else { vec2(104.0, 58.0) }
}

fn thumb_rect(card: Rect) -> Rect {
    Rect::from_min_size(card.min + vec2(PAD, PAD), thumb_size(card.width()))
}

fn text_width(card_width: f32) -> f32 {
    card_width - PAD - thumb_size(card_width).x - 14.0 - PAD
}

fn card_height(job: &Job, error: Option<f32>) -> f32 {
    match job.state {
        JobState::Running | JobState::Paused => 104.0,
        JobState::Queued => QUEUED,
        JobState::Done => if job.output_path.is_some() { 92.0 } else { 82.0 },
        JobState::Failed => (64.0 + error.unwrap_or(16.0) + PAD).max(82.0),
    }
}

fn job_card(ui: &Ui, r: Rect, job: &Job, cfg: &Config, error: Option<std::sync::Arc<egui::Galley>>, first: bool, p: &Pal) -> Option<Act> {
    let mut act = None;
    let id = card_id(&job.id);
    let name = fmt::name(job);
    let queued = job.state == JobState::Queued;
    // With clicks, a drag only begins once the mouse has moved.
    let card = ui.interact(r, id, if queued { Sense::click_and_drag() } else { Sense::click() });
    let unfinished = !job.state.is_terminal();
    if unfinished && card.double_clicked() {
        act = Some(Act::Window);
    }
    if card.drag_started_by(egui::PointerButton::Primary)
        && let Some(from) = ui.input(|i| i.pointer.press_origin())
    {
        act = Some(Act::Lift(from.y - r.top()));
    }
    card.widget_info(|| WidgetInfo::labeled(Role::Label, true, &name));
    let hot = ui.ctx().animate_bool(id, ui.rect_contains_pointer(r));
    let line = theme::mix(p.line, p.muted, 0.35 * hot);
    ui.painter().rect(r, CARD_RADIUS, p.bg, Stroke::new(1.0, line), StrokeKind::Inside);
    if queued {
        icons::paint(ui, Icon::Grip, pos2(r.left() + 6.5, thumb_rect(r).center().y), 13.0, p.muted.gamma_multiply(0.4 + 0.6 * hot));
        if card.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
    }

    let x = thumb_rect(r).right() + 14.0;
    let right = r.right() - PAD;

    // Buttons keep their places: remove is always the last one.
    let mut buttons: Vec<(Icon, &str, Act)> = Vec::new();
    let waits = job.retry_at.is_some_and(|at| at > mdm_core::now_millis());
    if queued && (!first || waits) {
        buttons.push((Icon::Next, "Download next", Act::Next));
    }
    if unfinished {
        buttons.push((Icon::Window, "Open in a window", Act::Window));
    }
    match job.state {
        JobState::Running | JobState::Queued => buttons.push((Icon::Pause, "Pause", Act::Pause)),
        JobState::Paused => buttons.push((Icon::Play, "Resume", Act::Resume)),
        JobState::Failed => {
            buttons.push((Icon::Retry, "Try again", Act::Resume));
            buttons.push((Icon::Copy, "Copy error text", Act::CopyError));
        }
        JobState::Done => {}
    }
    if job.state == JobState::Done {
        buttons.push((Icon::Folder, "Show in folder", Act::Folder));
    }
    if job.state != JobState::Failed {
        buttons.push(if job.output_path.is_some() && job.state == JobState::Done {
            (Icon::Copy, "Copy path", Act::CopyPath)
        } else {
            (Icon::Copy, "Copy link", Act::CopyLink)
        });
    }
    let remove = if job.state.is_terminal() { "Remove from list" } else { "Remove" };
    buttons.push((Icon::Trash, remove, Act::Remove));
    let mut bx = right + 5.0;
    for (icon, label, a) in buttons.iter().rev() {
        let b = Rect::from_min_size(pos2(bx - 30.0, r.top() + 7.0), vec2(30.0, 30.0));
        if w::icon_btn_at(ui, b, id.with(*label), *icon, label, *a == Act::Remove).clicked() {
            act = Some(*a);
        }
        bx -= 32.0;
    }

    let g = w::galley(ui, &name, semibold(14.0), p.text, bx - x - 6.0, 1);
    let cut = g.elided;
    let title = Rect::from_min_size(pos2(x, r.top() + PAD), g.size());
    ui.painter().galley(title.min, g, p.text);
    if cut {
        ui.interact(title, id.with("title"), Sense::hover()).on_hover_text(&name);
    }

    // What it is.
    let y = r.top() + PAD + 33.0;
    let mut mx = x;
    let gray = theme::mix(p.bg, p.muted, 0.16);
    let site = fmt::site(&job.url, job.kind);
    mx += w::text_at(ui, pos2(mx, y), &site, regular(12.5), p.muted, right - mx) + 8.0;
    let mut tags: Vec<(String, Color32, Color32)> = Vec::new();
    if let Some(f) = fmt::format(job, cfg) {
        tags.push((f, p.accent_text, p.tint(p.accent)));
    }
    if let Some(s) = fmt::size(job) {
        tags.push((s, p.text, gray));
    }
    tags.push((fmt::engine(job, cfg).into(), p.muted, gray));
    for (text, ink, fill) in tags {
        let need = w::galley(ui, &text, semibold(11.5), ink, 220.0, 1).size().x + 14.0;
        // A tag without room is left out instead of being cut.
        if mx + need <= right {
            mx += w::tag_at(ui, pos2(mx, y), &text, ink, fill) + 6.0;
        }
    }

    let y3 = r.top() + PAD + 56.0;
    match job.state {
        JobState::Running | JobState::Paused => {
            let running = job.state == JobState::Running;
            let color = if running { p.accent } else { p.muted };
            let pct = w::galley(ui, &fmt::pct(job.progress), semibold(12.5), p.text, 60.0, 1);
            ui.painter().galley(pos2(right - pct.size().x, y3 - pct.size().y / 2.0), pct, p.text);
            let done = anim::glide(ui.ctx(), id.with("progress"), job.progress / 100.0, 8.0);
            w::progress(ui, Rect::from_min_max(pos2(x, y3 - 3.0), pos2(right - 46.0, y3 + 3.0)), done, color);
            let y4 = y3 + 20.0;
            if !running {
                w::text_at(ui, pos2(x, y4), "Paused", semibold(12.5), p.warn, 200.0);
            } else {
                let down = job.speed_bps.unwrap_or(0);
                let up = job.upload_speed_bps.unwrap_or(0);
                let (what, ink) = match (down > 0, job.progress) {
                    (true, _) => (format!("↓ {}", fmt::speed(down)), p.text),
                    (false, v) if v >= 100.0 && up > 0 => ("Seeding".into(), p.ok),
                    (false, v) if v >= 100.0 => ("Finishing…".into(), p.muted),
                    (false, v) if v > 0.0 => ("Waiting for data…".into(), p.muted),
                    _ => ("Starting…".into(), p.muted),
                };
                let mut sx = x + w::text_at(ui, pos2(x, y4), &what, semibold(12.5), ink, right - x);
                let mut rest = Vec::new();
                if up > 0 {
                    rest.push(format!("↑ {}", fmt::speed(up)));
                }
                if let Some(eta) = job.eta_sec.filter(|e| *e > 0 && down > 0) {
                    rest.push(format!("{} left", fmt::duration(eta)));
                }
                for part in rest {
                    let text = format!("   ·   {part}");
                    sx += w::text_at(ui, pos2(sx, y4), &text, regular(12.5), p.muted, right - sx);
                }
            }
        }
        JobState::Queued => {
            let now = mdm_core::now_millis();
            let retry = job.retry_at.is_some_and(|at| at > now);
            let ink = if retry { p.warn } else { p.muted };
            w::text_at(ui, pos2(x, y3 + 2.0), &fmt::waiting(job, now), regular(12.5), ink, right - x);
            if retry {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1)); // counts down
                if let Some(error) = &job.error {
                    let area = Rect::from_min_max(pos2(x, y3 - 8.0), pos2(right, y3 + 12.0));
                    ui.interact(area, id.with("retry"), Sense::hover()).on_hover_text(error);
                }
            }
        }
        JobState::Done => {
            let when = w::galley(ui, &ago(job), regular(12.5), p.muted, 110.0, 1);
            let wx = right - when.size().x;
            let yc = y3 + 6.0;
            ui.painter().galley(pos2(wx, yc - when.size().y / 2.0), when, p.muted);
            if let Some(path) = &job.output_path {
                let full = path.to_string_lossy();
                let max = wx - x - 14.0;
                let g = w::galley(ui, &fmt::middle(&full, (max / 6.9) as usize), mono(12.0), p.muted, max, 1);
                let link = Rect::from_min_size(pos2(x, yc - g.size().y / 2.0), g.size());
                let resp = ui.interact(link, id.with("path"), Sense::click());
                resp.widget_info(|| WidgetInfo::labeled(Role::Link, true, &*full));
                let ink = if resp.hovered() || resp.has_focus() { p.accent_text } else { p.muted };
                ui.painter().galley_with_override_text_color(link.min, g, ink);
                ui.painter().hline(link.x_range(), link.bottom() + 0.5, Stroke::new(1.0, ink.gamma_multiply(0.5)));
                if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!("Show in folder\n{full}")).clicked() {
                    act = Some(Act::Folder);
                }
            }
        }
        JobState::Failed => {
            if let Some(g) = error {
                let area = Rect::from_min_size(pos2(x, r.top() + PAD + 50.0), vec2(right - x, g.size().y));
                let more = g.elided || g.rows.len() > 2;
                ui.painter().galley(area.min, g, p.bad);
                if more {
                    let resp = ui.interact(area, id.with("error"), Sense::click());
                    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Show the whole error"));
                    if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Click for the whole text").clicked() {
                        act = Some(Act::ToggleError);
                    }
                }
            }
        }
    }
    act
}

/// A "round" number at or above `max` for the top of the graph.
fn nice_top(max: f32) -> f32 {
    let max = max.max(128.0 * 1024.0) * 1.05;
    let unit = 1024f32.powi((max.ln() / 1024f32.ln()) as i32);
    let v = max / unit;
    let step = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1024.0];
    step.into_iter().find(|s| *s >= v).unwrap_or(1024.0) * unit
}

fn graph(ui: &mut Ui, speed: &Speed, down: i64, up: i64) {
    let p = Pal::of(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 132.0), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, "Speed of the last minute"));
    ui.painter().rect(r, CARD_RADIUS, p.bg, Stroke::new(1.0, p.line), StrokeKind::Inside);

    // Legend with the current values.
    let up_color = p.ok;
    let mut x = r.left() + 14.0;
    let y = r.top() + 20.0;
    for (icon, name, value, color) in [(Icon::Down, "Download", down, p.accent_text), (Icon::Up, "Upload", up, up_color)] {
        icons::paint(ui, icon, pos2(x + 7.0, y), 15.0, color);
        x += 20.0;
        if r.width() > 520.0 {
            x += w::text_at(ui, pos2(x, y), name, regular(12.5), p.muted, 120.0) + 7.0;
        }
        x += w::text_at(ui, pos2(x, y), &fmt::speed(value), bold(14.0), p.text, 120.0) + 20.0;
    }
    let peak = speed.down.iter().copied().fold(0.0, f32::max);
    let g = w::galley(ui, &format!("Peak {}", fmt::speed(peak as i64)), regular(12.0), p.muted, 160.0, 1);
    if x + g.size().x < r.right() - 14.0 {
        ui.painter().galley(pos2(r.right() - 14.0 - g.size().x, y - g.size().y / 2.0), g, p.muted);
    }

    // The scale has its own column, so no line runs through it.
    let top = nice_top(speed.down.iter().chain(&speed.up).copied().fold(0.0, f32::max));
    let plot = Rect::from_min_max(pos2(r.left() + 14.0, r.top() + 42.0), pos2(r.right() - 74.0, r.bottom() - 14.0));
    for (f, label) in [(1.0, fmt::speed(top as i64)), (0.5, fmt::speed((top / 2.0) as i64)), (0.0, "0".into())] {
        let y = egui::lerp(plot.bottom()..=plot.top(), f);
        ui.painter().hline(plot.x_range(), y, Stroke::new(1.0, p.line));
        w::text_at(ui, pos2(plot.right() + 8.0, y), &label, regular(11.5), p.muted, 60.0);
    }
    let points = |line: &std::collections::VecDeque<f32>| -> Vec<egui::Pos2> {
        line.iter()
            .enumerate()
            .map(|(i, v)| {
                let x = egui::remap(i as f32, 0.0..=(Speed::LEN - 1) as f32, plot.x_range());
                pos2(x, egui::lerp(plot.bottom()..=plot.top(), (v / top).clamp(0.0, 1.0)))
            })
            .collect()
    };
    let d = points(&speed.down);
    let mut mesh = egui::Mesh::default();
    for (i, pt) in d.iter().enumerate() {
        let strength = (plot.bottom() - pt.y) / plot.height();
        mesh.colored_vertex(*pt, p.accent.gamma_multiply(0.05 + 0.30 * strength));
        mesh.colored_vertex(pos2(pt.x, plot.bottom()), p.accent.gamma_multiply(0.02));
        if i > 0 {
            let k = i as u32 * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    ui.painter().add(mesh);
    ui.painter().add(Shape::line(points(&speed.up), Stroke::new(1.6, up_color)));
    ui.painter().add(Shape::line(d.clone(), Stroke::new(2.0, p.accent_text)));

    if let Some(m) = resp.hover_pos().filter(|m| plot.expand(4.0).contains(*m)) {
        let i = egui::remap_clamp(m.x, plot.x_range(), 0.0..=(Speed::LEN - 1) as f32).round() as usize;
        ui.painter().vline(d[i].x, plot.y_range(), Stroke::new(1.0, p.muted));
        ui.painter().circle(d[i], 3.5, p.accent, Stroke::new(1.5, p.bg));
        let when = match Speed::LEN - 1 - i {
            0 => "Now".to_string(),
            s => format!("{s} s ago"),
        };
        resp.on_hover_text_at_pointer(format!(
            "{when}\n↓ {}\n↑ {}",
            fmt::speed(speed.down[i] as i64),
            fmt::speed(speed.up[i] as i64)
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdm_core::JobKind;

    #[test]
    fn grouping_filter_and_search() {
        let mut jobs = Vec::new();
        for (i, s) in [JobState::Done, JobState::Queued, JobState::Queued, JobState::Running, JobState::Paused, JobState::Failed].into_iter().enumerate() {
            jobs.push(fmt::sample(&format!("https://e.com/f{i}.zip"), JobKind::Direct, s));
        }
        let g = grouped(&jobs, Filter::Active, None, "");
        assert_eq!(g, vec![(JobState::Running, vec![3]), (JobState::Queued, vec![1, 2]), (JobState::Paused, vec![4])]);
        jobs[1].position = 9;
        assert_eq!(grouped(&jobs, Filter::Active, None, "")[1], (JobState::Queued, vec![2, 1]), "by place, not by age");
        assert_eq!(grouped(&jobs, Filter::All, None, "F5"), vec![(JobState::Failed, vec![5])]);
        assert_eq!(grouped(&jobs, Filter::All, Some(Category::Audio), ""), vec![]);
        assert_eq!(grouped(&jobs, Filter::Downloaded, Some(Category::Compressed), ""), vec![(JobState::Done, vec![0])]);
    }

    #[test]
    fn dropping_between_others() {
        let queue: Vec<String> = ["a", "b", "c", "d", "e"].map(String::from).into();
        let to = |shown: &[&str], id| before(&queue, shown, id);
        assert_eq!(to(&["d", "a", "b", "c", "e"], "d").as_deref(), Some("a"));
        assert_eq!(to(&["b", "c", "d", "e", "a"], "a"), None, "to the end");
        // "b" and "d" are hidden by the search.
        assert_eq!(to(&["c", "a", "e"], "a").as_deref(), Some("e"));
        assert_eq!(to(&["a", "c", "b"], "b").as_deref(), Some("d"), "right behind the one above");
        assert_eq!(to(&["a"], "a"), None);

        let mut jobs: Vec<Job> = (0..4).map(|i| fmt::sample(&format!("https://e.com/{i}"), JobKind::Direct, JobState::Queued)).collect();
        for (i, j) in jobs.iter_mut().enumerate() {
            (j.id, j.position) = (i.to_string(), 10 - i as i64);
        }
        jobs[2].state = JobState::Paused;
        assert_eq!(waiting(&jobs), ["3", "1", "0"]);
        reorder(&mut jobs, "0", Some("1"));
        assert_eq!(waiting(&jobs), ["3", "0", "1"]);
        reorder(&mut jobs, "3", None);
        assert_eq!(waiting(&jobs), ["0", "1", "3"]);
        assert_eq!(jobs[2].position, 8);
    }

    #[test]
    fn graph_scale() {
        const MB: f32 = 1024.0 * 1024.0;
        assert_eq!(nice_top(0.0), 200.0 * 1024.0);
        assert_eq!(nice_top(4.0 * MB), 5.0 * MB);
        assert_eq!(nice_top(14.0 * MB), 20.0 * MB);
        for v in [1.0, 3e5, 1.04e6, 9e8, 5e9] {
            assert!(nice_top(v) >= v);
        }
    }
}
