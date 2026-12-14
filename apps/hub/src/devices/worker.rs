//! One serial runner per opted-in device. Never expose an inbound executor port.
use super::{
    jobs::{Binding, Operation, Work},
    *,
};
#[cfg(target_os = "android")]
use crate::android::runner as agent_runner;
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
        #[cfg(target_os="android")]
        let hint="手机未能启动独立计算环境。请保持应用打开后重试。";
        #[cfg(target_os="linux")]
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
                let verified = links
                    .workers
                    .verified
                    .as_ref()
                    .is_some_and(|b| b.same_runner(&binding));
                (binding, verified, links.connection())
            };
            if !verified {
                let result = if binding.target.python() {
                    probe().await
                } else if !binding.target.tools.is_empty() {
                    Ok(agent_protocol::runs::TOOLS_ONLY.into())
                } else {
                    Err(Invalid("没有可用的本机工具。").into())
                };
                let mut links = app.links.lock().await;
                if links
                    .config
                    .executor
                    .as_ref()
                    .is_some_and(|b| b.same_runner(&binding))
                {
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

#[cfg(not(target_os = "android"))]
type Incoming = agent_runner::remote::Copy;
#[cfg(target_os = "android")]
type Incoming = Vec<u8>;

enum Program {
    Isolated(String),
    #[cfg(not(target_os = "android"))]
    Registered(agent_runner::native::Entry, Duration),
    #[cfg(not(target_os = "android"))]
    Mcp(Box<super::mcp::Call>),
}

#[derive(Clone)]
struct Worker {
    app: Arc<App>,
    binding: Binding,
    owner: String,
    connection: Option<Connection>,
}
impl Worker {
    async fn valid(&self) -> bool {
        let links = self.app.links.lock().await;
        links
            .workers
            .verified
            .as_ref()
            .is_some_and(|b| b.same_runner(&self.binding))
            && links.active().map_or("", |d| d.id.as_str()) == self.owner
    }

    async fn active_tool(&self, key: Option<&str>) -> bool {
        if !self.valid().await {
            return false;
        }
        let Some(key) = key else { return true };
        self.app
            .links
            .lock()
            .await
            .config
            .programs
            .iter()
            .any(|p| p.tool.key == key)
    }
    async fn program(&self, ticket: &Ticket) -> Result<Program> {
        #[cfg(not(target_os = "android"))]
        if let Some(tool) = ticket.proposal.local_tool() {
            let local = self
                .app
                .links
                .lock()
                .await
                .config
                .programs
                .iter()
                .find(|r| &r.tool == tool)
                .cloned()
                .ok_or(Invalid("这个工具已移除。"))?;
            if tool.mcp.is_some() {
                let args = ticket.proposal.code.clone();
                return Ok(Program::Mcp(Box::new(
                    tokio::task::spawn_blocking(move || super::mcp::Call::check(local, args))
                        .await??,
                )));
            }
            return Ok(Program::Registered(
                local.check().await?,
                Duration::from_secs(u64::from(tool.seconds)),
            ));
        }
        ensure!(
            ticket.proposal.tool.is_none() && ticket.proposal.target.python(),
            Invalid("指定的工具不可用。")
        );
        Ok(Program::Isolated(ticket.proposal.code.clone()))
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
            self.app.worker_message(None, &work).await?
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
            self.binding.target.satisfies(&ticket.proposal.target) && self.valid().await,
            Invalid("执行目标已变化。")
        );
        let hash = fingerprint(&ticket)?;
        ensure!(
            ticket.input.is_some() == agent_domain::runs::needs_data(&ticket.proposal),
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
        let data = if let Some(ref input) = ticket.input {
            Some(self.receive_input(input, &ticket.id, &hash).await?)
        } else {
            None
        };
        let Ok(program) = self.program(&ticket).await else {
            self.send::<bool>(Operation::Unavailable {
                id: ticket.id,
                hash,
            })
            .await?;
            return Ok(());
        };
        let key = ticket.proposal.tool.as_deref();
        if !self.active_tool(key).await {
            return Ok(());
        }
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
        if !granted || !self.active_tool(key).await || !db.arm(&self.owner, &ticket)? {
            return Ok(());
        }
        let mut event = Event {
            files: vec![],
            id: ticket.id,
            fingerprint: hash,
            sequence: 1,
            stage: Stage::Running,
            output: String::new(),
            note: String::new(),
        };
        self.execute(program, key, data, start, &mut event).await;
        db.retain_result(&self.owner, &event)?;
        Ok(())
    }

    async fn receive_input(
        &self,
        selected: &agent_protocol::runs::Input,
        id: &str,
        hash: &str,
    ) -> Result<Incoming> {
        use agent_protocol::FILE_PART_BYTES;
        use sha2::{Digest, Sha256};
        let length = selected.size_to_send();
        #[cfg(not(target_os = "android"))]
        let mut data = Incoming::create()?;
        #[cfg(target_os = "android")]
        let mut data = {
            ensure!(
                length <= agent_protocol::runs::MOBILE_WINDOW as i64,
                Invalid("请为手机选择一个数据片段。")
            );
            Vec::with_capacity(length as usize)
        };
        let mut sha = Sha256::new();
        let mut offset = 0;
        while offset < length {
            let encoded: String = self
                .send(Operation::Input {
                    id: id.to_owned(),
                    hash: hash.to_owned(),
                    offset,
                })
                .await?;
            ensure!(
                encoded.len() <= FILE_PART_BYTES.div_ceil(3) * 4,
                Invalid("数据块过大。")
            );
            let bytes = B64.decode(encoded)?;
            ensure!(
                bytes.len() as i64 == (length - offset).min(FILE_PART_BYTES as i64),
                Invalid("文件块不完整。")
            );
            #[cfg(not(target_os = "android"))]
            data.append(&bytes)?;
            #[cfg(target_os = "android")]
            data.extend_from_slice(&bytes);
            sha.update(&bytes);
            offset += bytes.len() as i64;
        }
        ensure!(
            agent_domain::digest_hex(&sha.finalize()) == selected.expected_digest(),
            Invalid("传输文件校验未通过。")
        );
        Ok(data)
    }

    async fn execute(
        &self,
        program: Program,
        key: Option<&str>,
        data: Option<Incoming>,
        start: Instant,
        event: &mut Event,
    ) {
        use agent_runner::Outcome;
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let (output, latest) = tokio::sync::watch::channel(String::new());
        #[cfg(not(target_os = "android"))]
        let authorize = {
            let (worker, id, hash, target_key) = (
                self.clone(),
                event.id.clone(),
                event.fingerprint.clone(),
                key.map(str::to_owned),
            );
            async move {
                matches!(
                    timeout(
                        Duration::from_secs(3),
                        worker.send::<Response>(Operation::Check { id, hash })
                    )
                    .await,
                    Ok(Ok(Response::Continue))
                ) && worker.active_tool(target_key.as_deref()).await
            }
        };
        let mut task = tokio::task::spawn_blocking(move || {
            ensure!(
                start.elapsed() < Duration::from_secs(3),
                Invalid("许可传输超时。")
            );
            let update = |text: &str| {
                output.send_if_modified(|old| {
                    if old != text {
                        *old = bounded(text);
                        true
                    } else {
                        false
                    }
                });
                !cancelled.load(Ordering::Acquire)
            };
            match program {
                Program::Isolated(script) => {
                    #[cfg(not(target_os = "android"))]
                    {
                        agent_runner::remote::run(&script, data, update)
                    }
                    #[cfg(target_os = "android")]
                    {
                        agent_runner::run_with_data(&script, data.as_deref(), update)
                            .map(|r| (r, vec![]))
                    }
                }
                #[cfg(not(target_os = "android"))]
                Program::Registered(task, time) => task.run(data, time, update),
                #[cfg(not(target_os = "android"))]
                Program::Mcp(call) => {
                    tokio::runtime::Handle::current().block_on(call.run(cancelled, authorize))
                }
            }
        });
        let mut sent = false;
        let mut tick = tokio::time::interval(Duration::from_millis(425));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tick.tick().await;
        let result = loop {
            tokio::select! {
                result=&mut task=>break result,
                _=tick.tick()=>{
                    if !self.active_tool(key).await{stop.store(true,Ordering::Release);continue}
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
                        let check=self.send::<Response>(Operation::Check{id:event.id.clone(),hash:event.fingerprint.clone()});
                        match timeout(Duration::from_secs(2),check).await{
                            Ok(Ok(Response::Stop | Response::Recorded))=>stop.store(true,Ordering::Release),
                            Ok(Err(e)) if access_lost(&e)=>stop.store(true,Ordering::Release),
                            _=>{}
                        }
                    }
                }
            }
        };
        event.sequence += 1;
        match result {
            Ok(Ok((report, files))) => {
                event.files = files;
                event.output = bounded(&report.output);
                let (stage, note) = match report.outcome {
                    Outcome::Complete => (Stage::Completed, ""),
                    Outcome::Stopped if key.is_some() => (
                        Stage::Stopped,
                        "工具进程已结束。此前操作可能已生效，请核对实际设备。",
                    ),
                    Outcome::Failed if key.is_some() => {
                        (Stage::Failed, "工具返回了错误。请检查输出和设备状态。")
                    }
                    Outcome::TimedOut if key.is_some() => (
                        Stage::Failed,
                        "达到登记的时限，已结束程序。已发生的外部操作可能仍有效。",
                    ),
                    Outcome::TooMuchOutput if key.is_some() => {
                        (Stage::Failed, "工具输出超出预算，已中止。请核对实际设备。")
                    }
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
            Ok(Err(_)) if key.is_some() => {
                event.stage = Stage::Uncertain;
                event.note = "无法核实工具最终结果。请检查实际设备，未自动重试。".into()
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
