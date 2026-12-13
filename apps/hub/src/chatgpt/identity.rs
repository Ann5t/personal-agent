//! Validate an OpenID Connect identity against the issuer's pinned JWKS. Only
//! the ID token is a JWT here. The access and refresh tokens are opaque.
use super::{AUTH, now};
use agent_domain::Invalid;
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::Deserialize;
use serde_json::Value;

pub(super) const INVALID: Invalid = Invalid("ChatGPT 登录验证失败。请核对本机时间后重新登录。");

#[derive(Deserialize)]
pub(super) struct Claims {
    pub sub: String,
    iss: String,
    aud: Value,
    exp: i64,
    iat: i64,
    nbf: Option<i64>,
    azp: Option<String>,
    nonce: Option<String>,
    pub email: Option<String>,
}

fn decode(s: &str) -> Result<Vec<u8>> {
    B64.decode(s).map_err(|_| INVALID.into())
}

pub(super) fn validate(
    jwt: &str,
    keys: &Value,
    client: &str,
    nonce: Option<&str>,
) -> Result<Claims> {
    ensure!(jwt.len() <= 32768, INVALID);
    let (signed, sig) = jwt.rsplit_once('.').ok_or(INVALID)?;
    let (header, body) = signed.split_once('.').ok_or(INVALID)?;
    let header: Value = serde_json::from_slice(&decode(header)?).map_err(|_| INVALID)?;
    let kid = header["kid"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(INVALID)?;
    ensure!(
        header["alg"] == "RS256" && header.get("crit").is_none(),
        INVALID
    );
    let key = keys["keys"]
        .as_array()
        .and_then(|ks| {
            ks.iter().find(|item| {
                item["kid"] == kid
                    && item["kty"] == "RSA"
                    && (item["use"].is_null() || item["use"] == "sig")
                    && (item["alg"].is_null() || item["alg"] == "RS256")
            })
        })
        .ok_or(INVALID)?;
    let rsa = RsaPublicKeyComponents {
        n: decode(key["n"].as_str().ok_or(INVALID)?)?,
        e: decode(key["e"].as_str().ok_or(INVALID)?)?,
    };
    rsa.verify(
        &RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &decode(sig)?,
    )
    .map_err(|_| INVALID)?;
    let claims: Claims = serde_json::from_slice(&decode(body)?).map_err(|_| INVALID)?;
    let audience = claims.aud == client
        || claims.aud.as_array().is_some_and(|v| {
            v.iter().any(|i| i == client) && (v.len() == 1 || claims.azp.as_deref() == Some(client))
        });
    let current = now();
    ensure!(
        claims.iss == AUTH
            && audience
            && claims.azp.as_deref().is_none_or(|v| v == client)
            && claims.exp > current
            && claims.iat <= current + 90
            && claims.iat < claims.exp
            && claims.nbf.is_none_or(|time| time <= current + 90)
            && !claims.sub.trim().is_empty()
            && claims.sub.len() <= 512
            && nonce.is_none_or(|expected| claims.nonce.as_deref() == Some(expected)),
        INVALID
    );
    Ok(claims)
}
