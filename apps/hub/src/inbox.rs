//! Low-frequency housekeeping belongs to the owner of the persistent data.
//! Clients do not schedule duplicate requests. No polling of public services
//! without consent to reviewed queries or a separate opt-in for public interests.
use crate::App;
use agent_protocol::now_ms;
use anyhow::Result;
use std::{sync::Weak, time::Duration};
use tokio::task::JoinSet;

mod download;

pub(super) fn launch(owner: Weak<App>) {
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
                    app.lookup_web(&job.service, &job.terms).await
                } else {
                    Err(String::new())
                };
                let score = results.as_ref().map_or(0, |rows| job.best_match(rows));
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
                self.start_notice_download(notice);
            }
        }
        self.changed();
        Ok(count)
    }
}
