//! Linux Family Safety parent hub.
//!
//! Serves the parents' web app and the API that children's computers use to
//! ask for time. Runs on any always-on Linux machine at home.

pub mod api;
pub mod auth;
pub mod db;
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
}

impl AppState {
    pub fn new(db: db::Db) -> Self {
        Self {
            db,
            changed: Arc::new(watch::channel(0).0),
            throttle: Arc::new(auth::Throttle::default()),
            setup_code_file: None,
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

/// Background housekeeping: drop requests whose computer went away.
pub async fn housekeeping(state: AppState) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(10));
    loop {
        tick.tick().await;
        match db::expire_stale(&state.db).await {
            Ok(n) if n > 0 => state.notify(),
            Ok(_) => {}
            Err(e) => tracing::warn!("housekeeping: {e}"),
        }
    }
}
