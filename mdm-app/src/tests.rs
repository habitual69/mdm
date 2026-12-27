//! The real window contents with made-up downloads, operated like a user would.
//! `MDM_SHOTS=<folder>` also writes a picture of every page.

use std::sync::mpsc;

use eframe::egui::{self, Context, Event, Id, Key, Modifiers, Role, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use mdm_core::{Config, Job, JobKind, JobState};
use mdm_server::WindowAction;
use reqwest::Method;
use serde_json::{Value, json};

use crate::app::{App, Page};
use crate::backend::{Backend, Msg, Outbox, Reply, TrayCmd};
use crate::fmt::{self, sample};
use crate::pages::{downloads::Filter, settings::Section};
use crate::theme;
use crate::update::{Install, Step};

fn jobs() -> Vec<Job> {
    const MB: i64 = 1024 * 1024;
    let job = |title: &str, url: &str, kind, state, f: &dyn Fn(&mut Job)| {
        let mut j = sample(url, kind, state);
        j.title = Some(title.into());
        f(&mut j);
        j
    };
    use JobKind as K;
    use JobState as S;
    vec![
        job("Big Buck Bunny — a rather long title that does not fit into the card of a small window at all", "https://www.youtube.com/watch?v=aqz-KE-bpKQ", K::Video, S::Running, &|j| {
            j.progress = 41.3;
            (j.downloaded_bytes, j.total_bytes) = (Some(302 * MB), Some(731 * MB));
            (j.speed_bps, j.eta_sec) = (Some(9 * MB), Some(48));
        }),
        job("ubuntu-24.04.3-desktop-amd64.iso", "magnet:?xt=urn:btih:abc", K::Magnet, S::Running, &|j| {
            j.progress = 17.9;
            (j.downloaded_bytes, j.total_bytes) = (Some(1060 * MB), Some(5920 * MB));
            (j.speed_bps, j.upload_speed_bps, j.eta_sec) = (Some(5 * MB + 400_000), Some(313 * 1024), Some(1012));
        }),
        job("Podcast 214: Rust in practice", "https://soundcloud.com/a/b", K::Audio, S::Queued, &|_| {}),
        job("Sintel - Open Movie", "https://www.youtube.com/watch?v=eRsGyueVLvQ", K::Video, S::Paused, &|j| {
            j.progress = 41.0;
            j.format = "bv*[height<=1080]+ba/b".into();
            (j.downloaded_bytes, j.total_bytes) = (Some(50 * MB), Some(122 * MB));
        }),
        job("annual-report-2025.pdf", "https://example.com/annual-report-2025.pdf", K::Direct, S::Done, &|j| {
            j.progress = 100.0;
            j.total_bytes = Some(4 * MB);
            j.output_path = Some("C:/Users/me/Downloads/mdm/Documents/annual-report-2025.pdf".into());
        }),
        job("A video that failed", "https://www.youtube.com/watch?v=dQw4w9WgXcQ", K::Video, S::Failed, &|j| {
            j.error = Some("yt-dlp exited with code 1: ERROR: [youtube] dQw4w9WgXcQ: Unable to download API page: HTTP Error 403: Forbidden (caused by <HTTPError 403: Forbidden>); please report this issue on https://github.com/yt-dlp/yt-dlp/issues, filling out the appropriate issue template. Confirm you are on the latest version".into());
        }),
    ]
}

/// One at a time, and without `.wgpu()` above, so that a renderer only exists for
/// a picture: the one in Windows (WARP) crashes when several start at once.
fn picture<S>(h: &mut Harness<'_, S>) -> image::RgbaImage {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    h.render().unwrap()
}

fn harness(size: Vec2) -> Harness<'static, App> {
    harness_of(size, App::ui)
}

/// Only the window of the first download, as it is outside the main window.
fn window_of_first(size: Vec2) -> Harness<'static, App> {
    harness_of(size, |app, ui| {
        app.apply_look(ui.ctx());
        let Some(mut win) = app.windows.wins.pop() else { return };
        let job = app.jobs.iter().find(|j| j.id == win.id).unwrap().clone();
        app.job_window(ui, &mut win, &job);
        app.windows.wins.push(win);
    })
}

fn harness_of(size: Vec2, draw: impl Fn(&mut App, &mut egui::Ui) + 'static) -> Harness<'static, App> {
    let (tx, inbox) = mpsc::channel();
    let ctx = Context::default();
    let mut app = App::new(Backend::offline(Outbox::new(tx, ctx)), inbox, Config::default());
    app.jobs = jobs();
    app.totals = crate::app::totals(&app.jobs);
    for i in 0..60 {
        let t = i as f32 / 7.0;
        app.speed.push(((10.0 + 4.0 * t.sin()) * 1e6) as i64, 320_000);
    }
    let mut h = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(1.0)
        .with_max_steps(12)
        .build_ui_state(
            move |ui, app: &mut App| {
                // Fonts and image loaders are there from the second frame on.
                let ready = Id::unique("test-ready");
                if ui.data(|d| d.get_temp::<bool>(ready)).is_some() {
                    draw(app, ui);
                } else {
                    theme::install(ui.ctx());
                    ui.data_mut(|d| d.insert_temp(ready, true));
                }
            },
            app,
        );
    h.run_steps(8);
    h
}

fn wide() -> Harness<'static, App> {
    harness(theme::WINDOW_SIZE)
}

