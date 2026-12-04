//! Device-facing HTTP API (`/v1/*`): request authentication, rate limiting,
//! handlers, and the updater endpoint.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::Ordering;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::Signature;
use rusqlite::params;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::proto::{self, codes, MAX_CLOCK_SKEW_SECS};
use crate::service::{ClientInfo, Device};
use crate::util::{clean_text, now, rfc3339};
use crate::{admin, LicenseServer};

/// How long a nonce is remembered. Covers the full ±300 s acceptance window.
const NONCE_RETENTION_SECS: i64 = 2 * MAX_CLOCK_SKEW_SECS + 10;
const V1_BODY_LIMIT: usize = 64 * 1024;

/// A JSON API error: `{"error": code, "message": sentence}`.
#[derive(Debug)]
pub(crate) struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    /// Licence involved, recorded in the audit log (never sent to the client).
    pub license_id: Option<String>,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into(), license_id: None }
    }

    pub(crate) fn lic(mut self, license_id: &str) -> Self {
        self.license_id = Some(license_id.to_string());
        self
    }

    fn internal(e: impl std::fmt::Display) -> Self {
        eprintln!("license-server: internal error: {e}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            codes::INTERNAL,
            "An internal server error occurred. Please try again later.",
        )
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        Self::internal(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error": self.code, "message": self.message}))).into_response()
    }
}

/// Error constructors with the user-facing messages.
pub(crate) mod err {
    use super::ApiError;
    use crate::proto::codes;
    use axum::http::StatusCode;

    pub(crate) const ALREADY_ACTIVE_MESSAGE: &str =
        "This license is already activated on another device. Transfer your license to continue.";

    pub(crate) fn already_active() -> ApiError {
        ApiError::new(StatusCode::CONFLICT, codes::ALREADY_ACTIVE, ALREADY_ACTIVE_MESSAGE)
    }
    pub(crate) fn transferred() -> ApiError {
        ApiError::new(StatusCode::FORBIDDEN, codes::TRANSFERRED, "This license has been transferred to another device.")
    }
    pub(crate) fn revoked() -> ApiError {
        revoked_msg("This license has been revoked. Please contact support.")
    }
    pub(crate) fn revoked_msg(m: &str) -> ApiError {
        ApiError::new(StatusCode::FORBIDDEN, codes::REVOKED, m)
    }
    pub(crate) fn expired() -> ApiError {
        expired_msg("This license has expired. Please renew to continue.")
    }
    pub(crate) fn expired_msg(m: &str) -> ApiError {
        ApiError::new(StatusCode::FORBIDDEN, codes::EXPIRED, m)
    }
    pub(crate) fn deactivated() -> ApiError {
        deactivated_msg("This device has been deactivated. Activate your license again to continue.")
    }
    pub(crate) fn deactivated_msg(m: &str) -> ApiError {
        ApiError::new(StatusCode::FORBIDDEN, codes::DEACTIVATED, m)
    }
    pub(crate) fn ownership_failed() -> ApiError {
        ApiError::new(
            StatusCode::FORBIDDEN,
            codes::OWNERSHIP_FAILED,
            "The email address does not match the one this license was issued to.",
        )
    }
    pub(crate) fn invalid_key() -> ApiError {
        ApiError::new(StatusCode::NOT_FOUND, codes::INVALID_KEY, "This license key is not valid.")
    }
    pub(crate) fn malformed_key() -> ApiError {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            codes::MALFORMED_KEY,
            "This license key is not in the expected format. Please check it for typos.",
        )
    }
    pub(crate) fn trial_used() -> ApiError {
        ApiError::new(StatusCode::CONFLICT, codes::TRIAL_USED, "A free trial has already been used on this device.")
    }
    pub(crate) fn activation_not_found() -> ApiError {
        ApiError::new(
            StatusCode::NOT_FOUND,
            codes::ACTIVATION_NOT_FOUND,
            "This activation was not found for this device. Please activate your license again.",
        )
    }
    pub(crate) fn transfer_limit() -> ApiError {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            codes::TRANSFER_LIMIT,
            "This license has been transferred too many times recently. Please contact support.",
        )
    }
    pub(crate) fn clock_skew() -> ApiError {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            codes::CLOCK_SKEW,
            "Your computer's clock is out of sync. Please correct the date and time and try again.",
        )
    }
    pub(crate) fn replay() -> ApiError {
        ApiError::new(StatusCode::UNAUTHORIZED, codes::REPLAY, "This request has already been processed.")
    }
    pub(crate) fn bad_signature(m: &str) -> ApiError {
        ApiError::new(StatusCode::UNAUTHORIZED, codes::BAD_SIGNATURE, m)
    }
    pub(crate) fn rate_limited() -> ApiError {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            codes::RATE_LIMITED,
            "Too many requests. Please wait a moment and try again.",
        )
    }
    pub(crate) fn bad_request(m: &str) -> ApiError {
        ApiError::new(StatusCode::BAD_REQUEST, codes::BAD_REQUEST, m)
    }
}

