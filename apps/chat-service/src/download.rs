//! A view owns at most one stream. Advance one bounded slice per turn on the
//! owner's connection, releasing all SQL statements before yielding to requests.
use super::*;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::TrySendError,
};

const SLICE: usize = 48 * 1024;
const BATCH: usize = 4;

// Socket writers release one credit after writing a line. Even when the peer
// stops reading, a download cannot fill the queue reserved for control events.
pub(super) type Window = Arc<AtomicBool>;

enum Source {
    Asset(i64),
    Archive(i64, String),
    Paper {
        doc: i64,
        version: i64,
        sha: String,
        body: String,
    },
    Failed,
}

pub(super) struct Transfer {
    key: String,
    device: String,
    stamp: String,
    digest: Option<String>,
    hash: Sha256,
    skip: usize,
    awaiting: bool,
    source: Source,
    project: i64,
    room: i64,
    size: usize,
    sent: usize,
    row: i64,
    offset: usize,
    pending: Option<String>,
}

impl Transfer {
    fn failed(key: String) -> Self {
        Self {
            pending: Some(json!({"event":"upload_failed","download_id":key}).to_string()),
            key,
            device: String::new(),
            stamp: String::new(),
            digest: None,
            hash: Sha256::new(),
            skip: 0,
            awaiting: false,
            source: Source::Failed,
            room: 0,
            project: 0,
            size: 0,
            sent: 0,
            row: 0,
            offset: 0,
        }
    }

    fn open(store: &Store, request: &Value, key: String) -> Result<Self> {
        let id = request["id"].as_i64().unwrap_or_default();
        if !key.is_empty() {
            ensure!(
                request["project"] == store.project && request["room"] == store.active,
                "download context changed"
            );
        }
        let (source, size, digest) = match request["op"].as_str() {
            Some("download") => {
                let (size, digest) =
                    asset_info(&store.db, id, store.project, store.active, &store.device)?;
                (Source::Asset(id), size, digest)
            }
            Some("archive_save") => {
                let (digest, size) = archive_file(&store.db, id)?;
                (
                    Source::Archive(id, digest.clone()),
                    usize::try_from(size)?,
                    Some(digest),
                )
            }
            Some("document_save") => {
                // Render enforces the existing 8 MiB print limit and edition hash.
                let body = documents::download(&store.db, store.active, &store.device, request)?;
                let size = body.len();
                let doc = request["doc"].as_i64().context("document")?;
                let version = request["version"].as_i64().context("version")?;
                let sha = request["sha"].as_str().context("print digest")?.to_owned();
                (
                    Source::Paper {
                        doc,
                        version,
                        sha: sha.clone(),
                        body,
                    },
                    size,
                    Some(sha),
                )
            }
            _ => bail!("unknown download"),
        };
        // Never combine ranges from different grants, editions or scopes.
        // Recheck access independently of the content identity on every turn.
        let stamp = store::sha256_text(
            &json!([
                env!("CARGO_PKG_VERSION"),
                store.device,
                store.project,
                store.active,
                request["op"],
                id,
                request["doc"],
                request["version"],
                size,
                digest
            ])
            .to_string(),
        );
        let skip = match request.get("offset") {
            None => 0,
            Some(n) => usize::try_from(n.as_u64().context("invalid offset")?)?,
        };
        ensure!(
            skip <= size && (skip == 0 || (!key.is_empty() && request["stamp"] == stamp)),
            "download changed"
        );
        let mut stream = Self {
            key,
            device: store.device.clone(),
            stamp,
            digest,
            hash: Sha256::new(),
            skip,
            awaiting: false,
            source,
            size,
            room: store.active,
            project: store.project,
            sent: 0,
            row: 0,
            offset: 0,
            pending: None,
        };
        // The cursor is only a seek hint. The final digest still covers the
        // whole file. Sources without a stored digest hash one slice per turn.
        if skip != 0 && stream.digest.is_some() {
            let (row, offset): (i64, usize) = serde_json::from_value(request["cursor"].clone())?;
            ensure!(row >= 0 && offset <= skip, "invalid cursor");
            stream.row = row;
            stream.offset = offset;
            stream.sent = skip;
        }
        Ok(stream)
    }

