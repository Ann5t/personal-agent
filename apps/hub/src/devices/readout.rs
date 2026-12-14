//! Keep receipt interpretation out of the equipment polling and input loops.
use crate::App;
use agent_protocol::usage::Usage;
use agent_storage::Interpretation;
use std::{sync::Weak, time::Duration};

impl App {
    async fn analyzing(&self, id: &str) -> bool {
        !self.links.lock().await.has_remote() && self.db.interpreting(id).unwrap_or(false)
    }
    async fn interpret(&self, job: Interpretation) {
        let mut usage = Usage::default();
        let id = &job.id;
        let call = async {
            if !self.analyzing(id).await {
                return Err("已停止解读。".to_string());
            }
            let key = self.model_key(&job.service).await?;
            if !self.analyzing(id).await {
                return Err("已停止解读。".to_string());
            }
            let answer = self
                .http
                .respond(&job.service, &key, &job.choice, &job.prompt, |_| {})
                .await
                .map_err(|e| e.to_string())?;
            usage = answer.usage;
            Ok(answer.text)
        };
        let response = tokio::select! {
            value=tokio::time::timeout(Duration::from_secs(150),call)=>value.unwrap_or_else(|_|Err("这次解读超时，未自动重试。".into())),
            _=async{ while self.analyzing(id).await{tokio::time::sleep(Duration::from_millis(350)).await;} }=>Err("已停止解读。".into()),
        };
        if self
            .db
            .finish_interpretation(id, response, usage)
            .unwrap_or(false)
        {
            self.changed()
        }
    }
}

pub(crate) fn launch(owner: Weak<App>) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(650)).await;
            let Some(app) = owner.upgrade() else { return };
            if app.links.lock().await.has_remote() {
                continue;
            }
            if let Ok(Some(job)) = app.db.next_interpretation() {
                app.changed();
                app.interpret(job).await;
            }
        }
    });
}
