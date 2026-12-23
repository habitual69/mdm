//! The engine against a scripted aria2 (same JSON-RPC, no real binary).

use std::collections::VecDeque;

use mdm_core::{RunnerMsg, RunnerRx};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

type Reply = Box<dyn FnMut(&str, &Value) -> Result<Value, String> + Send>;

#[derive(Clone, Default)]
struct Calls(Arc<Mutex<Vec<(String, Value)>>>);

impl Calls {
    fn of(&self, method: &str) -> Vec<Value> {
        lock(&self.0).iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }
}

async fn mock(mut reply: Reply) -> (Aria2Engine, Calls) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let calls = Calls::default();
    let log = calls.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let body = loop {
                let n = s.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    break None;
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).into_owned();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
                        .unwrap();
                    if body.len() >= len {
                        break Some(body.to_string());
                    }
                }
            };
            let Some(body) = body else { continue };
            let req: Value = serde_json::from_str(&body).unwrap();
            let method = req["method"].as_str().unwrap().trim_start_matches("aria2.").to_string();
            assert_eq!(req["params"][0], "token:s3cret");
            lock(&log.0).push((method.clone(), req["params"].clone()));
            let (code, v) = match reply(&method, &req["params"]) {
                Ok(v) => ("200 OK", json!({ "result": v })),
                Err(m) => ("400 Bad Request", json!({ "error": { "code": 1, "message": m } })),
            };
            let v = v.to_string();
            let _ = s
                .write_all(format!("HTTP/1.1 {code}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{v}", v.len()).as_bytes())
                .await;
        }
    });
    let daemon = Aria2Daemon::external(rpc::Aria2Rpc::new(addr, "s3cret".into()));
    let engine = Aria2Engine {
        daemon: DaemonHandle::with_daemon(Config::default(), daemon),
        active_gids: Gids::default(),
        poll: Duration::from_millis(10),
    };
    (engine, calls)
}

/// Answers `tellStatus` from a list, repeating the last entry.
fn script(statuses: Vec<Value>) -> Reply {
    let mut queue: VecDeque<Value> = statuses.into();
    Box::new(move |method, _| match method {
        "addUri" | "addTorrent" => Ok(json!("g1")),
        "tellStatus" => {
            Ok(if queue.len() > 1 { queue.pop_front().unwrap() } else { queue[0].clone() })
        }
        _ => Ok(json!("OK")),
    })
}

fn job(kind: JobKind) -> Job {
    let mut j = Job::new("https://a.com/f.zip", kind, std::env::temp_dir(), "best".into());
    j.title = Some("f.zip".into());
    j
}

async fn run(engine: &Aria2Engine, job: Job) -> (Result<JobDone, JobError>, Vec<JobPatch>) {
    let (ctx, rx) = EngineCtx::detached(Config::default());
    let result = tokio::time::timeout(Duration::from_secs(20), engine.run(job, ctx))
        .await
        .expect("job must not hang");
    (result, patches(rx))
}

fn patches(mut rx: RunnerRx) -> Vec<JobPatch> {
    let mut all = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        if let RunnerMsg::Patch { patch, .. } = msg {
            all.push(patch);
        }
    }
    all
}

fn active(done: u32, total: u32) -> Value {
    json!({ "status": "active", "totalLength": total.to_string(),
        "completedLength": done.to_string(), "downloadSpeed": "10", "uploadSpeed": "3" })
}

#[tokio::test]
async fn direct_download_reports_progress_and_finishes() {
    let complete = json!({ "status": "complete", "totalLength": "100", "completedLength": "100",
        "files": [{ "path": "C:/d/f.zip", "selected": "true" }] });
    let (engine, calls) = mock(script(vec![active(25, 100), complete])).await;
    let (result, patches) = run(&engine, job(JobKind::Direct)).await;
    assert_eq!(result.unwrap().output_path, Some(PathBuf::from("C:/d/f.zip")));
    let p = patches.iter().find(|p| p.progress == Some(25.0)).expect("progress");
    assert_eq!((p.downloaded_bytes, p.total_bytes, p.eta_sec), (Some(25), Some(100), Some(7)));
    assert_eq!(calls.of("removeDownloadResult").len(), 1);
    assert!(lock(&engine.active_gids).is_empty());
}

#[tokio::test]
async fn torrent_finishes_when_aria2_says_complete() {
    // Default settings seed for 5 minutes; aria2 does the timing.
    let seeding = json!({ "status": "active", "seeder": "true", "totalLength": "9",
        "completedLength": "9", "bittorrent": {} });
    let complete = json!({ "status": "complete", "totalLength": "9", "completedLength": "9",
        "bittorrent": {}, "files": [
            { "path": "C:/d/skipped", "selected": "false" },
            { "path": "C:/d/wanted", "selected": "true" }] });
    let (engine, calls) = mock(script(vec![seeding, complete])).await;
    let (result, _) = run(&engine, job(JobKind::Magnet)).await;
    assert_eq!(result.unwrap().output_path, Some(PathBuf::from("C:/d/wanted")));
    let options = &calls.of("addUri")[0][2];
    assert_eq!(options["seed-time"], "5");
    assert!(options.get("out").is_none());
}

