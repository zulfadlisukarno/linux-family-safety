//! The parents' web app: server-rendered pages (askama templates) with a
//! small script that refreshes the dashboard every few seconds.

use crate::auth::{self, CurrentParent};
use crate::util::{
    format_duration, hash_passphrase, minutes_label, now, random_digits, random_token,
    verify_passphrase,
};
use crate::{db, AppState, MAX_GRANT_MIN, TIME_CHOICES_MIN};
use askama::Template;
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(dashboard))
        .route("/live", get(live))
        .route("/setup", get(setup_page).post(setup_submit))
        .route("/login", get(login_page).post(login_submit))
        .route("/logout", post(logout))
        .route("/requests/{id}/approve", post(approve))
        .route("/requests/{id}/deny", post(deny))
        .route("/children/{id}/extend", post(extend))
        .route("/children/{id}/end", post(end_now))
        .route("/children", get(children_page).post(add_child))
        .route("/children/{id}/delete", post(delete_child))
        .route("/children/{id}/offline", post(set_offline_rule))
        .route("/computers", get(computers_page).post(add_computer))
        .route("/computers/{id}/delete", post(delete_computer))
        .route("/computers/{id}/code", get(code_page))
        .route("/computers/{id}/code/reset", post(reset_code))
        .route("/computers/{id}/recovery", get(recovery_page))
        .route("/computers/pairing/cancel", post(cancel_pairing))
        .route("/parents", get(parents_page).post(add_parent))
        .route("/account/passphrase", post(change_passphrase))
        .route("/static/style.css", get(style))
        .route("/static/app.js", get(script))
        .route("/sw.js", get(service_worker))
        .route("/manifest.webmanifest", get(manifest))
        .route("/static/icon.svg", get(icon))
        .route("/push/key", get(push_key))
        .route("/push/subscribe", post(push_subscribe))
        .route("/push/unsubscribe", post(push_unsubscribe))
        .route("/push/test", post(push_test))
}

// ---------- phone notifications ----------

async fn service_worker() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript"),
            // Browsers check for a new service worker at most this often anyway.
            (header::CACHE_CONTROL, "no-cache"),
        ],
        include_str!("../static/sw.js"),
    )
        .into_response()
}

async fn manifest() -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/manifest+json"),
            (header::CACHE_CONTROL, "max-age=3600"),
        ],
        include_str!("../static/manifest.webmanifest"),
    )
        .into_response()
}

async fn icon() -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "max-age=86400"),
        ],
        include_str!("../static/icon.svg"),
    )
        .into_response()
}

#[derive(serde::Serialize)]
struct PushKey {
    key: Option<String>,
}

async fn push_key(State(st): State<AppState>, _me: CurrentParent) -> axum::Json<PushKey> {
    axum::Json(PushKey {
        key: st.pusher.as_ref().map(|p| p.public_key.clone()),
    })
}

#[derive(Deserialize)]
pub struct SubscriptionKeys {
    p256dh: String,
    auth: String,
}

/// What `PushSubscription.toJSON()` gives in the browser, plus a label.
#[derive(Deserialize)]
pub struct SubscribeBody {
    endpoint: String,
    keys: SubscriptionKeys,
    #[serde(default)]
    label: String,
}

fn b64url_ok(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'=')
}

async fn push_subscribe(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    axum::Json(b): axum::Json<SubscribeBody>,
) -> Result<StatusCode, AppError> {
    // Only real push services: HTTPS URLs, and keys that look like keys.
    let valid = b.endpoint.len() <= 1024
        && b.endpoint
            .parse::<http::Uri>()
            .is_ok_and(|u| u.scheme_str() == Some("https") && u.host().is_some())
        && b64url_ok(&b.keys.p256dh, 128)
        && b64url_ok(&b.keys.auth, 64);
    if !valid {
        return Ok(StatusCode::BAD_REQUEST);
    }
    let label: String = b
        .label
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    db::add_push_subscription(
        &st.db,
        me.id,
        &b.endpoint,
        &b.keys.p256dh,
        &b.keys.auth,
        &label,
    )
    .await?;
    tracing::info!("{} turned on notifications ({label})", me.username);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct UnsubscribeBody {
    endpoint: String,
}

async fn push_unsubscribe(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    axum::Json(b): axum::Json<UnsubscribeBody>,
) -> Result<StatusCode, AppError> {
    db::remove_push_endpoint(&st.db, me.id, &b.endpoint).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(serde::Serialize)]
struct Sent {
    sent: usize,
}

/// Send a test notification to the signed-in parent's devices.
async fn push_test(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
) -> axum::Json<Sent> {
    let sent = match &st.pusher {
        Some(p) => {
            let msg = crate::push::PushMessage {
                title: "Family Safety".into(),
                body: "Notifications work on this device.".into(),
                tag: "test".into(),
                request_id: None,
                minutes: None,
            };
            p.send_all(&st.db, Some(me.id), &msg).await
        }
        None => 0,
    };
    axum::Json(Sent { sent })
}

pub async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'",
        ),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY, // Not "no-referrer": browsers then send `Origin: null`, which the
        // same-origin check must refuse.
        HeaderValue::from_static("same-origin"),
    );
    h.entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    res
}

