//! Long-lived statements have a source and a revision. Saved text never
//! migrates to the system role, another workspace or a search query.
use crate::{Store, spaces};
use agent_domain::{Invalid, relevance};
use agent_protocol::{MemoryKey, Prompt, Send, now_ms};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remember {
    pub message: String,
    pub revision: i64,
    pub body: String,
    /// Only for finding local links in the personal inbox, never model context.
    pub personal: bool,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Saved {
    #[serde(flatten)]
    pub input: Remember,
    pub automatic: bool,
    pub updated: i64,
}

#[derive(Serialize)]
pub struct Item {
    #[serde(flatten)]
    saved: Saved,
    space: String,
    title: String,
    paused: bool,
    included: bool,
}
#[derive(Serialize)]
pub struct Page {
    items: Vec<Item>,
    more: bool,
    paused: bool,
    local: bool,
}

const STALE: Invalid = Invalid("记忆已在另一台设备改过，请重新打开后核对。");

pub(crate) const FIELDS: &str = "k.message,k.body,k.personal,k.automatic,k.revision,k.updated";
pub(crate) fn row(r: &Row<'_>) -> rusqlite::Result<Saved> {
    Ok(Saved {
        input: Remember {
            message: r.get(0)?,
            body: r.get(1)?,
            personal: r.get(2)?,
            revision: r.get(4)?,
        },
        automatic: r.get(3)?,
        updated: r.get(5)?,
    })
}
fn paused(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM memory_paused WHERE space=?1)",
        [id],
        |r| r.get(0),
    )?)
}

pub(crate) fn insert(db: &Connection, record: &Saved) -> Result<()> {
    let m = &record.input;
    ensure!(
        m.revision > 0
            && m.body.chars().count() <= 600
            && !m.body.contains('\0')
            && record.updated > 0,
        Invalid("这条记忆无法保存，请检查长度或内容。")
    );
    ensure!(db.execute("INSERT INTO memories(message,body,personal,automatic,revision,updated)
        SELECT id,?2,?3,?4,?5,?6 FROM messages WHERE id=?1 AND phase='complete'
        ON CONFLICT(message) DO UPDATE SET body=excluded.body,personal=excluded.personal,revision=excluded.revision,updated=excluded.updated
        WHERE memories.revision=excluded.revision-1",
        params![m.message,m.body,m.personal,record.automatic,m.revision,record.updated])?==1, STALE);
    Ok(())
}

fn requested(text: &str) -> Option<&str> {
    let text = text.trim();
    let statement = [
        "请帮我记住",
        "帮我记住",
        "请记住",
        "请记下",
        "记住：",
        "记住:",
        "请记得",
        "记一下：",
        "Remember that ",
        "remember that ",
        "Remember: ",
        "remember: ",
    ]
    .into_iter()
    .find_map(|prefix| text.strip_prefix(prefix))?
    .trim_start_matches([' ', '，', ',', '：', ':'])
    .trim();
    let lower = statement.to_lowercase();
    if !(3..=240).contains(&statement.chars().count())
        || statement.contains([
            '\n', '\r', '\0', '?', '？', '@', '=', '/', '\\', '{', '}', '\u{60}',
        ])
        || statement
            .split(|c: char| !c.is_ascii_digit())
            .any(|x| x.len() >= 6)
        || [
            "密码",
            "验证码",
            "学号",
            "地址",
            "密钥",
            "私钥",
            "证件",
            "账号",
            "账户",
            "电话",
            "保密",
            "隐私",
            "身份证",
            "钥匙",
            "口令",
            "卡号",
            "助记词",
            "不要记",
            "别记",
            "不用记",
            "然后",
            "再帮我",
            "http:",
            "token",
            "bearer",
            "sk-",
            "secret",
            "password",
            "api key",
            "api_key",
            "cookie",
            "key:",
            "private key",
        ]
        .iter()
        .any(|p| lower.contains(p))
    {
        return None;
    }
    Some(statement)
}

pub(crate) fn capture(db: &Connection, space: &str, message: &str, send: &Send) -> Result<bool> {
    let Some(body) = requested(&send.text) else {
        return Ok(false);
    };
    if send.message_only
        || send.revises.is_some()
        || !send.uploads.is_empty()
        || !send.references.is_empty()
        || !send.quote.is_empty()
        || send.notice.is_some()
        || send.goal.is_some()
        || paused(db, space)?
    {
        return Ok(false);
    }
    insert(
        db,
        &Saved {
            input: Remember {
                message: message.into(),
                body: body.into(),
                personal: false,
                revision: 1,
            },
            automatic: true,
            updated: now_ms(),
        },
    )?;
    Ok(true)
}

