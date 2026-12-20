//! A release is valid for one staged operation on the paired TLS connection.
//! The worker chooses a fresh challenge after reading all bytes. Neither a
//! previous release nor a bare nonce can authorize a second invocation.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) const PROTOCOL: u64 = 2;
pub(super) const SECONDS: u64 = 60;

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub(super) fn identity(device: &str, stamp: &str, hello: &Value) -> Value {
    json!({"device":device,"stamp":stamp,"protocol":PROTOCOL,"arch":hello["arch"],
        "version":hello["version"],"python":hello["python"]})
}

pub(super) fn token(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("invalid token")
}

pub(super) fn check_offer(offer: &Value, identity: &Value) -> Result<()> {
    token(&offer["nonce"])?;
    ensure!(offer["identity"] == *identity, "wrong executor");
    let run = offer["job"].as_i64().context("job")?;
    let turn = offer["turn"].as_i64().context("turn")?;
    let valid = match offer["operation"].as_str() {
        Some("python") => run > 0 && offer.get("instrument").is_none(),
        Some("experiment") => run < 0 && offer.get("instrument").is_none(),
        Some("engineering") => run < 0 && offer["instrument"].is_object(),
        _ => false,
    };
    ensure!(turn > 0 && valid, "wrong operation");
    Ok(())
}

// Inputs have fixed-width IDs and binary SHA-256 digests. Binding the exact
// sequence keeps the wire record constant-sized even for a large catalog.
#[derive(Default)]
pub(super) struct Contents(Sha256);

impl Contents {
    pub(super) fn new(program: [u8; 32]) -> Self {
        let mut contents = Self::default();
        contents.0.update(program);
        contents
    }
    pub(super) fn input(&mut self, asset: i64, digest: [u8; 32]) {
        self.0.update(asset.to_be_bytes());
        self.0.update(digest);
    }
    pub(super) fn finish(self) -> String {
        hex(&self.0.finalize())
    }
}

pub(super) fn prepared(offer: &Value, contents: &str) -> Value {
    json!({"prepared":offer["nonce"],"identity":offer["identity"],"contents":contents,
        "challenge":uuid::Uuid::new_v4().simple().to_string(),"expires":now()+SECONDS as i64})
}

pub(super) fn release(offer: &Value, prepared: &Value, contents: &str) -> Result<Value> {
    token(&prepared["challenge"])?;
    ensure!(
        prepared["prepared"] == offer["nonce"]
            && prepared["identity"] == offer["identity"]
            && prepared["contents"] == contents
            && prepared["expires"].is_i64(),
        "different staged operation"
    );
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&(offer, prepared))?);
    Ok(json!({"run":offer["nonce"],"permit":hex(&hash.finalize()),
        "expires":prepared["expires"]}))
}

// Each end checks its own elapsed time. Wall-clock expiry is issued and
// checked by the worker so clock skew between hosts cannot renew a permit.
pub(super) fn timely(start: Instant) -> bool {
    start.elapsed() < Duration::from_secs(SECONDS)
}

pub(super) fn verify(start: Instant, expected: &Value, received: &Value) -> Result<()> {
    ensure!(
        expected == received
            && timely(start)
            && received["expires"].as_i64().is_some_and(|t| t > now()),
        "invalid or expired release"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_binds_worker_operation_program_inputs_and_fresh_challenge() -> Result<()> {
        let id = identity(
            "desk",
            &"b".repeat(32),
            &json!({"version":"1","arch":"x86_64","python":"3.12.2"}),
        );
        let offer = json!({"nonce":"a".repeat(32),"identity":id,"operation":"python",
            "turn":12,"job":15});
        check_offer(&offer, &id)?;
        let input = |program: u8, asset: i64, data: u8| {
            let mut c = Contents::new([program; 32]);
            c.input(asset, [data; 32]);
            c.finish()
        };
        let contents = input(1, 2, 3);
        let stage = prepared(&offer, &contents);
        let allowed = release(&offer, &stage, &contents)?;
        verify(Instant::now(), &allowed, &allowed)?;
        for changed in [input(4, 2, 3), input(1, 4, 3), input(1, 2, 4)] {
            assert!(release(&offer, &stage, &changed).is_err());
        }
        let next = release(&offer, &prepared(&offer, &contents), &contents)?;
        assert!(verify(Instant::now(), &next, &allowed).is_err());
        let mut changed = offer.clone();
        changed["operation"] = json!("engineering");
        assert!(check_offer(&changed, &id).is_err());
        assert!(
            verify(
                Instant::now(),
                &release(&changed, &stage, &contents)?,
                &allowed
            )
            .is_err()
        );
        for key in ["device", "stamp", "version", "python", "arch"] {
            let mut forged = offer.clone();
            forged["identity"][key] = json!("other");
            assert!(check_offer(&forged, &id).is_err());
            assert!(release(&forged, &stage, &contents).is_err());
        }
        let mut expired = allowed.clone();
        expired["expires"] = json!(now() - 1);
        assert!(verify(Instant::now(), &expired, &expired).is_err());
        assert!(
            verify(
                Instant::now() - Duration::from_secs(SECONDS),
                &allowed,
                &allowed
            )
            .is_err()
        );
        Ok(())
    }
}
