//! Wire types and cryptographic helpers shared by the server and the desktop app.

use anyhow::{anyhow, bail, Context};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Entitlement payload version.
pub const ENTITLEMENT_VERSION: u32 = 1;
/// Request header carrying the unix timestamp (seconds).
pub const HEADER_TIMESTAMP: &str = "x-dp-timestamp";
/// Request header carrying a 32-hex-char random nonce.
pub const HEADER_NONCE: &str = "x-dp-nonce";
/// Request header carrying the base64 (standard) Ed25519 request signature.
pub const HEADER_SIGNATURE: &str = "x-dp-signature";
/// Maximum accepted difference between device and server clocks.
pub const MAX_CLOCK_SKEW_SECS: i64 = 300;
/// Features granted to every licence unless the server says otherwise.
pub const DEFAULT_FEATURES: &[&str] = &["downloads", "media", "magnet", "hybrid", "browser"];

/// Machine-readable error codes returned in `{"error": code, "message": ...}`.
pub mod codes {
    pub const ALREADY_ACTIVE: &str = "already_active";
    pub const TRANSFERRED: &str = "transferred";
    pub const REVOKED: &str = "revoked";
    pub const EXPIRED: &str = "expired";
    pub const DEACTIVATED: &str = "deactivated";
    pub const OWNERSHIP_FAILED: &str = "ownership_failed";
    pub const INVALID_KEY: &str = "invalid_key";
    pub const MALFORMED_KEY: &str = "malformed_key";
    pub const TRIAL_USED: &str = "trial_used";
    pub const ACTIVATION_NOT_FOUND: &str = "activation_not_found";
    pub const TRANSFER_LIMIT: &str = "transfer_limit";
    pub const CLOCK_SKEW: &str = "clock_skew";
    pub const REPLAY: &str = "replay";
    pub const BAD_SIGNATURE: &str = "bad_signature";
    pub const RATE_LIMITED: &str = "rate_limited";
    pub const BAD_REQUEST: &str = "bad_request";
    pub const CONSENT_REQUIRED: &str = "consent_required";
    pub const INTERNAL: &str = "internal";
}

/// A server-signed entitlement as sent over the wire and cached by the app.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SignedEntitlement {
    /// base64url (no padding) of the entitlement JSON bytes.
    pub payload: String,
    /// base64 (standard) Ed25519 signature over the raw JSON bytes.
    pub signature: String,
}

/// The signed statement "this device may run XDM until `token_expires_at`".
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Entitlement {
    pub v: u32,
    pub activation_id: String,
    pub license_id: String,
    pub license_type: String,
    pub license_key_hint: String,
    pub device_id: String,
    pub device_name: String,
    pub issued_at: i64,
    pub token_expires_at: i64,
    pub license_expires_at: Option<i64>,
    pub features: Vec<String>,
}

impl Entitlement {
    /// True when the token is within its validity window at `now` (unix seconds).
    /// Allows the same clock skew the server accepts for `issued_at`.
    pub fn is_current(&self, now: i64) -> bool {
        now < self.token_expires_at
            && now + MAX_CLOCK_SKEW_SECS >= self.issued_at
            && self.license_expires_at.map_or(true, |e| now < e)
    }
}

/// One activation of a licence, as shown in the activation history.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ActivationRecord {
    pub device_name: String,
    pub platform: String,
    pub status: String,
    pub activated_at: i64,
    pub deactivated_at: Option<i64>,
    pub reason: Option<String>,
}

/// `device_id` = first 32 hex chars of sha256(raw 32-byte public key).
pub fn device_id_from_public_key(pk: &VerifyingKey) -> String {
    let mut h = hex::encode(Sha256::digest(pk.as_bytes()));
    h.truncate(32);
    h
}

/// base64 (standard) of the raw 32-byte public key, as sent in `device_public_key`.
pub fn encode_public_key(pk: &VerifyingKey) -> String {
    STANDARD.encode(pk.as_bytes())
}

/// Parse a base64 (standard) 32-byte Ed25519 public key.
pub fn decode_public_key(b64: &str) -> anyhow::Result<VerifyingKey> {
    let bytes = STANDARD.decode(b64.trim()).context("public key is not valid base64")?;
    let arr: [u8; 32] = bytes.try_into().map_err(|_| anyhow!("public key must be exactly 32 bytes"))?;
    VerifyingKey::from_bytes(&arr).map_err(|e| anyhow!("invalid Ed25519 public key: {e}"))
}

/// The exact bytes a device signs for a request:
/// `"{METHOD}\n{PATH}\n{timestamp}\n{nonce}\n{hex(sha256(body))}"`.
///
/// `path` is the API route path (e.g. `/v1/activate`), independent of any
/// prefix a reverse proxy may add in front of the server.
pub fn signing_message(method: &str, path: &str, ts: i64, nonce: &str, body: &[u8]) -> Vec<u8> {
    format!("{}\n{}\n{}\n{}\n{}", method, path, ts, nonce, hex::encode(Sha256::digest(body))).into_bytes()
}

/// Verify a signed entitlement against the server public key (base64 standard).
/// Only the signature and format are checked; the caller must still check the
/// device id, `token_expires_at` and `license_expires_at`.
pub fn verify_entitlement(server_public_key_b64: &str, se: &SignedEntitlement) -> anyhow::Result<Entitlement> {
    let vk = decode_public_key(server_public_key_b64).context("server public key")?;
    let payload = URL_SAFE_NO_PAD.decode(se.payload.trim()).context("entitlement payload is not valid base64url")?;
    let sig_bytes = STANDARD.decode(se.signature.trim()).context("entitlement signature is not valid base64")?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|e| anyhow!("malformed entitlement signature: {e}"))?;
    vk.verify_strict(&payload, &sig).map_err(|_| anyhow!("entitlement signature does not verify"))?;
    let ent: Entitlement = serde_json::from_slice(&payload).context("entitlement payload is not valid JSON")?;
    if ent.v != ENTITLEMENT_VERSION {
        bail!("unsupported entitlement version {}", ent.v);
    }
    Ok(ent)
}

pub(crate) fn sign_entitlement(key: &SigningKey, ent: &Entitlement) -> SignedEntitlement {
    let bytes = serde_json::to_vec(ent).expect("entitlement serialises");
    let sig = key.sign(&bytes);
    SignedEntitlement { payload: URL_SAFE_NO_PAD.encode(&bytes), signature: STANDARD.encode(sig.to_bytes()) }
}
