//! Every regular request belongs to a workspace. A stale tab must never
//! redirect a draft or a submitted message into a different data set.
use super::*;
use crate::commands::Command;
use axum::http::HeaderMap;
use base64::engine::general_purpose::STANDARD;

pub(super) const STALE: Invalid = Invalid("当前设备已切换。请重新打开应用。");
const INVALID: Invalid = Invalid("请求无法读取，请检查版本和附件。");

// Android has a local service for setup and backup, never a local workspace.
fn phone_setup(command: &Command) -> bool {
    use Command::*;
    matches!(
        command,
        Overview
            | Location
            | CheckUpdate
            | Configure { .. }
            | Discover { .. }
            | RemoveService { .. }
            | Defaults { .. }
            | Chatgpt { .. }
    )
}

fn setup_overview(view: &mut Value) {
    let has_data = view["spaces"].as_array().is_some_and(|s| !s.is_empty());
    view["has_local_data"] = json!(has_data);
    view["spaces"] = json!([]);
    view["trash"] = json!({});
    view["busy"] = json!([]);
    if let Some(fields) = view.as_object_mut() {
        fields.remove("inbox");
        fields.remove("attention");
    }
}

impl Connection {
    async fn send(&self, path: &'static str, value: &Value) -> Result<Value> {
        self.channel
            .send(path, value, Some(&self.target.secret))
            .await
    }
}

impl App {
    pub(crate) async fn client_backup(
        &self,
        headers: &HeaderMap,
        password: zeroize::Zeroizing<Vec<u8>>,
    ) -> Result<(Option<String>, Vec<u8>)> {
        let Some(connection) = self
            .route(headers)
            .await
            .map_err(|_| Invalid("当前工作空间已切换，未导出备份。"))?
        else {
            let db = self.db.clone();
            let data = tokio::task::spawn_blocking(move || db.export_backup(&password)).await??;
            return Ok((None, data));
        };
        let data = connection
            .channel
            .backup(password, &connection.target.secret)
            .await?;
        let Some(current) = self.route(headers).await? else {
            bail!(STALE)
        };
        if current.target.secret != connection.target.secret {
            bail!(STALE)
        }
        Ok((Some(current.target.host.id), data))
    }
    pub(crate) async fn android_update(
        &self,
        headers: &HeaderMap,
        item: &crate::mobile_update::Request,
    ) -> Result<Vec<u8>> {
        let Some(connection) = self.route(headers).await? else {
            bail!(STALE)
        };
        let bytes = connection
            .channel
            .android_update(item, &connection.target.secret)
            .await?;
        let Some(current) = self.route(headers).await? else {
            bail!(STALE)
        };
        if current.target.secret != connection.target.secret {
            bail!(STALE)
        }
        Ok(bytes)
    }

