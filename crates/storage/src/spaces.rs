use crate::{Store, decode, encode, missing, settings};
use agent_domain::{self as rules, Invalid};
use agent_protocol::{Choice, Hit, Space, SpaceKind, new_id, now_ms};
use anyhow::{Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Deserialize;

const COLUMNS: &str = "SELECT id,kind,title,parent,archived,config,created,updated,revision,instructions,pinned,removed,
    (SELECT json_group_array(service) FROM service_access WHERE space=spaces.id)
    FROM spaces";

fn row(r: &Row<'_>) -> rusqlite::Result<Space> {
    Ok(Space {
        id: r.get(0)?,
        kind: if r.get::<_, String>(1)? == "project" {
            SpaceKind::Project
        } else {
            SpaceKind::Chat
        },
        title: r.get(2)?,
        parent: r.get(3)?,
        archived: r.get(4)?,
        defaults: decode(r.get(5)?)?,
        created: r.get(6)?,
        updated: r.get(7)?,
        revision: r.get(8)?,
        instructions: r.get(9)?,
        pinned: r.get(10)?,
        removed: r.get(11)?,
        access: decode(r.get(12)?)?,
    })
}
pub(crate) fn all(db: &Connection) -> Result<Vec<Space>> {
    let mut stmt = db.prepare(&format!("{COLUMNS} ORDER BY updated DESC,rowid DESC"))?;
    Ok(stmt.query_map([], row)?.collect::<rusqlite::Result<_>>()?)
}
pub(crate) fn get(db: &Connection, id: &str) -> Result<Space> {
    let s = including_removed(db, id)?;
    ensure!(s.removed.is_none(), Invalid("已移到最近删除，请先恢复。"));
    Ok(s)
}

pub(crate) fn enclosing(db: &Connection, space: &Space) -> Result<Option<Space>> {
    if let Some(id) = &space.parent {
        let project = including_removed(db, id)?;
        if project.kind == SpaceKind::Project && project.removed.is_none() && !project.archived {
            return Ok(Some(project));
        }
    }
    Ok(None)
}

pub(crate) fn permits(project: &Space, service: &str) -> bool {
    !service.is_empty()
        && (project.defaults.service == service || project.access.iter().any(|id| id == service))
}

pub(crate) fn in_scope(
    db: &Connection,
    space: &Space,
    doc: &agent_protocol::Document,
) -> Result<bool> {
    Ok(doc.space == space.id
        || doc.shared && enclosing(db, space)?.is_some_and(|p| p.id == doc.space))
}

impl Store {
    /// Moving a chat never grants a new provider access to the project.
    pub fn shares_with(&self, chat: &str, project: &str, service: &str) -> Result<bool> {
        let db = self.lock()?;
        let space = get(&db, chat)?;
        Ok(enclosing(&db, &space)?.is_some_and(|p| p.id == project && permits(&p, service)))
    }
}

fn including_removed(db: &Connection, id: &str) -> Result<Space> {
    Ok(db
        .query_row(&format!("{COLUMNS} WHERE id=?1"), [id], row)
        .optional()?
        .ok_or_else(missing)?)
}
pub(crate) fn create(db: &Connection, kind: SpaceKind, title: &str) -> Result<Space> {
    let title = rules::label(title)?;
    let kind = if kind == SpaceKind::Project {
        "project"
    } else {
        "chat"
    };
    let id = new_id();
    let config = encode(&settings::defaults(db)?)?;
    db.execute(
        "INSERT INTO spaces(id,kind,title,config,created,updated) VALUES (?1,?2,?3,?4,?5,?5)",
        params![id, kind, title, config, now_ms()],
    )?;
    get(db, &id)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditSpace {
    Rename { title: String },
    Pin { pinned: bool },
    Instructions { instructions: String },
    Remove,
    Restore,
    Purge { removed: i64 },
    Archive { archived: bool },
    Move { parent: Option<String> },
    Defaults { choice: Choice },
    Revoke { service: String },
}

impl Store {
    pub fn create_space(&self, kind: SpaceKind, title: &str) -> Result<Space> {
        self.write(|db| create(db, kind, title))
    }

    pub fn edit_space(&self, id: &str, revision: i64, edit: EditSpace) -> Result<Space> {
        self.write(|db|{
            let mut space=including_removed(db,id)?;
            if space.revision!=revision {bail!(Invalid("这项设置已在别处改变，请刷新后再试。"));}
            ensure!(space.removed.is_some()==matches!(edit,EditSpace::Restore|EditSpace::Purge{..}),Invalid("当前状态已改变，请刷新。"));
            match edit{
                EditSpace::Pin{pinned}=>space.pinned=pinned,
                EditSpace::Instructions{instructions}=>{
                    ensure!(instructions.chars().count()<=8000 && !instructions.contains('\0'),Invalid("请将长期要求控制在 8000 字以内。"));
                    space.instructions=instructions.trim().to_owned();
                }
                EditSpace::Remove=>{
                    check_idle(db,id)?;
                    db.execute("DELETE FROM service_access WHERE space=?1",[id])?;
                    space.removed=Some(now_ms());
                },
                EditSpace::Revoke{service}=>{
                    db.execute("DELETE FROM service_access WHERE space=?1 AND service=?2",params![id,service])?;
                },
                EditSpace::Restore=>space.removed=None,
                EditSpace::Purge{removed}=>{
                    ensure!(space.removed==Some(removed),Invalid("删除记录已变化，请刷新。"));
                    check_idle(db,id)?;
                    purge(db,id)?;
                    return Ok(space)
                },
                EditSpace::Rename{title}=>space.title=rules::label(&title)?,
                EditSpace::Archive{archived}=>{
                    space.archived=archived;
                }
                EditSpace::Defaults{choice}=>{
                    rules::check_choice(&choice,&settings::services(db)?)?;
                    db.execute("DELETE FROM service_access WHERE space=?1 AND service=?2",params![id,choice.service])?;
                    space.defaults=choice
                }
                EditSpace::Move{parent}=>{
                    if space.kind!=SpaceKind::Chat{bail!(Invalid("项目不能移入其他项目。"));}
                    if let Some(ref p)=parent {
                        let target=get(db,p)?;
                        if target.kind!=SpaceKind::Project||target.archived{bail!(Invalid("请选择一个使用中的项目。"));}
                    }
                    space.parent=parent;
                }
            }
            db.execute("UPDATE spaces SET title=?1,parent=?2,archived=?3,config=?4,updated=?5,revision=revision+1,instructions=?7,pinned=?8,removed=?9 WHERE id=?6",
                params![space.title,space.parent,space.archived,encode(&space.defaults)?,now_ms(),id,space.instructions,space.pinned,space.removed])?;
            crate::reminders::pause_hidden(db,id)?;
            including_removed(db,id)
        })
    }

    pub fn search(&self, query: &str, only: Option<&str>) -> Result<Vec<Hit>> {
        self.search_page(query, only, None, 0)
    }
    pub fn search_page(
        &self,
        query: &str,
        only: Option<&str>,
        category: Option<&str>,
        offset: u32,
    ) -> Result<Vec<Hit>> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Ok(vec![]);
        }
        if query.chars().count() > 160 {
            bail!(Invalid("请缩短搜索词。"));
        }
        let db = self.lock()?;
        let scope = only.unwrap_or_default();
        // Rank IDs, not whole file bodies. A common term in a long conversation
        // must not push the file, project or inbox that the user wants off the page.
        let per_kind = if category.is_some() { 31 } else { 11 };
        let mut stmt=db.prepare(
          "WITH scope AS (
             SELECT id,kind,title,updated FROM spaces WHERE removed IS NULL AND (?1='' OR id=?1 OR parent=?1)
           ), hits(id,space,kind,at,priority) AS (
             SELECT id,id,kind,updated,1 FROM scope WHERE instr(lower(title),?2)
             UNION ALL SELECT m.id,m.space,s.kind,m.created,0 FROM messages m JOIN scope s ON s.id=m.space
                  WHERE instr(lower(m.body),?2)
             UNION ALL SELECT d.id,d.space,'file',d.updated,0 FROM documents d JOIN scope s ON s.id=d.space
                 JOIN revisions r ON d.id=r.document AND r.version=d.version
                 WHERE d.removed IS NULL AND (instr(lower(d.name),?2) OR instr(lower(r.extracted),?2))
             UNION ALL SELECT id,scope,'notice',created,0 FROM visible_notices WHERE ?1='' AND instr(lower(title||' '||summary||' '||topic||' '||url),?2)
             UNION ALL SELECT k.message,m.space,'memory',k.updated,0 FROM memories k JOIN messages m ON m.id=k.message
                 JOIN scope s ON s.id=m.space WHERE instr(lower(k.body),?2)
           ), ranked AS (
             SELECT *,ROW_NUMBER() OVER(PARTITION BY kind ORDER BY priority DESC, at DESC, id) AS pos
               FROM hits WHERE (?3 IS NULL OR kind=?3)
           )
           SELECT h.id,h.space,coalesce(d.name,n.title,s.title),
             CASE h.kind WHEN 'file' THEN r.extracted WHEN 'memory' THEN k.body
               WHEN 'notice' THEN n.topic||' '||n.summary ELSE coalesce(m.body,s.title) END,
             h.kind,d.version,r.mime
           FROM ranked h JOIN scope s ON s.id=h.space
           LEFT JOIN messages m ON m.id=h.id AND m.space=h.space
           LEFT JOIN documents d ON h.kind='file' AND d.id=h.id
           LEFT JOIN revisions r ON r.document=d.id AND r.version=d.version
           LEFT JOIN notices n ON h.kind='notice' AND n.id=h.id
           LEFT JOIN memories k ON h.kind='memory' AND k.message=h.id
           WHERE pos>?4 AND pos<=?4+?5 ORDER BY h.kind,h.pos")?;
        Ok(stmt
            .query_map(params![scope, query, category, offset, per_kind], |r| {
                let text: String = r.get(3)?;
                let start = text
                    .to_lowercase()
                    .find(&query)
                    .map(|idx| {
                        text.char_indices()
                            .take_while(|(i, _)| *i < idx)
                            .count()
                            .saturating_sub(24)
                    })
                    .unwrap_or(0);
                let around: String = text.chars().skip(start).take(125).collect();
                Ok(Hit {
                    version: r.get(5)?,
                    page: if r.get::<_, Option<String>>(6)?.as_deref() == Some("application/pdf") {
                        text.split('\x0C')
                            .position(|s| s.to_lowercase().contains(&query))
                            .map(|i| i + 1)
                    } else {
                        None
                    },
                    target: r.get(0)?,
                    space: r.get(1)?,
                    title: r.get(2)?,
                    excerpt: rules::summary(&around, 104),
                    kind: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

fn check_idle(db: &Connection, id: &str) -> Result<()> {
    let busy = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE space=?1 AND phase IN ('pending','running')
      UNION ALL SELECT 1 FROM runs WHERE space=?1 AND active=1
      UNION ALL SELECT 1 FROM runs WHERE space=?1 AND json_extract(data,'$.readout.phase') IN ('pending','running'))",
        [id],
        |r| r.get::<_, bool>(0),
    )?;
    ensure!(
        !busy,
        Invalid("还有正在进行或待确认的工作，请先处理，或先归档。")
    );
    Ok(())
}

/// Explicitly forget this space. Linked conversations are independent objects:
/// detach them, and never follow a quotation into a different conversation.
fn purge(db: &Connection, id: &str) -> Result<()> {
    for sql in [
        "UPDATE spaces SET parent=NULL,revision=revision+1 WHERE parent=?1",
        "DELETE FROM inbox_excluded WHERE space=?1",
        "UPDATE notices SET reply=NULL WHERE reply=?1",
        "DELETE FROM notices WHERE anchor IN(SELECT id FROM messages WHERE space=?1) OR peer IN(SELECT id FROM messages WHERE space=?1)",
        "DELETE FROM run_results WHERE run IN(SELECT id FROM runs WHERE space=?1)",
        "DELETE FROM runs WHERE space=?1",
        "DELETE FROM goals WHERE message IN(SELECT id FROM messages WHERE space=?1)",
        "DELETE FROM project_notes WHERE document IN(SELECT id FROM documents WHERE space=?1)",
        "DELETE FROM prefs WHERE key IN('cursor:chat:'||?1,'draft:'||?1,'files:draft:'||?1) OR EXISTS (SELECT 1 FROM documents d WHERE d.space=?1 AND instr(prefs.key,'cursor:pdf:'||d.id||':')=1)",
        "DELETE FROM messages WHERE space=?1",
        "DELETE FROM revisions WHERE document IN(SELECT id FROM documents WHERE space=?1)",
        "DELETE FROM documents WHERE space=?1",
        "DELETE FROM spaces WHERE id=?1 AND removed IS NOT NULL",
    ] {
        db.execute(sql, [id])?;
    }
    Ok(())
}
