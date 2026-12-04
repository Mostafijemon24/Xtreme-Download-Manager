#![allow(dead_code)]

use std::net::SocketAddr;
use std::path::PathBuf;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use license_server::client::{ActivateRequest, ClientError, LicenseClient, TransferRequest};
use license_server::proto::{self, Entitlement, SignedEntitlement};
use license_server::{LicenseServer, ServerConfig};
use rand::rngs::OsRng;

pub const EMAIL: &str = "Customer@Example.com";

pub struct TestServer {
    pub server: LicenseServer,
    pub client: LicenseClient,
    pub base: String,
    pub dir: tempfile::TempDir,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl TestServer {
    pub async fn start() -> Self {
        Self::start_with_rate(10_000).await
    }

    pub async fn start_with_rate(rate_limit_per_minute: u32) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cfg = ServerConfig::new(dir.path());
        cfg.rate_limit_per_minute = rate_limit_per_minute;
        let server = LicenseServer::open(cfg).expect("open server");
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let (bound, handle) = server.clone().serve(addr).await.expect("serve");
        let base = format!("http://{bound}");
        Self { client: LicenseClient::new(&base), server, base, dir, handle }
    }

    pub fn db_path(&self) -> PathBuf {
        self.server.database_path()
    }

    pub fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.db_path()).expect("open db")
    }

    pub fn active_count(&self, license_id: &str) -> i64 {
        self.db()
            .query_row(
                "SELECT COUNT(*) FROM activations WHERE license_id = ?1 AND status = 'active'",
                [license_id],
                |r| r.get(0),
            )
            .unwrap()
    }

    pub fn verify(&self, se: &SignedEntitlement) -> Entitlement {
        proto::verify_entitlement(&self.server.public_key_b64(), se).expect("entitlement verifies")
    }

    pub fn license(&self, ty: &str) -> String {
        self.server.create_license(ty, EMAIL, None).expect("create licence")
    }

    pub async fn activate(&self, key: &SigningKey, license_key: &str, name: &str) -> Result<Entitlement, ClientError> {
        let se = self.client.activate(key, &activate_req(license_key, name)).await?;
        Ok(self.verify(&se))
    }

    pub async fn transfer(
        &self,
        key: &SigningKey,
        license_key: &str,
        email: &str,
        name: &str,
    ) -> Result<(Entitlement, Option<String>), ClientError> {
        let r = self.client.transfer(key, &transfer_req(license_key, email, name)).await?;
        Ok((self.verify(&r.entitlement), r.previous_device))
    }

    /// Send a signed POST with explicit timestamp/nonce (for replay & skew tests).
    pub async fn raw_signed(
        &self,
        key: &SigningKey,
        path: &str,
        mut body: serde_json::Value,
        ts: i64,
        nonce: &str,
        sign_path: &str,
    ) -> (u16, serde_json::Value) {
        body["device_public_key"] = serde_json::Value::String(proto::encode_public_key(&key.verifying_key()));
        let bytes = serde_json::to_vec(&body).unwrap();
        let sig = key.sign(&proto::signing_message("POST", sign_path, ts, nonce, &bytes));
        let resp = reqwest::Client::new()
            .post(format!("{}{}", self.base, path))
            .header("content-type", "application/json")
            .header(proto::HEADER_TIMESTAMP, ts.to_string())
            .header(proto::HEADER_NONCE, nonce)
            .header(proto::HEADER_SIGNATURE, STANDARD.encode(sig.to_bytes()))
            .body(bytes)
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let json = resp.json().await.unwrap_or(serde_json::Value::Null);
        (status, json)
    }
}

pub fn device() -> SigningKey {
    SigningKey::generate(&mut OsRng)
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

pub fn nonce() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

pub fn activate_req(license_key: &str, name: &str) -> ActivateRequest {
    ActivateRequest {
        license_key: license_key.into(),
        device_name: name.into(),
        platform: "macos-aarch64".into(),
        app_version: "1.0.0".into(),
    }
}

pub fn transfer_req(license_key: &str, email: &str, name: &str) -> TransferRequest {
    TransferRequest {
        license_key: license_key.into(),
        email: email.into(),
        device_name: name.into(),
        platform: "windows-x86_64".into(),
        app_version: "1.0.0".into(),
    }
}

/// Assert a server error with the given status and code.
pub fn assert_server_err<T: std::fmt::Debug>(r: Result<T, ClientError>, status: u16, code: &str) -> String {
    match r {
        Err(ClientError::Server { status: s, code: c, message }) => {
            assert_eq!((s, c.as_str()), (status, code), "unexpected error: {message}");
            message
        }
        other => panic!("expected server error {status} {code}, got {other:?}"),
    }
}
