//! Licensing business logic. Every state change runs in one `BEGIN IMMEDIATE`
//! transaction and writes an audit event in the same transaction.

use anyhow::{anyhow, bail};
use rusqlite::{params, Connection};
use serde_json::json;

use crate::api::{err, ApiError};
use crate::db::{self, ActivationRow, LicenseRow, NewActivation};
use crate::keys;
use crate::proto::{self, ActivationRecord, Entitlement, SignedEntitlement, DEFAULT_FEATURES};
use crate::util::{clean_text, now};
use crate::LicenseServer;

pub(crate) const LICENSE_TYPES: &[&str] = &["lifetime", "annual", "monthly", "trial", "subscription"];
pub(crate) const RENEWABLE_TYPES: &[&str] = &["annual", "monthly", "subscription"];
pub(crate) const SUBSCRIPTION_STATUSES: &[&str] = &["active", "inactive", "cancelled"];
pub(crate) const TRIAL_DAYS: i64 = 14;
/// Customer-initiated transfers allowed per licence in a rolling 30 days.
const MAX_TRANSFERS_PER_30_DAYS: i64 = 10;

/// An authenticated device (its signature has been verified).
pub(crate) struct Device {
    pub id: String,
    pub public_key_b64: String,
}

impl Device {
    fn actor(&self) -> String {
        format!("device:{}", self.id)
    }
}

/// Sanitised device-supplied descriptive fields.
pub(crate) struct ClientInfo {
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
}

impl ClientInfo {
    pub(crate) fn new(device_name: &str, platform: &str, app_version: &str) -> Self {
        let device_name = clean_text(device_name, 128);
        Self {
            device_name: if device_name.is_empty() { "Unnamed device".into() } else { device_name },
            platform: clean_text(platform, 64),
            app_version: clean_text(app_version, 64),
        }
    }
}

pub(crate) fn default_days(license_type: &str) -> Option<i64> {
    match license_type {
        "annual" => Some(365),
        "monthly" | "subscription" => Some(30),
        "trial" => Some(TRIAL_DAYS),
        _ => None,
    }
}

/// Basic email sanity check (the email is an ownership secret, not a mailbox we verify).
pub(crate) fn normalize_email(email: &str) -> Option<String> {
    let e = email.trim().to_lowercase();
    let (local, domain) = e.split_once('@')?;
    if local.is_empty() || domain.is_empty() || e.len() > 254 || e.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(e)
}

/// Why a licence cannot be used right now, if it cannot.
pub(crate) fn check_license(lic: &LicenseRow, now: i64) -> Result<(), ApiError> {
    if lic.status == "revoked" {
        return Err(err::revoked().lic(&lic.id));
    }
    match lic.subscription_status.as_deref() {
        Some("cancelled") => {
            return Err(err::revoked_msg("This subscription has been cancelled. Please contact support.").lic(&lic.id))
        }
        Some("inactive") => {
            return Err(err::expired_msg("Your subscription is inactive. Please renew to continue.").lic(&lic.id))
        }
        _ => {}
    }
    if lic.expires_at.is_some_and(|e| e <= now) {
        return Err(err::expired().lic(&lic.id));
    }
    Ok(())
}

/// Error for an activation that is no longer active.
fn inactive_activation_error(act: &ActivationRow) -> ApiError {
    let e = match act.status.as_str() {
        "transferred" => err::transferred(),
        "revoked" => err::revoked(),
        _ if act.reason.as_deref() == Some("admin_reset") => {
            err::deactivated_msg("This device was deactivated by support. Activate your license again to continue.")
        }
        _ => err::deactivated(),
    };
    e.lic(&act.license_id)
}

fn record_transfer(
    conn: &Connection,
    license_id: &str,
    from: Option<&ActivationRow>,
    to: Option<&ActivationRow>,
    initiated_by: &str,
    ip: Option<&str>,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO transfers (id, license_id, from_activation_id, to_activation_id, from_device_name, \
         to_device_name, initiated_by, ip, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            uuid::Uuid::new_v4().to_string(),
            license_id,
            from.map(|a| a.id.as_str()),
            to.map(|a| a.id.as_str()),
            from.map(|a| a.device_name.as_str()),
            to.map(|a| a.device_name.as_str()),
            initiated_by,
            ip,
            now
        ],
    )?;
    Ok(())
}

