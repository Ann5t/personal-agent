//! Claim a specific occurrence before any network request. A restart after
//! dispatch never retries that occurrence. Edits revoke the current revision.
use super::{Reminder, Store, decode, encode, rules, source, update};
use agent_domain::{Invalid, web};
use agent_protocol::{
    new_id, now_ms,
    reminders::{Brief, Report},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

const RESET: Invalid = Invalid("简报服务或模型已变化，请检查后重新确认。");

pub(super) fn validate(db: &Connection, plan: &Brief) -> Result<()> {
    let selected = plan
        .service
        .models
        .iter()
        .find(|m| m.id == plan.model)
        .ok_or(RESET)?;
    ensure!(
        plan.service.api.is_model() && (!plan.native || selected.native_search),
        RESET
    );
    ensure!(
        plan.sources.len() <= 6,
        Invalid("一次简报最多选六家独立搜索。")
    );
    for s in std::iter::once(&plan.service).chain(&plan.sources) {
        ensure!(
            crate::settings::service_at(db, &s.id)?.is_some_and(|(live, _)| live == *s),
            RESET
        );
    }
    let mut addresses = BTreeSet::new();
    for s in &plan.sources {
        ensure!(
            s.api.independent_search()
                && !(plan.native && s.id == plan.service.id)
                && addresses.insert(s.endpoint.as_str()),
            Invalid("请选择不同的搜索来源。")
        );
    }
    if plan.sources.is_empty() {
        ensure!(plan.terms.is_empty(), Invalid("未指定独立搜索来源。"));
    } else {
        web::public_terms(&plan.terms)?;
    }
    Ok(())
}
fn active(db: &Connection, item: &Reminder) -> Result<bool> {
    if !item.running || item.done || item.paused || !source(db, &item.space, &item.anchor)? {
        return Ok(false);
    }
    let row = db
        .query_row(
            "SELECT data FROM reminders WHERE active AND id=?1",
            [&item.id],
            |r| decode::<Reminder>(r.get(0)?),
        )
        .optional()?;
    Ok(row.as_ref() == Some(item)
        && item
            .timing
            .brief
            .as_ref()
            .is_some_and(|p| validate(db, p).is_ok()))
}
fn current(db: &Connection) -> Result<Vec<Reminder>> {
    Ok(db.prepare("SELECT data FROM reminders WHERE active AND json_extract(data,'$.timing.brief') IS NOT NULL")?
       .query_map([],|r|decode(r.get(0)?))?.collect::<rusqlite::Result<_>>()?)
}
pub(crate) fn pause_service(db: &Connection, id: &str) -> Result<()> {
    for mut row in current(db)? {
        if row
            .timing
            .brief
            .as_ref()
            .is_some_and(|p| p.service.id == id || p.sources.iter().any(|s| s.id == id))
        {
            row.paused = true;
            row.running = false;
            update(db, &mut row)?;
        }
    }
    Ok(())
}
fn delivery(db: &Connection, item: &Reminder, text: &str, receipt: &Report, at: i64) -> Result<()> {
    let key = format!("brief:{}:{}", item.id, item.timing.due);
    db.execute("INSERT OR IGNORE INTO notices(id,identity,anchor,topic,title,summary,url,via,created,brief)
        VALUES (?1,?2,?3,?4,?5,?6,'','定时简报',?7,?8)",
        params![new_id(),key,item.anchor,item.id,item.timing.title,text,at,encode(receipt)?])?;
    Ok(())
}
pub(crate) fn recover(db: &Connection) -> Result<bool> {
    let mut changed = false;
    for mut row in current(db)?.into_iter().filter(|r| r.running) {
        row.running = false;
        row.paused = true;
        if source(db, &row.space, &row.anchor)? {
            delivery(
                db,
                &row,
                "主设备在整理时中断。请求可能已计费，已暂停，没有再次调用。",
                &Report {
                    failed: true,
                    ..Report::default()
                },
                now_ms(),
            )?;
        }
        update(db, &mut row)?;
        changed = true;
    }
    Ok(changed)
}
impl Store {
    pub fn reserve_briefs(&self, now: i64) -> Result<Vec<Reminder>> {
        self.write(|db|{
            let running=db.query_row("SELECT count(*) FROM reminders WHERE active AND json_extract(data,'$.running')=1",[],|r|r.get::<_,i64>(0))?;
            let items=db.prepare("SELECT data FROM reminders WHERE active AND due<=?1 AND json_extract(data,'$.timing.brief') IS NOT NULL
                AND json_extract(data,'$.running') IS NOT 1 ORDER BY due,id LIMIT ?2")?
                .query_map(params![now,(3-running).max(0)],|r|decode(r.get(0)?))?.collect::<rusqlite::Result<Vec<Reminder>>>()?;
            let mut scheduled=vec![];
            for mut item in items{
                if !source(db,&item.space,&item.anchor)? || item.timing.brief.as_deref().is_none_or(|p|validate(db,p).is_err()){
                    item.paused=true;
                    update(db,&mut item)?;
                    continue;
                }
                item.running=true;
                update(db,&mut item)?;
                scheduled.push(item);
            }
            Ok(scheduled)
        })
    }
    pub fn brief_allowed(&self, item: &Reminder) -> Result<bool> {
        let db = self.lock()?;
        active(&db, item)
    }
    pub fn deliver_brief(&self, item: &Reminder, text: &str, receipt: &Report) -> Result<bool> {
        self.write(|db| {
            if !active(db, item)? {
                return Ok(false);
            }
            let now = now_ms();
            let mut next = item.clone();
            delivery(db, item, text, receipt, now)?;
            next.running = false;
            if let Some(time) = rules::next(&item.timing, item.day, now.max(item.timing.due))? {
                next.timing.due = time;
            } else {
                next.done = true;
            }
            update(db, &mut next)?;
            Ok(true)
        })
    }
}
