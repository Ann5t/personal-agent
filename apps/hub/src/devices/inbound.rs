//! Routes reachable through the dedicated HTTPS listener. No local UI assets,
//! installation management, drafts, invitations, or key configuration here.
use super::{App, Device, MAX_PEERS, PROTOCOL, Peer, Pending, hash};
use crate::{commands::Command, server};
use agent_protocol::now_ms;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

type Owner = Weak<App>;
const DENIED: StatusCode = StatusCode::UNAUTHORIZED;
const GONE: StatusCode = StatusCode::GONE;

pub(super) fn router(app: &Arc<App>) -> Router {
    let handle = Arc::downgrade(app);
    let trusted = Router::new()
        .route("/v1/command", post(command))
        .route(
            "/v1/android-update",
            post(crate::mobile_update::supply).layer(DefaultBodyLimit::max(512)),
        )
        .route("/v1/changes", post(changes))
        .route(
            "/v1/work",
            post(work).layer(DefaultBodyLimit::max(512 * 1024)),
        )
        .layer(DefaultBodyLimit::max(36 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            handle.clone(),
            trusted_device,
        ));
    Router::new()
        .route("/v1/request", post(request))
        .route("/v1/approval", post(approval))
        .route("/v1/leave", post(leave))
        .layer(DefaultBodyLimit::max(4096))
        .merge(trusted)
        .with_state(handle)
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Application {
    pub version: u32,
    pub ticket: String,
    pub device: Device,
    pub digest: [u8; 32],
}

async fn request(
    State(owner): State<Owner>,
    Json(input): Json<Application>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    if input.version != PROTOCOL {
        return Err(StatusCode::CONFLICT);
    }
    let app = owner.upgrade().ok_or(GONE)?;
    let mut links = app.links.lock().await;
    links.expire();
    let host = links
        .config
        .host
        .as_ref()
        .filter(|_| links.server.is_some())
        .ok_or(GONE)?;
    if !input.device.valid()
        || host.peers.len() >= MAX_PEERS
        || host.peers.iter().any(|p| p.device.id == input.device.id)
        || host.device.id == input.device.id
        || links.pending.is_some()
    {
        return Err(GONE);
    }
    let profile = host.device.clone();
    let ticket = links.invite.as_ref().ok_or(GONE)?;
    if !bool::from(ticket.digest.ct_eq(&hash(&input.ticket))) {
        return Err(GONE);
    }
    let end = ticket.end;
    links.invite = None;
    links.pending = Some(Pending {
        peer: Peer {
            device: input.device,
            digest: input.digest,
            since: now_ms(),
        },
        end,
    });
    Ok(Json(
        json!({"owner":profile,"seconds":end.saturating_duration_since(Instant::now()).as_secs().max(1)}),
    ))
}
fn key(headers: &HeaderMap) -> &str {
    headers
        .get("authorization")
        .and_then(|s| s.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .unwrap_or_default()
}
async fn approval(
    State(owner): State<Owner>,
    headers: HeaderMap,
) -> Result<Json<bool>, StatusCode> {
    let app = owner.upgrade().ok_or(GONE)?;
    let mut links = app.links.lock().await;
    links.expire();
    let key = key(&headers);
    if links.authenticate(key).is_some() {
        return Ok(Json(true));
    }
    if links
        .pending
        .as_ref()
        .is_some_and(|p| bool::from(p.peer.digest.ct_eq(&hash(key))))
    {
        return Ok(Json(false));
    }
    Err(GONE)
}
async fn leave(State(owner): State<Owner>, headers: HeaderMap) -> Result<Json<bool>, StatusCode> {
    let app = owner.upgrade().ok_or(GONE)?;
    let mut links = app.links.lock().await;
    let key = key(&headers);
    if links
        .pending
        .as_ref()
        .is_some_and(|p| bool::from(p.peer.digest.ct_eq(&hash(key))))
    {
        links.pending = None;
        return Ok(Json(true));
    }
    let id = links.authenticate(key).ok_or(DENIED)?;
    links
        .remove(&app, &id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(true))
}
async fn trusted_device(State(owner): State<Owner>, req: Request, next: Next) -> Response {
    let Some(app) = owner.upgrade() else {
        return DENIED.into_response();
    };
    if req.headers().contains_key("origin")
        || app
            .links
            .lock()
            .await
            .authenticate(key(req.headers()))
            .is_none()
    {
        return DENIED.into_response();
    }
    next.run(req).await
}
pub(super) fn allowed(cmd: &Command) -> bool {
    use Command::*;
    matches!(
        cmd,
        Overview
            | Preview { .. }
            | Goal { .. }
            | AdjustGoal { .. }
            | Inbox { .. }
            | SetInbox { .. }
            | AllowInbox { .. }
            | Notice { .. }
            | ResumeTopic { .. }
            | InboxSignal
            | CheckInbox
            | Targets
            | ProposeRun { .. }
            | Decide { .. }
            | PreviewResult { .. }
            | KeepResult { .. }
            | Create { .. }
            | Edit { .. }
            | Thread { .. }
            | Search { .. }
            | Files { .. }
            | Content { .. }
            | Thumbnail { .. }
            | Upload { .. }
            | WriteNote { .. }
            | Share { .. }
            | Versions { .. }
            | Revise { .. }
            | Restore { .. }
            | IndexPdf { .. }
            | Cursor { .. }
            | SaveCursor { .. }
            | RetrySearch { .. }
            | Send { .. }
            | Stop { .. }
            | Mark { .. }
    )
}
async fn work(
    State(owner): State<Owner>,
    headers: HeaderMap,
    Json(input): Json<super::jobs::Work>,
) -> Response {
    let Some(app) = owner.upgrade() else {
        return DENIED.into_response();
    };
    let secret = key(&headers);
    let accepts_data = headers
        .get("x-pa-run-input")
        .and_then(|value| value.to_str().ok())
        == Some("1");
    server::result(app.worker_message(Some(secret), &input, accepts_data).await)
}
async fn command(
    State(owner): State<Owner>,
    headers: HeaderMap,
    Json(cmd): Json<Command>,
) -> Response {
    let Some(app) = owner.upgrade() else {
        return DENIED.into_response();
    };
    if !allowed(&cmd) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Authorization is checked again after any potentially slow upload.
    if app.links.lock().await.authenticate(key(&headers)).is_none() {
        return DENIED.into_response();
    }
    let output = match cmd {
        Command::Preview { input } => app.preview(Some(key(&headers)), input).await,
        other => app.execute(other).await,
    };
    if app.links.lock().await.authenticate(key(&headers)).is_none() {
        return DENIED.into_response();
    }
    server::result(output)
}
#[derive(Deserialize)]
struct After {
    after: i64,
}
async fn changes(
    State(owner): State<Owner>,
    headers: HeaderMap,
    Json(after): Json<After>,
) -> Response {
    let Some(app) = owner.upgrade() else {
        return DENIED.into_response();
    };
    let mut rx = app.clock.subscribe();
    if *rx.borrow_and_update() == after.after {
        let _ = tokio::time::timeout(Duration::from_secs(11), rx.changed()).await;
    }
    if app.links.lock().await.authenticate(key(&headers)).is_none() {
        return DENIED.into_response();
    }
    Json(json!({"revision":*rx.borrow()})).into_response()
}
