//! Reviewed instructions with optional text references. Neither a permissions
//! store nor a loader for native plug-ins. All resource paths are virtual keys.
use crate::{Store, decode, spaces};
use agent_domain::Invalid;
use agent_protocol::{Prompt, SkillKey, Space, SpaceKind, new_id};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
const GONE: Invalid = Invalid("技能已被移除或修改，请刷新后重新选择。");
const NAME: Invalid = Invalid("技能名用小写字母、数字或中文，单词间可加一个短横线，最多 64 字。");
const COLUMNS: &str = "id,space,name,revision,automatic,description,body,resources";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    #[serde(default)]
    pub id: String,
    pub space: Option<String>,
    pub name: String,
    #[serde(default)]
    pub revision: i64,
    pub automatic: bool,
    pub description: String,
    pub body: String,
    #[serde(default)]
    pub resources: BTreeMap<String, String>,
}
#[derive(Serialize)]
pub struct Item {
    pub id: String,
    pub space: Option<String>,
    pub name: String,
    pub revision: i64,
    pub automatic: bool,
    pub description: String,
}
pub(crate) fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Saved> {
    Ok(Saved {
        id: r.get(0)?,
        space: r.get(1)?,
        name: r.get(2)?,
        revision: r.get(3)?,
        automatic: r.get(4)?,
        description: r.get(5)?,
        body: r.get(6)?,
        resources: decode(r.get(7)?)?,
    })
}
fn item(r: &rusqlite::Row<'_>) -> rusqlite::Result<Item> {
    Ok(Item {
        id: r.get(0)?,
        space: r.get(1)?,
        name: r.get(2)?,
        revision: r.get(3)?,
        automatic: r.get(4)?,
        description: r.get(5)?,
    })
}
fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 64
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .chars()
            .all(|c| c == '-' || (c.is_alphanumeric() && !c.is_uppercase()))
}
impl Saved {
    fn check(&self) -> Result<()> {
        ensure!(name_ok(&self.name), NAME);
        ensure!(
            !self.description.trim().is_empty() && self.description.chars().count() <= 1024,
            Invalid("请用 1 到 1024 字说明什么时候用这个技能。")
        );
        ensure!(
            !self.body.trim().is_empty() && self.body.chars().count() <= 64_000,
            Invalid("请用 1 到 64000 字写明操作步骤。详细内容可以放在参考文件中。")
        );
        ensure!(
            self.resources.len() <= 512
                && self.resources.iter().all(|(path, _)| path.len() <= 768
                    && !path.contains(['\\', ':'])
                    && !path.contains(char::is_control)
                    && path
                        .split('/')
                        .all(|p| !p.trim().is_empty() && !p.starts_with('.'))
                    && !path.eq_ignore_ascii_case("SKILL.md")),
            Invalid("请只选择技能目录中的参考文件，去掉隐藏目录或无效的路径。")
        );
        ensure!(
            !self.body.contains('\0')
                && !self.description.contains('\0')
                && self.resources.values().all(|v| !v.contains('\0'))
                && serde_json::to_vec(&self.resources)?.len() <= 2 * 1024 * 1024,
            Invalid("技能内只存文字和少量参考内容。二进制或较大的文件请作为资料上传。")
        );
        Ok(())
    }
    fn insert(&self, db: &Connection) -> Result<()> {
        self.check()?;
        ensure!(
            uuid::Uuid::parse_str(&self.id).is_ok() && self.revision > 0,
            GONE
        );
        db.execute("INSERT INTO skills(id,space,name,revision,automatic,description,body,resources) VALUES(?,?,?,?,?,?,?,?)",
        params![self.id,self.space,self.name,self.revision,self.automatic,self.description,self.body,serde_json::to_string(&self.resources)?])?;
        Ok(())
    }
}
pub(crate) fn restore(db: &Connection, mut skill: Saved) -> Result<()> {
    // Never grant automatic access through a portable backup.
    skill.automatic = false;
    skill.insert(db)
}

#[derive(Deserialize)]
struct Header {
    name: String,
    description: String,
}
pub fn parse(text: &str) -> Result<Saved> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let err = || Invalid("请打开带 name 和 description 的 SKILL.md。开头和说明末尾各有一行 ---。");
    let rest = text.strip_prefix("---\n").ok_or_else(err)?;
    let (head, body) = rest.split_once("\n---\n").ok_or_else(err)?;
    ensure!(head.len() <= 32 * 1024, Invalid("技能的开头说明过长。"));
    let meta: Header = serde_yaml_ng::from_str(head).map_err(|_| err())?;
    let skill = Saved {
        id: String::new(),
        space: None,
        name: meta.name.trim().into(),
        revision: 0,
        automatic: false,
        description: meta.description.trim().to_owned(),
        body: body.trim().into(),
        resources: BTreeMap::new(),
    };
    skill.check()?;
    Ok(skill)
}
fn available(db: &Connection, space: Option<&str>) -> Result<Vec<Item>> {
    let mut q = db.prepare(
        "SELECT id,space,name,revision,automatic,description FROM skills
        WHERE space IS NULL OR space=?1 ORDER BY space IS NULL,name",
    )?;
    Ok(q.query_map([space], item)?
        .collect::<rusqlite::Result<_>>()?)
}
fn scope(db: &Connection, id: Option<&str>) -> Result<Option<String>> {
    if let Some(space) = id {
        let s = spaces::get(db, space)?;
        if s.kind == SpaceKind::Project {
            return Ok(Some(s.id));
        }
        return Ok(spaces::enclosing(db, &s)?.map(|p| p.id));
    }
    Ok(None)
}

