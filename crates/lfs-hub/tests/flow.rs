//! End-to-end tests of the hub through its HTTP interface.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use lfs_hub::{app, db, ensure_setup_code, AppState};
use serde_json::{json, Value};
use tower::ServiceExt;

const HOST: &str = "hub.test";

struct Hub {
    app: Router,
    state: AppState,
    cookie: Option<String>,
}

struct Res {
    status: StatusCode,
    location: Option<String>,
    set_cookie: Option<String>,
    body: String,
}

impl Hub {
    async fn new() -> Self {
        let db = db::open("sqlite::memory:").await.unwrap();
        let state = AppState::new(db, b"test CA certificate".to_vec());
        Hub {
            app: app(state.clone()),
            state,
            cookie: None,
        }
    }

    async fn send(&self, req: Request<Body>) -> Res {
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let hv = |n| {
            res.headers()
                .get(n)
                .map(|v: &header::HeaderValue| v.to_str().unwrap().to_owned())
        };
        let location = hv(header::LOCATION);
        let set_cookie = hv(header::SET_COOKIE);
        let body = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
            .unwrap();
        Res {
            status,
            location,
            set_cookie,
            body,
        }
    }

    fn base(&self, method: &str, uri: &str) -> axum::http::request::Builder {
        let mut b = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, HOST);
        if let Some(c) = &self.cookie {
            b = b.header(header::COOKIE, c);
        }
        b
    }

    async fn get(&self, uri: &str) -> Res {
        self.send(self.base("GET", uri).body(Body::empty()).unwrap())
            .await
    }

    async fn post(&self, uri: &str, form: &str) -> Res {
        let req = self
            .base("POST", uri)
            .header(header::ORIGIN, format!("http://{HOST}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(form.to_owned()))
            .unwrap();
        self.send(req).await
    }

    async fn post_json(&self, uri: &str, body: Value) -> Res {
        let req = self
            .base("POST", uri)
            .header(header::ORIGIN, format!("http://{HOST}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.send(req).await
    }

    async fn api(
        &self,
        method: &str,
        uri: &str,
        token: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let b = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, HOST)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json");
        let res = self
            .send(
                b.body(Body::from(body.map(|v| v.to_string()).unwrap_or_default()))
                    .unwrap(),
            )
            .await;
        (
            res.status,
            serde_json::from_str(&res.body).unwrap_or(Value::Null),
        )
    }

    /// Run first-time setup and stay signed in as "mum".
    async fn set_up(&mut self) {
        let code = ensure_setup_code(&self.state).await.unwrap().unwrap();
        let r = self
            .post("/setup", &format!("code={code}&display_name=Mum&username=mum&passphrase=longenough&passphrase2=longenough"))
            .await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
        self.cookie = Some(r.set_cookie.unwrap().split(';').next().unwrap().to_owned());
    }

    /// Add a computer on the Computers page and pair it like the agent does.
    async fn add_computer(&self, name: &str) -> String {
        let r = self.post("/computers", &format!("name={name}")).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
        let page = self.get("/computers").await.body;
        let start = page.find("<p class=\"code\">").unwrap() + "<p class=\"code\">".len();
        let code = page[start..start + 7].to_owned(); // "123 456"
        self.pair(&code).await.expect("pairing works")
    }

    /// The agent's side of pairing. Returns the computer's key, or the HTTP status.
    async fn pair(&self, code: &str) -> Result<String, StatusCode> {
        let ca_fp = lfs_net::fingerprint(b"test CA certificate");
        let (ours, msg) = lfs_net::Pairing::agent(code);
        let (s, v) = self
            .call(
                "POST",
                "/api/v1/pair/start",
                None,
                Some(json!({ "msg": lfs_net::b64(&msg) })),
            )
            .await;
        if s != StatusCode::OK {
            return Err(s);
        }
        let key = ours
            .finish(&lfs_net::unb64(v["msg"].as_str().unwrap()).unwrap())
            .unwrap();
        let hub_ok = key.check_hub_proof(
            &ca_fp,
            &lfs_net::unb64(v["proof"].as_str().unwrap()).unwrap(),
        );
        // A wrong code shows up here first: the agent stops, but tells the hub so the try counts.
        let proof = key.agent_proof(&ca_fp);
        let body =
            json!({ "session": v["session"], "proof": lfs_net::b64(&proof), "hostname": "kidpc" });
        let (s, v) = self
            .call("POST", "/api/v1/pair/finish", None, Some(body))
            .await;
        if s != StatusCode::OK {
            return Err(s);
        }
        assert!(
            hub_ok,
            "hub proof must check out when the hub accepted ours"
        );
        Ok(v["token"].as_str().unwrap().to_owned())
    }

    async fn call(
        &self,
        method: &str,
        uri: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut b = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, HOST)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(t) = token {
            b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let res = self
            .send(
                b.body(Body::from(body.map(|v| v.to_string()).unwrap_or_default()))
                    .unwrap(),
            )
            .await;
        (
            res.status,
            serde_json::from_str(&res.body).unwrap_or(Value::Null),
        )
    }
}

#[tokio::test]
async fn first_run_setup() {
    let mut hub = Hub::new().await;
    let r = hub.get("/").await;
    assert_eq!(r.location.as_deref(), Some("/setup"));
    assert_eq!(hub.get("/login").await.location.as_deref(), Some("/setup"));
    let code = ensure_setup_code(&hub.state).await.unwrap().unwrap();
    assert_eq!(code.len(), 8);

    let r = hub.post("/setup", "code=00000000&display_name=Mum&username=mum&passphrase=longenough&passphrase2=longenough").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.body.contains("setup code is not right"));

    let r = hub
        .post(
            "/setup",
            &format!(
                "code={code}&display_name=Mum&username=mum&passphrase=short&passphrase2=short"
            ),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.body.contains("at least 8"));

    hub.set_up().await;
    assert_eq!(hub.get("/").await.status, StatusCode::OK);
    assert!(
        ensure_setup_code(&hub.state).await.unwrap().is_none(),
        "no setup code once a parent exists"
    );
    hub.cookie = None;
    assert_eq!(hub.get("/setup").await.location.as_deref(), Some("/login"));
}

#[tokio::test]
async fn sign_in_and_throttle() {
    let mut hub = Hub::new().await;
    hub.set_up().await;
    hub.cookie = None;
    assert_eq!(hub.get("/").await.location.as_deref(), Some("/login"));
    for _ in 0..5 {
        assert_eq!(
            hub.post("/login", "username=mum&passphrase=wrong")
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );
    }
    let r = hub
        .post("/login", "username=mum&passphrase=longenough")
        .await;
    assert_eq!(
        r.status,
        StatusCode::TOO_MANY_REQUESTS,
        "locked even with the right passphrase"
    );
    hub.state.throttle.succeeded("mum");
    let r = hub
        .post("/login", "username=MUM&passphrase=longenough")
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let cookie = r.set_cookie.unwrap();
    for attr in ["Secure", "HttpOnly", "SameSite=Strict"] {
        assert!(cookie.split("; ").any(|a| a == attr), "{attr} in {cookie}");
    }
    hub.cookie = Some(cookie.split(';').next().unwrap().to_owned());
    assert_eq!(hub.get("/").await.status, StatusCode::OK);
    hub.post("/logout", "").await;
    assert_eq!(
        hub.get("/").await.location.as_deref(),
        Some("/login"),
        "session gone after sign-out"
    );
}

#[tokio::test]
async fn cross_site_posts_are_blocked() {
    let mut hub = Hub::new().await;
    hub.set_up().await;
    let req = hub
        .base("POST", "/children")
        .header(header::ORIGIN, "http://evil.example")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("username=kid&display_name=Kid"))
        .unwrap();
    assert_eq!(hub.send(req).await.status, StatusCode::FORBIDDEN);
    let req = hub
        .base("POST", "/children")
        .body(Body::from("username=kid&display_name=Kid"))
        .unwrap();
    assert_eq!(
        hub.send(req).await.status,
        StatusCode::FORBIDDEN,
        "no Origin at all"
    );
    assert!(db::children(&hub.state.db).await.unwrap().is_empty());
}

