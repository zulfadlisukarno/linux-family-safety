//! Web push: tell parents' phones when a child asks for time.
//!
//! A parent's browser subscribes with the hub's VAPID public key and gets an
//! endpoint at its push service (Google's for Chrome, Apple's for Safari,
//! Mozilla's for Firefox). The hub encrypts each message for that browser
//! (RFC 8291), so the push service only relays bytes it can't read.

use crate::{db, AppState};
use base64ct::{Base64UrlUnpadded, Encoding};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use web_push_native::jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair};
use web_push_native::{p256, Auth, WebPushBuilder};

/// A request nobody answers within this long is stale: don't deliver it later.
const TTL: Duration = Duration::from_secs(5 * 60);
/// Identifies the hub to push services (RFC 8292 `sub`).
const CONTACT: &str = "https://github.com/zulfadlisukarno/linux-family-safety";

/// Sends one HTTP request to a push service; returns the status code.
/// A trait so tests can record pushes instead of sending them.
pub trait Transport: Send + Sync {
    fn send(
        &self,
        req: http::Request<Vec<u8>>,
    ) -> Pin<Box<dyn Future<Output = Result<u16, String>> + Send + '_>>;
}

/// The real transport: HTTPS with the usual public certificate authorities.
pub struct Https(
    hyper_util::client::legacy::Client<
        hyper_rustls::HttpsConnector<hyper_util::client::legacy::connect::HttpConnector>,
        http_body_util::Full<hyper::body::Bytes>,
    >,
);

#[allow(deprecated)] // see the note where the hub installs ring as the default provider
fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

impl Https {
    pub fn new() -> Self {
        let connector = hyper_rustls::HttpsConnectorBuilder::new()
            // ring rather than aws-lc-rs: it cross-compiles for the Raspberry Pi without cmake.
            .with_provider_and_webpki_roots(ring_provider())
            .expect("ring supports the default protocol versions")
            .https_only()
            .enable_http1()
            .enable_http2()
            .build();
        Self(
            hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
                .build(connector),
        )
    }
}

impl Default for Https {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for Https {
    fn send(
        &self,
        req: http::Request<Vec<u8>>,
    ) -> Pin<Box<dyn Future<Output = Result<u16, String>> + Send + '_>> {
        Box::pin(async move {
            let (parts, body) = req.into_parts();
            let req = http::Request::from_parts(parts, http_body_util::Full::from(body));
            match tokio::time::timeout(Duration::from_secs(15), self.0.request(req)).await {
                Ok(Ok(res)) => Ok(res.status().as_u16()),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("timed out".into()),
            }
        })
    }
}

pub struct Pusher {
    key: ES256KeyPair,
    /// The public key browsers subscribe with (uncompressed P-256, base64url).
    pub public_key: String,
    transport: Box<dyn Transport>,
}

impl Pusher {
    /// Load the hub's VAPID key from the database, or create it.
    pub async fn load(db: &db::Db, transport: Box<dyn Transport>) -> Result<Self, String> {
        let key = match db::get_setting(db, "vapid_private")
            .await
            .map_err(|e| e.to_string())?
        {
            Some(b64) => Base64UrlUnpadded::decode_vec(&b64)
                .map_err(|e| e.to_string())
                .and_then(|b| ES256KeyPair::from_bytes(&b).map_err(|e| e.to_string()))?,
            None => {
                let kp = ES256KeyPair::generate();
                db::set_setting(
                    db,
                    "vapid_private",
                    Some(&Base64UrlUnpadded::encode_string(&kp.to_bytes())),
                )
                .await
                .map_err(|e| e.to_string())?;
                kp
            }
        };
        let public_key = Base64UrlUnpadded::encode_string(
            &key.public_key().public_key().to_bytes_uncompressed(),
        );
        Ok(Self {
            key,
            public_key,
            transport,
        })
    }

    /// Send `msg` to one subscription. Returns false if the subscription is
    /// gone for good (the browser unsubscribed or was reset).
    async fn send_one(&self, sub: &db::PushSubscription, msg: &PushMessage) -> bool {
        let built = (|| -> Result<_, String> {
            let endpoint: http::Uri = sub.endpoint.parse().map_err(|e| format!("{e}"))?;
            let ua_public = p256::PublicKey::from_sec1_bytes(
                &Base64UrlUnpadded::decode_vec(&sub.p256dh).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            let auth = Auth::try_from(
                &*Base64UrlUnpadded::decode_vec(&sub.auth).map_err(|e| e.to_string())?,
            )
            .map_err(|e| format!("{e:?}"))?;
            let body = serde_json::to_vec(msg).map_err(|e| e.to_string())?;
            WebPushBuilder::new(endpoint, ua_public, auth)
                .with_valid_duration(TTL)
                .with_vapid(&self.key, CONTACT)
                .build(body)
                .map_err(|e| format!("{e:?}"))
        })();
        let mut req = match built {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("push subscription {} is unusable: {e}", sub.id);
                return false;
            }
        };
        // Ask push services to deliver at once, even to a phone saving battery.
        req.headers_mut()
            .insert("Urgency", http::HeaderValue::from_static("high"));
        match self.transport.send(req).await {
            Ok(s) if (200..300).contains(&s) => true,
            Ok(404 | 410) => false,
            Ok(s) => {
                tracing::warn!("push to subscription {} failed: HTTP {s}", sub.id);
                true
            }
            Err(e) => {
                tracing::warn!("push to subscription {} failed: {e}", sub.id);
                true
            }
        }
    }

