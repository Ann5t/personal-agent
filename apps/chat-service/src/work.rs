//! The durable choice belongs to the finding. An assignment is just one
//! bounded check. It does not create a chat message, a tool grant or a project.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
mod model;
pub(crate) use model::Check;
mod manual;
pub(crate) mod speech;
pub use manual::inspection;
use manual::manual;
#[cfg(test)]
mod tests;

const CHECK: &str = "只核对这条发现一次，指出依据、可能的反例和仍需验证之处";
pub fn schema(tx: &Connection) -> Result<()> {
    tx.execute_batch(include_str!("work/schema.sql"))?;
    tx.execute_batch(include_str!("work/signals.sql"))?;
    Ok(())
}

pub fn status(db: &Connection, room: i64) -> Result<Value> {
    Ok(statuses(db, Some(room))?.remove(&room).unwrap_or_default())
}

/// None selects only assistant findings, so the index never loads ordinary histories.
pub(super) fn statuses(db: &Connection, room: Option<i64>) -> Result<HashMap<i64, Value>> {
    let mut q=db.prepare_cached("SELECT w.id,w.revision,w.watching,w.project,w.source,
      s.id,s.state,s.mode,substr(s.scope,1,160),s.ended,
      CASE WHEN e.id IS NULL THEN s.reason ELSE CASE e.state
        WHEN 'queued' THEN '离线对照正在排队'
        WHEN 'running' THEN '正在做离线对照，已完成 '||e.completed||' 轮'
        WHEN 'paused' THEN '离线对照已暂停。'||e.reason
        WHEN 'failed' THEN '离线对照未完成。'||e.reason
        ELSE '已有实验记录，待核对' END END,
      EXISTS(SELECT 1 FROM follows f WHERE f.project=w.project AND f.allowed=1), w.room, s.issued IS NOT NULL,s.output IS NOT NULL
      FROM work_visible w
      LEFT JOIN work_steps s ON s.id=(SELECT id FROM work_steps WHERE item=w.id ORDER BY id DESC LIMIT 1)
      LEFT JOIN work_probes wp ON wp.step=s.id
      LEFT JOIN experiments e ON e.id=wp.experiment
      WHERE w.room IN (SELECT ?1 WHERE ?1 IS NOT NULL UNION ALL SELECT room FROM discoveries WHERE ?1 IS NULL)
      ORDER BY w.room,(s.id IS NOT NULL AND s.ended IS NULL) DESC,w.source DESC
      LIMIT CASE WHEN ?1 IS NULL THEN -1 ELSE 1 END")?;
    let mut rows = q.query([room])?;
    let mut map = HashMap::new();
    while let Some(r) = rows.next()? {
        let room = r.get::<_, i64>(12)?;
        if map.contains_key(&room) {
            continue;
        }
        let v = json!({"item":r.get::<_,i64>(0)?,"revision":r.get::<_,i64>(1)?,"watch":r.get::<_,bool>(2)?,
         "project":r.get::<_,i64>(3)?,"source":r.get::<_,i64>(4)?,
         "step":r.get::<_,Option<i64>>(5)?.unwrap_or(0),"state":r.get::<_,Option<String>>(6)?.unwrap_or_default(),
         "mode":r.get::<_,Option<String>>(7)?.unwrap_or_default(),"scope":r.get::<_,Option<String>>(8)?.unwrap_or_default(),
         "ended":r.get::<_,Option<i64>>(9)?,"reason":r.get::<_,Option<String>>(10)?.unwrap_or_default(),"allowed":r.get::<_,bool>(11)?,"issued":r.get::<_,bool>(13)?,"has_result":r.get::<_,bool>(14)?});
        map.insert(room, label(v));
    }
    Ok(map)
}

fn can_inspect(db: &Connection, source: i64) -> Result<bool> {
    Ok(db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM work_blocked WHERE turn=?1)
        AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=?1)",
        [source],
        |r| r.get(0),
    )?)
}