impl LicenseServer {
    fn entitlement(&self, lic: &LicenseRow, act: &ActivationRow, now: i64) -> SignedEntitlement {
        let mut token_expires_at = now + self.inner.cfg.token_ttl_secs;
        if let Some(exp) = lic.expires_at {
            token_expires_at = token_expires_at.min(exp);
        }
        let ent = Entitlement {
            v: proto::ENTITLEMENT_VERSION,
            activation_id: act.id.clone(),
            license_id: lic.id.clone(),
            license_type: lic.license_type.clone(),
            license_key_hint: lic.key_hint.clone(),
            device_id: act.device_id.clone(),
            device_name: act.device_name.clone(),
            issued_at: now,
            token_expires_at,
            license_expires_at: lic.expires_at,
            features: lic.features.clone(),
        };
        proto::sign_entitlement(&self.inner.signing_key, &ent)
    }

    /// Record a rejected request (best effort; never fails the request).
    pub(crate) fn audit_rejection(
        &self,
        event: &str,
        device_id: Option<&str>,
        ip: &str,
        e: &ApiError,
        mut details: serde_json::Value,
    ) {
        if e.status.is_server_error() {
            return;
        }
        if let Some(obj) = details.as_object_mut() {
            obj.insert("error".into(), json!(e.code));
            obj.insert("status".into(), json!(e.status.as_u16()));
        }
        let actor = device_id.map_or_else(|| "anonymous".to_string(), |d| format!("device:{d}"));
        let conn = self.db();
        if let Err(err) = db::audit(&conn, event, &actor, e.license_id.as_deref(), device_id, Some(ip), &details) {
            eprintln!("license-server: audit write failed: {err}");
        }
    }

    fn new_activation(
        &self,
        tx: &Connection,
        lic: &LicenseRow,
        dev: &Device,
        info: &ClientInfo,
        ip: &str,
        now: i64,
    ) -> Result<ActivationRow, ApiError> {
        db::insert_activation(
            tx,
            &NewActivation {
                license_id: &lic.id,
                device_id: &dev.id,
                device_public_key: &dev.public_key_b64,
                device_name: &info.device_name,
                platform: &info.platform,
                app_version: &info.app_version,
                ip,
                now,
            },
        )
        .map_err(
            |e| {
                if db::is_constraint_violation(&e) {
                    err::already_active().lic(&lic.id)
                } else {
                    e.into()
                }
            },
        )
    }

    /// Same device already active: refresh its descriptive fields.
    fn refresh_activation(
        &self,
        tx: &Connection,
        act: &mut ActivationRow,
        dev: &Device,
        info: &ClientInfo,
        now: i64,
    ) -> rusqlite::Result<()> {
        tx.execute(
            "UPDATE activations SET device_name = ?1, platform = ?2, app_version = ?3, \
             device_public_key = ?4, last_validated_at = ?5 WHERE id = ?6",
            params![info.device_name, info.platform, info.app_version, dev.public_key_b64, now, act.id],
        )?;
        act.device_name = info.device_name.clone();
        act.platform = info.platform.clone();
        act.app_version = info.app_version.clone();
        act.last_validated_at = Some(now);
        Ok(())
    }

    pub(crate) fn svc_activate(
        &self,
        dev: &Device,
        license_key: &str,
        info: &ClientInfo,
        ip: &str,
    ) -> Result<SignedEntitlement, ApiError> {
        let res = (|| {
            let canonical = keys::normalize(license_key).ok_or_else(err::malformed_key)?;
            let hash = keys::hash_key(&self.inner.pepper, &canonical);
            let now = now();
            self.write_tx(|tx| {
                let lic = db::license_by_hash(tx, &hash)?.ok_or_else(err::invalid_key)?;
                check_license(&lic, now)?;
                let act = match db::active_activation(tx, &lic.id)? {
                    Some(mut a) if a.device_id == dev.id => {
                        self.refresh_activation(tx, &mut a, dev, info, now)?;
                        db::audit(
                            tx,
                            "reactivation",
                            &dev.actor(),
                            Some(&lic.id),
                            Some(&dev.id),
                            Some(ip),
                            &json!({"activation_id": a.id, "app_version": info.app_version}),
                        )?;
                        a
                    }
                    Some(_) => return Err(err::already_active().lic(&lic.id)),
                    None => {
                        let a = self.new_activation(tx, &lic, dev, info, ip, now)?;
                        db::audit(
                            tx,
                            "activation",
                            &dev.actor(),
                            Some(&lic.id),
                            Some(&dev.id),
                            Some(ip),
                            &json!({"activation_id": a.id, "device_name": a.device_name,
                                    "platform": a.platform, "app_version": a.app_version}),
                        )?;
                        a
                    }
                };
                Ok(self.entitlement(&lic, &act, now))
            })
        })();
        if let Err(e) = &res {
            self.audit_rejection("activation_rejected", Some(&dev.id), ip, e, json!({"device_name": info.device_name}));
        }
        res
    }

