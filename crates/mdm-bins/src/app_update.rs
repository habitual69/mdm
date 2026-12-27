//! New versions of mDm itself: find one, download it, check it. Installing is
//! up to the app, which knows how it was installed.

use std::path::{Path, PathBuf};
use std::time::Duration;

use mdm_core::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

const API: &str = "https://api.github.com/repos/habitual69/mdm";
const WEB: &str = "https://github.com/habitual69/mdm";
/// Larger than any package; a server must not fill the disk.
const MAX_SIZE: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    /// Markdown, as on the release page.
    pub notes: String,
    pub page: String,
}

pub struct Updater {
    http: reqwest::Client,
    api: String,
    web: String,
}

fn failed(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Engine(format!("{what}: {e}"))
}

impl Updater {
    pub fn new(proxy: Option<&str>) -> Result<Updater> {
        let mut http = reqwest::Client::builder()
            .user_agent(concat!("mdm/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            // Per read, not in total: slow lines take their time.
            .read_timeout(Duration::from_secs(60));
        if let Some(p) = proxy.filter(|p| !p.is_empty()) {
            http = http.proxy(reqwest::Proxy::all(p).map_err(|e| failed("proxy for updates", e))?);
        }
        let http = http.build().map_err(|e| failed("network", e))?;
        Ok(Updater { http, api: API.into(), web: WEB.into() })
    }

    /// The newest finished version; pre-releases are not offered.
    pub async fn latest(&self) -> Result<Release> {
        #[derive(Deserialize)]
        struct Answer {
            tag_name: String,
            body: Option<String>,
        }
        let answer = self.http.get(format!("{}/releases/latest", self.api)).timeout(Duration::from_secs(30)).send().await;
        let answer = answer.and_then(reqwest::Response::error_for_status).map_err(|e| failed("GitHub", e))?;
        let answer: Answer = answer.json().await.map_err(|e| failed("GitHub", e))?;
        // It becomes part of addresses and file names.
        let version = answer.tag_name.trim_start_matches('v').to_string();
        if numbers(&version).is_none() {
            return Err(failed("GitHub", format!("unexpected version {version:?}")));
        }
        Ok(Release { page: format!("{WEB}/releases/tag/v{version}"), notes: answer.body.unwrap_or_default(), version })
    }

    /// Download the package `name` of a version into `dir`. It has its name
    /// only once its checksum was right.
    pub async fn download(&self, version: &str, name: &str, dir: &Path, progress: impl Fn(u64, u64)) -> Result<PathBuf> {
        let base = format!("{}/releases/download/v{version}", self.web);
        let sums = crate::util::fetch_text(&self.http, &format!("{base}/SHA256SUMS.txt")).await?;
        let wanted = crate::util::sha_line(&sums, name)
            .ok_or_else(|| failed("update", format!("{name} is not in the list of checksums")))?;

        let resp = self.http.get(format!("{base}/{name}")).send().await;
        let mut resp = resp.and_then(reqwest::Response::error_for_status).map_err(|e| failed(name, e))?;
        let total = resp.content_length().unwrap_or(0);
        tokio::fs::create_dir_all(dir).await?;
        let part = dir.join(format!("{name}.part"));
        let mut file = tokio::fs::File::create(&part).await?;
        let mut hash = Sha256::new();
        let mut done = 0;
        while let Some(chunk) = resp.chunk().await.map_err(|e| failed(name, e))? {
            done += chunk.len() as u64;
            if done > MAX_SIZE {
                return Err(failed(name, "the file is too large"));
            }
            hash.update(&chunk);
            file.write_all(&chunk).await?;
            progress(done, total);
        }
        file.sync_all().await?;
        drop(file);
        let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if !got.eq_ignore_ascii_case(&wanted) {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(failed(name, "the checksum is wrong, so the file was deleted"));
        }
        let path = dir.join(name);
        tokio::fs::rename(&part, &path).await?;
        Ok(path)
    }
}

/// Unpack a downloaded .zip; nothing in it can leave the folder `to`.
pub fn unpack(zip: &Path, to: &Path) -> Result<()> {
    let file = std::fs::File::open(zip)?;
    zip::ZipArchive::new(file).and_then(|mut z| z.extract(to)).map_err(|e| failed("the package", e))
}

/// `1.2.3` as numbers; anything else is no version of ours.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// `current` may be a pre-release such as `0.2.0-beta.1`, which comes before `0.2.0`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    let (base, pre) = current.split_once('-').map_or((current, false), |(b, _)| (b, true));
    match (numbers(latest), numbers(base)) {
        (Some(l), Some(c)) => l > c || (l == c && pre),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::io::AsyncReadExt;

    #[test]
    fn which_version_is_newer() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(is_newer("0.2.0", "0.2.0-beta.1"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(!is_newer("../../x", "0.2.0"));
    }

    /// Serves these paths to one client after the other.
    async fn site(files: Vec<(&'static str, String)>) -> Updater {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = vec![0; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("");
                let (code, body) = match files.iter().find(|(p, _)| *p == path) {
                    Some((_, body)) => ("200 OK", body.as_str()),
                    None => ("404 Not Found", ""),
                };
                let head = format!("HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(format!("{head}{body}").as_bytes()).await;
            }
        });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        Updater { http, api: base.clone(), web: base }
    }

    #[tokio::test]
    async fn a_release_is_found_and_read() {
        let up = site(vec![("/releases/latest", r##"{"tag_name":"v0.2.0","body":"# New"}"##.into())]).await;
        let r = up.latest().await.unwrap();
        assert_eq!((r.version.as_str(), r.notes.as_str()), ("0.2.0", "# New"));
        assert_eq!(r.page, "https://github.com/habitual69/mdm/releases/tag/v0.2.0");
        let up = site(vec![("/releases/latest", r#"{"tag_name":"../../evil"}"#.into())]).await;
        assert!(up.latest().await.is_err());
        assert!(site(vec![]).await.latest().await.is_err());
    }

    #[tokio::test]
    async fn only_a_verified_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let sums = format!("{}  a.bin\n{}  b.bin\n", crate::util::sha256_bytes(b"good"), "0".repeat(64));
        let up = site(vec![
            ("/releases/download/v1.0.0/SHA256SUMS.txt", sums),
            ("/releases/download/v1.0.0/a.bin", "good".into()),
            ("/releases/download/v1.0.0/b.bin", "tampered".into()),
            ("/releases/download/v1.0.0/c.bin", "unlisted".into()),
        ])
        .await;
        let seen = AtomicU64::new(0);
        let path = up.download("1.0.0", "a.bin", dir.path(), |n, _| seen.store(n, Ordering::Relaxed)).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"good");
        assert_eq!(seen.load(Ordering::Relaxed), 4);
        for name in ["b.bin", "c.bin"] {
            assert!(up.download("1.0.0", name, dir.path(), |_, _| {}).await.is_err(), "{name}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "nothing else is left");
    }

    /// The published packages; downloads about 100 MB.
    #[tokio::test]
    #[ignore]
    async fn the_real_release() {
        let up = Updater::new(None).unwrap();
        let r = up.latest().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let name = format!("mDm_Portable_{}_x64.zip", r.version);
        let path = up.download(&r.version, &name, dir.path(), |_, _| {}).await.unwrap();
        println!("{} {} bytes, notes {} bytes", path.display(), path.metadata().unwrap().len(), r.notes.len());
    }
}