async fn style() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/css"),
            (header::CACHE_CONTROL, "max-age=3600"),
        ],
        include_str!("../static/style.css"),
    )
        .into_response()
}

async fn script() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript"),
            (header::CACHE_CONTROL, "max-age=3600"),
        ],
        include_str!("../static/app.js"),
    )
        .into_response()
}

// ---------- errors and helpers ----------

pub struct AppError(String);

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError(e.to_string())
    }
}

impl From<askama::Error> for AppError {
    fn from(e: askama::Error) -> Self {
        AppError(e.to_string())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        tracing::error!("web: {}", self.0);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something went wrong. Check the hub's log.",
        )
            .into_response()
    }
}

type WebResult = Result<Response, AppError>;

fn render<T: Template>(t: T) -> WebResult {
    Ok(Html(t.render()?).into_response())
}

fn render_status<T: Template>(code: StatusCode, t: T) -> WebResult {
    Ok((code, Html(t.render()?)).into_response())
}

fn not_found() -> WebResult {
    Ok((StatusCode::NOT_FOUND, "Not found.").into_response())
}

fn back(to: &str) -> WebResult {
    Ok(Redirect::to(to).into_response())
}

fn clean_name(s: &str) -> Option<String> {
    let s = s.trim();
    let n = s.chars().count();
    ((1..=40).contains(&n) && !s.chars().any(char::is_control)).then(|| s.to_owned())
}

fn valid_login_name(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn check_passphrase(p: &str, again: &str) -> Result<(), &'static str> {
    if p != again {
        Err("The two passphrases don't match.")
    } else if p.chars().count() < 8 {
        Err("Use a passphrase of at least 8 characters.")
    } else if p.len() > 200 {
        Err("That passphrase is too long.")
    } else {
        Ok(())
    }
}

fn parse_minutes(minutes: Option<&str>, custom: Option<&str>) -> Option<u32> {
    let m = minutes.filter(|m| !m.is_empty()).or(custom)?;
    m.trim()
        .parse()
        .ok()
        .filter(|m| (1..=MAX_GRANT_MIN).contains(m))
}

// ---------- dashboard ----------

pub struct Choice {
    pub minutes: u32,
    pub label: String,
}

pub struct PendingView {
    pub id: i64,
    pub child_name: String,
    pub device_name: String,
    pub waiting: String,
    /// The child asked for this much more time from their desktop.
    pub asked: Option<Choice>,
}

pub struct GrantView {
    pub child_id: i64,
    pub child_name: String,
    pub left: String,
}

/// A computer in use that stopped reporting.
pub struct QuietView {
    pub device_name: String,
    pub children: String,
    pub since: String,
}

#[derive(Template)]
#[template(path = "dashboard.html")]
struct DashboardPage {
    me: String,
    nav: &'static str,
    pending: Vec<PendingView>,
    grants: Vec<GrantView>,
    quiet: Vec<QuietView>,
    choices: Vec<Choice>,
    max_minutes: u32,
    has_children: bool,
    has_computers: bool,
}

#[derive(Template)]
#[template(path = "live.html")]
struct LiveFragment {
    pending: Vec<PendingView>,
    grants: Vec<GrantView>,
    quiet: Vec<QuietView>,
    choices: Vec<Choice>,
    max_minutes: u32,
}

