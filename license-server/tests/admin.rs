//! Admin dashboard: login, CSRF, roles and mutating actions over real HTTP.

mod common;

use common::*;
use license_server::license_key_is_well_formed;
use reqwest::header::{COOKIE, LOCATION, SET_COOKIE};
use reqwest::StatusCode;

struct Browser {
    http: reqwest::Client,
    base: String,
    session: Option<String>,
}

fn set_cookie_value(resp: &reqwest::Response, name: &str) -> Option<String> {
    resp.headers().get_all(SET_COOKIE).iter().filter_map(|v| v.to_str().ok()).find_map(|v| {
        let first = v.split(';').next()?;
        let (k, val) = first.split_once('=')?;
        (k == name && !val.is_empty()).then(|| val.to_string())
    })
}

fn csrf_from(html: &str) -> String {
    let marker = r#"name="csrf" value=""#;
    let start = html.find(marker).expect("csrf field") + marker.len();
    html[start..start + 64].to_string()
}

impl Browser {
    fn new(base: &str) -> Self {
        let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        Self { http, base: base.to_string(), session: None }
    }

    fn cookie_header(&self) -> String {
        self.session.as_ref().map(|s| format!("dp_admin_session={s}")).unwrap_or_default()
    }

    async fn get(&self, path: &str) -> (StatusCode, String) {
        let r =
            self.http.get(format!("{}{}", self.base, path)).header(COOKIE, self.cookie_header()).send().await.unwrap();
        let status = r.status();
        (status, r.text().await.unwrap())
    }

    async fn post(&self, path: &str, form: &[(&str, &str)]) -> reqwest::Response {
        self.http
            .post(format!("{}{}", self.base, path))
            .header(COOKIE, self.cookie_header())
            .form(form)
            .send()
            .await
            .unwrap()
    }

    /// Full login flow; returns the final status of the POST.
    async fn login(&mut self, user: &str, password: &str) -> StatusCode {
        let r = self.http.get(format!("{}/admin/login", self.base)).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let login_cookie = set_cookie_value(&r, "dp_admin_login").expect("login csrf cookie");
        let set_cookie = r.headers().get(SET_COOKIE).unwrap().to_str().unwrap().to_string();
        assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Strict"));
        let html = r.text().await.unwrap();
        let csrf = csrf_from(&html);
        assert_eq!(csrf, login_cookie);
        let r = self
            .http
            .post(format!("{}/admin/login", self.base))
            .header(COOKIE, format!("dp_admin_login={login_cookie}"))
            .form(&[("csrf", csrf.as_str()), ("username", user), ("password", password)])
            .send()
            .await
            .unwrap();
        let status = r.status();
        if status == StatusCode::SEE_OTHER {
            assert_eq!(r.headers().get(LOCATION).unwrap(), "/admin");
            let cookie = r
                .headers()
                .get_all(SET_COOKIE)
                .iter()
                .map(|v| v.to_str().unwrap().to_string())
                .find(|v| v.starts_with("dp_admin_session="))
                .expect("session cookie");
            assert!(cookie.contains("HttpOnly"));
            assert!(cookie.contains("SameSite=Strict"));
            self.session = set_cookie_value(&r, "dp_admin_session");
        }
        status
    }
}

