//! Signed-request client used by the desktop app.
//!
//! Every POST carries `device_public_key` in its JSON body and is signed with
//! the device's Ed25519 key (see [`crate::proto::signing_message`]).

use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::proto::{self, ActivationRecord, SignedEntitlement};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivateRequest {
    pub license_key: String,
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferRequest {
    pub license_key: String,
    pub email: String,
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrialRequest {
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
    pub email: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferResponse {
    pub entitlement: SignedEntitlement,
    pub previous_device: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrialResponse {
    pub entitlement: SignedEntitlement,
    pub license_key: String,
}

/// Licence client error.
#[derive(Debug, Clone)]
pub enum ClientError {
    /// The server could not be reached, or answered with something unexpected.
    Network(String),
    /// The server answered with an error (`code` is one of [`crate::proto::codes`]).
    Server { status: u16, code: String, message: String },
}

impl ClientError {
    /// The server error code, if this is a server error.
    pub fn code(&self) -> Option<&str> {
        match self {
            ClientError::Server { code, .. } => Some(code),
            ClientError::Network(_) => None,
        }
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Network(m) => write!(f, "Could not reach the license server: {m}"),
            ClientError::Server { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for ClientError {}

#[derive(Deserialize)]
struct EntitlementResponse {
    entitlement: SignedEntitlement,
}

#[derive(Deserialize)]
struct HistoryResponse {
    activations: Vec<ActivationRecord>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
    message: String,
}

/// HTTP client for the licence server.
#[derive(Clone)]
pub struct LicenseClient {
    base_url: String,
    http: reqwest::Client,
}

impl LicenseClient {
    /// `base_url` like `https://license.example.com` (a path prefix is allowed).
    pub fn new(base_url: &str) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("XDM-License/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { base_url: base_url.trim().trim_end_matches('/').to_string(), http }
    }

    pub async fn activate(&self, key: &SigningKey, req: &ActivateRequest) -> Result<SignedEntitlement, ClientError> {
        let body = json!({
            "license_key": req.license_key,
            "device_name": req.device_name,
            "platform": req.platform,
            "app_version": req.app_version,
        });
        let r: EntitlementResponse = self.signed_post(key, "/v1/activate", body).await?;
        Ok(r.entitlement)
    }

    pub async fn validate(&self, key: &SigningKey, activation_id: &str) -> Result<SignedEntitlement, ClientError> {
        let r: EntitlementResponse =
            self.signed_post(key, "/v1/validate", json!({ "activation_id": activation_id })).await?;
        Ok(r.entitlement)
    }

    pub async fn transfer(&self, key: &SigningKey, req: &TransferRequest) -> Result<TransferResponse, ClientError> {
        let body = json!({
            "license_key": req.license_key,
            "email": req.email,
            "device_name": req.device_name,
            "platform": req.platform,
            "app_version": req.app_version,
        });
        self.signed_post(key, "/v1/transfer", body).await
    }

    pub async fn deactivate(&self, key: &SigningKey, activation_id: &str) -> Result<(), ClientError> {
        let _: Value = self.signed_post(key, "/v1/deactivate", json!({ "activation_id": activation_id })).await?;
        Ok(())
    }

    pub async fn start_trial(&self, key: &SigningKey, req: &TrialRequest) -> Result<TrialResponse, ClientError> {
        let body = json!({
            "device_name": req.device_name,
            "platform": req.platform,
            "app_version": req.app_version,
            "email": req.email,
        });
        self.signed_post(key, "/v1/trial", body).await
    }

    pub async fn history(&self, key: &SigningKey, activation_id: &str) -> Result<Vec<ActivationRecord>, ClientError> {
        let r: HistoryResponse =
            self.signed_post(key, "/v1/history", json!({ "activation_id": activation_id })).await?;
        Ok(r.activations)
    }

    /// Fetch the server's entitlement public key. Use only for diagnostics:
    /// the app must trust the key pinned in its configuration, not this one.
    pub async fn server_public_key(&self) -> Result<String, ClientError> {
        #[derive(Deserialize)]
        struct R {
            public_key: String,
        }
        let resp = self
            .http
            .get(format!("{}/v1/public-key", self.base_url))
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;
        let r: R = Self::decode(resp).await?;
        Ok(r.public_key)
    }

    async fn signed_post<R: DeserializeOwned>(
        &self,
        key: &SigningKey,
        path: &str,
        mut body: Value,
    ) -> Result<R, ClientError> {
        body["device_public_key"] = Value::String(proto::encode_public_key(&key.verifying_key()));
        let bytes = serde_json::to_vec(&body).map_err(|e| ClientError::Network(e.to_string()))?;
        let ts =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let mut nonce = [0u8; 16];
        OsRng.fill_bytes(&mut nonce);
        let nonce = hex::encode(nonce);
        let sig = key.sign(&proto::signing_message("POST", path, ts, &nonce, &bytes));
        let resp = self
            .http
            .post(format!("{}{}", self.base_url, path))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(proto::HEADER_TIMESTAMP, ts.to_string())
            .header(proto::HEADER_NONCE, nonce)
            .header(proto::HEADER_SIGNATURE, STANDARD.encode(sig.to_bytes()))
            .body(bytes)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))?;
        Self::decode(resp).await
    }

    async fn decode<R: DeserializeOwned>(resp: reqwest::Response) -> Result<R, ClientError> {
        let status = resp.status();
        let bytes = resp.bytes().await.map_err(|e| ClientError::Network(e.to_string()))?;
        if status.is_success() {
            return serde_json::from_slice(&bytes)
                .map_err(|e| ClientError::Network(format!("unexpected response from the license server: {e}")));
        }
        Err(match serde_json::from_slice::<ErrorBody>(&bytes) {
            Ok(e) => ClientError::Server { status: status.as_u16(), code: e.error, message: e.message },
            Err(_) => ClientError::Server {
                status: status.as_u16(),
                code: "http_error".into(),
                message: format!("The license server returned HTTP {}.", status.as_u16()),
            },
        })
    }
}
