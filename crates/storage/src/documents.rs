use crate::{Store, missing, spaces};
use agent_domain::{self as rules, Invalid, PreparedFile};
use agent_protocol::{Document, SpaceKind, new_id, now_ms};
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

#[derive(Serialize)]
pub struct Revision {
    pub version: i64,
    pub created: i64,
    pub source: String,
    pub size: i64,
    pub digest: String,
}

pub struct Content {
    pub document: Document,
    pub data: Vec<u8>,
    pub text: String,
}

const INFO:&str="SELECT d.id,d.space,d.name,r.mime,length(r.content),d.shared,r.version,r.created,substr(r.extracted,1,180),r.digest,r.source,n.message
    FROM documents d JOIN revisions r ON d.id=r.document LEFT JOIN project_notes n ON n.document=d.id";

fn row(r: &Row<'_>) -> rusqlite::Result<Document> {
    let name: String = r.get(2)?;
    let text: String = r.get(8)?;
    let brief = if rules::pages::is_page(&name) {
        Some(rules::pages::card(&text))
    } else if name.to_ascii_lowercase().ends_with(".csv") {
        rules::tables::summary(&text)
    } else {
        None
    };
    Ok(Document {
        id: r.get(0)?,
        space: r.get(1)?,
        name,
        mime: r.get(3)?,
        size: r.get(4)?,
        shared: r.get(5)?,
        version: r.get(6)?,
        updated: r.get(7)?,
        summary: brief.unwrap_or_else(|| rules::summary(&text, 100)),
        digest: r.get(9)?,
        source: r.get(10)?,
        note_from: r.get(11)?,
    })
}

pub(crate) fn doc(db: &Connection, id: &str, v: Option<i64>) -> Result<Document> {
    let found = db
        .query_row(
            &format!(
                "{INFO} WHERE d.id=?1 AND d.removed IS NULL AND r.version=coalesce(?2,d.version)"
            ),
            params![id, v],
            row,
        )
        .optional()?;
    if found.is_none()
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM documents WHERE id=?1 AND removed IS NOT NULL)",
            [id],
            |r| r.get::<_, bool>(0),
        )?
    {
        bail!(Invalid(
            "这份资料已删除。如需使用，请先从项目资料的“最近删除”中恢复。"
        ));
    }
    Ok(found.ok_or_else(missing)?)
}
pub(crate) fn current(db: &Connection, space: Option<&str>) -> Result<Vec<Document>> {
    let mut stmt=db.prepare(&format!("{INFO} WHERE d.removed IS NULL AND r.version=d.version AND (?1 IS NULL OR d.space=?1) ORDER BY d.updated DESC,d.rowid DESC"))?;
    Ok(stmt
        .query_map([space], row)?
        .collect::<rusqlite::Result<_>>()?)
}

/// For generated files, avoid changing sharing or attribution of a different
/// document with identical bytes. Run within the writer's transaction.
pub(crate) fn available_name(db: &Connection, space: &str, name: &str) -> Result<String> {
    let mut list = db.prepare("SELECT name FROM documents WHERE space=?1 AND removed IS NULL")?;
    let names = list
        .query_map([space], |r| r.get::<_, String>(0))?
        .map(|r| r.map(|name| name.to_lowercase()))
        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    if !names.contains(&name.to_lowercase()) {
        return Ok(name.to_owned());
    }
    let (stem, ext) = name.rsplit_once('.').ok_or(Invalid("请给资料指定格式。"))?;
    for i in 2..=names.len() + 1 {
        let candidate = format!("{stem} ({i}).{ext}");
        if !names.contains(&candidate.to_lowercase()) {
            return Ok(candidate);
        }
    }
    bail!(Invalid("同名文件过多。"))
}