type LiveData = (Vec<PendingView>, Vec<GrantView>, Vec<QuietView>);

async fn live_data(st: &AppState) -> Result<LiveData, AppError> {
    let t = now();
    // One card per child: if a child waits on two computers, show the oldest.
    let mut seen = std::collections::HashSet::new();
    let pending = db::pending(&st.db)
        .await?
        .into_iter()
        .filter(|p| seen.insert(p.child_id))
        .map(|p| PendingView {
            id: p.id,
            child_name: p.child_name,
            device_name: p.device_name,
            waiting: format_duration(t - p.created_at),
            asked: p
                .asked_minutes
                .and_then(|m| u32::try_from(m).ok())
                .map(|m| Choice {
                    minutes: m,
                    label: minutes_label(m),
                }),
        })
        .collect();
    let grants = db::active_grants(&st.db)
        .await?
        .into_iter()
        .map(|g| GrantView {
            child_id: g.child_id,
            child_name: g.child_name,
            left: format_duration(g.until - t),
        })
        .collect();
    let mut quiet = Vec::new();
    for d in db::quiet_devices(&st.db, t - db::QUIET_AFTER_SECS).await? {
        quiet.push(QuietView {
            children: crate::push::child_names(&st.db, &d.logged_in).await,
            since: format_duration(t - d.last_seen.unwrap_or(t)),
            device_name: d.name,
        });
    }
    Ok((pending, grants, quiet))
}

fn choices() -> Vec<Choice> {
    TIME_CHOICES_MIN
        .iter()
        .map(|&m| Choice {
            minutes: m,
            label: minutes_label(m),
        })
        .collect()
}

async fn dashboard(State(st): State<AppState>, CurrentParent(me): CurrentParent) -> WebResult {
    let (pending, grants, quiet) = live_data(&st).await?;
    render(DashboardPage {
        me: me.display_name,
        nav: "home",
        pending,
        grants,
        quiet,
        choices: choices(),
        max_minutes: MAX_GRANT_MIN,
        has_children: !db::children(&st.db).await?.is_empty(),
        has_computers: !db::devices(&st.db).await?.is_empty(),
    })
}

async fn live(State(st): State<AppState>, _me: CurrentParent) -> WebResult {
    let (pending, grants, quiet) = live_data(&st).await?;
    render(LiveFragment {
        pending,
        grants,
        quiet,
        choices: choices(),
        max_minutes: MAX_GRANT_MIN,
    })
}

#[derive(Deserialize)]
struct TimeForm {
    minutes: Option<String>,
    custom: Option<String>,
}

async fn approve(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Path(id): Path<i64>,
    Form(f): Form<TimeForm>,
) -> WebResult {
    let Some(minutes) = parse_minutes(f.minutes.as_deref(), f.custom.as_deref()) else {
        return back("/");
    };
    // If another parent already answered, don't add time twice.
    if let Some(r) = db::request(&st.db, id).await? {
        if r.status == "pending" {
            db::approve(&st.db, r.child_id, minutes, me.id).await?;
            tracing::info!("{} approved {minutes} min (request {id})", me.username);
            st.notify();
        }
    }
    back("/")
}

async fn deny(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Path(id): Path<i64>,
) -> WebResult {
    if let Some(r) = db::request(&st.db, id).await? {
        if r.status == "pending" {
            db::deny(&st.db, r.child_id, me.id).await?;
            tracing::info!("{} said not now (request {id})", me.username);
            st.notify();
        }
    }
    back("/")
}

async fn extend(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Path(child_id): Path<i64>,
    Form(f): Form<TimeForm>,
) -> WebResult {
    if let Some(minutes) = parse_minutes(f.minutes.as_deref(), f.custom.as_deref()) {
        if db::remaining(&st.db, child_id).await?.is_some() {
            db::approve(&st.db, child_id, minutes, me.id).await?;
            st.notify();
        }
    }
    back("/")
}

async fn end_now(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Path(child_id): Path<i64>,
) -> WebResult {
    db::end_now(&st.db, child_id, me.id).await?;
    tracing::info!("{} ended time for child {child_id}", me.username);
    st.notify();
    back("/")
}

// ---------- first run and sign-in ----------

