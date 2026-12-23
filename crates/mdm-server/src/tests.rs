//! The API over real sockets, with an isolated data directory.

use std::path::PathBuf;
use std::sync::LazyLock;

use futures_util::StreamExt;
use reqwest::{Client, Method, StatusCode as Code};
use serde_json::Value;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use super::*;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// One data directory for the whole test process, never the real one.
static DATA: LazyLock<PathBuf> = LazyLock::new(|| {
    let dir = std::env::temp_dir().join(format!("mdm-server-tests-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: every test goes through here before it reads the variable.
    unsafe { std::env::set_var("MDM_DATA_DIR", &dir) };
    dir
});

/// Finishes "ok" jobs at once and keeps all others running.
struct FakeEngine(mdm_core::EngineKind);

#[async_trait::async_trait]
impl mdm_core::Engine for FakeEngine {
    fn engine_kind(&self) -> mdm_core::EngineKind {
        self.0
    }
    async fn run(
        &self,
        job: Job,
        ctx: mdm_core::EngineCtx,
    ) -> Result<mdm_core::JobDone, mdm_core::JobError> {
        if !job.url.contains("ok") {
            ctx.cancel.cancelled().await;
            return Err(mdm_core::JobError::Cancelled);
        }
        Ok(mdm_core::JobDone::default())
    }
}

struct Server {
    addr: String,
    http: Client,
    shutdown: CancellationToken,
    queue: Arc<Queue>,
}

impl Server {
    fn raw(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http.request(method, format!("http://{}{path}", self.addr))
    }
    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.raw(Method::GET, path).bearer_auth(TOKEN)
    }
    fn send(&self, method: Method, path: &str, body: Value) -> reqwest::RequestBuilder {
        self.raw(method, path).bearer_auth(TOKEN).json(&body)
    }
    async fn add(&self, body: Value) -> Value {
        let r = self.send(Method::POST, "/api/jobs", body).send().await.unwrap();
        assert_eq!(r.status(), Code::CREATED);
        r.json().await.unwrap()
    }
}

async fn server() -> Server {
    let dir = DATA.join(format!("q{:?}", std::thread::current().id()).replace(['(', ')'], ""));
    std::fs::create_dir_all(&dir).unwrap();
    let db = mdm_core::Db::open(&dir.join("queue.sqlite3")).unwrap();
    let engines: Vec<Arc<dyn mdm_core::Engine>> = vec![
        Arc::new(FakeEngine(mdm_core::EngineKind::Ytdlp)),
        Arc::new(FakeEngine(mdm_core::EngineKind::Aria2)),
    ];
    let cfg = Config { output_dir: dir.join("out"), max_concurrent: 2, ..Config::default() };
    let queue = Queue::new_with_db(cfg, engines, db).unwrap();
    let listener = bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let shutdown = CancellationToken::new();
    let access = auth::Access::new(TOKEN.into(), addr.ip());
    let app = router(AppState::new(queue.clone(), None, access, shutdown.clone()));
    tokio::spawn(async move { axum::serve(listener, app).await });
    let http = Client::builder().no_proxy().build().unwrap();
    Server { addr: addr.to_string(), http, shutdown, queue }
}

#[tokio::test]
async fn every_api_route_needs_the_token() {
    let s = server().await;
    let routes = [
        (Method::GET, "/api/config"),
        (Method::PUT, "/api/config"),
        (Method::GET, "/api/jobs"),
        (Method::POST, "/api/jobs"),
        (Method::POST, "/api/jobs/batch"),
        (Method::POST, "/api/jobs/pause-all"),
        (Method::DELETE, "/api/jobs/x"),
        (Method::POST, "/api/jobs/x/open-folder"),
        (Method::GET, "/api/events"),
        (Method::POST, "/api/media-info"),
        (Method::POST, "/api/torrent-info"),
        (Method::POST, "/api/bins/update"),
        (Method::POST, "/api/extension/open-folder"),
        (Method::POST, "/api/window/show"),
        (Method::POST, "/api/shutdown"),
    ];
    for (method, path) in routes {
        let r = s.raw(method.clone(), path).send().await.unwrap();
        assert_eq!(r.status(), Code::UNAUTHORIZED, "{method} {path}");
        let r = s.raw(method.clone(), path).bearer_auth("wrong").send().await.unwrap();
        assert_eq!(r.status(), Code::UNAUTHORIZED, "{method} {path} with a wrong token");
    }
    assert!(!s.shutdown.is_cancelled());
    assert_eq!(s.get("/api/jobs").send().await.unwrap().status(), Code::OK);
}

#[tokio::test]
async fn other_websites_are_locked_out() {
    let s = server().await;
    for path in ["/api/pair", "/api/health", "/api/jobs"] {
        let r = s.get(path).header("origin", "https://evil.example").send().await.unwrap();
        assert_eq!(r.status(), Code::FORBIDDEN, "{path}");
        assert!(r.headers().get("access-control-allow-origin").is_none());
    }
    // DNS rebinding: evil.example resolves to 127.0.0.1.
    for path in ["/", "/api/pair", "/static/app.js"] {
        let r = s.get(path).header("host", "evil.example:5757").send().await.unwrap();
        assert_eq!(r.status(), Code::FORBIDDEN, "{path}");
        assert!(!r.text().await.unwrap().contains(TOKEN));
    }
    let preflight = s
        .raw(Method::OPTIONS, "/api/jobs")
        .header("origin", "https://evil.example")
        .header("access-control-request-method", "POST")
        .send()
        .await
        .unwrap();
    assert!(!preflight.status().is_success());
}

#[tokio::test]
async fn ui_and_extension_get_the_token() {
    let s = server().await;
    let r = s.raw(Method::GET, "/").send().await.unwrap();
    let csp = r.headers()["content-security-policy"].to_str().unwrap().to_string();
    assert!(csp.contains("script-src 'self';") && csp.contains("frame-ancestors 'none'"));
    assert!(r.text().await.unwrap().contains(&format!("content=\"{TOKEN}\"")));

    let r = s
        .raw(Method::GET, "/api/pair")
        .header("origin", "chrome-extension://abc")
        .send()
        .await
        .unwrap();
    assert_eq!(r.json::<Value>().await.unwrap()["token"], TOKEN);
}

#[tokio::test]
async fn events_need_a_token_and_start_with_a_snapshot() {
    let s = server().await;
    let connect = |protocols: Option<String>, origin: Option<&'static str>| {
        let mut req = format!("ws://{}/api/events", s.addr).into_client_request().unwrap();
        if let Some(p) = protocols {
            req.headers_mut().insert("sec-websocket-protocol", p.parse().unwrap());
        }
        if let Some(o) = origin {
            req.headers_mut().insert("origin", o.parse().unwrap());
        }
        tokio_tungstenite::connect_async(req)
    };
    assert!(connect(None, None).await.is_err());
    assert!(connect(Some("mdm, wrong".into()), None).await.is_err());
    let good = format!("mdm, {TOKEN}");
    assert!(connect(Some(good.clone()), Some("https://evil.example")).await.is_err());

    let (mut ws, resp) = connect(Some(good), None).await.unwrap();
    assert_eq!(resp.headers()["sec-websocket-protocol"], "mdm");
    let mut next = async || -> Value {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap();
        serde_json::from_str(msg.unwrap().unwrap().to_text().unwrap()).unwrap()
    };
    assert_eq!(next().await["type"], "snapshot");
    let job = s.add(json!({ "url": "https://a.example/ok.zip" })).await;
    loop {
        let ev = next().await;
        if ev["job"]["state"] == "done" {
            assert_eq!(ev["job"]["id"], job["id"]);
            break;
        }
    }
}