pub(crate) fn insert(
    db: &Connection,
    space: &str,
    file: &PreparedFile,
    source: &str,
) -> Result<Document> {
    let same:Option<String>=db.query_row(
        "SELECT d.id FROM documents d JOIN revisions r ON r.document=d.id AND d.version=r.version
        WHERE d.space=?1 AND d.name=?2 AND r.digest=?3 AND d.removed IS NULL",
        params![space,file.name,file.digest],|r|r.get(0)).optional()?;
    let now = now_ms();
    if let Some(id) = same {
        if file.shared {
            db.execute(
                "UPDATE documents SET shared=1,updated=?1 WHERE id=?2 AND shared=0",
                params![now, id],
            )?;
        }
        return doc(db, &id, None);
    }
    let id = new_id();
    db.execute(
        "INSERT INTO documents(id,space,shared,name,version,updated) VALUES (?1,?2,?3,?4,1,?5)",
        params![id, space, file.shared, file.name, now],
    )?;
    write_revision(db, &id, 1, file, source, now)?;
    doc(db, &id, None)
}

pub(crate) fn write_revision(
    db: &Connection,
    id: &str,
    version: i64,
    file: &PreparedFile,
    source: &str,
    time: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO revisions(document,version,created,mime,content,digest,extracted,source)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            id,
            version,
            time,
            file.mime,
            file.data,
            file.digest,
            file.text,
            source
        ],
    )?;
    Ok(())
}

