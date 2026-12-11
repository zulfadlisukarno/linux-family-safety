//! Database access and the rules for requests and grants.

use crate::util::{hash_token, now};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{FromRow, SqlitePool};
use std::str::FromStr;

pub type Db = SqlitePool;
pub type DbResult<T> = Result<T, sqlx::Error>;

/// How long a parent session lasts.
pub const SESSION_SECS: i64 = 30 * 24 * 3600;
/// A request whose computer stopped asking for this long is dropped.
pub const REQUEST_STALE_SECS: i64 = 45;

pub async fn open(url: &str) -> DbResult<Db> {
    let opts = SqliteConnectOptions::from_str(url)?
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
    // In-memory databases exist per connection, so tests use a single one.
    let max = if url.contains(":memory:") { 1 } else { 5 };
    let pool = SqlitePoolOptions::new()
        .max_connections(max)
        .connect_with(opts)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

#[derive(Debug, Clone, FromRow)]
pub struct Parent {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    pub pass_hash: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct Child {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    /// `code`, `daily` or `block`: see migration 0005.
    pub offline_mode: String,
    pub offline_minutes: i64,
}

/// What a computer does for a child when the hub can't be reached.
pub const OFFLINE_MODES: [&str; 3] = ["code", "daily", "block"];

#[derive(Debug, Clone, FromRow)]
pub struct Device {
    pub id: i64,
    pub name: String,
    pub last_seen: Option<i64>,
    pub hostname: Option<String>,
    /// User names of children logged in on it, comma-separated.
    pub logged_in: String,
    pub clock_offset: Option<i64>,
    pub has_recovery_password: bool,
}

const DEVICE_COLS: &str = "id, name, last_seen, hostname, logged_in, clock_offset, recovery_password IS NOT NULL AS has_recovery_password";

/// A computer that reported a logged-in child and then went quiet this long
/// counts as "not reporting".
pub const QUIET_AFTER_SECS: i64 = 90;

#[derive(Debug, Clone, FromRow)]
pub struct PendingRequest {
    pub id: i64,
    pub child_id: i64,
    pub child_name: String,
    pub device_name: String,
    pub service: String,
    pub created_at: i64,
    /// Set when the child asked for more time from their desktop.
    pub asked_minutes: Option<i64>,
}

#[derive(Debug, Clone, FromRow)]
pub struct PushSubscription {
    pub id: i64,
    pub parent_id: i64,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub label: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct ActiveGrant {
    pub child_id: i64,
    pub child_name: String,
    pub username: String,
    pub until: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct RequestRow {
    pub id: i64,
    pub child_id: i64,
    pub device_id: i64,
    pub status: String,
}

// ---------- parents and sessions ----------

pub async fn parent_count(db: &Db) -> DbResult<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM parents")
        .fetch_one(db)
        .await
}

pub async fn add_parent(
    db: &Db,
    username: &str,
    display_name: &str,
    pass_hash: &str,
) -> DbResult<i64> {
    let r = sqlx::query(
        "INSERT INTO parents (username, display_name, pass_hash, created_at) VALUES (?, ?, ?, ?)",
    )
    .bind(username)
    .bind(display_name)
    .bind(pass_hash)
    .bind(now())
    .execute(db)
    .await?;
    Ok(r.last_insert_rowid())
}

pub async fn parent_by_username(db: &Db, username: &str) -> DbResult<Option<Parent>> {
    sqlx::query_as("SELECT id, username, display_name, pass_hash FROM parents WHERE username = ?")
        .bind(username)
        .fetch_optional(db)
        .await
}

pub async fn parents(db: &Db) -> DbResult<Vec<Parent>> {
    sqlx::query_as(
        "SELECT id, username, display_name, pass_hash FROM parents ORDER BY display_name",
    )
    .fetch_all(db)
    .await
}

pub async fn set_parent_passphrase(db: &Db, parent_id: i64, pass_hash: &str) -> DbResult<()> {
    sqlx::query("UPDATE parents SET pass_hash = ? WHERE id = ?")
        .bind(pass_hash)
        .bind(parent_id)
        .execute(db)
        .await?;
    // Log out the parent's other sessions.
    sqlx::query("DELETE FROM sessions WHERE parent_id = ?")
        .bind(parent_id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn create_session(db: &Db, parent_id: i64, token: &str) -> DbResult<()> {
    sqlx::query("INSERT INTO sessions (token_hash, parent_id, expires_at) VALUES (?, ?, ?)")
        .bind(hash_token(token))
        .bind(parent_id)
        .bind(now() + SESSION_SECS)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn parent_for_session(db: &Db, token: &str) -> DbResult<Option<Parent>> {
    sqlx::query_as(
        "SELECT p.id, p.username, p.display_name, p.pass_hash FROM sessions s JOIN parents p ON p.id = s.parent_id
         WHERE s.token_hash = ? AND s.expires_at > ?",
    )
    .bind(hash_token(token))
    .bind(now())
    .fetch_optional(db)
    .await
}

pub async fn delete_session(db: &Db, token: &str) -> DbResult<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(hash_token(token))
        .execute(db)
        .await?;
    Ok(())
}

// ---------- settings ----------

pub async fn get_setting(db: &Db, key: &str) -> DbResult<Option<String>> {
    sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(db)
        .await
}

pub async fn set_setting(db: &Db, key: &str, value: Option<&str>) -> DbResult<()> {
    match value {
        Some(v) => {
            sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
                .bind(key)
                .bind(v)
                .execute(db)
                .await?
        }
        None => sqlx::query("DELETE FROM settings WHERE key = ?").bind(key).execute(db).await?,
    };
    Ok(())
}

// ---------- children ----------

pub async fn children(db: &Db) -> DbResult<Vec<Child>> {
    sqlx::query_as("SELECT id, username, display_name, offline_mode, offline_minutes FROM children ORDER BY display_name")
        .fetch_all(db)
        .await
}

pub async fn child_by_username(db: &Db, username: &str) -> DbResult<Option<Child>> {
    sqlx::query_as("SELECT id, username, display_name, offline_mode, offline_minutes FROM children WHERE username = ?")
        .bind(username)
        .fetch_optional(db)
        .await
}

pub async fn add_child(db: &Db, username: &str, display_name: &str) -> DbResult<i64> {
    let r =
        sqlx::query("INSERT INTO children (username, display_name, created_at) VALUES (?, ?, ?)")
            .bind(username)
            .bind(display_name)
            .bind(now())
            .execute(db)
            .await?;
    Ok(r.last_insert_rowid())
}

pub async fn set_offline_rule(db: &Db, id: i64, mode: &str, minutes: u32) -> DbResult<bool> {
    let r = sqlx::query("UPDATE children SET offline_mode = ?, offline_minutes = ? WHERE id = ?")
        .bind(mode)
        .bind(i64::from(minutes))
        .bind(id)
        .execute(db)
        .await?;
    Ok(r.rows_affected() > 0)
}

pub async fn delete_child(db: &Db, id: i64) -> DbResult<()> {
    sqlx::query("DELETE FROM children WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

// ---------- devices ----------

pub async fn devices(db: &Db) -> DbResult<Vec<Device>> {
    sqlx::query_as(&format!("SELECT {DEVICE_COLS} FROM devices ORDER BY name"))
        .fetch_all(db)
        .await
}

pub async fn add_device(db: &Db, name: &str, token: &str) -> DbResult<i64> {
    let r = sqlx::query("INSERT INTO devices (name, token_hash, created_at) VALUES (?, ?, ?)")
        .bind(name)
        .bind(hash_token(token))
        .bind(now())
        .execute(db)
        .await?;
    Ok(r.last_insert_rowid())
}

pub async fn delete_device(db: &Db, id: i64) -> DbResult<()> {
    sqlx::query("DELETE FROM devices WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn device(db: &Db, id: i64) -> DbResult<Option<Device>> {
    sqlx::query_as(&format!("SELECT {DEVICE_COLS} FROM devices WHERE id = ?"))
        .bind(id)
        .fetch_optional(db)
        .await
}

/// Record what a computer reports about itself.
pub async fn report_status(
    db: &Db,
    device_id: i64,
    logged_in: &str,
    clock_offset: i64,
    recovery_password: Option<&str>,
) -> DbResult<()> {
    sqlx::query(
        "UPDATE devices SET logged_in = ?, clock_offset = ?, quiet_alerted = 0, \
         recovery_password = COALESCE(?, recovery_password) WHERE id = ?",
    )
    .bind(logged_in)
    .bind(clock_offset)
    .bind(recovery_password)
    .bind(device_id)
    .execute(db)
    .await?;
    Ok(())
}

/// Computers that had a child logged in and stopped reporting before `before`.
pub async fn quiet_devices(db: &Db, before: i64) -> DbResult<Vec<Device>> {
    sqlx::query_as(&format!(
        "SELECT {DEVICE_COLS} FROM devices WHERE logged_in != '' AND last_seen < ? ORDER BY name"
    ))
    .bind(before)
    .fetch_all(db)
    .await
}

/// Mark quiet computers whose parents weren't told yet, and return them.
pub async fn take_new_quiet(db: &Db, before: i64) -> DbResult<Vec<Device>> {
    let list: Vec<Device> = sqlx::query_as(&format!(
        "UPDATE devices SET quiet_alerted = 1 \
         WHERE logged_in != '' AND last_seen < ? AND quiet_alerted = 0 RETURNING {DEVICE_COLS}"
    ))
    .bind(before)
    .fetch_all(db)
    .await?;
    Ok(list)
}

pub async fn recovery_password(db: &Db, device_id: i64) -> DbResult<Option<String>> {
    let s: Option<Option<String>> =
        sqlx::query_scalar("SELECT recovery_password FROM devices WHERE id = ?")
            .bind(device_id)
            .fetch_optional(db)
            .await?;
    Ok(s.flatten())
}

/// A computer's secret for parent codes, made now if it has none yet.
/// `None` if there is no such computer.
pub async fn code_secret(db: &Db, device_id: i64) -> DbResult<Option<Vec<u8>>> {
    let fresh = new_code_secret();
    sqlx::query("UPDATE devices SET code_secret = ? WHERE id = ? AND code_secret IS NULL")
        .bind(&fresh)
        .bind(device_id)
        .execute(db)
        .await?;
    let s: Option<Option<String>> =
        sqlx::query_scalar("SELECT code_secret FROM devices WHERE id = ?")
            .bind(device_id)
            .fetch_optional(db)
            .await?;
    Ok(s.flatten().and_then(|b| lfs_net::totp::from_base32(&b)))
}

/// Give a computer a new secret for parent codes; the old one stops working.
pub async fn reset_code_secret(db: &Db, device_id: i64) -> DbResult<()> {
    sqlx::query("UPDATE devices SET code_secret = ? WHERE id = ?")
        .bind(new_code_secret())
        .bind(device_id)
        .execute(db)
        .await?;
    Ok(())
}

fn new_code_secret() -> String {
    let mut buf = [0u8; lfs_net::totp::SECRET_LEN];
    rand::fill(&mut buf[..]);
    lfs_net::totp::to_base32(&buf)
}

/// Look up a computer by its token, and note that it was seen.
pub async fn device_for_token(db: &Db, token: &str) -> DbResult<Option<Device>> {
    let d: Option<Device> = sqlx::query_as(&format!(
        "SELECT {DEVICE_COLS} FROM devices WHERE token_hash = ?"
    ))
    .bind(hash_token(token))
    .fetch_optional(db)
    .await?;
    if let Some(d) = &d {
        sqlx::query("UPDATE devices SET last_seen = ? WHERE id = ?")
            .bind(now())
            .bind(d.id)
            .execute(db)
            .await?;
    }
    Ok(d)
}

// ---------- pairing ----------

/// How long a pairing code works.
pub const PAIR_CODE_SECS: i64 = 10 * 60;
/// Wrong tries before a pairing code stops working.
pub const PAIR_MAX_ATTEMPTS: i64 = 5;

#[derive(Debug, Clone, FromRow)]
pub struct PairCode {
    pub id: i64,
    pub name: String,
    pub code: String,
    pub expires_at: i64,
    pub attempts: i64,
}

/// Create a pairing code for a computer called `name`, replacing any other.
pub async fn create_pair_code(db: &Db, name: &str, code: &str, parent_id: i64) -> DbResult<()> {
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM pair_codes")
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO pair_codes (name, code, created_by, expires_at) VALUES (?, ?, ?, ?)")
        .bind(name)
        .bind(code)
        .bind(parent_id)
        .bind(now() + PAIR_CODE_SECS)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// The code that is waiting to be used, if it is still valid.
pub async fn active_pair_code(db: &Db) -> DbResult<Option<PairCode>> {
    sqlx::query_as(
        "SELECT id, name, code, expires_at, attempts FROM pair_codes WHERE expires_at > ? AND attempts < ? ORDER BY id DESC LIMIT 1",
    )
    .bind(now())
    .bind(PAIR_MAX_ATTEMPTS)
    .fetch_optional(db)
    .await
}

/// Count a pairing attempt against the code.
pub async fn count_pair_attempt(db: &Db, id: i64) -> DbResult<()> {
    sqlx::query("UPDATE pair_codes SET attempts = attempts + 1 WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn delete_pair_codes(db: &Db) -> DbResult<()> {
    sqlx::query("DELETE FROM pair_codes").execute(db).await?;
    Ok(())
}

/// Finish pairing: use up the code and add the computer. Returns the
/// computer's name, or None if the code was used or cancelled meanwhile.
pub async fn complete_pairing(
    db: &Db,
    code_id: i64,
    hostname: &str,
    token: &str,
) -> DbResult<Option<String>> {
    let mut tx = db.begin().await?;
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM pair_codes WHERE id = ?")
        .bind(code_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(mut name) = name else {
        return Ok(None);
    };
    sqlx::query("DELETE FROM pair_codes WHERE id = ?")
        .bind(code_id)
        .execute(&mut *tx)
        .await?;
    let taken: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM devices WHERE name = ?")
        .bind(&name)
        .fetch_one(&mut *tx)
        .await?;
    if taken > 0 {
        name = format!("{name} ({hostname})");
    }
    sqlx::query("INSERT INTO devices (name, token_hash, created_at, hostname) VALUES (?, ?, ?, ?)")
        .bind(&name)
        .bind(hash_token(token))
        .bind(now())
        .bind(hostname)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(name))
}

// ---------- grants ----------

/// Seconds left for a child, if any.
pub async fn remaining(db: &Db, child_id: i64) -> DbResult<Option<i64>> {
    let until: Option<i64> = sqlx::query_scalar("SELECT until FROM grants WHERE child_id = ?")
        .bind(child_id)
        .fetch_optional(db)
        .await?;
    Ok(until.map(|u| u - now()).filter(|s| *s > 0))
}

pub async fn active_grants(db: &Db) -> DbResult<Vec<ActiveGrant>> {
    sqlx::query_as(
        "SELECT g.child_id, c.display_name AS child_name, c.username, g.until FROM grants g
         JOIN children c ON c.id = g.child_id WHERE g.until > ? ORDER BY c.display_name",
    )
    .bind(now())
    .fetch_all(db)
    .await
}

/// Give a child `minutes` more. Adds to running time, otherwise starts now.
/// Answers every waiting request of the child. Returns seconds left.
pub async fn approve(db: &Db, child_id: i64, minutes: u32, parent_id: i64) -> DbResult<i64> {
    let t = now();
    let mut tx = db.begin().await?;
    let current: Option<i64> = sqlx::query_scalar("SELECT until FROM grants WHERE child_id = ?")
        .bind(child_id)
        .fetch_optional(&mut *tx)
        .await?;
    let until = current.unwrap_or(t).max(t) + i64::from(minutes) * 60;
    sqlx::query(
        "INSERT INTO grants (child_id, until, updated_by, updated_at) VALUES (?, ?, ?, ?)
         ON CONFLICT(child_id) DO UPDATE SET until = excluded.until, updated_by = excluded.updated_by, updated_at = excluded.updated_at",
    )
    .bind(child_id)
    .bind(until)
    .bind(parent_id)
    .bind(t)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE requests SET status = 'approved', decided_at = ?, decided_by = ?, minutes = ? WHERE child_id = ? AND status = 'pending'",
    )
    .bind(t)
    .bind(parent_id)
    .bind(minutes)
    .bind(child_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(until - t)
}

/// A computer reports time a parent approved on it while the hub was out of
/// reach. Keeps whichever end is later, so it never shortens hub time.
/// Answers the child's waiting requests too. Returns seconds left.
pub async fn report_local_grant(db: &Db, child_id: i64, remaining_secs: i64) -> DbResult<i64> {
    let t = now();
    let until = t + remaining_secs;
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO grants (child_id, until, updated_by, updated_at) VALUES (?, ?, NULL, ?)
         ON CONFLICT(child_id) DO UPDATE SET until = excluded.until, updated_by = NULL, updated_at = excluded.updated_at
         WHERE excluded.until > grants.until",
    )
    .bind(child_id)
    .bind(until)
    .bind(t)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE requests SET status = 'approved', decided_at = ? WHERE child_id = ? AND status = 'pending'",
    )
    .bind(t)
    .bind(child_id)
    .execute(&mut *tx)
    .await?;
    let until: i64 = sqlx::query_scalar("SELECT until FROM grants WHERE child_id = ?")
        .bind(child_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(until - t)
}

/// Say no to every waiting request of a child. Returns how many were answered.
pub async fn deny(db: &Db, child_id: i64, parent_id: i64) -> DbResult<u64> {
    let r = sqlx::query(
        "UPDATE requests SET status = 'denied', decided_at = ?, decided_by = ? WHERE child_id = ? AND status = 'pending'",
    )
    .bind(now())
    .bind(parent_id)
    .bind(child_id)
    .execute(db)
    .await?;
    Ok(r.rows_affected())
}

/// End a child's time now.
pub async fn end_now(db: &Db, child_id: i64, parent_id: i64) -> DbResult<()> {
    let t = now();
    sqlx::query("UPDATE grants SET until = ?, updated_by = ?, updated_at = ? WHERE child_id = ? AND until > ?")
        .bind(t)
        .bind(parent_id)
        .bind(t)
        .bind(child_id)
        .bind(t)
        .execute(db)
        .await?;
    Ok(())
}

// ---------- requests ----------

/// Open a request for this child on this computer, or keep using the one
/// that is already waiting. `asked_minutes` is set when the child asks for
/// more time from their desktop; it replaces the amount of a waiting request.
pub async fn open_request(
    db: &Db,
    child_id: i64,
    device_id: i64,
    service: &str,
    asked_minutes: Option<u32>,
) -> DbResult<(i64, bool)> {
    let t = now();
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM requests WHERE child_id = ? AND device_id = ? AND status = 'pending'",
    )
    .bind(child_id)
    .bind(device_id)
    .fetch_optional(db)
    .await?;
    if let Some(id) = existing {
        sqlx::query(
            "UPDATE requests SET last_poll = ?, asked_minutes = COALESCE(?, asked_minutes) WHERE id = ?",
        )
        .bind(t)
        .bind(asked_minutes)
        .bind(id)
        .execute(db)
        .await?;
        return Ok((id, false));
    }
    let r = sqlx::query(
        "INSERT INTO requests (child_id, device_id, service, status, created_at, last_poll, asked_minutes) VALUES (?, ?, ?, 'pending', ?, ?, ?)",
    )
    .bind(child_id)
    .bind(device_id)
    .bind(service)
    .bind(t)
    .bind(t)
    .bind(asked_minutes)
    .execute(db)
    .await?;
    Ok((r.last_insert_rowid(), true))
}

pub async fn request(db: &Db, id: i64) -> DbResult<Option<RequestRow>> {
    sqlx::query_as("SELECT id, child_id, device_id, status FROM requests WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
}

pub async fn touch_request(db: &Db, id: i64) -> DbResult<()> {
    sqlx::query("UPDATE requests SET last_poll = ? WHERE id = ?")
        .bind(now())
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn cancel_request(db: &Db, id: i64) -> DbResult<()> {
    sqlx::query("UPDATE requests SET status = 'cancelled', decided_at = ? WHERE id = ? AND status = 'pending'")
        .bind(now())
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Drop requests whose computer stopped asking. Returns how many.
pub async fn expire_stale(db: &Db) -> DbResult<u64> {
    let t = now();
    let r = sqlx::query("UPDATE requests SET status = 'expired', decided_at = ? WHERE status = 'pending' AND last_poll < ?")
        .bind(t)
        .bind(t - REQUEST_STALE_SECS)
        .execute(db)
        .await?;
    Ok(r.rows_affected())
}

/// One waiting request with names, for a notification.
pub async fn pending_request(db: &Db, id: i64) -> DbResult<Option<PendingRequest>> {
    sqlx::query_as(
        "SELECT r.id, r.child_id, c.display_name AS child_name, d.name AS device_name, r.service, r.created_at, r.asked_minutes
         FROM requests r JOIN children c ON c.id = r.child_id JOIN devices d ON d.id = r.device_id
         WHERE r.id = ? AND r.status = 'pending'",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

// ---------- push subscriptions ----------

/// Save a browser's subscription for this parent. The same browser
/// subscribing again (or for another parent) replaces its old entry.
pub async fn add_push_subscription(
    db: &Db,
    parent_id: i64,
    endpoint: &str,
    p256dh: &str,
    auth: &str,
    label: &str,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO push_subscriptions (parent_id, endpoint, p256dh, auth, label, created_at) VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(endpoint) DO UPDATE SET parent_id = excluded.parent_id, p256dh = excluded.p256dh, auth = excluded.auth, label = excluded.label",
    )
    .bind(parent_id)
    .bind(endpoint)
    .bind(p256dh)
    .bind(auth)
    .bind(label)
    .bind(now())
    .execute(db)
    .await?;
    Ok(())
}

pub async fn push_subscriptions(
    db: &Db,
    parent_id: Option<i64>,
) -> DbResult<Vec<PushSubscription>> {
    sqlx::query_as(
        "SELECT id, parent_id, endpoint, p256dh, auth, label FROM push_subscriptions
         WHERE ? IS NULL OR parent_id = ? ORDER BY id",
    )
    .bind(parent_id)
    .bind(parent_id)
    .fetch_all(db)
    .await
}

pub async fn delete_push_subscription(db: &Db, id: i64) -> DbResult<()> {
    sqlx::query("DELETE FROM push_subscriptions WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// A parent turns notifications off in this browser.
pub async fn remove_push_endpoint(db: &Db, parent_id: i64, endpoint: &str) -> DbResult<u64> {
    let r = sqlx::query("DELETE FROM push_subscriptions WHERE parent_id = ? AND endpoint = ?")
        .bind(parent_id)
        .bind(endpoint)
        .execute(db)
        .await?;
    Ok(r.rows_affected())
}

/// Waiting requests, one per child (the oldest), for the parent's dashboard.
pub async fn pending(db: &Db) -> DbResult<Vec<PendingRequest>> {
    sqlx::query_as(
        "SELECT r.id, r.child_id, c.display_name AS child_name, d.name AS device_name, r.service, r.created_at, r.asked_minutes
         FROM requests r JOIN children c ON c.id = r.child_id JOIN devices d ON d.id = r.device_id
         WHERE r.status = 'pending' ORDER BY r.created_at",
    )
    .fetch_all(db)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_grant_never_shortens_hub_time() {
        let (db, p, c, _d) = setup().await;
        assert!((599..=600).contains(&report_local_grant(&db, c, 600).await.unwrap()));
        approve(&db, c, 30, p).await.unwrap(); // now 40 min
        let left = report_local_grant(&db, c, 300).await.unwrap();
        assert!(
            (2399..=2400).contains(&left),
            "kept the longer hub time: {left}"
        );
    }

    #[tokio::test]
    async fn more_time_request_keeps_the_amount() {
        let (db, _p, c, d) = setup().await;
        let r = open_request(&db, c, d, "more-time", Some(30))
            .await
            .unwrap()
            .0;
        let list = pending(&db).await.unwrap();
        assert_eq!(list[0].asked_minutes, Some(30));
        // Asking again changes the amount; a login meanwhile keeps it.
        assert_eq!(
            open_request(&db, c, d, "more-time", Some(60))
                .await
                .unwrap(),
            (r, false)
        );
        assert_eq!(
            open_request(&db, c, d, "gdm-password", None)
                .await
                .unwrap()
                .0,
            r
        );
        assert_eq!(pending(&db).await.unwrap()[0].asked_minutes, Some(60));
    }

    async fn setup() -> (Db, i64, i64, i64) {
        let db = open("sqlite::memory:").await.unwrap();
        let p = add_parent(&db, "mum", "Mum", "x").await.unwrap();
        let c = add_child(&db, "kid", "Kid").await.unwrap();
        let d = add_device(&db, "Study PC", "tok").await.unwrap();
        (db, p, c, d)
    }

    #[tokio::test]
    async fn approve_answers_requests_and_extends() {
        let (db, p, c, d) = setup().await;
        let (r, created) = open_request(&db, c, d, "gdm-password", None).await.unwrap();
        assert!(created);
        assert_eq!(
            open_request(&db, c, d, "gdm-password", None).await.unwrap(),
            (r, false),
            "reuses waiting request"
        );
        assert_eq!(pending(&db).await.unwrap().len(), 1);
        let left = approve(&db, c, 15, p).await.unwrap();
        assert!((899..=900).contains(&left));
        assert_eq!(request(&db, r).await.unwrap().unwrap().status, "approved");
        assert!(pending(&db).await.unwrap().is_empty());
        let left = approve(&db, c, 30, p).await.unwrap();
        assert!((2699..=2700).contains(&left), "adds to running time");
        assert_eq!(active_grants(&db).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn deny_and_end_now() {
        let (db, p, c, d) = setup().await;
        let r = open_request(&db, c, d, "login", None).await.unwrap().0;
        assert_eq!(deny(&db, c, p).await.unwrap(), 1);
        assert_eq!(request(&db, r).await.unwrap().unwrap().status, "denied");
        approve(&db, c, 15, p).await.unwrap();
        end_now(&db, c, p).await.unwrap();
        assert_eq!(remaining(&db, c).await.unwrap(), None);
    }

    #[tokio::test]
    async fn stale_requests_expire() {
        let (db, _p, c, d) = setup().await;
        let r = open_request(&db, c, d, "login", None).await.unwrap().0;
        sqlx::query("UPDATE requests SET last_poll = last_poll - 100")
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(expire_stale(&db).await.unwrap(), 1);
        assert_eq!(request(&db, r).await.unwrap().unwrap().status, "expired");
    }

    #[tokio::test]
    async fn pair_codes() {
        let (db, p, _c, _d) = setup().await;
        create_pair_code(&db, "Lounge PC", "111111", p)
            .await
            .unwrap();
        create_pair_code(&db, "Study PC", "222222", p)
            .await
            .unwrap();
        let code = active_pair_code(&db).await.unwrap().unwrap();
        assert_eq!(
            (code.name.as_str(), code.code.as_str()),
            ("Study PC", "222222"),
            "newest replaces older"
        );
        for _ in 0..PAIR_MAX_ATTEMPTS {
            count_pair_attempt(&db, code.id).await.unwrap();
        }
        assert!(
            active_pair_code(&db).await.unwrap().is_none(),
            "too many tries"
        );
        create_pair_code(&db, "Study PC", "333333", p)
            .await
            .unwrap();
        let code = active_pair_code(&db).await.unwrap().unwrap();
        let name = complete_pairing(&db, code.id, "kidpc", "secret")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            name, "Study PC (kidpc)",
            "name already used by the test computer"
        );
        assert!(
            complete_pairing(&db, code.id, "kidpc", "x")
                .await
                .unwrap()
                .is_none(),
            "code is used up"
        );
        assert_eq!(
            device_for_token(&db, "secret")
                .await
                .unwrap()
                .unwrap()
                .hostname
                .as_deref(),
            Some("kidpc")
        );
    }

    #[tokio::test]
    async fn sessions_and_tokens() {
        let (db, p, _c, _d) = setup().await;
        create_session(&db, p, "abc").await.unwrap();
        assert_eq!(
            parent_for_session(&db, "abc")
                .await
                .unwrap()
                .unwrap()
                .username,
            "mum"
        );
        assert!(parent_for_session(&db, "abd").await.unwrap().is_none());
        set_parent_passphrase(&db, p, "y").await.unwrap();
        assert!(
            parent_for_session(&db, "abc").await.unwrap().is_none(),
            "passphrase change logs out"
        );
        assert_eq!(
            device_for_token(&db, "tok").await.unwrap().unwrap().name,
            "Study PC"
        );
        assert!(device_for_token(&db, "nope").await.unwrap().is_none());
    }
}
