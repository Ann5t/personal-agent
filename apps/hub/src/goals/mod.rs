//! One driver per goal revision. Changing the requirement does not cancel a
//! different answer in the same conversation. Late messages fail the DB claim.
mod prompts;
use crate::App;
use agent_domain::{Invalid, goals as rules};
use agent_protocol::{Choice, Prompt, Service, now_ms, runs::Stage};
use agent_storage::{Follow, GoalInputs, Reply, Turn};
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
        if let Some(mut first) = initial
            && !first.searches.is_empty()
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
            if state.view.progress.used < state.view.progress.limits.calls {
                prompt.targets = self.app.targets().await;
            }
            let result = invoke(
                self.app,
                self.id,
                self.rev,
                &inputs.service,
                &inputs.details.choice,
                prompt,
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
        }
    }
    async fn parallel(&self, inputs: &GoalInputs, tasks: &[String]) -> Result<bool> {
        let selected = inputs
            .details
            .progress
            .as_ref()
            .and_then(|p| p.worker.as_ref());
        let worker = rules::contributor(
            &inputs.service,
            &inputs.details.choice,
            selected,
            !inputs.prompt.images.is_empty(),
        )?;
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
            let prompt = prompts::prepare(inputs, &state, Some(task));
            let app = self.app.clone();
            let service = inputs.service.clone();
            let choice = worker.clone();
            let (id, rev) = (self.id.to_owned(), self.rev);
            calls.spawn(async move {
                (
                    start + i,
                    invoke(&app, &id, rev, &service, &choice, prompt).await,
                )
            });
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

async fn invoke(
    app: &App,
    id: &str,
    rev: i64,
    service: &Service,
    choice: &Choice,
    prompt: Prompt,
) -> std::result::Result<Reply, String> {
    let key = app
        .db
        .credential(service)
        .map_err(|_| "模型服务发生变化，未继续发送。".to_owned())?;
    if !app.db.goal_live(id, rev).unwrap_or(false) {
        return Err("要求已变化，未发送。".into());
    }
    let result = app
        .http
        .respond(service, &key, choice, &prompt, |_| {})
        .await
        .map_err(|e| e.to_string())?;
    let native = if !prompt.native_search {
        None
    } else if result.searched || !result.citations.is_empty() {
        Some(true)
    } else if result.search_failed {
        Some(false)
    } else {
        None
    };
    Ok(Reply {
        text: result.text,
        proposals: result.proposals,
        citations: result.citations,
        native,
    })
}
