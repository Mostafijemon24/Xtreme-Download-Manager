//! Server-rendered admin dashboard under `/admin`.
//!
//! Security: argon2id password hashes, opaque session tokens stored hashed,
//! `HttpOnly; SameSite=Strict` cookies, a per-session CSRF token on every
//! POST form (double-submit cookie for the login form), a strict CSP with no
//! scripts, login rate limiting, and role checks (`support` is read-only).

use std::collections::HashMap;
use std::sync::OnceLock;

use anyhow::{anyhow, bail};
use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Form, Router};
use rusqlite::{params, OptionalExtension};
use serde_json::json;

use crate::api::ClientIp;
use crate::db::{self, AuditRow, LicenseRow};
use crate::keys;
use crate::service::{default_days, LICENSE_TYPES, RENEWABLE_TYPES, SUBSCRIPTION_STATUSES};
use crate::util::{ct_eq, esc, fmt_opt_ts, fmt_ts, now, random_hex, sha256_hex};
use crate::LicenseServer;

const SESSION_COOKIE: &str = "dp_admin_session";
const LOGIN_COOKIE: &str = "dp_admin_login";
const SESSION_TTL_SECS: i64 = 12 * 3600;
const ROLES: &[&str] = &["owner", "admin", "support"];

type FormData = Form<HashMap<String, String>>;

// ----- accounts -----

fn hash_password(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| anyhow!("password hashing failed: {e}"))
}

fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).map(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok()).unwrap_or(false)
}

/// A real hash to verify against for unknown users, so timing does not reveal usernames.
fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| hash_password(&random_hex(16)).unwrap_or_default())
}

pub(crate) fn create_admin(s: &LicenseServer, username: &str, password: &str, role: &str) -> anyhow::Result<()> {
    let username = username.trim();
    if username.is_empty()
        || username.len() > 64
        || !username.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'))
    {
        bail!("username must be 1-64 characters of letters, digits, '.', '_', '-' or '@'");
    }
    if password.chars().count() < 10 {
        bail!("password must be at least 10 characters");
    }
    if !ROLES.contains(&role) {
        bail!("role must be one of {}", ROLES.join(", "));
    }
    let hash = hash_password(password)?;
    s.write_tx(|tx| {
        tx.execute(
            "INSERT INTO admins (id, username, password_hash, role, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![uuid::Uuid::new_v4().to_string(), username, hash, role, now()],
        )
        .map_err(|e| {
            if db::is_constraint_violation(&e) {
                anyhow!("admin user {username:?} already exists")
            } else {
                e.into()
            }
        })?;
        db::audit(tx, "admin_created", "cli", None, None, None, &json!({"username": username, "role": role}))?;
        Ok(())
    })
}

// ----- sessions -----

struct AdminCtx {
    username: String,
    role: String,
    csrf: String,
}

