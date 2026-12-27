//! JSON-RPC client for a local aria2c daemon.

use std::time::Duration;

use serde_json::{Value, json};

#[derive(Debug, thiserror::Error)]
pub enum RpcError {
    /// The daemon could not be reached or did not answer properly.
    #[error("http: {0}")]
    Http(String),
    /// The daemon answered with an error.
    #[error("rpc: {0}")]
    Rpc(String),
}

impl RpcError {
    /// aria2: "GID 0123… is not found".
    pub fn is_unknown_gid(&self) -> bool {
        matches!(self, RpcError::Rpc(m) if m.contains("is not found") || m.contains("No such download"))
    }
}

#[derive(Clone)]
pub struct Aria2Rpc {
    url: String,
    secret: String,
    http: reqwest::Client,
}

impl Aria2Rpc {
    pub fn new(rpc_addr: String, secret: String) -> Aria2Rpc {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            // Loopback only: never hand the secret to a system proxy.
            .no_proxy()
            .build()
            .unwrap_or_default();
        Aria2Rpc { url: format!("http://{rpc_addr}/jsonrpc"), secret, http }
    }

    async fn call(&self, method: &str, mut params: Vec<Value>) -> Result<Value, RpcError> {
        params.insert(0, json!(format!("token:{}", self.secret)));
        let body = json!({
            "jsonrpc": "2.0",
            "id": format!("mdm-{method}"),
            "method": method,
            "params": params,
        });
        let resp = self
            .http
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .map_err(|e| RpcError::Http(e.to_string()))?;
        // aria2 answers failures with HTTP 4xx plus a JSON-RPC error body
        // ("Missing pieces in torrent metainfo."): surface that message.
        let status = resp.status();
        let text = resp.text().await.map_err(|e| RpcError::Http(e.to_string()))?;
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| RpcError::Http(format!("unexpected answer (status {status})")))?;
        if let Some(err) = v.get("error") {
            let msg = err.get("message").and_then(Value::as_str).unwrap_or("unknown error");
            return Err(RpcError::Rpc(msg.to_string()));
        }
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn call_for_gid(&self, method: &str, params: Vec<Value>) -> Result<String, RpcError> {
        self.call(method, params)
            .await?
            .as_str()
            .map(String::from)
            .ok_or_else(|| RpcError::Rpc("no gid returned".into()))
    }

    pub async fn add_uri(&self, uri: &str, options: Value) -> Result<String, RpcError> {
        self.call_for_gid("aria2.addUri", vec![json!([uri]), options]).await
    }

    pub async fn add_torrent(&self, torrent_b64: &str, options: Value) -> Result<String, RpcError> {
        self.call_for_gid("aria2.addTorrent", vec![json!(torrent_b64), json!([]), options]).await
    }

    pub async fn tell_status(&self, gid: &str) -> Result<Value, RpcError> {
        let keys = json!([
            "gid",
            "status",
            "totalLength",
            "completedLength",
            "downloadSpeed",
            "uploadSpeed",
            "seeder",
            "followedBy",
            "files",
            "errorMessage",
            "errorCode",
            "bittorrent",
        ]);
        self.call("aria2.tellStatus", vec![json!(gid), keys]).await
    }

    pub async fn force_pause(&self, gid: &str) -> Result<(), RpcError> {
        self.call("aria2.forcePause", vec![json!(gid)]).await.map(drop)
    }

    pub async fn unpause(&self, gid: &str) -> Result<(), RpcError> {
        self.call("aria2.unpause", vec![json!(gid)]).await.map(drop)
    }

    /// Stop a download and drop every trace of it. Best effort: it may be
    /// finished or gone already.
    pub async fn forget(&self, gid: &str) {
        let _ = self.call("aria2.forceRemove", vec![json!(gid)]).await;
        // The result only becomes removable once the download has stopped.
        for _ in 0..10 {
            match self.call("aria2.removeDownloadResult", vec![json!(gid)]).await {
                Err(e @ RpcError::Rpc(_)) if !e.is_unknown_gid() => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                _ => return,
            }
        }
    }

    pub async fn version(&self) -> Result<String, RpcError> {
        let v = self.call("aria2.getVersion", vec![]).await?;
        Ok(v.get("version").and_then(|x| x.as_str()).unwrap_or("?").to_string())
    }

    /// Set aria2 global options: overall speed cap ("0" = unlimited) and
    /// proxy URL ("" = direct). Applies to all current and future downloads.
    pub async fn change_global(&self, limit: &str, proxy: &str) -> Result<(), RpcError> {
        let opts = json!({
            "max-overall-download-limit": limit,
            "all-proxy": proxy,
        });
        self.call("aria2.changeGlobalOption", vec![opts]).await.map(drop)
    }

    /// Bytes per second for one download, 0 for no limit.
    pub async fn limit(&self, gid: &str, speed: i64) -> Result<(), RpcError> {
        let opts = json!({ "max-download-limit": speed.to_string() });
        self.call("aria2.changeOption", vec![json!(gid), opts]).await.map(drop)
    }

    pub async fn save_session(&self) -> Result<(), RpcError> {
        self.call("aria2.saveSession", vec![]).await.map(drop)
    }

    pub async fn force_shutdown(&self) -> Result<(), RpcError> {
        self.call("aria2.forceShutdown", vec![]).await.map(drop)
    }
}