/// The client IP as resolved by [`client_ip`] (peer address, or the proxy's
/// forwarded address when the proxy is trusted).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ClientIp(pub IpAddr);

fn forwarded_ip(headers: &HeaderMap) -> Option<IpAddr> {
    // The right-most X-Forwarded-For entry is the one appended by our own proxy.
    // Entries further left are client-supplied and must not be trusted.
    if let Some(last) = headers.get_all("x-forwarded-for").iter().next_back() {
        return last.to_str().ok()?.rsplit(',').next()?.trim().parse().ok();
    }
    headers.get("x-real-ip")?.to_str().ok()?.trim().parse().ok()
}

async fn client_ip(State(s): State<LicenseServer>, mut req: Request, next: Next) -> Response {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let ip = if s.opts.trust_proxy { forwarded_ip(req.headers()).unwrap_or(peer) } else { peer };
    req.extensions_mut().insert(ClientIp(ip));
    next.run(req).await
}

async fn rate_limit(State(s): State<LicenseServer>, req: Request, next: Next) -> Response {
    let ip = req.extensions().get::<ClientIp>().map(|c| c.0).unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    if !s.inner.limiter.check(ip) {
        let mut r = err::rate_limited().into_response();
        r.headers_mut().insert("retry-after", axum::http::HeaderValue::from_static("5"));
        return r;
    }
    next.run(req).await
}

pub(crate) fn build_router(s: LicenseServer) -> Router {
    let v1 = Router::new()
        .route("/v1/activate", post(activate))
        .route("/v1/validate", post(validate))
        .route("/v1/transfer", post(transfer))
        .route("/v1/deactivate", post(deactivate))
        .route("/v1/trial", post(trial))
        .route("/v1/history", post(history))
        .route("/v1/diagnostics", post(diagnostics))
        .route("/v1/public-key", get(public_key))
        .route("/v1/updates/{target}/{arch}/{current_version}", get(updates))
        .layer(DefaultBodyLimit::max(V1_BODY_LIMIT))
        .layer(middleware::from_fn_with_state(s.clone(), rate_limit));
    Router::new()
        .merge(v1)
        .merge(admin::routes())
        .route("/healthz", get(|| async { "ok" }))
        .layer(middleware::from_fn_with_state(s.clone(), client_ip))
        .with_state(s)
}

// ----- request authentication -----

fn header<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok()).map(str::trim)
}

#[derive(Deserialize)]
struct KeyOnly {
    device_public_key: String,
}