pub(crate) fn select(
    db: &Connection,
    space: &Space,
    query: &str,
    prompt: &mut Prompt,
) -> Result<()> {
    let requested = query
        .split_whitespace()
        .next()
        .and_then(|w| w.strip_prefix("/skill:"));
    if prompt.message_only {
        ensure!(
            requested.is_none(),
            Invalid("仅发送本条消息时无法读取技能，请去掉技能或调整共享范围。")
        );
        return Ok(());
    }
    let project = if space.kind == SpaceKind::Project {
        Some(space.id.as_str())
    } else {
        prompt.shared_project.as_deref()
    };
    let mut chars = 0;
    for item in available(db, project)? {
        let explicit = requested == Some(item.name.as_str());
        if (!item.automatic || requested.is_some()) && !explicit {
            continue;
        }
        if prompt.skills.iter().any(|k| k.name == item.name) {
            continue;
        }
        if !explicit && chars + item.description.len() > 24000 {
            continue;
        }
        chars += item.description.len();
        prompt.skills.push(SkillKey {
            id: item.id,
            revision: item.revision,
            name: item.name,
            explicit,
        });
        if explicit {
            break;
        }
    }
    ensure!(
        requested.is_none() || !prompt.skills.is_empty(),
        Invalid("当前没有这个技能。请在加号里的技能列表重新选择。")
    );
    Ok(())
}

impl Store {
    pub fn skills(&self, space: Option<&str>) -> Result<Vec<Item>> {
        let db = self.lock()?;
        available(&db, scope(&db, space)?.as_deref())
    }
    pub fn skill(&self, id: &str, revision: i64) -> Result<Saved> {
        let db = self.lock()?;
        let value = db
            .query_row(
                &format!("SELECT {COLUMNS} FROM skills WHERE id=? AND revision=?"),
                params![id, revision],
                row,
            )
            .optional()?
            .ok_or(GONE)?;
        if let Some(s) = &value.space {
            spaces::get(&db, s)?;
        }
        Ok(value)
    }
    pub fn save_skill(&self, mut input: Saved) -> Result<Saved> {
        self.write(|db| {
            if let Some(id) = &input.space {
                let s = spaces::get(db, id)?;
                ensure!(
                    s.kind == SpaceKind::Project && !s.archived,
                    Invalid("请先打开项目再保存技能。")
                );
            }
            input.name = input.name.trim().to_owned();
            input.description = input.description.trim().to_owned();
            input.body = input.body.trim().to_owned();
            if input.id.is_empty() {
                ensure!(input.revision == 0, GONE);
                input.id = new_id()
            } else {
                ensure!(
                    db.execute(
                        "DELETE FROM skills WHERE id=?1 AND revision=?2 AND space IS ?3",
                        params![input.id, input.revision, input.space]
                    )? == 1,
                    GONE
                )
            }
            ensure!(
                !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM skills WHERE name=? AND space IS ?)",
                    params![input.name, input.space],
                    |r| r.get::<_, bool>(0)
                )?,
                Invalid("同一范围内已有这个技能，换个名称或打开原技能修改。")
            );
            input.revision = input.revision.checked_add(1).ok_or(GONE)?;
            input.insert(db)?;
            Ok(input)
        })
    }
    pub fn remove_skill(&self, id: &str, revision: i64) -> Result<()> {
        self.write(|db| {
            ensure!(
                db.execute(
                    "DELETE FROM skills WHERE id=? AND revision=?",
                    params![id, revision]
                )? == 1,
                GONE
            );
            Ok(())
        })
    }
    pub fn skill_catalog(&self, space: &str, keys: &[SkillKey]) -> Result<Vec<Item>> {
        if keys.is_empty() {
            return Ok(vec![]);
        }
        let db = self.lock()?;
        let project = scope(&db, Some(space))?;
        let mut q=db.prepare("SELECT id,space,name,revision,automatic,description FROM skills
           WHERE id=?1 AND revision=?2 AND name=?3 AND (space IS NULL OR space=?4) AND (?5 OR automatic)")?;
        keys.iter()
            .map(|k| {
                Ok(
                    q.query_row(params![k.id, k.revision, k.name, project, k.explicit], item)
                        .optional()?
                        .ok_or(GONE)?,
                )
            })
            .collect()
    }
}
