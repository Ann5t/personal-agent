use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, params};
use std::{path::PathBuf, sync::mpsc, thread, time::Duration};

pub fn migrate(db: &mut Connection) -> Result<()> {
    if db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? == 2 {
        let t = db.transaction()?;
        t.execute_batch("CREATE TABLE passages(asset INTEGER NOT NULL, part INTEGER NOT NULL, page INTEGER NOT NULL, line INTEGER NOT NULL, body TEXT NOT NULL, folded TEXT NOT NULL, PRIMARY KEY(asset,part)) WITHOUT ROWID;
   ALTER TABLE assets ADD COLUMN sections INTEGER NOT NULL DEFAULT 0;
   ALTER TABLE assets ADD COLUMN pages INTEGER NOT NULL DEFAULT 0;
   ALTER TABLE rooms ADD COLUMN reader INTEGER NOT NULL DEFAULT 0;
   UPDATE assets SET kind='indexing' WHERE kind='text' OR (kind='original' AND bytes>33554432);
   PRAGMA user_version=3;")?;
        t.commit()?;
    }
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS material_ids(id INTEGER PRIMARY KEY AUTOINCREMENT);
    INSERT OR IGNORE INTO material_ids(id) SELECT max(id) FROM assets HAVING max(id) IS NOT NULL;",
    )?;
    // Reuse the worker for older saved originals once. Failed/encrypted files stay downloadable.
    let t = db.transaction()?;
    t.execute_batch("CREATE TABLE IF NOT EXISTS ingestion_checks(version TEXT PRIMARY KEY);")?;
    if t.execute(
        "INSERT OR IGNORE INTO ingestion_checks VALUES('workbooks-1')",
        [],
    )? != 0
    {
        t.execute("UPDATE assets SET kind='indexing' WHERE kind='original' AND (lower(name) LIKE '%.xlsx' OR lower(name) LIKE '%.xlsm' OR lower(name) LIKE '%.xls')", [])?;
    }
    t.commit()?;
    Ok(())
}