#[tokio::test]
async fn hostile_urls_are_refused_everywhere() {
    let s = server().await;
    for url in ["--exec=calc.exe & rem :", "file:///c:/windows/win.ini", "-o:x"] {
        for path in ["/api/jobs", "/api/media-info", "/api/playlist-info"] {
            let r = s.send(Method::POST, path, json!({ "url": url })).send().await.unwrap();
            assert_eq!(r.status(), Code::BAD_REQUEST, "{path} {url}");
        }
    }
    let r = s
        .send(Method::POST, "/api/jobs/batch", json!({ "jobs": [{ "url": "--x=:" }, { "url": "https://a.example/ok" }] }))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!((r["added"].as_u64(), r["errors"].as_array().unwrap().len()), (Some(1), 1));
}

#[tokio::test]
async fn jobs_can_be_filtered_and_paged() {
    let s = server().await;
    for i in 0..4 {
        s.add(json!({ "url": format!("https://a.example/{i}"), "paused": true })).await;
    }
    let count = async |q: &str| {
        s.get(&format!("/api/jobs{q}")).send().await.unwrap().json::<Vec<Value>>().await.unwrap().len()
    };
    assert_eq!(count("").await, 4);
    assert_eq!(count("?state=paused,queued&limit=3").await, 3);
    assert_eq!(count("?state=running").await, 0);
    assert_eq!(count("?limit=10&offset=3").await, 1);
    let r = s.get("/api/jobs?state=nonsense").send().await.unwrap();
    assert_eq!(r.status(), Code::BAD_REQUEST);
}

