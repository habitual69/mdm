//! Low-level helpers: download, hash, run-check, chmod, extract.

use std::path::{Path, PathBuf};

use mdm_core::Error;
use sha2::{Digest, Sha256};

pub async fn fetch_bytes(http: &reqwest::Client, url: &str) -> Result<Vec<u8>, Error> {
    let resp = http
        .get(url)
        .send()
        .await
        .map_err(|e| Error::Engine(format!("GET {url}: {e}")))?;
    if !resp.status().is_success() {
        return Err(Error::Engine(format!("GET {url}: HTTP {}", resp.status())));
    }
    resp.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|e| Error::Engine(format!("GET {url} body: {e}")))
}

pub async fn fetch_text(http: &reqwest::Client, url: &str) -> Result<String, Error> {
    let resp = http
        .get(url)
        .send()
        .await
        .map_err(|e| Error::Engine(format!("GET {url}: {e}")))?;
    if !resp.status().is_success() {
        return Err(Error::Engine(format!("GET {url}: HTTP {}", resp.status())));
    }
    resp.text()
        .await
        .map_err(|e| Error::Engine(format!("GET {url} body: {e}")))
}

pub fn sha256_bytes(b: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b);
    let d = h.finalize();
    d.iter().map(|x| format!("{x:02x}")).collect()
}

/// Hand the bytes back only if they are what was expected.
pub fn verify(bytes: Vec<u8>, sha256: &str, url: &str) -> Result<Vec<u8>, Error> {
    let actual = sha256_bytes(&bytes);
    if actual.eq_ignore_ascii_case(sha256) {
        return Ok(bytes);
    }
    Err(Error::Engine(format!("sha256 mismatch for {url}: expected {sha256}, got {actual}")))
}

/// Pull the hash for `name` from a `sha256sum`-style list ("<hash>  <file>").
pub fn sha_line(sums: &str, name: &str) -> Option<String> {
    for line in sums.lines() {
        let mut it = line.split_whitespace();
        let (Some(hash), Some(file)) = (it.next(), it.next()) else { continue };
        let file = file.trim_start_matches('*');
        if file == name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_string());
        }
    }
    None
}

pub async fn run_version(bin: &Path) -> String {
    let mut cmd = tokio::process::Command::new(bin);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd.arg("--version").stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output()).await {
        Ok(Ok(out)) => {
            let stdout_line = String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if !stdout_line.is_empty() {
                return stdout_line;
            }
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string()
        }
        _ => String::new(),
    }
}

/// Is the version named in a `--version` line `wanted` or newer?
pub fn at_least(version_line: &str, wanted: &str) -> bool {
    let parse = |s: &str| -> Vec<u32> {
        s.split(|c: char| !c.is_ascii_digit() && c != '.')
            .find(|t| t.contains('.') && t.starts_with(|c: char| c.is_ascii_digit()))
            .map(|t| t.split('.').filter_map(|n| n.parse().ok()).collect())
            .unwrap_or_default()
    };
    parse(version_line) >= parse(wanted)
}

#[cfg(unix)]
pub fn chmod_x(p: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(p)?.permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(p, perms)?;
    Ok(())
}

#[cfg(not(unix))]
pub fn chmod_x(_p: &Path) -> Result<(), Error> {
    Ok(())
}

/// Write `bytes` to `target` atomically via a same-directory staging file.
/// On Windows, an in-use target executable cannot be overwritten directly,
/// so we rename it to a `.old` backup first before swapping the new binary in.
pub fn atomic_write_bin(bytes: &[u8], target: &Path) -> Result<(), Error> {
    let parent = target
        .parent()
        .ok_or_else(|| Error::Engine(format!("invalid binary path: {}", target.display())))?;
    std::fs::create_dir_all(parent)?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("bin");
    let staging = parent.join(format!(".{file_name}.new.{}", std::process::id()));
    std::fs::write(&staging, bytes)?;
    if let Err(e) = chmod_x(&staging) {
        let _ = std::fs::remove_file(&staging);
        return Err(e);
    }

    swap_staging_into_target(&staging, target)
}

/// Move an extracted binary from `src` into `target` atomically via staging.
pub fn atomic_move_bin(src: &Path, target: &Path) -> Result<(), Error> {
    let parent = target
        .parent()
        .ok_or_else(|| Error::Engine(format!("invalid binary path: {}", target.display())))?;
    std::fs::create_dir_all(parent)?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("bin");
    let staging = parent.join(format!(".{file_name}.new.{}", std::process::id()));
    if std::fs::rename(src, &staging).is_err() {
        std::fs::copy(src, &staging)?;
        let _ = std::fs::remove_file(src);
    }
    if let Err(e) = chmod_x(&staging) {
        let _ = std::fs::remove_file(&staging);
        return Err(e);
    }

    swap_staging_into_target(&staging, target)
}

fn swap_staging_into_target(staging: &Path, target: &Path) -> Result<(), Error> {
    #[cfg(windows)]
    {
        if target.exists() {
            let file_name = target
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("bin");
            let backup = target
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(format!("{file_name}.old"));
            let _ = std::fs::remove_file(&backup);
            if let Err(e) = std::fs::rename(target, &backup) {
                let _ = std::fs::remove_file(staging);
                return Err(Error::Engine(format!(
                    "cannot replace {}: {e}",
                    target.display()
                )));
            }
            if let Err(e) = std::fs::rename(staging, target) {
                // Restore backup if moving new binary into place failed.
                let _ = std::fs::rename(&backup, target);
                let _ = std::fs::remove_file(staging);
                return Err(Error::Engine(format!(
                    "cannot install {}: {e}",
                    target.display()
                )));
            }
            let _ = std::fs::remove_file(&backup);
            return Ok(());
        }
    }

    if let Err(e) = std::fs::rename(staging, target) {
        let _ = std::fs::remove_file(staging);
        return Err(Error::Engine(format!(
            "cannot install {}: {e}",
            target.display()
        )));
    }
    Ok(())
}

/// Extract a release tag name from a GitHub `/releases/tag/<TAG>` URL.
pub fn parse_release_tag_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/');
    let (_, tag) = trimmed.rsplit_once("/releases/tag/")?;
    let tag = tag.split(['?', '#']).next().unwrap_or(tag).trim();
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_string())
    }
}

/// Unpack a .zip, or a .gz holding the single binary `provides[0]`.
pub fn unpack(bytes: &[u8], dest: &Path, provides: &[&str]) -> Result<(), Error> {
    if bytes.starts_with(b"PK") {
        return zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .and_then(|mut zip| zip.extract(dest))
            .map_err(|e| Error::Engine(format!("zip extract: {e}")));
    }
    if bytes.starts_with(&[0x1f, 0x8b]) && provides.len() == 1 {
        let name = format!("{}{}", provides[0], std::env::consts::EXE_SUFFIX);
        let mut out = std::fs::File::create(dest.join(name))?;
        std::io::copy(&mut flate2::read::GzDecoder::new(bytes), &mut out)?;
        return Ok(());
    }
    Err(Error::Engine("unknown archive format".into()))
}

/// Walk a freshly extracted dir looking for a binary by file name.
pub fn find_extracted(root: &Path, wanted: &str) -> Option<PathBuf> {
    fn walk(dir: &Path, wanted: &str) -> Option<PathBuf> {
        for entry in std::fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            let path = entry.path();
            if path.is_dir() {
                if let Some(p) = walk(&path, wanted) {
                    return Some(p);
                }
            } else if path.file_name().and_then(|n| n.to_str()) == Some(wanted) {
                return Some(path);
            }
        }
        None
    }
    walk(root, wanted)
}
