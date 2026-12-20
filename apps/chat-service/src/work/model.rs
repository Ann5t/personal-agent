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
        Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM work_allowed WHERE id=? AND attempt=? AND state IN ('running','returning'))",
            [self.id,self.attempt],|r|r.get(0))?)
    }
    pub(crate) fn dispatch(&self, db: &Connection) -> Result<()> {
        ensure!(db.execute("UPDATE work_steps SET issued=unixepoch() WHERE id=? AND attempt=? AND issued IS NULL
            AND state='running' AND id IN (SELECT id FROM work_allowed)",[self.id,self.attempt])?==1,"revoked");
        Ok(())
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
        let (final_state, reason) = if before == "stopping" {
            ("cancelled", "")
        } else if !self.allowed(&tx)? {
            ("interrupted", "原许可或资料已变，未采用在途结果")
        } else if state == "complete" && !answer.trim().is_empty() {
            let body = format!("本次范围 · {scope}\n\n{}", answer.trim());
            let repeat: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM discovery_results x
              JOIN turns t ON x.seq=t.seq WHERE x.room=? AND t.reply=?)",
                params![self.room, body],
                |r| r.get(0),
            )?;
            if !repeat {
                discovery::results::publish(&tx, self.room, &origin, &body)?;
            }
            (
                "done",
                if repeat {
                    "与上次相同，未重复提醒"
                } else {
                    ""
                },
            )
        } else if state == "interrupted" {
            ("interrupted", "上一步已中断，先核对进度再交办")
        } else {
            ("failed", "这次核对未完成，请检查模型连接后重试")
        };
        tx.execute(
            "UPDATE work_steps SET state=?,reason=?,ended=unixepoch(),
            output=(SELECT seq FROM discovery_results WHERE room=? AND origin=?) WHERE id=?",
            params![final_state, reason, self.room, origin, self.id],
        )?;
        tx.execute("UPDATE work_items SET revision=revision+1,checked=coalesce(
            (SELECT revision FROM follows f WHERE f.project=work_items.project),0),touched=unixepoch()
            WHERE id=?",[item])?;
        tx.commit()?;
        s.updated.push(self.room);
        Ok(())
    }
}

impl Session {
    pub(crate) fn next_check(&mut self, work: &Path) -> Result<()> {
        if self.model_closed || !self.margins.slot() {
            return Ok(());
        }
        let db = &self.db.db;
        let candidate=db.query_row("SELECT a.id,a.device,a.room,a.scope,a.attempt+1,substr(t.reply,1,20000)
            FROM work_allowed a JOIN turns t ON a.source=t.seq WHERE a.mode='normal' AND a.state='queued'
            ORDER BY a.id LIMIT 1",[],
            |r|Ok((Check{id:r.get(0)?,device:r.get(1)?,room:r.get(2)?,attempt:r.get(4)?,spare:false},
                r.get::<_,String>(3)?,r.get::<_,String>(5)?))).optional()?;
        let Some((check, scope, source)) = candidate else {
            return Ok(());
        };
        let input = json!({"request":scope,"reference":source}).to_string();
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