fn label(mut v: Value) -> Value {
    let active = v["step"] != 0 && v["ended"].is_null();
    let normal = active && v["mode"] == "normal";
    let scope = v["scope"]
        .as_str()
        .unwrap_or_default()
        .trim_end_matches(['。', '！', '!']);
    let label = match v["state"].as_str().unwrap_or_default() {
        "stopping" => "正在停止，保留已完成的工作".to_string(),
        "returning" => "已交回，等在途结果，不会重发".to_string(),
        "running" if normal => format!("正在交办 · {scope}"),
        "queued" if !normal && v["reason"].as_str().is_some_and(|r| !r.is_empty()) => {
            v["reason"].as_str().unwrap().to_owned()
        }
        "queued" if normal => format!("已交办，待处理 · {scope}"),
        "running" => "正在用余量跟进".into(),
        "done" | "partial" => v["reason"].as_str().unwrap_or_default().to_owned(),
        "interrupted" | "failed" => v["reason"].as_str().unwrap_or_default().to_string(),
        _ => String::new(),
    };
    let mut parts = vec![];
    if !label.is_empty() {
        parts.push(label)
    }
    if v["watch"] == true {
        parts.push(
            if v["allowed"] != true {
                "已关注 · 等待开放跟进范围"
            } else if normal {
                "此后只用余量跟进"
            } else if active && v["state"] == "queued" {
                "已关注 · 等待可用余量"
            } else {
                "已关注 · 只用余量跟进"
            }
            .into(),
        );
    }
    if parts.is_empty() {
        if v["state"] == "done" {
            parts.push("这一步已完成".into())
        }
        if v["state"] == "cancelled" {
            parts.push("已停止".into())
        }
    }
    v["label"] = json!(parts.join("。"));
    v["active"] = json!(active);
    v["can_assign"] = json!(!active || !normal && v["state"] == "queued");
    v["normal"] = json!(normal);
    v
}

#[derive(Debug)]
struct Change<'a> {
    device: &'a str,
    request: &'a str,
    room: i64,
    item: i64,
    expected: i64,
    step: i64,
    action: &'a str,
    scope: &'a str,
}

fn change(tx: &Connection, c: &Change<'_>) -> Result<bool> {
    let &Change {
        device,
        request,
        room,
        item,
        expected,
        step,
        action,
        scope,
    } = c;
    ensure!(
        !request.is_empty()
            && request.len() <= 128
            && scope.chars().count() <= 240
            && !scope.contains('\0'),
        "request"
    );
    ensure!(crate::store::device_ok(tx, device)?, "device");
    let signature = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        Sha256::digest(json!([room, item, expected, step, action, scope]).to_string()),
    );
    if let Some(prior) = tx
        .query_row(
            "SELECT signature FROM work_actions WHERE device=? AND request=?",
            [device, request],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        ensure!(prior == signature, "key reused");
        return Ok(false);
    }
    let (rev, watching): (i64, bool) = tx.query_row(
        "SELECT revision,watching FROM work_visible WHERE id=? AND room=?",
        [item, room],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let active=tx.query_row("SELECT id,mode,state,issued IS NOT NULL FROM work_steps WHERE item=? AND ended IS NULL",
        [item],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,bool>(3)?))).optional()?;
    let mut current = active.as_ref().map(|r| r.0);
    let normal = active.as_ref().is_some_and(|r| r.1 == "normal");
    let sent = active.as_ref().is_some_and(|r| r.3);
    let downward = matches!(action, "stop" | "unwatch") || action == "return" && normal && watching;
    ensure!(
        expected > 0 && (expected == rev || downward && expected < rev),
        "revision"
    );
    let mut watch = watching;
    match action {
        "watch" => watch = true,
        "unwatch" => {
            watch = false;
            if !normal && let Some(id) = current {
                stop(tx, id, sent)?;
            }
        }
        "assign" => {
            ensure!(current.is_none() || !normal && !sent, "busy");
            let source = tx.query_row("SELECT source FROM work_items WHERE id=?", [item], |r| {
                r.get::<_, i64>(0)
            })?;
            ensure!(
                can_inspect(tx, source)? && crate::changes::check(tx, source, false)?,
                "changed"
            );
            if let Some(id) = current {
                stop(tx, id, false)?;
            }
            let scope = if scope.trim().is_empty() {
                CHECK
            } else {
                scope.trim()
            };
            // A device selects a finding, not a copy of its first message.
            // Freeze the last actually sent update in the same transaction
            // as the assignment. Unsent drafts and control taps stay out.
            let basis: Option<i64> = tx.query_row(
                "SELECT max(t.seq) FROM turns t JOIN turn_trace u ON u.turn=t.seq
                 WHERE t.room=? AND t.seq>? AND t.prompt!='' AND t.state='complete'",
                params![room, source],
                |r| r.get(0),
            )?;
            if let Some(latest) = basis {
                ensure!(
                    can_inspect(tx, latest)? && crate::changes::check(tx, latest, false)?,
                    "changed"
                );
            }
            tx.execute(
                "INSERT INTO work_steps(item,device,scope,source_revision,mode,state,basis)
                   VALUES(?,?,?,?,'normal','queued',?)",
                params![item, device, scope, rev, basis],
            )?;
            current = Some(tx.last_insert_rowid());
        }
        "stop" if current == Some(step) => stop(tx, step, sent)?,
        "stop_branch" if current == Some(step) => {
            watch = false;
            stop(tx, step, sent)?;
        }
        "return" if current == Some(step) && normal => {
            ensure!(
                active.as_ref().is_some_and(|r| r.2 != "stopping"),
                "stopped"
            );
            // Without follow access a conversion would silently invalidate an
            // already issued reply. Leave the original assignment untouched.
            ensure!(!sent || tx.query_row("SELECT EXISTS(SELECT 1 FROM work_items w JOIN follows f ON f.project=w.project WHERE w.id=? AND f.allowed)",[item],|r|r.get::<_,bool>(0))?,"closed");
            watch = true;
            tx.execute("UPDATE work_steps SET mode='spare',device=CASE WHEN issued IS NULL THEN ? ELSE device END,state=CASE WHEN issued IS NULL THEN 'queued' ELSE 'returning' END,
              attempt=attempt+(issued IS NULL) WHERE id=?",params![device,step])?;
        }
        _ => bail!("stale step"),
    }
    tx.execute(
        "UPDATE work_items SET watching=?1,revision=revision+1,touched=unixepoch(),
        watcher=CASE WHEN NOT ?1 THEN '' WHEN ?2 OR watcher='' THEN ?3 ELSE watcher END,
        checked=CASE WHEN ?5 THEN max(coalesce(checked,source),coalesce((SELECT basis FROM work_steps WHERE id=?6),source))
                     WHEN ?1 AND NOT watching THEN NULL ELSE checked END WHERE id=?4",
        params![
            watch,
            action == "return",
            device,
            item,
            action == "stop",
            step
        ],
    )?;
    tx.execute("INSERT INTO work_actions(device,request,item,action,step,expected,accepted,signature) VALUES(?,?,?,?,?,?,?,?)",
        params![device,request,item,action,current,expected,rev+1,signature])?;
    tx.execute(
        "UPDATE news_state SET opened=coalesce(opened,unixepoch()) WHERE room=?",
        [room],
    )?;
    Ok(true)
}