#[tokio::test]
async fn request_approve_flow() {
    let mut hub = Hub::new().await;
    hub.set_up().await;
    assert_eq!(
        hub.post(
            "/children",
            "username=kid&display_name=%3Cb%3EKid%3C%2Fb%3E"
        )
        .await
        .status,
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        hub.post("/children", "username=Bad+Name&display_name=X")
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    let token = hub.add_computer("Study+PC").await;
    let other = hub.add_computer("Lounge+PC").await;

    // Unknown token and unknown child
    let (s, _) = hub
        .api(
            "POST",
            "/api/v1/device/login",
            "nope",
            Some(json!({"child": "kid"})),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (_, v) = hub
        .api(
            "POST",
            "/api/v1/device/login",
            &token,
            Some(json!({"child": "stranger"})),
        )
        .await;
    assert_eq!(v["status"], "unknown_child");

    // Kid asks; the parent sees it, with the name escaped
    let (s, v) = hub
        .api(
            "POST",
            "/api/v1/device/login",
            &token,
            Some(json!({"child": "kid", "service": "gdm-password"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["status"], "pending");
    let id = v["request_id"].as_i64().unwrap();
    let page = hub.get("/live").await.body;
    assert!(
        !page.contains("<b>Kid</b>") && page.contains("Kid&#60;/b&#62;"),
        "names are escaped: {page}"
    );
    assert!(page.contains("Study PC") && page.contains("30 min"));

    // Another computer can't read this request
    let (s, _) = hub
        .api(
            "GET",
            &format!("/api/v1/device/requests/{id}"),
            &other,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // The computer waits; the parent approves meanwhile
    let waiter = {
        let app = hub.app.clone();
        let token = token.clone();
        tokio::spawn(async move {
            let req = Request::builder()
                .uri(format!("/api/v1/device/requests/{id}?wait=10"))
                .header(header::HOST, HOST)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap();
            let res = app.oneshot(req).await.unwrap();
            let body = res.into_body().collect().await.unwrap().to_bytes();
            serde_json::from_slice::<Value>(&body).unwrap()
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let started = std::time::Instant::now();
    assert_eq!(
        hub.post(&format!("/requests/{id}/approve"), "minutes=30")
            .await
            .status,
        StatusCode::SEE_OTHER
    );
    let v = waiter.await.unwrap();
    assert!(
        started.elapsed().as_secs() < 2,
        "the waiting computer hears at once"
    );
    assert_eq!(v["status"], "granted");
    assert!((1790..=1800).contains(&v["remaining_secs"].as_i64().unwrap()));

    // A second approve on the answered request adds nothing
    hub.post(&format!("/requests/{id}/approve"), "minutes=30")
        .await;
    let (_, v) = hub.api("GET", "/api/v1/device/grants", &token, None).await;
    assert_eq!(v[0]["child"], "kid");
    assert!(v[0]["remaining_secs"].as_i64().unwrap() <= 1800);

    // Next login is let straight in; extend; end now
    let (_, v) = hub
        .api(
            "POST",
            "/api/v1/device/login",
            &other,
            Some(json!({"child": "kid"})),
        )
        .await;
    assert_eq!(v["status"], "granted");
    let child_id = db::child_by_username(&hub.state.db, "kid")
        .await
        .unwrap()
        .unwrap()
        .id;
    hub.post(&format!("/children/{child_id}/extend"), "minutes=15")
        .await;
    assert!(
        db::remaining(&hub.state.db, child_id)
            .await
            .unwrap()
            .unwrap()
            > 2600
    );
    hub.post(&format!("/children/{child_id}/end"), "").await;
    let (_, v) = hub.api("GET", "/api/v1/device/grants", &token, None).await;
    assert_eq!(v, json!([]));
}

#[tokio::test]
async fn deny_cancel_and_custom() {
    let mut hub = Hub::new().await;
    hub.set_up().await;
    hub.post("/children", "username=kid&display_name=Kid").await;
    let token = hub.add_computer("PC").await;
    let ask = || {
        hub.api(
            "POST",
            "/api/v1/device/login",
            &token,
            Some(json!({"child": "kid"})),
        )
    };

    let id = ask().await.1["request_id"].as_i64().unwrap();
    hub.post(&format!("/requests/{id}/deny"), "").await;
    let (_, v) = hub
        .api(
            "GET",
            &format!("/api/v1/device/requests/{id}"),
            &token,
            None,
        )
        .await;
    assert_eq!(v["status"], "denied");

    let id = ask().await.1["request_id"].as_i64().unwrap();
    let (s, _) = hub
        .api(
            "POST",
            &format!("/api/v1/device/requests/{id}/cancel"),
            &token,
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(!hub.get("/live").await.body.contains("wants to use"));

    let id = ask().await.1["request_id"].as_i64().unwrap();
    hub.post(&format!("/requests/{id}/approve"), "minutes=0")
        .await; // invalid: ignored
    let (_, v) = hub
        .api(
            "GET",
            &format!("/api/v1/device/requests/{id}"),
            &token,
            None,
        )
        .await;
    assert_eq!(v["status"], "pending");
    hub.post(&format!("/requests/{id}/approve"), "custom=45")
        .await;
    let (_, v) = hub
        .api(
            "GET",
            &format!("/api/v1/device/requests/{id}"),
            &token,
            None,
        )
        .await;
    assert_eq!(v["status"], "granted");
    assert!((2690..=2700).contains(&v["remaining_secs"].as_i64().unwrap()));
}

#[tokio::test]
async fn second_parent_and_passphrase_change() {
    let mut hub = Hub::new().await;
    hub.set_up().await;
    let r = hub
        .post(
            "/parents",
            "display_name=Dad&username=dad&passphrase=dadpass12&passphrase2=dadpass12",
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(hub.get("/parents").await.body.contains("Dad"));
    let r = hub
        .post(
            "/account/passphrase",
            "current=wrong&passphrase=newpass12&passphrase2=newpass12",
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = hub
        .post(
            "/account/passphrase",
            "current=longenough&passphrase=newpass12&passphrase2=newpass12",
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let old = hub
        .cookie
        .replace(r.set_cookie.unwrap().split(';').next().unwrap().to_owned());
    assert_eq!(
        hub.get("/").await.status,
        StatusCode::OK,
        "new session works"
    );
    let new = hub.cookie.replace(old.unwrap());
    assert_eq!(
        hub.get("/").await.location.as_deref(),
        Some("/login"),
        "old session ended"
    );
    hub.cookie = new;
    hub.cookie = None;
    assert_eq!(
        hub.post("/login", "username=dad&passphrase=dadpass12")
            .await
            .status,
        StatusCode::SEE_OTHER
    );
}

#[tokio::test]
async fn security_headers_present() {
    let hub = Hub::new().await;
    let res = hub
        .app
        .clone()
        .oneshot(
            Request::get("/login")
                .header(header::HOST, HOST)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let csp = res
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("default-src 'self'"));
    assert_eq!(
        res.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    // "no-referrer" would make browsers send `Origin: null` and break every form.
    assert_eq!(
        res.headers().get(header::REFERRER_POLICY).unwrap(),
        "same-origin"
    );
}

#[tokio::test]
async fn pairing_codes() {
    let mut hub = Hub::new().await;
    hub.set_up().await;

    // No code yet
    assert_eq!(hub.pair("123456").await, Err(StatusCode::NOT_FOUND));

    // Wrong code: refused, and the code is used up after 5 tries
    hub.post("/computers", "name=Study+PC").await;
    let page = hub.get("/computers").await.body;
    assert!(page.contains("sudo lfs-agent pair") && page.contains("Study PC"));
    let code = db::active_pair_code(&hub.state.db)
        .await
        .unwrap()
        .unwrap()
        .code;
    let wrong = if code == "000000" { "111111" } else { "000000" };
    for _ in 0..4 {
        assert_eq!(hub.pair(wrong).await, Err(StatusCode::FORBIDDEN));
    }
    assert_eq!(hub.pair(wrong).await, Err(StatusCode::FORBIDDEN));
    assert_eq!(
        hub.pair(&code).await,
        Err(StatusCode::NOT_FOUND),
        "locked after 5 tries, even with the right code"
    );

    // Right code: paired, code used up, computer listed with its host name
    hub.post("/computers", "name=Study+PC").await;
    let code = db::active_pair_code(&hub.state.db)
        .await
        .unwrap()
        .unwrap()
        .code;
    let token = hub
        .pair(&format!("{}-{}", &code[..3], &code[3..]))
        .await
        .unwrap();
    assert_eq!(token.len(), 64);
    assert_eq!(
        hub.pair(&code).await,
        Err(StatusCode::NOT_FOUND),
        "single use"
    );
    let page = hub.get("/computers").await.body;
    assert!(
        page.contains("Study PC")
            && page.contains("kidpc")
            && !page.contains("sudo lfs-agent pair")
    );
    let (s, _) = hub.api("GET", "/api/v1/device/grants", &token, None).await;
    assert_eq!(s, StatusCode::OK, "the new key works");

    // Cancel
    hub.post("/computers", "name=Lounge+PC").await;
    hub.post("/computers/pairing/cancel", "").await;
    assert!(db::active_pair_code(&hub.state.db).await.unwrap().is_none());

    // Removing a computer revokes its key
    let id = db::devices(&hub.state.db).await.unwrap()[0].id;
    hub.post(&format!("/computers/{id}/delete"), "").await;
    let (s, _) = hub.api("GET", "/api/v1/device/grants", &token, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn http_site_offers_certificate_and_redirects() {
    let hub = Hub::new().await;
    let app = lfs_hub::http_app(hub.state.clone(), 8443);
    let get = |uri: &str| {
        let app = app.clone();
        let req = Request::get(uri)
            .header(header::HOST, "192.168.1.5:8080")
            .body(Body::empty())
            .unwrap();
        async move { app.oneshot(req).await.unwrap() }
    };
    let res = get("/ca.crt").await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"test CA certificate");
    let res = get("/ca.pem").await;
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        &body[..],
        b"-----BEGIN CERTIFICATE-----\ndGVzdCBDQSBjZXJ0aWZpY2F0ZQ==\n-----END CERTIFICATE-----\n"
    );
    let res = get("/").await;
    let body =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(body.contains("https://192.168.1.5:8443/"));
    let res = get("/computers").await;
    assert_eq!(
        res.headers()[header::LOCATION],
        "https://192.168.1.5:8443/computers"
    );
}

#[tokio::test]
async fn child_asks_for_more_time() {
    let mut hub = Hub::new().await;
    hub.set_up().await;
    hub.post("/children", "username=kid&display_name=Kid").await;
    let token = hub.add_computer("Study+PC").await;

    let more = |m: u32| json!({"child": "kid", "minutes": m});
    let (s, _) = hub
        .api("POST", "/api/v1/device/more", &token, Some(more(0)))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, v) = hub
        .api(
            "POST",
            "/api/v1/device/more",
            &token,
            Some(json!({"child": "stranger", "minutes": 30})),
        )
        .await;
    assert_eq!(v["status"], "unknown_child");

    // Kid has 10 minutes and asks for 30 more.
    let kid = db::child_by_username(&hub.state.db, "kid")
        .await
        .unwrap()
        .unwrap();
    let mum = 1;
    db::approve(&hub.state.db, kid.id, 10, mum).await.unwrap();
    let (s, v) = hub
        .api("POST", "/api/v1/device/more", &token, Some(more(30)))
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "pending");
    let id = v["request_id"].as_i64().unwrap();

    let page = hub.get("/live").await.body;
    assert!(
        page.contains("asks for <b>30 min</b> more on <b>Study PC</b>"),
        "{page}"
    );
    assert!(page.contains("Give 30 min"));

    let r = hub
        .post(&format!("/requests/{id}/approve"), "minutes=30")
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let (_, v) = hub
        .api(
            "GET",
            &format!("/api/v1/device/requests/{id}?wait=0"),
            &token,
            None,
        )
        .await;
    assert_eq!(v["status"], "granted");
    let left = v["remaining_secs"].as_i64().unwrap();
    assert!(
        (39 * 60..=40 * 60).contains(&left),
        "added to the 10 min: {left}"
    );

    // Not now
    let (_, v) = hub
        .api("POST", "/api/v1/device/more", &token, Some(more(15)))
        .await;
    let id = v["request_id"].as_i64().unwrap();
    hub.post(&format!("/requests/{id}/deny"), "").await;
    let (_, v) = hub
        .api(
            "GET",
            &format!("/api/v1/device/requests/{id}?wait=0"),
            &token,
            None,
        )
        .await;
    assert_eq!(v["status"], "denied");
}

#[tokio::test]
async fn computer_reports_local_time() {
    let mut hub = Hub::new().await;
    hub.set_up().await;
    hub.post("/children", "username=kid&display_name=Kid").await;
    let token = hub.add_computer("Study+PC").await;
    let (s, _) = hub
        .api(
            "POST",
            "/api/v1/device/local-grant",
            &token,
            Some(json!({"child": "kid", "remaining_secs": 0})),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = hub
        .api(
            "POST",
            "/api/v1/device/local-grant",
            &token,
            Some(json!({"child": "kid", "remaining_secs": 900})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "granted");
    let page = hub.get("/live").await.body;
    assert!(page.contains("<b>Kid</b>: 15 min left"), "{page}");
    assert!(page.contains("End now"));
}

/// Records pushes instead of sending them, and answers with `status`.
#[derive(Clone, Default)]
struct Recorder {
    sent: std::sync::Arc<std::sync::Mutex<Vec<Request<Vec<u8>>>>>,
    status: std::sync::Arc<std::sync::atomic::AtomicU16>,
}

impl lfs_hub::push::Transport for Recorder {
    fn send(
        &self,
        req: Request<Vec<u8>>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<u16, String>> + Send + '_>> {
        self.sent.lock().unwrap().push(req);
        let s = self.status.load(std::sync::atomic::Ordering::Relaxed);
        Box::pin(async move { Ok(s) })
    }
}

/// A browser's push keys, as `PushSubscription.toJSON()` gives them.
fn browser_keys() -> (web_push_native::p256::SecretKey, [u8; 16], Value) {
    use base64ct::{Base64UrlUnpadded, Encoding};
    use web_push_native::p256::elliptic_curve::sec1::ToSec1Point;
    use web_push_native::p256::elliptic_curve::Generate;
    let secret = web_push_native::p256::SecretKey::generate();
    let public = secret.public_key().as_affine().to_sec1_point(false);
    let auth: [u8; 16] = rand::random();
    let keys = json!({
        "p256dh": Base64UrlUnpadded::encode_string(public.as_bytes()),
        "auth": Base64UrlUnpadded::encode_string(&auth),
    });
    (secret, auth, keys)
}

async fn wait_for_pushes(rec: &Recorder, n: usize) {
    for _ in 0..100 {
        if rec.sent.lock().unwrap().len() >= n {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!(
        "expected {n} push(es), got {}",
        rec.sent.lock().unwrap().len()
    );
}

#[tokio::test]
async fn phones_get_notified_of_requests() {
    let rec = Recorder::default();
    rec.status.store(201, std::sync::atomic::Ordering::Relaxed);
    let db = db::open("sqlite::memory:").await.unwrap();
    let mut state = AppState::new(db, b"test CA certificate".to_vec());
    let pusher = lfs_hub::push::Pusher::load(&state.db, Box::new(rec.clone()))
        .await
        .unwrap();
    let public_key = pusher.public_key.clone();
    state.pusher = Some(std::sync::Arc::new(pusher));
    let mut hub = Hub {
        app: app(state.clone()),
        state,
        cookie: None,
    };
    hub.set_up().await;
    hub.post("/children", "username=kid&display_name=Kid").await;
    let token = hub.add_computer("Study+PC").await;

    // The page gets the key to subscribe with; the same one after a restart.
    let r = hub.get("/push/key").await;
    let v: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["key"], public_key.as_str());
    let again = lfs_hub::push::Pusher::load(&hub.state.db, Box::new(Recorder::default()))
        .await
        .unwrap();
    assert_eq!(again.public_key, public_key, "VAPID key is kept");

    // Subscribing: only HTTPS push endpoints, only from the hub's own pages.
    let (secret, auth, keys) = browser_keys();
    let endpoint = "https://push.example.com/send/abc";
    let r = hub
        .post_json(
            "/push/subscribe",
            json!({"endpoint": "http://10.0.0.1/x", "keys": keys}),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let req = hub
        .base("POST", "/push/subscribe")
        .header(header::ORIGIN, "https://evil.example")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"endpoint": endpoint, "keys": keys}).to_string(),
        ))
        .unwrap();
    assert_eq!(hub.send(req).await.status, StatusCode::FORBIDDEN);
    let r = hub
        .post_json(
            "/push/subscribe",
            json!({"endpoint": endpoint, "keys": keys, "label": "Android"}),
        )
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.body);

    // A child at the login screen: one push, encrypted for that browser.
    let (_, v) = hub
        .api(
            "POST",
            "/api/v1/device/login",
            &token,
            Some(json!({"child": "kid", "service": "gdm-password"})),
        )
        .await;
    let id = v["request_id"].as_i64().unwrap();
    wait_for_pushes(&rec, 1).await;
    let push = rec.sent.lock().unwrap().remove(0);
    assert_eq!(push.uri(), endpoint);
    assert_eq!(push.headers()["Content-Encoding"], "aes128gcm");
    assert_eq!(push.headers()["Urgency"], "high");
    assert_eq!(push.headers()["TTL"], "300");
    assert!(push.headers()["Authorization"]
        .to_str()
        .unwrap()
        .starts_with("vapid t="));
    let plain = web_push_native::decrypt(push.into_body(), &secret, &auth).unwrap();
    let msg: Value = serde_json::from_slice(&plain).unwrap();
    assert_eq!(msg["title"], "Kid asks for time");
    assert_eq!(msg["body"], "Kid wants to use Study PC.");
    assert_eq!(msg["request_id"], id);

    // Asking again for the same request doesn't notify twice.
    hub.api(
        "POST",
        "/api/v1/device/login",
        &token,
        Some(json!({"child": "kid", "service": "gdm-password"})),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(rec.sent.lock().unwrap().is_empty());

    // The service worker's "Give 30 min" button posts the usual form.
    let r = hub
        .post(&format!("/requests/{id}/approve"), "minutes=30")
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);

    // Test button; then the push service says the subscription is gone.
    let r = hub.post_json("/push/test", json!({})).await;
    assert_eq!(r.body, r#"{"sent":1}"#);
    rec.sent.lock().unwrap().clear();
    rec.status.store(410, std::sync::atomic::Ordering::Relaxed);
    let r = hub.post_json("/push/test", json!({})).await;
    assert_eq!(r.body, r#"{"sent":0}"#);
    assert!(db::push_subscriptions(&hub.state.db, None)
        .await
        .unwrap()
        .is_empty());

    // Turning off removes it too.
    hub.post_json(
        "/push/subscribe",
        json!({"endpoint": endpoint, "keys": keys}),
    )
    .await;
    let r = hub
        .post_json("/push/unsubscribe", json!({"endpoint": endpoint}))
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(db::push_subscriptions(&hub.state.db, None)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn hub_serves_the_app_files() {
    let hub = Hub::new().await;
    let sw = hub.get("/sw.js").await;
    assert_eq!(sw.status, StatusCode::OK);
    assert!(sw.body.contains("showNotification"));
    let m: Value = serde_json::from_str(&hub.get("/manifest.webmanifest").await.body).unwrap();
    assert_eq!(m["display"], "standalone");
    assert_eq!(hub.get("/static/icon.svg").await.status, StatusCode::OK);
    // Needs a signed-in parent.
    assert_ne!(hub.get("/push/key").await.status, StatusCode::OK);
}

#[tokio::test]
async fn offline_rules_and_parent_codes() {
    let mut hub = Hub::new().await;
    hub.set_up().await;
    hub.post("/children", "username=kid&display_name=Kid").await;
    let token = hub.add_computer("Study+PC").await;

    let (s, _) = hub.call("GET", "/api/v1/device/offline", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, v) = hub.api("GET", "/api/v1/device/offline", &token, None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let secret = v["code_secret"].as_str().unwrap().to_owned();
    assert_eq!(
        lfs_net::totp::from_base32(&secret).unwrap().len(),
        lfs_net::totp::SECRET_LEN
    );
    assert_eq!(
        v["children"],
        json!([{"child": "kid", "mode": "code", "minutes": 60}])
    );
    let (_, again) = hub.api("GET", "/api/v1/device/offline", &token, None).await;
    assert_eq!(again["code_secret"], secret, "the secret stays the same");

    // A parent changes the rule on the Children page.
    let kid = db::child_by_username(&hub.state.db, "kid")
        .await
        .unwrap()
        .unwrap();
    let page = hub.get("/children").await.body;
    assert!(page.contains("Ask for a parent code"), "{page}");
    for bad in [
        "mode=bogus&minutes=30",
        "mode=daily&minutes=0",
        "mode=daily&minutes=2000",
        "mode=daily",
    ] {
        let r = hub
            .post(&format!("/children/{}/offline", kid.id), bad)
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let r = hub
        .post("/children/9999/offline", "mode=block&minutes=30")
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = hub
        .post(
            &format!("/children/{}/offline", kid.id),
            "mode=daily&minutes=45",
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    let (_, v) = hub.api("GET", "/api/v1/device/offline", &token, None).await;
    assert_eq!(
        v["children"],
        json!([{"child": "kid", "mode": "daily", "minutes": 45}])
    );
    assert!(hub
        .get("/children")
        .await
        .body
        .contains("value=\"daily\" selected"));

    // The QR code page for the computer.
    let dev = db::devices(&hub.state.db).await.unwrap().remove(0);
    let computers = hub.get("/computers").await.body;
    assert!(computers.contains(&format!("/computers/{}/code", dev.id)));
    let r = hub.get(&format!("/computers/{}/code", dev.id)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.body.contains("<svg") && !r.body.contains("<?xml"),
        "{}",
        r.body
    );
    assert!(r.body.contains(&secret[..4]), "the secret for typing in");
    assert_eq!(
        hub.get("/computers/9999/code").await.status,
        StatusCode::NOT_FOUND
    );

    // Making a new one changes what the computer gets.
    let r = hub
        .post(&format!("/computers/{}/code/reset", dev.id), "")
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let (_, v) = hub.api("GET", "/api/v1/device/offline", &token, None).await;
    assert_ne!(v["code_secret"], secret);

    // Signed out: no QR code.
    hub.cookie = None;
    let r = hub.get(&format!("/computers/{}/code", dev.id)).await;
    assert_ne!(r.status, StatusCode::OK);
    assert!(!r.body.contains("<svg"));
}

#[tokio::test]
async fn computers_report_status() {
    let mut hub = Hub::new().await;
    hub.set_up().await;
    hub.post("/children", "username=kid&display_name=Kid").await;
    let token = hub.add_computer("Study+PC").await;
    let now = lfs_hub::util::now();

    let (s, _) = hub
        .api(
            "POST",
            "/api/v1/device/status",
            &token,
            Some(json!({"logged_in": ["Bad Name"], "clock": now})),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = hub
        .api(
            "POST",
            "/api/v1/device/status",
            &token,
            Some(json!({"logged_in": ["kid"], "clock": now + 600})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["want_recovery_password"], true);
    assert!((v["now"].as_i64().unwrap() - now).abs() < 5);
    let page = hub.get("/computers").await.body;
    assert!(page.contains("Its clock is 10 min fast."), "{page}");
    assert!(!page.contains("Boot password"));

    let (_, v) = hub
        .api(
            "POST",
            "/api/v1/device/status",
            &token,
            Some(json!({"logged_in": ["kid"], "clock": now, "recovery_password": "plum-river-42"})),
        )
        .await;
    assert_eq!(v["want_recovery_password"], false);
    let page = hub.get("/computers").await.body;
    assert!(!page.contains("clock is"), "clock is right again");
    let dev = db::devices(&hub.state.db).await.unwrap().remove(0);
    let r = hub.get(&format!("/computers/{}/recovery", dev.id)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("plum-river-42"));
    // Not sent again; the stored one stays.
    let (_, v) = hub
        .api(
            "POST",
            "/api/v1/device/status",
            &token,
            Some(json!({"logged_in": ["kid"], "clock": now})),
        )
        .await;
    assert_eq!(v["want_recovery_password"], false);

    // It goes quiet while Kid is logged in.
    let live = hub.get("/live").await.body;
    assert!(!live.contains("Not reporting"));
    sqlx::query("UPDATE devices SET last_seen = last_seen - 200")
        .execute(&hub.state.db)
        .await
        .unwrap();
    let live = hub.get("/live").await.body;
    assert!(live.contains("Not reporting"), "{live}");
    assert!(live.contains("while <b>Kid</b> was using it"), "{live}");
    let before = lfs_hub::util::now() - db::QUIET_AFTER_SECS;
    assert_eq!(
        db::take_new_quiet(&hub.state.db, before)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        db::take_new_quiet(&hub.state.db, before)
            .await
            .unwrap()
            .is_empty(),
        "parents are told once"
    );
    assert_eq!(
        lfs_hub::push::quiet_message(dev.id, "Study PC", "Kid").title,
        "Study PC stopped reporting"
    );

    // Back, then shut down cleanly: nothing to warn about.
    let (s, _) = hub
        .api(
            "POST",
            "/api/v1/device/status",
            &token,
            Some(json!({"logged_in": ["kid"], "clock": now, "stopping": true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    sqlx::query("UPDATE devices SET last_seen = last_seen - 200")
        .execute(&hub.state.db)
        .await
        .unwrap();
    assert!(!hub.get("/live").await.body.contains("Not reporting"));
    assert!(db::take_new_quiet(&hub.state.db, lfs_hub::util::now())
        .await
        .unwrap()
        .is_empty());

    hub.cookie = None;
    assert_ne!(
        hub.get(&format!("/computers/{}/recovery", dev.id))
            .await
            .status,
        StatusCode::OK
    );
}