fn sent(h: &Harness<App>) -> Vec<(Method, String, Value)> {
    h.state().backend.sent.borrow().clone()
}

fn send(h: &mut Harness<App>, msg: Msg) {
    let ctx = h.ctx.clone();
    h.state_mut().on_msg(&ctx, msg);
    h.run_steps(6);
}

fn click(h: &mut Harness<App>, name: &str) {
    control(h, name).click();
    h.run_steps(6);
}

/// The first thing with this name that is not just text.
fn control<'a>(h: &'a Harness<App>, name: &'a str) -> egui_kittest::Node<'a> {
    let mut found = h.query_all_by_label(name).filter(|n| n.accesskit_node().role() != Role::Label);
    found.next().unwrap_or_else(|| panic!("no control {name:?}"))
}

fn added() -> Reply {
    Reply::Added { request: json!({ "url": "https://e.com/a" }) }
}

fn playlist_answer() -> Value {
    let entries: Vec<Value> = (1..=12)
        .map(|i| json!({ "index": i, "id": "x", "title": format!("Episode {i} of a series"), "url": format!("https://youtu.be/{i:011}"), "duration_string": format!("12:{i:02}"), "uploader": "Some Channel" }))
        .collect();
    json!({ "is_playlist": true, "title": "A series about programming", "uploader": "Some Channel", "count": 12,
            "single_video_url": "https://youtu.be/00000000001", "single_video_title": "Episode 1", "entries": entries })
}