// Commit small batches outside the chat connection. Incomplete jobs restart from the original.
pub struct Worker {
    media: mpsc::Sender<()>,
    wake: Option<mpsc::Sender<()>>,
    pub finished: mpsc::Receiver<()>,
    handle: Option<thread::JoinHandle<()>>,
}
impl Worker {
    pub fn start(path: PathBuf) -> Result<Self> {
        let db = Connection::open(&path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        let (tx, rx) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let media = crate::media::start(path, done.clone())?;
        let notify_media = media.clone();
        let handle = thread::spawn(move || {
            while rx.recv().is_ok() {
                while let Ok(id) = db.query_row(
                    "SELECT id FROM assets WHERE kind='indexing' ORDER BY id LIMIT 1",
                    [],
                    |r| r.get::<_, i64>(0),
                ) {
                    let result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(&db, id)));
                    if !matches!(result, Ok(Ok(()))) && unavailable(&db, id).is_err() {
                        break;
                    }
                    if matches!(result, Ok(Ok(()))) {
                        let _ = notify_media.send(());
                    }
                    if done.send(()).is_err() {
                        return;
                    }
                }
            }
        });
        let worker = Self {
            media,
            wake: Some(tx),
            finished,
            handle: Some(handle),
        };
        worker.queue()?;
        Ok(worker)
    }
    pub fn queue(&self) -> Result<()> {
        self.media.send(())?;
        self.wake
            .as_ref()
            .context("closed")?
            .send(())
            .context("reader unavailable")
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.wake.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
pub fn unavailable(db: &Connection, id: i64) -> Result<()> {
    let t = db.unchecked_transaction()?;
    t.execute("DELETE FROM passages WHERE asset=?1", [id])?;
    t.execute(
        "UPDATE assets SET kind='original',content='' WHERE id=?1 AND kind='indexing'",
        [id],
    )?;
    t.commit()?;
    Ok(())
}
pub fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}
struct Splitter<'a> {
    db: &'a Connection,
    id: i64,
    part: i64,
    line: i64,

    buffer: Vec<(i64, i64, String)>,
}
impl Splitter<'_> {
    fn flush(&mut self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare("INSERT INTO passages VALUES(?1,?2,?3,?4,?5,?6)")?;
            let start = self.part - self.buffer.len() as i64;
            for (i, (page, line, body)) in self.buffer.drain(..).enumerate() {
                stmt.execute(params![
                    self.id,
                    start + i as i64 + 1,
                    page,
                    line,
                    body,
                    fold(&body)
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
    fn push(&mut self, mut text: &str, page: i64) -> Result<()> {
        ensure!(!text.contains('\0'), "binary");
        while !text.is_empty() {
            let end = text.char_indices().nth(1600).map_or(text.len(), |(i, _)| {
                text[..i]
                    .rfind('\n')
                    .filter(|&n| n > i / 2)
                    .map_or(i, |n| n + 1)
            });
            let (body, rest) = text.split_at(end);
            text = rest;

            if !body.trim().is_empty() {
                self.part += 1;
                self.buffer.push((page, self.line, body.to_owned()));
                if self.buffer.len() == 64 {
                    self.flush()?;
                }
            }
            self.line += body.bytes().filter(|&b| b == b'\n').count() as i64;
        }
        Ok(())
    }
}
pub fn source_text(db: &Connection, id: i64, text: &str) -> Result<()> {
    db.execute("DELETE FROM passages WHERE asset=?", [id])?;
    let mut splitter = Splitter {
        db,
        id,
        part: 0,
        line: 1,
        buffer: Vec::new(),
    };
    splitter.push(text, 0)?;
    ensure!(splitter.part > 0, "no text");
    splitter.flush()?;
    let tx = db.unchecked_transaction()?;
    if tx.execute(
        "UPDATE assets SET kind='text',sections=? WHERE id=? AND kind='processing'",
        params![splitter.part, id],
    )? == 0
    {
        tx.execute("DELETE FROM passages WHERE asset=?", [id])?;
    } else {
        tx.execute("UPDATE source_tasks SET state='review' WHERE asset=?", [id])?;
    }
    tx.commit()?;
    Ok(())
}
pub fn build(db: &Connection, id: i64) -> Result<()> {
    db.execute("DELETE FROM passages WHERE asset=?1", [id])?;
    let mut splitter = Splitter {
        db,
        id,
        part: 0,
        line: 1,

        buffer: Vec::new(),
    };
    let mut stmt =
        db.prepare("SELECT idx,data FROM parts WHERE asset=?1 AND idx>?2 ORDER BY idx LIMIT 1")?;
    let mut idx = 0;
    let mut bytes = Vec::new();
    let mut binary = false;
    let mut archive = false;
    let mut seen = 0;
    use rusqlite::OptionalExtension;
    while let Some((i, part)) = stmt
        .query_row(params![id, idx], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .optional()?
    {
        bytes.extend_from_slice(&part);
        if seen < 40 {
            seen += part.len();
            archive = bytes.starts_with(b"<!doctype html><!--pa-mineru-v1-->");
            binary = archive
                || bytes.starts_with(b"%PDF-")
                || bytes.starts_with(b"PK\x03\x04")
                || bytes.starts_with(crate::workbook::OLE)
                || image::guess_format(&bytes).is_ok();
        }
        idx = i;
        if binary || bytes.len() < 192 * 1024 {
            continue;
        }
        let n = match std::str::from_utf8(&bytes) {
            Ok(s) => s.len(),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(e) => return Err(e.into()),
        };
        splitter.push(std::str::from_utf8(&bytes[..n])?, 0)?;
        bytes.drain(..n);
    }
    let mut pages = 0;
    let mut kind = "text";
    if archive {
        // Only the searchable text goes to passages. Keep data URIs out of model context.
        let doc = std::str::from_utf8(&bytes)?;
        let (_, index) = doc.rsplit_once("<!--pa-text:").context("archive index")?;
        let (encoded, _) = index.split_once("-->").context("truncated index")?;
        splitter.push(std::str::from_utf8(&STANDARD.decode(encoded)?)?, 0)?;
    } else if binary && bytes.starts_with(b"%PDF-") {
        let pdf = lopdf::Document::load_mem(&bytes)?;
        drop(bytes);
        let numbers = pdf.get_pages().into_keys().collect::<Vec<_>>();
        pages = numbers.len();
        db.execute(
            "UPDATE assets SET pages=?2 WHERE id=?1",
            params![id, pages as i64],
        )?;
        for page in numbers {
            if let Ok(body) = pdf.extract_text(&[page]) {
                splitter.push(&body, page as i64)?;
            }
        }
    } else if bytes.starts_with(b"PK\x03\x04") {
        if zip::ZipArchive::new(std::io::Cursor::new(&bytes))?
            .index_for_name("xl/workbook.xml")
            .is_some()
        {
            crate::workbook::read(&bytes, |s| splitter.push(s, 0))?;
        } else {
            crate::materials::docx(&bytes, |s| splitter.push(s, 0))?;
        }
    } else if bytes.starts_with(crate::workbook::OLE) {
        crate::workbook::read(&bytes, |s| splitter.push(s, 0))?;
    } else if binary {
        let (k, body) = crate::materials::extract(&bytes).context("no text")?;
        kind = k;
        splitter.push(&body, 0)?;
    } else {
        splitter.push(std::str::from_utf8(&bytes)?, 0)?;
    }
    ensure!(kind != "text" || splitter.part > 0, "empty");
    splitter.flush()?;
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "UPDATE assets SET kind=?2,content=?5,sections=?3,pages=?4 WHERE id=?1 AND kind='indexing'",
        params![
            id,
            kind,
            splitter.part,
            pages as i64,
            if archive { "mineru" } else { "" }
        ],
    )?;
    if splitter.part > 0
        && let Ok(project) = tx.query_row(
            "SELECT project FROM assets WHERE id=? AND room IS NULL AND kind='text'",
            [id],
            |r| r.get::<_, i64>(0),
        )
        && crate::discovery::allowed(&tx, project)
    {
        tx.execute(
            "INSERT OR IGNORE INTO source_tasks(asset,source,state) VALUES(?,'document','review')",
            [id],
        )?;
    }
    tx.commit()?;
    Ok(())
}
