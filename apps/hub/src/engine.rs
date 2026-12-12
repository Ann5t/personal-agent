use crate::App;
use agent_storage::Turn;
use std::time::{Duration, Instant};

impl App {
    pub(super) async fn run_turn(&self, mut turn: Turn) {
        let id = &turn.sent.answer;
        if !self.db.claim(id).unwrap_or(false) {
            return;
        }
        self.changed();
        let mut proposals = vec![];
        turn.prompt.targets = self.targets().await;
        let mut body = String::new();
        match self.db.credential(&turn.service) {
            Ok(key) => {
                let mut last = Instant::now() - Duration::from_secs(1);
                let stream =
                    self.http
                        .respond(&turn.service, &key, &turn.choice, &turn.prompt, |partial| {
                            body.clear();
                            body.push_str(partial);
                            if last.elapsed() >= Duration::from_millis(100) {
                                last = Instant::now();
                                if self.db.stream(id, &body).unwrap_or(false) {
                                    self.changed();
                                }
                            }
                        });
                let result = tokio::select! {
                    value=stream=>value,
                    _=self.until_stopped(id)=>return,
                };
                match result {
                    Ok(output) => {
                        body = output.text;
                        proposals = output.proposals;
                        turn.details.citations.extend(output.citations);
                    }
                    Err(e) => turn.details.error = e.to_string(),
                }
            }
            Err(_) => turn.details.error = "无法读取服务凭据，请核对接入设置。".into(),
        }
        match self
            .db
            .finish_with_runs(id, &body, &turn.details, &proposals)
        {
            Ok(true) => self.changed(),
            Ok(false) => {} // A concurrent stop won the transaction.
            Err(_) => eprintln!("无法写入回答，请检查存储空间。"),
        }
    }

    async fn until_stopped(&self, id: &str) {
        loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            if !self.db.active(id).unwrap_or(false) {
                return;
            }
        }
    }
}
