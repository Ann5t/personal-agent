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
    Ok(pages.query_row(params![id, index, REPLY, QUESTION], |r| {
        let unread: i64 = r.get(5)?;
        let mut v = json!({"reference":r.get::<_,String>(2)?,"question":r.get::<_,String>(1)?,
            "update":r.get::<_,Option<String>>(3)?,"answer":r.get::<_,Option<String>>(4)?,
            "unread":unread,"next":(unread>0).then_some(index+1)});
        if index == 0 {
            v["request"] = json!(r.get::<_, String>(0)?);
        }
        Ok((v.to_string(), unread))
    })?)
}

impl Check {
    pub(super) fn first_page(&mut self, db: &Connection) -> Result<String> {
        let (text, unread) = page(db, self.id, 0)?;
        self.reading = Reading {
            index: 0,
            bytes: text.len(),
            unread,
        };
        Ok(text)
    }
    pub(crate) fn tools(&self) -> Value {
        if self.reading.unread == 0 {
            return json!([]);
        }
        json!([{"type":"function","name":"read_check_page",
        "description":"Continue this check only. Pass exactly the next cursor in the last response. Append each field to the same field of the previous page. Stop at next=null. If unavailable, report incomplete coverage and do not retry.",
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
        };
        Ok(text)
    }
    pub(super) fn quoted(&self, db: &Connection, quote: &str) -> Result<bool> {
        let pages = self.reading.index + 1;
        Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM work_allowed a JOIN turns t ON t.seq IN (a.source,a.basis)
            WHERE a.id=?1 AND (instr(substr(t.prompt,1,?3),?2)>0 OR instr(substr(t.reply,1,?4),?2)>0))",
            params![self.id,quote,pages*QUESTION,pages*REPLY], |r|r.get(0))?)
    }
}
