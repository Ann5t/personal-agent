//! Reuse the read-only, ephemeral model channel used for side questions.
//! No repository, shell, network, private project files or execution tools.
use super::*;

pub(crate) struct Check {
    pub(crate) id: i64,
    pub(crate) room: i64,
    pub(crate) device: String,
    pub(crate) spare: bool,
    attempt: i64,
}

impl Check {
    pub(crate) fn allowed(&self, db: &Connection) -> Result<bool> {
        let Some(turn)=db.query_row("SELECT source FROM work_allowed WHERE id=? AND attempt=? AND state IN ('running','returning')",
            [self.id,self.attempt],|r|r.get::<_,i64>(0)).optional()? else{return Ok(false)};
        crate::changes::check(db, turn, false)
    }
    pub(crate) fn dispatch(&self, db: &Connection, size: usize) -> Result<bool> {
        let tx =
            rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
        ensure!(self.allowed(&tx)?, "revoked");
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
        let tx = s.db.db.unchecked_transaction()?;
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
        let (final_state, reason) = if before == "stopping" {
            ("cancelled", "")
        } else if !self.allowed(&tx)? {
            ("interrupted", "原许可或资料已变，未采用在途结果")
        } else if state == "complete" && !answer.trim().is_empty() {
            let text = if self.spare {
                corroborate(&tx, self.id, answer)?
            } else {
                Some(answer.trim().to_owned())
            };
            let body = format!(
                "本次范围 · {scope}\n\n{}",
                text.as_deref().unwrap_or_default()
            );
            if is_manual {
                output = Some(manual::publish(&tx, self.room, item, &body)?);
                ("done", "")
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
                    "done",
                    if text.is_none() {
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
            "UPDATE work_items SET revision=revision+1,checked=coalesce(
            (SELECT basis FROM work_steps WHERE id=?),source),touched=unixepoch()
            WHERE id=?",
            [self.id, item],
        )?;
        tx.commit()?;
        s.updated.push(self.room);
        Ok(())
    }
}

/// A background observation must point at actual text, even when the
/// proposed conclusion sounds convincing. A quotation is not a proof.
fn corroborate(db: &Connection, id: i64, answer: &str) -> Result<Option<String>> {
    let Ok(v) = serde_json::from_str::<Value>(answer) else {
        return Ok(None);
    };
    let Some(quote) = v["quote"]
        .as_str()
        .map(str::trim)
        .filter(|s| (4..=320).contains(&s.chars().count()))
    else {
        return Ok(None);
    };
    let Some(result) = v["result"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let found=db.query_row("SELECT EXISTS(SELECT 1 FROM work_allowed a JOIN turns t ON t.seq IN (a.source,a.basis)
        WHERE a.id=?1 AND (instr(substr(t.prompt,1,8000),?2)>0 OR instr(substr(t.reply,1,20000),?2)>0))",
        params![id,quote],|r|r.get::<_,bool>(0))?;
    Ok(found.then(|| format!("据原文「{quote}」\n\n{result}")))
}

// Only new evidence from this finding can schedule another check. Reading,
// asking about progress or an unrelated project change does not qualify.
fn schedule(db: &Connection) -> Result<()> {
    let candidate = db
        .query_row(
            "SELECT w.id,w.watcher,w.revision,
        coalesce((SELECT max(t.seq) FROM turns t JOIN turn_trace u ON u.turn=t.seq
            WHERE t.room=w.room AND t.prompt!='' AND t.state='complete'
            AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)),w.source) AS basis
        FROM work_visible w JOIN follows f ON f.project=w.project AND f.allowed=1
        JOIN discoveries d ON d.initial=w.source JOIN devices h ON h.id=w.watcher AND h.revoked=0
        WHERE w.watching AND NOT EXISTS(SELECT 1 FROM work_steps WHERE item=w.id AND ended IS NULL)
        AND (w.checked IS NULL OR w.checked<basis) ORDER BY w.touched,w.id LIMIT 1",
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
        db.execute("INSERT OR IGNORE INTO work_steps(item,device,scope,source_revision,mode,state,basis)
            SELECT ?,?,?,?,'spare','queued',? FROM work_visible WHERE id=? AND revision=? AND watching",
            params![item,device,CHECK,revision,basis,item,revision])?;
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
            self.next_idle_check = Instant::now() + Duration::from_secs(5);
            schedule(db)?;
        }
        let candidate=db.query_row("SELECT a.id,a.device,a.room,a.scope,a.attempt+1,substr(t.reply,1,20000),
            a.mode='spare',substr(t.prompt,1,8000),substr(b.prompt,1,8000),substr(b.reply,1,20000)
            FROM work_allowed a JOIN turns t ON a.source=t.seq LEFT JOIN turns b ON b.seq=a.basis AND b.seq!=t.seq
            WHERE (a.mode='normal' OR ?) AND a.state='queued'
              AND NOT EXISTS(SELECT 1 FROM change_holds h WHERE h.turn=a.source AND h.level!='uncertain')
              AND NOT EXISTS(SELECT 1 FROM change_steps m WHERE m.turn=a.source AND m.stale)
            ORDER BY a.mode,a.attempt,a.id LIMIT 1",[idle],
            |r|Ok((Check{id:r.get(0)?,device:r.get(1)?,room:r.get(2)?,attempt:r.get(4)?,spare:r.get(6)?},
                r.get::<_,String>(3)?,r.get::<_,String>(5)?,r.get::<_,String>(7)?,r.get::<_,Option<String>>(8)?,r.get::<_,Option<String>>(9)?))).optional()?;
        let Some((check, scope, source, question, more, reply)) = candidate else {
            return Ok(());
        };
        let input = json!({"request":scope,"reference":source,"question":question,"update":more,"answer":reply}).to_string();
        if check.spare && !budget::check_ready(db, input.len())? {
            return Ok(());
        }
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