#[tokio::test]
async fn cookies_live_and_die_with_their_job() {
    let s = server().await;
    let add = async |url: &str| {
        let job = s
            .add(json!({ "url": url, "kind": "video", "cookies": "# Netscape HTTP Cookie File\nsecret" }))
            .await;
        let id = job["id"].as_str().unwrap().to_string();
        (mdm_core::cookie_file(&id), id)
    };
    let (jar, id) = add("https://a.example/hangs").await;
    assert!(std::fs::read_to_string(&jar).unwrap().contains("secret"));
    assert!(jar.starts_with(&*DATA));
    s.send(Method::DELETE, &format!("/api/jobs/{id}"), Value::Null).send().await.unwrap();
    let (done_jar, _) = add("https://a.example/ok").await;
    for _ in 0..100 {
        if !jar.exists() && !done_jar.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!jar.exists(), "removed job");
    assert!(!done_jar.exists(), "finished job");
    assert!(!DATA.join("cookies.txt").exists(), "no global jar");
}

#[tokio::test]
async fn parallel_config_updates_all_survive() {
    let s = server().await;
    let put = |body: Value| s.send(Method::PUT, "/api/config", body).send();
    let (a, b, c, d) = tokio::join!(
        put(json!({ "max_concurrent": 5 })),
        put(json!({ "max_retries": 7 })),
        put(json!({ "speed_limit": "5M" })),
        put(json!({ "proxy": "http://127.0.0.1:8080" })),
    );
    for r in [a, b, c, d] {
        assert_eq!(r.unwrap().status(), Code::OK);
    }
    let cfg = s.queue.config();
    assert_eq!((cfg.max_concurrent, cfg.max_retries), (5, 7));
    assert_eq!(cfg.speed_limit.as_deref(), Some("5M"));
    let saved = std::fs::read_to_string(DATA.join("config.toml")).unwrap();
    assert!(saved.contains("max_retries = 7") && saved.contains("http://127.0.0.1:8080"));

    for bad in [
        json!({ "proxy": "file:///x" }),
        json!({ "speed_limit": "5MM" }),
        json!({ "output_dir": "relative/dir" }),
        json!({ "ytdlp_cookies_from_browser": "netscape" }),
    ] {
        assert_eq!(put(bad).await.unwrap().status(), Code::BAD_REQUEST);
    }
    assert_eq!(s.queue.config().proxy.as_deref(), Some("http://127.0.0.1:8080"));
    assert_eq!(put(json!({ "ytdlp_cookies_from_browser": "firefox" })).await.unwrap().status(), Code::OK);
    assert_eq!(s.queue.config().ytdlp_cookies_from_browser, "firefox");
    put(json!({ "proxy": null })).await.unwrap();
    assert_eq!(s.queue.config().proxy, None);
}