/// Verify timestamp, signature and nonce; returns the device. On failure the
/// device id is returned too when it is known (for the audit log).
fn verify_request(
    s: &LicenseServer,
    headers: &HeaderMap,
    path: &str,
    body: &[u8],
) -> Result<Device, (ApiError, Option<String>)> {
    let ts: i64 = header(headers, proto::HEADER_TIMESTAMP)
        .ok_or_else(|| (err::bad_signature("The request is missing its timestamp header."), None))?
        .parse()
        .map_err(|_| (err::bad_signature("The request timestamp is malformed."), None))?;
    let now = now();
    if now.abs_diff(ts) > MAX_CLOCK_SKEW_SECS as u64 {
        return Err((err::clock_skew(), None));
    }
    let nonce = header(headers, proto::HEADER_NONCE)
        .filter(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| (err::bad_signature("The request nonce is missing or malformed."), None))?;
    let sig = header(headers, proto::HEADER_SIGNATURE)
        .and_then(|v| STANDARD.decode(v).ok())
        .and_then(|b| Signature::from_slice(&b).ok())
        .ok_or_else(|| (err::bad_signature("The request signature is missing or malformed."), None))?;
    let key: KeyOnly = serde_json::from_slice(body)
        .map_err(|_| (err::bad_request("The request body must be JSON containing device_public_key."), None))?;
    let vk = proto::decode_public_key(&key.device_public_key)
        .map_err(|_| (err::bad_request("device_public_key is not a valid Ed25519 public key."), None))?;
    let device_id = proto::device_id_from_public_key(&vk);
    let msg = proto::signing_message("POST", path, ts, nonce, body);
    if vk.verify_strict(&msg, &sig).is_err() {
        return Err((err::bad_signature("The request signature is invalid."), Some(device_id)));
    }

    // Signature is valid: burn the nonce (rejecting a replay).
    let conn = s.db();
    let fresh = conn
        .execute(
            "INSERT OR IGNORE INTO request_nonces (nonce, seen_at) VALUES (?1, ?2)",
            params![nonce.to_ascii_lowercase(), now],
        )
        .map_err(|e| (ApiError::from(e), Some(device_id.clone())))?;
    if s.inner.nonce_counter.fetch_add(1, Ordering::Relaxed) % 64 == 0 {
        let _ = conn.execute("DELETE FROM request_nonces WHERE seen_at < ?1", [now - NONCE_RETENTION_SECS]);
    }
    if fresh == 0 {
        return Err((err::replay(), Some(device_id)));
    }
    Ok(Device { id: device_id, public_key_b64: STANDARD.encode(vk.as_bytes()) })
}

/// Authenticate a signed POST and parse its body as `T`.
fn authenticate<T: DeserializeOwned>(
    s: &LicenseServer,
    headers: &HeaderMap,
    path: &str,
    body: &[u8],
    ip: &str,
) -> Result<(Device, T), ApiError> {
    let dev = verify_request(s, headers, path, body).map_err(|(e, device_id)| {
        s.audit_rejection("request_rejected", device_id.as_deref(), ip, &e, json!({"path": path}));
        e
    })?;
    let parsed = serde_json::from_slice::<T>(body)
        .map_err(|e| err::bad_request(&format!("The request body is invalid: {e}")))?;
    Ok((dev, parsed))
}

