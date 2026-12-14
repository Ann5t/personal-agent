//! The only offline actions we replay are cancellations. Keep them in the
//! encrypted pairing record, outside backups. Never enqueue arbitrary commands,
//! approvals, guidance, sends or file contents. A new pairing starts empty.
use super::*;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Pause { revision: i64 },
    End { revision: i64 },
    Answer,
    Skip { fingerprint: String },
    Stop { fingerprint: String },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: String,
    action: Action,
    label: String,
}

fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

impl Request {
    fn valid(&self) -> bool {
        uuid(&self.id)
            && self.label.chars().count() <= 90
            && !self.label.chars().any(char::is_control)
            && match &self.action {
                Action::Pause { revision } | Action::End { revision } => *revision >= 0,
                Action::Answer => true,
                Action::Skip { fingerprint } | Action::Stop { fingerprint } => {
                    fingerprint.len() == 64 && fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
                }
            }
    }
    fn command(&self) -> Value {
        let id = &self.id;
        match &self.action {
            Action::Pause { revision } | Action::End { revision } => {
                let name = if matches!(self.action, Action::Pause { .. }) {
                    "pause"
                } else {
                    "stop"
                };
                json!({"op":"adjust_goal","message":id,"revision":revision,"change":{"action":name}})
            }
            Action::Answer => json!({"op":"stop","id":id, "ordinary":true}),
            Action::Skip { fingerprint } | Action::Stop { fingerprint } => {
                let decision = if matches!(self.action, Action::Skip { .. }) {
                    "skip"
                } else {
                    "stop"
                };
                json!({"op":"decide","id":id,"fingerprint":fingerprint,"decision":decision})
            }
        }
    }
    fn receipt(&self, result: &Value) -> &'static str {
        match self.action {
            Action::Pause { .. } => "主设备已确认暂停。",
            Action::End { .. } => "主设备已确认停止后续工作。",
            Action::Answer if result == true => "回答已停止。",
            Action::Answer => "收到请求时回答已经结束，已有内容已保留。",
            _ => match result["stage"].as_str() {
                Some("rejected") => "本次运行已跳过。",
                Some("stopping") => "主设备已收到，正在等待执行端确认停止。",
                Some("stopped") => "运行已停止。",
                Some("completed") => "收到请求时运行已完成，结果已保留。",
                Some("expired") => "收到请求时运行申请已经过期。",
                _ => "运行状态已变化，未重复操作。请查看最新进度。",
            },
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    key: String,
    request: Request,
    at: i64,
    receipt: Option<String>,
}

impl App {
    pub(super) async fn local_interrupts(
        &self,
        connection: &Connection,
        body: &Value,
    ) -> Result<Value> {
        let mut state = self.links.lock().await;
        if !state
            .connection()
            .is_some_and(|c| c.target.secret == connection.target.secret)
        {
            bail!(proxy::STALE)
        }
        let mut config = state.config.clone();
        let list = &mut config.interrupts;
        match body["op"].as_str() {
            Some("queue_interrupt") => {
                let req: Request = serde_json::from_value(body["request"].clone())
                    .map_err(|_| Invalid("无法识别停止请求。"))?;
                if !req.valid() {
                    bail!(Invalid("停止对象已变化，请重新打开进度。"))
                }
                if !list.iter().any(|it| {
                    it.request.id == req.id
                        && it.request.action == req.action
                        && it.receipt.is_none()
                }) {
                    list.push(Entry {
                        key: new_id(),
                        request: req,
                        at: now_ms(),
                        receipt: None,
                    });
                }
            }
            Some("ack_interrupt") => {
                list.retain(|it| it.receipt.is_none() || body["key"] != it.key);
            }
            Some("interrupts") => return Ok(json!(list)),
            _ => bail!(proxy::STALE),
        }
        let data = json!(list);
        state.commit(&self.db, config)?;
        Ok(data)
    }
}

// Bounded retry frequency, no locks held across requests. The pinned device,
// unique answer ID, proposal fingerprint and goal revision cannot be rebound.
pub(super) fn launch(owner: std::sync::Weak<App>) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let Some(app) = owner.upgrade() else { return };
            let (connection, pending) = {
                let state = app.links.lock().await;
                if state.config.interrupts.is_empty() {
                    continue;
                }
                let Some(c) = state.connection() else {
                    continue;
                };
                (
                    c,
                    state
                        .config
                        .interrupts
                        .iter()
                        .filter(|it| it.receipt.is_none())
                        .cloned()
                        .collect::<Vec<_>>(),
                )
            };
            for item in pending {
                {
                    let state = app.links.lock().await;
                    if !state
                        .connection()
                        .is_some_and(|c| c.target.secret == connection.target.secret)
                    {
                        break;
                    }
                }
                let receipt = match connection
                    .send("/v1/command", &item.request.command())
                    .await
                {
                    Ok(result) => item.request.receipt(&result),
                    Err(e) if e.is::<RemoteError>() => {
                        "工作或授权已经变化，未确认停止。请查看最新进度。"
                    }
                    Err(_) => break,
                };
                let mut state = app.links.lock().await;
                if !state
                    .connection()
                    .is_some_and(|c| c.target.secret == connection.target.secret)
                {
                    break;
                }
                let mut config = state.config.clone();
                if let Some(entry) = config.interrupts.iter_mut().find(|it| it.key == item.key) {
                    entry.receipt = Some(receipt.into());
                    if state.commit(&app.db, config).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_cannot_be_used_to_grant_or_change_requirements() {
        for action in [
            json!({"kind":"allow"}),
            json!({"kind":"guide","revision":1}),
            json!({"kind":"stop","fingerprint":"123","decision":"allow"}),
        ] {
            assert!(serde_json::from_value::<Action>(action).is_err())
        }
        let mut req = Request {
            id: new_id(),
            action: Action::Pause { revision: 4 },
            label: "光学作业".into(),
        };
        assert!(req.valid());
        assert_eq!(req.command()["change"]["action"], "pause");
        assert_eq!(req.command()["revision"], 4);
        req.action = Action::Skip {
            fingerprint: "1".repeat(64),
        };
        assert_eq!(req.command()["decision"], "skip");
        assert!(
            req.receipt(&json!({"stage":"completed"}))
                .contains("结果已保留")
        );
    }
}