#[tokio::test]
async fn torrent_upload_accepts_large_files_and_odd_names() {
    let s = server().await;
    let pieces = "x".repeat(3_000_000);
    let body = format!("d4:infod6:lengthi5e4:name1:x6:pieces{}:{pieces}ee", pieces.len());
    let b64 = base64::engine::general_purpose::STANDARD.encode(body);
    // 64 bytes in is the middle of a character: this used to panic.
    let name = format!("a{}.torrent", "日".repeat(40));
    let up = |name: &str, b64: &str| {
        s.send(Method::POST, "/api/torrent-upload", json!({ "name": name, "b64": b64 })).send()
    };
    let r = up(&name, &b64).await.unwrap();
    assert_eq!(r.status(), Code::OK, "3 MB must fit");
    let path = PathBuf::from(r.json::<Value>().await.unwrap()["path"].as_str().unwrap());
    assert!(path.is_file() && path.starts_with(DATA.join("torrents")));

    let r = up("..\\..\\evil.torrent", &b64).await.unwrap().json::<Value>().await.unwrap();
    assert!(PathBuf::from(r["path"].as_str().unwrap()).starts_with(DATA.join("torrents")));
    assert_eq!(up("x", "bm90IGEgdG9ycmVudA==").await.unwrap().status(), Code::BAD_REQUEST);
}

#[tokio::test]
async fn only_the_token_holder_can_stop_a_daemon() {
    let s = server().await;
    let r = s.send(Method::POST, "/api/shutdown", Value::Null).send().await.unwrap();
    assert_eq!(r.status(), Code::ACCEPTED);
    assert!(s.shutdown.is_cancelled());
}

#[test]
fn notifier_announces_each_result_once() {
    let mut n = Notifier::default();
    let job = |state| {
        let mut j = Job::new("https://a.example", mdm_core::JobKind::Direct, "/d".into(), "best".into());
        j.id = "id".into();
        j.state = state;
        Event::JobUpdated { job: Box::new(j) }
    };
    assert!(n.on(job(JobState::Running)).is_none());
    assert!(n.on(job(JobState::Done)).is_some());
    assert!(n.on(job(JobState::Done)).is_none());
    assert!(n.on(job(JobState::Queued)).is_none());
    assert_eq!(n.on(job(JobState::Failed)).unwrap().0, "Download Failed — mDm");
    n.on(Event::JobRemoved { id: "id".into() });
    assert!(n.announced.is_empty());
}

#[tokio::test]
async fn notifications_survive_a_flood_of_events() {
    let s = server().await;
    let mut cfg = s.queue.config();
    cfg.notifications_enabled = false;
    s.queue.replace_config(cfg);
    let watcher = tokio::spawn(watch_notifications(s.queue.clone()));
    tokio::task::yield_now().await;
    // No await in between: the watcher cannot keep up and must lag.
    for i in 0..3000 {
        s.queue.add(NewJobReq { paused: true, ..serde_json::from_value(json!({ "url": format!("https://a.example/{i}") })).unwrap() }).unwrap();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!watcher.is_finished(), "lagging must not end the watcher");
}

#[test]
fn config_update_distinguishes_null_from_missing() {
    let missing: ConfigUpdate = serde_json::from_str("{}").unwrap();
    assert!(missing.speed_limit.is_none());
    assert!(missing.proxy.is_none());

    let cleared: ConfigUpdate = serde_json::from_str(r#"{"speed_limit":null,"proxy":null}"#).unwrap();
    assert_eq!(cleared.speed_limit, Some(None));
    assert_eq!(cleared.proxy, Some(None));

    let set: ConfigUpdate =
        serde_json::from_str(r#"{"speed_limit":"5M","proxy":"http://127.0.0.1:8080"}"#).unwrap();
    assert_eq!(set.speed_limit, Some(Some("5M".into())));
    assert_eq!(set.proxy, Some(Some("http://127.0.0.1:8080".into())));
}
