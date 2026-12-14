//! Bounded file I/O. Upload handles are private to the authenticated device.
//! Each part is immutable. Only a complete, sealed payload can become a revision.
use crate::{Store, documents};
use agent_domain::formats::{Probe, TextDecoder, complete_prefix};
use agent_domain::{Invalid, PreparedFile, digest, prepare_bytes};
use agent_protocol::{FILE_PART_BYTES, StagedFile, Upload, new_id, now_ms};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

pub(crate) mod imports;
pub use imports::{Item, Ticket};

const PART: i64 = FILE_PART_BYTES as i64;
const INVALID: Invalid = Invalid("文件传输记录已失效，请重新选择文件。");
const INCOMPLETE: Invalid = Invalid("文件尚未传完，请重试。");
const CORRUPT: Invalid = Invalid("文件校验失败，请重新传输。");
const ORDER: Invalid = Invalid("文件分块顺序或长度有误，请重新传输。");
const EXCERPT: usize = 4 * 400_000 + 4;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Transfer {
    Start {
        size: i64,
        ticket: Option<Ticket>,
    },
    BeginImport {
        space: String,
        id: String,
        files: Vec<Item>,
    },
    PendingImport {
        space: String,
        id: Option<String>,
    },
    DropImport {
        ticket: Ticket,
        skip: bool,
    },
    Proof {
        id: String,
        offset: i64,
    },
    Append {
        id: String,
        offset: i64,
        data: String,
    },
    Finish {
        id: String,
    },
    Read {
        id: String,
        offset: i64,
    },
    Discard {
        id: String,
    },
}

fn discard(db: &Connection, owner: &str, id: &str) -> Result<()> {
    db.execute("DELETE FROM payloads WHERE id=?1 AND owner=?2 AND NOT EXISTS (SELECT 1 FROM revisions WHERE payload=?1) AND NOT EXISTS (SELECT 1 FROM draft_payloads WHERE payload=?1) AND NOT EXISTS(SELECT 1 FROM inbox_files WHERE payload=?1)",params![id,owner])?;
    Ok(())
}

pub(crate) fn expire(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM imports WHERE touched<?1 AND NOT EXISTS(SELECT 1 FROM payloads WHERE id=imports.payload AND touched>=?1)",[now_ms()-86_400_000])?;
    db.execute(
        "DELETE FROM payloads WHERE touched < ?1 AND NOT EXISTS
        (SELECT 1 FROM revisions WHERE payload=payloads.id) AND NOT EXISTS
        (SELECT 1 FROM draft_payloads WHERE payload=payloads.id) AND NOT EXISTS
        (SELECT 1 FROM inbox_files WHERE payload=payloads.id)",
        [now_ms() - 86_400_000],
    )?;
    Ok(())
}

pub(crate) fn link_draft(db: &Connection, key: &str, files: &[Upload]) -> Result<()> {
    db.execute("DELETE FROM draft_payloads WHERE slot=?1", [key])?;
    for f in files.iter().filter_map(|f| f.staged.as_ref()) {
        db.execute(
            "INSERT OR IGNORE INTO draft_payloads(slot,payload) VALUES(?1,?2)",
            params![key, f.id],
        )?;
    }
    Ok(())
}

fn create(db: &Connection, owner: &str, size: i64) -> Result<String> {
    ensure!(size > 0, ORDER);
    let id = new_id();
    db.execute(
        "INSERT INTO payloads(id,owner,size,touched) VALUES(?1,?2,?3,?4)",
        params![id, owner, size, now_ms()],
    )?;
    Ok(id)
}

fn add(db: &Connection, id: &str, offset: i64, data: &[u8]) -> Result<()> {
    db.execute(
        "INSERT INTO payload_parts(payload,start,data,digest) VALUES(?1,?2,?3,?4)",
        params![id, offset, data, digest(data)],
    )?;
    Ok(())
}

