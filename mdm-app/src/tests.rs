//! The real window contents with made-up downloads, operated like a user would.
//! `MDM_SHOTS=<folder>` also writes a picture of every page.

use std::sync::mpsc;

use eframe::egui::{Context, Event, Id, Key, Modifiers, Role, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use mdm_core::{Config, Job, JobKind, JobState};
use mdm_server::WindowAction;
use reqwest::Method;
use serde_json::{Value, json};

use crate::app::{App, Page};
use crate::backend::{Backend, Msg, Outbox, Reply, TrayCmd};
use crate::fmt::sample;
use crate::pages::{downloads::Filter, settings::Section};
use crate::theme;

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
            j.output_path = Some("C:/Users/me/Downloads/mdm/Document/annual-report-2025.pdf".into());
        }),
        job("A video that failed", "https://www.youtube.com/watch?v=dQw4w9WgXcQ", K::Video, S::Failed, &|j| {
            j.error = Some("yt-dlp exited with code 1: ERROR: [youtube] dQw4w9WgXcQ: Unable to download API page: HTTP Error 403: Forbidden (caused by <HTTPError 403: Forbidden>); please report this issue on https://github.com/yt-dlp/yt-dlp/issues, filling out the appropriate issue template. Confirm you are on the latest version".into());
        }),
    ]
}

fn harness(size: Vec2) -> Harness<'static, App> {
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
        .wgpu()
        .build_ui_state(
            |ui, app: &mut App| {
                // Fonts and image loaders are there from the second frame on.
                let ready = Id::unique("test-ready");
                if ui.data(|d| d.get_temp::<bool>(ready)).is_some() {
                    app.ui(ui);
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
    assert_eq!(body, json!({ "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "kind": "audio", "format": "mp3" }));
    // A second click while it is being added does nothing.
    let n = sent(&h).len();
    h.state_mut().submit();
    assert_eq!(sent(&h).len(), n);
    send(&mut h, Msg::Api(Reply::Added, Ok(Value::Null)));
    assert_eq!(h.state().page, Page::Downloads);
    assert_eq!(h.state().home.url(), "");
}

#[test]
fn a_refused_link_stays_and_says_why() {
    let mut h = wide();
    h.state_mut().home.set_url("nonsense".into());
    h.state_mut().submit();
    send(&mut h, Msg::Api(Reply::Added, Err("not a valid link".into())));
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
    send(&mut h, Msg::Api(Reply::Batch { total: 11 }, Ok(json!({ "added": 11, "errors": [] }))));
    assert!(h.state().playlist.is_none());
    assert_eq!(h.state().page, Page::Downloads);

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
        "confirm" => {
            app.go(Page::Downloads);
            app.downloads.confirm = Some((String::new(), "Sintel - Open Movie".into()));
        }
        _ => panic!("{scene}"),
    }
    // Until all movement has ended.
    h.run_steps(40);
}

const SCENES: [&str; 19] = [
    "home", "sidebar", "link", "torrent", "downloads:active", "downloads:all", "downloads:failed", "downloads:empty", "downloads:toast",
    "settings:general", "settings:network", "settings:aria2", "settings:media", "settings:look", "settings:browser",
    "about", "playlist:open", "playlist:loading", "confirm",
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
                h.render().unwrap().save(dir.join(name)).unwrap();
            }
        }
    }
}
