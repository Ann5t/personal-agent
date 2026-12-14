use super::{App, Receipt, Request, Work};
use agent_domain::Invalid;
use agent_protocol::{new_id, preview::Action};
use agent_runner::preview::Browser;
use anyhow::{Result, ensure};
use serde_json::json;
use std::{
    sync::Weak,
    time::{Duration, Instant},
};
use tokio::{
    task::spawn_blocking,
    time::{sleep, timeout},
};

#[cfg(windows)]
const FAILED: &str = "未能启动独立预览。请检查 Microsoft Edge 并使用完整版安装程序。";
#[cfg(target_os = "linux")]
const FAILED: &str = "请检查 Python 3 和 Chromium 或 Chrome，用普通用户启动并保留浏览器沙盒。";
pub(super) async fn probe() -> Result<()> {
    spawn_blocking(agent_runner::preview::probe)
        .await?
        .map_err(|_| Invalid(FAILED).into())
}

struct Live {
    browser: Browser,
    id: String,
    last: u64,
    image: String,
}
struct Controller {
    live: Option<Live>,
    receipt: Option<Receipt>,
    instance: String,
}
impl Controller {
    fn stop(&mut self) {
        if let Some(session) = self.live.take() {
            spawn_blocking(move || drop(session));
        }
        self.receipt = None;
    }
    async fn next(&mut self, app: &App) -> Result<bool> {
        let link = app.links.lock().await.connection();
        let feedback = Request::Feedback {
            instance: self.instance.clone(),
            receipt: self.receipt.take(),
        };
        let value = if let Some(conn) = link {
            let payload = json!({"op":"preview","input":feedback});
            timeout(
                Duration::from_secs(4),
                conn.channel
                    .send("/v1/command", &payload, Some(&conn.target.secret)),
            )
            .await??
        } else {
            app.preview(None, feedback).await?
        };
        let Some(work) = serde_json::from_value::<Option<Work>>(value)? else {
            return Ok(false);
        };
        // Settings can change between offering this device and receiving work.
        let state = app.links.lock().await;
        ensure!(
            state.config.page_preview && state.preview.ready.as_ref() == Some(&self.instance),
            "disabled"
        );
        drop(state);
        let mut receipt = Receipt {
            id: work.id.clone(),
            seq: work.seq,
            failed: true,
            frame: None,
        };
        let live = self.live.take();
        if let Ok(Ok((session, frame))) = spawn_blocking(move || render(live, work)).await {
            self.live = Some(session);
            receipt.failed = false;
            receipt.frame = frame;
        }
        self.receipt = Some(receipt);
        Ok(true)
    }
}

fn render(
    live: Option<Live>,
    work: Work,
) -> Result<(Live, Option<agent_protocol::preview::Frame>)> {
    let mut active = match work.action {
        Action::Start { .. } => {
            ensure!(live.is_none() && work.seq == 1, "out of order");
            Live {
                browser: Browser::new()?,
                id: work.id.clone(),
                last: 0,
                image: String::new(),
            }
        }
        _ => live.ok_or_else(|| anyhow::anyhow!("missing preview"))?,
    };
    ensure!(
        active.id == work.id && work.seq == active.last + 1,
        "stale input"
    );
    let frame = active.browser.run(&work.action)?;
    active.last = work.seq;
    let digest = format!(
        "{}-{}-{}-{}",
        frame.issues,
        frame.width,
        frame.overflow,
        agent_domain::digest(frame.image.as_bytes())
    );
    let changed = digest != active.image || !matches!(work.action, Action::Watch);
    active.image = digest;
    Ok((active, changed.then_some(frame)))
}

pub(in crate::devices) fn launch(owner: Weak<App>) {
    tokio::spawn(async move {
        let mut controller = Controller {
            live: None,
            receipt: None,
            instance: String::new(),
        };
        let mut pause = Duration::ZERO;
        loop {
            sleep(pause).await;
            let Some(app) = owner.upgrade() else {
                controller.stop();
                return;
            };
            let mut state = app.links.lock().await;
            state.preview.broker.expire(Instant::now());
            pause = Duration::from_millis(800);
            if !state.config.page_preview || state.preview.problem.is_some() {
                controller.stop();
                continue;
            }
            let Some(instance) = state.preview.ready.clone() else {
                let attempt = state.preview.attempt;
                drop(state);
                let ok = probe().await.is_ok();
                let mut state = app.links.lock().await;
                if state.config.page_preview
                    && state.preview.attempt == attempt
                    && state.preview.ready.is_none()
                {
                    if ok {
                        state.preview.ready = Some(new_id())
                    } else {
                        state.preview.problem = Some(FAILED)
                    }
                    app.changed();
                }
                continue;
            };
            drop(state);
            if instance != controller.instance {
                controller.stop();
                controller.instance = instance;
            }
            match controller.next(&app).await {
                Ok(true) => pause = Duration::from_millis(280),
                Ok(false) => controller.stop(),
                Err(_) => {
                    controller.stop();
                    pause = Duration::from_secs(2);
                }
            }
        }
    });
}
