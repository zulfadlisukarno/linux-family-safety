//! Parent sign-in: sessions, the current-parent extractor, login throttling
//! and a same-origin check that stops other sites from posting forms here.

use crate::{db, AppState};
use axum::extract::{FromRequestParts, Request};
use axum::http::{header, request::Parts, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const COOKIE: &str = "lfs_session";

/// The signed-in parent. Pages that take this redirect to sign-in otherwise.
pub struct CurrentParent(pub db::Parent);

impl FromRequestParts<AppState> for CurrentParent {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(token) = session_token(&parts.headers) {
            match db::parent_for_session(&state.db, &token).await {
                Ok(Some(p)) => return Ok(CurrentParent(p)),
                Ok(None) => {}
                Err(e) => {
                    tracing::error!("session lookup: {e}");
                    return Err(StatusCode::INTERNAL_SERVER_ERROR.into_response());
                }
            }
        }
        let to = match db::parent_count(&state.db).await {
            Ok(0) => "/setup",
            _ => "/login",
        };
        Err(Redirect::to(to).into_response())
    }
}

pub fn session_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.to_owned())
        .filter(|v| !v.is_empty() && v.len() <= 128)
}

pub fn session_cookie(token: &str) -> String {
    // `Secure`: the hub also serves plain HTTP (port 8080, for the certificate),
    // and browsers don't keep cookies apart by port.
    format!(
        "{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={}",
        db::SESSION_SECS
    )
}

pub fn clear_cookie() -> String {
    format!("{COOKIE}=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0")
}

/// Refuse form posts that come from another site. Browsers always send
/// `Origin` on cross-site POSTs, so a mismatch means someone else's page.
pub async fn same_origin(req: Request, next: Next) -> Response {
    let unsafe_method = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    let is_api = req.uri().path().starts_with("/api/");
    // HTTP/2 has no Host header: the host is in the request's authority.
    let authority = req.uri().authority().map(|a| a.as_str().to_owned());
    if unsafe_method && !is_api && !origin_matches(req.headers(), authority.as_deref()) {
        return (
            StatusCode::FORBIDDEN,
            "Request blocked: it did not come from this hub's own pages.",
        )
            .into_response();
    }
    next.run(req).await
}

fn origin_matches(h: &HeaderMap, authority: Option<&str>) -> bool {
    let Some(host) = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .or(authority)
    else {
        return false;
    };
    let from = h
        .get(header::ORIGIN)
        .or_else(|| h.get(header::REFERER))
        .and_then(|v| v.to_str().ok());
    let Some(from) = from else { return false };
    // "http://host:port" or "http://host:port/path"
    let rest = from.split_once("://").map(|(_, r)| r).unwrap_or("");
    let origin_host = rest.split('/').next().unwrap_or("");
    !origin_host.is_empty() && origin_host.eq_ignore_ascii_case(host)
}

/// Slows down passphrase guessing: after 5 failures for a user name,
/// further attempts are refused for 5 minutes.
#[derive(Default)]
pub struct Throttle {
    failures: Mutex<HashMap<String, (u32, Instant)>>,
}

const MAX_FAILURES: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(300);

impl Throttle {
    pub fn locked(&self, user: &str) -> bool {
        let mut m = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        match m.get(user) {
            Some((n, since)) if *n >= MAX_FAILURES && since.elapsed() < LOCKOUT => true,
            Some((_, since)) if since.elapsed() >= LOCKOUT => {
                m.remove(user);
                false
            }
            _ => false,
        }
    }

    pub fn failed(&self, user: &str) {
        let mut m = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        if m.len() > 10_000 {
            m.clear(); // don't let random names grow memory without limit
        }
        let e = m.entry(user.to_owned()).or_insert((0, Instant::now()));
        e.0 += 1;
        e.1 = Instant::now();
    }

    pub fn succeeded(&self, user: &str) {
        self.failures
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(user);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn origin_check() {
        let ok = |pairs: &[(&'static str, &str)], auth: Option<&str>| {
            origin_matches(&headers(pairs), auth)
        };
        assert!(ok(
            &[("host", "hub:8080"), ("origin", "http://hub:8080")],
            None
        ));
        assert!(ok(
            &[
                ("host", "hub:8080"),
                ("referer", "http://hub:8080/children")
            ],
            None
        ));
        assert!(!ok(
            &[("host", "hub:8080"), ("origin", "http://evil.example")],
            None
        ));
        assert!(!ok(
            &[
                ("host", "hub:8080"),
                ("origin", "http://hub:8080.evil.example")
            ],
            None
        ));
        assert!(!ok(&[("host", "hub:8080")], None));
        assert!(!ok(&[("host", "hub:8080"), ("origin", "null")], None));
        // HTTP/2 has no Host header; the authority carries the host.
        assert!(ok(&[("origin", "https://hub:8443")], Some("hub:8443")));
        assert!(!ok(&[("origin", "https://evil:8443")], Some("hub:8443")));
        assert!(!ok(&[("origin", "https://hub:8443")], None));
    }

    #[test]
    fn cookie_parsing() {
        let h = headers(&[("cookie", "a=1; lfs_session=abc; b=2")]);
        assert_eq!(session_token(&h).as_deref(), Some("abc"));
        assert_eq!(session_token(&headers(&[("cookie", "lfs_session=")])), None);
    }

    #[test]
    fn throttle_locks_after_failures() {
        let t = Throttle::default();
        for _ in 0..4 {
            t.failed("mum");
        }
        assert!(!t.locked("mum"));
        t.failed("mum");
        assert!(t.locked("mum"));
        assert!(!t.locked("dad"));
        t.succeeded("mum");
        assert!(!t.locked("mum"));
    }
}
