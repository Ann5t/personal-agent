//! Complete document parsing is a one-message grant. Only selected original
//! versions leave the hub. No vendor handles enter the history or a backup.
use super::App;
use agent_protocol::{Details, Prompt, Service, ToolRecord, now_ms};
use agent_providers::{TemporaryFile, Transport};
use zeroize::Zeroizing;

pub(crate) struct Lease {
    http: Transport,
    key: Zeroizing<String>,
    files: Vec<(String, i64, TemporaryFile)>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if self.files.is_empty() {
            return;
        }
        // A cancelled request may have reached the provider even if the reply
        // was lost. Expiry is set on upload, independently of this cleanup.
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let http = self.http.clone();
            let key = std::mem::take(&mut self.key);
            let files = std::mem::take(&mut self.files);
            rt.spawn(async move {
                for (_, _, file) in files {
                    if http.release_temporary(file, &key).await.is_err() {
                        eprintln!("服务暂未确认删除解析副本，上传时已请求自动过期。");
                    }
                }
            });
        }
    }
}
impl Lease {
    pub fn attach(&self, prompt: &mut Prompt) {
        prompt.file_ids.clear();
        for (id, v, f) in &self.files {
            prompt.file_ids.push(f.id().to_owned());
            for (i, (r, text)) in prompt.references.iter_mut().enumerate() {
                if &r.id == id && r.version == *v {
                    *text = format!(
                        "本条消息的第 {} 个文件内容块来自本版原件，经服务解析。核实具体图文时可按需打开本地原件。",
                        prompt.file_ids.len()
                    );
                    prompt.visuals.retain(|(index, _)| *index != i);
                }
            }
        }
    }
}

impl App {
    pub(crate) async fn parse_sources(
        &self,
        id: &str,
        service: &Service,
        prompt: &mut Prompt,
        details: &mut Details,
    ) -> Result<Lease, String> {
        let key = self.model_key(service).await?;
        let mut lease = Lease {
            http: self.http.clone(),
            key,
            files: vec![],
        };
        let expire = details
            .progress
            .as_ref()
            .map_or(3600, |p| (u32::from(p.limits.minutes) * 60 + 900).max(3600));
        for d in std::mem::take(&mut prompt.originals) {
            let action = ToolRecord {
                check: None,
                action: "正在由服务解析原件".into(),
                label: String::new(),
                at: now_ms(),
                success: false,
            };
            details.activity.push(action);
            if !self.db.attach_search(id, details).unwrap_or(false) {
                return Err("未继续发送原件。".into());
            }
            self.changed();
            let store = self.db.clone();
            let doc = d.id.clone();
            let data = tokio::task::spawn_blocking(move || store.original(&doc, d.version))
                .await
                .map_err(|_| "原件读取中断。".to_string())?
                .map_err(|_| "原件已改变或无法读取。".to_string())?;
            if !self.db.active(id).unwrap_or(false)
                || details
                    .progress
                    .as_ref()
                    .is_some_and(|p| !self.db.goal_live(id, p.revision).unwrap_or(false))
            {
                return Err("发送要求已变化。".into());
            }
            let body = reqwest::Body::from(tokio::fs::File::from_std(data));
            let result = self
                .http
                .parse_original(service, &details.choice.model, &lease.key, &d, body, expire)
                .await;
            let record = details.activity.last_mut().expect("started");
            match result {
                Ok(file) => {
                    record.success = true;
                    record.label =
                        format!("{} 已解析《{}》第 {} 版", service.name, d.name, d.version);
                    lease.files.push((d.id, d.version, file));
                }
                Err(e) => {
                    record.label = format!("未能确认《{}》的解析结果", d.name);
                    let _ = self.db.attach_search(id, details);
                    return Err(format!(
                        "{} 解析原件未完成。{e} 未自动重传。原件仍在本地，可以改用按需读取。",
                        service.name
                    ));
                }
            }
            if !self.db.attach_search(id, details).unwrap_or(false) {
                return Err("要求已变更。".into());
            }
            self.changed();
        }
        lease.attach(prompt);
        Ok(lease)
    }
}