fn status(db: &Connection, id: &str, owner: &str) -> Result<(i64, i64, Option<String>)> {
    Ok(db
        .query_row(
            "SELECT size,received,digest FROM payloads WHERE id=?1 AND owner=?2",
            params![id, owner],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(INVALID)?)
}

fn one(db: &Connection, id: &str, start: i64) -> Result<Vec<u8>> {
    let (part, hash): (Vec<u8>, String) = db
        .query_row(
            "SELECT data,digest FROM payload_parts WHERE payload=?1 AND start=?2",
            params![id, start],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(CORRUPT)?;
    ensure!(digest(&part) == hash, CORRUPT);
    Ok(part)
}

pub(crate) fn read_at(
    db: &Connection,
    id: &str,
    size: i64,
    offset: i64,
    len: usize,
) -> Result<Vec<u8>> {
    ensure!((0..=size).contains(&offset) && len <= EXCERPT, ORDER);
    let mut start = offset - offset % PART;
    let mut output = Vec::new();
    let end = offset + (len as i64).min(size - offset);
    while start < end {
        let data = one(db, id, start)?;
        let count = (size - start).min(PART);
        ensure!(data.len() as i64 == count, CORRUPT);
        let from = (offset - start).max(0) as usize;
        let to = (end - start).min(count) as usize;
        output.extend_from_slice(&data[from..to]);
        start += count;
    }
    Ok(output)
}

pub(crate) fn write_to(
    db: &Connection,
    id: &str,
    size: i64,
    mut out: impl Write,
) -> Result<String> {
    let mut stmt =
        db.prepare("SELECT start,data,digest FROM payload_parts WHERE payload=?1 ORDER BY start")?;
    let mut parts = stmt.query([id])?;
    let mut hash = Sha256::new();
    let mut offset = 0i64;
    while let Some(row) = parts.next()? {
        let data = row.get_ref(1)?.as_blob()?;
        ensure!(
            row.get::<_, i64>(0)? == offset
                && (data.len() as i64) == (size - offset).min(PART)
                && digest(data) == row.get::<_, String>(2)?,
            CORRUPT
        );
        offset += data.len() as i64;
        hash.update(data);
        out.write_all(data)?;
    }
    ensure!(offset == size, INCOMPLETE);
    Ok(agent_domain::digest_hex(&hash.finalize()))
}

fn prepare_part(
    db: &Connection,
    owner: &str,
    part: &StagedFile,
    name: &str,
    shared: bool,
    pages: &[String],
) -> Result<PreparedFile> {
    let (size, _, hash) = status(db, &part.id, owner)?;
    ensure!(size == part.size, INVALID);
    let hash = hash.ok_or(INCOMPLETE)?;
    let mut prefix = read_at(db, &part.id, size, 0, EXCERPT)?;
    let label: Option<String> = db.query_row(
        "SELECT encoding FROM payloads WHERE id=?1",
        [&part.id],
        |r| r.get(0),
    )?;
    let label = label.as_deref().unwrap_or_else(|| Probe::detect(&prefix));
    let partial = size > prefix.len() as i64;
    if partial {
        complete_prefix(&mut prefix, label);
    }
    let mut prepared = prepare_bytes(name, prefix, shared, pages)?;
    if partial && label != "UTF-8" && prepared.mime.starts_with("text/") {
        let mut sample = String::new();
        if TextDecoder::new(label)
            .and_then(|mut d| d.append(&prepared.data, false, &mut sample))
            .is_some()
            && !sample.contains('\0')
        {
            prepared.text = sample.chars().take(400_000).collect();
        }
    }
    prepared.data = Vec::new();
    prepared.staged = Some(part.clone());
    prepared.digest = hash;
    Ok(prepared)
}

impl Store {
    pub fn for_uploader(&self, uploader: String) -> Self {
        Self {
            uploader,
            ..self.clone()
        }
    }

    pub(crate) fn validate_uploads(&self, items: &[Upload]) -> Result<Vec<PreparedFile>> {
        ensure!(items.len() <= 12, Invalid("一次最多添加 12 份文件。"));
        let mut out = Vec::new();
        for f in items {
            if let Some(staged) = &f.staged {
                ensure!(f.data.is_empty(), INVALID);
                out.push(prepare_part(
                    &*self.lock()?,
                    &self.uploader,
                    staged,
                    &f.name,
                    f.shared,
                    &f.pages,
                )?);
            } else {
                out.extend(agent_domain::prepare(std::slice::from_ref(f))?);
            }
        }
        Ok(out)
    }

    pub fn prepare_uploads(&self, items: &[Upload]) -> Result<Vec<PreparedFile>> {
        let mut files = self.validate_uploads(items)?;
        if let Some(extract) = self.extractor {
            for file in &mut files {
                if !agent_domain::formats::wants_extraction(&file.mime) {
                    continue;
                }
                if file.mime == "application/octet-stream" && !file.name.contains('.') {
                    continue;
                }
                // Do not block the live connection while an untrusted parser
                // works. The original remains available even if parsing fails.
                let mut snapshot = self.spool()?;
                if let Some(staged) = &file.staged {
                    let db = Connection::open_with_flags(
                        self.location(),
                        OpenFlags::SQLITE_OPEN_READ_ONLY,
                    )?;
                    ensure!(
                        write_to(&db, &staged.id, staged.size, &mut snapshot)? == file.digest,
                        CORRUPT
                    );
                } else {
                    snapshot.write_all(&file.data)?;
                }
                if let Ok(text) = extract(snapshot, &file.name) {
                    file.text = text.chars().take(400_000).collect();
                }
            }
        }
        Ok(files)
    }

    fn transfer_update(&self, change: impl FnOnce(&Connection) -> Result<Value>) -> Result<Value> {
        let mut db = self.lock()?;
        let tx = db.transaction()?;
        let result = change(&tx)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn transfer(&self, op: Transfer) -> Result<Value> {
        let owner = &self.uploader;
        match op {
            Transfer::BeginImport { space, id, files } => {
                imports::begin(&*self.lock()?, owner, &space, &id, &files)
            }
            Transfer::PendingImport { space, id } => {
                imports::pending(&*self.lock()?, owner, &space, id.as_deref())
            }
            Transfer::DropImport { ticket, skip } => {
                self.transfer_update(|db| imports::remove(db, owner, &ticket, skip))
            }
            Transfer::Proof { id, offset } => imports::proof(&*self.lock()?, owner, &id, offset),
            Transfer::Start {
                size,
                ticket: Some(ticket),
            } => self.transfer_update(|db| imports::start(db, owner, &ticket, size)),
            Transfer::Start { size, ticket: None } => {
                let db = self.lock()?;
                expire(&db)?;
                Ok(json!({"id":create(&db,owner,size)?,"part":FILE_PART_BYTES}))
            }
            Transfer::Append { id, offset, data } => {
                ensure!(
                    offset >= 0
                        && offset % PART == 0
                        && data.len() <= FILE_PART_BYTES.div_ceil(3) * 4,
                    ORDER
                );
                let bytes = STANDARD.decode(data).map_err(|_| ORDER)?;
                let mut conn = self.lock()?;
                let db = conn.transaction()?;
                imports::require_live_payload(&db, owner, &id)?;
                let (size, next, _) = status(&db, &id, owner)?;
                ensure!(
                    offset < size
                        && offset <= next
                        && bytes.len() as i64 == (size - offset).min(PART),
                    ORDER
                );
                // A lost acknowledgement may repeat an identical part, never rewrite it.
                if offset < next {
                    ensure!(one(&db, &id, offset)? == bytes, ORDER);
                } else {
                    add(&db, &id, offset, &bytes)?;
                    db.execute(
                        "UPDATE payloads SET received=?1,touched=?2 WHERE id=?3",
                        params![offset + bytes.len() as i64, now_ms(), id],
                    )?;
                }
                db.commit()?;
                Ok(json!(offset + bytes.len() as i64))
            }
            Transfer::Finish { id } => {
                let (size, next, previous, expected) = {
                    let conn = self.lock()?;
                    imports::require_live_payload(&conn, owner, &id)?;
                    let (size, next, previous) = status(&conn, &id, owner)?;
                    let expected = imports::expected_digest(&conn, owner, &id)?;
                    (size, next, previous, expected)
                };
                ensure!(size == next, INCOMPLETE);
                if let Some(previous) = previous {
                    if let Some(expected) = expected {
                        ensure!(previous == expected, imports::CHANGED);
                    }
                } else {
                    // Hash the completed immutable file without blocking other workspace writes.
                    let db = Connection::open_with_flags(
                        self.location(),
                        OpenFlags::SQLITE_OPEN_READ_ONLY,
                    )?;
                    let mut codec = Probe::default();
                    let hash = write_to(&db, &id, size, &mut codec)?;
                    if let Some(expected) = expected {
                        ensure!(hash == expected, imports::CHANGED);
                    }
                    ensure!(self.lock()?.execute("UPDATE payloads SET digest=?1,touched=?2,encoding=?5 WHERE id=?3 AND owner=?4 AND size=received",params![hash,now_ms(),id,owner,codec.finish()])?==1,INVALID);
                }
                Ok(json!(StagedFile { id, size }))
            }
            Transfer::Read { id, offset } => {
                let conn = self.lock()?;
                imports::require_live_payload(&conn, owner, &id)?;
                let (size, _, hash) = status(&conn, &id, owner)?;
                ensure!(hash.is_some(), INCOMPLETE);
                Ok(json!(STANDARD.encode(read_at(
                    &conn,
                    &id,
                    size,
                    offset,
                    FILE_PART_BYTES
                )?)))
            }
            Transfer::Discard { id } => {
                discard(&*self.lock()?, owner, &id)?;
                Ok(Value::Null)
            }
        }
    }

    /// Assemble an internally generated candidate in bounded parts. No model
    /// or device chooses a payload handle. An interrupted copy cannot appear
    /// in the conversation and follows the normal scratch expiry policy.
    pub fn generated_candidate(
        &self,
        name: &str,
        length: u64,
        mut input: impl Read,
    ) -> Result<PreparedFile> {
        let size = i64::try_from(length)?;
        if size <= PART {
            let mut data = vec![0; size as usize];
            input.read_exact(&mut data)?;
            return Ok(prepare_bytes(name, data, false, &[])?);
        }
        let owner = new_id();
        let id = create(&*self.lock()?, &owner, size)?;
        let mut hash = Sha256::new();
        let mut codec = Probe::default();
        let mut data = vec![0; PART as usize];
        let mut offset = 0;
        while offset < size {
            let part = &mut data[..(size - offset).min(PART) as usize];
            input.read_exact(part)?;
            hash.update(&*part);
            codec.feed(part);
            self.write(|db| {
                add(db, &id, offset, part)?;
                db.execute(
                    "UPDATE payloads SET touched=?2 WHERE id=?1",
                    params![id, now_ms()],
                )?;
                Ok(())
            })?;
            offset += part.len() as i64;
        }
        ensure!(input.read(&mut data[..1])? == 0, CORRUPT);
        let db = self.lock()?;
        ensure!(
            db.execute(
                "UPDATE payloads SET digest=?1,received=size,encoding=?4 WHERE id=?2 AND owner=?3",
                params![
                    agent_domain::digest_hex(&hash.finalize()),
                    id,
                    owner,
                    codec.finish()
                ]
            )? == 1,
            INVALID
        );
        prepare_part(&db, &owner, &StagedFile { id, size }, name, false, &[])
    }

    /// Materialize a private, stable snapshot outside the live writer lock.
    /// Keeping a read-only WAL snapshot prevents an edit halfway through a copy.
    pub fn original(&self, id: &str, version: i64) -> Result<std::fs::File> {
        use std::io::Seek;
        let mut db =
            Connection::open_with_flags(self.location(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tx = db.transaction()?;
        let doc = documents::doc(&tx, id, Some(version))?;
        let mut file = self.spool()?;
        let part: Option<String> = tx.query_row(
            "SELECT payload FROM revisions WHERE document=?1 AND version=?2",
            params![id, version],
            |r| r.get(0),
        )?;
        if let Some(part) = part {
            ensure!(
                write_to(&tx, &part, doc.size, &mut file)? == doc.digest,
                CORRUPT
            );
        } else {
            file.write_all(&documents::fetch(&tx, id, Some(version))?.data)?;
        }
        tx.commit()?;
        file.rewind()?;
        Ok(file)
    }
    /// Prefer the label determined while sealing the complete file. Small
    /// inline originals can be inspected in memory without sampling.
    pub fn text_encoding(&self, id: &str, version: i64) -> Result<Option<String>> {
        let db = self.lock()?;
        let mut stmt=db.prepare("SELECT p.encoding,r.content,r.payload FROM revisions r LEFT JOIN payloads p ON p.id=r.payload WHERE r.document=?1 AND r.version=?2")?;
        Ok(stmt.query_row(params![id, version], |r| {
            if matches!(r.get_ref(2)?, rusqlite::types::ValueRef::Null) {
                Ok(Some(Probe::detect(r.get_ref(1)?.as_blob()?).to_owned()))
            } else {
                r.get(0)
            }
        })?)
    }
    pub fn document_header(&self, id: &str, version: i64) -> Result<agent_protocol::Document> {
        documents::doc(&*self.lock()?, id, Some(version))
    }
    pub fn document_part(
        &self,
        id: &str,
        version: i64,
        offset: i64,
        len: usize,
    ) -> Result<Vec<u8>> {
        document_part(&*self.lock()?, id, version, offset, len)
    }
}

pub(crate) fn document_part(
    db: &Connection,
    id: &str,
    version: i64,
    offset: i64,
    len: usize,
) -> Result<Vec<u8>> {
    ensure!(len <= FILE_PART_BYTES && offset >= 0, ORDER);
    let doc = documents::doc(db, id, Some(version))?;
    ensure!(offset <= doc.size, ORDER);
    let part: Option<String> = db.query_row(
        "SELECT payload FROM revisions WHERE document=?1 AND version=?2",
        params![id, version],
        |r| r.get(0),
    )?;
    if let Some(part) = part {
        return read_at(db, &part, doc.size, offset, len);
    }
    let data = documents::fetch(db, id, Some(version))?.data;
    let start = usize::try_from(offset)?;
    Ok(data[start..(start + len).min(data.len())].to_vec())
}

pub(crate) fn restore_from(
    db: &Connection,
    name: &str,
    size: i64,
    pages: &[String],
    reader: &mut impl Read,
) -> Result<PreparedFile> {
    ensure!(size >= 0, ORDER);
    let mut buf = vec![0; size.min(PART) as usize];
    if size <= PART {
        reader.read_exact(&mut buf)?;
        return Ok(prepare_bytes(name, buf, false, pages)?);
    }
    let id = create(db, "", size)?;
    let mut hash = Sha256::new();
    let mut codec = Probe::default();
    let mut offset = 0;
    while offset < size {
        let part = &mut buf[..(size - offset).min(PART) as usize];
        reader.read_exact(part)?;
        hash.update(&*part);
        codec.feed(part);
        add(db, &id, offset, part)?;
        offset += part.len() as i64;
    }
    db.execute(
        "UPDATE payloads SET digest=?1,received=size,encoding=?3 WHERE id=?2",
        params![
            agent_domain::digest_hex(&hash.finalize()),
            id,
            codec.finish()
        ],
    )?;
    prepare_part(db, "", &StagedFile { id, size }, name, false, pages)
}