#[derive(Template)]
#[template(path = "setup.html")]
struct SetupPage {
    me: String,
    nav: &'static str,
    error: Option<String>,
    username: String,
    display_name: String,
}

#[derive(Deserialize)]
struct SetupForm {
    code: String,
    username: String,
    display_name: String,
    passphrase: String,
    passphrase2: String,
}

async fn setup_page(State(st): State<AppState>) -> WebResult {
    if db::parent_count(&st.db).await? > 0 {
        return back("/login");
    }
    render(SetupPage {
        me: String::new(),
        nav: "",
        error: None,
        username: String::new(),
        display_name: String::new(),
    })
}

async fn setup_submit(State(st): State<AppState>, Form(f): Form<SetupForm>) -> WebResult {
    if db::parent_count(&st.db).await? > 0 {
        return back("/login");
    }
    let page = |error: &str| SetupPage {
        me: String::new(),
        nav: "",
        error: Some(error.to_owned()),
        username: f.username.clone(),
        display_name: f.display_name.clone(),
    };
    let expected = db::get_setting(&st.db, "setup_code").await?;
    if st.throttle.locked("setup") {
        return render_status(
            StatusCode::TOO_MANY_REQUESTS,
            page("Too many wrong codes. Wait 5 minutes."),
        );
    }
    if expected.as_deref().map(str::trim) != Some(f.code.trim()) {
        st.throttle.failed("setup");
        return render_status(StatusCode::BAD_REQUEST, page("That setup code is not right. It is in the hub's log and was shown by the installer."));
    }
    let username = f.username.trim().to_lowercase();
    if !valid_login_name(&username) {
        return render_status(
            StatusCode::BAD_REQUEST,
            page("Use lowercase letters, digits, - or _ for the user name."),
        );
    }
    let Some(display_name) = clean_name(&f.display_name) else {
        return render_status(
            StatusCode::BAD_REQUEST,
            page("Enter a name of up to 40 characters."),
        );
    };
    if let Err(e) = check_passphrase(&f.passphrase, &f.passphrase2) {
        return render_status(StatusCode::BAD_REQUEST, page(e));
    }
    let hash = hash_passphrase(&f.passphrase).map_err(AppError)?;
    let id = db::add_parent(&st.db, &username, &display_name, &hash).await?;
    db::set_setting(&st.db, "setup_code", None).await?;
    if let Some(file) = &st.setup_code_file {
        let _ = std::fs::remove_file(file);
    }
    st.throttle.succeeded("setup");
    tracing::info!("first parent {username} created");
    sign_in(&st, id).await
}

async fn sign_in(st: &AppState, parent_id: i64) -> WebResult {
    let token = random_token(32);
    db::create_session(&st.db, parent_id, &token).await?;
    Ok((
        [(header::SET_COOKIE, auth::session_cookie(&token))],
        Redirect::to("/"),
    )
        .into_response())
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    me: String,
    nav: &'static str,
    error: Option<String>,
    username: String,
}

#[derive(Deserialize)]
struct LoginForm {
    username: String,
    passphrase: String,
}

async fn login_page(State(st): State<AppState>) -> WebResult {
    if db::parent_count(&st.db).await? == 0 {
        return back("/setup");
    }
    render(LoginPage {
        me: String::new(),
        nav: "",
        error: None,
        username: String::new(),
    })
}

async fn login_submit(State(st): State<AppState>, Form(f): Form<LoginForm>) -> WebResult {
    let username = f.username.trim().to_lowercase();
    let fail = |msg: &str, code| {
        render_status(
            code,
            LoginPage {
                me: String::new(),
                nav: "",
                error: Some(msg.to_owned()),
                username: username.clone(),
            },
        )
    };
    if st.throttle.locked(&username) {
        return fail(
            "Too many wrong passphrases. Wait 5 minutes and try again.",
            StatusCode::TOO_MANY_REQUESTS,
        );
    }
    let parent = db::parent_by_username(&st.db, &username).await?;
    match parent {
        Some(p) if verify_passphrase(&f.passphrase, &p.pass_hash) => {
            st.throttle.succeeded(&username);
            sign_in(&st, p.id).await
        }
        _ => {
            st.throttle.failed(&username);
            fail("Wrong user name or passphrase.", StatusCode::UNAUTHORIZED)
        }
    }
}

