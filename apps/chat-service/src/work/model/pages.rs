//! One authorized check, one sequential cursor. No turn or room ID is
//! accepted from the model. The page number is never a new grant.
use super::*;

const QUESTION: i64 = 8_000;
const REPLY: i64 = 20_000;

#[derive(Default)]
pub(super) struct Reading {
    index: i64,
    pub(super) unread: i64,
    bytes: usize,
    pub(super) lab_grant: Option<i64>,
}

pub(super) fn page(db: &Connection, id: i64, index: i64) -> Result<(String, i64)> {
    // Work on character offsets so a page never splits a Unicode character.
    // Finished turns are immutable. Re-query the live grant on every page.
    let mut pages = db.prepare_cached(
        "SELECT a.scope,substr(t.prompt,?2*?4+1,?4),substr(t.reply,?2*?3+1,?3),
         substr(b.prompt,?2*?4+1,?4),substr(b.reply,?2*?3+1,?3),
         max(0,length(t.prompt)-(?2+1)*?4)+max(0,length(t.reply)-(?2+1)*?3)
         +max(0,coalesce(length(b.prompt),0)-(?2+1)*?4)+max(0,coalesce(length(b.reply),0)-(?2+1)*?3)
         FROM work_allowed a JOIN turns t ON t.seq=a.source
         LEFT JOIN turns b ON b.seq=a.basis AND b.seq!=t.seq WHERE a.id=?1",
    )?;
    let offset = index * QUESTION;
    let end = offset + QUESTION;
    let prior_left: i64 = db.query_row(
        "SELECT max(0,coalesce(max(until_char),0)-?2) FROM work_supplements WHERE step=?1",
        [id, end],
        |r| r.get(0),
    )?;
    let mut older=db.prepare_cached("SELECT u.at_char,
        substr(t.prompt,max(1,?2-u.at_char+1),max(0,?3-max(u.at_char,?2))),
        substr(t.reply,max(1,?2-u.at_char-length(t.prompt)+1),max(0,?3-max(u.at_char+length(t.prompt),?2)))
        ,u.external FROM work_supplements u JOIN turns t ON t.seq=u.turn WHERE u.step=?1 AND u.until_char>?2 AND u.at_char<?3
        ORDER BY u.until_char")?;
    let supplements = older
        .query_map([id, offset, end], |r| {
            Ok(json!({"offset":r.get::<_,i64>(0)?,
        "question":r.get::<_,String>(1)?,"answer":r.get::<_,String>(2)?,"other_project_chat":r.get::<_,bool>(3)?}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut page = pages.query_row(params![id, index, REPLY, QUESTION], |r| {
        let unread = r.get::<_, i64>(5)? + prior_left;
        let mut v = json!({"reference":r.get::<_,String>(2)?,"question":r.get::<_,String>(1)?,
            "update":r.get::<_,Option<String>>(3)?,"answer":r.get::<_,Option<String>>(4)?,
            "unread":unread,"next":(unread>0).then_some(index+1)});
        if !supplements.is_empty() {
            v["earlier_updates"] = Value::Array(supplements);
        }
        if index == 0 {
            v["request"] = json!(r.get::<_, String>(0)?);
        }
        Ok((v, unread))
    })?;
    if index == 0
        && let Some(project) = db
            .query_row(
                "SELECT project FROM work_allowed WHERE id=? AND mode='spare'",
                [id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
    {
        page.0["simulation_allowed"] = json!(execution::lab::active(db, project));
        let receipts = probes::history(db, id)?;
        if !receipts.is_empty() {
            page.0["observations"] = json!(receipts);
        }
    }
    Ok((page.0.to_string(), page.1))
}

impl Check {
    pub(super) fn first_page(&mut self, db: &Connection) -> Result<String> {
        let lab_grant = probes::grant(db, self.id)?;
        let (text, unread) = page(db, self.id, 0)?;
        self.reading = Reading {
            index: 0,
            bytes: text.len(),
            unread,
            lab_grant,
        };
        Ok(text)
    }
    pub(crate) fn tools(&self) -> Value {
        if self.reading.unread == 0 {
            return json!([]);
        }
        json!([{"type":"function","name":"read_check_page",
        "description":"Continue this check only. Pass exactly the next cursor in the last response. Append each field to the same field of the previous page. Merge earlier_updates by offset in ascending order before the final update and answer. Stop at next=null. If unavailable, report incomplete coverage and do not retry.",
        "inputSchema":{"type":"object","properties":{"cursor":{"type":"integer","minimum":1}},
        "required":["cursor"],"additionalProperties":false}}])
    }
    pub(crate) fn more(&mut self, db: &Connection, args: &Value) -> Result<String> {
        let index = self.reading.index + 1;
        ensure!(
            self.reading.unread > 0
                && args.as_object().is_some_and(|o| o.len() == 1)
                && args["cursor"].as_i64() == Some(index),
            "stale cursor"
        );
        let tx = crate::store::immediate(db)?;
        if !self.allowed(&tx)? {
            tx.commit()?;
            bail!("revoked");
        }
        let spare = tx.query_row(
            "SELECT mode='spare' FROM work_allowed WHERE id=? AND state='running'",
            [self.id],
            |r| r.get::<_, bool>(0),
        )?;
        ensure!(spare == self.spare, "scope changed");
        let (text, unread) = page(&tx, self.id, index)?;
        ensure!(unread < self.reading.unread, "no progress");
        let bytes = self.reading.bytes.checked_add(text.len()).context("size")?;
        ensure!(!spare || execution::spare_ready(&tx), "foreground first");
        budget::extend_check(&tx, self.id, bytes, spare)?;
        tx.commit()?;
        self.reading = Reading {
            index,
            bytes,
            unread,
            lab_grant: self.reading.lab_grant,
        };
        Ok(text)
    }
    pub(super) fn quoted(&self, db: &Connection, quote: &str) -> Result<bool> {
        let pages = self.reading.index + 1;
        Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM work_allowed a JOIN turns t ON t.seq IN (a.source,a.basis)
            WHERE a.id=?1 AND (instr(substr(t.prompt,1,?3),?2)>0 OR instr(substr(t.reply,1,?4),?2)>0))
            OR EXISTS(SELECT 1 FROM work_allowed a JOIN work_supplements u ON u.step=a.id
              JOIN turns t ON t.seq=u.turn AND (t.room=a.room OR u.external)
              WHERE a.id=?1 AND u.at_char<?3 AND (instr(substr(t.prompt,1,?3-u.at_char),?2)>0
                OR instr(substr(t.reply,1,max(0,?3-u.at_char-length(t.prompt))),?2)>0))",
            params![self.id,quote,pages*QUESTION,pages*REPLY], |r|r.get(0))?)
    }
}
