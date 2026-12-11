//! API for children's computers (the agent). JSON over HTTPS.
//!
//! A computer proves who it is with the bearer key it got when it was paired.
//!
//! - `POST /api/v1/device/login` `{"child": "kid", "service": "gdm-password"}`
//!   → `granted` (with `remaining_secs`), `pending` (with `request_id`) or `unknown_child`
//! - `POST /api/v1/device/more` `{"child": "kid", "minutes": 30}` → the child asks for
//!   more time from their desktop: `pending` (with `request_id`) or `unknown_child`
//! - `GET /api/v1/device/requests/{id}?wait=20` → waits up to `wait` seconds for an answer
//! - `POST /api/v1/device/requests/{id}/cancel` → the child gave up waiting
//! - `GET /api/v1/device/grants` → time left for every child, for enforcement
//! - `POST /api/v1/device/local-grant` `{"child": "kid", "remaining_secs": 900}` → time a
//!   parent approved on the computer while the hub was out of reach; the hub keeps the later end
//! - `POST /api/v1/device/status` `{"logged_in": ["kid"], "clock": 1765500000}` → every
//!   sync: who is logged in and the computer's clock. `stopping: true` when it shuts down,
//!   `recovery_password` once, when the hub asks for it. Answers `{"now", "want_recovery_password"}`
//! - `GET /api/v1/device/offline` → what to do when the hub can't be reached: this
//!   computer's secret for parent codes and each child's rule

use crate::{db, AppState};
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::{header, request::Parts, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/login", post(login))
        .route("/more", post(more_time))
        .route("/requests/{id}", get(wait_request))
        .route("/requests/{id}/cancel", post(cancel_request))
        .route("/grants", get(grants))
        .route("/local-grant", post(local_grant))
        .route("/offline", get(offline))
        .route("/status", post(status))
}

#[derive(Deserialize)]
pub struct StatusBody {
    #[serde(default)]
    pub logged_in: Vec<String>,
    /// The computer's clock, Unix seconds.
    pub clock: i64,
    /// The agent is stopping (the computer shuts down): nobody is logged in any more.
    #[serde(default)]
    pub stopping: bool,
    #[serde(default)]
    pub recovery_password: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct StatusReply {
    /// The hub's clock, Unix seconds.
    pub now: i64,
    /// Send `recovery_password` next time: the hub doesn't have it.
    pub want_recovery_password: bool,
}

async fn status(
    State(st): State<AppState>,
    CurrentDevice(dev): CurrentDevice,
    Json(b): Json<StatusBody>,
) -> Result<Json<StatusReply>, Response> {
    if b.logged_in.len() > 64 || !b.logged_in.iter().all(|u| lfs_proto::is_valid_username(u)) {
        return Err(api_error(StatusCode::BAD_REQUEST, "bad logged_in"));
    }
    let recovery = b.recovery_password.as_deref().map(str::trim);
    if recovery.is_some_and(|p| p.is_empty() || p.len() > 128 || p.chars().any(char::is_control)) {
        return Err(api_error(StatusCode::BAD_REQUEST, "bad recovery_password"));
    }
    let now = crate::util::now();
    let mut users = if b.stopping { Vec::new() } else { b.logged_in };
    users.sort();
    users.dedup();
    let had_users = !dev.logged_in.is_empty();
    db::report_status(
        &st.db,
        dev.id,
        &users.join(","),
        b.clock.saturating_sub(now),
        recovery,
    )
    .await
    .map_err(internal)?;
    if had_users || !users.is_empty() {
        // The home page shows computers in use that stop reporting.
        st.notify();
    }
    let want = !dev.has_recovery_password && recovery.is_none();
    Ok(Json(StatusReply {
        now,
        want_recovery_password: want,
    }))
}

/// What a computer does when it can't reach the hub.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct OfflineSettings {
    /// This computer's secret for parent codes (TOTP), base32.
    pub code_secret: String,
    pub children: Vec<OfflineRule>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct OfflineRule {
    pub child: String,
    /// `code`, `daily` or `block`.
    pub mode: String,
    pub minutes: u32,
}

async fn offline(
    State(st): State<AppState>,
    CurrentDevice(dev): CurrentDevice,
) -> Result<Json<OfflineSettings>, Response> {
    let secret = db::code_secret(&st.db, dev.id)
        .await
        .map_err(internal)?
        .ok_or_else(|| api_error(StatusCode::UNAUTHORIZED, "unknown device"))?;
    let children = db::children(&st.db)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|c| OfflineRule {
            child: c.username,
            mode: c.offline_mode,
            minutes: c
                .offline_minutes
                .clamp(1, i64::from(lfs_proto::MAX_GRANT_MIN)) as u32,
        })
        .collect();
    Ok(Json(OfflineSettings {
        code_secret: lfs_net::totp::to_base32(&secret),
        children,
    }))
}

