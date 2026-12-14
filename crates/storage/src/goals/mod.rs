//! One persistent goal per answer. Work is versioned per goal, never per
//! project. Short writes claim calls or commit evidence. No network under lock.
mod calls;
mod control;
mod tools;
use crate::{Store, decode, encode, missing, runs, settings};
use agent_domain::{
    Invalid,
    goals::{self as rules, STALE},
};
use agent_protocol::{
    Details, Prompt, Send, Service,
    goals::{Change, Goal, Guidance, Progress, Role, State, Step, StepState},
    now_ms,
    runs::Run,
};
use anyhow::{Result, ensure};
pub use calls::{Follow, Reply};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
pub use tools::GoalClaim;
pub(crate) use tools::retry;

#[derive(Serialize, Deserialize)]
struct Prepared {
    service: Service,
    worker_service: Option<Service>,
    prompt: Prompt,
    images: Vec<usize>,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    amendments: usize,
}
pub struct Inputs {
    pub sent: agent_protocol::Sent,
    pub workspace: Option<String>,
    pub amended: bool,
    pub service: Service,
    pub worker_service: Option<Service>,
    pub prompt: Prompt,
    pub details: Details,
}
pub struct Snapshot {
    pub view: Goal,
    pub runs: Vec<Run>,
}

pub(super) fn create(
    db: &Connection,
    id: &str,
    send: &Send,
    service: &Service,
    prompt: &Prompt,
    p: &Progress,
) -> Result<()> {
    let title = if send.text.trim().is_empty() {
        "整理随附资料".into()
    } else {
        rules::clip(&send.text, 96)
    };
    let view = Goal {
        title,
        progress: p.clone(),
        guidance: vec![],
        steps: vec![],
    };
    // Pin image versions in the immutable prompt. Never duplicate binary data
    // in the DB or replace an attachment silently after a restart.
    let mut images = vec![];
    if !prompt.images.is_empty() {
        for (i, (item, text)) in prompt.references.iter().enumerate() {
            if text.starts_with("当前请求的第 ")
                && crate::documents::doc(db, &item.id, Some(item.version))?
                    .mime
                    .starts_with("image/")
            {
                images.push(i);
            }
        }
        ensure!(images.len() == prompt.images.len(), STALE);
    }
    let prep = serde_json::json!({"service":service,"prompt":prompt,"images":images,"worker_service":send.worker_access.as_ref().map(|g| &g.service)});
    db.execute(
        "INSERT INTO goals VALUES (?1,?2,?3)",
        params![id, encode(&prep)?, encode(&view)?],
    )?;
    Ok(())
}
fn view(db: &Connection, id: &str) -> Result<Goal> {
    Ok(db
        .query_row("SELECT data FROM goals WHERE message=?1", [id], |r| {
            decode(r.get(0)?)
        })
        .optional()?
        .ok_or_else(missing)?)
}
fn runs_for(db: &Connection, id: &str) -> Result<Vec<Run>> {
    Ok(db
        .prepare("SELECT data FROM runs WHERE message=?1 ORDER BY rowid")?
        .query_map([id], |r| decode(r.get(0)?))?
        .collect::<rusqlite::Result<_>>()?)
}
struct Record {
    goal: Goal,
    details: Details,
    phase: String,
}
impl Record {
    fn load(db: &Connection, id: &str) -> Result<Self> {
        Ok(db.query_row("SELECT g.data,m.details,m.phase FROM goals g JOIN messages m ON m.id=g.message WHERE m.id=?1",
              [id], |r| Ok(Self{goal:decode(r.get(0)?)?,details:decode(r.get(1)?)?,phase:r.get(2)?})).optional()?.ok_or_else(missing)?)
    }
    fn save(&mut self, db: &Connection, id: &str) -> Result<()> {
        // Fast local providers can finish multiple steps in the same millisecond.
        let progress = &mut self.goal.progress;
        progress.changed = now_ms().max(progress.changed.saturating_add(1));
        if let Some(last) = self.goal.guidance.last() {
            progress.latest_guidance = rules::clip(&last.text, 128);
        }
        self.details.model_calls = self.goal.progress.used.into();
        self.details.progress = Some(self.goal.progress.clone());
        db.execute("UPDATE goals SET data=?1,prepared=CASE WHEN ?2 THEN NULL ELSE prepared END WHERE message=?3",
            params![encode(&self.goal)?,self.goal.progress.state.closed(),id])?;
        db.execute(
            "UPDATE messages SET details=?1,phase=?2 WHERE id=?3",
            params![encode(&self.details)?, self.phase, id],
        )?;
        Ok(())
    }
    fn active(&self, revision: i64) -> bool {
        self.goal.progress.revision == revision
            && self.goal.progress.state.active()
            && self.phase == "running"
    }
    fn interrupt(&mut self, db: &Connection, id: &str, state: State, label: &str) -> Result<()> {
        let p = &mut self.goal.progress;
        p.revision += 1;
        p.state = state;
        p.label = rules::clip(label, 480);
        self.phase = match state {
            State::Paused => "interrupted",
            State::Stopped => "stopped",
            _ => "pending",
        }
        .into();
        for step in &mut self.goal.steps {
            if step.state == StepState::Active {
                step.state = StepState::Interrupted;
                step.ended = Some(now_ms());
            }
        }
        runs::withdraw_message(db, id, now_ms())?;
        Ok(())
    }
    fn timed_out(&mut self, db: &Connection, id: &str) -> Result<bool> {
        if self.goal.progress.deadline > now_ms() {
            return Ok(false);
        }
        self.interrupt(db, id, State::Paused, rules::TIMEOUT)?;
        self.save(db, id)?;
        Ok(true)
    }
}
/// Changing the account mid-goal invalidates any previously reviewed handoff.
pub(crate) fn revoke_service(db: &Connection, service: &str) -> Result<()> {
    let ids=db.prepare("SELECT message FROM goals WHERE prepared IS NOT NULL AND
        (json_extract(prepared,'$.service.id')=?1 OR json_extract(prepared,'$.worker_service.id')=?1)")?
        .query_map([service],|row|row.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for id in ids {
        let mut r = Record::load(db, &id)?;
        if !r.goal.progress.state.closed() {
            r.interrupt(
                db,
                &id,
                State::Stopped,
                "模型服务已移除或更换凭据。已停止后续分工，原记录仍保留。",
            )?;
            r.save(db, &id)?;
        }
    }
    Ok(())
}

pub(super) fn recover(db: &Connection) -> Result<bool> {
    let ids=db.prepare("SELECT m.id FROM goals g JOIN messages m ON g.message=m.id WHERE m.phase IN ('running','pending')")?
              .query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for id in &ids {
        let mut r = Record::load(db, id)?;
        r.interrupt(db, id, State::Paused, rules::RESTART)?;
        r.save(db, id)?;
    }
    Ok(!ids.is_empty())
}
pub(super) fn stop(db: &Connection, id: &str) -> Result<Option<bool>> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM goals WHERE message=?1)",
        [id],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    let mut record = Record::load(db, id)?;
    if record.goal.progress.state.closed() {
        return Ok(Some(false));
    }
    record.interrupt(db, id, State::Stopped, "已停止后续工作")?;
    record.save(db, id)?;
    Ok(Some(true))
}
