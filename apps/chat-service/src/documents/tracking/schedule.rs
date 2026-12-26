use super::*;
use crate::Session;
use inputs::{Input, Match, Task};
use std::path::Path;

pub(super) fn notice(s: &str, t: &Task) -> bool {
    !any(
        s,
        &[
            "猜",
            "听说",
            "传闻",
            "不确定",
            "往年",
            "去年",
            "上学期",
            "上届",
            "别的班",
            "其他班",
            "隔壁班",
            "草案",
            "可能",
            "如果",
            "假设",
            "模拟通知",
            "示例",
            "样例",
        ],
    ) && any(
        s,
        &[
            "正式通知",
            "教务处",
            "学院通知",
            "任课老师",
            "老师通知",
            "老师刚说",
            "老师说",
            "老师确认",
            "正式要求",
            "考务通知",
            "已确认",
            "确认为",
            "改为",
            "最终要求",
            "official notice",
        ],
    ) && (!t.request.contains("考试") || any(s, &["考", "携带", "范围", "资料", "试卷"]))
        && !s.trim_end().ends_with(['?', '？'])
}

pub(super) fn take(db: &Connection) -> Result<Option<Revision>> {
    let id = db
        .prepare_cached(
            "SELECT w.id FROM document_tasks w
      WHERE w.state='open' AND w.dirty=1
      AND NOT EXISTS(SELECT 1 FROM document_tasks job WHERE job.doc=w.doc AND job.state='running')
      AND NOT EXISTS(SELECT 1 FROM document_intents i WHERE i.doc=w.doc)
      AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.room=w.room AND t.state='running')
      ORDER BY w.id LIMIT 1",
        )?
        .query_row([], |r| r.get::<_, i64>(0))
        .optional()?;
    let Some(id) = id else { return Ok(None) };
    let tx = immediate(db)?;
    let result = prepare(&tx, id)?;
    tx.commit()?;
    Ok(result)
}
fn prepare(db: &Connection, id: i64) -> Result<Option<Revision>> {
    if db.execute(
        "UPDATE document_tasks SET dirty=0 WHERE id=? AND dirty=1 AND state='open'",
        [id],
    )? == 0
    {
        return Ok(None);
    }
    let Some(t) = Task::load(db, id)? else {
        return Ok(None);
    };
    if t.stopped(db)? {
        db.execute(
            "UPDATE document_tasks SET state='closed',reason='已按你的要求停止' WHERE id=?",
            [id],
        )?;
        return Ok(None);
    }
    let Some(cue) = t.confirmed(db)? else {
        let reason = if t.cue == "*" {
            "等你确认全部传完".into()
        } else {
            format!("等你说「{}」", t.cue)
        };
        db.execute(
            "UPDATE document_tasks SET reason=? WHERE id=?",
            params![reason, id],
        )?;
        return Ok(None);
    };
    let inputs = match inputs::find(db, &t)? {
        Match::Full(ready) => ready,
        Match::Missing(reason) => {
            if !t.tracking || !reason.is_empty() {
                db.execute(
                    "UPDATE document_tasks SET reason=? WHERE id=?",
                    params![reason, id],
                )?;
            }
            return Ok(None);
        }
    };
    let base = access(db, t.room, t.doc, true)?.version;
    let fingerprint = sha256_text(
        &json!([
            t.round,
            inputs.iter().map(|i| &i.digest).collect::<Vec<_>>()
        ])
        .to_string(),
    );
    let keys: Vec<Value> = inputs.iter().map(Input::key).collect();
    if db.execute(
        "INSERT OR IGNORE INTO document_runs(task,inputs,fingerprint,base,page_limit) VALUES(?,?,?,?,?)",
        params![id, json!(keys).to_string(), fingerprint, base,inputs[0].limit],
    )? != 1
    {
        return Ok(None);
    }
    let run = db.last_insert_rowid();
    for a in &inputs {
        db.execute(
            "INSERT INTO document_bases(run,asset,turn,digest) VALUES(?,?,?,?)",
            params![run, a.asset, a.turn, a.digest],
        )?;
    }
    db.execute("UPDATE document_tasks SET state='running',accepted=nullif(?,0),reason='核对原件和最新文稿' WHERE id=?",[cue,id])?;
    Ok(Some(Revision::new(t, run, base, inputs)))
}

pub(super) fn expire(db: &Connection) -> Result<Vec<i64>> {
    if !db.prepare_cached("SELECT EXISTS(SELECT 1 FROM date_updates)
       OR EXISTS(SELECT 1 FROM document_tasks WHERE state IN ('open','running','check') AND deadline<=unixepoch())
       OR EXISTS(SELECT 1 FROM lost_deadlines)")?.query_row([],|r|r.get::<_,bool>(0))?{
        return Ok(vec![])
    }
    let tx = immediate(db)?;
    let mut changed = Vec::new();
    for sql in [
        "UPDATE document_tasks SET state='closed',reason='改期消息已失效，已停止跟进。请重新交代使用日期。',schedule_source=NULL,deadline=NULL,occasion=''
         WHERE id IN (SELECT id FROM lost_deadlines) RETURNING doc",
        "UPDATE document_tasks SET state='closed',reason='已到使用期限，本次跟进结束'
         WHERE state IN ('open','running','check') AND deadline<=unixepoch() RETURNING doc",
        "DELETE FROM date_updates RETURNING doc",
    ] {
        changed.extend(tx.prepare_cached(sql)?.query_map([], |r| r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?);
    }
    tx.commit()?;
    Ok(changed)
}

impl Session {
    pub(crate) fn next_revision(&mut self, work: &Path) -> Result<()> {
        if self.model_closed || !self.margins.slot() {
            return Ok(());
        }
        for doc in expire(&self.db.db)? {
            self.document_changed(doc, None)?
        }
        if let Some(mut job) = take(&self.db.db)? {
            self.document_changed(job.doc(), None)?;
            match job.first(&self.db.db) {
                Ok(input) => self.start_revision(job, input, work)?,
                Err(_) => job.finish(self, "failed", "")?,
            }
        }
        Ok(())
    }
}
