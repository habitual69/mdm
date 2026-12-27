//! The window's link to the queue. Work happens on the tokio runtime and comes
//! back as a [`Msg`]; the window itself never waits for anything.
//!
//! Changes go through the same HTTP API that the browser extension and the CLI
//! use, so every rule about them is written down once, in `mdm-server`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use eframe::egui::{self, ColorImage};
use mdm_core::{Config, Event, Job, Queue};
use mdm_server::WindowAction;
use reqwest::Method;
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;

use crate::update::{self, Install, Prepared};

/// What an answer from the API is about.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// Say this when it worked.
    Say(String),
    Added { request: Value },
    Batch { requests: Vec<Value> },
    /// The queue was given another order.
    Moved,
    Jobs,
    /// `asked`: by a click, and not by the clock.
    Update { asked: bool },
    Playlist { seq: u64 },
    Torrent { path: String },
    Saved,
    Engines,
    YtdlpStatus,
    Engine { name: &'static str },
    Extension,
    Browser { name: String },
    Parts { id: String },
}

pub enum Msg {
    Snapshot(Vec<Job>),
    Job(Box<Job>),
    Removed(String),
    Window(WindowAction),
    Tray(TrayCmd),
    Api(Reply, Result<Value, String>),
    OutputFolder(PathBuf),
    TempFolder(PathBuf),
    TorrentFile(PathBuf),
    Picture(String, Option<ColorImage>),
    UpdateProgress(u64, u64),
    UpdateReady(Result<Prepared, String>),
    ServerStopped,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TrayCmd {
    /// The window of this download.
    Job(String),
    Open,
    Toggle,
    Widget,
    Quit,
}

/// Sends messages to the window and wakes it up.
#[derive(Clone)]
pub struct Outbox {
    tx: Sender<Msg>,
    ctx: egui::Context,
}

impl Outbox {
    pub fn new(tx: Sender<Msg>, ctx: egui::Context) -> Outbox {
        Outbox { tx, ctx }
    }

