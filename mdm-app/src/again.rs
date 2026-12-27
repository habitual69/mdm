//! Adding downloads, and the question that comes up when they are there already.

use std::path::Path;

use eframe::egui::{Align, Color32, Context, Id, Layout, Modal, Rect, Sense, Ui, pos2, vec2};
use mdm_core::{Job, JobState};
use serde_json::{Value, json};

use crate::app::{App, Page};
use crate::backend::Reply;
use crate::fmt;
use crate::icons::Icon;
use crate::pages::downloads::{self, Filter};
use crate::theme::{Pal, bold, regular, semibold};
use crate::widgets::{self as w, Btn};

pub enum State {
    One { request: Value, known: Box<Job> },
    /// Those of a playlist that were left out.
    Many { requests: Vec<Value>, total: usize },
}

enum Choice {
    Open,
    Folder,
    Show,
    Resume,
    Again,
    Close,
}

fn asking(mut request: Value) -> Value {
    request["check_duplicate"] = json!(true);
    request
}

impl App {
    pub fn add_job(&mut self, request: Value) {
        self.home.busy = true;
        self.backend.post("/api/jobs", asking(request.clone()), Reply::Added { request });
    }

    pub fn add_jobs(&mut self, requests: Vec<Value>) {
        let jobs: Vec<Value> = requests.iter().cloned().map(asking).collect();
        self.backend.post("/api/jobs/batch", json!({ "jobs": jobs }), Reply::Batch { requests });
    }

    pub fn on_added(&mut self, request: Value, v: &Value) {
        self.home.busy = false;
        match serde_json::from_value::<Job>(v["duplicate"].clone()) {
            Ok(known) => {
                self.playlist = None;
                self.again = Some(State::One { request, known: Box::new(known) });
            }
            Err(_) => self.show_new_downloads(),
        }
    }

    /// The ones of `requests` that the answer names as duplicates.
    pub fn ask_about(&mut self, requests: &[Value], v: &Value) -> usize {
        let numbers = v["duplicates"].as_array().into_iter().flatten().filter_map(Value::as_u64);
        let known: Vec<Value> = numbers.filter_map(|i| requests.get(i as usize).cloned()).collect();
        let n = known.len();
        if n > 0 {
            self.again = Some(State::Many { requests: known, total: requests.len() });
        }
        n
    }

    pub fn again_dialog(&mut self, ctx: &Context) {
        let Some(state) = &self.again else { return };
        let p = Pal::of(ctx);
        let modal = Modal::new(Id::unique("again")).frame(w::dialog_frame(&p)).backdrop_color(Color32::from_black_alpha(140)).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).min(440.0));
            match state {
                State::One { known, .. } => one(ui, &p, known),
                State::Many { requests, total } => many(ui, &p, requests.len(), *total),
            }
        });
        let left = modal.should_close().then_some(Choice::Close);
        let choice = modal.inner.or(left);
        let Some(choice) = choice else { return };
        let Some(state) = self.again.take() else { return };
        match (choice, state) {
            (Choice::Again, State::One { request, .. }) => {
                self.home.busy = true;
                self.backend.post("/api/jobs", request.clone(), Reply::Added { request });
            }
            (Choice::Again, State::Many { requests, .. }) => {
                self.backend.post("/api/jobs/batch", json!({ "jobs": requests }), Reply::Batch { requests });
            }
            (Choice::Open, State::One { known, .. }) => {
                if let Some(path) = &known.output_path {
                    self.open_file(path);
                }
            }
            (Choice::Folder, State::One { known, .. }) => self.job_action(&known.id, "open-folder"),
            (Choice::Resume, State::One { known, .. }) => {
                self.job_action(&known.id, "resume");
                self.show_unfinished();
            }
            (Choice::Show, _) => self.show_unfinished(),
            _ => {}
        }
    }

    fn show_unfinished(&mut self) {
        self.go(Page::Downloads);
        self.category = None;
        self.downloads.search.clear();
        self.downloads.filter = Filter::Active;
    }

    pub fn open_file(&mut self, path: &Path) {
        if let Err(e) = crate::system::open_file(path) {
            self.fail("The file did not open", e.to_string());
        }
    }
}

fn head(ui: &mut Ui, p: &Pal, title: &str) -> Option<Choice> {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    w::text_at(ui, r.left_center(), title, bold(17.0), p.text, r.width() - 40.0);
    let x = Rect::from_min_size(pos2(r.right() - 30.0, r.top()), vec2(30.0, 30.0));
    w::icon_btn_at(ui, x, Id::unique("again-close"), Icon::Close, "Close", false).clicked().then_some(Choice::Close)
}

fn one(ui: &mut Ui, p: &Pal, known: &Job) -> Option<Choice> {
    let finished = known.state == JobState::Done;
    let title = if finished { "You already have this file" } else { "This is already in your downloads" };
    let mut choice = head(ui, p, title);
    w::label(ui, fmt::middle(&fmt::name(known), 120), semibold(13.5), p.text);
    let about = match known.state {
        JobState::Running => format!("It is downloading: {}.", fmt::pct(known.progress)),
        JobState::Queued => "It waits in the queue.".into(),
        JobState::Paused => format!("It is paused at {}.", fmt::pct(known.progress)),
        _ => {
            let path = known.output_path.as_ref().unwrap_or(&known.output_dir).display().to_string();
            format!("Downloaded {} to {}", downloads::ago(known), fmt::middle(&path, 160))
        }
    };
    w::label(ui, about, regular(13.0), p.muted);
    ui.add_space(8.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let mut button = |btn: Btn, icon, c| {
            if btn.icon(icon).show(ui).clicked() {
                choice = Some(c);
            }
        };
        if finished {
            button(Btn::primary("Open"), Icon::External, Choice::Open);
            button(Btn::secondary("Show in folder"), Icon::Folder, Choice::Folder);
            button(Btn::secondary("Download again"), Icon::Download, Choice::Again);
        } else {
            if known.state == JobState::Paused {
                button(Btn::primary("Resume"), Icon::Play, Choice::Resume);
            }
            button(Btn::secondary("Show it"), Icon::List, Choice::Show);
        }
    });
    choice
}

fn many(ui: &mut Ui, p: &Pal, n: usize, total: usize) -> Option<Choice> {
    let title = if n == total { "You already have all of them".into() } else { format!("You already have {n} of {total}") };
    let mut choice = head(ui, p, &title);
    let text = if n == 1 { "mDm left it out. Do you want a second copy?" } else { "mDm left them out. Do you want second copies?" };
    w::label(ui, text, regular(13.0), p.muted);
    ui.add_space(8.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if Btn::primary(if n == 1 { "Leave it out" } else { "Leave them out" }).show(ui).clicked() {
            choice = Some(Choice::Close);
        }
        if Btn::secondary("Download again").icon(Icon::Download).show(ui).clicked() {
            choice = Some(Choice::Again);
        }
    });
    choice
}
