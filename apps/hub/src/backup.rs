//! Restore and file tickets are restricted to the authenticated loopback UI.
//! Explicitly authorized managers can request an already encrypted archive.
use crate::{App, devices::Links, server::result};
use agent_domain::Invalid;
use agent_protocol::new_id;
use agent_storage::backup::{MAX_BYTES, Plan};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use zeroize::{Zeroize, Zeroizing};

const EXPIRED: Invalid = Invalid("本次备份操作已过期或已取消。请重新开始。");
const LOCAL: Invalid = Invalid("请在保存这些内容的设备上操作。");
const TTL: Duration = Duration::from_secs(180);
enum File {
    Export(Option<String>, Vec<u8>),
    Import(Plan),
}

struct Pending {
    id: String,
    until: Instant,
    file: File,
}

#[derive(Default)]
pub(super) struct Transfers {
    busy: Mutex<()>,
    pending: Mutex<Option<Pending>>,
}

impl Transfers {
    async fn store(self: &Arc<Self>, file: File) -> String {
        let id = new_id();
        let until = Instant::now() + TTL;
        *self.pending.lock().await = Some(Pending {
            id: id.clone(),
            until,
            file,
        });
        let weak = Arc::downgrade(self);
        let stale = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(TTL).await;
            if let Some(queue) = weak.upgrade() {
                queue.discard(&stale).await;
            }
        });
        id
    }
    async fn discard(&self, id: &str) {
        self.pending.lock().await.take_if(|p| p.id == id);
    }
    async fn take(&self, id: &str, import: bool) -> Result<File> {
        let mut slot = self.pending.lock().await;
        let pending = slot
            .take_if(|p| p.id == id && matches!(p.file, File::Import(_)) == import)
            .ok_or(EXPIRED)?;
        ensure!(pending.until > Instant::now(), EXPIRED);
        Ok(pending.file)
    }
}

pub(super) fn routes(app: &Arc<App>) -> Router<Arc<App>> {
    Router::new()
        .route(
            "/api/backup/inspect",
            post(inspect).layer(DefaultBodyLimit::max(MAX_BYTES + 514)),
        )
        .route("/api/backup/{id}/restore", post(restore))
        .route_layer(middleware::from_fn_with_state(app.clone(), local_only))
        .route(
            "/api/backup/export",
            post(export).layer(DefaultBodyLimit::max(512)),
        )
        .route("/api/backup/{id}/file", get(download))
        .route("/api/backup/{id}/discard", post(discard))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
}

async fn local_only(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    if req
        .headers()
        .get("x-workspace")
        .is_some_and(|v| !v.is_empty())
        || app.links.lock().await.has_remote()
    {
        return result(Err(LOCAL.into()));
    }
    next.run(req).await
}

async fn guard(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    // Reject a second body before buffering another large backup in memory.
    let Ok(_permit) = app.transfers.busy.try_lock() else {
        return result(Err(Invalid("另一个备份操作正在进行，请稍后重试。").into()));
    };
    next.run(req).await
}

fn destination(links: &Links) -> Result<()> {
    ensure!(!links.has_remote(), LOCAL);
    ensure!(
        !links.has_peers(),
        Invalid("这台设备已允许其他设备访问。请先到“我的设备”移除它们，恢复后再配对。")
    );
    Ok(())
}

pub(crate) async fn for_manager(app: &Arc<App>, body: Bytes) -> Result<Vec<u8>> {
    let permit = app.transfers.clone();
    let db = app.db.clone();
    let password = Zeroizing::new(Vec::from(body));
    tokio::task::spawn_blocking(move || {
        let _guard = permit
            .busy
            .try_lock()
            .map_err(|_| Invalid("另一个备份操作正在进行，请稍后重试。"))?;
        db.export_backup(&password)
    })
    .await?
}

async fn export(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Response {
    let password = Zeroizing::new(Vec::from(body));
    let operation = async {
        let (source, bytes) = app.client_backup(&headers, password).await?;
        let id = app.transfers.store(File::Export(source, bytes)).await;
        Ok(json!({"id":id}))
    };
    result(operation.await)
}

async fn download(State(app): State<Arc<App>>, Path(id): Path<String>) -> Response {
    let ticket = app.transfers.take(&id, false).await;
    let links = app.links.lock().await;
    match ticket {
        Ok(File::Export(source, file)) if source.as_deref() == links.workspace_id() => (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CONTENT_DISPOSITION, "attachment"),
            ],
            file,
        )
            .into_response(),
        _ => (StatusCode::GONE, Json(json!({"error":EXPIRED.to_string()}))).into_response(),
    }
}

/// The first two bytes give the UTF-8 password length. No secrets in URLs,
/// multipart metadata, query strings, redirects or JSON error descriptions.
async fn inspect(State(app): State<Arc<App>>, body: Bytes) -> Response {
    let operation = async {
        let mut data = Zeroizing::new(Vec::from(body));
        destination(&*app.links.lock().await)?;
        const INVALID: Invalid = Invalid("无法读取备份，请重新选择文件。");
        let n = u16::from_le_bytes(data.get(..2).ok_or(INVALID)?.try_into()?) as usize;
        ensure!(n <= 512 && data.len() > 2 + n, INVALID);
        let password = Zeroizing::new(data[2..2 + n].to_vec());
        data[..2 + n].zeroize();
        data.drain(..2 + n);
        let db = app.db.clone();
        let plan =
            tokio::task::spawn_blocking(move || db.inspect_backup(data, &password)).await??;
        let summary = plan.summary().clone();
        let id = app.transfers.store(File::Import(plan)).await;
        Ok(json!({"id":id,"summary":summary}))
    };
    result(operation.await)
}

async fn restore(State(app): State<Arc<App>>, Path(id): Path<String>) -> Response {
    let operation = async {
        // Keep device configuration fixed through the final transaction, even
        // if the caller loses its connection before commit.
        let links = app.links.clone().lock_owned().await;
        destination(&links)?;
        let File::Import(plan) = app.transfers.take(&id, true).await? else {
            return Err(EXPIRED.into());
        };
        tokio::task::spawn_blocking(move || -> Result<Value> {
            let _guard = links;
            let summary = app.db.restore_backup(plan)?;
            app.changed();
            Ok(json!(summary))
        })
        .await?
    };
    result(operation.await)
}

async fn discard(State(app): State<Arc<App>>, Path(id): Path<String>) -> Response {
    app.transfers.discard(&id).await;
    Json(json!(true)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn the_correct_action_can_take_one_live_file_exactly_once() {
        let queue = Arc::new(Transfers::default());
        let first = queue.store(File::Export(None, vec![1])).await;
        let id = queue.store(File::Export(None, vec![2])).await;
        assert!(queue.take(&first, false).await.is_err());
        assert!(queue.take(&id, true).await.is_err());
        assert!(queue.take(&id, false).await.is_ok());
        assert!(queue.take(&id, false).await.is_err());
        let expired = queue.store(File::Export(None, vec![3])).await;
        queue.pending.lock().await.as_mut().unwrap().until = Instant::now();
        assert!(queue.take(&expired, false).await.is_err());
        let discard = queue.store(File::Export(None, vec![4])).await;
        queue.discard(&discard).await;
        assert!(queue.take(&discard, false).await.is_err());
    }
}