    pub(crate) fn svc_validate(
        &self,
        dev: &Device,
        activation_id: &str,
        ip: &str,
    ) -> Result<SignedEntitlement, ApiError> {
        let now = now();
        let res = self.write_tx(|tx| {
            let act = db::activation_for_device(tx, activation_id, &dev.id)?.ok_or_else(err::activation_not_found)?;
            if act.status != "active" {
                return Err(inactive_activation_error(&act));
            }
            let lic = db::license_by_id(tx, &act.license_id)?.ok_or_else(err::invalid_key)?;
            check_license(&lic, now)?;
            tx.execute("UPDATE activations SET last_validated_at = ?1 WHERE id = ?2", params![now, act.id])?;
            Ok(self.entitlement(&lic, &act, now))
        });
        if let Err(e) = &res {
            self.audit_rejection("validation_rejected", Some(&dev.id), ip, e, json!({"activation_id": activation_id}));
        }
        res
    }

    pub(crate) fn svc_transfer(
        &self,
        dev: &Device,
        license_key: &str,
        email: &str,
        info: &ClientInfo,
        ip: &str,
    ) -> Result<(SignedEntitlement, Option<String>), ApiError> {
        let res = (|| {
            let canonical = keys::normalize(license_key).ok_or_else(err::malformed_key)?;
            let hash = keys::hash_key(&self.inner.pepper, &canonical);
            let email = email.trim().to_lowercase();
            let now = now();
            self.write_tx(|tx| {
                let lic = db::license_by_hash(tx, &hash)?.ok_or_else(err::invalid_key)?;
                let owner_ok = matches!(&lic.customer_email, Some(e) if !email.is_empty() && *e == email);
                if !owner_ok {
                    return Err(err::ownership_failed().lic(&lic.id));
                }
                check_license(&lic, now)?;
                let current = db::active_activation(tx, &lic.id)?;
                if let Some(mut a) = current.clone().filter(|a| a.device_id == dev.id) {
                    self.refresh_activation(tx, &mut a, dev, info, now)?;
                    db::audit(tx, "reactivation", &dev.actor(), Some(&lic.id), Some(&dev.id), Some(ip),
                        &json!({"activation_id": a.id, "via": "transfer"}))?;
                    return Ok((self.entitlement(&lic, &a, now), None));
                }
                let recent: i64 = db::count(
                    tx,
                    "SELECT COUNT(*) FROM transfers WHERE license_id = ?1 AND initiated_by = 'customer' AND created_at > ?2",
                    params![lic.id, now - 30 * 86_400],
                )?;
                if current.is_some() && recent >= MAX_TRANSFERS_PER_30_DAYS {
                    return Err(err::transfer_limit().lic(&lic.id));
                }
                // Revoke the old activation *before* inserting the new one: inside this
                // transaction there is never a moment with two active rows.
                if let Some(old) = &current {
                    tx.execute(
                        "UPDATE activations SET status = 'transferred', deactivated_at = ?1, reason = 'transferred' \
                         WHERE id = ?2 AND status = 'active'",
                        params![now, old.id],
                    )?;
                }
                let new = self.new_activation(tx, &lic, dev, info, ip, now)?;
                if let Some(old) = &current {
                    record_transfer(tx, &lic.id, Some(old), Some(&new), "customer", Some(ip), now)?;
                }
                db::audit(tx, "transfer", &dev.actor(), Some(&lic.id), Some(&dev.id), Some(ip), &json!({
                    "from_activation_id": current.as_ref().map(|a| &a.id),
                    "from_device_id": current.as_ref().map(|a| &a.device_id),
                    "from_device_name": current.as_ref().map(|a| &a.device_name),
                    "to_activation_id": new.id,
                    "to_device_name": new.device_name,
                }))?;
                Ok((self.entitlement(&lic, &new, now), current.map(|a| a.device_name)))
            })
        })();
        if let Err(e) = &res {
            self.audit_rejection("transfer_rejected", Some(&dev.id), ip, e, json!({"device_name": info.device_name}));
        }
        res
    }