fn reply<T: Serialize>(r: Result<T, ApiError>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

// ----- handlers -----

#[derive(Deserialize)]
struct ActivateBody {
    license_key: String,
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    app_version: String,
}

#[derive(Deserialize)]
struct ActivationBody {
    activation_id: String,
}

#[derive(Deserialize)]
struct TransferBody {
    license_key: String,
    email: String,
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    app_version: String,
}

#[derive(Deserialize)]
struct TrialBody {
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    app_version: String,
    #[serde(default)]
    email: Option<String>,
}

async fn activate(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ip = ip.to_string();
    reply((|| {
        let (dev, b): (_, ActivateBody) = authenticate(&s, &headers, "/v1/activate", &body, &ip)?;
        let info = ClientInfo::new(&b.device_name, &b.platform, &b.app_version);
        let ent = s.svc_activate(&dev, &b.license_key, &info, &ip)?;
        Ok(json!({ "entitlement": ent }))
    })())
}

async fn validate(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ip = ip.to_string();
    reply((|| {
        let (dev, b): (_, ActivationBody) = authenticate(&s, &headers, "/v1/validate", &body, &ip)?;
        let ent = s.svc_validate(&dev, &b.activation_id, &ip)?;
        Ok(json!({ "entitlement": ent }))
    })())
}

async fn transfer(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ip = ip.to_string();
    reply((|| {
        let (dev, b): (_, TransferBody) = authenticate(&s, &headers, "/v1/transfer", &body, &ip)?;
        let info = ClientInfo::new(&b.device_name, &b.platform, &b.app_version);
        let (ent, previous) = s.svc_transfer(&dev, &b.license_key, &b.email, &info, &ip)?;
        Ok(json!({ "entitlement": ent, "previous_device": previous }))
    })())
}

async fn deactivate(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ip = ip.to_string();
    reply((|| {
        let (dev, b): (_, ActivationBody) = authenticate(&s, &headers, "/v1/deactivate", &body, &ip)?;
        s.svc_deactivate(&dev, &b.activation_id, &ip)?;
        Ok(json!({ "ok": true }))
    })())
}

async fn trial(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ip = ip.to_string();
    reply((|| {
        let (dev, b): (_, TrialBody) = authenticate(&s, &headers, "/v1/trial", &body, &ip)?;
        let info = ClientInfo::new(&b.device_name, &b.platform, &b.app_version);
        let (ent, key) = s.svc_trial(&dev, &info, b.email.as_deref(), &ip)?;
        Ok(json!({ "entitlement": ent, "license_key": key }))
    })())
}

async fn history(
    State(s): State<LicenseServer>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ip = ip.to_string();
    reply((|| {
        let (dev, b): (_, ActivationBody) = authenticate(&s, &headers, "/v1/history", &body, &ip)?;
        let activations = s.svc_history(&dev, &b.activation_id, &ip)?;
        Ok(json!({ "activations": activations }))
    })())
}

#[derive(Deserialize)]
struct DiagnosticsBody {
    #[serde(default)]
    app_version: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    consent: Option<bool>,
    #[serde(default)]
    report: serde_json::Value,
}

/// Anonymous, consented diagnostics report (unsigned: it must not identify the device).
async fn diagnostics(State(s): State<LicenseServer>, body: Bytes) -> Response {
    reply((|| {
        let b: DiagnosticsBody = serde_json::from_slice(&body)
            .map_err(|e| err::bad_request(&format!("The request body is invalid: {e}")))?;
        if b.consent != Some(true) {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                codes::CONSENT_REQUIRED,
                "Diagnostics can only be sent with the user's explicit consent.",
            ));
        }
        if b.report.is_null() {
            return Err(err::bad_request("The diagnostics report is missing."));
        }
        let id = uuid::Uuid::new_v4().to_string();
        s.db().execute(
            "INSERT INTO diagnostics (id, received_at, app_version, platform, report) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, now(), clean_text(&b.app_version, 64), clean_text(&b.platform, 64), b.report.to_string()],
        )?;
        Ok(json!({ "ok": true, "id": id }))
    })())
}

async fn public_key(State(s): State<LicenseServer>) -> Json<serde_json::Value> {
    Json(json!({ "public_key": s.public_key_b64() }))
}

/// Tauri updater "dynamic server" endpoint.
async fn updates(
    State(s): State<LicenseServer>,
    Path((target, arch, current)): Path<(String, String, String)>,
) -> Response {
    let Ok(current) = semver::Version::parse(current.trim().trim_start_matches('v')) else {
        return err::bad_request("current_version must be a semantic version such as 1.2.3.").into_response();
    };
    let rows = {
        let conn = s.db();
        let res = conn
            .prepare(
                "SELECT version, notes, pub_date, url, signature FROM releases \
                 WHERE target = ?1 AND arch = ?2 AND published = 1",
            )
            .and_then(|mut stmt| {
                stmt.query_map(params![target.to_lowercase(), arch.to_lowercase()], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()
            });
        match res {
            Ok(rows) => rows,
            Err(e) => return ApiError::from(e).into_response(),
        }
    };
    let newest = rows
        .into_iter()
        .filter_map(|r| semver::Version::parse(&r.0).ok().map(|v| (v, r)))
        .filter(|(v, _)| *v > current)
        .max_by(|a, b| a.0.cmp(&b.0));
    match newest {
        Some((v, (_, notes, pub_date, url, signature))) => Json(json!({
            "version": v.to_string(),
            "notes": notes,
            "pub_date": rfc3339(pub_date),
            "url": url,
            "signature": signature,
        }))
        .into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}
