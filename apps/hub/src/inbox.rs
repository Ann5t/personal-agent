//! Low-frequency housekeeping belongs to the owner of the persistent data.
//! Clients do not schedule duplicate requests. No polling of public services
//! without consent to reviewed queries or a separate opt-in for public interests.
use crate::App;
use agent_protocol::now_ms;
use anyhow::Result;
use std::{sync::Weak, time::Duration};
use tokio::task::JoinSet;

mod briefs;
mod download;

pub(super) fn launch(owner: Weak<App>) {
    let clock = owner.clone();
    tokio::spawn(async move {
        loop {
            let Some(app) = clock.upgrade() else { break };
            if !cfg!(target_os = "android") && !app.links.lock().await.has_remote() {
                let db = app.db.clone();
                if let Ok(Ok(n)) =
                    tokio::task::spawn_blocking(move || db.due_reminders(now_ms())).await
                    && n > 0
                {
                    app.changed()
                }
                let db = app.db.clone();
                if let Ok(Ok(items)) =
                    tokio::task::spawn_blocking(move || db.reserve_briefs(now_ms())).await
                    && !items.is_empty()
                {
                    app.changed();
                    for item in items {
                        let host = app.clone();
                        tokio::spawn(async move {
                            host.run_brief(item).await;
                        });
                    }
                }
            }
            drop(app);
            tokio::time::sleep(Duration::from_secs(12)).await;
        }
    });
    tokio::spawn(async move {
        loop {
            let Some(app) = owner.upgrade() else { break };
            if app.check_inbox(false).await.is_err() {
                eprintln!("助手暂时无法更新。");
            }
            drop(app);
            tokio::time::sleep(Duration::from_secs(15 * 60)).await;
        }
    });
}

impl App {
    pub(super) async fn check_inbox(&self, manual: bool) -> Result<usize> {
        if cfg!(target_os = "android") || self.links.lock().await.has_remote() {
            return Ok(0);
        }
        let db = self.db.clone();
        if let Some(job) =
            tokio::task::spawn_blocking(move || db.reserve_topic_review(now_ms(), manual)).await??
        {
            self.changed();
            let result = tokio::time::timeout(Duration::from_secs(60), async {
                let key = self.model_key(&job.service).await.ok()?;
                if self.links.lock().await.has_remote() || !self.db.can_review_topics(&job).ok()? {
                    return None;
                }
                let answer = self
                    .http
                    .respond(&job.service, &key, &job.choice, &job.prompt(), |_| {})
                    .await
                    .ok()?;
                (answer.calls.is_empty() && answer.proposals.is_empty()).then_some(answer.text)
            })
            .await
            .ok()
            .flatten();
            self.db.finish_topic_review(&job, result.as_deref())?;
            self.changed();
        }
        let db = self.db.clone();
        let jobs =
            tokio::task::spawn_blocking(move || db.reserve_inbox(now_ms(), manual)).await??;
        if jobs.is_empty() {
            return Ok(0);
        }
        self.changed();
        let count = jobs.len();
        let mut queue = JoinSet::new();
        for job in jobs {
            let app = self.clone();
            queue.spawn(async move {
                let results = if !app.links.lock().await.has_remote() && app.db.can_follow(&job)? {
                    app.lookup_web(&job.service, &job.query()).await
                } else {
                    Err(String::new())
                };
                let score = results.as_ref().ok().and_then(|rows| job.best_match(rows));
                Ok::<_, anyhow::Error>((job, results, score))
            });
        }
        let mut answers = vec![];
        while let Some(next) = queue.join_next().await {
            answers.push(next??);
        }
        // A fast but less relevant engine must not win a race for the one
        // notification we allow per topic in a rolling day.
        answers.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.service.id.cmp(&b.0.service.id)));
        for (job, results, _) in answers {
            if let Some(notice) = self.db.deliver_follow(&job, results)? {
                self.start_notice_download(notice)?;
            }
        }
        self.changed();
        Ok(count)
    }
}