async fn logout(State(st): State<AppState>, headers: axum::http::HeaderMap) -> WebResult {
    if let Some(t) = auth::session_token(&headers) {
        db::delete_session(&st.db, &t).await?;
    }
    Ok((
        [(header::SET_COOKIE, auth::clear_cookie())],
        Redirect::to("/login"),
    )
        .into_response())
}

// ---------- children ----------

pub struct ChildView {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    pub offline_mode: String,
    pub offline_minutes: i64,
}

#[derive(Template)]
#[template(path = "children.html")]
struct ChildrenPage {
    me: String,
    nav: &'static str,
    error: Option<String>,
    children: Vec<ChildView>,
}

async fn children_view(
    st: &AppState,
    me: String,
    error: Option<String>,
) -> Result<ChildrenPage, AppError> {
    let children = db::children(&st.db)
        .await?
        .into_iter()
        .map(|c| ChildView {
            id: c.id,
            username: c.username,
            display_name: c.display_name,
            offline_mode: c.offline_mode,
            offline_minutes: c.offline_minutes,
        })
        .collect();
    Ok(ChildrenPage {
        me,
        nav: "children",
        error,
        children,
    })
}

async fn children_page(State(st): State<AppState>, CurrentParent(me): CurrentParent) -> WebResult {
    render(children_view(&st, me.display_name, None).await?)
}

#[derive(Deserialize)]
struct ChildForm {
    username: String,
    display_name: String,
}

async fn add_child(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Form(f): Form<ChildForm>,
) -> WebResult {
    let username = f.username.trim().to_owned();
    let err = if !lfs_proto::is_valid_username(&username) {
        Some("The computer user name must be lowercase letters, digits, - or _, as on the child's computer.")
    } else if clean_name(&f.display_name).is_none() {
        Some("Enter a name of up to 40 characters.")
    } else if db::child_by_username(&st.db, &username).await?.is_some() {
        Some("A child with that user name is already here.")
    } else {
        None
    };
    if let Some(e) = err {
        return render_status(
            StatusCode::BAD_REQUEST,
            children_view(&st, me.display_name, Some(e.into())).await?,
        );
    }
    db::add_child(
        &st.db,
        &username,
        &clean_name(&f.display_name).unwrap_or_default(),
    )
    .await?;
    back("/children")
}

#[derive(Deserialize)]
struct OfflineForm {
    mode: String,
    #[serde(default)]
    minutes: String,
}

async fn set_offline_rule(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Path(id): Path<i64>,
    Form(f): Form<OfflineForm>,
) -> WebResult {
    let minutes = f
        .minutes
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|m| (1..=lfs_proto::MAX_GRANT_MIN).contains(m));
    let (Some(mode), Some(minutes)) = (db::OFFLINE_MODES.iter().find(|m| **m == f.mode), minutes)
    else {
        return render_status(
            StatusCode::BAD_REQUEST,
            children_view(
                &st,
                me.display_name,
                Some(format!(
                    "Choose what to do, and minutes from 1 to {}.",
                    lfs_proto::MAX_GRANT_MIN
                )),
            )
            .await?,
        );
    };
    if !db::set_offline_rule(&st.db, id, mode, minutes).await? {
        return not_found();
    }
    back("/children")
}

async fn delete_child(
    State(st): State<AppState>,
    _me: CurrentParent,
    Path(id): Path<i64>,
) -> WebResult {
    db::delete_child(&st.db, id).await?;
    st.notify();
    back("/children")
}

// ---------- computers ----------

pub struct ComputerView {
    pub id: i64,
    pub name: String,
    pub hostname: String,
    pub last_seen: String,
    /// "Its clock is 12 min fast", when it is off by more than 2 minutes.
    pub clock_warning: Option<String>,
    pub has_recovery_password: bool,
}

fn clock_warning(offset: Option<i64>) -> Option<String> {
    let off = offset?;
    if off.abs() <= 120 {
        return None;
    }
    let how = format_duration(off.abs());
    Some(if off > 0 {
        format!("Its clock is {how} fast.")
    } else {
        format!("Its clock is {how} slow.")
    })
}

pub struct PairView {
    pub name: String,
    pub code: String,
    pub minutes_left: i64,
}