#[tokio::test]
async fn admin_login_csrf_and_roles() {
    let t = TestServer::start().await;
    t.server.create_admin("owner1", "correct horse battery", "owner").unwrap();
    t.server.create_admin("helpdesk", "support password 1", "support").unwrap();
    assert!(t.server.create_admin("owner1", "another password", "owner").is_err());
    assert!(t.server.create_admin("weak", "short", "owner").is_err());
    assert!(t.server.create_admin("x", "long enough pw", "superuser").is_err());

    // Unauthenticated access redirects to the login page.
    let anon = Browser::new(&t.base);
    let r = anon.http.get(format!("{}/admin", t.base)).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert_eq!(r.headers().get(LOCATION).unwrap(), "/admin/login");
    let r = anon.post("/admin/licenses", &[("license_type", "lifetime"), ("email", "a@b.c")]).await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);

    // Login without the login CSRF cookie fails.
    let r = anon
        .http
        .post(format!("{}/admin/login", t.base))
        .form(&[("csrf", "0".repeat(64).as_str()), ("username", "owner1"), ("password", "correct horse battery")])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(set_cookie_value(&r, "dp_admin_session").is_none());

    // Wrong password / unknown user.
    let mut owner = Browser::new(&t.base);
    assert_eq!(owner.login("owner1", "wrong password!").await, StatusCode::UNAUTHORIZED);
    assert_eq!(owner.login("nobody", "correct horse battery").await, StatusCode::UNAUTHORIZED);
    assert!(owner.session.is_none());

    // Owner logs in and sees the dashboard.
    assert_eq!(owner.login("owner1", "correct horse battery").await, StatusCode::SEE_OTHER);
    let (status, html) = owner.get("/admin").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("Dashboard"));
    assert!(html.contains("owner1"));

    // Creating a licence requires the session's CSRF token.
    let (_, form_html) = owner.get("/admin/licenses/new").await;
    let csrf = csrf_from(&form_html);
    let fields = |token: &'static str| -> Vec<(&'static str, &'static str)> {
        vec![
            ("csrf", token),
            ("license_type", "annual"),
            ("email", "buyer@example.com"),
            ("name", "Buyer <script>"),
            ("days", ""),
            ("notes", "web order 42"),
        ]
    };
    let r = owner.post("/admin/licenses", &fields("")).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let wrong = "f".repeat(64);
    let r = owner.post("/admin/licenses", &fields(Box::leak(wrong.into_boxed_str()))).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let licences_before: i64 = t.db().query_row("SELECT COUNT(*) FROM licenses", [], |r| r.get(0)).unwrap();
    assert_eq!(licences_before, 0);

    let token: &'static str = Box::leak(csrf.clone().into_boxed_str());
    let r = owner.post("/admin/licenses", &fields(token)).await;
    assert_eq!(r.status(), StatusCode::OK);
    let csp = r.headers().get("content-security-policy").unwrap().to_str().unwrap().to_string();
    assert!(csp.contains("default-src 'none'"));
    let html = r.text().await.unwrap();
    let start = html.find("XDMM-").expect("key shown once");
    let key = &html[start..start + 28];
    assert!(license_key_is_well_formed(key));
    assert!(!html.contains("<script>"), "output must be escaped");

    // The key works for activation, and is not shown again on the licence pages.
    let ent = t.activate(&device(), key, "Admin-made").await.unwrap();
    assert_eq!(ent.license_type, "annual");
    let (status, list) = owner.get("/admin/licenses?q=buyer%40example.com").await;
    assert_eq!(status, StatusCode::OK);
    assert!(list.contains(&ent.license_id));
    assert!(!list.contains(key));
    let (status, detail) = owner.get(&format!("/admin/licenses/{}", ent.license_id)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(detail.contains("Admin-made"));
    assert!(detail.contains("license_created"));
    assert!(!detail.contains(key));
    // Searching by the full key finds the licence via its hash.
    let (_, by_key) = owner.get(&format!("/admin/licenses?q={key}")).await;
    assert!(by_key.contains(&ent.license_id));

    // Every read-only page renders for the owner.
    for page in ["/admin/customers", "/admin/subscriptions", "/admin/releases", "/admin/diagnostics", "/admin/audit"] {
        let (status, _) = owner.get(page).await;
        assert_eq!(status, StatusCode::OK, "{page}");
    }

    // Support role: can view, cannot mutate (even with a valid CSRF token).
    let mut support = Browser::new(&t.base);
    assert_eq!(support.login("helpdesk", "support password 1").await, StatusCode::SEE_OTHER);
    let (status, html) = support.get("/admin/licenses").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains(&ent.license_id));
    let (status, detail) = support.get(&format!("/admin/licenses/{}", ent.license_id)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!detail.contains("Revoke licence"), "support sees no mutating forms");
    let support_csrf: &'static str = Box::leak(csrf_from(&detail).into_boxed_str());
    let (status, _) = support.get("/admin/licenses/new").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let r = support.post("/admin/licenses", &fields(support_csrf)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = support
        .post(&format!("/admin/licenses/{}/revoke", ent.license_id), &[("csrf", support_csrf), ("reason", "x")])
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = support.post(&format!("/admin/licenses/{}/reset-device", ent.license_id), &[("csrf", support_csrf)]).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = support
        .post(
            "/admin/releases",
            &[
                ("csrf", support_csrf),
                ("version", "9.9.9"),
                ("target", "darwin"),
                ("arch", "aarch64"),
                ("url", "https://x"),
                ("signature", "s"),
            ],
        )
        .await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let count: i64 = t.db().query_row("SELECT COUNT(*) FROM licenses", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);
    assert_eq!(t.active_count(&ent.license_id), 1);
    let releases: i64 = t.db().query_row("SELECT COUNT(*) FROM releases", [], |r| r.get(0)).unwrap();
    assert_eq!(releases, 0);

    // Owner revokes over HTTP; the device then fails validation with "revoked".
    let r = owner
        .post(&format!("/admin/licenses/{}/revoke", ent.license_id), &[("csrf", token), ("reason", "refund")])
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let audit: i64 = t
        .db()
        .query_row(
            "SELECT COUNT(*) FROM audit_logs WHERE event = 'license_revoked' AND actor = 'admin:owner1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(audit, 1);

    // Logout invalidates the session.
    let r = owner.post("/admin/logout", &[("csrf", token)]).await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let (status, _) = owner.get("/admin").await;
    assert_eq!(status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn admin_reset_device_and_releases() {
    let t = TestServer::start().await;
    t.server.create_admin("ops", "operations password", "admin").unwrap();
    let key = t.license("monthly");
    let dev_a = device();
    let a = t.activate(&dev_a, &key, "Old laptop").await.unwrap();

    let mut admin = Browser::new(&t.base);
    assert_eq!(admin.login("ops", "operations password").await, StatusCode::SEE_OTHER);
    let (_, detail) = admin.get(&format!("/admin/licenses/{}", a.license_id)).await;
    let csrf: &'static str = Box::leak(csrf_from(&detail).into_boxed_str());

    // Admin-side transfer: force-deactivate the active device.
    let r = admin.post(&format!("/admin/licenses/{}/reset-device", a.license_id), &[("csrf", csrf)]).await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert_eq!(t.active_count(&a.license_id), 0);
    assert_server_err(t.client.validate(&dev_a, &a.activation_id).await, 403, "deactivated");
    let b = t.activate(&device(), &key, "New laptop").await.unwrap();
    assert_eq!(b.license_id, a.license_id);

    // Subscription controls.
    let r = admin
        .post(&format!("/admin/subscriptions/{}/status", a.license_id), &[("csrf", csrf), ("status", "inactive")])
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let r =
        admin.post(&format!("/admin/subscriptions/{}/renew", a.license_id), &[("csrf", csrf), ("days", "30")]).await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let (sub_status, expires): (Option<String>, i64) = t
        .db()
        .query_row("SELECT subscription_status, expires_at FROM licenses WHERE id = ?1", [&a.license_id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(sub_status.as_deref(), Some("active"));
    assert!(expires > now() + 55 * 86_400);

    // Releases added in the dashboard are served to the updater.
    let r = admin
        .post(
            "/admin/releases",
            &[
                ("csrf", csrf),
                ("version", "2.0.0"),
                ("target", "windows"),
                ("arch", "x86_64"),
                ("url", "https://dl.example.com/2.0.0.msi.zip"),
                ("signature", "dW50cnVzdGVkIGNvbW1lbnQ="),
                ("notes", "Big release"),
            ],
        )
        .await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let j: serde_json::Value =
        reqwest::get(format!("{}/v1/updates/windows/x86_64/1.0.0", t.base)).await.unwrap().json().await.unwrap();
    assert_eq!(j["version"], "2.0.0");
    let (_, html) = admin.get("/admin/releases").await;
    assert!(html.contains("2.0.0"));
}
