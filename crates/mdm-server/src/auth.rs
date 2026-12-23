//! Who may talk to the API.
//!
//! The server listens on loopback, but every web page the user visits can send
//! requests there too. Three checks keep them out:
//!
//! 1. `Host` must name this machine (stops DNS rebinding).
//! 2. A browser `Origin`, when present, must be our own UI or an extension.
//! 3. Every `/api` route needs the per-install token. The UI finds it in its
//!    own page and the extension fetches it from `/api/pair`; other sites can
//!    read neither, as no CORS headers are ever sent.
//!
//! When the user binds to a LAN address, anyone could load the page, so the
//! token is not handed out: the UI asks for it (it is in `api.token`).

use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// WebSocket subprotocol: `["mdm", "<token>"]`. Browsers cannot set headers
/// on WebSockets, and a query string would end up in logs.
pub const WS_PROTOCOL: &str = "mdm";

/// Needs a valid Host and Origin but no token.
const PUBLIC_API: [&str; 2] = ["/api/health", "/api/pair"];

pub struct Access {
    token: String,
    /// Listening on loopback only.
    local_only: bool,
}

impl Access {
    pub fn new(token: String, bound_to: IpAddr) -> Arc<Access> {
        Arc::new(Access { token, local_only: bound_to.is_loopback() })
    }

    /// The token, if whoever can reach the server may have it.
    pub fn public_token(&self) -> Option<&str> {
        self.local_only.then_some(self.token.as_str())
    }

    fn host_ok(&self, headers: &HeaderMap) -> bool {
        let Some(host) = header_str(headers, header::HOST) else { return false };
        let name = host_name(host);
        if name.eq_ignore_ascii_case("localhost") {
            return true;
        }
        // Rebinding attacks need a DNS name, so an IP address is always honest.
        match name.parse::<IpAddr>() {
            Ok(ip) => ip.is_loopback() || !self.local_only,
            Err(_) => false,
        }
    }

    fn token_ok(&self, headers: &HeaderMap) -> bool {
        let bearer = header_str(headers, header::AUTHORIZATION).and_then(|v| v.strip_prefix("Bearer "));
        let ws = header_str(headers, header::SEC_WEBSOCKET_PROTOCOL)
            .and_then(|v| v.split(',').map(str::trim).find(|p| *p != WS_PROTOCOL));
        bearer.or(ws).is_some_and(|given| same(given.as_bytes(), self.token.as_bytes()))
    }
}

fn header_str(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}

/// `127.0.0.1:5757` -> `127.0.0.1`, `[::1]:5757` -> `::1`.
fn host_name(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    host.split(':').next().unwrap_or("")
}

fn origin_ok(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else { return true };
    let Ok(origin) = origin.to_str() else { return false };
    if origin.starts_with("chrome-extension://") || origin.starts_with("moz-extension://") {
        return true;
    }
    header_str(headers, header::HOST).is_some_and(|host| origin == format!("http://{host}"))
}

/// Comparison time does not depend on where the first difference is.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub async fn guard(State(access): State<Arc<Access>>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let path = req.uri().path();
    let is_api = path.starts_with("/api/");
    if !access.host_ok(headers) {
        return (StatusCode::FORBIDDEN, "unexpected Host").into_response();
    }
    if is_api && !origin_ok(headers) {
        return (StatusCode::FORBIDDEN, "this site may not use mDm").into_response();
    }
    if is_api && !PUBLIC_API.contains(&path) && !access.token_ok(headers) {
        return (StatusCode::UNAUTHORIZED, "missing or wrong mDm access token").into_response();
    }

    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        pairs.iter().map(|(k, v)| (k.parse().unwrap(), v.parse().unwrap())).collect::<HeaderMap>()
    }

    #[test]
    fn only_local_hosts_are_accepted() {
        let local = Access::new("t".into(), "127.0.0.1".parse().unwrap());
        for ok in ["127.0.0.1:5757", "localhost:5757", "LOCALHOST", "[::1]:5757"] {
            assert!(local.host_ok(&headers(&[("host", ok)])), "{ok}");
        }
        for bad in ["evil.com", "127.0.0.1.evil.com:5757", "localhost.evil.com", "192.168.1.5:5757", ""] {
            assert!(!local.host_ok(&headers(&[("host", bad)])), "{bad}");
        }
        assert!(!local.host_ok(&HeaderMap::new()));

        let lan = Access::new("t".into(), "0.0.0.0".parse().unwrap());
        assert!(lan.host_ok(&headers(&[("host", "192.168.1.5:5757")])));
        assert!(!lan.host_ok(&headers(&[("host", "evil.com:5757")])));
        assert_eq!(lan.public_token(), None);
        assert_eq!(local.public_token(), Some("t"));
    }

    #[test]
    fn origins() {
        let with = |origin: &str| origin_ok(&headers(&[("host", "127.0.0.1:5757"), ("origin", origin)]));
        assert!(with("http://127.0.0.1:5757"));
        assert!(with("chrome-extension://abcdef"));
        for bad in ["https://evil.com", "http://127.0.0.1:8000", "http://localhost:5757", "null"] {
            assert!(!with(bad), "{bad}");
        }
        assert!(origin_ok(&HeaderMap::new()), "CLI clients send none");
    }

    #[test]
    fn token_comparison() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"ab"));
        assert!(!same(b"", b"a"));
    }
}