fn stop(tx: &Connection, id: i64, sent: bool) -> Result<()> {
    tx.execute(
        "UPDATE work_steps SET state=CASE WHEN ?1 THEN 'stopping' ELSE 'cancelled' END,
      ended=CASE WHEN ?1 THEN NULL ELSE unixepoch() END,attempt=attempt+(NOT ?1) WHERE id=?2",
        params![sent, id],
    )?;
    Ok(())
}

impl Session {
    pub(super) fn work_change(&mut self, room: i64, v: &Value) -> Result<()> {
        if v["manual"] == true {
            let ok = manual(&self.db, room, v).is_ok();
            let latest = inspection(&self.db.db, room)?;
            let retry = !ok
                && v["action"] == "stop"
                && room != self.db.active
                && latest["active"] == true
                && latest["source"] == v["source"]
                && latest["step"] == v["step"]
                && latest["item"] == v["item"];
            self.notify(
                json!({"event":"work_ack","room":room,"key":v["key"],"ok":ok,"work":latest,"retry_here":retry}),
            )?;
            self.updated.push(room);
            return Ok(());
        }
        let c = Change {
            device: &self.db.device,
            request: v["key"].as_str().context("missing key")?,
            room,
            item: v["item"].as_i64().context("subject")?,
            expected: v["revision"].as_i64().context("revision")?,
            step: v["step"].as_i64().unwrap_or(0),
            action: v["action"].as_str().context("action")?,
            scope: v["scope"].as_str().unwrap_or_default(),
        };
        let tx = self.db.db.unchecked_transaction()?;
        let finding: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM discoveries WHERE room=?)",
            [room],
            |r| r.get(0),
        )?;
        let outcome = finding.then(|| change(&tx, &c));
        let closed = matches!(&outcome,Some(Err(e)) if e.to_string()=="closed");
        let ok = matches!(outcome, Some(Ok(_)));
        if ok {
            tx.commit()?
        } else {
            tx.rollback()?
        }
        let latest = status(&self.db.db, room)?;
        self.notify(
            json!({"event":"work_ack","room":room,"key":v["key"],"ok":ok,"work":latest,
            "notice": if closed {speech::CLOSED} else {""}}),
        )?;
        self.updated.push(room);
        Ok(())
    }
}
