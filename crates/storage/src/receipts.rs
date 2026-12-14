use crate::{Store, decode, encode, missing};
use agent_domain::{
    Invalid,
    runs::{fingerprint, valid_event},
};
use agent_protocol::runs::{Event, Stage, Ticket};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

pub(crate) fn recover(db: &Connection) -> Result<()> {
    let mut stmt = db.prepare("SELECT owner,id,fingerprint FROM receipts WHERE state='armed'")?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)))? {
        let (owner, id, fingerprint) = row?;
        let event = Event {
            files: vec![],
            id,
            fingerprint,
            sequence: 250000,
            stage: Stage::Uncertain,
            output: String::new(),
            note: "执行设备中途退出，缺少完整的结束记录。不会自动重跑。".into(),
        };
        db.execute(
            "UPDATE receipts SET state='pending',event=?1 WHERE owner=?2 AND id=?3",
            params![encode(&event)?, owner, event.id],
        )?;
    }
    Ok(())
}

impl Store {
    /// Persist before acknowledging receipt. Never re-arm an id on restart.
    pub fn remember_ticket(&self, owner: &str, ticket: &Ticket) -> Result<bool> {
        let hash = fingerprint(ticket)?;
        ensure!(
            ticket.id.len() == 36 && ticket.message.len() == 36,
            Invalid("执行编号无效。")
        );
        self.write(|db| {
            db.execute(
                "INSERT OR IGNORE INTO receipts(owner,id,fingerprint,state)
                VALUES(?1,?2,?3,'received')",
                params![owner, ticket.id, hash],
            )?;
            let (known, state): (String, String) = db.query_row(
                "SELECT fingerprint,state FROM receipts WHERE owner=?1 AND id=?2",
                params![owner, ticket.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            ensure!(known == hash, Invalid("同一运行编号的实际内容已经变化。"));
            Ok(state == "received")
        })
    }

    pub fn arm(&self, owner: &str, ticket: &Ticket) -> Result<bool> {
        let hash = fingerprint(ticket)?;
        self.write(|db| {
            Ok(db.execute(
                "UPDATE receipts SET state='armed' WHERE owner=?1 AND id=?2
            AND fingerprint=?3 AND state='received'",
                params![owner, ticket.id, hash],
            )? == 1)
        })
    }

    pub fn retain_result(&self, owner: &str, event: &Event) -> Result<()> {
        ensure!(
            valid_event(event) && event.stage != Stage::Running,
            Invalid("执行结果无效。")
        );
        self.write(|db| {
            ensure!(
                db.execute(
                    "UPDATE receipts SET state='pending',event=?1 WHERE owner=?2 AND id=?3
                AND fingerprint=?4 AND state='armed'",
                    params![encode(&event)?, owner, event.id, event.fingerprint]
                )? == 1,
                missing()
            );
            Ok(())
        })
    }

    pub fn pending_result(&self, owner: &str) -> Result<Option<Event>> {
        let db = self.lock()?;
        Ok(db.query_row("SELECT event FROM receipts WHERE owner=?1 AND state='pending' ORDER BY rowid LIMIT 1",
            [owner],|r|decode(r.get(0)?)).optional()?)
    }

    pub fn acknowledge(&self, owner: &str, event: &Event) -> Result<()> {
        self.write(|db| {
            db.execute(
                "UPDATE receipts SET state='acked',event=NULL WHERE owner=?1 AND id=?2
                AND state='pending' AND event=?3",
                params![owner, event.id, encode(event)?],
            )?;
            Ok(())
        })
    }
}
