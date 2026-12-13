use crate::{
    App,
    devices::{Action, RemoteError},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Query, Request, State, rejection::JsonRejection},
    http::{
        HeaderMap, StatusCode, Uri,
        header::{self, HeaderValue},
    },
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use subtle::ConstantTimeEq;

include!(concat!(env!("OUT_DIR"), "/assets.rs"));

#[derive(Clone)]
struct Guard {
    host: String,
    origin: String,
    auth: Arc<str>,
}

pub(super) fn router(app: Arc<App>, port: u16, token: &str) -> Router {
    let host = format!("127.0.0.1:{port}");
    let guard = Guard {
        origin: format!("http://{host}"),
        host,
        auth: format!("Bearer {token}").into(),
    };
    Router::new()
        .route("/api", post(handle))
        .route("/auth/callback", get(crate::chatgpt::callback))
        .route("/auth/received", get(crate::chatgpt::received))
        .route("/auth/declined", get(crate::chatgpt::declined))
        .route("/auth/incomplete", get(crate::chatgpt::incomplete))
        .route(
            "/api/devices",
            post(manage).layer(DefaultBodyLimit::max(8192)),
        )
        .route("/api/changes", get(changes))
        .route(
            "/api/android-update/{version}/{digest}",
            get(crate::mobile_update::download),
        )
        .route("/api/download/{id}/{version}", get(download))
        .merge(crate::backup::routes(&app))
        .fallback(get(ui))
        .layer(DefaultBodyLimit::max(36 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(guard, protect))
        .with_state(app)
}

async fn download(
    State(app): State<Arc<App>>,
    axum::extract::Path((id, version)): axum::extract::Path<(String, i64)>,
) -> Response {
    match app.download(id, version).await {
        Ok(content) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CONTENT_DISPOSITION, "attachment"),
            ],
            Body::from(content),
        )
            .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn protect(State(guard): State<Guard>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let origin = headers.get(header::ORIGIN);
    if host != Some(&guard.host) || origin.is_some_and(|h| h != guard.origin.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if req.uri().path().starts_with("/api") {
        let raw = headers
            .get(header::AUTHORIZATION)
            .map(HeaderValue::as_bytes)
            .unwrap_or_default();
        if !bool::from(guard.auth.as_bytes().ct_eq(raw)) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }
    let mut response = next.run(req).await;
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static(
        "default-src 'self'; object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; img-src 'self' data: blob:; font-src 'self' blob: data:; style-src 'self' 'unsafe-inline'; worker-src 'self' blob:; connect-src 'self'"));
    response
}

async fn ui(uri: Uri) -> Response {
    let path = uri.path().strip_prefix('/').unwrap_or_default();
    let name = if path.is_empty() { "index.html" } else { path };
    let Some(content) = asset(name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let kind = if name.ends_with(".mjs") {
        "text/javascript"
    } else {
        mime.as_ref()
    };
    ([(header::CONTENT_TYPE, kind)], Body::from(content)).into_response()
}

#[derive(Deserialize)]
struct Watch {
    after: i64,
}

async fn changes(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(input): Query<Watch>,
) -> Response {
    result(app.changes(&headers, input.after).await)
}

async fn manage(State(app): State<Arc<App>>, Json(action): Json<Action>) -> Response {
    result(app.devices(action).await)
}
async fn handle(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    payload: Result<Json<serde_json::Value>, JsonRejection>,
) -> Response {
    let Json(command) = match payload {
        Ok(cmd) => cmd,
        Err(err) => {
            return (
                err.status(),
                Json(json!({"error":"请求无法读取，请检查内容或减少附件数量。"})),
            )
                .into_response();
        }
    };
    match command["op"].as_str() {
        Some("chatgpt_login" | "chatgpt_status" | "chatgpt_cancel") => {
            result(app.browser_action(&headers, command).await)
        }
        Some("chatgpt")
            if !matches!(
                command["input"]["action"].as_str(),
                Some("logout" | "models" | "check")
            ) =>
        {
            StatusCode::FORBIDDEN.into_response()
        }
        _ => result(app.client_action(&headers, command).await),
    }
}
pub(crate) fn result(response: anyhow::Result<serde_json::Value>) -> Response {
    match response {
        Ok(value) => Json(value).into_response(),
        Err(err) => {
            let friendly = if let Some(e) = err.downcast_ref::<agent_domain::Invalid>() {
                e.to_string()
            } else if let Some(e) = err.downcast_ref::<RemoteError>() {
                e.to_string()
            } else if let Some(e) = err.downcast_ref::<agent_providers::Fault>() {
                e.to_string()
            } else {
                "无法完成操作，请检查存储空间后重试。".into()
            };
            (
                if crate::devices::access_lost(&err) {
                    StatusCode::FORBIDDEN
                } else {
                    StatusCode::UNPROCESSABLE_ENTITY
                },
                Json(json!({"error":friendly,"revoked":crate::devices::pairing_revoked(&err)})),
            )
                .into_response()
        }
    }
}
