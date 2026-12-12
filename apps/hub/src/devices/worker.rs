//! One serial runner per opted-in computer. Never expose an inbound executor port.
use super::{
    jobs::{Binding, Operation, Work},
    *,
};
use agent_domain::runs::fingerprint;
use agent_protocol::runs::{Event, OUTPUT_LIMIT, Response, Stage, Ticket};
use anyhow::ensure;
use std::sync::{
    Weak,
    atomic::{AtomicBool, Ordering},
};
use tokio::time::{sleep, timeout};

pub(super) async fn probe() -> Result<String> {
    tokio::task::spawn_blocking(agent_runner::probe).await?.map_err(|_|{
        #[cfg(windows)]
        let hint="隔离检查未通过。请使用 Windows 完整安装包，并确认 Windows 11 已更新。";
        #[cfg(not(windows))]
        let hint="隔离检查未通过。需要与本机架构一致的系统 Python 3、bubblewrap、util-linux 及可用的用户命名空间。";
        anyhow::Error::new(Invalid(hint))
    })
}

pub(super) fn launch(owner: Weak<App>) {
    tokio::spawn(async move {
        let mut pause = Duration::ZERO;
        loop {
            sleep(pause).await;
            let Some(app) = owner.upgrade() else { return };
            let (binding, verified, connection) = {
                let links = app.links.lock().await;
                let Some(binding) = links.config.executor.clone() else {
                    pause = Duration::from_secs(2);
                    continue;
                };
                if links.workers.problem.is_some() {
                    pause = Duration::from_secs(2);
                    continue;
                }
                let verified = links.workers.verified.as_ref() == Some(&binding);
                (binding, verified, links.connection())
            };
            if !verified {
                let result = probe().await;
                let mut links = app.links.lock().await;
                if links.config.executor.as_ref() == Some(&binding) {
                    if result.as_ref().ok() == Some(&binding.target.runtime) {
                        links.workers.verified = Some(binding);
                    } else {
                        links.workers.problem = Some("运行环境已变化。请重新检查后启用。".into());
                    }
                }
                pause = Duration::from_millis(100);
                continue;
            }
            let worker = Worker {
                owner: binding.owner.clone(),
                binding,
                connection,
                app,
            };
            let result = worker.step().await;
            pause = if result.is_err() {
                Duration::from_secs(3)
            } else {
                Duration::from_millis(100)
            };
        }
    });
}

struct Worker {
    app: Arc<App>,
    binding: Binding,
    owner: String,
    connection: Option<Connection>,
}
impl Worker {
    async fn valid(&self) -> bool {
        let links = self.app.links.lock().await;
        links.workers.verified.as_ref() == Some(&self.binding)
            && links.active().map_or("", |d| d.id.as_str()) == self.owner
    }

    async fn send<T: serde::de::DeserializeOwned>(&self, action: Operation) -> Result<T> {
        ensure!(self.valid().await, Invalid("执行设备已断开。"));
        let work = Work {
            target: self.binding.target.clone(),
            action,
        };
        let reply = if let Some(link) = &self.connection {
            link.channel
                .send("/v1/work", &work, Some(&link.target.secret))
                .await?
        } else {
            self.app.worker_message(None, &work, true).await?
        };
        Ok(serde_json::from_value(reply)?)
    }

