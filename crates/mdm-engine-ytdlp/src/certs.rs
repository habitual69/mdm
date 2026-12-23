//! Certificates for the part of yt-dlp that imitates a browser (curl_cffi). It
//! is needed for Instagram, TikTok and others, does not know the certificates
//! of Windows, and so fails wherever a filter such as AdGuard, a virus scanner
//! or a company proxy checks the traffic. It does accept a file.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine;
use tracing::warn;

/// The file with everything Windows trusts for web sites, up to date. Windows
/// loads many of its roots only when it needs them, so Mozilla's are added.
pub(crate) fn file() -> Option<PathBuf> {
    let found = rustls_native_certs::load_native_certs();
    let own = found.certs.iter().map(|c| c.as_ref());
    let mozilla = webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().map(|c| c.as_ref());
    let path = mdm_core::data_dir().join("certificates.pem");
    match write_if_changed(&path, pem(own.chain(mozilla)).as_bytes()) {
        Ok(()) => Some(path),
        Err(e) => {
            warn!("cannot write {}: {e}", path.display());
            None
        }
    }
}

fn pem<'a>(certs: impl Iterator<Item = &'a [u8]>) -> String {
    let mut seen = HashSet::new();
    let mut out = String::new();
    for der in certs.filter(|der| seen.insert(*der)) {
        let text = base64::engine::general_purpose::STANDARD.encode(der);
        out.push_str("-----BEGIN CERTIFICATE-----\n");
        for line in text.as_bytes().chunks(64) {
            out.extend(line.iter().map(|b| char::from(*b)));
            out.push('\n');
        }
        out.push_str("-----END CERTIFICATE-----\n");
    }
    out
}

/// Replaced in one step: another yt-dlp may be reading it.
fn write_if_changed(path: &Path, content: &[u8]) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|old| old == content) {
        return Ok(());
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut new = tempfile::NamedTempFile::new_in(dir)?;
    new.write_all(content)?;
    new.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pem_has_every_certificate_once() {
        let long = [7u8; 100];
        let text = pem([&long[..], &b"b"[..], &long[..]].into_iter());
        assert_eq!(text.matches("BEGIN CERTIFICATE").count(), 2);
        assert!(text.lines().all(|l| l.len() <= 64));
        assert!(text.contains("\nYg==\n"));
    }

    #[test]
    fn windows_and_mozilla_roots_are_there() {
        let own = rustls_native_certs::load_native_certs().certs;
        assert!(!own.is_empty() && webpki_root_certs::TLS_SERVER_ROOT_CERTS.len() > 100);
    }

    #[test]
    fn the_file_follows_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new").join("c.pem");
        for text in ["one", "one", "two"] {
            write_if_changed(&path, text.as_bytes()).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}