    pub(crate) fn svc_deactivate(&self, dev: &Device, activation_id: &str, ip: &str) -> Result<(), ApiError> {
        let now = now();
        let res = self.write_tx(|tx| {
            let act = db::activation_for_device(tx, activation_id, &dev.id)?.ok_or_else(err::activation_not_found)?;
            match act.status.as_str() {
                "active" => {
                    tx.execute(
                        "UPDATE activations SET status = 'deactivated', deactivated_at = ?1, reason = 'user' WHERE id = ?2",
                        params![now, act.id],
                    )?;
                    db::audit(tx, "deactivation", &dev.actor(), Some(&act.license_id), Some(&dev.id), Some(ip),
                        &json!({"activation_id": act.id}))?;
                    Ok(())
                }
                "deactivated" => Ok(()),
                _ => Err(inactive_activation_error(&act)),
            }
        });
        if let Err(e) = &res {
            self.audit_rejection(
                "deactivation_rejected",
                Some(&dev.id),
                ip,
                e,
                json!({"activation_id": activation_id}),
            );
        }
        res
    }

    pub(crate) fn svc_trial(
        &self,
        dev: &Device,
        info: &ClientInfo,
        email: Option<&str>,
        ip: &str,
    ) -> Result<(SignedEntitlement, String), ApiError> {
        let res =
            (|| {
                let email = match email.map(str::trim).filter(|e| !e.is_empty()) {
                    Some(e) => {
                        Some(normalize_email(e).ok_or_else(|| err::bad_request("The email address is not valid."))?)
                    }
                    None => None,
                };
                let now = now();
                self.write_tx(|tx| {
                let used = db::count(tx, "SELECT COUNT(*) FROM trials WHERE device_id = ?1", [&dev.id])?;
                if used > 0 {
                    return Err(err::trial_used());
                }
                let customer_id = match &email {
                    Some(e) => Some(db::upsert_customer(tx, e, "", now)?),
                    None => None,
                };
                let (lic, key) = insert_license(
                    tx,
                    &self.inner.pepper,
                    "trial",
                    customer_id.as_deref(),
                    Some(now + TRIAL_DAYS * 86_400),
                    "Self-service trial",
                    now,
                )?;
                tx.execute(
                    "INSERT INTO trials (device_id, license_id, created_at) VALUES (?1, ?2, ?3)",
                    params![dev.id, lic.id, now],
                )?;
                let act = self.new_activation(tx, &lic, dev, info, ip, now)?;
                db::audit(tx, "trial_started", &dev.actor(), Some(&lic.id), Some(&dev.id), Some(ip),
                    &json!({"activation_id": act.id, "device_name": act.device_name, "with_email": email.is_some()}))?;
                Ok((self.entitlement(&lic, &act, now), key))
            })
            })();
        if let Err(e) = &res {
            self.audit_rejection("trial_rejected", Some(&dev.id), ip, e, json!({"device_name": info.device_name}));
        }
        res
    }

    pub(crate) fn svc_history(
        &self,
        dev: &Device,
        activation_id: &str,
        ip: &str,
    ) -> Result<Vec<ActivationRecord>, ApiError> {
        let res = (|| {
            let conn = self.db();
            let act =
                db::activation_for_device(&conn, activation_id, &dev.id)?.ok_or_else(err::activation_not_found)?;
            let rows = db::activations_for_license(&conn, &act.license_id)?;
            Ok(rows
                .into_iter()
                .map(|a| ActivationRecord {
                    device_name: a.device_name,
                    platform: a.platform,
                    status: a.status,
                    activated_at: a.activated_at,
                    deactivated_at: a.deactivated_at,
                    reason: a.reason,
                })
                .collect())
        })();
        if let Err(e) = &res {
            self.audit_rejection("history_rejected", Some(&dev.id), ip, e, json!({"activation_id": activation_id}));
        }
        res
    }

