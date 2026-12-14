//! Reserve entire groups before launching any of their model calls. Each
//! completion must match the current goal revision and a still-live claim.
use super::*;
use agent_domain::{goals::Next, web};
use agent_protocol::{Citation, runs::Proposal};

#[derive(Default)]
pub struct Reply {
    pub deliveries: Vec<crate::Delivery>,
    pub text: String,
    pub proposals: Vec<Proposal>,
    pub citations: Vec<Citation>,
    pub native: Option<bool>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Follow {
    Divide(Vec<rules::Job>),
    Device,
    Complete,
    Part,
    Failed,
    Obsolete,
}

impl Store {
    /// An empty list means one coordinator. A group of contributors must leave
    /// a call for the coordinator to assemble or validate the resulting answer.
    pub fn reserve_steps(&self, id: &str, rev: i64, tasks: &[rules::Job]) -> Result<Option<usize>> {
        self.write(|db| {
            let mut r = Record::load(db, id)?;
            if !r.active(rev) || r.timed_out(db, id)? {
                return Ok(None);
            }
            let now = now_ms();
            ensure!(
                !r.goal.steps.iter().any(|s| s.state == StepState::Active),
                STALE
            );
            let left = rules::remaining(&r.goal.progress) as usize;
            let count = tasks.len().max(1);
            if !tasks.is_empty() && count >= left
                || rules::reserve(&r.goal.progress, count, now).is_err()
            {
                let reason = rules::unavailable(&r.goal.progress);
                r.interrupt(db, id, State::Paused, reason)?;
                r.save(db, id)?;
                return Ok(None);
            }
            let from = r.goal.steps.len();
            let p = &mut r.goal.progress;
            ensure!(
                r.goal.steps.iter().map(|s| s.calls as usize).sum::<usize>() == p.used as usize,
                STALE
            );
            p.used += count as u8;
            p.state = State::Working;
            p.label = if tasks.is_empty() {
                if from == 0 {
                    "正在安排工作".into()
                } else {
                    "正在核对结果".into()
                }
            } else if count == 1 {
                rules::clip(&tasks[0].title, 50)
            } else {
                format!("正在分头处理 {count} 件事")
            };
            if tasks.is_empty() {
                r.goal
                    .steps
                    .push(step(Role::Coordinator, &p.label, now, rev));
            } else {
                for job in tasks {
                    ensure!(job.title.chars().count() <= 350, STALE);
                    let mut entry = step(Role::Contributor, &job.title, now, rev);
                    if p.worker.is_none()
                        && let Some(id) = job.assignment(&r.details.choice)
                    {
                        let (choice_provider, _) =
                            settings::service_at(db, &r.details.choice.service)?.ok_or(STALE)?;
                        let model = choice_provider
                            .models
                            .iter()
                            .find(|m| m.id == id)
                            .ok_or(STALE)?;
                        entry.model = Some(if model.name.is_empty() {
                            model.id.clone()
                        } else {
                            model.name.clone()
                        });
                    }
                    r.goal.steps.push(entry);
                }
            }
            r.save(db, id)?;
            Ok(Some(from))
        })
    }

