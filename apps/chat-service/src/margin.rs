//! A margin belongs to one conversation. Its discussion and document revisions
//! are stored outside turns, recall, project memory and the main model thread.
use crate::{Session, Store};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;
mod model;
pub(super) use model::Jobs;

const DOC: usize = 128 * 1024;
const QUESTION: usize = 8 * 1024;
const ANSWER: usize = 64 * 1024;
const PAGE: i64 = 10;

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS margins(
          id INTEGER PRIMARY KEY AUTOINCREMENT, room INTEGER NOT NULL,
          anchor TEXT NOT NULL, quote TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 0,
          ticket TEXT NOT NULL UNIQUE);
        CREATE INDEX IF NOT EXISTS margins_by_room ON margins(room,id);
        CREATE TABLE IF NOT EXISTS margin_versions(
          margin INTEGER NOT NULL, revision INTEGER NOT NULL, body TEXT NOT NULL,
          origin TEXT NOT NULL, stamp INTEGER NOT NULL DEFAULT(unixepoch()),
          PRIMARY KEY(margin,revision)) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS margin_posts(
          id INTEGER PRIMARY KEY AUTOINCREMENT, margin INTEGER NOT NULL,
          ticket TEXT NOT NULL UNIQUE, question TEXT NOT NULL, answer TEXT NOT NULL DEFAULT '',
          state TEXT NOT NULL DEFAULT 'running', revision INTEGER NOT NULL,
          start INTEGER, end INTEGER, applied INTEGER);
        CREATE INDEX IF NOT EXISTS posts_by_margin ON margin_posts(margin,id);
        CREATE UNIQUE INDEX IF NOT EXISTS one_margin_request ON margin_posts(margin)
          WHERE state='running';
        CREATE TRIGGER IF NOT EXISTS forget_margins AFTER DELETE ON rooms BEGIN
          DELETE FROM margins WHERE room=old.id;
        END;
        CREATE TRIGGER IF NOT EXISTS forget_margin_contents AFTER DELETE ON margins BEGIN
          DELETE FROM margin_versions WHERE margin=old.id;
          DELETE FROM margin_posts WHERE margin=old.id;
        END;
        UPDATE margin_posts SET state='interrupted' WHERE state='running';
    ",
    )?;
    Ok(())
}

pub fn list(db: &Connection, room: i64) -> Result<Vec<Value>> {
    if room <= 0 {
        return Ok(vec![]);
    }
    let mut q = db.prepare(
        "SELECT m.id, m.anchor, m.revision,
        substr(coalesce(nullif(v.body,''),m.quote),1,64),
        (SELECT count(*) FROM margin_posts WHERE margin=m.id),
        EXISTS(SELECT 1 FROM margin_posts WHERE margin=m.id AND state='running')
        FROM margins m LEFT JOIN margin_versions v ON v.margin=m.id AND v.revision=m.revision
        WHERE m.room=? ORDER BY m.id DESC",
    )?;
    Ok(q.query_map([room], |r| {
        Ok(json!({
            "id":r.get::<_,i64>(0)?, "anchor":r.get::<_,String>(1)?,
            "revision":r.get::<_,i64>(2)?, "label":r.get::<_,String>(3)?,
            "count":r.get::<_,i64>(4)?, "busy":r.get::<_,bool>(5)?
        }))
    })?
    .collect::<rusqlite::Result<_>>()?)
}

fn version(db: &Connection, id: i64, rev: i64) -> Result<String> {
    Ok(db.query_row(
        "SELECT body FROM margin_versions WHERE margin=? AND revision=?",
        (id, rev),
        |r| r.get(0),
    )?)
}

fn head(db: &Connection, room: i64, id: i64) -> Result<i64> {
    Ok(db.query_row(
        "SELECT revision FROM margins WHERE room=? AND id=?",
        (room, id),
        |r| r.get(0),
    )?)
}

fn check_head(db: &Connection, room: i64, id: i64, v: &Value) -> Result<i64> {
    let rev = head(db, room, id)?;
    ensure!(v["base"] == rev, "conflict");
    Ok(rev)
}

fn ticket(v: &Value) -> Result<&str> {
    let s = v["ticket"].as_str().context("ticket")?;
    ensure!(
        (8..=96).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'),
        "ticket"
    );
    Ok(s)
}