    async fn route(&self, headers: &HeaderMap) -> Result<Option<Connection>> {
        let state = self.links.lock().await;
        let expected = state.workspace_id().unwrap_or_default();
        let actual = headers
            .get("x-workspace")
            .map(|s| s.to_str().unwrap_or("!"))
            .unwrap_or_default();
        if expected != actual {
            bail!(STALE)
        }
        Ok(state.connection())
    }
    pub(crate) async fn ensure_workspace(&self, headers: &HeaderMap) -> Result<()> {
        self.route(headers).await.map(|_| ())
    }
    pub(crate) async fn client_action(
        &self,
        headers: &HeaderMap,
        mut body: Value,
    ) -> Result<Value> {
        let Some(connection) = self.route(headers).await? else {
            let input = serde_json::from_value(body).map_err(|_| INVALID)?;
            if cfg!(target_os = "android") {
                if !phone_setup(&input) {
                    bail!(Invalid("请先连接电脑或服务器。"));
                }
                if matches!(input, Command::Overview) {
                    let mut view = self.execute(input).await?;
                    setup_overview(&mut view);
                    return Ok(view);
                }
            }
            return self.execute(input).await;
        };
        let server = &connection.target.host.id;
        match body["op"].as_str().unwrap_or_default() {
            "check_update" | "install_update" => {
                return self
                    .execute(serde_json::from_value(body).map_err(|_| INVALID)?)
                    .await;
            }
            "members" => {
                body.as_object_mut().ok_or(INVALID)?.remove("op");
                let result = connection.send("/v1/members", &body).await?;
                self.route(headers).await?;
                return Ok(result);
            }
            "draft" | "save_draft" | "location" => {
                let action = serde_json::from_value(body).map_err(|_| INVALID)?;
                let db = self.db.clone();
                let owner = server.clone();
                return tokio::task::spawn_blocking(move || {
                    use Command::*;
                    match action {
                        Draft { space } => {
                            let (draft, uploads) = db.peer_draft(&owner, space.as_deref())?;
                            let mut data = serde_json::to_value(draft)?;
                            data["uploads"] = serde_json::to_value(uploads)?;
                            Ok(data)
                        }
                        SaveDraft {
                            space,
                            draft,
                            uploads,
                        } => {
                            db.save_peer_draft(
                                &owner,
                                space.as_deref(),
                                &draft,
                                uploads.as_deref(),
                            )?;
                            Ok(Value::Null)
                        }
                        Location => Ok(json!(db.location().parent())),
                        _ => bail!(INVALID),
                    }
                })
                .await?;
            }
            _ => {}
        }
        let mut result = connection.send("/v1/command", &body).await?;
        if body["op"] == "send"
            && let Some(id) = body["input"]["request"].as_str()
        {
            let space = body["input"]["space"].as_str();
            if self.db.submitted_peer_draft(server, space, id).is_err() {
                eprintln!("已发送，但本机草稿暂未清除。");
            }
        }
        if body["op"] == "overview" {
            result["linked"] = json!(connection.target.host);
            // The original invitation describes the host on pairing day. Use
            // the live service version when its executable has been updated.
            result["linked"]["version"] = result["version"].clone();
            result["version"] = json!(VERSION);
            result["platform"] = json!(std::env::consts::OS);
            result["architecture"] = json!(std::env::consts::ARCH);
        }
        self.route(headers).await?;
        Ok(result)
    }

    pub(crate) async fn changes(&self, headers: &HeaderMap, after: i64) -> Result<Value> {
        let mut rx = self.clock.subscribe();
        if let Some(link) = self.route(headers).await? {
            let result = link.send("/v1/changes", &json!({"after":after})).await?;
            self.route(headers).await?;
            return Ok(result);
        }
        if *rx.borrow_and_update() == after {
            let _ = tokio::time::timeout(Duration::from_secs(20), rx.changed()).await;
        }
        self.route(headers).await?;
        Ok(json!({"revision":*rx.borrow()}))
    }
    pub(crate) async fn download(&self, id: String, version: i64) -> Result<Vec<u8>> {
        let active = self.links.lock().await.connection();
        if let Some(link) = active {
            let result = link
                .send(
                    "/v1/command",
                    &json!({"op":"content","id":id,"version":version,"download":true}),
                )
                .await?;
            let value = result["data"].as_str().ok_or(INVALID)?;
            return Ok(STANDARD.decode(value)?);
        }
        if cfg!(target_os = "android") {
            bail!(Invalid("请先连接电脑或服务器。"))
        }
        let db = self.db.clone();
        Ok(
            tokio::task::spawn_blocking(move || db.content(&id, Some(version)))
                .await??
                .data,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_setup_keeps_settings_but_does_not_expose_local_work() {
        let mut view = json!({
            "spaces":[{"title":"private project"}],
            "trash":{"private file":1}, "busy":["private request"],
            "inbox":{"latest":"private notification"},"attention":["private id"],
            "services":[{"name":"本机模型"}], "platform":"android", "revision":4
        });
        setup_overview(&mut view);
        assert_eq!(view["has_local_data"], true);
        assert_eq!(view["services"][0]["name"], "本机模型");
        assert_eq!(view["revision"], 4);
        assert!(!view.to_string().contains("private"));
        assert!(phone_setup(&Command::Overview));
        assert!(phone_setup(&Command::Location));
        assert!(phone_setup(&Command::CheckUpdate));
        assert!(phone_setup(&Command::RemoveService { id: "mock".into() }));
        assert!(!phone_setup(&Command::Targets));
        assert!(!phone_setup(&Command::Draft { space: None }));
        assert!(!phone_setup(&Command::InboxSignal));
        assert!(!phone_setup(&Command::Create {
            kind: agent_protocol::SpaceKind::Project,
            title: "should not be saved".into(),
        }));
    }
}