    async fn step(&self) -> Result<()> {
        let db = &self.app.db;
        // Reconcile the journal before taking any new work. No script is sent with a report.
        if let Some(event) = db.pending_result(&self.owner)? {
            let reply: Response = self
                .send(Operation::Report {
                    event: event.clone(),
                })
                .await?;
            if reply == Response::Recorded {
                db.acknowledge(&self.owner, &event)?;
            }
            return Ok(());
        }
        let Some(ticket) = self.send::<Option<Ticket>>(Operation::Poll).await? else {
            return Ok(());
        };
        ensure!(
            ticket.proposal.target == self.binding.target && self.valid().await,
            Invalid("执行目标已变化。")
        );
        let hash = fingerprint(&ticket)?;
        ensure!(
            ticket.input.is_some() == agent_domain::runs::uses_input(&ticket.proposal.code),
            Invalid("本次计算缺少已核对的文件。")
        );
        ensure!(
            db.remember_ticket(&self.owner, &ticket)?,
            Invalid("这个操作不能重复启动。")
        );
        if !self
            .send::<bool>(Operation::Received {
                id: ticket.id.clone(),
                hash: hash.clone(),
            })
            .await?
        {
            return Ok(());
        }
        let data = if let Some(selected) = &ticket.input {
            let encoded: String = self
                .send(Operation::Input {
                    id: ticket.id.clone(),
                    hash: hash.clone(),
                })
                .await?;
            ensure!(
                encoded.len() <= agent_protocol::runs::INPUT_LIMIT.div_ceil(3) * 4,
                Invalid("数据过大。")
            );
            let bytes = B64.decode(encoded)?;
            ensure!(
                bytes.len() as i64 == selected.size
                    && agent_domain::digest(&bytes) == selected.digest,
                Invalid("文件校验未通过。")
            );
            Some(bytes)
        } else {
            None
        };
        // Bound launch permission by elapsed time, independent of clock skew between machines.
        let start = Instant::now();
        let granted = timeout(
            Duration::from_secs(3),
            self.send::<bool>(Operation::Grant {
                id: ticket.id.clone(),
                hash: hash.clone(),
            }),
        )
        .await??;
        if !granted || !self.valid().await || !db.arm(&self.owner, &ticket)? {
            return Ok(());
        }
        let mut event = Event {
            id: ticket.id,
            fingerprint: hash,
            sequence: 1,
            stage: Stage::Running,
            output: String::new(),
            note: String::new(),
        };
        self.execute(ticket.proposal.code, data, start, &mut event)
            .await;
        db.retain_result(&self.owner, &event)?;
        Ok(())
    }

    async fn execute(
        &self,
        script: String,
        data: Option<Vec<u8>>,
        start: Instant,
        event: &mut Event,
    ) {
        use agent_runner::Outcome;
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let (output, latest) = tokio::sync::watch::channel(String::new());
        let mut task = tokio::task::spawn_blocking(move || {
            ensure!(
                start.elapsed() < Duration::from_secs(3),
                Invalid("许可传输超时。")
            );
            agent_runner::run_with_data(&script, data.as_deref(), |text| {
                output.send_if_modified(|old| {
                    if old != text {
                        *old = bounded(text);
                        true
                    } else {
                        false
                    }
                });
                !cancelled.load(Ordering::Acquire)
            })
        });
        let mut sent = false;
        let mut tick = tokio::time::interval(Duration::from_millis(425));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tick.tick().await;
        let result = loop {
            tokio::select! {
                result=&mut task=>break result,
                _=tick.tick()=>{
                    if !self.valid().await{stop.store(true,Ordering::Release);continue}
                    let text=latest.borrow().clone();
                    if !sent||event.output!=text{
                        event.output=text;
                        event.sequence+=1;
                        let report=self.send::<Response>(Operation::Report{event:event.clone()});
                        match timeout(Duration::from_secs(2),report).await{
                            Ok(Ok(Response::Continue))=>sent=true,
                            Ok(Ok(_))=>stop.store(true,Ordering::Release),
                            Ok(Err(e)) if access_lost(&e)=>stop.store(true,Ordering::Release),
                            _=>sent=false,
                        }
                    }else{
                        let check=self.send::<bool>(Operation::Check{id:event.id.clone(),hash:event.fingerprint.clone()});
                        match timeout(Duration::from_secs(2),check).await{
                            Ok(Ok(true))=>stop.store(true,Ordering::Release),
                            Ok(Err(e)) if access_lost(&e)=>stop.store(true,Ordering::Release),
                            _=>{}
                        }
                    }
                }
            }
        };
        event.sequence += 1;
        match result {
            Ok(Ok(report)) => {
                event.output = bounded(&report.output);
                let (stage, note) = match report.outcome {
                    Outcome::Complete => (Stage::Completed, ""),
                    Outcome::Stopped => (Stage::Stopped, "设备已确认结束进程。"),
                    Outcome::TimedOut => (Stage::Failed, "超过 20 秒，已中止。"),
                    Outcome::TooMuchOutput => {
                        (Stage::Failed, "超过 48 KB 输出限制，已中止并保留前一部分。")
                    }
                    Outcome::Failed => (Stage::Failed, "程序或隔离环境返回错误。"),
                };
                event.stage = stage;
                event.note = note.into();
            }
            Ok(Err(_)) => {
                event.stage = Stage::Failed;
                event.note = "未能在许可时间内启动或维持隔离环境。没有切换到普通终端。".into();
            }
            Err(_) => {
                event.stage = Stage::Uncertain;
                event.note = "执行进程中断，无法确认结果。".into();
            }
        }
    }
}

fn bounded(text: &str) -> String {
    text[..text.floor_char_boundary(OUTPUT_LIMIT)].to_owned()
}