    // ----- administrative operations (library, CLI and dashboard) -----

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn svc_create_license(
        &self,
        license_type: &str,
        email: &str,
        customer_name: &str,
        days_valid: Option<i64>,
        notes: &str,
        actor: &str,
        ip: Option<&str>,
    ) -> anyhow::Result<(String, String)> {
        let license_type = license_type.trim().to_lowercase();
        if !LICENSE_TYPES.contains(&license_type.as_str()) {
            bail!("unknown licence type {license_type:?} (expected one of {})", LICENSE_TYPES.join(", "));
        }
        let email = normalize_email(email).ok_or_else(|| anyhow!("a valid customer email is required"))?;
        let customer_name = clean_text(customer_name, 128);
        let notes = clean_text(notes, 2000);
        let now = now();
        let expires_at = if license_type == "lifetime" {
            None
        } else {
            let days = days_valid.or_else(|| default_days(&license_type));
            days.map(|d| now + d.clamp(-36_500, 36_500) * 86_400)
        };
        self.write_tx(|tx| {
            let customer_id = db::upsert_customer(tx, &email, &customer_name, now)?;
            let (lic, key) = insert_license(tx, &self.inner.pepper, &license_type, Some(&customer_id), expires_at, &notes, now)?;
            db::audit(tx, "license_created", actor, Some(&lic.id), None, ip, &json!({
                "license_type": license_type, "customer_email": email, "expires_at": expires_at, "key_hint": lic.key_hint,
            }))?;
            Ok((lic.id, key))
        })
    }

    pub(crate) fn svc_revoke(
        &self,
        license_id: &str,
        reason: &str,
        actor: &str,
        ip: Option<&str>,
    ) -> anyhow::Result<()> {
        let reason = clean_text(reason, 500);
        let now = now();
        self.write_tx(|tx| {
            let lic = db::license_by_id(tx, license_id)?.ok_or_else(|| anyhow!("licence not found"))?;
            tx.execute(
                "UPDATE licenses SET status = 'revoked', revoked_at = ?1, revoked_reason = ?2 WHERE id = ?3",
                params![now, reason, lic.id],
            )?;
            let n = tx.execute(
                "UPDATE activations SET status = 'revoked', deactivated_at = ?1, reason = 'license_revoked' \
                 WHERE license_id = ?2 AND status = 'active'",
                params![now, lic.id],
            )?;
            db::audit(
                tx,
                "license_revoked",
                actor,
                Some(&lic.id),
                None,
                ip,
                &json!({"reason": reason, "active_devices_revoked": n}),
            )?;
            Ok(())
        })
    }

    /// Force-deactivate the active device (admin-side transfer). Returns its name.
    pub(crate) fn svc_reset_device(
        &self,
        license_id: &str,
        actor: &str,
        ip: Option<&str>,
    ) -> anyhow::Result<Option<String>> {
        let now = now();
        self.write_tx(|tx| {
            let lic = db::license_by_id(tx, license_id)?.ok_or_else(|| anyhow!("licence not found"))?;
            let Some(act) = db::active_activation(tx, &lic.id)? else { return Ok(None) };
            tx.execute(
                "UPDATE activations SET status = 'deactivated', deactivated_at = ?1, reason = 'admin_reset' WHERE id = ?2",
                params![now, act.id],
            )?;
            record_transfer(tx, &lic.id, Some(&act), None, "admin", ip, now)?;
            db::audit(tx, "admin_device_reset", actor, Some(&lic.id), Some(&act.device_id), ip,
                &json!({"activation_id": act.id, "device_name": act.device_name}))?;
            Ok(Some(act.device_name))
        })
    }

    pub(crate) fn svc_set_subscription_status(
        &self,
        license_id: &str,
        status: &str,
        actor: &str,
        ip: Option<&str>,
    ) -> anyhow::Result<()> {
        if !SUBSCRIPTION_STATUSES.contains(&status) {
            bail!("subscription status must be one of {}", SUBSCRIPTION_STATUSES.join(", "));
        }
        self.write_tx(|tx| {
            let lic = db::license_by_id(tx, license_id)?.ok_or_else(|| anyhow!("licence not found"))?;
            tx.execute("UPDATE licenses SET subscription_status = ?1 WHERE id = ?2", params![status, lic.id])?;
            db::audit(
                tx,
                "subscription_status_changed",
                actor,
                Some(&lic.id),
                None,
                ip,
                &json!({"from": lic.subscription_status, "to": status}),
            )?;
            Ok(())
        })
    }