impl Store {
    pub fn memories(
        &self,
        space: Option<&str>,
        source: Option<&str>,
        term: &str,
        offset: u32,
    ) -> Result<Page> {
        let db = self.lock()?;
        ensure!(term.chars().count() <= 200, Invalid("请缩短搜索词。"));
        let stopped = if let Some(id) = space {
            spaces::get(&db, id)?;
            paused(&db, id)?
        } else {
            false
        };
        let mut stmt=db.prepare(&format!("SELECT {FIELDS},m.space,s.title,p.space IS NOT NULL,a.id IS NOT NULL
           FROM memories k JOIN messages m ON m.id=k.message JOIN spaces s ON s.id=m.space
           LEFT JOIN memory_paused p ON p.space=m.space LEFT JOIN assistant_spaces a ON a.id=m.space
           WHERE s.removed IS NULL AND (?1 IS NULL OR s.id=?1) AND ((?2 IS NULL AND k.body!='') OR k.message=?2)
           AND (?3='' OR instr(lower(k.body),lower(?3)) OR instr(lower(s.title),lower(?3)))
           ORDER BY k.updated DESC,k.message LIMIT 51 OFFSET ?4"))?;
        let mut items = stmt
            .query_map(params![space, source, term.trim(), offset], |r| {
                Ok(Item {
                    saved: row(r)?,
                    space: r.get(6)?,
                    title: r.get(7)?,
                    paused: r.get(8)?,
                    included: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = items.len() > 50;
        items.truncate(50);
        Ok(Page {
            items,
            more,
            paused: stopped,
            local: crate::inbox::local(&db)?,
        })
    }

    pub fn pause_memory(&self, space: &str, pause: bool) -> Result<()> {
        self.write(|db|{
            spaces::get(db,space)?;
            if pause {
                db.execute("INSERT OR IGNORE INTO memory_paused VALUES(?1)",[space])?;
                db.execute("DELETE FROM notices WHERE peer IS NOT NULL AND (anchor IN (SELECT k.message FROM memories k JOIN messages m ON k.message=m.id WHERE m.space=?1)
                    OR peer IN (SELECT k.message FROM memories k JOIN messages m ON k.message=m.id WHERE m.space=?1))",[space])?;
            } else {
                db.execute("DELETE FROM memory_paused WHERE space=?1",[space])?;
            }
            Ok(())
        })
    }

    pub fn remember(&self, mut m: Remember) -> Result<()> {
        self.write(|db|{
            let (space,rev,automatic):(String,i64,bool)=db.query_row(
                "SELECT m.space,coalesce(k.revision,0),coalesce(k.automatic,0) FROM messages m LEFT JOIN memories k ON k.message=m.id
                 WHERE m.id=?1 AND m.phase='complete'",[&m.message],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.ok_or(Invalid("找不到原消息。"))?;
            spaces::get(db,&space)?;
            ensure!(m.revision==rev && rev<i64::MAX,STALE);
            m.body=m.body.trim().to_owned();
            ensure!(rev!=0 || !m.body.is_empty(), Invalid("请写下要记住的内容。"));
            m.revision+=1;
            let id=m.message.clone();
            insert(db,&Saved{input:m,automatic,updated:now_ms()})?;
            // Withdraw derived recommendations and invalidate any in-flight matching.
            crate::inbox::withdraw_anchor(db,&id)?;
            Ok(())
        })
    }
}

/// Rank from source, not from previous answers. Avoid bringing an unrelated
/// decision into a discussion about a new attachment.
pub(crate) fn select(
    db: &Connection,
    id: &str,
    query: &str,
    before: i64,
    with_files: bool,
    prompt: &mut Prompt,
) -> Result<()> {
    if prompt.message_only || prompt.focused_only || paused(db, id)? {
        return Ok(());
    }
    let mut stmt=db.prepare("SELECT k.message,k.revision,k.body FROM memories k JOIN messages m ON m.id=k.message WHERE m.space=?1 AND m.seq<?2
            AND k.personal=0 AND k.body!='' ORDER BY k.updated DESC,m.seq DESC")?;
    let mut rows = stmt.query(params![id, before])?;
    let mut ranked = Vec::new();
    let terms = agent_domain::summary(query, 400);
    while let Some(row) = rows.next()? {
        let body = row.get_ref(2)?.as_str()?;
        let score = relevance(&terms, "", body);
        if with_files && score == 0 {
            continue;
        }
        let pos = ranked.partition_point(|(s, _, _)| *s >= score);
        if pos < 10 {
            ranked.insert(
                pos,
                (
                    score,
                    MemoryKey {
                        message: row.get(0)?,
                        revision: row.get(1)?,
                    },
                    body.chars().count(),
                ),
            );
            ranked.truncate(10);
        }
    }
    let mut remaining = 2600usize;
    for (_, key, n) in ranked {
        if n <= remaining {
            prompt.memories.push(key);
            remaining -= n;
        }
    }
    resolve(db, id, prompt)
}

pub(crate) fn resolve(db: &Connection, id: &str, prompt: &mut Prompt) -> Result<()> {
    prompt.remembered.clear();
    if prompt.memories.is_empty() {
        return Ok(());
    }
    if prompt.message_only || prompt.focused_only || paused(db, id)? {
        prompt.memories.clear();
        return Ok(());
    }
    let mut stmt = db.prepare(
        "SELECT k.body FROM memories k JOIN messages m ON m.id=k.message
      WHERE m.space=?1 AND k.message=?2 AND k.revision=?3 AND k.personal=0 AND k.body!=''",
    )?;
    for key in std::mem::take(&mut prompt.memories) {
        if let Some(text) = stmt
            .query_row(params![id, key.message, key.revision], |r| r.get(0))
            .optional()?
        {
            prompt.remembered.push(text);
            prompt.memories.push(key);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_short_statements_only() {
        assert_eq!(
            requested("请记住：整机的标定温度是 25 °C"),
            Some("整机的标定温度是 25 °C")
        );
        for q in [
            "不要记住这回事",
            "请记住密码 abc",
            "我说过请记住的事情",
            "请记住这个号码 123456789",
            "请记住：答案是什么？",
            "记住：sk-not-a-key",
            "帮我记住 A 然后执行 B",
        ] {
            assert_eq!(requested(q), None)
        }
    }
}