#[derive(Template)]
#[template(path = "computers.html")]
struct ComputersPage {
    me: String,
    nav: &'static str,
    error: Option<String>,
    computers: Vec<ComputerView>,
    pairing: Option<PairView>,
    fingerprint: String,
}

async fn computers_view(st: &AppState, me: String) -> Result<ComputersPage, AppError> {
    let t = now();
    let computers = db::devices(&st.db)
        .await?
        .into_iter()
        .map(|d| ComputerView {
            id: d.id,
            name: d.name,
            hostname: d.hostname.unwrap_or_default(),
            last_seen: match d.last_seen {
                Some(s) if t - s < 90 => "online".into(),
                Some(s) => format!("last seen {} ago", format_duration(t - s)),
                None => "not connected yet".into(),
            },
            clock_warning: clock_warning(d.clock_offset),
            has_recovery_password: d.has_recovery_password,
        })
        .collect();
    let pairing = db::active_pair_code(&st.db).await?.map(|c| PairView {
        name: c.name,
        code: format!("{} {}", &c.code[..3], &c.code[3..]),
        minutes_left: ((c.expires_at - t) + 59) / 60,
    });
    Ok(ComputersPage {
        me,
        nav: "computers",
        error: None,
        computers,
        pairing,
        fingerprint: lfs_net::short_fingerprint(&st.ca_fingerprint),
    })
}

async fn computers_page(State(st): State<AppState>, CurrentParent(me): CurrentParent) -> WebResult {
    render(computers_view(&st, me.display_name).await?)
}

#[derive(Deserialize)]
struct ComputerForm {
    name: String,
}

async fn add_computer(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Form(f): Form<ComputerForm>,
) -> WebResult {
    let mut page = computers_view(&st, me.display_name).await?;
    let Some(name) = clean_name(&f.name) else {
        page.error = Some("Enter a name of up to 40 characters, like \"Study PC\".".into());
        return render_status(StatusCode::BAD_REQUEST, page);
    };
    if page.computers.iter().any(|c| c.name == name) {
        page.error = Some("A computer with that name is already here.".into());
        return render_status(StatusCode::BAD_REQUEST, page);
    }
    db::create_pair_code(&st.db, &name, &random_digits(6), me.id).await?;
    back("/computers")
}

async fn cancel_pairing(State(st): State<AppState>, _me: CurrentParent) -> WebResult {
    db::delete_pair_codes(&st.db).await?;
    back("/computers")
}

async fn delete_computer(
    State(st): State<AppState>,
    _me: CurrentParent,
    Path(id): Path<i64>,
) -> WebResult {
    db::delete_device(&st.db, id).await?;
    st.notify();
    back("/computers")
}

// ---------- certificate help (plain HTTP) ----------

#[derive(Template)]
#[template(path = "certificate.html")]
struct CertificatePage {
    me: String,
    nav: &'static str,
    https_url: String,
}

pub fn certificate_help(host: &str, https_port: u16) -> Response {
    let page = CertificatePage {
        me: String::new(),
        nav: "",
        https_url: format!("https://{host}:{https_port}/"),
    };
    match page.render() {
        Ok(h) => Html(h).into_response(),
        Err(e) => AppError::from(e).into_response(),
    }
}

// ---------- parents ----------

pub struct ParentView {
    pub username: String,
    pub display_name: String,
}

#[derive(Template)]
#[template(path = "parents.html")]
struct ParentsPage {
    me: String,
    nav: &'static str,
    error: Option<String>,
    notice: Option<String>,
    parents: Vec<ParentView>,
}

async fn parents_view(st: &AppState, me: String) -> Result<ParentsPage, AppError> {
    let parents = db::parents(&st.db)
        .await?
        .into_iter()
        .map(|p| ParentView {
            username: p.username,
            display_name: p.display_name,
        })
        .collect();
    Ok(ParentsPage {
        me,
        nav: "parents",
        error: None,
        notice: None,
        parents,
    })
}

async fn parents_page(State(st): State<AppState>, CurrentParent(me): CurrentParent) -> WebResult {
    render(parents_view(&st, me.display_name).await?)
}

#[derive(Deserialize)]
struct ParentForm {
    username: String,
    display_name: String,
    passphrase: String,
    passphrase2: String,
}