/// The computer making the call.
pub struct CurrentDevice(pub db::Device);

impl FromRequestParts<AppState> for CurrentDevice {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|t| !t.is_empty() && t.len() <= 128);
        let Some(token) = token else {
            return Err(api_error(StatusCode::UNAUTHORIZED, "missing device token"));
        };
        match db::device_for_token(&state.db, token).await {
            Ok(Some(d)) => Ok(CurrentDevice(d)),
            Ok(None) => Err(api_error(StatusCode::UNAUTHORIZED, "unknown device token")),
            Err(e) => Err(internal(e)),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LoginReply {
    Granted {
        remaining_secs: i64,
    },
    Pending {
        request_id: i64,
    },
    Denied,
    Cancelled,
    Expired,
    /// The hub has no child with this user name.
    UnknownChild,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct GrantEntry {
    pub child: String,
    pub remaining_secs: i64,
}

#[derive(Deserialize)]
pub struct LoginBody {
    pub child: String,
    #[serde(default)]
    pub service: String,
}

#[derive(Deserialize)]
pub struct MoreBody {
    pub child: String,
    pub minutes: u32,
}

#[derive(Deserialize)]
pub struct WaitQuery {
    #[serde(default)]
    pub wait: u64,
}

fn api_error(code: StatusCode, msg: &str) -> Response {
    (code, Json(serde_json::json!({ "error": msg }))).into_response()
}

fn internal(e: sqlx::Error) -> Response {
    tracing::error!("api: {e}");
    api_error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

async fn login(
    State(st): State<AppState>,
    CurrentDevice(dev): CurrentDevice,
    Json(body): Json<LoginBody>,
) -> Result<Json<LoginReply>, Response> {
    if !lfs_proto::is_valid_username(&body.child) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "invalid child user name",
        ));
    }
    let service: String = body
        .service
        .chars()
        .filter(|c| c.is_ascii_graphic())
        .take(32)
        .collect();
    let Some(child) = db::child_by_username(&st.db, &body.child)
        .await
        .map_err(internal)?
    else {
        return Ok(Json(LoginReply::UnknownChild));
    };
    if let Some(secs) = db::remaining(&st.db, child.id).await.map_err(internal)? {
        return Ok(Json(LoginReply::Granted {
            remaining_secs: secs,
        }));
    }
    let (id, created) = db::open_request(&st.db, child.id, dev.id, &service, None)
        .await
        .map_err(internal)?;
    if created {
        crate::push::announce_request(&st, id);
    }
    tracing::info!("{} asks for time on {}", child.username, dev.name);
    st.notify();
    Ok(Json(LoginReply::Pending { request_id: id }))
}

async fn more_time(
    State(st): State<AppState>,
    CurrentDevice(dev): CurrentDevice,
    Json(body): Json<MoreBody>,
) -> Result<Json<LoginReply>, Response> {
    if !lfs_proto::is_valid_username(&body.child) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "invalid child user name",
        ));
    }
    if body.minutes == 0 || body.minutes > lfs_proto::MAX_GRANT_MIN {
        return Err(api_error(StatusCode::BAD_REQUEST, "invalid minutes"));
    }
    let Some(child) = db::child_by_username(&st.db, &body.child)
        .await
        .map_err(internal)?
    else {
        return Ok(Json(LoginReply::UnknownChild));
    };
    let (id, created) = db::open_request(&st.db, child.id, dev.id, "more-time", Some(body.minutes))
        .await
        .map_err(internal)?;
    if created {
        crate::push::announce_request(&st, id);
    }
    tracing::info!(
        "{} asks for {} more minutes on {}",
        child.username,
        body.minutes,
        dev.name
    );
    st.notify();
    Ok(Json(LoginReply::Pending { request_id: id }))
}