#[test]
fn a_link_becomes_a_download() {
    let mut h = wide();
    h.input_mut().events.push(Event::Paste("https://www.youtube.com/watch?v=dQw4w9WgXcQ".into()));
    h.run_steps(8);
    assert_eq!(h.state().home.url(), "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    click(&mut h, "Audio only");
    click(&mut h, "Download audio");
    let (method, path, body) = sent(&h).pop().unwrap();
    assert_eq!((method, path.as_str()), (Method::POST, "/api/jobs"));
    assert_eq!(body, json!({ "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "kind": "audio", "format": "mp3", "check_duplicate": true }));
    // A second click while it is being added does nothing.
    let n = sent(&h).len();
    h.state_mut().submit();
    assert_eq!(sent(&h).len(), n);
    send(&mut h, Msg::Api(added(), Ok(Value::Null)));
    assert_eq!(h.state().page, Page::Downloads);
    assert_eq!(h.state().home.url(), "");
}

#[test]
fn a_refused_link_stays_and_says_why() {
    let mut h = wide();
    h.state_mut().home.set_url("nonsense".into());
    h.state_mut().submit();
    send(&mut h, Msg::Api(added(), Err("not a valid link".into())));
    assert_eq!(h.state().home.url(), "nonsense");
    assert!(!h.state().home.busy);
    assert_eq!(h.state().toasts[0].text, "not a valid link");
}

#[test]
fn buttons_of_a_download() {
    let mut h = wide();
    click(&mut h, "Downloads");
    let ids: Vec<String> = h.state().jobs.iter().map(|j| j.id.clone()).collect();
    h.state_mut().downloads.search = "sintel".into();
    h.run_steps(4);
    click(&mut h, "Resume");
    assert_eq!(sent(&h).last().unwrap().1, format!("/api/jobs/{}/resume", ids[3]));
    click(&mut h, "Pause all");
    assert_eq!(sent(&h).last().unwrap().1, "/api/jobs/pause-all");

    h.state_mut().downloads.search.clear();
    // Finished ones leave the list at once, unfinished ones ask first.
    h.state_mut().downloads.filter = Filter::Downloaded;
    h.run_steps(4);
    click(&mut h, "Remove from list");
    assert_eq!(sent(&h).last().unwrap().0, Method::DELETE);
    h.state_mut().downloads.filter = Filter::Active;
    h.state_mut().downloads.search = "sintel".into();
    h.run_steps(4);
    let n = sent(&h).len();
    click(&mut h, "Remove");
    assert_eq!(sent(&h).len(), n, "not without asking");
    click(&mut h, "Keep");
    assert!(h.state().downloads.confirm.is_none());
    assert_eq!(sent(&h).len(), n);
}

#[test]
fn finishing_and_failing_are_announced_once() {
    let mut h = wide();
    h.state_mut().cfg.notification_sound = false;
    let mut job = h.state().jobs[0].clone();
    job.state = JobState::Done;
    send(&mut h, Msg::Job(Box::new(job.clone())));
    send(&mut h, Msg::Job(Box::new(job.clone())));
    assert_eq!(h.state().toasts.len(), 1);
    click(&mut h, "Show in folder");
    assert_eq!(sent(&h).last().unwrap().1, format!("/api/jobs/{}/open-folder", job.id));
    h.run_steps(40);
    assert!(h.state().toasts.is_empty());
    let id = h.state().jobs[1].id.clone();
    send(&mut h, Msg::Removed(id.clone()));
    assert!(h.state().jobs.iter().all(|j| j.id != id));
}

#[test]
fn choosing_from_a_playlist() {
    let mut h = wide();
    h.state_mut().home.set_url("https://www.youtube.com/watch?v=abc&list=PL1".into());
    h.run_steps(6);
    click(&mut h, "Choose videos…");
    let seq = h.state().playlist_seq;
    send(&mut h, Msg::Api(Reply::Playlist { seq: seq - 1 }, Err("an old answer".into())));
    send(&mut h, Msg::Api(Reply::Playlist { seq }, Ok(playlist_answer())));
    control(&h, "Episode 2 of a series").click();
    h.run_steps(6);
    click(&mut h, "Download 11");
    let (_, path, body) = sent(&h).pop().unwrap();
    assert_eq!(path, "/api/jobs/batch");
    assert_eq!(body["jobs"].as_array().unwrap().len(), 11);
    let requests: Vec<Value> = (0..11).map(|i| json!({ "url": format!("u{i}") })).collect();
    send(&mut h, Msg::Api(Reply::Batch { requests }, Ok(json!({ "added": 9, "duplicates": [1, 4], "errors": [] }))));
    assert!(h.state().playlist.is_none());
    assert_eq!(h.state().page, Page::Downloads);
    // Two were there already: the user decides.
    click(&mut h, "Download again");
    let (_, path, body) = sent(&h).pop().unwrap();
    assert_eq!((path.as_str(), body), ("/api/jobs/batch", json!({ "jobs": [{ "url": "u1" }, { "url": "u4" }] })));
    assert!(h.state().again.is_none());

    // Escape closes it, and a link that is no playlist is added directly.
    h.state_mut().home.set_url("https://www.youtube.com/watch?v=abc&list=PL1".into());
    h.state_mut().open_playlist();
    h.run_steps(4);
    h.key_press(Key::Escape);
    h.run_steps(4);
    assert!(h.state().playlist.is_none());
    h.state_mut().open_playlist();
    let seq = h.state().playlist_seq;
    send(&mut h, Msg::Api(Reply::Playlist { seq }, Ok(json!({ "is_playlist": false }))));
    assert!(h.state().playlist.is_none());
    assert_eq!(sent(&h).last().unwrap().1, "/api/jobs");
}

#[test]
fn settings_are_previewed_saved_and_discarded() {
    let mut h = wide();
    click(&mut h, "Settings");
    click(&mut h, "Appearance");
    let dark = h.ctx.theme();
    click(&mut h, "Light");
    assert_ne!(h.ctx.theme(), dark, "preview");
    click(&mut h, "Home");
    assert_eq!(h.ctx.theme(), dark, "unsaved, so only shown in the settings");
    click(&mut h, "Settings");
    assert_ne!(h.ctx.theme(), dark);
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    h.run_steps(4);
    let (method, path, body) = sent(&h).pop().unwrap();
    assert_eq!((method, path.as_str(), &body["theme"]), (Method::PUT, "/api/config", &json!("light")));
    let saved = serde_json::to_value(Config { theme: "light".into(), ..Config::default() }).unwrap();
    send(&mut h, Msg::Api(Reply::Saved, Ok(saved)));
    let s = h.state();
    assert!(!s.settings.dirty(&s.cfg));
    click(&mut h, "Violet Purple");
    click(&mut h, "Discard");
    assert_eq!(h.state().settings.draft.cfg.accent_color, "#e8934a");
}

#[test]
fn numbers_can_be_typed_and_stepped() {
    let mut h = wide();
    h.state_mut().settings.section = Section::General;
    click(&mut h, "Settings");
    let before = h.state().settings.draft.cfg.max_concurrent;
    click(&mut h, "More: Downloads at the same time");
    assert_eq!(h.state().settings.draft.cfg.max_concurrent, before + 1);
    let field = control(&h, "Downloads at the same time");
    field.focus();
    h.run_steps(3);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(2);
    control(&h, "Downloads at the same time").type_text("99");
    h.run_steps(3);
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().settings.draft.cfg.max_concurrent, 16, "limited to what the server takes");
}

#[test]
fn tray_and_window_actions() {
    let mut h = wide();
    send(&mut h, Msg::Tray(TrayCmd::Toggle));
    assert!(!h.state().visible);
    send(&mut h, Msg::Window(WindowAction::Show));
    assert!(h.state().visible);
    send(&mut h, Msg::Window(WindowAction::ToggleFloating));
    assert!(h.state().widget_open);
    send(&mut h, Msg::Window(WindowAction::SetAutostart { enabled: true }));
    assert_eq!(h.state().autostart, Some(true));
    send(&mut h, Msg::Tray(TrayCmd::Quit));
    assert!(h.state().quit);
}

#[test]
fn the_sidebar_closes_opens_and_is_remembered() {
    let file = std::env::temp_dir().join(format!("mdm-sidebar-{}", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let mut h = wide();
    h.state_mut().remember_sidebar_in(file.clone());
    let page_left = |h: &Harness<App>| control(h, "Home").rect().right();
    let open = page_left(&h);
    control(&h, "Close sidebar").click();
    h.run_steps(2);
    let moving = page_left(&h);
    assert!(moving < open && moving > 60.0, "on its way: {moving}");
    h.run_steps(40);
    assert!(page_left(&h) < 70.0, "{}", page_left(&h));
    assert!(file.exists());
    // The entries still work with icons only.
    click(&mut h, "About");
    assert_eq!(h.state().page, Page::About);
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
    h.run_steps(40);
    assert_eq!(page_left(&h), open);
    assert!(!file.exists());
}

#[test]
fn in_a_small_window_the_sidebar_lies_over_the_page() {
    let mut h = harness(vec2(480.0, 560.0));
    click(&mut h, "Open sidebar");
    assert!(h.state().drawer && !h.state().collapsed);
    click(&mut h, "Settings");
    assert_eq!(h.state().page, Page::Settings);
    assert!(!h.state().drawer, "closes after a choice");
    click(&mut h, "Open sidebar");
    h.key_press(Key::Escape);
    h.run_steps(4);
    assert!(!h.state().drawer);
}

fn show(h: &mut Harness<App>, scene: &str) {
    let app = h.state_mut();
    let (name, arg) = scene.split_once(':').unwrap_or((scene, ""));
    match name {
        "home" => {}
        "sidebar" => app.toggle_sidebar(),
        "link" => app.home.set_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ".into()),
        "torrent" => {
            app.home.set_url("C:/Downloads/sintel.torrent".into());
            h.run_steps(3);
            let files: Vec<Value> = ["Sintel/Sintel.mp4", "Sintel/Sintel.en.srt", "Sintel/poster.jpg", "Sintel/readme.txt"]
                .iter()
                .zip([129_302_391u64, 1514, 46_115, 900])
                .map(|(n, s)| json!({ "name": n, "size": s }))
                .collect();
            let reply = Reply::Torrent { path: "C:/Downloads/sintel.torrent".into() };
            send(h, Msg::Api(reply, Ok(json!({ "name": "Sintel", "files": files }))));
        }
        "downloads" => {
            app.go(Page::Downloads);
            app.downloads.filter = if arg == "all" { Filter::All } else { Filter::Active };
            if arg == "failed" {
                app.downloads.filter = Filter::Failed;
            }
            if arg == "empty" {
                app.jobs.clear();
            }
            if arg == "toast" {
                app.cfg.notification_sound = false;
                app.toast(true, "Download complete", "annual-report-2025.pdf".into(), Some(crate::app::ToastAction::OpenFolder("x".into())), 60.0);
            }
        }
        "settings" => {
            app.settings.section = match arg {
                "general" => Section::General,
                "network" => Section::Network,
                "aria2" => Section::Aria2,
                "media" => Section::Media,
                "look" => Section::Appearance,
                "browser" => Section::Extension,
                _ => Section::All,
            };
            app.go(Page::Settings);
            let browsers = json!([{ "id": "chrome", "name": "Google Chrome", "installed": true }, { "id": "firefox", "name": "Mozilla Firefox", "installed": true }, { "id": "x", "name": "Not there", "installed": false }]);
            send(h, Msg::Api(Reply::Extension, Ok(json!({ "folder_path": "C:\\Users\\me\\AppData\\Local\\Programs\\mDm Media Download Manager\\extension", "manifest_exists": true, "version": "0.1.0", "browsers": browsers }))));
            send(h, Msg::Api(Reply::Engines, Ok(json!([{ "name": "aria2c", "action": "already_ok", "version": "1.37.0" }, { "name": "yt-dlp", "action": "already_ok", "version": "2026.12.10" }, { "name": "ffmpeg", "action": "failed", "error": "not found" }]))));
            if arg == "network" {
                h.state_mut().settings.draft.cfg.seed_minutes = 7;
            }
        }
        "about" => app.go(Page::About),
        "playlist" => {
            app.home.set_url("https://www.youtube.com/playlist?list=PL1".into());
            app.open_playlist();
            let seq = app.playlist_seq;
            if arg != "loading" {
                send(h, Msg::Api(Reply::Playlist { seq }, Ok(playlist_answer())));
            }
        }
        "queue" => {
            let one = app.jobs[2].clone();
            for i in 1..5 {
                let mut j = one.clone();
                (j.id, j.position, j.title) = (format!("q{i}"), i, Some(format!("Podcast {}: Rust in practice", 214 + i)));
                app.jobs.insert(0, j);
            }
            app.go(Page::Downloads);
            app.downloads.search = "podcast".into();
        }
        "again" => {
            let known = match arg {
                "file" => &app.jobs[4],
                _ => &app.jobs[3],
            };
            app.on_added(json!({ "url": known.url }), &json!({ "error": "x", "duplicate": known }));
            if arg == "many" {
                app.ask_about(&[json!({}), json!({}), json!({})], &json!({ "duplicates": [0, 2] }));
            }
        }
        "update" => {
            let notes = "The first release with updates.\n\n## New\n\n- **Queue order:** drag a waiting download to another place, or choose *Download next*.\n- **Duplicates:** mDm tells you when you already have a file.\n\n## Fixes\n\n- See the [full list](https://e.com).";
            app.on_update_info(arg == "open", Ok(json!({ "available": true, "version": "9.9.9", "current": "0.1.0", "notes": notes, "page": "https://e.com" })));
            match arg {
                "toast" => app.go(Page::About),
                "loading" => {
                    app.update.open = true;
                    app.update.step = Step::Loading { done: 31 << 20, total: 97 << 20, task: None };
                }
                _ => app.update.install = Install::Setup("C:/mdm".into()),
            }
        }
        "confirm" => {
            app.go(Page::Downloads);
            app.downloads.confirm = Some((String::new(), "Sintel - Open Movie".into()));
        }
        _ => panic!("{scene}"),
    }
    // Until all movement has ended.
    h.run_steps(40);
}

const SCENES: [&str; 26] = [
    "home", "sidebar", "link", "torrent", "downloads:active", "downloads:all", "downloads:failed", "downloads:empty", "downloads:toast",
    "settings:general", "settings:network", "settings:aria2", "settings:media", "settings:look", "settings:browser",
    "about", "playlist:open", "playlist:loading", "confirm", "queue",
    "again:file", "again:paused", "again:many", "update:open", "update:loading", "update:toast",
];

/// Every page draws in every size and theme without a complaint from egui
/// (such as two controls with one id), and nothing reaches over the edge.
#[test]
fn every_page_in_every_size() {
    let shots = std::env::var_os("MDM_SHOTS").map(std::path::PathBuf::from);
    for (look, size, light) in [("dark", theme::WINDOW_SIZE, false), ("light", theme::WINDOW_SIZE, true), ("small", vec2(480.0, 560.0), false)] {
        for scene in SCENES {
            let mut h = harness(size);
            if light {
                h.state_mut().cfg.theme = "light".into();
                h.state_mut().settings.draft.cfg.theme = "light".into();
            }
            show(&mut h, scene);
            for node in h.query_all_by(|_| true) {
                if node.accesskit_node().raw_bounds().is_none() {
                    continue;
                }
                let r = node.rect();
                if node.accesskit_node().label().is_some() && r.min.y < size.y && r.min.y >= 0.0 {
                    assert!(r.max.x <= size.x + 1.0 && r.min.x >= -1.0, "{look} {scene}: {:?} at {r:?}", node.accesskit_node().label());
                }
            }
            if let Some(dir) = &shots {
                std::fs::create_dir_all(dir).unwrap();
                let name = format!("{look}-{}.png", scene.replace(':', "-"));
                picture(&mut h).save(dir.join(name)).unwrap();
            }
        }
    }
}

fn parts() -> mdm_core::Parts {
    const MB: u64 = 1 << 20;
    let active = [(96, 700), (240, 130), (431, 1024), (610, 402)];
    let active = active.map(|(start, kb)| mdm_core::Part { start: start * MB, length: MB, loaded: kb << 10 });
    let full = |i: usize| [0..32, 60..79, 120..142, 180..201].iter().any(|r| r.contains(&i));
    mdm_core::Parts {
        file: "Big Buck Bunny [aqz-KE-bpKQ].f313.webm".into(),
        total: 731 * MB,
        stripes: (0..240).map(|i| if full(i) { 100 } else { 0 }).collect(),
        active: active.into(),
    }
}

#[test]
fn the_window_of_a_download() {
    let shots = std::env::var_os("MDM_SHOTS").map(std::path::PathBuf::from);
    for (scene, tall) in [
        ("status", 470.0), ("details", 672.0), ("nothing-known", 672.0), ("limit", 470.0), ("after", 470.0),
        ("remove", 470.0), ("done", 236.0), ("failed", 470.0), ("light", 672.0),
    ] {
        let mut h = window_of_first(vec2(560.0, tall));
        let app = h.state_mut();
        if scene == "light" {
            app.cfg.theme = "light".into();
        }
        let id = app.jobs[0].id.clone();
        app.open_window(&id);
        let ctx = h.ctx.clone();
        for i in 0..60 {
            let app = h.state_mut();
            app.jobs[0].speed_bps = Some((9e6 + 2e6 * (i as f64 / 5.0).sin()) as i64);
            app.tick_windows(&ctx, true);
        }
        h.run_steps(4);
        assert_eq!(sent(&h)[0].1, format!("/api/jobs/{id}/parts"));
        if scene != "nothing-known" {
            send(&mut h, Msg::Api(Reply::Parts { id: id.clone() }, Ok(serde_json::to_value(parts()).unwrap())));
        }
        match scene {
            "details" | "light" | "nothing-known" => click(&mut h, "Show details"),
            "limit" => {
                click(&mut h, "Speed limit");
                click(&mut h, "Limit this download");
                click(&mut h, "512 KB/s");
                click(&mut h, "Apply");
                let (_, path, body) = sent(&h).pop().unwrap();
                assert_eq!((path, body), (format!("/api/jobs/{id}/limit"), json!({ "speed": 512 * 1024 })));
            }
            "after" => {
                click(&mut h, "When finished");
                click(&mut h, "Show it in its folder");
                assert!(h.state().windows.wins[0].after.open_folder);
                click(&mut h, "Open this window for new downloads");
                let (method, path, body) = sent(&h).pop().unwrap();
                assert_eq!((method, path.as_str(), body), (Method::PUT, "/api/config", json!({ "progress_window": false })));
            }
            "remove" => {
                click(&mut h, "Cancel");
                assert_ne!(sent(&h).last().unwrap().0, Method::DELETE, "not without asking");
            }
            "done" => {
                let job = &mut h.state_mut().jobs[0];
                (job.state, job.progress) = (JobState::Done, 100.0);
                job.output_path = Some("C:/Users/me/Downloads/mdm/Videos/Big Buck Bunny [aqz-KE-bpKQ].mkv".into());
            }
            "failed" => {
                let job = &mut h.state_mut().jobs[0];
                (job.state, job.error) = (JobState::Failed, Some("yt-dlp exited with code 1: ERROR: [youtube] aqz-KE-bpKQ: Unable to download API page: HTTP Error 403: Forbidden (caused by <HTTPError 403: Forbidden>); please report this issue".into()));
            }
            _ => {}
        }
        h.run_steps(20);
        for node in h.query_all_by(|_| true) {
            if node.accesskit_node().raw_bounds().is_some() && node.accesskit_node().label().is_some() {
                let r = node.rect();
                assert!(r.max.x <= 561.0 && r.max.y <= tall + 1.0, "{scene}: {:?} at {r:?}", node.accesskit_node().label());
            }
        }
        if let Some(dir) = &shots {
            std::fs::create_dir_all(dir).unwrap();
            picture(&mut h).save(dir.join(format!("window-{scene}.png"))).unwrap();
        }
        if scene == "remove" {
            click(&mut h, "Remove");
            assert_eq!(sent(&h).pop().unwrap().0, Method::DELETE);
        }
        if scene == "status" {
            click(&mut h, "Pause");
            assert_eq!(sent(&h).pop().unwrap().1, format!("/api/jobs/{id}/pause"));
            click(&mut h, "Hide in tray");
            assert!(!h.state().windows.wins[0].shown);
            // Back again from the tray, with everything that was chosen.
            h.state_mut().windows.wins[0].after.open_folder = true;
            send(&mut h, Msg::Tray(TrayCmd::Job(id.clone())));
            let win = &h.state().windows.wins[0];
            assert!(win.shown && win.after.open_folder);
        }
    }
}

/// A new download as the queue reports it, first waiting and then running.
fn arrives(h: &mut Harness<App>, name: &str) -> Job {
    let mut job = sample(&format!("https://e.com/{name}"), JobKind::Direct, JobState::Queued);
    let ctx = h.ctx.clone();
    h.state_mut().on_msg(&ctx, Msg::Job(Box::new(job.clone())));
    job.state = JobState::Running;
    job
}

fn after_a_moment(h: &mut Harness<App>) {
    std::thread::sleep(std::time::Duration::from_millis(420));
    let ctx = h.ctx.clone();
    h.state_mut().tick(&ctx);
}

#[test]
fn single_downloads_get_a_window_and_playlists_do_not() {
    let mut h = wide();
    let ctx = h.ctx.clone();
    let job = arrives(&mut h, "one.zip");
    after_a_moment(&mut h);
    assert!(h.state().windows.wins.is_empty(), "it only waits");
    send(&mut h, Msg::Job(Box::new(job.clone())));
    h.state_mut().tick(&ctx);
    assert_eq!(h.state().windows.wins[0].id, job.id);
    // In the tray, it does not come back by itself.
    h.state_mut().windows.wins[0].shown = false;
    send(&mut h, Msg::Job(Box::new(job.clone())));
    h.state_mut().tick(&ctx);
    assert!(!h.state().windows.wins[0].shown);
    let done = Job { state: JobState::Done, ..job };
    h.state_mut().cfg.notification_sound = false;
    send(&mut h, Msg::Job(Box::new(done)));
    assert!(h.state().windows.wins.is_empty());

    let many: Vec<Job> = (0..6).map(|i| arrives(&mut h, &format!("{i}.mp3"))).collect();
    after_a_moment(&mut h);
    for job in many {
        send(&mut h, Msg::Job(Box::new(job)));
    }
    h.state_mut().tick(&ctx);
    assert!(h.state().windows.wins.is_empty());

    h.state_mut().cfg.progress_window = false;
    let job = arrives(&mut h, "two.zip");
    after_a_moment(&mut h);
    send(&mut h, Msg::Job(Box::new(job.clone())));
    h.state_mut().tick(&ctx);
    assert!(h.state().windows.wins.is_empty());
    // From the list, always.
    h.state_mut().downloads.search = "two.zip".into();
    click(&mut h, "Downloads");
    click(&mut h, "Open in a window");
    assert_eq!(h.state().windows.wins[0].id, job.id);
}

#[test]
fn what_happens_when_it_is_finished() {
    let mut h = wide();
    let ctx = h.ctx.clone();
    let app = h.state_mut();
    app.cfg.notification_sound = false;
    app.jobs.retain(|j| j.state == JobState::Running);
    let jobs = app.jobs.clone();
    app.open_window(&jobs[0].id);
    app.windows.wins[0].after = crate::job_window::After { open_folder: true, turn_off: true, ..Default::default() };
    let end = |h: &mut Harness<App>, job: &Job, state| {
        h.state_mut().on_msg(&ctx, Msg::Job(Box::new(Job { state, ..job.clone() })));
        h.state_mut().tick(&ctx);
        h.run_steps(3);
    };
    end(&mut h, &jobs[0], JobState::Done);
    assert!(sent(&h).iter().any(|(_, path, _)| *path == format!("/api/jobs/{}/open-folder", jobs[0].id)));
    let asked = |h: &Harness<App>| h.state().toasts.iter().any(|t| t.title.contains("turns off"));
    assert!(!asked(&h), "another one is running");
    end(&mut h, &jobs[1], JobState::Failed);
    assert!(asked(&h) && !h.state().turn_off);
    click(&mut h, "Keep it on");
    h.state_mut().tick(&ctx);
    assert!(!h.state().turn_off && !h.state().quit);

    // Closing needs no countdown.
    h.state_mut().jobs = vec![jobs[0].clone()];
    h.state_mut().open_window(&jobs[0].id);
    h.state_mut().windows.wins[0].after.quit = true;
    end(&mut h, &jobs[0], JobState::Done);
    assert!(h.state().quit && !h.state().turn_off);
}

#[test]
fn waiting_downloads_are_dragged_and_put_first() {
    let mut h = wide();
    show(&mut h, "queue");
    let order = |h: &Harness<App>| {
        let mut jobs: Vec<&Job> = h.state().jobs.iter().filter(|j| j.state == JobState::Queued).collect();
        jobs.sort_by_key(|j| j.position);
        jobs.iter().map(|j| fmt::name(j)[8..11].to_string()).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(order(&h), "214 215 216 217 218");
    let card = |h: &Harness<App>, n: u32| h.query_all_by_label(&format!("Podcast {n}: Rust in practice")).next().unwrap().rect();
    // The third one goes above the first.
    let (from, to) = (card(&h, 216).center(), card(&h, 214).center() - vec2(0.0, 30.0));
    h.drag_at(from);
    h.run_steps(2);
    h.hover_at(from - vec2(0.0, 60.0));
    h.run_steps(2);
    if let Some(dir) = std::env::var_os("MDM_SHOTS").map(std::path::PathBuf::from) {
        picture(&mut h).save(dir.join("dragging.png")).unwrap();
    }
    h.hover_at(to);
    h.run_steps(2);
    let n = sent(&h).len();
    h.drop_at(to);
    h.run_steps(30);
    assert_eq!(order(&h), "216 214 215 217 218");
    let id = |h: &Harness<App>, n: u32| h.state().jobs.iter().find(|j| fmt::name(j).contains(&n.to_string())).unwrap().id.clone();
    let (_, path, body) = sent(&h).pop().unwrap();
    assert_eq!((path, body), (format!("/api/jobs/{}/move", id(&h, 216)), json!({ "before": id(&h, 214) })));
    assert_eq!(sent(&h).len(), n + 1);
    assert!(card(&h, 216).top() < card(&h, 214).top());

    // A click, or a drag that ends where it began, changes nothing.
    h.drag_at(card(&h, 215).center());
    h.run_steps(2);
    h.drop_at(card(&h, 215).center());
    h.run_steps(10);
    assert_eq!(sent(&h).len(), n + 1);

    // The first one needs no button; the first button belongs to the second.
    click(&mut h, "Download next");
    assert_eq!(order(&h), "214 216 215 217 218");
    assert_eq!(sent(&h).pop().unwrap().2, json!({ "first": true }));
}

#[test]
fn a_file_that_is_there_is_not_simply_downloaded_again() {
    let mut h = wide();
    h.state_mut().home.set_url("https://example.com/annual-report-2025.pdf".into());
    show(&mut h, "again:file");
    assert_eq!(h.state().page, Page::Home);
    click(&mut h, "Show in folder");
    assert!(sent(&h).pop().unwrap().1.ends_with("/open-folder"));
    show(&mut h, "again:file");
    let n = sent(&h).len();
    h.key_press(Key::Escape);
    h.run_steps(4);
    assert!(h.state().again.is_none() && !h.state().home.busy);
    assert_eq!(sent(&h).len(), n);
    show(&mut h, "again:file");
    click(&mut h, "Download again");
    let (_, path, body) = sent(&h).pop().unwrap();
    assert_eq!((path.as_str(), body), ("/api/jobs", json!({ "url": "https://example.com/annual-report-2025.pdf" })), "without asking again");

    show(&mut h, "again:paused");
    click(&mut h, "Resume");
    assert!(sent(&h).pop().unwrap().1.ends_with("/resume"));
    assert_eq!(h.state().page, Page::Downloads);
}

#[test]
fn updates_are_announced_once_and_installed_after_a_click() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = wide();
    h.state_mut().update.seen_file = Some(dir.path().join("seen"));
    show(&mut h, "update:toast");
    assert_eq!(h.state().toasts.len(), 1);
    click(&mut h, "Dismiss");
    h.run_steps(40);
    show(&mut h, "update:toast");
    assert!(h.state().toasts.is_empty(), "known by now");

    h.state_mut().update.install = Install::Setup("C:/mdm".into());
    click(&mut h, "What is new");
    assert!(matches!(h.state().update.step, Step::Idle));
    click(&mut h, "Update and restart");
    assert!(matches!(h.state().update.step, Step::Loading { .. }));
    send(&mut h, Msg::UpdateProgress(5, 10));
    click(&mut h, "Cancel");
    assert!(matches!(h.state().update.step, Step::Idle));
    // An answer that was already on its way.
    send(&mut h, Msg::UpdateReady(Err("late".into())));
    assert!(matches!(h.state().update.step, Step::Idle) && !h.state().quit);

    h.state_mut().update.open = true;
    h.run_steps(4);
    click(&mut h, "Update and restart");
    send(&mut h, Msg::UpdateReady(Err("the checksum is wrong".into())));
    assert!(!h.state().quit);
    click(&mut h, "Try again");
    assert!(matches!(h.state().update.step, Step::Loading { .. }));
}

#[test]
fn a_widget_design_is_chosen_from_the_tiles() {
    let mut h = harness(vec2(1024.0, 1000.0));
    show(&mut h, "settings:look");
    for shape in mdm_core::WIDGET_SHAPES {
        click(&mut h, crate::floating::look(shape).0);
        assert_eq!(h.state().settings.draft.cfg.widget_shape, shape);
    }
}

/// All designs on one picture: busy above, idle below, and with extreme numbers.
#[test]
fn every_widget_design_draws() {
    use crate::app::{Speed, Totals};
    let mut speed = Speed::default();
    for i in 0..Speed::LEN {
        let t = i as f32 / 8.0;
        speed.push(((11.0 + 5.0 * t.sin() + 2.0 * (t * 2.3).cos()) * 1_048_576.0) as i64, 1_900_000);
    }
    let cases = [
        (Totals { running: 1, down: 15_518_924, up: 839_680, progress: 45.0 }, speed.clone()),
        (Totals::default(), Speed::default()),
        (Totals { running: 128, down: 1_072_693_248, up: 1_072_693_248, progress: 100.0 }, speed),
    ];
    let mut h = Harness::builder().with_size(vec2(1560.0, 560.0)).build_ui(move |ui| {
        // Fonts and image loaders are there from the second frame on.
        if ui.ctx().cumulative_frame_nr() == 0 {
            theme::install(ui.ctx());
            return;
        }
        ui.painter().rect_filled(ui.max_rect(), 0, egui::Color32::from_rgb(96, 110, 130));
        for (row, (totals, speed)) in cases.iter().enumerate() {
            let mut x = 10.0;
            for shape in mdm_core::WIDGET_SHAPES {
                let size = crate::floating::size(shape);
                let r = egui::Rect::from_min_size(egui::pos2(x, 10.0 + 180.0 * row as f32), size);
                crate::floating::paint(ui, r, shape, totals, speed);
                x += size.x.min(262.0) + 8.0;
            }
        }
    });
    h.run_steps(4);
    let picture = picture(&mut h);
    if let Some(dir) = std::env::var_os("MDM_SHOTS").map(std::path::PathBuf::from) {
        std::fs::create_dir_all(&dir).unwrap();
        picture.save(dir.join("widgets.png")).unwrap();
    }
}
