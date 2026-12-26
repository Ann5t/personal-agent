//! A view owns at most one stream. Advance one bounded slice per turn on the
//! owner's connection, releasing all SQL statements before yielding to requests.
use super::*;
use rusqlite::Connection;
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
    fn failed() -> Self {
        Self {
            source: Source::Failed,
            room: 0,
            project: 0,
            size: 0,
            sent: 0,
            row: 0,
            offset: 0,
            pending: Some(json!({"event":"upload_failed"}).to_string()),
        }
    }

    fn open(store: &Store, request: &Value) -> Result<Self> {
        let id = request["id"].as_i64().unwrap_or_default();
        let (source, size) = match request["op"].as_str() {
            Some("download") => {
                let size = asset_size(&store.db, id, store.project, store.active, &store.device)?;
                (Source::Asset(id), size)
            }
            Some("archive_save") => {
                let (digest, size) = archive_file(&store.db, id)?;
                (Source::Archive(id, digest), usize::try_from(size)?)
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
                        sha,
                        body,
                    },
                    size,
                )
            }
            _ => bail!("unknown download"),
        };
        Ok(Self {
            source,
            size,
            room: store.active,
            project: store.project,
            sent: 0,
            row: 0,
            offset: 0,
            pending: None,
        })
    }

    fn check(&self, store: &Store, device: &str) -> Result<()> {
        if matches!(self.source, Source::Failed) {
            return Ok(());
        }
        ensure!(store::device_ok(&store.db, device)?, "device disabled");
        match &self.source {
            Source::Asset(id) => ensure!(
                asset_size(&store.db, *id, self.project, self.room, device)? == self.size,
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
    fn frame(&mut self, store: &Store, device: &str) -> Result<(String, bool)> {
        self.check(store, device)?;
        if let Some(line) = self.pending.take() {
            return Ok((line, false));
        }
        if let Some(bytes) = self.next(&store.db)? {
            return Ok((
                json!({"event":"part","data":STANDARD.encode(bytes)}).to_string(),
                false,
            ));
        }
        Ok((
            json!({"event":"transferred","failed":matches!(self.source,Source::Failed)})
                .to_string(),
            true,
        ))
    }
}

// Match Store::chunks' project, room and private draft rules, but never
// publish staging bytes. Use the original request's scope on every turn.
fn asset_size(db: &Connection, id: i64, project: i64, room: i64, device: &str) -> Result<usize> {
    let size: i64 = db
        .prepare_cached(
            "SELECT bytes FROM assets WHERE id=?1 AND kind!='loading' AND project=?2
         AND (room IS NULL OR room=?3) AND (turn IS NOT NULL OR NOT EXISTS(
             SELECT 1 FROM drafts_owner WHERE asset=assets.id AND device!=?4))",
        )?
        .query_row(params![id, project, room, device], |r| r.get(0))?;
    Ok(usize::try_from(size)?)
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
        view.download = Some(match Transfer::open(&self.db, request) {
            Ok(stream) => stream,
            // Document errors have a dedicated notice that closes the dialog's
            // destination. Other downloads need a terminal even before byte 1.
            Err(error) if request["op"] == "document_save" => return Err(error),
            Err(_) => Transfer::failed(),
        });
        self.downloads.push_back(self.current);
        Ok(())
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
                let (line, last) = transfer.frame(&self.db, &view.device).unwrap_or_else(|_| {
                    transfer.source = Source::Failed;
                    transfer.pending = None;
                    (json!({"event":"upload_failed"}).to_string(), false)
                });
                match out.try_send(line) {
                    Ok(()) => {
                        progress = true;
                        if last {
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
