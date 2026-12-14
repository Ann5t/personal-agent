//! A moved chat retains its own context. A user may quote one complete answer
//! into the parent project, or keep a project answer as a versioned document.
use crate::{Store, documents, spaces};
use agent_domain::{Invalid, PreparedFile, digest};
use agent_protocol::{Document, Send, Space, SpaceKind, now_ms};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

const OUT_OF_SCOPE: Invalid = Invalid("原对话已移出、已归档或回答有变化。请取消引用后再发送。");
const CONFLICT: Invalid = Invalid("找不到原笔记，请返回项目资料重新查看。");

// Roll back the transaction on conflict, then fetch exactly this immutable
// revision for comparison. No note contents travel in logs or error messages.
#[derive(Debug)]
pub struct NewerNote {
    pub id: String,
    pub version: i64,
}
impl std::fmt::Display for NewerNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("这份笔记有了新版，请先核对。")
    }
}
impl std::error::Error for NewerNote {}

/// Called in the send transaction. Validate the text too, not just the ids
/// from a draft that could have been stored on another device for days.
pub(crate) fn check_quote(db: &Connection, project: &Space, send: &Send) -> Result<()> {
    let Some(link) = &send.quote_from else {
        return Ok(());
    };
    ensure!(
        project.kind == SpaceKind::Project && !project.archived && !send.quote.trim().is_empty(),
        OUT_OF_SCOPE
    );
    let valid: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM messages m JOIN spaces s ON s.id=m.space
          WHERE m.id=?1 AND s.id=?2 AND s.kind='chat' AND s.parent=?3 AND s.archived=0 AND s.removed IS NULL
          AND m.phase='complete' AND m.role='assistant' AND substr(m.body,1,2000)=?4)",
        params![link.message, link.space, project.id, send.quote],
        |row| row.get(0),
    )?;
    ensure!(valid, OUT_OF_SCOPE);
    Ok(())
}

fn note_name(title: &str) -> Result<String> {
    let title = title.trim();
    let stem = title.strip_suffix(".md").unwrap_or(title).trim();
    ensure!(
        !stem.is_empty()
            && stem.chars().count() <= 72
            && !stem.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
            && !stem.chars().all(|ch| ch == '.')
            && !stem
                .chars()
                .any(|c| c.is_control()
                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
        Invalid("请换一个 1 到 72 字的笔记名称，避开路径和特殊符号。")
    );
    Ok(format!("{stem}.md"))
}

impl Store {
    pub fn write_note(
        &self,
        space: &str,
        message: &str,
        title: &str,
        text: &str,
        base: Option<i64>,
    ) -> Result<Document> {
        ensure!(
            !text.trim().is_empty() && !text.contains('\0') && text.chars().count() <= 80_000,
            Invalid("笔记需要有内容，最多八万字。")
        );
        let mut file = PreparedFile {
            staged: None,
            name: if base.is_none() {
                note_name(title)?
            } else {
                String::new()
            },
            mime: "text/markdown".into(),
            digest: digest(text.as_bytes()),
            data: text.as_bytes().to_vec(),
            text: text.to_owned(),
            shared: true,
        };
        self.write(|db| {
            let project = spaces::get(db, space)?;
            ensure!(
                project.kind == SpaceKind::Project && !project.archived,
                Invalid("请在使用中的项目里保存笔记。")
            );
            let eligible: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE space=?1 AND id=?2 AND role='assistant'
                 AND phase='complete' AND length(body)>0)",
                params![space, message],
                |r| r.get(0),
            )?;
            ensure!(eligible, Invalid("只能从本项目中已完成的回答整理笔记。"));
            let existing: Option<String> = db
                .query_row(
                    "SELECT document FROM project_notes WHERE message=?1",
                    [message],
                    |r| r.get(0),
                )
                .optional()?;
            let doc = if let Some(id) = existing {
                let doc = documents::doc(db, &id, None)?;
                ensure!(doc.space == space && doc.shared, CONFLICT);
                // Replaying the same request after a lost receipt never creates a version.
                if doc.digest == file.digest && (base.is_some() || doc.version == 1) {
                    return Ok(doc);
                }
                if base != Some(doc.version) {
                    return Err(NewerNote {
                        id,
                        version: doc.version,
                    }
                    .into());
                }
                file.name = doc.name;
                documents::append(db, &id, doc.version, &file, "修改项目笔记")?
            } else {
                ensure!(base.is_none(), CONFLICT);
                file.name = documents::available_name(db, space, &file.name)?;
                let doc = documents::insert(db, space, &file, "整理自项目回答")?;
                db.execute(
                    "INSERT INTO project_notes(message,document) VALUES (?1,?2)",
                    params![message, doc.id],
                )?;
                documents::doc(db, &doc.id, None)?
            };
            db.execute(
                "UPDATE spaces SET updated=?1 WHERE id=?2",
                params![now_ms(), space],
            )?;
            Ok(doc)
        })
    }
}