impl AdminCtx {
    fn can_write(&self) -> bool {
        matches!(self.role.as_str(), "owner" | "admin")
    }
    fn actor(&self) -> String {
        format!("admin:{}", self.username)
    }
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

fn set_cookie(s: &LicenseServer, name: &str, value: &str, path: &str, max_age: i64) -> HeaderValue {
    let secure = if s.opts.secure_cookies { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{name}={value}; Path={path}; Max-Age={max_age}; HttpOnly; SameSite=Strict{secure}"))
        .unwrap_or_else(|_| HeaderValue::from_static(""))
}

fn current_admin(s: &LicenseServer, headers: &HeaderMap) -> Option<AdminCtx> {
    let token = cookie(headers, SESSION_COOKIE).filter(|t| t.len() == 64)?;
    let conn = s.db();
    conn.query_row(
        "SELECT a.username, a.role, s.csrf_token FROM admin_sessions s JOIN admins a ON a.id = s.admin_id \
         WHERE s.token_hash = ?1 AND s.expires_at > ?2",
        params![sha256_hex(token.as_bytes()), now()],
        |r| Ok(AdminCtx { username: r.get(0)?, role: r.get(1)?, csrf: r.get(2)? }),
    )
    .optional()
    .ok()
    .flatten()
}

macro_rules! require_admin {
    ($s:expr, $headers:expr) => {
        match current_admin(&$s, &$headers) {
            Some(ctx) => ctx,
            None => return redirect("/admin/login"),
        }
    };
}

/// Every mutating route: valid CSRF token, then a role with write access.
fn check_write(ctx: &AdminCtx, form: &HashMap<String, String>) -> Result<(), Response> {
    let token = form.get("csrf").map(String::as_str).unwrap_or("");
    if !ct_eq(token.as_bytes(), ctx.csrf.as_bytes()) {
        return Err(error_page(
            Some(ctx),
            StatusCode::FORBIDDEN,
            "The form token is missing or invalid. Reload the page and try again.",
        ));
    }
    if !ctx.can_write() {
        return Err(error_page(
            Some(ctx),
            StatusCode::FORBIDDEN,
            "Your role is read-only. Ask an owner or admin to make this change.",
        ));
    }
    Ok(())
}

// ----- rendering -----

const CSS: &str = r#"
*{box-sizing:border-box}body{margin:0;font:14px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Helvetica,Arial,sans-serif;background:#f4f6f9;color:#1d2433}
header{background:#1b2540;color:#fff;padding:0 24px;display:flex;align-items:center;gap:18px;min-height:52px;flex-wrap:wrap}
header a{color:#c9d3ea;text-decoration:none}header a:hover{color:#fff}header .brand{font-weight:700;color:#fff;margin-right:8px}
header .who{margin-left:auto;color:#9fb0d4;font-size:13px;display:flex;gap:10px;align-items:center}
main{max-width:1200px;margin:24px auto;padding:0 24px}
h1{font-size:22px;margin:0 0 16px}h2{font-size:16px;margin:28px 0 10px}
.card{background:#fff;border:1px solid #e1e5ec;border-radius:8px;padding:16px;margin-bottom:16px}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(170px,1fr));gap:12px;margin-bottom:16px}
.stat{background:#fff;border:1px solid #e1e5ec;border-radius:8px;padding:14px}.stat .n{font-size:26px;font-weight:650}.stat .l{color:#68718a;font-size:13px}
table{width:100%;border-collapse:collapse;background:#fff;border:1px solid #e1e5ec;border-radius:8px;overflow:hidden;margin-bottom:16px}
th,td{padding:8px 10px;border-bottom:1px solid #edf0f4;text-align:left;vertical-align:top}th{background:#f0f2f7;font-weight:600;font-size:12px;text-transform:uppercase;letter-spacing:.03em;color:#55607a}
tr:last-child td{border-bottom:0}td.mono,.mono{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12px}
input,select,textarea{font:inherit;padding:6px 8px;border:1px solid #c7cdd9;border-radius:6px;background:#fff}textarea{width:100%;min-height:72px}
button{font:inherit;padding:6px 14px;border-radius:6px;border:1px solid #2d5bd2;background:#2d5bd2;color:#fff;cursor:pointer}
button.danger{background:#c23a3a;border-color:#c23a3a}button.link{background:none;border:0;color:#c9d3ea;padding:0}
a{color:#2d5bd2}.badge{display:inline-block;padding:1px 8px;border-radius:10px;font-size:12px;background:#e7eaf1;color:#3b4560}
.b-active{background:#dcf2e2;color:#1a6a33}.b-revoked,.b-cancelled{background:#fadede;color:#9a2222}.b-expired,.b-inactive{background:#fff0d4;color:#8a5900}
.flash{padding:10px 14px;border-radius:6px;margin-bottom:16px;background:#e5efff;border:1px solid #bcd1ff}.flash.err{background:#fdecec;border-color:#f1b8b8}
.key{font:650 20px/1.4 ui-monospace,SFMono-Regular,Menlo,monospace;background:#eef3ff;border:1px dashed #2d5bd2;padding:14px;border-radius:6px;user-select:all;margin:8px 0}
.muted{color:#737c92}.row{display:flex;gap:12px;flex-wrap:wrap;align-items:flex-end}.row>div{display:flex;flex-direction:column}
label{font-size:12px;color:#55607a;margin-bottom:2px}dl{display:grid;grid-template-columns:180px 1fr;gap:6px 12px;margin:0}dt{color:#68718a}dd{margin:0}
pre{white-space:pre-wrap;word-break:break-all;background:#f6f7fa;padding:10px;border-radius:6px;font-size:12px}
.login{max-width:380px;margin:90px auto}.login input{width:100%;margin-bottom:10px}
"#;

fn layout(ctx: Option<&AdminCtx>, title: &str, body: &str) -> String {
    let nav = match ctx {
        Some(c) => format!(
            r#"<a href="/admin">Dashboard</a><a href="/admin/licenses">Licences</a><a href="/admin/customers">Customers</a>
<a href="/admin/subscriptions">Subscriptions</a><a href="/admin/releases">Releases</a><a href="/admin/diagnostics">Diagnostics</a>
<a href="/admin/audit">Audit log</a>
<span class="who">{} <span class="badge">{}</span>
<form method="post" action="/admin/logout">{}<button class="link" type="submit">Sign out</button></form></span>"#,
            esc(&c.username),
            esc(&c.role),
            csrf_field(c)
        ),
        None => String::new(),
    };
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{} · XDM Licensing</title><style>{CSS}</style></head>
<body><header><span class="brand">XDM Licensing</span>{nav}</header><main>{body}</main></body></html>"#,
        esc(title)
    )
}

fn html(status: StatusCode, body: String) -> Response {
    let mut r = (status, body).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
        ),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    r
}

fn page(ctx: &AdminCtx, title: &str, body: &str) -> Response {
    html(StatusCode::OK, layout(Some(ctx), title, body))
}

fn redirect(to: &str) -> Response {
    let mut r = StatusCode::SEE_OTHER.into_response();
    if let Ok(v) = HeaderValue::from_str(to) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r
}

fn error_page(ctx: Option<&AdminCtx>, status: StatusCode, msg: &str) -> Response {
    let body = format!(
        r#"<h1>{}</h1><div class="flash err">{}</div><p><a href="/admin">Back to dashboard</a></p>"#,
        status.canonical_reason().unwrap_or("Error"),
        esc(msg)
    );
    html(status, layout(ctx, "Error", &body))
}

fn db_error(ctx: &AdminCtx, e: impl std::fmt::Display) -> Response {
    eprintln!("license-server: admin database error: {e}");
    error_page(Some(ctx), StatusCode::INTERNAL_SERVER_ERROR, "A database error occurred.")
}

fn csrf_field(ctx: &AdminCtx) -> String {
    format!(r#"<input type="hidden" name="csrf" value="{}">"#, esc(&ctx.csrf))
}

fn badge(state: &str) -> String {
    format!(r#"<span class="badge b-{0}">{0}</span>"#, esc(state))
}

fn flash(q: &HashMap<String, String>) -> String {
    let msg = match q.get("ok").map(String::as_str) {
        Some("revoked") => "Licence revoked.",
        Some("reset") => "The active device was deactivated. The customer can now activate on another device.",
        Some("noactive") => "This licence has no active device.",
        Some("status") => "Subscription status updated.",
        Some("renewed") => "Licence renewed.",
        Some("release") => "Release added.",
        Some("toggled") => "Release visibility updated.",
        _ => return String::new(),
    };
    format!(r#"<div class="flash">{msg}</div>"#)
}

/// Display state of a licence.
fn license_state(status: &str, sub: Option<&str>, expires_at: Option<i64>, now: i64) -> &'static str {
    if status == "revoked" {
        "revoked"
    } else if sub == Some("cancelled") {
        "cancelled"
    } else if sub == Some("inactive") {
        "inactive"
    } else if expires_at.is_some_and(|e| e <= now) {
        "expired"
    } else {
        "active"
    }
}

fn audit_table(rows: &[AuditRow], show_license: bool) -> String {
    if rows.is_empty() {
        return r#"<p class="muted">No events.</p>"#.into();
    }
    let mut t = String::from("<table><tr><th>Time (UTC)</th><th>Event</th><th>Actor</th>");
    if show_license {
        t.push_str("<th>Licence</th>");
    }
    t.push_str("<th>Device</th><th>IP</th><th>Details</th></tr>");
    for r in rows {
        t.push_str(&format!("<tr><td>{}</td><td>{}</td><td>{}</td>", fmt_ts(r.ts), esc(&r.event), esc(&r.actor)));
        if show_license {
            t.push_str(&match &r.license_id {
                Some(id) => format!(
                    r#"<td class="mono"><a href="/admin/licenses/{}">{}</a></td>"#,
                    esc(id),
                    esc(&id.chars().take(8).collect::<String>())
                ),
                None => "<td></td>".into(),
            });
        }
        t.push_str(&format!(
            r#"<td class="mono">{}</td><td class="mono">{}</td><td class="mono">{}</td></tr>"#,
            esc(r.device_id.as_deref().unwrap_or("")),
            esc(r.ip.as_deref().unwrap_or("")),
            esc(&r.details)
        ));
    }
    t.push_str("</table>");
    t
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

// ----- routes -----

pub(crate) fn routes() -> Router<LicenseServer> {
    Router::new()
        .route("/admin", get(dashboard))
        .route("/admin/", get(dashboard))
        .route("/admin/login", get(login_form).post(login_submit))
        .route("/admin/logout", post(logout))
        .route("/admin/licenses", get(licenses).post(create_license))
        .route("/admin/licenses/new", get(new_license_form))
        .route("/admin/licenses/{id}", get(license_detail))
        .route("/admin/licenses/{id}/revoke", post(revoke_license))
        .route("/admin/licenses/{id}/reset-device", post(reset_device))
        .route("/admin/customers", get(customers))
        .route("/admin/subscriptions", get(subscriptions))
        .route("/admin/subscriptions/{id}/status", post(subscription_status))
        .route("/admin/subscriptions/{id}/renew", post(subscription_renew))
        .route("/admin/releases", get(releases).post(add_release))
        .route("/admin/releases/{id}/toggle", post(toggle_release))
        .route("/admin/diagnostics", get(diagnostics))
        .route("/admin/diagnostics/{id}", get(diagnostic_detail))
        .route("/admin/audit", get(audit_log))
}

// ----- login -----

fn login_page(s: &LicenseServer, status: StatusCode, error: Option<&str>) -> Response {
    let token = random_hex(32);
    let err = error.map(|e| format!(r#"<div class="flash err">{}</div>"#, esc(e))).unwrap_or_default();
    let body = format!(
        r#"<div class="login card"><h1>Sign in</h1>{err}
<form method="post" action="/admin/login"><input type="hidden" name="csrf" value="{token}">
<label for="u">Username</label><input id="u" name="username" autocomplete="username" required autofocus>
<label for="p">Password</label><input id="p" name="password" type="password" autocomplete="current-password" required>
<button type="submit">Sign in</button></form></div>"#
    );
    let mut r = html(status, layout(None, "Sign in", &body));
    r.headers_mut().append(header::SET_COOKIE, set_cookie(s, LOGIN_COOKIE, &token, "/admin/login", 1800));
    r
}

async fn login_form(State(s): State<LicenseServer>, headers: HeaderMap) -> Response {
    if current_admin(&s, &headers).is_some() {
        return redirect("/admin");
    }
    login_page(&s, StatusCode::OK, None)
}

async fn login_submit(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    Form(form): FormData,
) -> Response {
    if !s.inner.login_limiter.check(ip) {
        return login_page(
            &s,
            StatusCode::TOO_MANY_REQUESTS,
            Some("Too many sign-in attempts. Wait a minute and try again."),
        );
    }
    let cookie_token = cookie(&headers, LOGIN_COOKIE).unwrap_or_default();
    let form_token = form.get("csrf").cloned().unwrap_or_default();
    if cookie_token.len() != 64 || !ct_eq(cookie_token.as_bytes(), form_token.as_bytes()) {
        return login_page(&s, StatusCode::FORBIDDEN, Some("Your sign-in form expired. Please try again."));
    }
    let username = form.get("username").map(|u| u.trim().to_string()).unwrap_or_default();
    let password = form.get("password").cloned().unwrap_or_default();
    let account = s
        .db()
        .query_row("SELECT id, username, password_hash FROM admins WHERE username = ?1", [&username], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })
        .optional();
    let account = match account {
        Ok(a) => a,
        Err(e) => {
            eprintln!("license-server: admin login query failed: {e}");
            return login_page(&s, StatusCode::INTERNAL_SERVER_ERROR, Some("A database error occurred."));
        }
    };
    let hash = account.as_ref().map(|a| a.2.clone()).unwrap_or_else(|| dummy_hash().to_string());
    let verified = tokio::task::spawn_blocking(move || verify_password(&password, &hash)).await.unwrap_or(false);
    let ip_s = ip.to_string();
    let Some((admin_id, canonical_name, _)) = account.filter(|_| verified) else {
        let conn = s.db();
        let _ = db::audit(
            &conn,
            "admin_login_failed",
            "anonymous",
            None,
            None,
            Some(&ip_s),
            &json!({"username": username}),
        );
        return login_page(&s, StatusCode::UNAUTHORIZED, Some("Invalid username or password."));
    };
    let token = random_hex(32);
    let now = now();
    let res = s.write_tx(|tx| {
        tx.execute("DELETE FROM admin_sessions WHERE expires_at <= ?1", [now])?;
        tx.execute(
            "INSERT INTO admin_sessions (token_hash, admin_id, csrf_token, created_at, expires_at, ip) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![sha256_hex(token.as_bytes()), admin_id, random_hex(32), now, now + SESSION_TTL_SECS, ip_s],
        )?;
        tx.execute("UPDATE admins SET last_login_at = ?1 WHERE id = ?2", params![now, admin_id])?;
        db::audit(tx, "admin_login", &format!("admin:{canonical_name}"), None, None, Some(&ip_s), &json!({}))
    });
    if let Err(e) = res {
        eprintln!("license-server: creating admin session failed: {e}");
        return login_page(&s, StatusCode::INTERNAL_SERVER_ERROR, Some("A database error occurred."));
    }
    let mut r = redirect("/admin");
    let h = r.headers_mut();
    h.append(header::SET_COOKIE, set_cookie(&s, SESSION_COOKIE, &token, "/admin", SESSION_TTL_SECS));
    h.append(header::SET_COOKIE, set_cookie(&s, LOGIN_COOKIE, "", "/admin/login", 0));
    r
}

async fn logout(State(s): State<LicenseServer>, headers: HeaderMap, Form(form): FormData) -> Response {
    let ctx = require_admin!(s, headers);
    let token = form.get("csrf").map(String::as_str).unwrap_or("");
    if !ct_eq(token.as_bytes(), ctx.csrf.as_bytes()) {
        return error_page(Some(&ctx), StatusCode::FORBIDDEN, "The form token is missing or invalid.");
    }
    if let Some(t) = cookie(&headers, SESSION_COOKIE) {
        let _ = s.db().execute("DELETE FROM admin_sessions WHERE token_hash = ?1", [sha256_hex(t.as_bytes())]);
    }
    let mut r = redirect("/admin/login");
    r.headers_mut().append(header::SET_COOKIE, set_cookie(&s, SESSION_COOKIE, "", "/admin", 0));
    r
}

// ----- dashboard -----

async fn dashboard(State(s): State<LicenseServer>, headers: HeaderMap) -> Response {
    let ctx = require_admin!(s, headers);
    let now = now();
    let res = (|| -> rusqlite::Result<String> {
        let conn = s.db();
        let stats = [
            ("Licences", db::count(&conn, "SELECT COUNT(*) FROM licenses", [])?),
            (
                "Usable licences",
                db::count(
                    &conn,
                    "SELECT COUNT(*) FROM licenses WHERE status = 'active' AND (expires_at IS NULL OR expires_at > ?1) \
                     AND COALESCE(subscription_status, 'active') = 'active'",
                    [now],
                )?,
            ),
            ("Active devices", db::count(&conn, "SELECT COUNT(*) FROM activations WHERE status = 'active'", [])?),
            ("Customers", db::count(&conn, "SELECT COUNT(*) FROM customers", [])?),
            ("Trials", db::count(&conn, "SELECT COUNT(*) FROM trials", [])?),
            ("Revoked", db::count(&conn, "SELECT COUNT(*) FROM licenses WHERE status = 'revoked'", [])?),
            (
                "Activations (24h)",
                db::count(&conn, "SELECT COUNT(*) FROM activations WHERE activated_at > ?1", [now - 86_400])?,
            ),
            (
                "Transfers (30d)",
                db::count(&conn, "SELECT COUNT(*) FROM transfers WHERE created_at > ?1", [now - 30 * 86_400])?,
            ),
            (
                "Rejections (24h)",
                db::count(
                    &conn,
                    "SELECT COUNT(*) FROM audit_logs WHERE event LIKE '%rejected' AND ts > ?1",
                    [now - 86_400],
                )?,
            ),
            ("Diagnostics", db::count(&conn, "SELECT COUNT(*) FROM diagnostics", [])?),
        ];
        let recent = db::audit_rows(&conn, None, "", 20)?;
        let mut body = String::from("<h1>Dashboard</h1><div class=\"grid\">");
        for (label, n) in stats {
            body.push_str(&format!(r#"<div class="stat"><div class="n">{n}</div><div class="l">{label}</div></div>"#));
        }
        body.push_str("</div><h2>Recent activity</h2>");
        body.push_str(&audit_table(&recent, true));
        Ok(body)
    })();
    match res {
        Ok(body) => page(&ctx, "Dashboard", &body),
        Err(e) => db_error(&ctx, e),
    }
}

// ----- licences -----

type LicenseListRow =
    (String, String, String, String, Option<String>, Option<i64>, i64, Option<String>, Option<String>, Option<String>);

async fn licenses(
    State(s): State<LicenseServer>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let ctx = require_admin!(s, headers);
    let search = q.get("q").map(|v| v.trim().to_string()).unwrap_or_default();
    let key_hash = keys::normalize(&search).map(|k| keys::hash_key(&s.inner.pepper, &k)).unwrap_or_default();
    let now = now();
    let res = (|| -> rusqlite::Result<Vec<LicenseListRow>> {
        let conn = s.db();
        let mut stmt = conn.prepare(
            "SELECT l.id, l.key_hint, l.license_type, l.status, l.subscription_status, l.expires_at, l.created_at, \
                    c.email, c.name, \
                    (SELECT device_name FROM activations a WHERE a.license_id = l.id AND a.status = 'active') \
             FROM licenses l LEFT JOIN customers c ON c.id = l.customer_id \
             WHERE ?1 = '' OR l.key_hash = ?3 OR l.key_hint LIKE ?2 ESCAPE '\\' OR c.email LIKE ?2 ESCAPE '\\' \
                OR c.name LIKE ?2 ESCAPE '\\' OR l.id LIKE ?2 ESCAPE '\\' OR l.license_type LIKE ?2 ESCAPE '\\' \
                OR l.notes LIKE ?2 ESCAPE '\\' \
             ORDER BY l.created_at DESC LIMIT 300",
        )?;
        let rows = stmt.query_map(params![search, db::like_pattern(&search), key_hash], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
            ))
        })?;
        rows.collect()
    })();
    let rows = match res {
        Ok(r) => r,
        Err(e) => return db_error(&ctx, e),
    };
    let mut body = format!(
        r#"<h1>Licences</h1><form class="row card" method="get" action="/admin/licenses">
<div><label for="q">Search key, hint, email, name, type or notes</label><input id="q" name="q" value="{}" size="40"></div>
<div><button type="submit">Search</button></div>{}</form>"#,
        esc(&search),
        if ctx.can_write() { r#"<div><a href="/admin/licenses/new">+ New licence</a></div>"# } else { "" }
    );
    if rows.is_empty() {
        body.push_str(r#"<p class="muted">No licences found.</p>"#);
    } else {
        body.push_str("<table><tr><th>Key</th><th>Type</th><th>Customer</th><th>Status</th><th>Expires</th><th>Active device</th><th>Created</th></tr>");
        for (id, hint, ty, status, sub, exp, created, email, name, device) in &rows {
            body.push_str(&format!(
                r#"<tr><td class="mono"><a href="/admin/licenses/{}">…{}</a></td><td>{}</td><td>{}<br><span class="muted">{}</span></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>"#,
                esc(id),
                esc(hint),
                esc(ty),
                esc(email.as_deref().unwrap_or("—")),
                esc(name.as_deref().unwrap_or("")),
                badge(license_state(status, sub.as_deref(), *exp, now)),
                fmt_opt_ts(*exp, "never"),
                esc(device.as_deref().unwrap_or("—")),
                fmt_ts(*created)
            ));
        }
        body.push_str("</table>");
    }
    page(&ctx, "Licences", &body)
}

fn license_form(ctx: &AdminCtx, error: Option<&str>, form: &HashMap<String, String>) -> String {
    let get = |k: &str| esc(form.get(k).map(String::as_str).unwrap_or(""));
    let selected = form.get("license_type").map(String::as_str).unwrap_or("lifetime");
    let options: String = LICENSE_TYPES
        .iter()
        .map(|t| {
            let days = default_days(t).map_or("no expiry".to_string(), |d| format!("{d} days"));
            format!(r#"<option value="{t}"{}>{t} ({days})</option>"#, if *t == selected { " selected" } else { "" })
        })
        .collect();
    format!(
        r#"<h1>New licence</h1>{}<form class="card" method="post" action="/admin/licenses">{}
<div class="row"><div><label for="t">Type</label><select id="t" name="license_type">{options}</select></div>
<div><label for="d">Days valid (blank = type default; ignored for lifetime)</label><input id="d" name="days" type="number" min="1" max="36500" value="{}"></div></div>
<div class="row" style="margin-top:10px"><div><label for="e">Customer email</label><input id="e" name="email" type="email" required size="36" value="{}"></div>
<div><label for="n">Customer name</label><input id="n" name="name" size="30" value="{}"></div></div>
<div style="margin-top:10px"><label for="no">Notes</label><textarea id="no" name="notes">{}</textarea></div>
<p><button type="submit">Create licence</button></p></form>"#,
        error.map(|e| format!(r#"<div class="flash err">{}</div>"#, esc(e))).unwrap_or_default(),
        csrf_field(ctx),
        get("days"),
        get("email"),
        get("name"),
        get("notes"),
    )
}

async fn new_license_form(State(s): State<LicenseServer>, headers: HeaderMap) -> Response {
    let ctx = require_admin!(s, headers);
    if !ctx.can_write() {
        return error_page(Some(&ctx), StatusCode::FORBIDDEN, "Your role is read-only.");
    }
    page(&ctx, "New licence", &license_form(&ctx, None, &HashMap::new()))
}

async fn create_license(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    Form(form): FormData,
) -> Response {
    let ctx = require_admin!(s, headers);
    if let Err(r) = check_write(&ctx, &form) {
        return r;
    }
    let field = |k: &str| form.get(k).map(|v| v.trim()).unwrap_or("");
    let invalid = |msg: &str| {
        html(StatusCode::BAD_REQUEST, layout(Some(&ctx), "New licence", &license_form(&ctx, Some(msg), &form)))
    };
    let days = match field("days") {
        "" => None,
        d => match d.parse::<i64>() {
            Ok(n) if (1..=36_500).contains(&n) => Some(n),
            _ => return invalid("Days must be between 1 and 36500."),
        },
    };
    match s.svc_create_license(
        field("license_type"),
        field("email"),
        field("name"),
        days,
        field("notes"),
        &ctx.actor(),
        Some(&ip.to_string()),
    ) {
        Ok((id, key)) => {
            let body = format!(
                r#"<h1>Licence created</h1><div class="card"><p>Copy this key now and send it to the customer.
<strong>It is stored only as a hash and will never be shown again.</strong></p>
<div class="key">{}</div><p><a href="/admin/licenses/{}">Open licence</a> · <a href="/admin/licenses/new">Create another</a></p></div>"#,
                esc(&key),
                esc(&id)
            );
            page(&ctx, "Licence created", &body)
        }
        Err(e) => invalid(&e.to_string()),
    }
}

type TransferRow = (i64, Option<String>, Option<String>, String, Option<String>);
type LicenseDetail = (LicenseRow, Vec<db::ActivationRow>, Vec<TransferRow>, Vec<AuditRow>);

async fn license_detail(
    State(s): State<LicenseServer>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let ctx = require_admin!(s, headers);
    let now = now();
    let data = (|| -> rusqlite::Result<Option<LicenseDetail>> {
        let conn = s.db();
        let Some(lic) = db::license_by_id(&conn, &id)? else { return Ok(None) };
        let acts = db::activations_for_license(&conn, &lic.id)?;
        let mut stmt = conn.prepare(
            "SELECT created_at, from_device_name, to_device_name, initiated_by, ip FROM transfers \
             WHERE license_id = ?1 ORDER BY created_at DESC",
        )?;
        let transfers = stmt
            .query_map([&lic.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        let audit = db::audit_rows(&conn, Some(&lic.id), "", 300)?;
        Ok(Some((lic, acts, transfers, audit)))
    })();
    let (lic, acts, transfers, audit) = match data {
        Ok(Some(d)) => d,
        Ok(None) => return error_page(Some(&ctx), StatusCode::NOT_FOUND, "Licence not found."),
        Err(e) => return db_error(&ctx, e),
    };
    let state = license_state(&lic.status, lic.subscription_status.as_deref(), lic.expires_at, now);
    let mut body = format!(
        r#"{}<h1>Licence …{}</h1><div class="card"><dl>
<dt>Licence id</dt><dd class="mono">{}</dd><dt>Type</dt><dd>{}</dd><dt>Status</dt><dd>{}</dd>
<dt>Customer</dt><dd>{} {}</dd><dt>Created</dt><dd>{}</dd><dt>Expires</dt><dd>{}</dd>
<dt>Subscription</dt><dd>{}</dd><dt>Features</dt><dd>{}</dd><dt>Notes</dt><dd>{}</dd>{}</dl></div>"#,
        flash(&q),
        esc(&lic.key_hint),
        esc(&lic.id),
        esc(&lic.license_type),
        badge(state),
        esc(lic.customer_email.as_deref().unwrap_or("—")),
        esc(lic.customer_name.as_deref().unwrap_or("")),
        fmt_ts(lic.created_at),
        fmt_opt_ts(lic.expires_at, "never"),
        esc(lic.subscription_status.as_deref().unwrap_or("—")),
        esc(&lic.features.join(", ")),
        esc(&lic.notes),
        match lic.revoked_at {
            Some(t) =>
                format!("<dt>Revoked</dt><dd>{} — {}</dd>", fmt_ts(t), esc(lic.revoked_reason.as_deref().unwrap_or(""))),
            None => String::new(),
        }
    );
    if ctx.can_write() {
        let has_active = acts.iter().any(|a| a.status == "active");
        body.push_str(r#"<div class="card"><h2 style="margin-top:0">Actions</h2><div class="row">"#);
        if has_active {
            body.push_str(&format!(
                r#"<form method="post" action="/admin/licenses/{}/reset-device">{}<button type="submit">Force-deactivate active device</button></form>"#,
                esc(&lic.id),
                csrf_field(&ctx)
            ));
        }
        if lic.status != "revoked" {
            body.push_str(&format!(
                r#"<form method="post" action="/admin/licenses/{}/revoke" class="row">{}<div><label for="r">Revocation reason</label><input id="r" name="reason" required size="30"></div><div><button class="danger" type="submit">Revoke licence</button></div></form>"#,
                esc(&lic.id),
                csrf_field(&ctx)
            ));
        }
        if RENEWABLE_TYPES.contains(&lic.license_type.as_str()) || lic.license_type == "trial" {
            body.push_str(&subscription_forms(&ctx, &lic, "license"));
        }
        body.push_str("</div></div>");
    }
    body.push_str("<h2>Activations</h2>");
    if acts.is_empty() {
        body.push_str(r#"<p class="muted">Never activated.</p>"#);
    } else {
        body.push_str("<table><tr><th>Device</th><th>Platform</th><th>App</th><th>Status</th><th>Activated</th><th>Last validated</th><th>Ended</th><th>Reason</th><th>Device id / IP</th></tr>");
        for a in &acts {
            body.push_str(&format!(
                r#"<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class="mono">{}<br>{}</td></tr>"#,
                esc(&a.device_name),
                esc(&a.platform),
                esc(&a.app_version),
                badge(&a.status),
                fmt_ts(a.activated_at),
                fmt_opt_ts(a.last_validated_at, "—"),
                fmt_opt_ts(a.deactivated_at, "—"),
                esc(a.reason.as_deref().unwrap_or("")),
                esc(&a.device_id),
                esc(a.ip.as_deref().unwrap_or(""))
            ));
        }
        body.push_str("</table>");
    }
    body.push_str("<h2>Transfer history</h2>");
    if transfers.is_empty() {
        body.push_str(r#"<p class="muted">No transfers.</p>"#);
    } else {
        body.push_str("<table><tr><th>When</th><th>From</th><th>To</th><th>By</th><th>IP</th></tr>");
        for (ts, from, to, by, ip) in &transfers {
            body.push_str(&format!(
                r#"<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class="mono">{}</td></tr>"#,
                fmt_ts(*ts),
                esc(from.as_deref().unwrap_or("—")),
                esc(to.as_deref().unwrap_or("(reset by support)")),
                esc(by),
                esc(ip.as_deref().unwrap_or(""))
            ));
        }
        body.push_str("</table>");
    }
    body.push_str("<h2>Audit log</h2>");
    body.push_str(&audit_table(&audit, false));
    page(&ctx, "Licence", &body)
}

fn subscription_forms(ctx: &AdminCtx, lic: &LicenseRow, from: &str) -> String {
    let current = lic.subscription_status.as_deref().unwrap_or("active");
    let options: String = SUBSCRIPTION_STATUSES
        .iter()
        .map(|st| format!(r#"<option value="{st}"{}>{st}</option>"#, if *st == current { " selected" } else { "" }))
        .collect();
    format!(
        r#"<form method="post" action="/admin/subscriptions/{0}/status" class="row">{1}<input type="hidden" name="from" value="{3}"><div><label>Subscription</label><select name="status">{options}</select></div><div><button type="submit">Set</button></div></form>
<form method="post" action="/admin/subscriptions/{0}/renew" class="row">{1}<input type="hidden" name="from" value="{3}"><div><label>Renew by days</label><input name="days" type="number" min="1" max="3660" value="{2}" style="width:90px"></div><div><button type="submit">Renew</button></div></form>"#,
        esc(&lic.id),
        csrf_field(ctx),
        default_days(&lic.license_type).unwrap_or(30),
        esc(from)
    )
}

async fn revoke_license(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Form(form): FormData,
) -> Response {
    let ctx = require_admin!(s, headers);
    if let Err(r) = check_write(&ctx, &form) {
        return r;
    }
    let reason = form.get("reason").map(|r| r.trim()).filter(|r| !r.is_empty()).unwrap_or("Revoked by admin");
    match s.svc_revoke(&id, reason, &ctx.actor(), Some(&ip.to_string())) {
        Ok(()) => redirect(&format!("/admin/licenses/{}?ok=revoked", url_encode(&id))),
        Err(e) => error_page(Some(&ctx), StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

async fn reset_device(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Form(form): FormData,
) -> Response {
    let ctx = require_admin!(s, headers);
    if let Err(r) = check_write(&ctx, &form) {
        return r;
    }
    match s.svc_reset_device(&id, &ctx.actor(), Some(&ip.to_string())) {
        Ok(Some(_)) => redirect(&format!("/admin/licenses/{}?ok=reset", url_encode(&id))),
        Ok(None) => redirect(&format!("/admin/licenses/{}?ok=noactive", url_encode(&id))),
        Err(e) => error_page(Some(&ctx), StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

// ----- customers -----

/// email, name, created_at, licence count, non-revoked count
type CustomerRow = (String, String, i64, i64, i64);

async fn customers(
    State(s): State<LicenseServer>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let ctx = require_admin!(s, headers);
    let search = q.get("q").map(|v| v.trim().to_string()).unwrap_or_default();
    let res = (|| -> rusqlite::Result<Vec<CustomerRow>> {
        let conn = s.db();
        let mut stmt = conn.prepare(
            "SELECT c.email, c.name, c.created_at, COUNT(l.id), \
                    COALESCE(SUM(CASE WHEN l.status = 'active' THEN 1 ELSE 0 END), 0) \
             FROM customers c LEFT JOIN licenses l ON l.customer_id = c.id \
             WHERE ?1 = '' OR c.email LIKE ?2 ESCAPE '\\' OR c.name LIKE ?2 ESCAPE '\\' \
             GROUP BY c.id ORDER BY c.created_at DESC LIMIT 500",
        )?;
        let rows = stmt.query_map(params![search, db::like_pattern(&search)], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.collect()
    })();
    let rows = match res {
        Ok(r) => r,
        Err(e) => return db_error(&ctx, e),
    };
    let mut body = format!(
        r#"<h1>Customers</h1><form class="row card" method="get"><div><label for="q">Search email or name</label><input id="q" name="q" value="{}" size="40"></div><div><button type="submit">Search</button></div></form>
<table><tr><th>Email</th><th>Name</th><th>Licences</th><th>Not revoked</th><th>Since</th></tr>"#,
        esc(&search)
    );
    for (email, name, created, total, active) in &rows {
        body.push_str(&format!(
            r#"<tr><td><a href="/admin/licenses?q={}">{}</a></td><td>{}</td><td>{total}</td><td>{active}</td><td>{}</td></tr>"#,
            esc(&url_encode(email)),
            esc(email),
            esc(name),
            fmt_ts(*created)
        ));
    }
    body.push_str("</table>");
    page(&ctx, "Customers", &body)
}

// ----- subscriptions -----

async fn subscriptions(
    State(s): State<LicenseServer>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let ctx = require_admin!(s, headers);
    let now = now();
    let res = (|| -> rusqlite::Result<Vec<LicenseRow>> {
        let conn = s.db();
        let mut stmt = conn.prepare(
            "SELECT id FROM licenses WHERE license_type IN ('subscription', 'annual', 'monthly') \
             ORDER BY COALESCE(expires_at, 0) ASC LIMIT 500",
        )?;
        let ids = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(l) = db::license_by_id(&conn, &id)? {
                out.push(l);
            }
        }
        Ok(out)
    })();
    let rows = match res {
        Ok(r) => r,
        Err(e) => return db_error(&ctx, e),
    };
    let mut body = format!(
        r#"{}<h1>Subscriptions</h1><p class="muted">Annual, monthly and subscription licences. Inactive subscriptions fail validation as <em>expired</em>; cancelled ones as <em>revoked</em>.</p>
<table><tr><th>Key</th><th>Type</th><th>Customer</th><th>State</th><th>Expires</th>{}</tr>"#,
        flash(&q),
        if ctx.can_write() { "<th>Manage</th>" } else { "" }
    );
    for l in &rows {
        body.push_str(&format!(
            r#"<tr><td class="mono"><a href="/admin/licenses/{}">…{}</a></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>"#,
            esc(&l.id),
            esc(&l.key_hint),
            esc(&l.license_type),
            esc(l.customer_email.as_deref().unwrap_or("—")),
            badge(license_state(&l.status, l.subscription_status.as_deref(), l.expires_at, now)),
            fmt_opt_ts(l.expires_at, "never")
        ));
        if ctx.can_write() {
            body.push_str(&format!(
                r#"<td><div class="row">{}</div></td>"#,
                subscription_forms(&ctx, l, "subscriptions")
            ));
        }
        body.push_str("</tr>");
    }
    body.push_str("</table>");
    page(&ctx, "Subscriptions", &body)
}

/// Return to the subscriptions list or to the licence page, depending on where the form was.
fn back_to(form: &HashMap<String, String>, id: &str, ok: &str) -> Response {
    match form.get("from").map(String::as_str) {
        Some("subscriptions") => redirect(&format!("/admin/subscriptions?ok={ok}")),
        _ => redirect(&format!("/admin/licenses/{}?ok={ok}", url_encode(id))),
    }
}

async fn subscription_status(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Form(form): FormData,
) -> Response {
    let ctx = require_admin!(s, headers);
    if let Err(r) = check_write(&ctx, &form) {
        return r;
    }
    let status = form.get("status").map(String::as_str).unwrap_or("");
    match s.svc_set_subscription_status(&id, status, &ctx.actor(), Some(&ip.to_string())) {
        Ok(()) => back_to(&form, &id, "status"),
        Err(e) => error_page(Some(&ctx), StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

async fn subscription_renew(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Form(form): FormData,
) -> Response {
    let ctx = require_admin!(s, headers);
    if let Err(r) = check_write(&ctx, &form) {
        return r;
    }
    let days = form.get("days").and_then(|d| d.trim().parse::<i64>().ok()).unwrap_or(0);
    match s.svc_renew(&id, days, &ctx.actor(), Some(&ip.to_string())) {
        Ok(_) => back_to(&form, &id, "renewed"),
        Err(e) => error_page(Some(&ctx), StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

// ----- releases -----

type ReleaseRow = (String, String, String, String, String, String, i64, bool);

async fn releases(
    State(s): State<LicenseServer>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let ctx = require_admin!(s, headers);
    release_page(&s, &ctx, StatusCode::OK, &flash(&q), &HashMap::new())
}

fn release_page(
    s: &LicenseServer,
    ctx: &AdminCtx,
    status: StatusCode,
    banner: &str,
    form: &HashMap<String, String>,
) -> Response {
    let res = (|| -> rusqlite::Result<Vec<ReleaseRow>> {
        let conn = s.db();
        let mut stmt = conn.prepare(
            "SELECT id, version, target, arch, url, notes, pub_date, published FROM releases \
             ORDER BY pub_date DESC, version DESC LIMIT 300",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
        })?;
        rows.collect()
    })();
    let rows = match res {
        Ok(r) => r,
        Err(e) => return db_error(ctx, e),
    };
    let mut body = format!(
        r#"{banner}<h1>Releases</h1><p class="muted">Served to the desktop updater at <code>/v1/updates/{{target}}/{{arch}}/{{current_version}}</code>
(target: darwin, windows, linux; arch: x86_64, aarch64, i686, armv7).</p>"#
    );
    if ctx.can_write() {
        let get = |k: &str| esc(form.get(k).map(String::as_str).unwrap_or(""));
        body.push_str(&format!(
            r#"<form class="card" method="post" action="/admin/releases">{}<div class="row">
<div><label>Version</label><input name="version" required placeholder="1.2.3" value="{}"></div>
<div><label>Target</label><input name="target" required placeholder="darwin" value="{}"></div>
<div><label>Arch</label><input name="arch" required placeholder="aarch64" value="{}"></div>
<div style="flex:1"><label>Download URL</label><input name="url" required placeholder="https://downloads.example.com/XDM_1.2.3_aarch64.app.tar.gz" value="{}"></div></div>
<div style="margin-top:10px"><label>Updater signature (contents of the .sig file)</label><textarea name="signature" required>{}</textarea></div>
<div style="margin-top:10px"><label>Release notes</label><textarea name="notes">{}</textarea></div>
<p><button type="submit">Add release</button></p></form>"#,
            csrf_field(ctx),
            get("version"),
            get("target"),
            get("arch"),
            get("url"),
            get("signature"),
            get("notes")
        ));
    }
    body.push_str("<table><tr><th>Version</th><th>Target</th><th>Arch</th><th>Published</th><th>Date</th><th>URL</th><th>Notes</th><th></th></tr>");
    for (id, version, target, arch, url, notes, pub_date, published) in &rows {
        let toggle = if ctx.can_write() {
            format!(
                r#"<form method="post" action="/admin/releases/{}/toggle">{}<button type="submit">{}</button></form>"#,
                esc(id),
                csrf_field(ctx),
                if *published { "Unpublish" } else { "Publish" }
            )
        } else {
            String::new()
        };
        body.push_str(&format!(
            r#"<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class="mono">{}</td><td>{}</td><td>{toggle}</td></tr>"#,
            esc(version),
            esc(target),
            esc(arch),
            badge(if *published { "active" } else { "inactive" }),
            fmt_ts(*pub_date),
            esc(url),
            esc(notes)
        ));
    }
    body.push_str("</table>");
    html(status, layout(Some(ctx), "Releases", &body))
}

async fn add_release(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    Form(form): FormData,
) -> Response {
    let ctx = require_admin!(s, headers);
    if let Err(r) = check_write(&ctx, &form) {
        return r;
    }
    let f = |k: &str| form.get(k).map(String::as_str).unwrap_or("");
    match s.svc_add_release(
        f("version"),
        f("target"),
        f("arch"),
        f("url"),
        f("signature"),
        f("notes"),
        &ctx.actor(),
        Some(&ip.to_string()),
    ) {
        Ok(()) => redirect("/admin/releases?ok=release"),
        Err(e) => {
            let banner = format!(r#"<div class="flash err">{}</div>"#, esc(&e.to_string()));
            release_page(&s, &ctx, StatusCode::BAD_REQUEST, &banner, &form)
        }
    }
}

async fn toggle_release(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Form(form): FormData,
) -> Response {
    let ctx = require_admin!(s, headers);
    if let Err(r) = check_write(&ctx, &form) {
        return r;
    }
    let ip = ip.to_string();
    let res = s.write_tx(|tx| -> rusqlite::Result<usize> {
        let n = tx.execute("UPDATE releases SET published = 1 - published WHERE id = ?1", [&id])?;
        if n > 0 {
            db::audit(tx, "release_toggled", &ctx.actor(), None, None, Some(&ip), &json!({"release_id": id}))?;
        }
        Ok(n)
    });
    match res {
        Ok(0) => error_page(Some(&ctx), StatusCode::NOT_FOUND, "Release not found."),
        Ok(_) => redirect("/admin/releases?ok=toggled"),
        Err(e) => db_error(&ctx, e),
    }
}

// ----- diagnostics & audit -----

/// id, received_at, app_version, platform, size, preview
type DiagnosticRow = (String, i64, String, String, i64, String);

async fn diagnostics(State(s): State<LicenseServer>, headers: HeaderMap) -> Response {
    let ctx = require_admin!(s, headers);
    let res = (|| -> rusqlite::Result<Vec<DiagnosticRow>> {
        let conn = s.db();
        let mut stmt = conn.prepare(
            "SELECT id, received_at, app_version, platform, length(report), substr(report, 1, 160) \
             FROM diagnostics ORDER BY received_at DESC LIMIT 300",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
        rows.collect()
    })();
    let rows = match res {
        Ok(r) => r,
        Err(e) => return db_error(&ctx, e),
    };
    let mut body = String::from(
        r#"<h1>Diagnostics</h1><p class="muted">Anonymous reports sent with the user's consent.</p>
<table><tr><th>Received</th><th>App version</th><th>Platform</th><th>Size</th><th>Preview</th></tr>"#,
    );
    for (id, ts, version, platform, size, preview) in &rows {
        body.push_str(&format!(
            r#"<tr><td><a href="/admin/diagnostics/{}">{}</a></td><td>{}</td><td>{}</td><td>{size} B</td><td class="mono">{}</td></tr>"#,
            esc(id),
            fmt_ts(*ts),
            esc(version),
            esc(platform),
            esc(preview)
        ));
    }
    body.push_str("</table>");
    page(&ctx, "Diagnostics", &body)
}

async fn diagnostic_detail(State(s): State<LicenseServer>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let ctx = require_admin!(s, headers);
    let row = s
        .db()
        .query_row("SELECT received_at, app_version, platform, report FROM diagnostics WHERE id = ?1", [&id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })
        .optional();
    match row {
        Ok(Some((ts, version, platform, report))) => {
            let pretty = serde_json::from_str::<serde_json::Value>(&report)
                .and_then(|v| serde_json::to_string_pretty(&v))
                .unwrap_or(report);
            let body = format!(
                r#"<h1>Diagnostics report</h1><div class="card"><dl><dt>Received</dt><dd>{}</dd><dt>App version</dt><dd>{}</dd><dt>Platform</dt><dd>{}</dd></dl></div><pre>{}</pre><p><a href="/admin/diagnostics">All reports</a></p>"#,
                fmt_ts(ts),
                esc(&version),
                esc(&platform),
                esc(&pretty)
            );
            page(&ctx, "Diagnostics report", &body)
        }
        Ok(None) => error_page(Some(&ctx), StatusCode::NOT_FOUND, "Report not found."),
        Err(e) => db_error(&ctx, e),
    }
}

async fn audit_log(
    State(s): State<LicenseServer>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let ctx = require_admin!(s, headers);
    let filter = q.get("q").map(|v| v.trim().to_string()).unwrap_or_default();
    let rows = {
        let conn = s.db();
        db::audit_rows(&conn, None, &filter, 1000)
    };
    match rows {
        Ok(rows) => {
            let body = format!(
                r#"<h1>Audit log</h1><form class="row card" method="get"><div><label for="q">Filter by event, actor, device, IP or licence id</label><input id="q" name="q" value="{}" size="40"></div><div><button type="submit">Filter</button></div></form>{}"#,
                esc(&filter),
                audit_table(&rows, true)
            );
            page(&ctx, "Audit log", &body)
        }
        Err(e) => db_error(&ctx, e),
    }
}
