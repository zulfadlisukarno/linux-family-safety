//! Pairing a child's computer with the hub (see `lfs_net` for the protocol).
//!
//! - `POST /api/v1/pair/start` `{msg}` → `{session, msg, proof}`
//! - `POST /api/v1/pair/finish` `{session, proof, hostname}` → `{token, name}`

use crate::{db, util, AppState};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use lfs_net::pair_api::{FinishRequest, FinishResponse, StartRequest, StartResponse};
use lfs_net::{b64, unb64, Pairing, SharedKey};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A pairing that has started and waits for the computer's proof.
pub struct Session {
    key: SharedKey,
    code_id: i64,
    started: Instant,
}

const SESSION_TTL: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct Sessions(Mutex<HashMap<String, Session>>);

impl Sessions {
    fn insert(&self, id: String, s: Session) {
        let mut m = self.0.lock().unwrap_or_else(|p| p.into_inner());
        m.retain(|_, s| s.started.elapsed() < SESSION_TTL);
        m.insert(id, s);
    }

    fn take(&self, id: &str) -> Option<Session> {
        let s = self
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id)?;
        (s.started.elapsed() < SESSION_TTL).then_some(s)
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/start", post(start))
        .route("/finish", post(finish))
}

fn error(code: StatusCode, msg: &str) -> Response {
    (code, Json(serde_json::json!({ "error": msg }))).into_response()
}

fn internal(e: sqlx::Error) -> Response {
    tracing::error!("pairing: {e}");
    error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

async fn start(
    State(st): State<AppState>,
    Json(req): Json<StartRequest>,
) -> Result<Json<StartResponse>, Response> {
    let Some(their_msg) = unb64(&req.msg).filter(|m| m.len() <= 64) else {
        return Err(error(StatusCode::BAD_REQUEST, "bad message"));
    };
    let Some(code) = db::active_pair_code(&st.db).await.map_err(internal)? else {
        return Err(error(
            StatusCode::NOT_FOUND,
            "no pairing code is active: add the computer on the hub's Computers page first",
        ));
    };
    // Every start uses up one try, so the code can't be guessed by retrying.
    db::count_pair_attempt(&st.db, code.id)
        .await
        .map_err(internal)?;
    let (ours, msg) = Pairing::hub(&code.code);
    let Some(key) = ours.finish(&their_msg) else {
        return Err(error(StatusCode::BAD_REQUEST, "bad message"));
    };
    let proof = key.hub_proof(&st.ca_fingerprint);
    let session = util::random_token(16);
    st.pairings.insert(
        session.clone(),
        Session {
            key,
            code_id: code.id,
            started: Instant::now(),
        },
    );
    Ok(Json(StartResponse {
        session,
        msg: b64(&msg),
        proof: b64(&proof),
    }))
}

async fn finish(
    State(st): State<AppState>,
    Json(req): Json<FinishRequest>,
) -> Result<Json<FinishResponse>, Response> {
    let Some(session) = st.pairings.take(&req.session) else {
        return Err(error(
            StatusCode::NOT_FOUND,
            "pairing session expired; start again",
        ));
    };
    let proof = unb64(&req.proof).unwrap_or_default();
    if !session.key.check_agent_proof(&st.ca_fingerprint, &proof) {
        tracing::warn!("pairing refused: wrong code");
        return Err(error(StatusCode::FORBIDDEN, "wrong code"));
    }
    let hostname: String = req
        .hostname
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.')
        .take(64)
        .collect();
    let token = util::random_token(32);
    let Some(name) = db::complete_pairing(&st.db, session.code_id, &hostname, &token)
        .await
        .map_err(internal)?
    else {
        return Err(error(
            StatusCode::GONE,
            "the code was cancelled or already used",
        ));
    };
    tracing::info!("paired computer {name} ({hostname})");
    st.notify();
    Ok(Json(FinishResponse { token, name }))
}