async fn status_of(st: &AppState, req: &db::RequestRow) -> Result<LoginReply, Response> {
    Ok(match req.status.as_str() {
        "approved" => match db::remaining(&st.db, req.child_id)
            .await
            .map_err(internal)?
        {
            Some(s) => LoginReply::Granted { remaining_secs: s },
            None => LoginReply::Expired, // approved, but the time has run out since
        },
        "denied" => LoginReply::Denied,
        "cancelled" => LoginReply::Cancelled,
        "expired" => LoginReply::Expired,
        _ => LoginReply::Pending { request_id: req.id },
    })
}

async fn wait_request(
    State(st): State<AppState>,
    CurrentDevice(dev): CurrentDevice,
    Path(id): Path<i64>,
    Query(q): Query<WaitQuery>,
) -> Result<Json<LoginReply>, Response> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(q.wait.min(30));
    let mut rx = st.changed.subscribe();
    loop {
        let req = match db::request(&st.db, id).await.map_err(internal)? {
            Some(r) if r.device_id == dev.id => r,
            _ => return Err(api_error(StatusCode::NOT_FOUND, "no such request")),
        };
        let reply = status_of(&st, &req).await?;
        if !matches!(reply, LoginReply::Pending { .. }) {
            return Ok(Json(reply));
        }
        db::touch_request(&st.db, id).await.map_err(internal)?;
        match tokio::time::timeout_at(deadline, rx.changed()).await {
            Ok(Ok(())) => continue,
            _ => return Ok(Json(reply)),
        }
    }
}

async fn cancel_request(
    State(st): State<AppState>,
    CurrentDevice(dev): CurrentDevice,
    Path(id): Path<i64>,
) -> Result<StatusCode, Response> {
    match db::request(&st.db, id).await.map_err(internal)? {
        Some(r) if r.device_id == dev.id => {
            db::cancel_request(&st.db, id).await.map_err(internal)?;
            st.notify();
            Ok(StatusCode::NO_CONTENT)
        }
        _ => Err(api_error(StatusCode::NOT_FOUND, "no such request")),
    }
}

#[derive(Deserialize)]
pub struct LocalGrantBody {
    pub child: String,
    pub remaining_secs: i64,
}

async fn local_grant(
    State(st): State<AppState>,
    CurrentDevice(dev): CurrentDevice,
    Json(body): Json<LocalGrantBody>,
) -> Result<Json<LoginReply>, Response> {
    if !lfs_proto::is_valid_username(&body.child) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "invalid child user name",
        ));
    }
    let max = i64::from(lfs_proto::MAX_GRANT_MIN) * 60;
    if !(1..=max).contains(&body.remaining_secs) {
        return Err(api_error(StatusCode::BAD_REQUEST, "invalid remaining_secs"));
    }
    let Some(child) = db::child_by_username(&st.db, &body.child)
        .await
        .map_err(internal)?
    else {
        return Ok(Json(LoginReply::UnknownChild));
    };
    let left = db::report_local_grant(&st.db, child.id, body.remaining_secs)
        .await
        .map_err(internal)?;
    tracing::info!(
        "{} reports {} min approved on the computer for {}",
        dev.name,
        body.remaining_secs / 60,
        child.username
    );
    st.notify();
    Ok(Json(LoginReply::Granted {
        remaining_secs: left,
    }))
}

async fn grants(
    State(st): State<AppState>,
    _dev: CurrentDevice,
) -> Result<Json<Vec<GrantEntry>>, Response> {
    let now = crate::util::now();
    let list = db::active_grants(&st.db).await.map_err(internal)?;
    Ok(Json(
        list.into_iter()
            .map(|g| GrantEntry {
                child: g.username,
                remaining_secs: g.until - now,
            })
            .collect(),
    ))
}
