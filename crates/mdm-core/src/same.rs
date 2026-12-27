//! When are two downloads the same? Compared by a key that is stored with
//! every job, so that a long list is not read for each new link.

use crate::model::Job;

/// Same link, same kind of file, same quality and same files of a torrent.
pub(crate) fn key(job: &Job) -> String {
    let files = job.select_files.as_ref().map(|l| serde_json::to_string(l).unwrap_or_default());
    format!("{}|{}|{}|{}", job.kind.as_str(), job.format, files.unwrap_or_default(), address(&job.url))
}

/// The link without what differs between two links to the same thing.
fn address(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("magnet:?") {
        let hash = lower.split(['?', '&']).find_map(|p| p.strip_prefix("xt=urn:btih:"));
        return hash.map_or_else(|| url.to_string(), |h| format!("btih:{h}"));
    }
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let (host, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    // A name and password in front of the host are taken as they are.
    let host = if host.contains('@') { host.to_string() } else { host.to_ascii_lowercase() };
    if let Some(id) = youtube_id(&host, tail) {
        return format!("youtube:{id}");
    }
    let (tail, fragment) = tail.split_at(tail.find('#').unwrap_or(tail.len()));
    let (path, query) = tail.split_once('?').unwrap_or((tail, ""));
    let query: Vec<&str> = query.split('&').filter(|p| !p.is_empty() && !is_tracking(p)).collect();
    let mark = if query.is_empty() { "" } else { "?" };
    let path = if path == "/" { "" } else { path };
    format!("{}://{host}{path}{mark}{}{fragment}", scheme.to_ascii_lowercase(), query.join("&"))
}

fn is_tracking(param: &str) -> bool {
    let name = param.split('=').next().unwrap_or(param);
    name.starts_with("utm_") || matches!(name, "fbclid" | "gclid" | "igsh" | "igshid")
}

/// The same video has many addresses there.
fn youtube_id<'a>(host: &str, tail: &'a str) -> Option<&'a str> {
    let host = ["www.", "m.", "music."].iter().find_map(|p| host.strip_prefix(p)).unwrap_or(host);
    let tail = tail.split('#').next().unwrap_or(tail);
    let (path, query) = tail.split_once('?').unwrap_or((tail, ""));
    let mut parts = path.trim_matches('/').split('/');
    let id = match (host, parts.next()) {
        ("youtu.be", id) => id,
        ("youtube.com", Some("watch")) => query.split('&').find_map(|p| p.strip_prefix("v=")),
        ("youtube.com" | "youtube-nocookie.com", Some("shorts" | "embed" | "live" | "v")) => parts.next(),
        _ => None,
    }?;
    let valid = id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    valid.then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn different_links_to_the_same_thing() {
        let same = |a: &str, b: &str| assert_eq!(address(a), address(b));
        let video = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
        same(video, "https://youtu.be/dQw4w9WgXcQ?si=abc&t=10");
        same(video, "https://m.youtube.com/watch?list=PL1&v=dQw4w9WgXcQ#x");
        same(video, "http://youtube.com/shorts/dQw4w9WgXcQ/");
        same("https://E.com", "https://e.com/");
        same("https://e.com/a.zip?id=1", "https://e.com/a.zip?utm_source=x&id=1&fbclid=2");
        same("magnet:?xt=urn:btih:ABCDEF&dn=one", "magnet:?dn=two&xt=urn:btih:abcdef");
    }

    #[test]
    fn different_things() {
        let differ = |a: &str, b: &str| assert_ne!(address(a), address(b));
        differ("https://youtu.be/dQw4w9WgXcQ", "https://youtu.be/aqz-KE-bpKQ");
        // A playlist is not the video, and not another playlist.
        differ("https://youtube.com/playlist?list=PL1", "https://youtube.com/playlist?list=PL2");
        differ("https://e.com/a?id=1", "https://e.com/a?id=2");
        differ("https://e.com/A.zip", "https://e.com/a.zip");
        differ("https://mega.nz/#!one", "https://mega.nz/#!two");
        differ("https://notyoutu.be/dQw4w9WgXcQ", "https://youtu.be/dQw4w9WgXcQ");
        differ("C:/a.torrent", "C:/b.torrent");
    }
}