    pub fn send(&self, msg: Msg) {
        if self.tx.send(msg).is_ok() {
            self.ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}

pub struct Live {
    pub rt: tokio::runtime::Handle,
    pub queue: Arc<Queue>,
    pub base: String,
    pub token: String,
}

pub struct Backend {
    pub out: Outbox,
    live: Option<Live>,
    http: reqwest::Client,
    /// What would have been sent, for tests.
    #[cfg(test)]
    pub sent: std::cell::RefCell<Vec<(Method, String, Value)>>,
}

impl Backend {
    pub fn new(out: Outbox, live: Live) -> Backend {
        live.rt.spawn(forward_events(live.queue.clone(), out.clone()));
        Backend {
            out,
            live: Some(live),
            http: mdm_server::local_client(Duration::from_secs(120)),
            #[cfg(test)]
            sent: Default::default(),
        }
    }

    #[cfg(test)]
    pub fn offline(out: Outbox) -> Backend {
        Backend { out, live: None, http: reqwest::Client::new(), sent: Default::default() }
    }

    /// The settings in use, which the browser UI may have changed as well.
    pub fn config(&self) -> Option<Config> {
        self.live.as_ref().map(|l| l.queue.config())
    }

    pub fn call(&self, method: Method, path: &str, body: Value, reply: Reply) {
        #[cfg(test)]
        self.sent.borrow_mut().push((method.clone(), path.to_string(), body.clone()));
        let Some(live) = &self.live else { return };
        let mut req = self.http.request(method, format!("{}{path}", live.base)).bearer_auth(&live.token);
        if !body.is_null() {
            req = req.json(&body);
        }
        if path == "/api/bins/update" {
            // A complete ffmpeg over a slow line.
            req = req.timeout(Duration::from_secs(30 * 60));
        }
        let out = self.out.clone();
        live.rt.spawn(async move {
            out.send(Msg::Api(reply, answer(req).await));
        });
    }

    pub fn get(&self, path: &str, reply: Reply) {
        self.call(Method::GET, path, Value::Null, reply);
    }

    pub fn post(&self, path: &str, body: Value, reply: Reply) {
        self.call(Method::POST, path, body, reply);
    }

    /// Download a new version of mDm. The answer comes as `UpdateReady`.
    pub fn fetch_update(&self, install: Install, version: String) -> Option<tokio::task::AbortHandle> {
        let live = self.live.as_ref()?;
        let (out, proxy) = (self.out.clone(), live.queue.config().proxy);
        let task = live.rt.spawn(async move {
            let last = std::sync::atomic::AtomicU64::new(u64::MAX);
            let progress = |done: u64, total: u64| {
                // One message for each half percent is enough.
                let part = done * 200 / total.max(1);
                if last.swap(part, std::sync::atomic::Ordering::Relaxed) != part {
                    out.send(Msg::UpdateProgress(done, total));
                }
            };
            let result = update::prepare(install, version, proxy, progress).await;
            out.send(Msg::UpdateReady(result));
        });
        Some(task.abort_handle())
    }

    /// A preview picture from the web, through the proxy of the settings.
    pub fn picture(&self, url: String) {
        let Some(live) = &self.live else { return };
        let (out, proxy) = (self.out.clone(), live.queue.config().proxy);
        live.rt.spawn(async move {
            let image = fetch_picture(&url, proxy.as_deref()).await;
            if let Err(e) = &image {
                tracing::debug!("no preview {url}: {e}");
            }
            out.send(Msg::Picture(url, image.ok()));
        });
    }

    pub fn pick_folder(&self, start: PathBuf) {
        self.dialog(rfd::AsyncFileDialog::new().set_title("Download folder").set_directory(start), Some(Msg::OutputFolder));
    }

    pub fn pick_temp_folder(&self, start: PathBuf) {
        self.dialog(rfd::AsyncFileDialog::new().set_title("Temporary folder").set_directory(start), Some(Msg::TempFolder));
    }

    pub fn pick_torrent(&self) {
        let dialog = rfd::AsyncFileDialog::new().set_title("Open a torrent").add_filter("Torrent files", &["torrent"]);
        self.dialog(dialog, None);
    }

    /// `folder` makes the message about a folder; without it, a file is chosen.
    fn dialog(&self, dialog: rfd::AsyncFileDialog, folder: Option<fn(PathBuf) -> Msg>) {
        let Some(live) = &self.live else { return };
        let out = self.out.clone();
        // macOS insists on opening the dialog here, on the main thread.
        if let Some(msg) = folder {
            let picked = dialog.pick_folder();
            live.rt.spawn(async move {
                if let Some(f) = picked.await {
                    out.send(msg(f.path().to_path_buf()));
                }
            });
        } else {
            let picked = dialog.pick_file();
            live.rt.spawn(async move {
                if let Some(f) = picked.await {
                    out.send(Msg::TorrentFile(f.path().to_path_buf()));
                }
            });
        }
    }
}

async fn answer(req: reqwest::RequestBuilder) -> Result<Value, String> {
    let resp = req.send().await.map_err(|e| {
        if e.is_timeout() { "This took too long, please try again.".to_string() } else { format!("The download service does not answer: {e}") }
    })?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    // A conflict is a question: is it wanted although it is there already?
    if status.is_success() || status == reqwest::StatusCode::CONFLICT {
        return Ok(serde_json::from_str(&text).unwrap_or(Value::Null));
    }
    let json = serde_json::from_str::<Value>(&text).ok();
    let error = json.as_ref().and_then(|v| v["error"].as_str()).map(str::to_string);
    Err(error.unwrap_or(if text.trim().is_empty() { format!("error {status}") } else { text }))
}

async fn forward_events(queue: Arc<Queue>, out: Outbox) {
    // Subscribed before the list is read, so nothing falls in between.
    let mut events = queue.subscribe_events();
    let mut resend = true;
    loop {
        if std::mem::take(&mut resend) {
            let q = queue.clone();
            if let Ok(Ok(jobs)) = tokio::task::spawn_blocking(move || q.list(None)).await {
                out.send(Msg::Snapshot(jobs));
            }
        }
        match events.recv().await {
            Ok(Event::JobUpdated { job }) => out.send(Msg::Job(job)),
            Ok(Event::JobRemoved { id }) => out.send(Msg::Removed(id)),
            Ok(Event::QueueIdle) => {}
            Ok(Event::QueueReordered) => resend = true,
            Err(RecvError::Lagged(_)) => resend = true,
            Err(RecvError::Closed) => return,
        }
    }
}

const MAX_PICTURE: usize = 4 * 1024 * 1024;

async fn fetch_picture(url: &str, proxy: Option<&str>) -> Result<ColorImage, String> {
    if !url.starts_with("https://") {
        return Err("not https".into());
    }
    let mut client = reqwest::Client::builder().timeout(Duration::from_secs(20)).https_only(true);
    if let Some(p) = proxy.filter(|p| !p.is_empty()) {
        client = client.proxy(reqwest::Proxy::all(p).map_err(|e| e.to_string())?);
    }
    let client = client.build().map_err(|e| e.to_string())?;
    let mut resp = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        data.extend_from_slice(&chunk);
        if data.len() > MAX_PICTURE {
            return Err("too large".into());
        }
    }
    tokio::task::spawn_blocking(move || decode_picture(&data)).await.map_err(|e| e.to_string())?
}

fn decode_picture(data: &[u8]) -> Result<ColorImage, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let small = reader.decode().map_err(|e| e.to_string())?.thumbnail(320, 320).into_rgba8();
    let size = [small.width() as usize, small.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, small.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_shrunk_and_junk_is_refused() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1280, 720, image::Rgba([9, 9, 9, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        assert_eq!(decode_picture(png.get_ref()).unwrap().resolution(), [320, 180]);
        assert!(decode_picture(b"<html>not a picture</html>").is_err());
    }
}
