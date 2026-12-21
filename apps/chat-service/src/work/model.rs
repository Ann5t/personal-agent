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
        let Some((source,basis))=db.query_row(
            "SELECT source,basis FROM work_allowed WHERE id=? AND attempt=? AND state IN ('running','returning')",
            [self.id,self.attempt],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Option<i64>>(1)?))).optional()? else{return Ok(false)};
        inputs_current(db, source, basis)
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
        let (final_state, reason) = if before == "stopping" {
            ("cancelled", "")
        } else if !self.allowed(&tx)? {
            ("interrupted", "原许可或资料已变，未采用在途结果")
        } else if state == "complete" && !answer.trim().is_empty() {
            let text = if self.spare {
                format_result_with_matching_quote(&tx, self.id, answer)?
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
            "UPDATE work_items SET revision=revision+1,touched=unixepoch() WHERE id=?",
            [item],
        )?;
        tx.commit()?;
        s.updated.push(self.room);
        Ok(())
    }
}

fn format_result_with_matching_quote(
    db: &Connection,
    id: i64,
    answer: &str,
) -> Result<Option<String>> {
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

fn inputs_current(db: &Connection, source: i64, basis: Option<i64>) -> Result<bool> {
    for turn in [Some(source), basis.filter(|&t| t != source)]
        .into_iter()
        .flatten()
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

// Only new evidence from this finding can schedule another check. Reading,
// asking about progress or an unrelated project change does not qualify.
fn schedule(db: &Connection) -> Result<()> {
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
          WHERE w.watching AND NOT EXISTS(SELECT 1 FROM work_steps WHERE item=w.id AND ended IS NULL))
         SELECT id,watcher,revision,basis FROM latest l WHERE (checked IS NULL OR checked<basis)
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
        let Some((check, input)) = candidate(db, idle, &mut self.review_after, |size| {
            budget::check_ready(db, size)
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
    ready: impl Fn(usize) -> Result<bool>,
) -> Result<Option<(Check, String)>> {
    let mut steps = db.prepare_cached(
        "SELECT a.id,a.device,a.room,a.scope,a.attempt+1,a.mode='spare',a.source,a.basis
        FROM work_allowed a WHERE (a.mode='normal' OR ?1) AND a.state='queued'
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
                    attempt: r.get(4)?,
                    spare: r.get(5)?,
                },
                r.get::<_, i64>(6)?,
                r.get::<_, Option<i64>>(7)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (check, source, basis, scope) in candidates {
        if check.spare {
            *after = check.id;
        }
        let input=db.prepare_cached(
            "SELECT substr(t.reply,1,20000),substr(t.prompt,1,8000),substr(b.prompt,1,8000),substr(b.reply,1,20000)
             FROM turns t LEFT JOIN turns b ON b.seq=?2 AND b.seq!=t.seq WHERE t.seq=?1")?
            .query_row(params![source,basis], |r|Ok(json!({"request":scope,
                "reference":r.get::<_,String>(0)?,"question":r.get::<_,String>(1)?,
                "update":r.get::<_,Option<String>>(2)?,"answer":r.get::<_,Option<String>>(3)?}).to_string()))?;
        if (!check.spare || ready(input.len())?) && inputs_current(db, source, basis)? {
            return Ok(Some((check, input)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