    /// Extend expiry by `days` from max(now, current expiry); reactivates the subscription.
    pub(crate) fn svc_renew(&self, license_id: &str, days: i64, actor: &str, ip: Option<&str>) -> anyhow::Result<i64> {
        if !(1..=3660).contains(&days) {
            bail!("renewal must be between 1 and 3660 days");
        }
        let now = now();
        self.write_tx(|tx| {
            let lic = db::license_by_id(tx, license_id)?.ok_or_else(|| anyhow!("licence not found"))?;
            if lic.license_type == "lifetime" {
                bail!("lifetime licences do not expire");
            }
            let new_exp = lic.expires_at.unwrap_or(now).max(now) + days * 86_400;
            tx.execute(
                "UPDATE licenses SET expires_at = ?1, \
                 subscription_status = CASE WHEN subscription_status IS NULL THEN NULL ELSE 'active' END WHERE id = ?2",
                params![new_exp, lic.id],
            )?;
            db::audit(
                tx,
                "license_renewed",
                actor,
                Some(&lic.id),
                None,
                ip,
                &json!({"days": days, "old_expires_at": lic.expires_at, "new_expires_at": new_exp}),
            )?;
            Ok(new_exp)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn svc_add_release(
        &self,
        version: &str,
        target: &str,
        arch: &str,
        url: &str,
        signature: &str,
        notes: &str,
        actor: &str,
        ip: Option<&str>,
    ) -> anyhow::Result<()> {
        let version = version.trim().trim_start_matches('v');
        semver::Version::parse(version).map_err(|e| anyhow!("version must be semver (e.g. 1.2.3): {e}"))?;
        let ident_ok = |s: &str| {
            !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        };
        let (target, arch) = (target.trim().to_lowercase(), arch.trim().to_lowercase());
        if !ident_ok(&target) || !ident_ok(&arch) {
            bail!("target and arch must be short identifiers such as darwin / aarch64");
        }
        let url = url.trim();
        if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() > 2048 {
            bail!("url must be an http(s) URL");
        }
        let signature = signature.trim();
        if signature.is_empty() {
            bail!("the updater signature is required");
        }
        let now = now();
        self.write_tx(|tx| {
            tx.execute(
                "INSERT INTO releases (id, version, target, arch, url, signature, notes, pub_date, published) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)",
                params![uuid::Uuid::new_v4().to_string(), version, target, arch, url, signature, notes.trim(), now],
            )
            .map_err(|e| {
                if db::is_constraint_violation(&e) {
                    anyhow!("release {version} for {target}/{arch} already exists")
                } else {
                    e.into()
                }
            })?;
            db::audit(
                tx,
                "release_added",
                actor,
                None,
                None,
                ip,
                &json!({"version": version, "target": target, "arch": arch, "url": url}),
            )?;
            Ok(())
        })
    }
}

/// Insert a licence with a fresh unique key; returns the row and the plaintext key.
fn insert_license(
    tx: &Connection,
    pepper: &[u8; 32],
    license_type: &str,
    customer_id: Option<&str>,
    expires_at: Option<i64>,
    notes: &str,
    now: i64,
) -> rusqlite::Result<(LicenseRow, String)> {
    let id = uuid::Uuid::new_v4().to_string();
    let features: Vec<String> = DEFAULT_FEATURES.iter().map(|s| s.to_string()).collect();
    let subscription_status = (license_type == "subscription").then_some("active");
    // A key-hash collision (90 random bits) is practically impossible; retry a few times anyway.
    let mut attempt = 0;
    loop {
        attempt += 1;
        let key = keys::generate();
        let res = tx.execute(
            "INSERT INTO licenses (id, key_hash, key_hint, license_type, customer_id, status, subscription_status, \
             features, notes, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, 'active', ?6, ?7, ?8, ?9, ?10)",
            params![
                id,
                keys::hash_key(pepper, &key),
                keys::hint(&key),
                license_type,
                customer_id,
                subscription_status,
                serde_json::to_string(&features).unwrap_or_else(|_| "[]".into()),
                notes,
                now,
                expires_at
            ],
        );
        match res {
            Ok(_) => {
                let lic = db::license_by_id(tx, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                return Ok((lic, key));
            }
            Err(e) if attempt < 5 && db::is_constraint_violation(&e) => continue,
            Err(e) => return Err(e),
        }
    }
}
