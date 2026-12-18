//! V3 alert messages. This adapter sees no room, conversation or device identity.
//! Keep the endpoint constant even when a service-account file contains URLs.
use super::{Alert, Outcome};
use anyhow::{Context, Result, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use ring::{
    rand::SystemRandom,
    signature::{RSA_PSS_SHA256, RsaKeyPair},
};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const AUD: &str = "https://oauth-login.cloud.huawei.com/oauth2/v3/token";
pub(super) struct Huawei {
    project: String,
    key_id: String,
    issuer: String,
    key: RsaKeyPair,
    http: reqwest::Client,
}

impl Huawei {
    pub(super) fn load(path: &Path) -> Result<Self> {
        let file = std::fs::symlink_metadata(path)?;
        ensure!(file.is_file(), "expected service account file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                file.permissions().mode() & 0o077 == 0,
                "private file required"
            );
        }
        let raw = Zeroizing::new(std::fs::read(path)?);
        let mut doc: Value = serde_json::from_slice(&raw)?;
        let Value::String(pem) = doc["private_key"].take() else {
            anyhow::bail!("missing service key")
        };
        let pem = Zeroizing::new(pem);
        let body = pem
            .trim()
            .strip_prefix("-----BEGIN PRIVATE KEY-----")
            .and_then(|s| s.strip_suffix("-----END PRIVATE KEY-----"))
            .context("key format")?;
        let body = Zeroizing::new(body.split_whitespace().collect::<String>());
        let der = Zeroizing::new(STANDARD.decode(body.as_bytes())?);
        let key = RsaKeyPair::from_pkcs8(&der).map_err(|_| anyhow::anyhow!("key not supported"))?;
        let required = |field: &str| -> Result<String> {
            Ok(doc[field]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("missing account field")?
                .to_owned())
        };
        let project = required("project_id")?;
        ensure!(
            project.bytes().all(|b| b.is_ascii_digit()),
            "invalid project"
        );
        let http = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .build()?;
        Ok(Self {
            project,
            key_id: required("key_id")?,
            issuer: required("sub_account")?,
            key,
            http,
        })
    }

    fn bearer(&self) -> Result<String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let encode = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let header = encode(json!({"typ":"JWT","alg":"PS256","kid":self.key_id}));
        let claims = encode(json!({"iss":self.issuer,"aud":AUD,"iat":now,"exp":now+3600}));
        let input = format!("{header}.{claims}");
        let mut bytes = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PSS_SHA256,
                &SystemRandom::new(),
                input.as_bytes(),
                &mut bytes,
            )
            .map_err(|_| anyhow::anyhow!("could not sign"))?;
        Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(bytes)))
    }

    pub(super) async fn deliver(&self, alert: &Alert) -> Outcome {
        let Ok(bearer) = self.bearer() else {
            return Outcome::Rejected(0);
        };
        let endpoint = format!(
            "https://push-api.cloud.huawei.com/v3/{}/messages:send",
            self.project
        );
        let response = self
            .http
            .post(endpoint)
            .bearer_auth(bearer)
            .header("push-type", "0")
            .json(&payload(alert))
            .send()
            .await;
        let Ok(response) = response else {
            return Outcome::Retry;
        };
        let status = response.status();
        if status.is_server_error() || status.as_u16() == 429 {
            return Outcome::Retry;
        }
        let body = response.json::<Value>().await.unwrap_or_default();
        classify(status.as_u16(), &body)
    }
}

fn classify(http: u16, body: &Value) -> Outcome {
    let code = body["code"]
        .as_str()
        .and_then(|c| c.parse::<u32>().ok())
        .or_else(|| body["code"].as_u64().and_then(|n| u32::try_from(n).ok()))
        .unwrap_or(0);
    match code {
        80000000 if (200..300).contains(&http) => Outcome::Accepted,
        80300007 => Outcome::InvalidDevice,
        _ => Outcome::Rejected(if code == 0 { http as u32 } else { code }),
    }
}

// The category is the default for test apps without self-classification rights.
// No attempt to request priority or override the user's system notification settings.
fn payload(alert: &Alert) -> Value {
    json!({
        "pushOptions":{"testMessage":true, "collapseKey":1},
        "target":{"token":[alert.token.as_str()]},
        "payload":{"notification":{
            "category":"MARKETING","title":"个人助手","body":alert.label,
            "notifyId":302,"appMessageId":alert.ticket,"foregroundShow":false,
            "clickAction":{"actionType":0,"data":{"paTicket":alert.ticket}}
        }}
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_an_opaque_receipt_enters_the_handoff_and_vendor_success_is_explicit() {
        let alert = Alert {
            token: Zeroizing::new("test-device".into()),
            ticket: "a".repeat(32),
            label: "回复已完成",
        };
        let p = payload(&alert);
        assert_eq!(
            p["payload"]["notification"]["clickAction"]["data"],
            json!({"paTicket":"a".repeat(32)})
        );
        assert_eq!(p["target"], json!({"token":["test-device"]}));
        assert_eq!(p["pushOptions"]["testMessage"], true);
        assert_eq!(p["payload"]["notification"]["appMessageId"], alert.ticket);
        assert_eq!(p["payload"]["notification"]["foregroundShow"], false);
        assert_eq!(
            classify(200, &json!({"code":"80000000"})),
            Outcome::Accepted
        );
        assert_eq!(
            classify(200, &json!({"code":80300007})),
            Outcome::InvalidDevice
        );
        assert_eq!(
            classify(200, &json!({"code":80100000})),
            Outcome::Rejected(80100000)
        );
        assert_ne!(classify(401, &json!({"code":80000000})), Outcome::Accepted);
        assert_ne!(classify(200, &json!({})), Outcome::Accepted);
    }
}
