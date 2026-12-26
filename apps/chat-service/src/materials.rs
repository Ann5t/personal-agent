use crate::store::Store;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::OptionalExtension;
use rusqlite::params;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{BufReader, Cursor};

pub(crate) fn docx(data: &[u8], mut emit: impl FnMut(&str) -> Result<()>) -> Result<()> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data))?;
    let mut reader =
        quick_xml::Reader::from_reader(BufReader::new(zip.by_name("word/document.xml")?));
    let mut buf = Vec::new();
    let mut out = String::new();
    loop {
        use quick_xml::events::Event;
        match reader.read_event_into(&mut buf)? {
            Event::Text(t) => out.push_str(&t.decode()?),
            Event::End(e) if e.local_name().as_ref() == b"p" => out.push('\n'),
            Event::GeneralRef(r) => {
                out.push_str(&quick_xml::escape::unescape(&format!("&{};", r.decode()?))?)
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
        if out.len() >= 65536 {
            emit(&out)?;
            out.clear();
        }
    }
    emit(&out)
}
pub(crate) fn extract(data: &[u8]) -> Option<(&'static str, String)> {
    if let Ok(format) = image::guess_format(data) {
        if !matches!(
            format,
            image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP
        ) {
            return None;
        }
        image::load_from_memory_with_format(data, format).ok()?;
        return Some((format.to_mime_type(), String::new()));
    }
    let text = std::str::from_utf8(data).ok()?.to_owned();
    if text.contains('\0') || text.trim().is_empty() {
        return None;
    }
    Some(("text", text))
}

impl Store {
    pub fn project_select(&mut self, id: i64, name: &str) -> Result<()> {
        let tx = self.db.transaction()?;
        let project = if id < 0 {
            crate::projects::create(&tx, name)?
        } else {
            ensure!(crate::projects::active(&tx, id)?, "unknown project");
            id
        };
        tx.execute("UPDATE focus SET id=0,project=?1", [project])?;
        tx.commit()?;
        self.active = 0;
        self.project = project;
        Ok(())
    }
    pub fn library(&self) -> Result<Value> {
        let mut stmt = self
            .db
            .prepare("SELECT id,name FROM projects ORDER BY id")?;
        let projects = stmt
            .query_map([], |r| {
                Ok(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt = self.db.prepare(
            "WITH numbered AS (
                SELECT seq,row_number() OVER(ORDER BY seq) ordinal FROM turns
                WHERE room=?2 AND EXISTS(SELECT 1 FROM assets WHERE room=?2 AND turn IS NOT NULL))
             SELECT a.id, a.name, a.kind, a.room IS NULL, a.turn IS NULL AND a.room IS NOT NULL,
                    a.bytes, a.pages, coalesce(c.running,0), coalesce(c.status,''), c.html IS NOT NULL,
                    s.state, s.notes, (SELECT json_group_array(idx) FROM seen_notes WHERE asset=a.id),
                    CASE WHEN a.room IS NULL AND u.digest IS NOT NULL THEN
                      (SELECT count(*) FROM uploads u2 JOIN assets b ON b.id=u2.asset
                       WHERE u2.digest=u.digest AND b.project=a.project AND b.room IS NULL AND b.kind!='loading')
                    ELSE 1 END, s.source,
                    a.room IS NOT NULL AND a.turn IS NOT NULL AND u.digest IS NOT NULL AND EXISTS(
                      SELECT 1 FROM uploads u2 JOIN assets b ON b.id=u2.asset WHERE u2.digest=u.digest
                        AND b.project=a.project AND b.room IS NULL AND b.kind!='loading'),
                    numbered.ordinal,
                    (SELECT coalesce(rt.label,tt.label,'主服务') FROM calculations c LEFT JOIN turn_targets tt ON tt.turn=c.turn
                     LEFT JOIN run_routes rt ON rt.run=c.id
                     WHERE c.turn=a.turn AND c.asset=a.id)
             FROM assets a LEFT JOIN source_tasks s ON s.asset=a.id
             LEFT JOIN conversions c ON c.pdf=a.id LEFT JOIN uploads u ON u.asset=a.id
             LEFT JOIN numbered ON numbered.seq=a.turn AND a.room=?2
             WHERE a.project=?1 AND (a.room IS NULL OR a.room=?2)
               AND (a.turn IS NOT NULL OR NOT EXISTS(SELECT 1 FROM drafts_owner WHERE asset=a.id AND device!=?3))
               AND NOT EXISTS(SELECT 1 FROM reply_files WHERE asset=a.id)
               AND a.kind!='loading' AND a.id NOT IN (SELECT asset FROM repeated_material)
             ORDER BY a.id DESC",
        )?;
        let mut files = stmt.query_map(params![self.project, self.active, self.device], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?,
                "shared": r.get::<_, bool>(3)?, "pending": r.get::<_, bool>(4)?,
                "bytes": r.get::<_, i64>(5)?, "pages": r.get::<_, i64>(6)?,
                "parsing": r.get::<_, bool>(7)?, "conversion": r.get::<_, String>(8)?,
                "converted": r.get::<_, bool>(9)?, "state": r.get::<_, Option<String>>(10)?,
                "notes": r.get::<_, Option<String>>(11)?.and_then(|s| serde_json::from_str::<Value>(&s).ok()),
                "seen": r.get::<_, String>(12).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()),
                "copies": r.get::<_, i64>(13)?, "source": r.get::<_, Option<String>>(14)?,
                "in_project": r.get::<_, bool>(15)?, "ordinal":r.get::<_,Option<i64>>(16)?,
                "generated_by": r.get::<_,Option<String>>(17)?
            }))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        crate::media::resolve(&mut files);
        let versions = crate::versions::visible(&self.db, self.active, self.project)?;
        for file in &mut files {
            if let Some(v) = file["id"].as_i64().and_then(|id| versions.get(&id)) {
                file["version"] = v.clone();
            }
        }
        let suggestion =
            crate::versions::suggestions(&self.db, self.project, self.active, &mut files)?;
        let missing = crate::versions::missing(&self.db, self.active)?;
        Ok(
            json!({"event":"library","room":self.active,"missing_pin":missing,"suggestion":suggestion,
            "project":self.project,"projects":projects,"files":files}),
        )
    }
    pub fn upload(&self, name: &str, shared: bool) -> Result<i64> {
        ensure!(
            !name.is_empty() && !name.contains(['/', '\\']) && (!shared || self.project != 0),
            "invalid destination"
        );
        // A removed file must never redirect historical citations to a later upload.
        self.db
            .execute("INSERT INTO material_ids DEFAULT VALUES", [])?;
        self.db.execute(
            "INSERT INTO assets(id,project,room,name) VALUES(last_insert_rowid(),?1,?2,?3)",
            params![self.project, (!shared).then_some(self.active), name],
        )?;
        let id = self.db.last_insert_rowid();
        if !shared {
            self.db.execute(
                "INSERT INTO drafts_owner VALUES(?1,?2)",
                params![id, self.device],
            )?;
        }
        Ok(id)
    }
    pub fn resume(&self, name: &str, shared: bool, digest: &str) -> Result<(i64, i64)> {
        ensure!(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid digest"
        );
        let digest = digest.to_ascii_lowercase();
        // A previous attachment may still be committing its index on another
        // connection. Reserve the write before checking the destination so we
        // wait for the indexer instead of trying to upgrade a stale WAL snapshot.
        let tx = crate::store::immediate(&self.db)?;
        self.check_destination(shared)?;
        let found=tx.query_row(
            "SELECT a.id FROM uploads u JOIN assets a ON a.id=u.asset
             WHERE u.device=?1 AND u.digest=?2 AND a.project=?3 AND a.room IS ?4 AND a.name=?5 AND a.kind='loading'",
            params![self.device,digest,self.project,(!shared).then_some(self.active),name],
            |r|r.get::<_,i64>(0)).optional()?;
        let id = if let Some(id) = found {
            id
        } else {
            let id = self.upload(name, shared)?;
            tx.execute(
                "INSERT INTO uploads VALUES(?1,?2,?3)",
                params![id, self.device, digest],
            )?;
            id
        };
        let offset = tx.query_row(
            "SELECT coalesce(sum(length(data)),0) FROM parts WHERE asset=?1",
            [id],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok((id, offset))
    }
    fn check_destination(&self, shared: bool) -> Result<()> {
        ensure!(
            crate::projects::active(&self.db, self.project)?
                && (shared || self.active == 0 || self.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM rooms WHERE id=? AND project=? AND folder='inbox')",
                    [self.active, self.project], |r| r.get::<_, bool>(0),
                )?),
            "upload destination changed"
        );
        Ok(())
    }

    // A view's upload slot only tracks transport progress. A second device
    // can remove the destination between two acknowledgements.
    pub fn append_upload(&self, id: i64, bytes: &[u8]) -> Result<()> {
        let tx = crate::store::immediate(&self.db)?;
        self.check_upload(id)?;
        self.append(id, bytes)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn check_upload(&self, id: i64) -> Result<()> {
        let shared = self
            .db
            .query_row(
                "SELECT a.room IS NULL FROM assets a JOIN uploads u ON u.asset=a.id
                 WHERE a.id=?1 AND a.kind='loading' AND a.turn IS NULL AND u.device=?2
                   AND a.project=?3 AND (a.room IS NULL OR (a.room=?4 AND EXISTS(
                       SELECT 1 FROM drafts_owner WHERE asset=a.id AND device=?2)))
                   AND NOT EXISTS(SELECT 1 FROM devices WHERE id=?2 AND revoked)",
                params![id, self.device, self.project, self.active],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .context("upload destination changed")?;
        self.check_destination(shared)
    }

    // Local staging (e.g. a project link) does not create a resumable upload.
    pub fn append(&self, id: i64, bytes: &[u8]) -> Result<()> {
        ensure!(
            self.db.execute(
                "INSERT INTO parts(asset,data) SELECT id,?2 FROM assets
                 WHERE id=?1 AND kind='loading' AND turn IS NULL
                   AND NOT EXISTS(SELECT 1 FROM uploads WHERE asset=?1 AND device!=?3)",
                params![id, bytes, self.device],
            )? == 1,
            "upload destination changed"
        );
        Ok(())
    }

    // Abort only the original transfer, even after navigating away. A late
    // abort must never remove a finished attachment or a matching shared copy.
    pub fn cancel_upload(&self, id: i64) -> Result<()> {
        let tx = crate::store::immediate(&self.db)?;
        if tx.execute(
            "DELETE FROM assets WHERE id=?1 AND kind='loading' AND turn IS NULL
             AND EXISTS(SELECT 1 FROM uploads WHERE asset=?1 AND device=?2)",
            params![id, self.device],
        )? == 1
        {
            tx.execute("DELETE FROM parts WHERE asset=?", [id])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn chunks(&self, id: i64, mut f: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        ensure!(self.db.query_row("SELECT EXISTS(SELECT 1 FROM assets WHERE id=?1 AND project=?2 AND (room IS NULL OR room=?3) AND (turn IS NOT NULL OR NOT EXISTS(SELECT 1 FROM drafts_owner WHERE asset=assets.id AND device!=?4)))",params![id,self.project,self.active,self.device],|r|r.get::<_,bool>(0))?,"wrong scope");
        let mut stmt = self
            .db
            .prepare("SELECT data FROM parts WHERE asset=?1 ORDER BY idx")?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            f(row.get_ref(0)?.as_blob()?)?;
        }
        Ok(())
    }
    pub(crate) fn bytes(&self, id: i64) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        self.chunks(id, |b| {
            data.extend_from_slice(b);
            Ok(())
        })?;
        Ok(data)
    }
    fn content_digest(&self, id: i64) -> Result<String> {
        let mut hash = Sha256::new();
        self.chunks(id, |chunk| {
            hash.update(chunk);
            Ok(())
        })?;
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }
    // Copy only a sent attachment in this conversation, including an exported
    // calculation. Moving the conversation later must not move the shared copy.
    pub fn save_to_project(&self, id: i64, expected: i64) -> Result<Option<String>> {
        ensure!(
            expected > 0 && expected == self.project && self.active > 0,
            "project changed"
        );
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        self.copy_attachment(tx, id, expected)
    }
    pub(crate) fn copy_attachment(
        &self,
        tx: rusqlite::Transaction<'_>,
        id: i64,
        expected: i64,
    ) -> Result<Option<String>> {
        let (name, size, digest) = tx.query_row(
            "SELECT a.name,a.bytes,u.digest FROM assets a JOIN rooms r ON r.id=a.room
             JOIN turns t ON t.seq=a.turn AND t.room=r.id LEFT JOIN uploads u ON u.asset=a.id
             WHERE a.id=? AND a.project=? AND a.room=? AND r.project=a.project AND r.folder='inbox'
             AND a.kind IN ('text','original') AND t.state!='running'",
            params![id, expected, self.active],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )?;
        let digest = match digest {
            Some(digest) => digest,
            None => {
                let value = self.content_digest(id)?;
                tx.execute(
                    "INSERT INTO uploads VALUES(?,?,?)",
                    params![id, self.device, value],
                )?;
                value
            }
        };
        let new = self.upload(&name, true)?;
        tx.execute(
            "INSERT INTO uploads VALUES(?,?,?)",
            params![new, self.device, digest],
        )?;
        Self::finish_staged(tx, new, size, Some(id))
    }
    pub fn finish_upload(&self, id: i64, expected: i64) -> Result<Option<String>> {
        let size: i64 = self.db.query_row(
            "SELECT coalesce(sum(length(data)),0) FROM parts WHERE asset=?1",
            [id],
            |r| r.get(0),
        )?;
        ensure!(size == expected, "incomplete transfer");
        let digest = self
            .db
            .query_row("SELECT digest FROM uploads WHERE asset=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        if let Some(expected_digest) = &digest {
            ensure!(
                self.content_digest(id)? == *expected_digest,
                "content changed"
            );
        }
        // Serialize commits after verifying bytes, even when two devices uploaded concurrently.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if digest.is_some() {
            self.check_upload(id)?;
        }
        Self::finish_staged(tx, id, size, None)
    }
    fn finish_staged(
        tx: rusqlite::Transaction<'_>,
        id: i64,
        size: i64,
        copy: Option<i64>,
    ) -> Result<Option<String>> {
        let (name, shared): (String, bool) = tx.query_row(
            "SELECT name,room IS NULL FROM assets WHERE id=? AND kind='loading'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if shared
            && let Some(existing) = tx
                .query_row(
                    "SELECT a.name FROM uploads u JOIN assets a ON a.id=u.asset
             WHERE u.digest=(SELECT digest FROM uploads WHERE asset=?1)
               AND a.project=(SELECT project FROM assets WHERE id=?1)
               AND a.room IS NULL AND a.kind!='loading'
             ORDER BY (a.kind='text') DESC,a.id LIMIT 1",
                    [id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
        {
            tx.execute("DELETE FROM parts WHERE asset=?", [id])?;
            tx.execute("DELETE FROM assets WHERE id=? AND kind='loading'", [id])?;
            tx.commit()?;
            return Ok(Some(existing));
        }
        if let Some(from) = copy {
            tx.execute(
                "INSERT INTO parts(asset,data) SELECT ?,data FROM parts WHERE asset=? ORDER BY idx",
                [id, from],
            )?;
        }
        let kind = if shared && crate::media::audio(&name) {
            crate::media::enqueue(&tx, id, "audio")?;
            "processing"
        } else {
            "indexing"
        };
        tx.execute(
            "UPDATE assets SET kind=?,bytes=? WHERE id=?",
            params![kind, size, id],
        )?;
        tx.commit()?;
        Ok(None)
    }
    // Caller resolves access against the requesting view or running turn first.
    pub(crate) fn pdf_image(&self, id: i64, page: i64) -> Result<Vec<u8>> {
        use std::io::Write;
        let mut pdf = tempfile::NamedTempFile::new()?;
        let mut stmt = self
            .db
            .prepare("SELECT data FROM parts WHERE asset=?1 ORDER BY idx")?;
        let mut rows = stmt.query([id])?;
        while let Some(r) = rows.next()? {
            pdf.write_all(r.get_ref(0)?.as_blob()?)?;
        }
        pdf.flush()?;
        ensure!(pdf.as_file().metadata()?.len() > 0, "missing PDF bytes");
        let page = page.to_string();
        let output = std::process::Command::new("pdftoppm")
            .env_remove("MINERU_TOKEN")
            .args([
                "-f",
                &page,
                "-l",
                &page,
                "-singlefile",
                "-scale-to",
                "1800",
                "-png",
            ])
            .arg(pdf.path())
            .output()?;
        ensure!(
            output.status.success() && output.stdout.starts_with(b"\x89PNG"),
            "render failed"
        );
        Ok(output.stdout)
    }

    pub(crate) fn figure(&self, id: i64, number: usize) -> Result<String> {
        ensure!(number > 0, "figure index");
        let raw = self.bytes(id)?;
        let (mime, data) = std::str::from_utf8(&raw)?
            .split("<img src=\"data:image/")
            .nth(number)
            .and_then(|s| s.split_once('"'))
            .and_then(|(s, _)| s.split_once(";base64,"))
            .context("missing figure")?;
        ensure!(
            matches!(mime, "jpeg" | "png" | "webp" | "gif"),
            "invalid image"
        );
        Ok(format!("data:image/{mime};base64,{data}"))
    }

    fn original_page(&self, id: i64, line: i64) -> Result<Option<(i64, i64, i64)>> {
        Ok(self
            .db
            .query_row(
                "SELECT a.id,r.page,r.center FROM conversions c JOIN assets a ON a.id=c.pdf
             JOIN assets h ON h.id=c.html JOIN citation_regions r ON r.html=h.id
             WHERE h.id=?1 AND a.project=?2 AND h.project=?2
             AND a.room IS NULL AND h.room IS NULL AND h.content='mineru'
             AND ?3 BETWEEN r.first AND r.last AND r.page BETWEEN 1 AND a.pages
             ORDER BY r.first DESC LIMIT 1",
                params![id, self.project, line],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }
    fn caption_center(&self, id: i64, page: i64, label: &str) -> Result<Option<i64>> {
        let label = label.to_lowercase();
        let Some((kind, num)) = [
            ("table ", "table"),
            ("figure ", "figure"),
            ("表", "table"),
            ("图", "figure"),
            ("式", "tag"),
        ]
        .iter()
        .find_map(|(key, kind)| {
            let text = label
                .split_once(key)?
                .1
                .trim_start_matches([' ', '(', '（']);
            let number = text
                .split(|c: char| !c.is_ascii_digit() && c != '.')
                .next()?
                .trim_end_matches('.');
            (!number.is_empty()).then_some((*kind, number))
        }) else {
            return Ok(None);
        };
        let mut q=self.db.prepare("SELECT p.line,p.body,r.first,r.last,r.center FROM conversions c JOIN citation_regions r ON r.html=c.html JOIN passages p ON p.asset=r.html WHERE c.pdf=? AND r.page=? AND p.line<=r.last AND p.line+length(p.body)-length(replace(p.body,char(10),''))>=r.first")?;
        let mut rows = q.query(params![id, page])?;
        let mut found = None;
        while let Some(r) = rows.next()? {
            let (start, first, last) = (
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            );
            for (i, s) in r.get_ref(1)?.as_str()?.lines().enumerate() {
                if !(first..=last).contains(&(start + i as i64)) {
                    continue;
                }
                let s = s.to_lowercase().replace(' ', "");
                let matches = if kind == "tag" {
                    s.contains(&format!("\\tag{{{num}}}"))
                } else {
                    let local = if kind == "table" { "表" } else { "图" };
                    [kind, local].iter().any(|prefix| {
                        s.strip_prefix(&format!("{prefix}{num}"))
                            .is_some_and(|tail| {
                                !tail.starts_with('.')
                                    && !tail.starts_with(|c: char| c.is_ascii_digit())
                            })
                    })
                };
                if matches {
                    let center = r.get(4)?;
                    if found.is_some_and(|v| v != center) {
                        return Ok(None);
                    }
                    found = Some(center);
                }
            }
        }
        Ok(found)
    }
    pub fn open_reference(&self, id: i64, loc: &str) -> Result<Value> {
        if let Some(idx) = loc.strip_prefix("note:") {
            return crate::discovery::notes::compare_note(&self.db, self.project, id, idx.parse()?);
        }
        let (loc, label) = loc.split_once('|').unwrap_or((loc, ""));
        let archived = loc.starts_with("~@");
        let loc = loc.strip_prefix('~').unwrap_or(loc);
        let Some((seq, line)) = loc.strip_prefix('@').and_then(|s| s.split_once(':')) else {
            return self.preview(id, loc);
        };
        let n = line.parse::<i64>()?;
        if let Some(view) =
            crate::discovery::notes::evidence(&self.db, self.active, seq.parse()?, id, n)?
        {
            return Ok(view);
        }
        let mut preview = self.preview(id, line)?;
        if preview["pages"].as_i64().unwrap_or_default() > 0
            && let Ok(Some(center)) = self.caption_center(id, n, label)
        {
            preview["focus"] = json!(center);
        }
        if self.db.query_row(
            "SELECT content='mineru' FROM assets WHERE id=?1",
            [id],
            |r| r.get::<_, bool>(0),
        )? && let Some(first) = preview["text"].as_str().and_then(|s| s.lines().next())
            && let Some((_, tail)) = first.split_once("[图 ")
            && let Some((num, _)) = tail.split_once(']')
            && let Ok(number) = num.parse::<usize>()
            && let Ok(uri) = self.figure(id, number)
            && let Some((_, data)) = uri.split_once(',')
            && let Ok(raw) = STANDARD.decode(data)
            && let Ok(img) = image::load_from_memory(&raw)
        {
            let pixels = img
                .thumbnail(img.width().min(1800), img.height().min(1800))
                .to_rgba8();
            preview["w"] = json!(pixels.width());
            preview["h"] = json!(pixels.height());
            preview["pixels"] = json!(STANDARD.encode(pixels.as_raw()));
            preview["position"] = json!(format!("内嵌图 {number} · 第 {n} 行"));
        }
        if preview.get("asset").is_some() && !self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM material_spans s JOIN turns t ON t.seq=s.turn WHERE s.turn=?1 AND t.room=?2 AND s.asset=?3 AND s.kind='position' AND ?4 BETWEEN s.first AND s.last)",
            params![seq.parse::<i64>()?,self.active,id,n],|r|r.get::<_,bool>(0))? {
            preview["warning"]=json!("本轮没有读取此位置的记录，请核对原文。");
            preview["text"]=json!(format!("本轮没有读取此位置的记录，请核对原文。\n{}",preview["text"].as_str().unwrap_or_default()));
        }
        if preview.get("asset").is_some()
            && let Some((pdf, page, center)) = self.original_page(id, n)?
        {
            if archived {
                preview["alternate"] = json!(loc);
                preview["alternate_id"] = json!(id);
                preview["alternate_title"] = json!(format!("PDF 第 {page} 页"));
            } else if let Ok(mut original) = self.preview(pdf, &page.to_string())
                && original.get("asset").is_some()
            {
                original["focus"] = json!(center);
                original["alternate"] = json!(format!("~{loc}"));
                original["alternate_id"] = json!(id);
                original["alternate_title"] = json!("解析原文");
                if let Some(warning) = preview.get("warning") {
                    original["warning"] = warning.clone();
                }
                return Ok(original);
            }
        }
        Ok(preview)
    }
    pub fn preview(&self, id: i64, loc: &str) -> Result<Value> {
        let (kind,count,pages,name):(String,i64,i64,String)=self.db.query_row(
           "SELECT kind,sections,pages,name FROM assets WHERE id=?1 AND project=?2 AND (room=?3 OR room IS NULL) AND (turn IS NOT NULL OR NOT EXISTS(SELECT 1 FROM drafts_owner WHERE asset=assets.id AND device!=?4))",
           params![id,self.project,self.active,self.device],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        if pages > 0 && kind != "indexing" {
            let page = if loc.is_empty() {
                1
            } else {
                loc.trim_start_matches('#').parse::<i64>()?
            };
            if !(1..=pages).contains(&page) {
                return Ok(
                    json!({"event":"preview","invalid":id,"text":format!("页码超出范围，请输入 1 到 {pages}。")}),
                );
            }
            if let Ok(data) = self.pdf_image(id, page) {
                let pixels = image::load_from_memory(&data)?.to_rgba8();
                return Ok(
                    json!({"event":"preview","asset":id,"pages":pages,"position":format!("第 {page}/{pages} 页 · {name}"),"part":page,"count":pages,"w":pixels.width(),"h":pixels.height(),"pixels":STANDARD.encode(pixels.as_raw())}),
                );
            }
            let mut stmt = self
                .db
                .prepare("SELECT body FROM passages WHERE asset=?1 AND page=?2 ORDER BY part")?;
            let body = stmt
                .query_map(params![id, page], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<String>>()?;
            let warning = if body.is_empty() {
                "该页未提取到文字，请查看原件。"
            } else {
                "仅显示提取文字，图表可能缺失。"
            };
            return Ok(
                json!({"event":"preview","asset":id,"pages":pages,"position":format!("第 {page}/{pages} 页 · {name}"),"part":page,"count":pages,"text":format!("原页渲染失败。{warning}\n{body}")}),
            );
        }
        if kind == "text" && count > 0 {
            let part = if let Some(n) = loc.strip_prefix('#') {
                n.parse::<i64>()
                    .ok()
                    .filter(|n| (1..=count).contains(n))
                    .context("invalid part")?
            } else if let Ok(n) = loc.trim().parse::<i64>() {
                self.db.query_row(
                        "SELECT coalesce((SELECT part FROM passages WHERE asset=?1 AND line<=?2
                            AND line + length(body)-length(replace(body,char(10),'')) - (substr(body,-1)=char(10)) >= ?2
                            ORDER BY part LIMIT 1),1)",
                        params![id, n],
                        |r| r.get(0),
                    )?
            } else {
                1
            };
            let (line, body): (i64, String) = self.db.query_row(
                "SELECT line,body FROM passages WHERE asset=?1 AND part=?2",
                params![id, part],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let (line, body) = if let Ok(n) = loc.trim().parse::<i64>() {
                let delta = n.saturating_sub(line);
                if delta < 0 || delta as usize >= body.lines().count() {
                    return Ok(
                        json!({"event":"preview","invalid":id,"text":"行号超出范围，或这一行没有可读内容。"}),
                    );
                } else {
                    (
                        n,
                        body.lines()
                            .skip(delta as usize)
                            .collect::<Vec<_>>()
                            .join("\n"),
                    )
                }
            } else {
                (line, body)
            };
            let body = crate::reader::numbered(&body, line);
            let label = format!("第 {line} 行起");
            return Ok(
                json!({"event":"preview","asset":id,"audio":crate::media::playable(&self.db,id)?,"pages":pages,"position":format!("{label} · {name}"),"part":part,"count":count,"text":body}),
            );
        }
        if kind.starts_with("image/")
            && let Ok(image) = image::load_from_memory(&self.bytes(id)?)
        {
            let pixels = image.thumbnail(1280, 960).to_rgba8();
            return Ok(
                json!({"event":"preview","w":pixels.width(),"h":pixels.height(),"pixels":STANDARD.encode(pixels.as_raw())}),
            );
        }
        let text = if kind == "indexing" {
            "正在解析，完成后可查看正文。"
        } else {
            "仅保存原件，请另存后查看。"
        };
        Ok(json!({"event":"preview","text":text}))
    }
    #[cfg(test)]
    pub fn discard(&mut self, id: i64) -> Result<()> {
        self.remove_material(id, 1)
    }

    // The user confirms the number of stored copies, never an unconstrained
    // digest deletion. A local draft and a transfer in progress are singletons.
    pub fn remove_material(&mut self, id: i64, expected: i64) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let digest: Option<String> = tx.query_row(
            "SELECT CASE WHEN room IS NULL AND kind!='loading' THEN u.digest END
             FROM assets a LEFT JOIN uploads u ON u.asset=a.id
             WHERE a.id=?1 AND a.project=?2 AND (room=?3 OR room IS NULL)
             AND turn IS NULL AND NOT EXISTS(SELECT 1 FROM drafts_owner WHERE asset=a.id AND device!=?4)
             AND NOT EXISTS(SELECT 1 FROM reply_files WHERE asset=a.id)
             AND (kind!='loading' OR u.device=?4 OR u.device IS NULL)",
            params![id, self.project, self.active, self.device], |r| r.get(0)
        )?;
        let ids = if let Some(hash) = digest {
            tx.prepare(
                "SELECT a.id FROM assets a JOIN uploads u ON u.asset=a.id
                        WHERE project=? AND room IS NULL AND kind!='loading' AND u.digest=?",
            )?
            .query_map(params![self.project, hash], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            vec![id]
        };
        ensure!(
            ids.contains(&id) && expected == ids.len() as i64,
            "copies changed"
        );
        let mut conversions = Vec::new();
        for asset in ids {
            if let Some(running) = tx
                .query_row(
                    "SELECT running FROM conversions WHERE pdf=?",
                    [asset],
                    |r| r.get::<_, bool>(0),
                )
                .optional()?
            {
                ensure!(!running, "conversion is running");
                conversions.push(asset);
            }
            crate::lifecycle::forget_material(&tx, self.project, asset)?;
            ensure!(
                tx.execute(
                    "DELETE FROM assets WHERE id=? AND turn IS NULL AND kind!='indexing'",
                    [asset]
                )? == 1,
                "not removable"
            );
            tx.execute("DELETE FROM passages WHERE asset=?", [asset])?;
            tx.execute("DELETE FROM parts WHERE asset=?", [asset])?;
        }
        tx.commit()?;
        if let Some(dir) = self
            .db
            .path()
            .and_then(|p| std::path::Path::new(p).parent())
        {
            for asset in conversions {
                let _ = std::fs::remove_dir_all(dir.join("mineru").join(asset.to_string()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn add(s: &Store, name: &str, shared: bool, data: &[u8]) -> Result<i64> {
        let id = s.upload(name, shared)?;
        for chunk in data.chunks(11) {
            s.append(id, chunk)?;
        }
        s.finish_upload(id, data.len() as i64)?;
        if crate::ingest::build(&s.db, id).is_err() {
            crate::ingest::unavailable(&s.db, id)?;
        }
        Ok(id)
    }
    #[test]
    fn mapped_citations_require_the_original_project_and_asset() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "optics")?;
        let id = add(&s, "same.pdf", true, b"%PDF-fixture")?;
        let other = add(&s, "same.pdf", true, b"not a pdf")?;
        assert!(crate::mineru::submit(&s.db, s.project, other).is_err());
        assert!(crate::mineru::submit(&s.db, s.project + 1, id).is_err());
        for _ in 0..2 {
            crate::mineru::submit(&s.db, s.project, id)?;
        }
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM conversions", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        s.db.execute("UPDATE assets SET pages=228 WHERE id=?", [id])?;
        let index = STANDARD.encode(
            "【PDF 原页 39】\nidentical\n【PDF 原页 218】\nidentical\n【PDF 原页 900】\ninvalid",
        );
        let body = format!("<!doctype html><!--pa-mineru-v1--><!--pa-text:{index}-->");
        let html = add(&s, "converted.html", true, body.as_bytes())?;
        s.db.execute(
            "UPDATE conversions SET html=?,running=0 WHERE pdf=?",
            params![html, id],
        )?;
        s.db.execute(
            "INSERT INTO citation_regions VALUES(?1,2,2,39,200),(?1,4,4,218,700),(?1,6,6,900,200)",
            [html],
        )?;
        assert_eq!(s.original_page(html, 2)?, Some((id, 39, 200)));
        assert_eq!(s.original_page(html, 4)?, Some((id, 218, 700)));
        assert_eq!(s.original_page(html, 6)?, None);
        let project = s.project;
        s.project_select(-1, "other")?;
        assert_eq!(s.original_page(html, 4)?, None);
        s.project_select(project, "")?;
        s.discard(id)?;
        assert_eq!(s.original_page(html, 4)?, None);
        assert_eq!(s.preview(html, "4")?["asset"], html);
        Ok(())
    }

    #[test]
    fn project_image_reads_have_their_own_coordinates_and_expire_with_the_original() -> Result<()> {
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2).write_to(&mut png, image::ImageFormat::Png)?;
        let pixels = STANDARD.encode(png.get_ref());
        let text = STANDARD.encode("first\n[图 1] sample");
        let html = format!(
            "<!doctype html><!--pa-mineru-v1--><img src=\"data:image/png;base64,{pixels}\"><!--pa-text:{text}-->"
        );
        for (name, data, kind, part) in [
            ("image.png", png.get_ref().as_slice(), "tile", 0),
            ("tile.png", png.get_ref().as_slice(), "tile", 1),
            ("paper.html", html.as_bytes(), "figure", -1),
        ] {
            let dir = tempfile::tempdir()?;
            let mut s = Store::open(dir.path())?;
            s.project_select(-1, "图片")?;
            let id = add(&s, name, true, data)?;
            let t = s.begin("thread", "只看图")?;
            let room = s.active;
            let read = |part| s.read_for_turn(room, &json!({"asset":id,"part":part}), Some(t));
            assert!(!read(if part < 0 { -2 } else { 42 }).is_ok_and(|v| v.len() == 2));
            assert_eq!(
                s.db.query_row("SELECT count(*) FROM material_spans", [], |r| r
                    .get::<_, i64>(0))?,
                0
            );
            assert_eq!(read(part)?[1]["type"], "inputImage");
            assert!(s.db.query_row("SELECT EXISTS(SELECT 1 FROM material_spans WHERE turn=?1 AND asset=?2 AND kind=?3 AND first=?4 AND last=?4)
                AND EXISTS(SELECT 1 FROM history_events WHERE turn=?1 AND kind='material' AND ref=?2)
                AND EXISTS(SELECT 1 FROM change_inputs WHERE turn=?1 AND kind='asset' AND source=?2)",
                params![t,id,kind,i64::from(part).abs()],|r|r.get::<_,bool>(0))?);
            if part < 0 {
                assert!(s.open_reference(id, &format!("@{t}:1"))?["warning"].is_string());
            }
            s.finish(t, "看到图片", "complete")?;
            crate::recall::bind(&s.db, room, "remote")?;
            s.remove_material(id, 1)?;
            assert!(!crate::recall::valid(&s.db, room, "remote")?);
            assert!(s.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM stale_personal WHERE turn=?)",
                [t],
                |r| r.get::<_, bool>(0)
            )?);
        }
        Ok(())
    }
    #[test]
    fn offline_html_keeps_images_out_of_search_and_respects_scope() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "papers")?;
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2).write_to(&mut png, image::ImageFormat::Png)?;
        let pixels = STANDARD.encode(png.into_inner());
        let text = STANDARD.encode("first\n[图 1] sample");
        let html = format!(
            "<!doctype html><!--pa-mineru-v1--><img src=\"data:image/png;base64,{pixels}\"><!--pa-text:{text}-->"
        );
        let id = add(&s, "paper.html", true, html.as_bytes())?;
        let seq = s.begin("thread", "question")?;
        let result = s.read_for_turn(s.active, &json!({"asset":id,"query":"sample"}), Some(seq))?;
        assert!(result[0]["text"].as_str().unwrap().contains("2 | [图 1]"));
        assert!(!result[0]["text"].as_str().unwrap().contains("base64"));
        let figure = json!({"asset":id,"part":-1});
        assert_eq!(s.read_material(s.active, &figure)?[1]["type"], "inputImage");
        assert_eq!(s.open_reference(id, &format!("@{seq}:2"))?["w"], 2);
        s.project_select(-1, "other")?;
        s.begin("other", "question")?;
        assert!(s.read_material(s.active, &figure).is_err());
        Ok(())
    }
    #[test]
    fn duplicate_shared_bytes_survive_restart_without_crossing_scope() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "春游")?;
        let project = s.project;
        let upload = |s: &Store, name: &str, bytes: &[u8], shared: bool| -> Result<i64> {
            let (id, _) = s.resume(
                name,
                shared,
                &Sha256::digest(bytes)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>(),
            )?;
            s.append(id, bytes)?;
            Ok(id)
        };
        s.device = "电脑".into();
        let original = upload(&s, "路线.txt", b"abc", true)?;
        s.device = "手机".into();
        let other = upload(&s, "副本.txt", b"abc", true)?;
        assert!(s.finish_upload(original, 3).is_err());
        s.device = "电脑".into();
        assert_eq!(s.finish_upload(original, 3)?, None);
        drop(s);
        let mut s = Store::open(dir.path())?;
        s.project_select(project, "")?;
        s.device = "手机".into();
        assert_eq!(s.finish_upload(other, 3)?.as_deref(), Some("路线.txt"));
        assert_eq!(s.bytes(original)?, b"abc");
        assert!(s.bytes(other).is_err());
        assert_eq!(s.library()?["files"].as_array().unwrap().len(), 1);
        // Previously persisted duplicates remain reachable by old citations only.
        let legacy = upload(&s, "历史副本.txt", b"abc", true)?;
        s.db.execute(
            "UPDATE assets SET kind='indexing',bytes=3 WHERE id=?",
            [legacy],
        )?;
        assert_eq!(s.bytes(legacy)?, b"abc");
        assert_eq!(s.library()?["files"].as_array().unwrap().len(), 1);
        let input = s.catalog("测试")?.1;
        let (_, entries) = input[0]["text"].as_str().unwrap().split_once('\n').unwrap();
        let files: Vec<serde_json::Value> = serde_json::from_str(entries)?;
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["asset"], original);
        let changed = upload(&s, "路线.txt", b"abd", true)?;
        assert_eq!(s.finish_upload(changed, 3)?, None);
        let local = upload(&s, "路线.txt", b"abc", false)?;
        assert_eq!(s.finish_upload(local, 3)?, None);
        s.project_select(-1, "别的项目")?;
        let separate = upload(&s, "路线.txt", b"abc", true)?;
        assert_eq!(s.finish_upload(separate, 3)?, None);
        assert!(s.remove_material(original, 2).is_err());
        s.project_select(project, "")?;
        s.db.execute(
            "UPDATE assets SET kind='text' WHERE id IN (?,?)",
            params![original, legacy],
        )?;
        let files = s.library()?;
        let row = files["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == original)
            .unwrap();
        assert_eq!(row["copies"], 2);
        assert!(s.discard(original).is_err());
        assert_eq!(s.bytes(original)?, b"abc");
        s.remove_material(original, 2)?;
        assert!(s.bytes(original).is_err());
        assert!(s.bytes(legacy).is_err());
        assert_eq!(s.bytes(local)?, b"abc");
        assert_eq!(s.bytes(changed)?, b"abd");
        s.project_select(
            s.db.query_row("SELECT project FROM assets WHERE id=?", [separate], |r| {
                r.get(0)
            })?,
            "",
        )?;
        assert_eq!(s.bytes(separate)?, b"abc");
        Ok(())
    }

    #[test]
    fn next_upload_waits_for_the_previous_index_commit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.device = "reader".into();
        s.project_select(-1, "资料")?;
        let worker = rusqlite::Connection::open(dir.path().join("chat.sqlite3"))?;
        worker.execute_batch("BEGIN IMMEDIATE")?;
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            worker.execute_batch("COMMIT")
        });
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let upload = s.resume("下一份.md", true, digest);
        release.join().unwrap()?;
        let (file, start) = upload?;
        assert_eq!(start, 0);
        s.append_upload(file, b"ab")?;
        assert_eq!(s.resume("下一份.md", true, digest)?, (file, 2));
        Ok(())
    }

    #[test]
    fn resume_by_content_and_scope_reject_same_length_corruption() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.device = "alpha".into();
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let (id, start) = s.resume("x", false, digest)?;
        assert_eq!(start, 0);
        s.append_upload(id, b"ab")?;
        drop(s);
        let mut s = Store::open(dir.path())?;
        s.device = "beta".into();
        let (other, start) = s.resume("x", false, digest)?;
        assert_ne!(other, id);
        assert_eq!(start, 0);
        s.append_upload(other, b"abd")?;
        assert!(s.finish_upload(other, 3).is_err());
        s.device = "alpha".into();
        assert_eq!(s.resume("x", false, digest)?, (id, 2));
        s.append_upload(id, b"c")?;
        s.finish_upload(id, 3)?;
        assert_eq!(s.bytes(id)?, b"abc");

        Ok(())
    }

    #[test]
    fn aborted_completed_and_abandoned_uploads_reject_more_blocks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.device = "alpha".into();
        let sha = crate::store::sha256_text("ab");
        let (id, _) = s.resume("attachment", false, &sha)?;
        s.append_upload(id, b"a")?;
        s.device = "beta".into();
        assert!(s.append_upload(id, b"b").is_err());
        s.cancel_upload(id)?;
        assert!(s.discard(id).is_err());
        s.device = "alpha".into();
        assert_eq!(s.bytes(id)?, b"a");
        s.discard(id)?;
        assert!(s.append_upload(id, b"b").is_err());
        let (fresh, offset) = s.resume("attachment", false, &sha)?;
        assert_ne!(fresh, id);
        assert_eq!(offset, 0);
        s.append_upload(fresh, b"ab")?;
        s.finish_upload(fresh, 2)?;
        s.cancel_upload(fresh)?;
        assert!(s.append_upload(fresh, b"c").is_err());
        assert!(s.append(fresh, b"c").is_err());
        assert_eq!(s.bytes(fresh)?, b"ab");
        let unfinished = s.upload("abandoned", false)?;
        s.append(unfinished, b"partial")?;
        s.db.execute("INSERT INTO parts(asset,data) VALUES(987654,x'41')", [])?;
        drop(s);
        let s = Store::open(dir.path())?;
        assert!(s.append(unfinished, b"tail").is_err());
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM parts WHERE asset!=?", [fresh], |r| {
                r.get::<_, i64>(0)
            })?,
            0
        );
        Ok(())
    }

    #[test]
    fn pending_and_shared_are_scoped_across_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "甲")?;
        let project = s.project;
        let shared = add(&s, "课程.md", true, "共享知识点".as_bytes())?;
        let personal = add(&s, "草稿.txt", false, "本次附件".as_bytes())?;
        let input = s.catalog("问题")?.1;
        assert!(!json!(input).to_string().contains("本次附件"));
        s.begin("first", "问题")?;
        let room = s.active;
        s.manage("open", 0, "")?;
        assert!(s.bytes(personal).is_err());
        let query = json!({"asset":shared,"query":"共享"});
        assert!(
            json!(s.read_material(room, &query)?)
                .to_string()
                .contains("共享知识点")
        );
        let second = s.begin("second", "问题")?;
        assert!(
            s.read_material(s.active, &json!({"asset":personal}))
                .is_err()
        );
        assert!(s.read_material(s.active, &query).is_ok());
        s.finish(second, "ok", "complete")?;
        s.project_select(-1, "乙")?;
        assert!(s.manage("open", room, "").is_err());
        assert!(s.index()?.iter().all(|entry| entry["project"] != s.project));
        assert!(s.bytes(shared).is_err());
        assert!(s.discard(shared).is_err());
        assert_eq!(s.catalog("hello")?.1.len(), 1);
        drop(s);
        let mut s = Store::open(dir.path())?;
        s.project_select(project, "")?;
        s.manage("open", room, "")?;
        assert_eq!(s.bytes(personal)?, "本次附件".as_bytes());
        assert_eq!(s.library()?["files"].as_array().unwrap().len(), 2);
        Ok(())
    }
    #[test]
    fn binary_roundtrip_and_incomplete_transfer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let s = Store::open(dir.path())?;
        let data = b"\x89PNG\r\n\x1a\n\0damaged";
        let file = add(&s, "file.png", false, data)?;
        assert_eq!(s.bytes(file)?, data);
        assert!(s.catalog("read")?.0.contains("未读取"));
        let id = s.upload("unfinished", false)?;
        s.append(id, b"partial")?;
        assert!(s.finish_upload(id, 123).is_err());
        drop(s);
        let s = Store::open(dir.path())?;
        assert!(s.bytes(id).is_err());
        assert_eq!(s.bytes(file)?, data);
        Ok(())
    }
    #[test]
    fn workbook_after_restart_keeps_sheet_and_cell_addresses() -> Result<()> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, doc) in [
            (
                "_rels/.rels",
                r#"<Relationships><Relationship Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Id="r1" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Id="s1" Target="worksheets/sheet1.xml"/><Relationship Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Id="s2" Target="worksheets/sheet2.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="温度" sheetId="1" r:id="s1"/><sheet name="草稿" sheetId="2" state="hidden" r:id="s2"/></sheets></workbook>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData><row r="1"><c r="A1"><v>12</v></c><c r="B1"><f>A1*2</f><v>24</v></c><c r="AA1"><f>A1+2</f></c></row><row r="1048576"><c r="XFD1048576"><v>77</v></c></row></sheetData></worksheet>"#,
            ),
            (
                "xl/worksheets/sheet2.xml",
                r#"<worksheet><sheetData><row r="1"><c r="A1"><v>999</v></c></row></sheetData></worksheet>"#,
            ),
        ] {
            zip.start_file(path, zip::write::SimpleFileOptions::default())?;
            zip.write_all(doc.as_bytes())?;
        }
        let data = zip.finish()?.into_inner();
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "样表")?;
        let id = add(&s, "测量.XLSX", true, &data)?;
        let bad = add(&s, "加密.xlsx", true, b"PK\x03\x04bad")?;
        let other = add(&s, "附件.bin", true, b"\0unreadable")?;
        drop(s);
        let s = Store::open(dir.path())?;
        let state = |s: &Store, n: i64| {
            s.db.query_row("SELECT kind FROM assets WHERE id=?", [n], |r| {
                r.get::<_, String>(0)
            })
        };
        assert_eq!(state(&s, id)?, "text");
        assert_eq!(state(&s, other)?, "original");
        assert_eq!(state(&s, bad)?, "original");
        let view = s.preview(id, "")?;
        let lines = view["text"].as_str().unwrap();
        assert!(lines.contains("【温度】 A1=12") && lines.contains("B1=公式 =A1*2（缓存值 24）"));
        assert!(lines.contains("AA1=公式 =A1+2（未缓存结果）"));
        assert!(!lines.contains("999"));
        assert!(
            s.preview(id, "2")?["text"]
                .as_str()
                .unwrap()
                .starts_with("2 | 【温度】 XFD1048576=77")
        );
        assert_eq!(s.bytes(id)?, data);
        assert_eq!(s.bytes(bad)?, b"PK\x03\x04bad");
        Ok(())
    }
    #[test]
    fn docx_late_text_after_large_xml() -> Result<()> {
        use std::io::Write;
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        archive.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )?;
        archive.write_all(b"<document>")?;
        let block = format!("<p><t>{}</t></p>", "x".repeat(8192));
        for _ in 0..2048 {
            archive.write_all(block.as_bytes())?;
        }
        archive.write_all(b"<p><t>last</t></p></document>")?;
        let mut chunks = 0;
        let mut tail = false;
        docx(&archive.finish()?.into_inner(), |s| {
            chunks += 1;
            tail |= s.contains("last");
            Ok(())
        })?;
        assert!(chunks > 1 && tail);
        Ok(())
    }
    #[test]
    fn docx_entities_and_nested_text() -> Result<()> {
        use std::io::Write;
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        archive.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )?;
        archive.write_all("<w:document><w:p><w:t>甲&amp;乙</w:t></w:p></w:document>".as_bytes())?;
        let data = archive.finish()?.into_inner();
        let mut body = String::new();
        docx(&data, |s| {
            body.push_str(s);
            Ok(())
        })
        .unwrap();
        assert_eq!(body, "甲&乙\n");
        Ok(())
    }
}