    pub fn return_step(
        &self,
        id: &str,
        rev: i64,
        index: usize,
        result: std::result::Result<Reply, String>,
    ) -> Result<Follow> {
        self.write(|db| {
            let mut r = Record::load(db, id)?;
            if !r.active(rev) || r.timed_out(db, id)? {
                return Ok(Follow::Obsolete);
            }
            let Some(step) = r.goal.steps.get_mut(index) else {
                return Ok(Follow::Obsolete);
            };
            if step.revision != rev || step.state != StepState::Active {
                return Ok(Follow::Obsolete);
            }
            step.ended = Some(now_ms());
            let follow = match result {
                Err(error) => {
                    step.state = StepState::Failed;
                    step.result = rules::clip(&error, 300);
                    Follow::Failed
                }
                Ok(reply) if step.role == Role::Contributor => {
                    if reply.text.trim().is_empty()
                        || !reply.proposals.is_empty()
                        || !reply.deliveries.is_empty()
                    {
                        step.state = StepState::Failed;
                        step.result = "没有收到可核对的文字结果".into();
                        Follow::Failed
                    } else {
                        step.state = StepState::Returned;
                        step.result = rules::clip(&reply.text, rules::PART_SIZE);
                        let active = r
                            .goal
                            .steps
                            .iter()
                            .filter(|s| s.state == StepState::Active)
                            .count();
                        r.goal.progress.label = if active > 0 {
                            format!("还有 {active} 项正在处理")
                        } else {
                            "正在汇总结果".into()
                        };
                        Follow::Part
                    }
                }
                Ok(reply) => r.coordinator(db, id, index, reply)?,
            };
            r.save(db, id)?;
            Ok(follow)
        })
    }
}
fn step(role: Role, title: &str, now: i64, revision: i64) -> Step {
    Step {
        model: None,
        calls: 1,
        role,
        title: title.into(),
        revision,
        started: now,
        ended: None,
        state: StepState::Active,
        result: String::new(),
    }
}

impl Record {
    fn coordinator(
        &mut self,
        db: &Connection,
        id: &str,
        index: usize,
        mut reply: Reply,
    ) -> Result<Follow> {
        let details = &mut self.details;
        let (provider, _) = settings::service_at(db, &details.choice.service)?.ok_or(STALE)?;
        if let Some(ok) = reply.native {
            let outcome = if ok {
                Ok(reply.citations)
            } else {
                Err("模型端联网失败。".to_owned())
            };
            web::record(details, &provider, true, outcome);
        } else {
            for citation in reply.citations {
                web::merge(&mut details.citations, citation)
            }
        }
        self.goal.steps[index].state = StepState::Returned;
        if !reply.proposals.is_empty() {
            return self.proposals(db, id, index, reply.proposals);
        }
        match rules::next(&reply.text, &self.goal) {
            Next::Answer(value) => {
                if let Some(reason) = web::evidence_error(&self.details) {
                    return self.block(db, id, index, &reason);
                }
                crate::delivery::publish(db, id, &mut self.details, &mut reply.deliveries)?;
                self.goal.steps[index].result = "已返回回答".into();
                self.goal.progress.state = State::Done;
                self.goal.progress.label = "已交付回答".into();
                self.goal.progress.revision += 1;
                self.phase = "complete".into();
                self.details.error.clear();
                db.execute(
                    "UPDATE messages SET body=?1 WHERE id=?2",
                    params![value, id],
                )?;
                db.execute("UPDATE spaces SET updated=?1 WHERE id=(SELECT space FROM messages WHERE id=?2)",params![now_ms(),id])?;
                Ok(Follow::Complete)
            }
            Next::Ask(question) => {
                self.goal.steps[index].result = question.clone();
                self.interrupt(db, id, State::Paused, &question)?;
                Ok(Follow::Complete)
            }
            Next::Blocked(reason) => self.block(db, id, index, reason),
            Next::Divide(jobs) => {
                self.goal.steps[index].result = format!("拟分成 {} 项处理", jobs.len());
                Ok(Follow::Divide(jobs))
            }
        }
    }
    fn block(&mut self, db: &Connection, id: &str, index: usize, reason: &str) -> Result<Follow> {
        self.goal.steps[index].result = reason.into();
        self.interrupt(db, id, State::Paused, reason)?;
        Ok(Follow::Complete)
    }
    fn proposals(
        &mut self,
        db: &Connection,
        id: &str,
        index: usize,
        items: Vec<Proposal>,
    ) -> Result<Follow> {
        if rules::remaining(&self.goal.progress) == 0 {
            return self.block(db, id, index, rules::unavailable(&self.goal.progress));
        }
        let prior = runs_for(db, id)?;
        if items.len() > 3 || items.len() + prior.len() > 12 {
            return self.block(db, id, index, "运行请求过多，请缩小范围后再试。");
        }
        let mut codes = std::collections::BTreeSet::new();
        for item in &items {
            let known = prior.iter().any(|run| {
                run.ticket.proposal.target.id == item.target.id
                    && run.ticket.proposal.tool == item.tool
                    && run.ticket.proposal.code.trim() == item.code.trim()
            });
            if known || !codes.insert((&item.target.id, &item.tool, item.code.trim())) {
                return self.block(db, id, index, "已提出过相同的运行请求，未自动重试。");
            }
        }
        for item in &items {
            runs::propose(db, id, item, None)?;
        }
        self.goal.steps[index].result = format!("提出 {} 项运行请求", items.len());
        self.goal.progress.state = State::Waiting;
        self.goal.progress.label = "等待设备运行结果".into();
        Ok(Follow::Device)
    }
}
