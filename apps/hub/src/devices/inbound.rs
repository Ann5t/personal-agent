//! Routes reachable through the dedicated HTTPS listener. No local UI assets,
//! installation management, drafts, or local credentials are served here.
use super::{App, Device, Grant, MAX_PEERS, PROTOCOL, Peer, Pending, hash};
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
        .route(
            "/v1/members",
            post(members).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/v1/command", post(command))
        .route("/v1/backup", post(backup).layer(DefaultBodyLimit::max(512)))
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
    let grant = ticket.grant;
    let id = ticket.id.clone();
    let issuer = ticket.issuer.clone();
    let manager = grant == Grant::Manage;
    let preapproved = grant != Grant::Review;
    links.invite = None;
    links.pending = Some(Pending {
        ticket: id,
        issuer,
        preapproved,
        peer: Peer {
            manager,
            backup: manager,
            device: input.device,
            digest: input.digest,
            since: now_ms(),
        },
        end,
    });
    Ok(Json(
        json!({"owner":profile,"manager":manager,"preapproved":preapproved,"seconds":end.saturating_duration_since(Instant::now()).as_secs().max(1)}),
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
    if key.len() == 43
        && links
            .pending
            .as_ref()
            .is_some_and(|p| bool::from(p.peer.digest.ct_eq(&hash(key))))
    {
        // Do not register an orphan if the first request never reached its
        // client. Only the holder of the newly generated device key can finish.
        if links.pending.as_ref().is_some_and(|p| p.preapproved) {
            links
                .accept_pending(&app.db)
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            return Ok(Json(true));
        }
        return Ok(Json(false));
    }
    Err(GONE)
}
async fn leave(State(owner): State<Owner>, headers: HeaderMap) -> Result<Json<bool>, StatusCode> {
    let app = owner.upgrade().ok_or(GONE)?;
    let mut links = app.links.lock().await;
    let key = key(&headers);
    if key.len() == 43
        && links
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
            | MuteTopic { .. }
            | InboxSignal
            | CheckInbox
            | NoticePdf { .. }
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
            | Trash { .. }
            | DeleteFile { .. }
            | RecoverFile { .. }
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

// A linked manager can grant regular membership. The ability to make
// another manager, re-bind the listener or use a local API never travels.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Members {
    List {},
    Issue {},
    Cancel { id: String },
    Remove { id: String },
}

async fn members(
    State(owner): State<Owner>,
    headers: HeaderMap,
    Json(input): Json<Members>,
) -> Response {
    let Some(app) = owner.upgrade() else {
        return DENIED.into_response();
    };
    let mut links = app.links.lock().await;
    links.expire();
    let Some(caller) = links.authenticate(key(&headers)) else {
        return DENIED.into_response();
    };
    if !links.manager(&caller) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match input {
        Members::List {} => {
            let state = links.snapshot();
            let peers: Vec<_> = state["host"]["peers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["manager"] == false)
                .collect();
            Json(json!({"peers":peers,"code_id":links.code_id()})).into_response()
        }
        Members::Issue {} => server::result(links.issue(Grant::Join, Some(caller))),
        Members::Cancel { id } => {
            let issuer = links
                .invite
                .as_ref()
                .and_then(|ticket| ticket.issuer.as_ref())
                .or_else(|| links.pending.as_ref().and_then(|p| p.issuer.as_ref()));
            if issuer == Some(&caller) && links.code_id() == Some(&id) {
                links.cancel_invite();
            }
            Json(true).into_response()
        }
        Members::Remove { id } => {
            if !links
                .config
                .host
                .as_ref()
                .is_some_and(|h| h.peers.iter().any(|p| p.device.id == id && !p.manager))
            {
                return StatusCode::FORBIDDEN.into_response();
            }
            server::result(links.remove(&app, &id).map(|_| json!(true)))
        }
    }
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
// Encrypted export only. No upload, restore, file name, ticket, model key or
// pairing record can be requested through this route.
async fn backup(
    State(owner): State<Owner>,
    headers: HeaderMap,
    input: axum::body::Bytes,
) -> Response {
    let Some(app) = owner.upgrade() else {
        return DENIED.into_response();
    };
    let authorized = |links: &mut super::Links| {
        links
            .authenticate(key(&headers))
            .is_some_and(|id| links.permits_backup(&id))
    };
    if !authorized(&mut *app.links.lock().await) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let file = crate::backup::for_manager(&app, input).await;
    if !authorized(&mut *app.links.lock().await) {
        return DENIED.into_response();
    }
    match file {
        Ok(file) => (
            [
                (axum::http::header::CONTENT_TYPE, "application/octet-stream"),
                (axum::http::header::CACHE_CONTROL, "no-store"),
            ],
            file,
        )
            .into_response(),
        Err(e) => server::result(Err(e)),
    }
}
async fn command(
    State(owner): State<Owner>,
    headers: HeaderMap,
    Json(cmd): Json<Command>,
) -> Response {
    let Some(app) = owner.upgrade() else {
        return DENIED.into_response();
    };
    // Authorization is checked again after any potentially slow upload.
    let (actor, manager) = {
        let mut links = app.links.lock().await;
        let Some(id) = links.authenticate(key(&headers)) else {
            return DENIED.into_response();
        };
        let manager = links.manager(&id);
        (id, manager)
    };
    if !allowed(&cmd)
        && !(manager && (service_setting(&cmd) || matches!(cmd, Command::PurgeFile { .. })))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let overview = matches!(cmd, Command::Overview);
    let mut output = match cmd {
        Command::SetInbox { policy, generation } if !manager => app
            .db
            .configure_inbox(&policy, generation, false)
            .map(|()| serde_json::Value::Null),
        Command::Chatgpt { input } => app.plan_action(Some(actor), input).await,
        Command::Preview { input } => app.preview(Some(key(&headers)), input).await,
        other => app.execute(other).await,
    };
    let mut links = app.links.lock().await;
    let Some(current) = links.authenticate(key(&headers)) else {
        return DENIED.into_response();
    };
    if overview && let Ok(value) = &mut output {
        value["remote_backup"] = json!(links.permits_backup(&current));
    }
    drop(links);
    server::result(output)
}
fn service_setting(cmd: &Command) -> bool {
    use Command::*;
    matches!(
        cmd,
        Chatgpt { .. }
            | Configure { .. }
            | Discover { .. }
            | RemoveService { .. }
            | Defaults { .. }
    )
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
