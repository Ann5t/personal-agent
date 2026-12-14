//! Reading and creating drafts are local. Sending the result back for another
//! model response consumes a call, even if another worker is in flight.
use super::*;
use agent_protocol::{Citation, Recall, ToolRecord};

#[derive(Clone, Copy)]
pub struct GoalClaim {
    pub revision: i64,
    pub index: usize,
    pub contributor: bool,
}
impl GoalClaim {
    fn check(&self, r: &Record) -> bool {
        r.active(self.revision)
            && r.goal.steps.get(self.index).is_some_and(|step| {
                step.state == StepState::Active
                    && step.revision == self.revision
                    && self.contributor == (step.role == Role::Contributor)
            })
    }
}

impl Store {
    pub fn goal_engine(
        &self,
        id: &str,
        claim: GoalClaim,
        engine: agent_protocol::goals::Engine,
    ) -> Result<bool> {
        self.write(|db| {
            let mut r = Record::load(db, id)?;
            if claim.contributor || !claim.check(&r) || r.timed_out(db, id)? {
                return Ok(false);
            }
            if r.goal.progress.engine != Some(engine) {
                r.goal.progress.engine = Some(engine);
                r.save(db, id)?;
            }
            Ok(true)
        })
    }

    /// Returns the number of subsequent calls this step may still request.
    /// Parallel readers must leave a call for the final answer. The value is
    /// a hint, not an entitlement. Check again before each actual send.
    pub fn reserve_tool_reply(&self, id: &str, claim: GoalClaim) -> Result<Option<u8>> {
        self.write(|db| {
            let mut r = Record::load(db, id)?;
            if !claim.check(&r) || r.timed_out(db, id)? {
                return Ok(None);
            }
            let p = &mut r.goal.progress;
            let left = rules::remaining(p).saturating_sub(u8::from(claim.contributor));
            if left == 0 {
                return Ok(None);
            }
            p.used += 1;
            r.goal.steps[claim.index].calls += 1;
            r.save(db, id)?;
            Ok(Some(left - 1))
        })
    }

    pub fn goal_usage(
        &self,
        id: &str,
        claim: GoalClaim,
        usage: &agent_protocol::usage::Usage,
    ) -> Result<bool> {
        self.write(|db| {
            let mut r = Record::load(db, id)?;
            if !claim.check(&r) || r.timed_out(db, id)? {
                return Ok(false);
            }
            r.details.usage.record(usage);
            r.save(db, id)?;
            Ok(true)
        })
    }

    /// Checkpoint only this worker's finding. Do not replace other workers'
    /// results or publish anything before the goal's final commit.
    pub fn goal_tool_result(
        &self,
        id: &str,
        claim: GoalClaim,
        record: &ToolRecord,
        sources: &[Citation],
        recalled: &[Recall],
        workspace: Option<&str>,
    ) -> Result<bool> {
        self.write(|db| {
            let mut r=Record::load(db,id)?;
            if !claim.check(&r) || r.timed_out(db,id)? {return Ok(false)}
            if let Some(files)=workspace{
                ensure!(!claim.contributor,STALE);
                db.execute("UPDATE goals SET prepared=json_set(prepared,'$.workspace',?2,'$.amendments',?3)
                    WHERE message=?1 AND prepared IS NOT NULL",params![id,files,r.goal.guidance.len() as i64])?;
            }
            for c in sources {
                if !c.url.is_empty() {agent_domain::web::merge(&mut r.details.citations,c.clone());continue;}
                if let Some(found)=r.details.citations.iter_mut().find(|x|x.id==c.id && x.version==c.version && x.page==c.page && x.second==c.second && x.url==c.url) {
                    if !c.excerpt.is_empty() && (!found.show_passage || c.show_passage) {
                        found.excerpt.clone_from(&c.excerpt);
                        found.show_passage = c.show_passage;
                    }
                    for &p in &c.page_images { if !found.page_images.contains(&p) {found.page_images.push(p);} }
                }else {r.details.citations.push(c.clone());}
            }
            for c in recalled {
                if !r.details.recalled.iter().any(|x| x.message==c.message){r.details.recalled.push(c.clone());}
            }
            r.details.activity.push(record.clone());
            if !claim.contributor { r.goal.progress.label=rules::clip(&record.label,72); }
            r.save(db,id)?;
            Ok(true)
        })
    }
}

pub(crate) fn retry(db: &Connection, id: &str, details: &mut Details) -> Result<()> {
    if details.progress.is_none() {
        return Ok(());
    }
    let mut r = Record::load(db, id)?;
    rules::for_retry(&mut r.goal.progress)?;
    r.save(db, id)?;
    details.progress = r.details.progress;
    Ok(())
}
