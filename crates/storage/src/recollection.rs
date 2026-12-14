//! The agent can go back beyond the short model window, within exactly
//! one conversation. It never gets raw storage, credentials or tool state.
use crate::{Store, decode, missing, spaces};
use agent_protocol::{Citation, Recall, Role};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};

#[derive(Clone)]
pub struct Past {
    db: Store,
    space: String,
    before: i64,
    pub created: i64,
}
pub struct Passage {
    pub origin: Recall,
    pub seq: i64,
    pub date: String,
    pub text: String,
    pub next: Option<usize>,
    pub files: Vec<(String, i64)>,
}
impl Store {
    pub fn past(&self, space: &str, user: &str) -> Result<Past> {
        let db = self.lock()?;
        let (before,created)= db.query_row(
          "SELECT origin.seq,origin.created FROM messages m
           JOIN messages origin ON origin.id=coalesce(json_extract(m.details,'$.revises'),m.id)
           WHERE m.id=?1 AND m.role='user' AND origin.role='user' AND m.space=?2 AND origin.space=m.space",
           params![user,space],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(missing)?;
        Ok(Past {
            db: self.clone(),
            space: space.into(),
            before,
            created,
        })
    }
}

impl Past {
    pub fn space(&self) -> &str {
        &self.space
    }

    pub fn available(&self) -> Result<bool> {
        Ok(self.db.lock()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM model_history WHERE space=?1 AND seq<?2 AND phase='complete')",
            params![self.space, self.before],
            |r| r.get(0),
        )?)
    }
    pub fn lookup(&self, term: &str, seq: i64, start: usize) -> Result<Vec<Passage>> {
        ensure!(
            seq >= 0 && term.chars().count() <= 120 && i64::try_from(start).is_ok(),
            "请缩短要查找的内容。"
        );
        let db = self.db.lock()?;
        spaces::get(&db, &self.space)?;
        let mut stmt=db.prepare(
          "SELECT m.id,m.seq,m.role,m.body,m.created,
              strftime('%Y-%m-%d %H:%M',m.created/1000,'unixepoch')
           FROM model_history m WHERE m.space=?1 AND m.seq<?2 AND m.phase='complete'
           AND ((?3>0 AND m.seq=?3) OR
              (?3=0 AND (?4='' OR instr(lower(m.body),lower(?4))>0 OR EXISTS(
                  SELECT 1 FROM conversation_files f
                  JOIN documents d ON d.id=json_extract(f.ref,'$.id')
                  WHERE f.message=m.id AND f.space=m.space AND f.available<=?7 AND d.space=m.space AND d.removed IS NULL AND instr(lower(d.name),lower(?4))>0))))
           ORDER BY m.seq DESC LIMIT ?5 OFFSET ?6")?;
        let mut rows = stmt.query(params![
            self.space,
            self.before,
            seq,
            term.trim(),
            if seq == 0 { 8 } else { 1 },
            if seq == 0 { start as i64 } else { 0 },
            self.created
        ])?;
        let mut attachments=db.prepare(
          "SELECT f.ref FROM conversation_files f JOIN documents d ON d.id=json_extract(f.ref,'$.id')
           WHERE f.message=?1 AND f.space=?2 AND f.available<=?3 AND d.space=f.space AND d.removed IS NULL
           ORDER BY f.batch,f.ordinal")?;
        let mut out = vec![];
        while let Some(row) = rows.next()? {
            let body = row.get_ref(3)?.as_str()?;
            let message: String = row.get(0)?;
            let files = attachments
                .query_map(params![message, self.space, self.created], |r| {
                    let f: Citation = decode(r.get(0)?)?;
                    Ok((f.id, f.version))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let by_user = row.get_ref(2)?.as_str()? == "user";
            let (text, next) = if seq == 0 {
                (agent_domain::excerpt(body, term, 460, false, None).0, None)
            } else {
                ensure!(
                    start <= body.len() && body.is_char_boundary(start),
                    "请从上次返回的位置开始。"
                );
                let end = body.floor_char_boundary((start + 12000).min(body.len()));
                (
                    body[start..end].to_owned(),
                    (end < body.len()).then_some(end),
                )
            };
            let excerpt = if text.is_empty() {
                if by_user {
                    "随消息上传的文件"
                } else {
                    "先前的回复"
                }
                .to_owned()
            } else {
                agent_domain::summary(&text, 90)
            };
            out.push(Passage {
                origin: Recall {
                    message,
                    role: if by_user { Role::User } else { Role::Assistant },
                    created: row.get(4)?,
                    excerpt,
                },
                seq: row.get(1)?,
                date: row.get(5)?,
                text,
                next,
                files,
            });
        }
        Ok(out)
    }
}