    fn check(&self, store: &Store, device: &str) -> Result<()> {
        if matches!(self.source, Source::Failed) {
            return Ok(());
        }
        ensure!(
            device == self.device && store::device_ok(&store.db, device)?,
            "device disabled"
        );
        match &self.source {
            Source::Asset(id) => ensure!(
                asset_info(&store.db, *id, self.project, self.room, device)?
                    == (self.size, self.digest.clone()),
                "attachment changed"
            ),
            Source::Archive(id, digest) => {
                let (current, size) = archive_file(&store.db, *id)?;
                ensure!(
                    current == *digest && size == self.size as i64,
                    "archive changed"
                );
            }
            Source::Paper {
                doc, version, sha, ..
            } => {
                ensure!(
                    documents::check_print(&store.db, self.room, *doc, *version)? == *sha,
                    "edition changed"
                );
            }
            Source::Failed => {}
        }
        Ok(())
    }

    fn next(&mut self, db: &Connection) -> Result<Option<Vec<u8>>> {
        let bytes = match &self.source {
            Source::Paper { body, .. } => {
                if self.sent == self.size {
                    return Ok(None);
                }
                body.as_bytes()[self.sent..(self.sent + SLICE).min(self.size)].to_vec()
            }
            Source::Asset(id) => self.slice(
                db,
                "SELECT idx,length(data),substr(data,?3,?4) FROM parts
                 WHERE asset=?1 AND idx>=?2 ORDER BY idx LIMIT 1",
                *id,
            )?,
            Source::Archive(_, digest) => self.slice(
                db,
                "SELECT pos,length(data),substr(data,?3,?4) FROM old_bytes
                 WHERE digest=?1 AND pos>=?2 ORDER BY pos LIMIT 1",
                digest.clone(),
            )?,
            Source::Failed => return Ok(None),
        };
        ensure!(self.sent + bytes.len() <= self.size, "excess bytes");
        if bytes.is_empty() {
            ensure!(self.sent == self.size, "missing bytes");
            return Ok(None);
        }
        self.sent += bytes.len();
        if self.digest.is_none() {
            self.hash.update(&bytes);
        }
        Ok(Some(bytes))
    }

    fn slice(&mut self, db: &Connection, sql: &str, key: impl rusqlite::ToSql) -> Result<Vec<u8>> {
        let row = db
            .prepare_cached(sql)?
            .query_row(
                params![key, self.row, (self.offset + 1) as i64, SLICE as i64],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((index, len, bytes)) = row else {
            return Ok(Vec::new());
        };
        ensure!(self.offset == 0 || self.row == index, "missing part");
        ensure!(!bytes.is_empty(), "invalid part");
        self.offset += bytes.len();
        if self.offset as i64 == len {
            self.row = index.checked_add(1).context("invalid index")?;
            self.offset = 0;
        } else {
            self.row = index;
        }
        Ok(bytes)
    }

    // Only this terminal closes the client's temporary destination. The
    // failure marker must precede it, including failures after the last byte.
    fn frame(&mut self, store: &Store, device: &str) -> Result<Option<(String, bool)>> {
        self.check(store, device)?;
        if let Some(line) = self.pending.take() {
            return Ok(Some((line, false)));
        }
        let offset = self.sent;
        if let Some(bytes) = self.next(&store.db)? {
            if offset < self.skip {
                ensure!(self.sent <= self.skip, "unaligned prefix");
                return Ok(None);
            }
            return Ok(Some((
                json!({"event":"part","download_id":self.key,"offset":offset,"size":self.size,
                    "stamp":self.stamp,"cursor":[self.row,self.offset],"data":STANDARD.encode(bytes)}).to_string(),
                false,
            )));
        }
        let failed = matches!(self.source, Source::Failed);
        self.awaiting = !failed && !self.key.is_empty();
        let digest = self.checksum();
        Ok(Some((json!({"event":if self.awaiting {"download_check"} else {"transferred"},
            "download_id":self.key,"size":self.size,"stamp":self.stamp,"sha256":digest,"failed":failed}).to_string(),true)))
    }

    fn checksum(&self) -> String {
        self.digest.clone().unwrap_or_else(|| {
            self.hash
                .clone()
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        })
    }
}

// Match Store::chunks' project, room and private draft rules, but never
// publish staging bytes. Use the original request's scope on every turn.
fn asset_info(
    db: &Connection,
    id: i64,
    project: i64,
    room: i64,
    device: &str,
) -> Result<(usize, Option<String>)> {
    let (size, digest): (i64, Option<String>) = db
        .prepare_cached(
            "SELECT bytes,(SELECT digest FROM uploads WHERE asset=assets.id) FROM assets WHERE id=?1 AND kind!='loading' AND project=?2
         AND (room IS NULL OR room=?3) AND (turn IS NOT NULL OR NOT EXISTS(
             SELECT 1 FROM drafts_owner WHERE asset=assets.id AND device!=?4))",
        )?
        .query_row(params![id, project, room, device], |r| Ok((r.get(0)?,r.get(1)?)))?;
    Ok((usize::try_from(size)?, digest))
}

fn archive_file(db: &Connection, id: i64) -> Result<(String, i64)> {
    Ok(db
        .prepare_cached(
            "SELECT digest,size FROM old_current WHERE id=? AND kind='file' AND length(digest)=64",
        )?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?)
}

impl Session {
    pub(super) fn start_download(&mut self, request: &Value) -> Result<()> {
        let view = self.views.get_mut(&self.current).context("closed")?;
        ensure!(
            view.out.is_some() && view.download.is_none() && view.upload.is_none(),
            "transfer busy"
        );
        let key = request["download_id"].as_str().unwrap_or_default();
        ensure!(key.len() <= 64, "invalid transfer id");
        view.download = Some(match Transfer::open(&self.db, request, key.to_owned()) {
            Ok(stream) => stream,
            // Document errors have a dedicated notice that closes the dialog's
            // destination. Other downloads need a terminal even before byte 1.
            Err(error) if request["op"] == "document_save" && key.is_empty() => return Err(error),
            Err(_) => Transfer::failed(key.to_owned()),
        });
        self.downloads.push_back(self.current);
        Ok(())
    }