fn revise(db: &Connection, id: i64, base: i64, body: &str, origin: &str) -> Result<()> {
    ensure!(body.len() <= DOC, "size");
    ensure!(
        db.execute(
            "UPDATE margins SET revision=revision+1 WHERE id=? AND revision=?",
            (id, base)
        )? == 1,
        "conflict"
    );
    db.execute(
        "INSERT INTO margin_versions(margin,revision,body,origin) VALUES (?,?,?,?)",
        (id, base + 1, body, origin),
    )?;
    Ok(())
}

// See the full quote, the current (or selected) revision, and a bounded page
// of replies. Replacement offsets are UTF-8 bytes against an immutable version.
fn page(db: &Connection, room: i64, id: i64, revision: i64, before: i64) -> Result<Value> {
    let rev = head(db, room, id)?;
    let shown = if revision > 0 { revision } else { rev };
    ensure!(shown <= rev, "version");
    let (anchor, quote): (String, String) =
        db.query_row("SELECT anchor,quote FROM margins WHERE id=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let (body, origin, stamp) = if shown > 0 {
        db.query_row(
            "SELECT body,origin,stamp FROM margin_versions WHERE margin=? AND revision=?",
            (id, shown),
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )?
    } else {
        Default::default()
    };
    let previous = if shown > 1 {
        version(db, id, shown - 1)?
    } else {
        String::new()
    };
    let mut q = db.prepare(
        "SELECT id,question,answer,state,revision,start,end,applied FROM margin_posts
        WHERE margin=?1 AND (?2<=0 OR id<?2) ORDER BY id DESC LIMIT ?3",
    )?;
    let mut posts=q.query_map((id,before,PAGE+1),|r|Ok(json!({
        "id":r.get::<_,i64>(0)?, "question":r.get::<_,String>(1)?, "answer":r.get::<_,String>(2)?,
        "state":r.get::<_,String>(3)?, "revision":r.get::<_,i64>(4)?,
        "start":r.get::<_,Option<i64>>(5)?, "end":r.get::<_,Option<i64>>(6)?,
        "applied":r.get::<_,Option<i64>>(7)?
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let more = posts.len() > PAGE as usize;
    posts.truncate(PAGE as usize);
    posts.reverse();
    let next = if more {
        posts[0]["id"].as_i64().unwrap_or(0)
    } else {
        0
    };
    let busy = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM margin_posts WHERE margin=? AND state='running')",
        [id],
        |r| r.get::<_, bool>(0),
    )?;
    Ok(
        json!({"id":id,"room":room,"revision":rev,"shown":shown,"body":body,"previous":previous,
        "origin":origin,"stamp":stamp,"anchor":anchor,"quote":quote,"posts":posts,"busy":busy,"next":next,"before":before}),
    )
}

fn create(store: &mut Store, v: &Value) -> Result<i64> {
    let room = store.active;
    let key = ticket(v)?;
    let anchor = v["anchor"].as_str().unwrap_or_default();
    let quote = v["text"].as_str().unwrap_or_default();
    let doc = v["document"] == true;
    ensure!(quote.len() <= DOC, "size");
    if anchor.is_empty() {
        ensure!(doc && quote.is_empty(), "source");
    } else {
        let (turn, index) = anchor.split_once('/').context("source")?;
        ensure!(
            anchor.len() <= 48 && index.parse::<u32>().is_ok() && !quote.trim().is_empty(),
            "source"
        );
        ensure!(
            store.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM turns
            WHERE room=? AND seq=? AND state!='running' AND reply!='')",
                (room, turn.parse::<i64>()?),
                |r| r.get::<_, bool>(0)
            )?,
            "source"
        );
    }
    let tx = store.db.transaction()?;
    if let Some(id) = tx
        .query_row(
            "SELECT id FROM margins WHERE room=? AND ticket=?",
            (room, key),
            |r| r.get(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    tx.execute(
        "INSERT INTO margins(room,anchor,quote,ticket) VALUES (?,?,?,?)",
        (room, anchor, quote, key),
    )?;
    let id = tx.last_insert_rowid();
    if doc {
        revise(&tx, id, 0, quote, "initial")?;
    }
    tx.commit()?;
    Ok(id)
}

fn edit(store: &mut Store, id: i64, action: &str, v: &Value) -> Result<()> {
    let tx = store.db.transaction()?;
    let rev = check_head(&tx, store.active, id, v)?;
    if action == "delete" {
        ensure!(
            !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM margin_posts WHERE margin=? AND state='running')",
                [id],
                |r| r.get::<_, bool>(0)
            )?,
            "busy"
        );
        ensure!(tx.execute("DELETE FROM margins WHERE id=? AND (SELECT count(*) FROM margin_posts WHERE margin=?)=?",
             (id,id,v["count"].as_i64().context("count")?))?==1,"conflict");
        return Ok(tx.commit()?);
    }
    ensure!(rev > 0, "document");
    let mut body = version(&tx, id, rev)?;
    let origin = match action {
        "save" => {
            let text = v["text"].as_str().context("text")?;
            if text == body {
                return Ok(());
            }
            body = text.into();
            "user"
        }
        "restore" => {
            let n = v["revision"].as_i64().context("revision")?;
            ensure!(n > 0 && n < rev, "revision");
            body = version(&tx, id, n)?;
            "restore"
        }
        "adopt" => {
            let post = v["post"].as_i64().context("post")?;
            let (a,b,replacement):(usize,usize,String)=tx.query_row("SELECT start,end,answer
                FROM margin_posts WHERE id=? AND margin=? AND revision=? AND state='complete' AND applied IS NULL",
                (post,id,rev),|r|Ok((r.get::<_,i64>(0)? as usize,r.get::<_,i64>(1)? as usize,r.get(2)?)))?;
            ensure!(
                body.get(a..b).is_some() && !replacement.trim().is_empty(),
                "range"
            );
            body.replace_range(a..b, &replacement);
            tx.execute(
                "UPDATE margin_posts SET applied=? WHERE id=?",
                (rev + 1, post),
            )?;
            "assistant"
        }
        _ => bail!("action"),
    };
    revise(&tx, id, rev, &body, origin)?;
    Ok(tx.commit()?)
}

