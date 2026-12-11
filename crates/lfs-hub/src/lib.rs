//! Linux Family Safety parent hub.
//!
//! Serves the parents' web app and the API that children's computers use to
//! ask for time. Runs on any always-on Linux machine at home.

pub mod api;
pub mod auth;
pub mod certs;
pub mod db;
pub mod pair;
pub mod push;
pub mod util;
pub mod web;

use axum::Router;
use std::sync::Arc;
use tokio::sync::watch;

/// Choices shown to parents, in minutes.
pub const TIME_CHOICES_MIN: [u32; 5] = lfs_proto::TIME_CHOICES_MIN;
pub const MAX_GRANT_MIN: u32 = lfs_proto::MAX_GRANT_MIN;

#[derive(Clone)]
pub struct AppState {
    pub db: db::Db,
    /// Bumped whenever requests or grants change, to wake waiting computers
    /// and refresh dashboards.
    pub changed: Arc<watch::Sender<u64>>,
    pub throttle: Arc<auth::Throttle>,
    /// Where to write the first-run setup code, if anywhere.
    pub setup_code_file: Option<std::path::PathBuf>,
    /// The hub's CA certificate (DER) and its SHA-256 fingerprint.
    pub ca_der: Arc<Vec<u8>>,
    pub ca_fingerprint: String,
    pub pairings: Arc<pair::Sessions>,
    /// Sends phone notifications; `None` until set up (and in most tests).
    pub pusher: push::SharedPusher,
}

impl AppState {
    pub fn new(db: db::Db, ca_der: Vec<u8>) -> Self {
        Self {
            db,
            changed: Arc::new(watch::channel(0).0),
            throttle: Arc::new(auth::Throttle::default()),
            setup_code_file: None,
            ca_fingerprint: lfs_net::fingerprint(&ca_der),
            ca_der: Arc::new(ca_der),
            pairings: Arc::new(pair::Sessions::default()),
            pusher: None,
        }
    }

    pub fn notify(&self) {
        self.changed.send_modify(|v| *v = v.wrapping_add(1));
    }
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .merge(web::routes())
        .nest("/api/v1/device", api::routes())
        .nest("/api/v1/pair", pair::routes())
        .layer(axum::middleware::from_fn(auth::same_origin))
        .layer(axum::middleware::from_fn(web::security_headers))
        .with_state(state)
}

/// Create the first-run setup code if no parent exists yet. Returns it.
pub async fn ensure_setup_code(state: &AppState) -> Result<Option<String>, sqlx::Error> {
    if db::parent_count(&state.db).await? > 0 {
        return Ok(None);
    }
    let code = match db::get_setting(&state.db, "setup_code").await? {
        Some(c) => c,
        None => {
            let c = util::random_digits(8);
            db::set_setting(&state.db, "setup_code", Some(&c)).await?;
            c
        }
    };
    if let Some(f) = &state.setup_code_file {
        if let Err(e) = write_private(f, &code) {
            tracing::warn!("could not write setup code to {}: {e}", f.display());
        }
    }
    Ok(Some(code))
}

fn write_private(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    writeln!(f, "{contents}")
}

/// The plain-HTTP site on port 8080: lets parents download the CA
/// certificate before their browser trusts the hub, and sends everything
/// else to HTTPS.
///
/// `/ca.crt` is DER, which phones want; `/ca.pem` is the same certificate for
/// tools such as `curl --cacert`.
pub fn http_app(state: AppState, https_port: u16) -> Router {
    use axum::extract::Request;
    use axum::http::header;
    use axum::response::{IntoResponse, Redirect};
    use axum::routing::get;
    Router::new()
        .route(
            "/ca.crt",
            get(
                |axum::extract::State(st): axum::extract::State<AppState>| async move {
                    (
                        [
                            (header::CONTENT_TYPE, "application/x-x509-ca-cert"),
                            (
                                header::CONTENT_DISPOSITION,
                                "attachment; filename=\"family-safety-hub.crt\"",
                            ),
                        ],
                        st.ca_der.as_ref().clone(),
                    )
                },
            ),
        )
        .route(
            "/ca.pem",
            get(
                |axum::extract::State(st): axum::extract::State<AppState>| async move {
                    (
                        [(header::CONTENT_TYPE, "application/x-pem-file")],
                        ca_pem(&st.ca_der),
                    )
                },
            ),
        )
        .fallback(move |req: Request| async move {
            let host = req
                .headers()
                .get(header::HOST)
                .and_then(|h| h.to_str().ok())
                .map(|h| {
                    h.rsplit_once(':')
                        .map(|(h, _)| h)
                        .unwrap_or(h)
                        .trim_start_matches('[')
                        .trim_end_matches(']')
                })
                .filter(|h| {
                    !h.is_empty()
                        && h.chars()
                            .all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))
                })
                .unwrap_or("localhost")
                .to_owned();
            let host = if host.contains(':') {
                format!("[{host}]")
            } else {
                host
            };
            if req.uri().path() == "/" {
                web::certificate_help(&host, https_port).into_response()
            } else {
                Redirect::temporary(&format!("https://{host}:{https_port}{}", req.uri().path()))
                    .into_response()
            }
        })
        .layer(axum::middleware::from_fn(web::security_headers))
        .with_state(state)
}

/// Background housekeeping: drop requests whose computer went away, and tell
/// parents when a computer in use stops reporting.
pub async fn housekeeping(state: AppState) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(10));
    loop {
        tick.tick().await;
        match db::expire_stale(&state.db).await {
            Ok(n) if n > 0 => state.notify(),
            Ok(_) => {}
            Err(e) => tracing::warn!("housekeeping: {e}"),
        }
        let before = util::now() - db::QUIET_AFTER_SECS;
        match db::take_new_quiet(&state.db, before).await {
            Ok(list) => {
                for dev in list {
                    tracing::warn!(
                        "{} stopped reporting while {} was logged in",
                        dev.name,
                        dev.logged_in
                    );
                    state.notify();
                    let st = state.clone();
                    tokio::spawn(async move { push::announce_quiet(&st, &dev).await });
                }
            }
            Err(e) => tracing::warn!("housekeeping: {e}"),
        }
    }
}

/// The CA certificate in PEM form.
pub fn ca_pem(der: &[u8]) -> String {
    let b = lfs_net::b64(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}
