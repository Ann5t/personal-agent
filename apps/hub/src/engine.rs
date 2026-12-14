use crate::App;
use agent_domain::web;
use agent_protocol::{Citation, Service};
use agent_storage::Turn;
use std::time::Duration;
use tokio::task::JoinSet;

impl App {
    pub(super) async fn lookup_web(
        &self,
        source: &Service,
        query: &str,
    ) -> Result<Vec<Citation>, String> {
        let key = self
            .db
            .credential(source)
            .map_err(|_| String::from("搜索来源有变动，请重新核对。"))?;
        self.http
            .search(source, &key, query)
            .await
            .map_err(|e| match e {
                agent_providers::Fault::Unauthorized => "请检查搜索密钥和权限。".to_owned(),
                agent_providers::Fault::NotFound => "未找到搜索接口，请核对地址。".to_owned(),
                agent_providers::Fault::Rejected => "搜索服务拒绝了请求。".to_owned(),
                _ => e.to_string(),
            })
    }

    pub(super) async fn gather(&self, turn: &mut Turn) -> bool {
        let mut tasks = JoinSet::new();
        for (index, source) in turn.searches.iter().cloned().enumerate() {
            let app = self.clone();
            let text =
                web::query_for_day(&turn.details.public_query, turn.details.search_day.as_ref());
            tasks.spawn(async move { (index, app.lookup_web(&source, &text).await) });
        }
        // Publish each receipt immediately. Keep the user's order independent
        // of network timing and send only one complete request to the model.
        let mut pending = vec![None; turn.searches.len()];
        let before = turn.details.citations.clone();
        while let Some(result) = tasks.join_next().await {
            if let Ok((index, answer)) = result {
                pending[index] = Some((answer, agent_protocol::now_ms()));
                turn.details.checks.clear();
                turn.details.citations.clone_from(&before);
                for (i, reply) in pending.iter().enumerate() {
                    if let Some((response, checked)) = reply {
                        web::record(
                            &mut turn.details,
                            &turn.searches[i],
                            false,
                            response.clone(),
                        );
                        if let Some(record) = turn.details.checks.last_mut() {
                            record.checked = *checked;
                        }
                    }
                }
                if !tasks.is_empty() {
                    if !self
                        .db
                        .attach_search(&turn.sent.answer, &turn.details)
                        .unwrap_or(false)
                    {
                        return false;
                    }
                    self.changed();
                }
            }
        }
        self.open_requested(turn).await;
        if turn.details.checks.len() != turn.searches.len() {
            turn.details.error = "搜索过程被中断，未调用模型。".into();
        } else if !turn.prompt.native_search
            && !turn.searches.is_empty()
            && !turn.details.citations.iter().any(|s| s.opened_at.is_some())
            && turn.details.checks.iter().all(|s| !s.error.is_empty())
        {
            turn.details.error =
                "这一轮的搜索服务都没有响应，未调用模型。可在依据中逐项补查。".into();
        } else if !turn.prompt.native_search
            && let Some(error) = web::evidence_error(&turn.details)
        {
            turn.details.error = error;
        }
        if !self
            .db
            .attach_search(&turn.sent.answer, &turn.details)
            .unwrap_or(false)
        {
            return false;
        }
        self.changed();
        let links = web::usable_sources(&turn.details).filter(|c| c.opened_at.is_none());
        turn.prompt
            .references
            .extend(links.map(|c| (c.clone(), c.excerpt.clone())));
        true
    }

    pub(super) async fn run_turn(&self, mut turn: Turn) {
        if let Some(progress) = &turn.details.progress {
            self.advance_goal(turn.sent.answer.clone(), progress.revision, Some(turn))
                .await;
            return;
        }
        let id = &turn.sent.answer;
        if !self.db.claim(id).unwrap_or(false) {
            return;
        }
        self.changed();
        let _parsed = if turn.prompt.originals.is_empty() {
            None
        } else {
            let parsed = tokio::select! {
                value=self.parse_sources(id,&turn.service,&mut turn.prompt,&mut turn.details)=>value,
                _=self.until_stopped(id)=>return,
            };
            match parsed {
                Ok(files) => Some(files),
                Err(error) => {
                    turn.details.error = error;
                    let _ = self.db.finish(id, "", &turn.details);
                    self.changed();
                    return;
                }
            }
        };
        if !turn.prompt.visuals.is_empty() || !turn.prompt.text_pages.is_empty() {
            tokio::select! {
                _=crate::visual::prepare(&self.db,&mut turn.prompt,&mut turn.details)=>{},
                _=self.until_stopped(id)=>return
            }
            if !self.db.active(id).unwrap_or(false) {
                return;
            }
        }
        if !turn.searches.is_empty() || !turn.details.requested_links.is_empty() {
            let check_id = id.clone();
            let proceed = tokio::select! {
                completed=self.gather(&mut turn)=>completed,
                _=self.until_stopped(&check_id)=>false
            };
            if !proceed {
                return;
            }
            if !turn.details.error.is_empty() {
                let _ = self.db.finish(&check_id, "", &turn.details);
                self.changed();
                return;
            }
        }
        let id = turn.sent.answer.clone();
        let mut proposals = vec![];
        let mut files = Vec::new();
        if !turn.prompt.message_only {
            turn.prompt.targets = self.targets().await;
        }
        let mut body = String::new();
        match self.model_key(&turn.service).await {
            Ok(key) => {
                let result = tokio::select! {
                    value=self.answer(&mut turn,&key,&mut body,None)=>value,
                    _=self.until_stopped(&id)=>return,
                };
                match result {
                    Ok((output, delivery)) => {
                        files = delivery;
                        body = output.text;
                        proposals = output.proposals;
                        if turn.prompt.native_search && output.searched {
                            web::record(
                                &mut turn.details,
                                &turn.service,
                                true,
                                Ok(output.citations),
                            );
                        } else if turn.prompt.native_search && output.search_failed {
                            web::record(
                                &mut turn.details,
                                &turn.service,
                                true,
                                Err("模型端联网失败。".into()),
                            );
                        } else {
                            for row in output.citations {
                                web::merge(&mut turn.details.citations, row);
                            }
                        }
                        if let Some(error) = web::evidence_error(&turn.details) {
                            body.clear();
                            proposals.clear();
                            turn.details.error = error;
                        }
                    }
                    Err(e) => turn.details.error = e.to_string(),
                }
            }
            Err(message) => turn.details.error = message,
        }
        match self
            .db
            .finish_delivery(&id, &body, &turn.details, &proposals, &mut files)
        {
            Ok(true) => self.changed(),
            Ok(false) => {} // A concurrent stop won the transaction.
            Err(_) => {
                turn.details.error = "保存结果时发现资料变化或存储不足，未改动原件。".into();
                let _ = self.db.finish(&id, "", &turn.details);
                self.changed();
            }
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
