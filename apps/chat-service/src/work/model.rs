//! Reuse the read-only, ephemeral model channel used for side questions.
//! No repository, shell, network, private project files or execution tools.
use super::*;
mod pages;
mod probes;
mod signals;

pub(crate) struct Check {
    pub(crate) id: i64,
    pub(crate) room: i64,
    pub(crate) device: String,
    pub(crate) spare: bool,
    attempt: i64,
    reading: pages::Reading,
}

impl Check {
    pub(crate) fn allowed(&self, db: &Connection) -> Result<bool> {
        let Some((source,basis))=db.query_row(
            "SELECT source,basis FROM work_allowed WHERE id=? AND attempt=? AND state IN ('running','returning')",
            [self.id,self.attempt],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Option<i64>>(1)?))).optional()? else{return Ok(false)};
        inputs_current(db, self.id, source, basis)
    }
    pub(crate) fn dispatch(&self, db: &Connection, size: usize) -> Result<bool> {
        let tx =
            rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
        if !self.allowed(&tx)? {
            tx.commit()?;
            bail!("revoked");
        }
        if !budget::issue(&tx, self.id, size, self.spare)? {
            tx.execute("UPDATE work_steps SET state='queued',attempt=attempt+1,reason='等待可用余量' WHERE id=? AND attempt=? AND issued IS NULL",
                [self.id,self.attempt])?;
            tx.commit()?;
            return Ok(false);
        }
        ensure!(tx.execute("UPDATE work_steps SET issued=unixepoch(),charge=mode,reason='' WHERE id=? AND attempt=? AND issued IS NULL
            AND state='running' AND id IN (SELECT id FROM work_allowed)",[self.id,self.attempt])?==1,"revoked");
        tx.commit()?;
        Ok(true)
    }
    pub(crate) fn finish(self, s: &mut Session, state: &str, answer: &str) -> Result<()> {
        let tx = crate::store::immediate(&s.db.db)?;
        let Some((item, before, scope)) = tx
            .query_row(
                "SELECT item,state,scope FROM work_steps
              WHERE id=? AND attempt=? AND ended IS NULL",
                [self.id, self.attempt],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(());
        };
        let origin = format!("check/{}", self.id);
        let mut output: Option<i64> = None;
        let is_manual = tx.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM discoveries WHERE room=?)",
            [self.room],
            |r| r.get::<_, bool>(0),
        )?;
        let valid = before != "stopping" && self.allowed(&tx)?;
        let (issued, failures): (bool, i64) = tx.query_row(
            "SELECT issued IS NOT NULL,failures FROM work_steps WHERE id=?",
            [self.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if valid && self.spare && !issued && state != "complete" {
            // Never retry a request that could have been sent. Before dispatch
            // the same bounded step has at most two retries, including restarts.
            let delay = match failures {
                0 => 60,
                1 => 300,
                _ => 0,
            };
            if delay > 0 {
                tx.execute(
                    "UPDATE work_steps SET state='queued',failures=failures+1,
                  retry_at=unixepoch()+?,reason='模型未连接，稍后重试' WHERE id=?",
                    [delay, self.id],
                )?;
                tx.commit()?;
                s.updated.push(self.room);
                return Ok(());
            }
            tx.execute(
                "UPDATE work_items SET checked=max(coalesce(checked,source),coalesce(
                (SELECT basis FROM work_steps WHERE id=?1),source)) WHERE id=?2",
                [self.id, item],
            )?;
        }
        let response = if valid && self.spare && state == "complete" {
            format_result_with_matching_quote(&tx, &self, answer)?
        } else {
            Review::Text(answer.trim().to_owned())
        };
        let gap;
        let (final_state, reason) = if before == "stopping" {
            ("cancelled", "")
        } else if !valid {
            ("interrupted", "原许可或资料已变，未采用在途结果")
        } else if self.spare && !issued && state != "complete" {
            (
                "failed",
                "模型连接连续失败，已停止重试。有新补充或重新交办时再试。",
            )
        } else if matches!(response, Review::Invalid) {
            ("failed", "核对未通过，返回格式或引用原文有误。")
        } else if let Review::Waiting(why) = response {
            ("done", why)
        } else if state == "complete" && !answer.trim().is_empty() {
            let text = match response {
                Review::Text(t) => Some(t),
                Review::Empty | Review::Invalid | Review::Waiting(_) => None,
            };
            gap = if self.reading.unread > 0 {
                format!("仅核对部分内容，还有 {} 字未读。", self.reading.unread)
            } else {
                String::new()
            };
            let outcome = if gap.is_empty() { "done" } else { "partial" };
            let mut body = format!("本次范围 · {scope}\n\n");
            if !gap.is_empty() {
                body.push_str(&gap);
                body.push_str("\n\n");
            }
            body.push_str(text.as_deref().unwrap_or_default());
            if is_manual {
                output = Some(manual::publish(&tx, self.room, item, &body)?);
                (outcome, gap.as_str())
            } else {
                let repeat: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM discovery_results x
              JOIN turns t ON x.seq=t.seq WHERE x.room=? AND t.reply=?)",
                    params![self.room, body],
                    |r| r.get(0),
                )?;
                if !repeat && text.is_some() {
                    discovery::results::publish(&tx, self.room, &origin, &body)?;
                }
                (
                    outcome,
                    if !gap.is_empty() {
                        gap.as_str()
                    } else if text.is_none() {
                        "暂无可核对的新依据"
                    } else if repeat {
                        "与上次相同，未重复提醒"
                    } else {
                        ""
                    },
                )
            }
        } else if state == "interrupted" {
            ("interrupted", "上一步已中断，先核对进度再交办")
        } else {
            ("failed", "这次核对未完成，请检查模型连接后重试")
        };
        tx.execute(
            "UPDATE work_steps SET state=?,reason=?,ended=unixepoch(),
            output=coalesce(?,(SELECT seq FROM discovery_results WHERE room=? AND origin=?)) WHERE id=?",
            params![final_state, reason, output, self.room, origin, self.id],
        )?;
        tx.execute(
            "UPDATE work_items SET revision=revision+1,touched=unixepoch() WHERE id=?",
            [item],
        )?;
        tx.commit()?;
        s.updated.push(self.room);
        Ok(())
    }
}

