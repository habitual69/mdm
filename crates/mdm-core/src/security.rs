//! Input validation and local API credentials.
//!
//! Everything here guards a trust boundary: values arrive over the HTTP API
//! (typed by a user, or lifted from a web page by the browser extension) and
//! end up on command lines, in file names or in RPC calls.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

fn reject(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

/// Accept a download target and return it in canonical (trimmed) form.
///
/// Allowed: `http(s)://`, `ftp://`, `magnet:?…`, a path to an existing local
/// `.torrent` file, and bare `host.tld/path` input (promoted to `https://`).
/// Anything else, notably values that a downloader could read as a command
/// line option or as a `file:` URL, is refused.
pub fn normalize_url(raw: &str) -> Result<String> {
    let url = raw.trim();
    if url.is_empty() {
        return Err(reject("empty URL"));
    }
    if url.chars().any(char::is_control) {
        return Err(reject("URL contains control characters"));
    }
    if url.starts_with('-') {
        return Err(reject("URL must not start with '-'"));
    }

    let lower = url.to_ascii_lowercase();
    if lower.starts_with("magnet:?") {
        return Ok(url.to_string());
    }
    if let Some((scheme, rest)) = lower.split_once("://")
        && !scheme.contains(['/', '?', '.'])
    {
        if matches!(scheme, "http" | "https" | "ftp") {
            let host = rest.split(['/', '?', '#']).next().unwrap_or("");
            if host.is_empty() || host.chars().any(char::is_whitespace) {
                return Err(reject("URL has no valid host"));
            }
            return Ok(url.to_string());
        }
        return Err(reject(format!("unsupported URL scheme '{scheme}'")));
    }
    if lower.ends_with(".torrent") && Path::new(url).is_file() {
        return Ok(url.to_string());
    }

    // "youtube.com/watch?v=…" pasted without a scheme.
    let host = url.split(['/', '?', '#']).next().unwrap_or("");
    let looks_like_host = host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | ':'))
        && host
            .split_once(':')
            .is_none_or(|(_, port)| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()));
    if looks_like_host {
        return Ok(format!("https://{url}"));
    }
    Err(reject("unsupported URL (expected http, https, ftp, magnet or a .torrent file)"))
}

/// Accept a proxy setting. `None` means "no proxy".
pub fn normalize_proxy(raw: &str) -> Result<Option<String>> {
    const HINT: &str = "proxy: expected e.g. http://host:port or socks5://host:port";
    let proxy = raw.trim();
    if proxy.is_empty() {
        return Ok(None);
    }
    let Some((scheme, rest)) = proxy.split_once("://") else {
        return Err(reject(HINT));
    };
    let scheme_ok = matches!(
        scheme.to_ascii_lowercase().as_str(),
        "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
    );
    let authority = rest.split('/').next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    if !scheme_ok
        || host.is_empty()
        || host.starts_with(':')
        || proxy.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(reject(HINT));
    }
    Ok(Some(proxy.to_string()))
}

/// aria2 has no SOCKS support, so such a proxy must never be silently ignored.
pub fn is_socks_proxy(proxy: Option<&str>) -> bool {
    proxy.is_some_and(|p| p.trim().to_ascii_lowercase().starts_with("socks"))
}

/// Turn an untrusted title into a single file name component: no separators,
/// no `..`, no reserved Windows names or characters, bounded length.
pub fn safe_file_name(raw: &str) -> String {
    let mut name: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();

    // Bound the length but keep a short extension readable.
    const MAX: usize = 200;
    if name.len() > MAX {
        let ext = name
            .rfind('.')
            .map(|i| name[i..].to_string())
            .filter(|e| e.len() <= 12)
            .unwrap_or_default();
        let mut cut = MAX - ext.len();
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        name.truncate(cut);
        name.push_str(&ext);
    }

    let name = name.trim_start().trim_end_matches(['.', ' ']);
    if name.is_empty() {
        return "download".into();
    }
    let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved { format!("_{name}") } else { name.to_string() }
}

/// Write a file only the current user may read (0600 on Unix; on Windows the
/// per-user data directory already carries a private ACL).
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        opts.mode(0o600);
        if path.exists() {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    opts.open(path)?.write_all(data)
}

pub fn token_path() -> PathBuf {
    crate::config::data_dir().join("api.token")
}

