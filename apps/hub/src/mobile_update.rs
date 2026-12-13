//! Only an immutable, optional build artifact can be downloaded. There is no
//! filename, URL, executable command or installation request in the protocol.
use crate::App;
use agent_protocol::VERSION;
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};

static PACKAGE: Option<&[u8]> = include!(concat!(env!("OUT_DIR"), "/package.rs"));
static ITEM: OnceLock<Offer> = OnceLock::new();

#[derive(Serialize)]
pub(crate) struct Offer {
    version: &'static str,
    size: usize,
    digest: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    version: String,
    pub digest: String,
}

pub(crate) fn offer() -> Option<&'static Offer> {
    let data = PACKAGE?;
    Some(ITEM.get_or_init(|| Offer {
        version: VERSION,
        size: data.len(),
        digest: agent_domain::digest(data),
    }))
}

fn valid(request: &Request) -> bool {
    let fields: Vec<_> = request.version.split('.').collect();
    fields.len() == 3
        && fields
            .iter()
            .all(|n| n.parse::<u32>().is_ok_and(|v| v.to_string() == *n))
        && request.digest.len() == 64
        && request
            .digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

const HEADERS: [(header::HeaderName, &str); 3] = [
    (
        header::CONTENT_TYPE,
        "application/vnd.android.package-archive",
    ),
    (header::CONTENT_DISPOSITION, "attachment"),
    (header::CACHE_CONTROL, "no-store"),
];

pub(crate) async fn supply(Json(request): Json<Request>) -> Response {
    if let Some(data) = PACKAGE
        && let Some(info) = offer()
        && info.version == request.version
        && info.digest == request.digest
    {
        (HEADERS, data).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

pub(crate) async fn download(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((version, digest)): Path<(String, String)>,
) -> Response {
    let item = Request { version, digest };
    if !valid(&item) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    // Only a direct action from the Android client can select a public
    // release. Never switch download sources when a paired host goes away.
    #[cfg(target_os = "android")]
    if headers.get("x-workspace").is_some_and(|id| id == "github") {
        return match crate::releases::download(&item.version).await {
            Ok(data) if agent_domain::digest(&data) == item.digest => {
                (HEADERS, data).into_response()
            }
            _ => StatusCode::BAD_GATEWAY.into_response(),
        };
    }
    match app.android_update(&headers, &item).await {
        Ok(data) => (HEADERS, data).into_response(),
        Err(_) => StatusCode::BAD_GATEWAY.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_and_digest_only() {
        let good = "af".repeat(32);
        let mut req = Request {
            version: "0.12.1".into(),
            digest: good.clone(),
        };
        assert!(valid(&req));
        for v in [
            "v0.1.0",
            "0.0",
            "01.2.3",
            "1.2.3-beta",
            "../0.11.0",
            "0.1.-2",
            "1.2.3/other",
            "1.2.3?path",
            "https://localhost",
        ] {
            req.version = v.into();
            assert!(!valid(&req));
        }
        req.version = "1.0.0".into();
        for d in [
            good.to_uppercase(),
            "f".repeat(63),
            "z".repeat(64),
            "f".repeat(65),
        ] {
            req.digest = d;
            assert!(!valid(&req));
        }
    }

    #[tokio::test]
    async fn only_current_artifact_can_be_read() {
        let mut req = Request {
            version: VERSION.into(),
            digest: "e".repeat(64),
        };
        assert_eq!(supply(Json(req)).await.status(), StatusCode::NOT_FOUND);
        if let Some(item) = offer() {
            req = Request {
                version: VERSION.into(),
                digest: item.digest.clone(),
            };
            assert_eq!(supply(Json(req)).await.status(), StatusCode::OK);
            assert_eq!(item.size, PACKAGE.unwrap().len())
        }
    }
}