enum Review {
    Waiting(&'static str),
    Empty,
    Invalid,
    Text(String),
}

fn format_result_with_matching_quote(
    db: &Connection,
    check: &Check,
    answer: &str,
) -> Result<Review> {
    let Ok(Value::Object(v)) = serde_json::from_str::<Value>(answer) else {
        return Ok(Review::Invalid);
    };
    if v.is_empty() {
        return Ok(Review::Empty);
    }
    if v.contains_key("experiment") {
        return probes::suggest(db, check, &Value::Object(v));
    }
    let (Some(quote), Some(result)) = (
        v.get("quote").and_then(Value::as_str).map(str::trim),
        v.get("result").and_then(Value::as_str).map(str::trim),
    ) else {
        return Ok(Review::Invalid);
    };
    if v.len() != 2
        || !(4..=320).contains(&quote.chars().count())
        || result.is_empty()
        || result.chars().count() > 3000
    {
        return Ok(Review::Invalid);
    }
    if probes::observed(db, check.id, quote)? {
        return Ok(Review::Text(format!(
            "据离线实验记录「{quote}」\n\n{result}"
        )));
    }
    if !check.quoted(db, quote)? {
        return Ok(Review::Invalid);
    }
    Ok(Review::Text(format!("据原文「{quote}」\n\n{result}")))
}

fn inputs_current(db: &Connection, id: i64, source: i64, basis: Option<i64>) -> Result<bool> {
    let extras = db
        .prepare_cached("SELECT turn FROM work_supplements WHERE step=? ORDER BY turn")?
        .query_map([id], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for turn in [Some(source), basis.filter(|&t| t != source)]
        .into_iter()
        .flatten()
        .chain(extras)
    {
        if !crate::changes::check(db, turn, false)?
            || db
                .prepare_cached("SELECT EXISTS(SELECT 1 FROM change_steps WHERE turn=? AND late)")?
                .query_row([turn], |r| r.get::<_, bool>(0))?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn schedule(db: &Connection) -> Result<()> {
    signals::collect(db)?;
    // Incorporate supplements that arrived while a check waited for headroom.
    // An issued check owns its immutable snapshot and is never replaced here.
    db.execute("UPDATE work_steps SET state='interrupted',reason='已有新补充，合并核对',ended=unixepoch()
       WHERE mode='spare' AND state='queued' AND issued IS NULL AND basis IS NOT NULL
       AND (EXISTS(SELECT 1 FROM work_items w JOIN rooms r ON r.id=w.room
         JOIN follows f ON f.project=r.project AND f.allowed JOIN turns t ON t.room=r.id
         JOIN turn_trace u ON u.turn=t.seq WHERE w.id=work_steps.item AND t.seq>work_steps.basis
           AND t.prompt!='' AND t.state='complete' AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq))
        OR EXISTS(SELECT 1 FROM fresh_work_clues c WHERE c.item=work_steps.item AND NOT EXISTS(
          SELECT 1 FROM work_supplements u WHERE u.step=work_steps.id AND u.turn=c.turn)))",[])?;
    let candidate = db
        .query_row(
            "WITH latest AS (
          SELECT w.id,w.watcher,w.revision,w.checked,w.source,w.touched,
            coalesce((SELECT max(t.seq) FROM turns t JOIN turn_trace u ON u.turn=t.seq
                JOIN follows access ON access.project=r.project AND access.allowed=1
                WHERE t.room=w.room AND t.prompt!='' AND t.state='complete'
                AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)),w.source) AS basis
          FROM work_visible w JOIN follows f ON f.project=w.project AND f.allowed=1
          JOIN discoveries d ON d.initial=w.source JOIN devices h ON h.id=w.watcher AND h.revoked=0
          JOIN rooms r ON r.id=w.room
          WHERE w.watching AND NOT EXISTS(SELECT 1 FROM work_steps WHERE item=w.id AND ended IS NULL)
            AND NOT EXISTS(SELECT 1 FROM work_probes p JOIN experiments e ON p.experiment=e.id
                WHERE p.item=w.id AND e.state IN ('queued','running')))
         SELECT id,watcher,revision,basis FROM latest l WHERE (checked IS NULL OR checked<basis OR
            EXISTS(SELECT 1 FROM fresh_work_clues c WHERE c.item=l.id) OR
            EXISTS(SELECT 1 FROM work_observations o WHERE o.item=l.id AND NOT o.used))
          AND NOT EXISTS (SELECT 1 FROM work_blocked x WHERE x.turn IN (l.source,l.basis))
         ORDER BY touched,id LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    if let Some((item, device, revision, basis)) = candidate {
        db.execute("INSERT OR IGNORE INTO work_steps(item,device,scope,source_revision,mode,state,basis,observation)
            SELECT ?,?,?,?,'spare','queued',?,(SELECT max(experiment) FROM work_observations o WHERE o.item=w.id)
             FROM work_visible w WHERE id=? AND revision=? AND watching",
            params![item,device,"根据当前证据复核这条发现，比较反例与可行的验证办法",revision,basis,item,revision])?;
    }
    Ok(())
}

impl Session {
    pub(crate) fn next_check(&mut self, work: &Path) -> Result<()> {
        if self.model_closed || !self.margins.slot() {
            return Ok(());
        }
        let db = &self.db.db;
        let idle = self.next_idle_check <= Instant::now();
        if idle {
            db.execute("UPDATE work_steps SET state='interrupted',reason='依据已撤回或答复已过期，请取得新答复',ended=unixepoch()
                WHERE id IN (SELECT id FROM work_obsolete)",[])?;
        }
        if idle {
            self.next_idle_check = Instant::now() + Duration::from_secs(5);
            schedule(db)?;
        }
        let mut batch=if idle && self.margins.spare_slot() && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_steps WHERE mode='spare' AND state='queued' AND ended IS NULL AND retry_at<=unixepoch())",
            [],|r|r.get::<_,bool>(0))? {budget::Batch::open(db)?}else{None};
        let Some((check, input)) =
            candidate(db, batch.is_some(), &mut self.review_after, |id, size| {
                batch.as_mut().context("spare check")?.ready(db, id, size)
            })?
        else {
            return Ok(());
        };
        if db.execute(
            "UPDATE work_steps SET state='running',attempt=attempt+1 WHERE id=? AND state='queued'
             AND id IN (SELECT id FROM work_allowed)",
            [check.id],
        )? != 1
        {
            return Ok(());
        }
        self.updated.push(check.room);
        self.start_check(check, input, work)
    }
}

// Round-robin only the spare queue. Keep each service tick small and leave
// oversized inputs waiting for better evidence instead of opening a thread.
fn candidate(
    db: &Connection,
    idle: bool,
    after: &mut i64,
    mut ready: impl FnMut(i64, usize) -> Result<bool>,
) -> Result<Option<(Check, String)>> {
    let mut steps = db.prepare_cached(
        "SELECT a.id,a.device,a.room,a.attempt+1,a.mode='spare',a.source,a.basis
        FROM work_allowed a WHERE (a.mode='normal' OR ?1) AND a.state='queued' AND a.retry_at<=unixepoch()
        AND (a.mode='normal' OR NOT EXISTS(
          SELECT 1 FROM research_findings f JOIN research_paths p ON p.id=f.path
          JOIN occupied_research o ON o.project=p.project AND o.root=p.root WHERE f.room=a.room))
        AND NOT EXISTS (SELECT 1 FROM work_supplements u JOIN work_blocked b ON b.turn=u.turn WHERE u.step=a.id)
        AND NOT EXISTS(SELECT 1 FROM work_blocked h WHERE h.turn IN (a.source,a.basis))
        ORDER BY a.mode, CASE WHEN a.mode='normal' THEN a.attempt ELSE a.id<=?2 END, a.id LIMIT 12",
    )?;
    // Close the read cursor before checking changes, which may append alerts.
    let candidates = steps
        .query_map(params![idle, *after], |r| {
            Ok((
                Check {
                    id: r.get(0)?,
                    device: r.get(1)?,
                    room: r.get(2)?,
                    attempt: r.get(3)?,
                    spare: r.get(4)?,
                    reading: pages::Reading::default(),
                },
                r.get::<_, i64>(5)?,
                r.get::<_, Option<i64>>(6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (mut check, source, basis) in candidates {
        if check.spare {
            *after = check.id;
        }
        let input = check.first_page(db)?;
        if (!check.spare || ready(check.id, input.len())?)
            && inputs_current(db, check.id, source, basis)?
        {
            return Ok(Some((check, input)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