/// The per-install secret every API client must present. Created on first use.
pub fn load_or_create_token(path: &Path) -> Result<String> {
    if let Some(token) = read_token(path) {
        return Ok(token);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    // Publish atomically so a second process never reads a half-written token.
    let tmp = path.with_extension(format!("tmp{}", uuid::Uuid::new_v4().simple()));
    write_private(&tmp, token.as_bytes())?;
    let linked = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    if linked.is_ok() {
        return Ok(token);
    }
    // Someone else won the race, the old file is damaged, or the file system
    // has no hard links.
    if let Some(existing) = read_token(path) {
        return Ok(existing);
    }
    write_private(path, token.as_bytes())?;
    Ok(token)
}

fn read_token(path: &Path) -> Option<String> {
    let token = std::fs::read_to_string(path).ok()?.trim().to_string();
    (token.len() >= 32 && token.chars().all(|c| c.is_ascii_alphanumeric())).then_some(token)
}

/// Per-job cookie jar. Named after the job id so jobs never share cookies.
pub fn cookie_file(job_id: &str) -> PathBuf {
    crate::config::data_dir().join("cookies").join(format!("{}.txt", safe_file_name(job_id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_that_look_like_options_are_refused() {
        for bad in [
            "--exec=calc:",
            "--config-locations=C:\\evil.conf",
            "-o:x",
            "  --exec=a:b",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "http://",
            "https:///path",
            "https://a.com/\n--exec",
            "",
            "ytsearch:cats",
            "just words",
        ] {
            assert!(normalize_url(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn ordinary_urls_are_accepted() {
        assert_eq!(normalize_url(" https://a.com/x?y=1 ").unwrap(), "https://a.com/x?y=1");
        assert_eq!(normalize_url("youtube.com/watch?v=1").unwrap(), "https://youtube.com/watch?v=1");
        assert_eq!(normalize_url("a.com/r?u=http://b.c").unwrap(), "https://a.com/r?u=http://b.c");
        assert_eq!(normalize_url("example.com:8080/f").unwrap(), "https://example.com:8080/f");
        assert!(normalize_url("magnet:?xt=urn:btih:abc").is_ok());
        assert!(normalize_url("http://[::1]:80/x").is_ok());
    }

    #[test]
    fn local_torrents_must_exist() {
        assert!(normalize_url("C:\\nope\\missing.torrent").is_err());
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a b.torrent");
        std::fs::write(&f, b"x").unwrap();
        assert!(normalize_url(f.to_str().unwrap()).is_ok());
    }

    #[test]
    fn proxies_are_validated() {
        assert_eq!(normalize_proxy("  ").unwrap(), None);
        assert!(normalize_proxy("http://127.0.0.1:8080").unwrap().is_some());
        assert!(normalize_proxy("socks5://u:p@host:1080").unwrap().is_some());
        for bad in ["127.0.0.1:8080", "file:///x", "http://", "http://:80", "http://a b"] {
            assert!(normalize_proxy(bad).is_err(), "{bad}");
        }
        assert!(is_socks_proxy(Some("SOCKS5://h:1")));
        assert!(!is_socks_proxy(Some("http://h:1")));
    }

    #[test]
    fn file_names_cannot_escape_their_directory() {
        for (raw, want) in [
            ("..\\..\\Startup\\x.bat", ".._.._Startup_x.bat"),
            ("../../etc/passwd", ".._.._etc_passwd"),
            ("..", "download"),
            ("", "download"),
            ("C:\\x", "C__x"),
            ("nul.txt", "_nul.txt"),
            ("com1", "_com1"),
            ("ok name.zip", "ok name.zip"),
            ("trailing. ", "trailing"),
        ] {
            let got = safe_file_name(raw);
            assert_eq!(got, want, "{raw:?}");
            assert_eq!(Path::new(&got).components().count(), 1);
        }
        let long = safe_file_name(&format!("{}.mp4", "é".repeat(400)));
        assert!(long.len() <= 200 && long.ends_with(".mp4"));
    }

    #[test]
    fn token_is_stable_and_random() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("api.token");
        let a = load_or_create_token(&p).unwrap();
        assert_eq!(a.len(), 64);
        assert_eq!(load_or_create_token(&p).unwrap(), a);
        let b = load_or_create_token(&dir.path().join("other")).unwrap();
        assert_ne!(a, b);
        std::fs::write(&p, "short").unwrap();
        assert_eq!(load_or_create_token(&p).unwrap().len(), 64, "a damaged token is replaced");
    }
}