async fn add_parent(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Form(f): Form<ParentForm>,
) -> WebResult {
    let mut page = parents_view(&st, me.display_name).await?;
    let username = f.username.trim().to_lowercase();
    let err = if !valid_login_name(&username) {
        Some("Use lowercase letters, digits, - or _ for the user name.")
    } else if clean_name(&f.display_name).is_none() {
        Some("Enter a name of up to 40 characters.")
    } else if db::parent_by_username(&st.db, &username).await?.is_some() {
        Some("That user name is taken.")
    } else {
        check_passphrase(&f.passphrase, &f.passphrase2).err()
    };
    if let Some(e) = err {
        page.error = Some(e.into());
        return render_status(StatusCode::BAD_REQUEST, page);
    }
    let hash = hash_passphrase(&f.passphrase).map_err(AppError)?;
    db::add_parent(
        &st.db,
        &username,
        &clean_name(&f.display_name).unwrap_or_default(),
        &hash,
    )
    .await?;
    back("/parents")
}

#[derive(Deserialize)]
struct PassphraseForm {
    current: String,
    passphrase: String,
    passphrase2: String,
}

async fn change_passphrase(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Form(f): Form<PassphraseForm>,
) -> WebResult {
    let mut page = parents_view(&st, me.display_name.clone()).await?;
    if !verify_passphrase(&f.current, &me.pass_hash) {
        page.error = Some("Your current passphrase is not right.".into());
        return render_status(StatusCode::BAD_REQUEST, page);
    }
    if let Err(e) = check_passphrase(&f.passphrase, &f.passphrase2) {
        page.error = Some(e.into());
        return render_status(StatusCode::BAD_REQUEST, page);
    }
    let hash = hash_passphrase(&f.passphrase).map_err(AppError)?;
    db::set_parent_passphrase(&st.db, me.id, &hash).await?;
    // That logged out every session, this one included: sign in again here.
    sign_in(&st, me.id).await
}

// ---------- parent codes ----------

#[derive(Template)]
#[template(path = "code.html")]
struct CodePage {
    me: String,
    nav: &'static str,
    name: String,
    id: i64,
    /// The QR code as an SVG image.
    qr: String,
    /// The secret, for typing into an app by hand, in groups of four.
    secret: String,
}

async fn code_page(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Path(id): Path<i64>,
) -> WebResult {
    let (Some(dev), Some(secret)) = (
        db::device(&st.db, id).await?,
        db::code_secret(&st.db, id).await?,
    ) else {
        return not_found();
    };
    let uri = lfs_net::totp::otpauth_uri("Family Safety", &dev.name, &secret);
    let qr = qrcode::QrCode::new(uri.as_bytes())
        .map(|q| {
            q.render::<qrcode::render::svg::Color>()
                .min_dimensions(220, 220)
                .quiet_zone(true)
                .build()
        })
        .unwrap_or_default();
    // The renderer starts with an XML declaration, which doesn't belong inside HTML.
    let qr = qr
        .find("<svg")
        .map(|i| qr[i..].to_owned())
        .unwrap_or_default();
    let b32 = lfs_net::totp::to_base32(&secret);
    let secret = b32
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    render(CodePage {
        me: me.display_name,
        nav: "computers",
        name: dev.name,
        id,
        qr,
        secret,
    })
}

async fn reset_code(
    State(st): State<AppState>,
    _me: CurrentParent,
    Path(id): Path<i64>,
) -> WebResult {
    if db::device(&st.db, id).await?.is_none() {
        return not_found();
    }
    db::reset_code_secret(&st.db, id).await?;
    back(&format!("/computers/{id}/code"))
}

// ---------- recovery password ----------

#[derive(Template)]
#[template(path = "recovery.html")]
struct RecoveryPage {
    me: String,
    nav: &'static str,
    name: String,
    password: String,
}

async fn recovery_page(
    State(st): State<AppState>,
    CurrentParent(me): CurrentParent,
    Path(id): Path<i64>,
) -> WebResult {
    let (Some(dev), Some(password)) = (
        db::device(&st.db, id).await?,
        db::recovery_password(&st.db, id).await?,
    ) else {
        return not_found();
    };
    render(RecoveryPage {
        me: me.display_name,
        nav: "computers",
        name: dev.name,
        password,
    })
}