impl Session {
    pub(super) fn margin(&mut self, v: &Value, work: &Path) -> Result<()> {
        let room = self.db.active;
        let request = v["ticket"].as_str().unwrap_or_default();
        let action = v["action"].as_str().unwrap_or_default();
        let mut id = v["margin"].as_i64().unwrap_or_default();
        let result = (|| -> Result<Value> {
            ensure!(
                room > 0 && v["id"] == room && v["project"] == self.db.project,
                "room"
            );
            ticket(v)?;
            if action != "read" {
                ensure!(self.db.writable()?, "archived");
            }
            match action {
                "create" => id = create(&mut self.db, v)?,
                "save" | "restore" | "adopt" | "delete" => edit(&mut self.db, id, action, v)?,
                "ask" | "rewrite" => self.margin_start(id, work, v)?,
                "stop" => self.margin_stop(room, id, v)?,
                "read" => {}
                _ => bail!("action"),
            }
            if action == "delete" {
                return Ok(Value::Null);
            }
            let arg = |name: &str| {
                if action == "read" {
                    v[name].as_i64().unwrap_or_default()
                } else {
                    0
                }
            };
            page(&self.db.db, room, id, arg("revision"), arg("before"))
        })();
        match result {
            Ok(data) => {
                self.notify(json!({"event":"margin","room":room,"ticket":request,"action":action,"page":data}))?;
                if action != "read" {
                    self.margins_changed(room, id)?;
                }
            }
            Err(e) => {
                let reason = match e.to_string().as_str() {
                    "room" | "archived" => "请先回到原对话，已归档的内容只能查看。",
                    "source" => "请在已完成的回答里选择文字。",
                    "conflict" => "另一台设备已更新内容。请先复制本机修改，再载入新版。",
                    "busy" => "这条请求还在进行，请稍后再试。",
                    "model" => "请先在主服务检查模型登录。",
                    "size" => "内容过长。文档最多 128 KiB，问题最多 8 KiB。",
                    "range" => "请重新选中要改的文字。",
                    _ => "未能确认操作。请重新打开核对，输入已保留。",
                };
                self.notify(
                    json!({"event":"margin","room":room,"ticket":request,"failure":reason}),
                )?;
            }
        }
        Ok(())
    }
    fn margins_changed(&mut self, room: i64, id: i64) -> Result<()> {
        let line =
            json!({"event":"margins","room":room,"changed":id,"items":list(&self.db.db,room)?})
                .to_string();
        for peer in self.views.values_mut().filter(|v| v.active == room) {
            peer.deliver(line.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
