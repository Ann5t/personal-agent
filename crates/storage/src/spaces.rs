use crate::{Store, decode, encode, missing, settings};
use agent_domain::{self as rules, Invalid};
use agent_protocol::{Choice, Hit, Space, SpaceKind, new_id, now_ms};
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Deserialize;

const COLUMNS: &str =
    "SELECT id,kind,title,parent,archived,config,created,updated,revision FROM spaces";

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
    })
}
pub(crate) fn all(db: &Connection) -> Result<Vec<Space>> {
    let mut stmt = db.prepare(&format!("{COLUMNS} ORDER BY updated DESC,rowid DESC"))?;
    Ok(stmt.query_map([], row)?.collect::<rusqlite::Result<_>>()?)
}
pub(crate) fn get(db: &Connection, id: &str) -> Result<Space> {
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
    Archive { archived: bool },
    Move { parent: Option<String> },
    Defaults { choice: Choice },
}

impl Store {
    pub fn create_space(&self, kind: SpaceKind, title: &str) -> Result<Space> {
        self.write(|db| create(db, kind, title))
    }

    pub fn edit_space(&self, id: &str, revision: i64, edit: EditSpace) -> Result<Space> {
        self.write(|db|{
            let mut space=get(db,id)?;
            if space.revision!=revision {bail!(Invalid("这项设置已在别处改变，请刷新后再试。"));}
            match edit{
                EditSpace::Rename{title}=>space.title=rules::label(&title)?,
                EditSpace::Archive{archived}=>{
                    if archived{crate::goals::suspend_space(db,id)?;}
                    space.archived=archived;
                }
                EditSpace::Defaults{choice}=>{
                    rules::check_choice(&choice,&settings::services(db)?)?;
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
            db.execute("UPDATE spaces SET title=?1,parent=?2,archived=?3,config=?4,updated=?5,revision=revision+1 WHERE id=?6",
                params![space.title,space.parent,space.archived,encode(&space.defaults)?,now_ms(),id])?;
            get(db,id)
        })
    }

    pub fn search(&self, query: &str, only: Option<&str>) -> Result<Vec<Hit>> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Ok(vec![]);
        }
        if query.chars().count() > 160 {
            bail!(Invalid("请缩短搜索词。"));
        }
        let db = self.lock()?;
        let scope = only.unwrap_or_default();
        let mut stmt=db.prepare(
            "WITH scope AS (SELECT id,kind,title FROM spaces WHERE ?1='' OR id=?1 OR parent=?1)
             SELECT id,id,title,title,kind,NULL,NULL FROM scope WHERE instr(lower(title),?2)
             UNION ALL SELECT m.id,m.space,s.title,m.body,s.kind,NULL,NULL FROM messages m JOIN scope s ON s.id=m.space WHERE instr(lower(m.body),?2)
             UNION ALL SELECT d.id,d.space,d.name,r.extracted,'file',d.version,r.mime FROM documents d
               JOIN revisions r ON d.id=r.document AND r.version=d.version JOIN scope s ON s.id=d.space
               WHERE d.removed IS NULL AND (instr(lower(d.name),?2) OR instr(lower(r.extracted),?2))
             UNION ALL SELECT id,scope,title,topic||' '||summary,'notice',NULL,NULL FROM visible_notices
                WHERE ?1='' AND instr(lower(title||' '||summary||' '||topic||' '||url),?2)
             LIMIT 160")?;
        Ok(stmt
            .query_map(params![scope, query], |r| {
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
