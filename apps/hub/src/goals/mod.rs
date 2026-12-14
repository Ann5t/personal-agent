//! One driver per goal revision. Changing the requirement does not cancel a
//! different answer in the same conversation. Late messages fail the DB claim.
mod prompts;
use crate::{App, assistant::GoalPass};
use agent_domain::{Invalid, goals as rules};
use agent_protocol::{Choice, Prompt, now_ms, runs::Stage};
use agent_storage::{Follow, GoalClaim, GoalInputs, Reply, Turn};
use anyhow::{Result, ensure};
use std::time::Duration;
use tokio::task::JoinSet;

impl App {
    pub(super) async fn advance_goal(&self, id: String, rev: i64, initial: Option<Turn>) {
        let driver = Driver {
            app: self,
            id: &id,
            rev,
        };
        let result = driver.run(initial).await;
        if let Err(error) = result {
            let message = error
                .downcast_ref::<Invalid>()
                .map_or("处理进度时中断，请核对已完成的步骤。", |e| e.0);
            if self.db.pause_goal(&id, rev, message).is_err() {
                eprintln!("无法保存工作进度。");
            }
        }
        self.changed();
    }
}

struct Driver<'a> {
    app: &'a App,
    id: &'a str,
    rev: i64,
}
impl Driver<'_> {
    fn pause(&self, reason: &str) -> Result<()> {
        self.app.db.pause_goal(self.id, self.rev, reason)?;
        self.app.changed();
        Ok(())
    }
    async fn run(&self, initial: Option<Turn>) -> Result<()> {
        if !self.app.db.drive_goal(self.id, self.rev)? {
            return Ok(());
        }
        self.app.changed();
        tokio::select! {
            biased;
            result=self.monitor()=>result,
            result=self.work(initial)=>result,
        }
    }
    async fn monitor(&self) -> Result<()> {
        loop {
            tokio::time::sleep(Duration::from_millis(220)).await;
            if !self.app.db.goal_live(self.id, self.rev)? {
                return self.pause(rules::TIMEOUT);
            }
        }
    }
    async fn work(&self, initial: Option<Turn>) -> Result<()> {
        let mut initial = initial;
        let originals = initial
            .as_mut()
            .map(|turn| std::mem::take(&mut turn.prompt.originals))
            .unwrap_or_default();
        if let Some(mut first) = initial
            && (!first.searches.is_empty() || !first.details.requested_links.is_empty())
        {
            if !self.app.generation_live(self.id, self.rev)? || !self.app.gather(&mut first).await {
                return Ok(());
            }
            if !first.details.error.is_empty() {
                return self.pause(&first.details.error);
            }
        }
        let db = &self.app.db;
        let Some(mut inputs) = db.goal_inputs(self.id, self.rev)? else {
            return Ok(());
        };
        let lease = if originals.is_empty() {
            None
        } else {
            inputs.prompt.originals = originals;
            match self
                .app
                .parse_sources(
                    self.id,
                    &inputs.service,
                    &mut inputs.prompt,
                    &mut inputs.details,
                )
                .await
            {
                Ok(files) => Some(files),
                Err(error) => return self.pause(&error),
            }
        };
        let media = if inputs.prompt.visuals.is_empty() && inputs.prompt.text_pages.is_empty() {
            None
        } else {
            crate::visual::prepare(db, &mut inputs.prompt, &mut inputs.details).await;
            if !db.attach_search(self.id, &inputs.details)? {
                return Ok(());
            }
            Some((
                inputs.prompt.images.clone(),
                inputs.prompt.references.clone(),
            ))
        };
        loop {
            let state = loop {
                let Some(state) = db.goal_snapshot(self.id, self.rev)? else {
                    return Ok(());
                };
                if state.view.progress.deadline <= now_ms() {
                    return self.pause(rules::TIMEOUT);
                }
                if state.runs.iter().any(|r| r.stage.active()) {
                    tokio::time::sleep(Duration::from_millis(420)).await;
                    continue;
                }
                if state.runs.iter().any(|r| r.stage == Stage::Uncertain) {
                    return self.pause("设备结果尚未确认，先核对原运行。不会再次发出相同操作。");
                }
                break state;
            };
            // Reserve before handing any data to the transport.
            let Some(index) = db.reserve_steps(self.id, self.rev, &[])? else {
                return Ok(());
            };
            self.app.changed();
            let mut state = state;
            state.view.progress.used += 1;
            let mut prompt = prompts::prepare(&inputs, &state, None);
            if !prompt.message_only && rules::remaining(&state.view.progress) > 0 {
                prompt.targets = self.app.targets().await;
            }
            let pass = GoalPass {
                claim: GoalClaim {
                    revision: self.rev,
                    index,
                    contributor: false,
                },
                workspace: inputs.workspace.clone(),
                amended: inputs.amended,
                remaining: rules::remaining(&state.view.progress),
            };
            let result = invoke(
                self.app,
                task_turn(&inputs, inputs.details.choice.clone(), prompt),
                pass,
            )
            .await;
            let problem = result.as_ref().err().cloned();
            let action = db.return_step(self.id, self.rev, index, result)?;
            self.app.changed();
            match action {
                Follow::Complete | Follow::Obsolete => return Ok(()),
                Follow::Failed => return self.pause(problem.as_deref().unwrap_or(rules::NO_PLAN)),
                Follow::Divide(jobs) => {
                    if !self.parallel(&inputs, &jobs).await? {
                        return Ok(());
                    }
                }
                Follow::Device => {}
                Follow::Part => unreachable!("coordinator claim"),
            }
            let Some(next) = db.goal_inputs(self.id, self.rev)? else {
                return Ok(());
            };
            inputs = next;
            if let Some(lease) = &lease {
                lease.attach(&mut inputs.prompt);
            }
            if let Some((images, refs)) = &media {
                inputs.prompt.images.clone_from(images);
                inputs.prompt.references.clone_from(refs);
                inputs.prompt.visuals.clear();
                inputs.prompt.text_pages.clear();
            }
        }
    }
    async fn parallel(&self, inputs: &GoalInputs, tasks: &[rules::Job]) -> Result<bool> {
        let selected = inputs
            .details
            .progress
            .as_ref()
            .and_then(|p| p.worker.as_ref());
        let service = inputs.worker_service.as_ref().unwrap_or(&inputs.service);
        let worker = rules::contributor(
            service,
            &inputs.details.choice,
            selected,
            !inputs.prompt.images.is_empty(),
        )?;
        let operators = tasks
            .iter()
            .map(|j| j.model(service, &worker, !inputs.prompt.images.is_empty()))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let db = &self.app.db;
        let Some(start) = db.reserve_steps(self.id, self.rev, tasks)? else {
            return Ok(false);
        };
        self.app.changed();
        let Some(state) = db.goal_snapshot(self.id, self.rev)? else {
            return Ok(false);
        };
        let mut calls = JoinSet::new();
        for (i, task) in tasks.iter().enumerate() {
            let prompt = prompts::prepare(inputs, &state, Some(&task.title));
            let app = self.app.clone();
            let pass = GoalPass {
                claim: GoalClaim {
                    revision: self.rev,
                    index: start + i,
                    contributor: true,
                },
                workspace: None,
                amended: false,
                remaining: rules::remaining(&state.view.progress).saturating_sub(1),
            };
            let mut turn = task_turn(inputs, operators[i].clone(), prompt);
            if service.id != inputs.service.id {
                turn.service = service.clone();
                // Temporary IDs at the coordinator's provider have no meaning or permission here.
                turn.prompt.file_ids.clear();
                turn.details.citations.retain(|c| {
                    !state
                        .runs
                        .iter()
                        .any(|r| r.files.iter().any(|f| f.id == c.id))
                });
                turn.prompt.returned_files.clear();
                turn.prompt.originals.clear();
            }
            calls.spawn(async move { (start + i, invoke(&app, turn, pass).await) });
        }
        let mut failed = false;
        while let Some(result) = calls.join_next().await {
            let (i, answer) = result?;
            match db.return_step(self.id, self.rev, i, answer)? {
                Follow::Obsolete => return Ok(false),
                Follow::Part => {}
                Follow::Failed => failed = true,
                _ => unreachable!("unprivileged contributor"),
            }
            self.app.changed();
        }
        let goal = db.goal(self.id)?;
        if goal.progress.revision != self.rev {
            return Ok(false);
        }
        ensure!(goal.steps.len() >= start + tasks.len(), rules::STALE);
        if failed {
            self.pause("有分工未能完成。已保留其余结果，展开可查看原因。")?;
            return Ok(false);
        }
        if rules::stalled(&goal, start) {
            self.pause(rules::REPEAT)?;
            return Ok(false);
        }
        Ok(true)
    }
}

impl App {
    fn generation_live(&self, id: &str, rev: i64) -> Result<bool> {
        if self.db.goal_live(id, rev)? {
            return Ok(true);
        }
        self.db.pause_goal(id, rev, rules::TIMEOUT)?;
        Ok(false)
    }
}

fn task_turn(inputs: &GoalInputs, choice: Choice, prompt: Prompt) -> Turn {
    Turn {
        review: None,
        sent: inputs.sent.clone(),
        service: inputs.service.clone(),
        choice,
        prompt,
        searches: vec![],
        details: inputs.details.clone(),
    }
}
async fn invoke(app: &App, mut turn: Turn, pass: GoalPass) -> std::result::Result<Reply, String> {
    let key = app.model_key(&turn.service).await?;
    let native_allowed = turn.prompt.native_search;
    let (result, deliveries) = app
        .answer(&mut turn, &key, &mut String::new(), Some(pass))
        .await?;
    let native = if !native_allowed {
        None
    } else if result.searched {
        Some(true)
    } else if result.search_failed {
        Some(false)
    } else {
        None
    };
    Ok(Reply {
        deliveries,
        text: result.text,
        proposals: result.proposals,
        citations: result.citations,
        native,
    })
}
