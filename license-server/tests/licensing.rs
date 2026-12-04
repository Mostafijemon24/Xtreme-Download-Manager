//! End-to-end tests of the device API over real HTTP with the real client.

mod common;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use common::*;
use license_server::client::TrialRequest;
use license_server::license_key_is_well_formed;
use license_server::proto::{self, SignedEntitlement};
use serde_json::json;

const ALREADY_ACTIVE_MESSAGE: &str =
    "This license is already activated on another device. Transfer your license to continue.";

#[tokio::test]
async fn first_activation_issues_a_valid_entitlement() {
    let t = TestServer::start().await;
    let key = t.license("lifetime");
    let dev = device();
    let ent = t.activate(&dev, &key, "Studio Mac").await.unwrap();

    assert_eq!(ent.v, 1);
    assert_eq!(ent.device_id, proto::device_id_from_public_key(&dev.verifying_key()));
    assert_eq!(ent.device_id.len(), 32);
    assert_eq!(ent.device_name, "Studio Mac");
    assert_eq!(ent.license_type, "lifetime");
    assert_eq!(ent.license_key_hint, key[key.len() - 4..]);
    assert_eq!(ent.license_expires_at, None);
    assert_eq!(ent.features, vec!["downloads", "media", "magnet", "hybrid", "browser"]);
    assert_eq!(ent.token_expires_at - ent.issued_at, 3 * 24 * 3600);
    assert!(ent.is_current(now()));
    assert_eq!(t.active_count(&ent.license_id), 1);

    // The key is never stored in plaintext.
    let plaintext_rows: i64 = t
        .db()
        .query_row("SELECT COUNT(*) FROM licenses WHERE key_hash = ?1 OR key_hint = ?1", [&key], |r| r.get(0))
        .unwrap();
    assert_eq!(plaintext_rows, 0);

    // Audit log records the activation.
    let audits: i64 = t
        .db()
        .query_row(
            "SELECT COUNT(*) FROM audit_logs WHERE event = 'activation' AND license_id = ?1 AND device_id = ?2 AND ip = '127.0.0.1'",
            [&ent.license_id, &ent.device_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(audits, 1);

    // Typing variations of the key are accepted.
    let ent2 = t.activate(&dev, &key.to_lowercase().replace('-', ""), "Studio Mac").await.unwrap();
    assert_eq!(ent2.activation_id, ent.activation_id);
}

#[tokio::test]
async fn reactivation_on_same_device_is_idempotent() {
    let t = TestServer::start().await;
    let key = t.license("annual");
    let dev = device();
    let a = t.activate(&dev, &key, "Laptop").await.unwrap();
    let b = t.activate(&dev, &key, "Laptop (renamed)").await.unwrap();
    assert_eq!(a.activation_id, b.activation_id);
    assert_eq!(b.device_name, "Laptop (renamed)");
    assert!(b.issued_at >= a.issued_at);
    assert_eq!(t.active_count(&a.license_id), 1);
    let rows: i64 = t
        .db()
        .query_row("SELECT COUNT(*) FROM activations WHERE license_id = ?1", [&a.license_id], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn second_device_is_rejected_with_exact_message() {
    let t = TestServer::start().await;
    let key = t.license("lifetime");
    let a = t.activate(&device(), &key, "Device A").await.unwrap();
    let msg = assert_server_err(t.activate(&device(), &key, "Device B").await, 409, "already_active");
    assert_eq!(msg, ALREADY_ACTIVE_MESSAGE);
    assert_eq!(t.active_count(&a.license_id), 1);
    let rejected: i64 = t
        .db()
        .query_row("SELECT COUNT(*) FROM audit_logs WHERE event = 'activation_rejected'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rejected, 1);
}

#[tokio::test]
async fn unknown_and_malformed_keys() {
    let t = TestServer::start().await;
    let dev = device();
    // A well-formed key that this server never issued (it comes from another server).
    let other = TestServer::start().await;
    let foreign_key = other.license("lifetime");
    assert_server_err(t.activate(&dev, &foreign_key, "X").await, 404, "invalid_key");
    assert_server_err(t.activate(&dev, "XDMM-AAAAA-AAAAA-AAAAA-AAAAA", "X").await, 400, "malformed_key");
    assert_server_err(t.transfer(&dev, &foreign_key, EMAIL, "X").await, 404, "invalid_key");
}

#[tokio::test]
async fn transfer_requires_matching_email() {
    let t = TestServer::start().await;
    let key = t.license("lifetime");
    let dev_a = device();
    let a = t.activate(&dev_a, &key, "Device A").await.unwrap();
    let b = device();
    assert_server_err(t.transfer(&b, &key, "someone-else@example.com", "Device B").await, 403, "ownership_failed");
    assert_server_err(t.transfer(&b, &key, "", "Device B").await, 403, "ownership_failed");
    assert_eq!(t.active_count(&a.license_id), 1);
    // A is still the active device.
    assert!(t.client.validate(&dev_a, &a.activation_id).await.is_ok());
    let rejected: i64 = t
        .db()
        .query_row(
            "SELECT COUNT(*) FROM audit_logs WHERE event = 'transfer_rejected' AND license_id = ?1",
            [&a.license_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rejected, 2);
}

#[tokio::test]
async fn transfer_moves_the_licence_atomically() {
    let t = TestServer::start().await;
    let key = t.license("lifetime");
    let dev_a = device();
    let dev_b = device();
    let a = t.activate(&dev_a, &key, "Device A").await.unwrap();

    // Email is matched case-insensitively and trimmed.
    let (b, previous) = t.transfer(&dev_b, &key, "  customer@EXAMPLE.com ", "Device B").await.unwrap();
    assert_eq!(previous.as_deref(), Some("Device A"));
    assert_eq!(b.license_id, a.license_id);
    assert_ne!(b.activation_id, a.activation_id);
    assert_eq!(b.device_id, proto::device_id_from_public_key(&dev_b.verifying_key()));

    // Old device is told it was transferred; new device validates.
    assert_server_err(t.client.validate(&dev_a, &a.activation_id).await, 403, "transferred");
    let v = t.client.validate(&dev_b, &b.activation_id).await.unwrap();
    assert_eq!(t.verify(&v).activation_id, b.activation_id);

    // Exactly one active activation, in the DB and in the history.
    assert_eq!(t.active_count(&a.license_id), 1);
    let history = t.client.history(&dev_b, &b.activation_id).await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history.iter().filter(|r| r.status == "active").count(), 1);
    assert_eq!(history[0].device_name, "Device A");
    assert_eq!(history[0].status, "transferred");
    assert!(history[0].deactivated_at.is_some());
    assert_eq!(history[1].device_name, "Device B");

    // The old device can still read the history of its licence.
    assert_eq!(t.client.history(&dev_a, &a.activation_id).await.unwrap().len(), 2);
    // A stranger cannot.
    assert_server_err(t.client.history(&device(), &a.activation_id).await, 404, "activation_not_found");

    // The transfer is recorded.
    let transfers: i64 = t
        .db()
        .query_row("SELECT COUNT(*) FROM transfers WHERE license_id = ?1", [&a.license_id], |r| r.get(0))
        .unwrap();
    assert_eq!(transfers, 1);

    // Device A activating again is now rejected (B holds the licence).
    assert_server_err(t.activate(&dev_a, &key, "Device A").await, 409, "already_active");
}

#[tokio::test]
async fn expired_licence_is_rejected() {
    let t = TestServer::start().await;
    let expired_key = t.server.create_license("annual", EMAIL, Some(-1)).unwrap();
    assert_server_err(t.activate(&device(), &expired_key, "A").await, 403, "expired");

    // A licence that expires after activation fails validation.
    let key = t.license("monthly");
    let dev = device();
    let ent = t.activate(&dev, &key, "A").await.unwrap();
    assert!(ent.license_expires_at.unwrap() > now());
    assert!(ent.token_expires_at <= ent.license_expires_at.unwrap());
    t.db()
        .execute("UPDATE licenses SET expires_at = ?1 WHERE id = ?2", rusqlite::params![now() - 10, ent.license_id])
        .unwrap();
    assert_server_err(t.client.validate(&dev, &ent.activation_id).await, 403, "expired");
}

#[tokio::test]
async fn revoked_licence_is_rejected() {
    let t = TestServer::start().await;
    let key = t.license("lifetime");
    let dev = device();
    let ent = t.activate(&dev, &key, "A").await.unwrap();
    t.server.revoke_license(&ent.license_id, "chargeback").unwrap();
    assert_server_err(t.client.validate(&dev, &ent.activation_id).await, 403, "revoked");
    assert_server_err(t.activate(&device(), &key, "B").await, 403, "revoked");
    assert_server_err(t.activate(&dev, &key, "A").await, 403, "revoked");
    assert_eq!(t.active_count(&ent.license_id), 0);
}

#[tokio::test]
async fn subscription_status_controls_validation() {
    let t = TestServer::start().await;
    let key = t.license("subscription");
    let dev = device();
    let ent = t.activate(&dev, &key, "A").await.unwrap();
    assert_eq!(ent.license_type, "subscription");

    t.server.set_subscription_status(&ent.license_id, "inactive").unwrap();
    assert_server_err(t.client.validate(&dev, &ent.activation_id).await, 403, "expired");
    t.server.set_subscription_status(&ent.license_id, "cancelled").unwrap();
    assert_server_err(t.client.validate(&dev, &ent.activation_id).await, 403, "revoked");
    t.server.set_subscription_status(&ent.license_id, "active").unwrap();
    assert!(t.client.validate(&dev, &ent.activation_id).await.is_ok());
    assert!(t.server.set_subscription_status(&ent.license_id, "bogus").is_err());
}

#[tokio::test]
async fn deactivate_then_validate_reports_deactivated() {
    let t = TestServer::start().await;
    let key = t.license("lifetime");
    let dev = device();
    let ent = t.activate(&dev, &key, "A").await.unwrap();

    // Another device cannot deactivate it.
    assert_server_err(t.client.deactivate(&device(), &ent.activation_id).await, 404, "activation_not_found");

    t.client.deactivate(&dev, &ent.activation_id).await.unwrap();
    t.client.deactivate(&dev, &ent.activation_id).await.unwrap(); // idempotent
    assert_server_err(t.client.validate(&dev, &ent.activation_id).await, 403, "deactivated");
    assert_eq!(t.active_count(&ent.license_id), 0);

    // The licence is free again: another device can activate it directly.
    let other = t.activate(&device(), &key, "B").await.unwrap();
    assert_ne!(other.activation_id, ent.activation_id);
}

#[tokio::test]
async fn trial_once_per_device() {
    let t = TestServer::start().await;
    let dev = device();
    let req = TrialRequest {
        device_name: "Trial Mac".into(),
        platform: "macos".into(),
        app_version: "1.0.0".into(),
        email: Some("Trial@Example.com".into()),
    };
    let r = t.client.start_trial(&dev, &req).await.unwrap();
    assert!(license_key_is_well_formed(&r.license_key));
    let ent = t.verify(&r.entitlement);
    assert_eq!(ent.license_type, "trial");
    let exp = ent.license_expires_at.unwrap();
    assert!((exp - (now() + 14 * 86_400)).abs() < 60);
    assert!(t.client.validate(&dev, &ent.activation_id).await.is_ok());

    assert_server_err(t.client.start_trial(&dev, &req).await, 409, "trial_used");
    // Even after deactivating, the same device cannot start another trial.
    t.client.deactivate(&dev, &ent.activation_id).await.unwrap();
    assert_server_err(t.client.start_trial(&dev, &req).await, 409, "trial_used");

    // A different device can, without an email.
    let other = TrialRequest { email: None, ..req.clone() };
    assert!(t.client.start_trial(&device(), &other).await.is_ok());

    // The trial key can be transferred with the trial email.
    let (moved, _) = t.transfer(&device(), &r.license_key, "trial@example.com", "New").await.unwrap();
    assert_eq!(moved.license_type, "trial");
}

#[tokio::test]
async fn replayed_request_is_rejected() {
    let t = TestServer::start().await;
    let key = t.license("lifetime");
    let dev = device();
    let n = nonce();
    let ts = now();
    let body = json!({"license_key": key, "device_name": "A", "platform": "macos", "app_version": "1.0.0"});
    let (s1, _) = t.raw_signed(&dev, "/v1/activate", body.clone(), ts, &n, "/v1/activate").await;
    assert_eq!(s1, 200);
    let (s2, j2) = t.raw_signed(&dev, "/v1/activate", body, ts, &n, "/v1/activate").await;
    assert_eq!(s2, 401);
    assert_eq!(j2["error"], "replay");
    let audits: i64 = t
        .db()
        .query_row(
            "SELECT COUNT(*) FROM audit_logs WHERE event = 'request_rejected' AND details LIKE '%replay%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(audits, 1);
}

#[tokio::test]
async fn clock_skew_is_rejected() {
    let t = TestServer::start().await;
    let key = t.license("lifetime");
    let dev = device();
    let body = json!({"license_key": key, "device_name": "A", "platform": "macos", "app_version": "1.0.0"});
    for ts in [now() - 301 - 5, now() + 301 + 5] {
        let (s, j) = t.raw_signed(&dev, "/v1/activate", body.clone(), ts, &nonce(), "/v1/activate").await;
        assert_eq!((s, j["error"].as_str()), (401, Some("clock_skew")));
    }
    // Within the window is fine.
    let (s, _) = t.raw_signed(&dev, "/v1/activate", body, now() - 200, &nonce(), "/v1/activate").await;
    assert_eq!(s, 200);
}

#[tokio::test]
async fn bad_signature_is_rejected() {
    let t = TestServer::start().await;
    let key = t.license("lifetime");
    let dev = device();
    let body = json!({"license_key": key, "device_name": "A", "platform": "macos", "app_version": "1.0.0"});

    // Signed for a different path.
    let (s, j) = t.raw_signed(&dev, "/v1/activate", body.clone(), now(), &nonce(), "/v1/transfer").await;
    assert_eq!((s, j["error"].as_str()), (401, Some("bad_signature")));

    // Body claims one public key but is signed by another device.
    let other = device();
    let mut forged = body.clone();
    forged["device_public_key"] = json!(proto::encode_public_key(&other.verifying_key()));
    let bytes = serde_json::to_vec(&forged).unwrap();
    let ts = now();
    let n = nonce();
    use ed25519_dalek::Signer;
    let sig = dev.sign(&proto::signing_message("POST", "/v1/activate", ts, &n, &bytes));
    let resp = reqwest::Client::new()
        .post(format!("{}/v1/activate", t.base))
        .header("content-type", "application/json")
        .header(proto::HEADER_TIMESTAMP, ts.to_string())
        .header(proto::HEADER_NONCE, &n)
        .header(proto::HEADER_SIGNATURE, STANDARD.encode(sig.to_bytes()))
        .body(bytes)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 401);
    assert_eq!(resp.json::<serde_json::Value>().await.unwrap()["error"], "bad_signature");

    // Missing signature headers.
    let resp = reqwest::Client::new().post(format!("{}/v1/activate", t.base)).json(&body).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 401);
    assert_eq!(resp.json::<serde_json::Value>().await.unwrap()["error"], "bad_signature");

    // Nothing was activated.
    let id = t.server.license_id_for_key(&key).unwrap().unwrap();
    assert_eq!(t.active_count(&id), 0);
}

#[tokio::test]
async fn rate_limit_triggers_429() {
    let t = TestServer::start_with_rate(5).await;
    let http = reqwest::Client::new();
    let mut statuses = Vec::new();
    for _ in 0..12 {
        let r = http.get(format!("{}/v1/public-key", t.base)).send().await.unwrap();
        let status = r.status().as_u16();
        if status == 429 {
            assert_eq!(r.json::<serde_json::Value>().await.unwrap()["error"], "rate_limited");
        }
        statuses.push(status);
    }
    assert!(statuses[..5].iter().all(|&s| s == 200), "{statuses:?}");
    assert!(statuses.contains(&429), "{statuses:?}");
    // Signed endpoints are limited too, surfaced through the client.
    assert_server_err(t.activate(&device(), &t.license("lifetime"), "A").await, 429, "rate_limited");
    // Health checks are not limited.
    assert_eq!(http.get(format!("{}/healthz", t.base)).send().await.unwrap().text().await.unwrap(), "ok");
}

#[tokio::test]
async fn entitlement_signature_verifies_and_detects_tampering() {
    let t = TestServer::start().await;
    let key = t.license("lifetime");
    let se = t.client.activate(&device(), &activate_req(&key, "A")).await.unwrap();
    let pk = t.server.public_key_b64();
    assert_eq!(t.client.server_public_key().await.unwrap(), pk);
    let ent = proto::verify_entitlement(&pk, &se).unwrap();

    // Tamper with the payload (extend the token).
    let mut forged = ent.clone();
    forged.token_expires_at += 365 * 86_400;
    let tampered = SignedEntitlement {
        payload: URL_SAFE_NO_PAD.encode(serde_json::to_vec(&forged).unwrap()),
        signature: se.signature.clone(),
    };
    assert!(proto::verify_entitlement(&pk, &tampered).is_err());

    // Tamper with the signature.
    let mut sig = STANDARD.decode(&se.signature).unwrap();
    sig[0] ^= 1;
    let bad_sig = SignedEntitlement { payload: se.payload.clone(), signature: STANDARD.encode(sig) };
    assert!(proto::verify_entitlement(&pk, &bad_sig).is_err());

    // Wrong server key.
    let other = TestServer::start().await;
    assert!(proto::verify_entitlement(&other.server.public_key_b64(), &se).is_err());

    // The server key persists across restarts of the same data dir.
    let reopened = license_server::LicenseServer::open(license_server::ServerConfig::new(t.dir.path())).unwrap();
    assert_eq!(reopened.public_key_b64(), pk);
}

#[test]
fn key_checksum_validation() {
    let dir = tempfile::tempdir().unwrap();
    let server = license_server::LicenseServer::open(license_server::ServerConfig::new(dir.path())).unwrap();
    for _ in 0..50 {
        let key = server.create_license("lifetime", EMAIL, None).unwrap();
        assert!(key.starts_with("XDMM-"));
        assert_eq!(key.len(), 28);
        assert_eq!(key.split('-').count(), 5);
        assert!(license_key_is_well_formed(&key));
        assert!(license_key_is_well_formed(&key.to_lowercase()));
        assert!(license_key_is_well_formed(&key.replace('-', "")));
        assert!(license_key_is_well_formed(&format!("  {key}\n")));
        // Any single-character typo is caught.
        let bytes: Vec<u8> = key.bytes().collect();
        for pos in 5..bytes.len() {
            if bytes[pos] == b'-' {
                continue;
            }
            for c in b"0123456789ABCDEFGHJKMNPQRSTVWXYZ" {
                if *c == bytes[pos] {
                    continue;
                }
                let mut m = bytes.clone();
                m[pos] = *c;
                assert!(!license_key_is_well_formed(std::str::from_utf8(&m).unwrap()));
            }
        }
    }
    assert!(!license_key_is_well_formed(""));
    assert!(!license_key_is_well_formed("XDMM-"));
    assert!(!license_key_is_well_formed("ABCD-AAAAA-AAAAA-AAAAA-AAAAA"));
    assert!(!license_key_is_well_formed("XDMM-UUUUU-UUUUU-UUUUU-UUUUU"));
    assert!(!license_key_is_well_formed("XDMM-AAAAA-AAAAA-AAAAA-AAAAAA"));
    // Crockford aliases: O reads as 0, I/L read as 1.
    let key = server.create_license("lifetime", EMAIL, None).unwrap();
    let body = &key[5..];
    if body.contains('0') {
        let aliased = format!("XDMM-{}", body.replace('0', "O"));
        assert!(license_key_is_well_formed(&aliased));
    }
}

#[tokio::test]
async fn concurrent_activations_allow_exactly_one_device() {
    let t = TestServer::start().await;
    for _ in 0..5 {
        let key = t.license("lifetime");
        let (b, c) = (device(), device());
        let (rb, rc) = tokio::join!(t.activate(&b, &key, "B"), t.activate(&c, &key, "C"));
        let ok = [rb.is_ok(), rc.is_ok()];
        assert_eq!(ok.iter().filter(|x| **x).count(), 1, "{rb:?} {rc:?}");
        let loser = if rb.is_ok() { rc } else { rb };
        assert_server_err(loser, 409, "already_active");
        let id = t.server.license_id_for_key(&key).unwrap().unwrap();
        assert_eq!(t.active_count(&id), 1);
    }
}

#[tokio::test]
async fn concurrent_transfers_leave_exactly_one_active_activation() {
    let t = TestServer::start().await;
    for round in 0..5 {
        let key = t.license("lifetime");
        let dev_a = device();
        let a = t.activate(&dev_a, &key, "A").await.unwrap();
        let (dev_b, dev_c) = (device(), device());
        let tb = tokio::spawn({
            let client = t.client.clone();
            let key = key.clone();
            let dev = dev_b.clone();
            async move { client.transfer(&dev, &transfer_req(&key, EMAIL, "B")).await }
        });
        let tc = tokio::spawn({
            let client = t.client.clone();
            let key = key.clone();
            let dev = dev_c.clone();
            async move { client.transfer(&dev, &transfer_req(&key, EMAIL, "C")).await }
        });
        let (rb, rc) = (tb.await.unwrap(), tc.await.unwrap());
        assert!(rb.is_ok() || rc.is_ok(), "round {round}: {rb:?} {rc:?}");
        assert_eq!(t.active_count(&a.license_id), 1, "round {round}");

        // Exactly one of B and C validates; A and the other are "transferred".
        assert_server_err(t.client.validate(&dev_a, &a.activation_id).await, 403, "transferred");
        let mut valid = 0;
        for (dev, r) in [(&dev_b, &rb), (&dev_c, &rc)] {
            if let Ok(resp) = r {
                let act = t.verify(&resp.entitlement).activation_id;
                match t.client.validate(dev, &act).await {
                    Ok(_) => valid += 1,
                    Err(e) => assert_eq!(e.code(), Some("transferred")),
                }
            }
        }
        assert_eq!(valid, 1, "round {round}");
        let history = t.client.history(&dev_a, &a.activation_id).await.unwrap();
        assert_eq!(history.iter().filter(|h| h.status == "active").count(), 1);
    }
}

#[tokio::test]
async fn updates_endpoint_serves_newest_release() {
    let t = TestServer::start().await;
    let http = reqwest::Client::new();
    t.server
        .add_release("1.1.0", "darwin", "aarch64", "https://dl.example.com/1.1.0.tar.gz", "sig110", "Fixes")
        .unwrap();
    t.server.add_release("1.2.0", "darwin", "aarch64", "https://dl.example.com/1.2.0.tar.gz", "sig120", "New").unwrap();
    t.server.add_release("1.10.0-beta.1", "darwin", "x86_64", "https://dl.example.com/b.tar.gz", "sigb", "").unwrap();
    assert!(t.server.add_release("1.2.0", "darwin", "aarch64", "https://x", "s", "").is_err());
    assert!(t.server.add_release("not-semver", "darwin", "aarch64", "https://x", "s", "").is_err());

    let r = http.get(format!("{}/v1/updates/darwin/aarch64/1.0.0", t.base)).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let j: serde_json::Value = r.json().await.unwrap();
    assert_eq!(j["version"], "1.2.0");
    assert_eq!(j["url"], "https://dl.example.com/1.2.0.tar.gz");
    assert_eq!(j["signature"], "sig120");
    assert_eq!(j["notes"], "New");
    assert!(j["pub_date"].as_str().unwrap().ends_with('Z'));

    let r = http.get(format!("{}/v1/updates/darwin/aarch64/1.2.0", t.base)).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 204);
    let r = http.get(format!("{}/v1/updates/linux/aarch64/0.1.0", t.base)).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 204);
    let r = http.get(format!("{}/v1/updates/darwin/x86_64/1.9.0", t.base)).send().await.unwrap();
    assert_eq!(r.json::<serde_json::Value>().await.unwrap()["version"], "1.10.0-beta.1");
    let r = http.get(format!("{}/v1/updates/darwin/aarch64/garbage", t.base)).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 400);
}

#[tokio::test]
async fn diagnostics_require_consent() {
    let t = TestServer::start().await;
    let http = reqwest::Client::new();
    let url = format!("{}/v1/diagnostics", t.base);
    let report = json!({"crash": "panic at foo.rs:1", "downloads": 3});
    let r = http
        .post(&url)
        .json(&json!({"app_version": "1.0.0", "platform": "macos", "report": report}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
    assert_eq!(r.json::<serde_json::Value>().await.unwrap()["error"], "consent_required");
    let r = http
        .post(&url)
        .json(&json!({"app_version": "1.0.0", "platform": "macos", "consent": false, "report": report}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
    let r = http
        .post(&url)
        .json(&json!({"app_version": "1.0.0", "platform": "macos", "consent": true, "report": report}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let n: i64 = t.db().query_row("SELECT COUNT(*) FROM diagnostics", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
    // Oversized bodies are refused.
    let big = "x".repeat(100 * 1024);
    let r = http
        .post(&url)
        .json(&json!({"app_version": "1", "platform": "m", "consent": true, "report": big}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 413);
}