    /// Send `msg` to every subscription (of one parent, if given), and forget
    /// subscriptions the push service says are gone.
    pub async fn send_all(&self, db: &db::Db, parent: Option<i64>, msg: &PushMessage) -> usize {
        let subs = match db::push_subscriptions(db, parent).await {
            Ok(s) => s,
            Err(e) => {
                tracing::error!("push: {e}");
                return 0;
            }
        };
        let mut sent = 0;
        for sub in &subs {
            if self.send_one(sub, msg).await {
                sent += 1;
            } else {
                tracing::info!("forgetting push subscription {} ({})", sub.id, sub.label);
                let _ = db::delete_push_subscription(db, sub.id).await;
            }
        }
        sent
    }
}

/// What the service worker gets (see `static/sw.js`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct PushMessage {
    pub title: String,
    pub body: String,
    /// Replaces an earlier notification with the same tag.
    pub tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<i64>,
    /// The time the quick "approve" button gives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
}

fn label(minutes: u32) -> String {
    match minutes {
        60 => "1 hour".into(),
        m if m % 60 == 0 => format!("{} hours", m / 60),
        m => format!("{m} min"),
    }
}

/// The notification for a new request.
pub fn request_message(
    request_id: i64,
    child: &str,
    device: &str,
    asked_minutes: Option<u32>,
) -> PushMessage {
    let (body, minutes) = match asked_minutes {
        Some(m) => (
            format!("{child} asks for {} more on {device}.", label(m)),
            m,
        ),
        None => (format!("{child} wants to use {device}."), 30),
    };
    PushMessage {
        title: format!("{child} asks for time"),
        body,
        tag: format!("request-{request_id}"),
        request_id: Some(request_id),
        minutes: Some(minutes),
    }
}

/// Tell parents about a new request, in the background.
pub fn announce_request(st: &AppState, request_id: i64) {
    let Some(pusher) = st.pusher.clone() else {
        return;
    };
    let db = st.db.clone();
    tokio::spawn(async move {
        let Ok(Some(r)) = db::pending_request(&db, request_id).await else {
            return;
        };
        let msg = request_message(
            r.id,
            &r.child_name,
            &r.device_name,
            r.asked_minutes.and_then(|m| u32::try_from(m).ok()),
        );
        let n = pusher.send_all(&db, None, &msg).await;
        tracing::debug!("request {request_id}: pushed to {n} device(s)");
    });
}

/// The children's names for a computer's `logged_in` list.
pub async fn child_names(db: &db::Db, logged_in: &str) -> String {
    let mut names = Vec::new();
    for u in logged_in.split(',').filter(|u| !u.is_empty()) {
        match db::child_by_username(db, u).await {
            Ok(Some(c)) => names.push(c.display_name),
            _ => names.push(u.to_owned()),
        }
    }
    match names.len() {
        0 => String::new(),
        1 => names.remove(0),
        _ => {
            let last = names.pop().unwrap_or_default();
            format!("{} and {last}", names.join(", "))
        }
    }
}

pub fn quiet_message(device_id: i64, device: &str, children: &str) -> PushMessage {
    PushMessage {
        title: format!("{device} stopped reporting"),
        body: format!(
            "{children} was using it. It may have lost its network, or Family Safety was stopped. Time already given still runs out there."
        ),
        tag: format!("quiet-{device_id}"),
        request_id: None,
        minutes: None,
    }
}

/// Tell parents a computer in use stopped reporting.
pub async fn announce_quiet(st: &AppState, dev: &db::Device) {
    let Some(pusher) = st.pusher.clone() else {
        return;
    };
    let who = child_names(&st.db, &dev.logged_in).await;
    let msg = quiet_message(dev.id, &dev.name, &who);
    pusher.send_all(&st.db, None, &msg).await;
}

pub type SharedPusher = Option<Arc<Pusher>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages() {
        let m = request_message(7, "Aisyah", "Study PC", None);
        assert_eq!(m.body, "Aisyah wants to use Study PC.");
        assert_eq!(m.minutes, Some(30));
        assert_eq!(m.tag, "request-7");
        let m = request_message(8, "Aisyah", "Study PC", Some(60));
        assert_eq!(m.body, "Aisyah asks for 1 hour more on Study PC.");
        assert_eq!(m.minutes, Some(60));
    }
}