    // No queue slot or timer while the receiving device verifies its temporary
    // file. Recheck the original grant after that read, even for an empty file.
    pub(super) fn finish_download(&mut self, request: &Value) -> Result<()> {
        let Some(view) = self.views.get_mut(&self.current) else {
            return Ok(());
        };
        if !view
            .download
            .as_ref()
            .is_some_and(|t| !t.key.is_empty() && request["download_id"] == t.key)
        {
            // A late verification receives a correlated notice, never a
            // second terminal or a receipt for a newer transfer.
            ensure!(request["op"] != "download_verified", "download closed");
            return Ok(());
        }
        let t = view.download.take().unwrap();
        self.downloads.retain(|id| *id != self.current);
        if request["op"] == "cancel_download" {
            return Ok(());
        }
        let valid = t.awaiting
            && request["stamp"] == t.stamp
            && request["sha256"] == t.checksum()
            && t.check(&self.db, &view.device).is_ok();
        self.notify(
            json!({"event":"transferred","download_id":t.key,"stamp":t.stamp,
            "size":t.size,"sha256":t.checksum(),"failed":!valid}),
        )
    }

    pub(super) fn pump_downloads(&mut self) -> Option<Duration> {
        let mut progress = false;
        for _ in 0..self.downloads.len().min(BATCH) {
            let id = self.downloads.pop_front()?;
            let Some(view) = self.views.get_mut(&id) else {
                continue;
            };
            let Some(mut transfer) = view.download.take() else {
                continue;
            };
            let Some(out) = &view.out else { continue };
            if !view
                .window
                .as_ref()
                .is_some_and(|w| w.swap(true, Ordering::AcqRel))
            {
                let frame = transfer.frame(&self.db, &view.device).unwrap_or_else(|_| {
                    transfer.source = Source::Failed;
                    transfer.awaiting = false;
                    transfer.pending = None;
                    Some((
                        json!({"event":"upload_failed","download_id":transfer.key}).to_string(),
                        false,
                    ))
                });
                let Some((line, last)) = frame else {
                    if let Some(w) = &view.window {
                        w.store(false, Ordering::Release);
                    }
                    view.download = Some(transfer);
                    self.downloads.push_back(id);
                    progress = true;
                    continue;
                };
                match out.try_send(line) {
                    Ok(()) => {
                        progress = true;
                        if last {
                            if transfer.awaiting {
                                if let Source::Paper { body, .. } = &mut transfer.source {
                                    *body = String::new();
                                }
                                view.download = Some(transfer);
                            }
                            continue;
                        }
                    }
                    Err(TrySendError::Full(line)) => {
                        if !last {
                            transfer.pending = Some(line);
                        }
                    }
                    Err(TrySendError::Disconnected(_)) => {
                        view.out = None;
                        continue;
                    }
                }
            }
            view.download = Some(transfer);
            self.downloads.push_back(id);
        }
        (!self.downloads.is_empty()).then_some(if progress {
            Duration::ZERO
        } else {
            Duration::from_millis(10)
        })
    }
}