pub(crate) fn fetch(db: &Connection, id: &str, v: Option<i64>) -> Result<Content> {
    let document = doc(db, id, v)?;
    let (data, text): (Vec<u8>, String) = db.query_row(
        "SELECT content,extracted FROM revisions WHERE document=?1 AND version=?2",
        params![id, document.version],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if rules::digest(&data) != document.digest {
        bail!(Invalid("文件校验未通过，未使用这份内容。"));
    }
    Ok(Content {
        document,
        data,
        text,
    })
}

impl Store {
    /// Resolve the current source at both review and confirmation. Render a
    /// frozen copy, never a user-supplied disk path or a URL.
    pub fn preview_source(
        &self,
        source: &agent_protocol::preview::Source,
    ) -> Result<(String, String)> {
        use agent_protocol::preview::{PAGE_BYTES, Source};
        use anyhow::ensure;
        let db = self.lock()?;
        const MISSING: Invalid = Invalid("网页已更新或来源不可用。请重新打开当前文件或回答。");
        const LARGE: Invalid = Invalid("请使用 192 KB 以内的 UTF-8 单文件网页。");
        let (title, html) = match source {
            Source::Document { id, version } => {
                let d = doc(&db, id, None)?;
                let lower = d.name.to_ascii_lowercase();
                ensure!(
                    (lower.ends_with(".html") || lower.ends_with(".htm"))
                        && d.version == *version
                        && !spaces::get(&db, &d.space)?.archived,
                    MISSING
                );
                ensure!(d.size <= PAGE_BYTES as i64, LARGE);
                let content = fetch(&db, id, Some(*version))?;
                (d.name, String::from_utf8(content.data).map_err(|_| LARGE)?)
            }
            Source::Answer { message, html } => {
                ensure!(html.len() <= PAGE_BYTES, LARGE);
                let body: String = db
                    .query_row(
                        "SELECT m.body FROM messages m JOIN spaces s ON s.id=m.space
                  WHERE m.id=?1 AND m.role='assistant' AND m.phase='complete' AND s.archived=0",
                        [message],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(MISSING)?;
                ensure!(body.replace("\r\n", "\n").contains(html), MISSING);
                ("回答中的网页".into(), html.clone())
            }
        };
        ensure!(
            !html.trim().is_empty() && !html.contains('\0') && html.len() <= PAGE_BYTES,
            LARGE
        );
        Ok((title, html))
    }

    pub fn files(&self, space: Option<&str>) -> Result<Vec<Document>> {
        current(&*self.lock()?, space)
    }

    pub fn content(&self, id: &str, version: Option<i64>) -> Result<Content> {
        fetch(&*self.lock()?, id, version)
    }

    pub fn upload(&self, space: &str, files: &[PreparedFile]) -> Result<Vec<Document>> {
        self.write(|db| {
            let current = spaces::get(db, space)?;
            if current.kind != SpaceKind::Project || current.archived {
                bail!(Invalid("请选择一个使用中的项目。"));
            }
            if files.is_empty() || files.iter().any(|f| !f.shared) {
                bail!(Invalid("未选择项目资料。"));
            }
            let docs = files
                .iter()
                .map(|f| insert(db, space, f, "直接上传"))
                .collect::<Result<Vec<_>>>()?;
            db.execute(
                "UPDATE spaces SET updated=?1 WHERE id=?2",
                params![now_ms(), space],
            )?;
            Ok(docs)
        })
    }

    pub fn share_file(&self, id: &str, shared: bool) -> Result<Document> {
        self.write(|db| {
            let file = doc(db, id, None)?;
            if file.note_from.is_some() && !shared {
                bail!(Invalid("项目笔记没有单独的原始附件。"));
            }
            let current = spaces::get(db, &file.space)?;
            if current.kind != SpaceKind::Project || current.archived {
                bail!(Invalid("当前不在可编辑的项目中。"));
            }
            db.execute(
                "UPDATE documents SET shared=?1,updated=?2 WHERE id=?3",
                params![shared, now_ms(), id],
            )?;
            doc(db, id, None)
        })
    }

    pub fn versions(&self, id: &str) -> Result<Vec<Revision>> {
        let db = self.lock()?;
        doc(&db, id, None)?;
        let mut st=db.prepare("SELECT version,created,source,length(content),digest FROM revisions WHERE document=?1 ORDER BY version DESC")?;
        Ok(st
            .query_map([id], |r| {
                Ok(Revision {
                    version: r.get(0)?,
                    created: r.get(1)?,
                    source: r.get(2)?,
                    size: r.get(3)?,
                    digest: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn revise(
        &self,
        id: &str,
        base: i64,
        file: &PreparedFile,
        reason: &str,
    ) -> Result<Document> {
        self.write(|db| {
            let current = doc(db, id, None)?;
            if current.name != file.name || current.note_from.is_some() {
                bail!(Invalid("请上传同名资料。项目笔记请从修改笔记进入。"));
            }
            append(db, id, base, file, reason)
        })
    }

    pub fn restore(&self, id: &str, base: i64, version: i64) -> Result<Document> {
        self.write(|db|{
            let current=doc(db,id,None)?;
            if spaces::get(db,&current.space)?.archived{bail!(Invalid("请先恢复已归档的项目。"));}
            if current.version!=base{bail!(Invalid("当前版本已变化，请重新查看再恢复。"));}
            if version<1||version>=base{bail!(Invalid("请选择要恢复的历史版本。"));}
            let now=now_ms();
            let changes=db.execute("INSERT INTO revisions(document,version,created,mime,content,digest,extracted,source)
              SELECT document,?1,?2,mime,content,digest,extracted,?3 FROM revisions WHERE document=?4 AND version=?5",
              params![base+1,now,format!("恢复第 {version} 版"),id,version])?;
            if changes!=1{bail!(missing());}
            db.execute("UPDATE documents SET updated=?1,version=version+1 WHERE id=?2",params![now,id])?;
            doc(db,id,None)
        })
    }
}

pub(crate) fn append(
    db: &Connection,
    id: &str,
    base: i64,
    file: &PreparedFile,
    reason: &str,
) -> Result<Document> {
    let current = doc(db, id, None)?;
    if spaces::get(db, &current.space)?.archived {
        bail!(Invalid("请先恢复已归档的项目。"));
    }
    if current.version != base {
        bail!(Invalid("资料有了新版本，本次修改没有覆盖它。"));
    }
    if current.digest == file.digest {
        return Ok(current);
    }
    let now = now_ms();
    write_revision(db, id, base + 1, file, reason, now)?;
    db.execute(
        "UPDATE documents SET version=version+1,updated=?1 WHERE id=?2",
        params![now, id],
    )?;
    doc(db, id, None)
}