#[tokio::test]
async fn magnet_follows_its_child_download() {
    let handoff = json!({ "status": "complete", "followedBy": ["g2"] });
    let complete = json!({ "status": "complete", "totalLength": "1", "files": [{ "path": "x" }] });
    let (engine, calls) = mock(script(vec![handoff, complete])).await;
    let (result, patches) = run(&engine, job(JobKind::Magnet)).await;
    assert!(result.is_ok());
    assert_eq!(calls.of("tellStatus")[1][1], "g2");
    assert!(patches.iter().any(|p| p.external_id.as_deref() == Some("g2")));
}

#[tokio::test]
async fn an_incomplete_download_is_a_failure() {
    // Regression: "incomplete" used to match a check for "complete".
    let error = json!({ "status": "error", "errorCode": "8", "errorMessage": "resume of incomplete file failed" });
    let (engine, _) = mock(script(vec![error])).await;
    let (result, _) = run(&engine, job(JobKind::Direct)).await;
    assert!(matches!(result, Err(JobError::Retry(m)) if m.contains("incomplete")));
}

#[tokio::test]
async fn hopeless_errors_are_not_retried() {
    let error = json!({ "status": "error", "errorCode": "3", "errorMessage": "Resource not found" });
    let (engine, _) = mock(script(vec![error])).await;
    let (result, _) = run(&engine, job(JobKind::Direct)).await;
    assert!(matches!(result, Err(JobError::Fatal(_))));
}

#[tokio::test]
async fn a_forgotten_download_ends_the_poll_loop() {
    let (engine, _) = mock(Box::new(|method, _| match method {
        "addUri" => Ok(json!("g1")),
        "tellStatus" => Err("GID g1 is not found".into()),
        _ => Ok(json!("OK")),
    }))
    .await;
    let (result, _) = run(&engine, job(JobKind::Direct)).await;
    assert!(matches!(result, Err(JobError::Retry(_))));
}

#[tokio::test]
async fn a_silent_daemon_is_given_up_on() {
    let (mut engine, _) = mock(script(vec![active(1, 2)])).await;
    let dead = Aria2Daemon::external(rpc::Aria2Rpc::new("127.0.0.1:1".into(), "s3cret".into()));
    engine.daemon = DaemonHandle::with_daemon(Config::default(), dead.clone());
    let (ctx, _rx) = EngineCtx::detached(Config::default());
    let result = tokio::time::timeout(
        Duration::from_secs(60),
        engine.follow(&dead, &job(JobKind::Direct), "g1".into(), &ctx),
    )
    .await
    .expect("must not poll forever");
    assert!(matches!(result, Err(JobError::Retry(_))));
    assert!(engine.daemon.peek().await.is_none(), "next job gets a fresh daemon");
}

#[tokio::test]
async fn cancelling_pauses_in_aria2() {
    let (engine, calls) = mock(script(vec![active(1, 2)])).await;
    let (ctx, _rx) = EngineCtx::detached(Config::default());
    let cancel = ctx.cancel.clone();
    let (result, _) = tokio::join!(engine.run(job(JobKind::Direct), ctx), async {
        tokio::time::sleep(Duration::from_millis(60)).await;
        cancel.cancel();
    });
    assert!(matches!(result, Err(JobError::Cancelled)));
    assert_eq!(calls.of("forcePause").len(), 1);
}

#[tokio::test]
async fn socks_proxy_is_refused_instead_of_bypassed() {
    let (engine, calls) = mock(script(vec![active(1, 2)])).await;
    let cfg = Config { proxy: Some("socks5://127.0.0.1:9050".into()), ..Config::default() };
    let (ctx, _rx) = EngineCtx::detached(cfg);
    let result = engine.run(job(JobKind::Direct), ctx).await;
    assert!(matches!(result, Err(JobError::Fatal(m)) if m.contains("SOCKS")));
    assert!(calls.of("addUri").is_empty());
}

#[tokio::test]
async fn a_rejected_proxy_stops_the_download() {
    let (engine, calls) = mock(Box::new(|method, _| match method {
        "changeGlobalOption" => Err("unrecognized proxy format".into()),
        _ => Ok(json!("g1")),
    }))
    .await;
    let (result, _) = run(&engine, job(JobKind::Direct)).await;
    assert!(result.is_err());
    assert!(calls.of("addUri").is_empty());
}

#[test]
fn hostile_titles_cannot_leave_the_download_folder() {
    let mut j = job(JobKind::Direct);
    j.title = Some("..\\..\\Start Menu\\Programs\\Startup\\evil.bat".into());
    let out = job_options(&j, &Config::default())["out"].as_str().unwrap().to_string();
    assert_eq!(Path::new(&out).components().count(), 1);
    assert!(!out.contains(['/', '\\']));
}
