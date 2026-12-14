//! Routes reachable through the dedicated HTTPS listener. No local UI assets,
//! installation management, drafts, or local credentials are served here.
use super::{Admission, App, Device, MAX_PEERS, PROTOCOL, Peer, Pending, hash};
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
            "/v1/presence",
            post(presence).layer(DefaultBodyLimit::max(512)),
        )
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
            post(work).layer(DefaultBodyLimit::max(12 * 1024 * 1024)),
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
    let preapproved = ticket.admission == Admission::Direct;
    let id = ticket.id.clone();
    let issuer = ticket.issuer.clone();
    links.invite = None;
    links.pending = Some(Pending {
        ticket: id,
        issuer,
        preapproved,
        peer: Peer {
            device: input.device,
            roles: Default::default(),
            digest: input.digest,
            since: now_ms(),
        },
        end,
    });
    Ok(Json(
        json!({"owner":profile,"preapproved":preapproved,"seconds":end.saturating_duration_since(Instant::now()).as_secs().max(1)}),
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
            | Chatgpt { .. }
            | Configure { .. }
            | Discover { .. }
            | RemoveService { .. }
            | Defaults { .. }
            | Preview { .. }
            | Window { .. }
            | Goal { .. }
            | AdjustGoal { .. }
            | Inbox { .. }
            | Reminders
            | Reminder { .. }
            | SetInbox { .. }
            | Skills { .. }
            | Skill { .. }
            | ParseSkill { .. }
            | SaveSkill { .. }
            | RemoveSkill { .. }
            | Memories { .. }
            | Remember { .. }
            | PauseMemory { .. }
            | AllowInbox { .. }
            | Notice { .. }
            | ResumeTopic { .. }
            | MuteTopic { .. }
            | InboxSignal
            | PublicDns { .. }
            | RetryNotice { .. }
            | CheckInbox
            | NoticeFile { .. }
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
            | PurgeFile { .. }
            | Content { .. }
            | Stage { local: false, .. }
            | ReadPart { .. }
            | Inspect { .. }
            | FileInfo { .. }
            | Thumbnail { .. }
            | Upload { .. }
            | WriteNote { .. }
            | AcceptChange { .. }
            | SaveCopy { .. }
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

// Membership is shared. The listener, the local installation and each device's
// execution settings are deliberately outside this interface.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Members {
    List {},
    Rename { id: String, name: String },
    Issue {},
    Cancel { id: String },
    Remove { id: String },
}

async fn presence(
    State(owner): State<Owner>,
    headers: HeaderMap,
    Json(input): Json<super::directory::Presence>,
) -> Response {
    let Some(app) = owner.upgrade() else {
        return DENIED.into_response();
    };
    let mut links = app.links.lock().await;
    let Some(caller) = links.authenticate(key(&headers)) else {
        return DENIED.into_response();
    };
    server::result(links.record_presence(&app.db, &caller, input))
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
    let own_name = matches!(&input,Members::Rename{id,..} if *id==caller);
    if !matches!(input, Members::List {}) && !own_name && !links.config.client_access.devices {
        return server::result(Err(agent_domain::Invalid(
            "主设备未允许已连接设备管理其他设备。请在主设备上开启“管理设备”。",
        )
        .into()));
    }
    match input {
        Members::List {} => server::result(links.directory(&caller)),
        Members::Rename { id, name } => server::result(
            links
                .rename(&app, &id, &name)
                .and_then(|_| links.directory(&caller)),
        ),
        Members::Issue {} => server::result(links.issue(Admission::Direct, Some(caller))),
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
            if id == caller || !links.has_peer(&id) {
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
    server::result(app.worker_message(Some(secret), &input).await)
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
    let actor = {
        let mut links = app.links.lock().await;
        let Some(id) = links.authenticate(key(&headers)) else {
            return DENIED.into_response();
        };
        if !links.config.client_access.backup {
            return StatusCode::FORBIDDEN.into_response();
        }
        id
    };
    let file = crate::backup::for_peer(&app, input).await;
    let mut links = app.links.lock().await;
    if links.authenticate(key(&headers)) != Some(actor) {
        return DENIED.into_response();
    }
    if !links.config.client_access.backup {
        return StatusCode::FORBIDDEN.into_response();
    }
    match file {
        Ok(file) => crate::backup::file_response(file),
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
    let Some(actor) = app.links.lock().await.authenticate(key(&headers)) else {
        return DENIED.into_response();
    };
    if !allowed(&cmd) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let overview = matches!(cmd, Command::Overview);
    let mut output = match cmd {
        Command::Chatgpt { input } => app.plan_action(Some(actor.clone()), input).await,
        Command::Preview { input } => app.preview(Some(key(&headers)), input).await,
        Command::Window { input } => app.window(Some(key(&headers)), input).await,
        other => app.execute_as(other, actor.clone()).await,
    };
    let mut links = app.links.lock().await;
    if links.authenticate(key(&headers)) != Some(actor) {
        return DENIED.into_response();
    }
    if overview && let Ok(view) = &mut output {
        view["client_access"] = json!(links.config.client_access);
        view["linked"] = json!(links.local_device());
    }
    drop(links);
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
