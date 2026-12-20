//! Pairing a computer for calculation is distinct from pairing a chat client.
//! Device grants follow a message through queueing, execution and review.
pub(crate) mod routing;
use routing::Sample;
mod executor;
pub(crate) mod inventory;
mod permit;
mod wire;
use super::{Task, sandbox};
use anyhow::{Context, Result, ensure};
pub use executor::start;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite};
use wire::{read, receive, send, send_blob};

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS executors(
            device TEXT PRIMARY KEY,arch TEXT NOT NULL,version TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS queued_targets(
            message INTEGER PRIMARY KEY,device TEXT NOT NULL,label TEXT NOT NULL,arch TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS turn_targets(
            turn INTEGER PRIMARY KEY,device TEXT NOT NULL,label TEXT NOT NULL,arch TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS dispatched(run INTEGER PRIMARY KEY);
        CREATE TRIGGER IF NOT EXISTS forget_queued_target AFTER DELETE ON waiting BEGIN
            DELETE FROM queued_targets WHERE message=OLD.id;
        END;
        CREATE TRIGGER IF NOT EXISTS forget_turn_target AFTER DELETE ON turns BEGIN
            DELETE FROM turn_targets WHERE turn=OLD.seq;
        END;
        CREATE TRIGGER IF NOT EXISTS forget_dispatch AFTER DELETE ON calculations BEGIN
            DELETE FROM dispatched WHERE run=OLD.id;
        END;")?;
    routing::schema(db)
}

#[derive(Clone, Debug)]
pub enum Target {
    Pinned {
        device: String,
        label: String,
        arch: String,
        stamp: String,
    },
    // Persist the generation of each grant. A revoked or newly added worker
    // cannot inherit an old queued message, even if the label is identical.
    Auto(Vec<String>),
    Host(String),
}
impl Target {
    pub fn queue(&self, db: &Connection, message: i64) -> Result<()> {
        match self {
            Self::Pinned {
                device,
                label,
                arch,
                stamp,
            } => db.execute(
                "INSERT INTO queued_targets(message,device,label,arch,stamp) VALUES(?,?,?,?,?)",
                params![message, device, label, arch, stamp],
            )?,
            Self::Host(stamp)=> db.execute(
                "INSERT INTO queued_targets(message,device,label,arch,stamp) VALUES(?,'@host','主服务',?,?)",
                params![message,std::env::consts::ARCH, stamp],
            )?,
            Self::Auto(t) => db.execute(
                "INSERT INTO automatic_queue VALUES(?,?)",
                params![message, serde_json::to_string(t)?],
            )?,
        };
        Ok(())
    }
    pub fn attach(&self, db: &Connection, turn: i64) -> Result<()> {
        match self {
            Self::Pinned {
                device,
                label,
                arch,
                stamp,
            } => db.execute(
                "INSERT INTO turn_targets(turn,device,label,arch,stamp) VALUES(?,?,?,?,?)",
                params![turn, device, label, arch, stamp],
            )?,
            Self::Host(stamp)=> db.execute(
                "INSERT INTO turn_targets(turn,device,label,arch,stamp) VALUES(?,'@host','主服务',?,?)",
                params![turn,std::env::consts::ARCH,stamp],
            )?,
            Self::Auto(t) => db.execute(
                "INSERT INTO automatic_turn VALUES(?,?)",
                params![turn, serde_json::to_string(t)?],
            )?,
        };
        Ok(())
    }
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        if row.get::<_, String>(0)? == "@host" {
            return Ok(Self::Host(row.get(3)?));
        }
        Ok(Self::Pinned {
            device: row.get(0)?,
            label: row.get(1)?,
            arch: row.get(2)?,
            stamp: row.get(3)?,
        })
    }
    fn lookup(db: &Connection, id: i64, fixed: &str, pool: &str) -> Result<Option<Self>> {
        if let Some(target) = db.query_row(fixed, [id], Self::read).optional()? {
            return Ok(Some(target));
        }
        let data = db
            .query_row(pool, [id], |r| r.get::<_, String>(0))
            .optional()?;
        Ok(data
            .map(|s| serde_json::from_str(&s).map(Self::Auto))
            .transpose()?)
    }
    pub fn queued(db: &Connection, id: i64) -> Result<Option<Self>> {
        Self::lookup(
            db,
            id,
            "SELECT device,label,arch,stamp FROM queued_targets WHERE message=?",
            "SELECT tickets FROM automatic_queue WHERE message=?",
        )
    }
    pub fn for_turn(db: &Connection, id: i64) -> Result<Option<Self>> {
        Self::lookup(
            db,
            id,
            "SELECT device,label,arch,stamp FROM turn_targets WHERE turn=?",
            "SELECT tickets FROM automatic_turn WHERE turn=?",
        )
    }
    pub fn caption(&self) -> String {
        match self {
            Self::Pinned { label, arch, .. } => format!("{label} · Linux {arch}"),
            Self::Auto(_) => "自动选择".to_string(),
            Self::Host(_) => "仅主服务".to_string(),
        }
    }
}

struct Delivery {
    instrument: Option<Value>,
    id: i64,
    turn: i64,
    code: String,
    inputs: Vec<i64>,
    copies: tempfile::TempDir,
    cancel: Arc<AtomicBool>,
    reply: mpsc::Sender<sandbox::Output>,
}
#[derive(Clone)]
struct Link {
    stamp: String,
    send: tokio::sync::mpsc::Sender<Delivery>,
    revoked: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    capacity: Arc<Mutex<Sample>>,
}

#[derive(Default, Clone)]
pub struct Registry {
    links: Arc<Mutex<HashMap<String, Link>>>,
    registering: Arc<Mutex<()>>,
    changed: Arc<AtomicBool>,
}
pub(super) struct Seat {
    link: Link,
    changed: Arc<AtomicBool>,
}
impl Drop for Seat {
    fn drop(&mut self) {
        self.link.busy.store(false, Ordering::Release);
        self.changed.store(true, Ordering::Release);
    }
}
impl Seat {
    pub(super) fn calculate(
        &self,
        job: &Task,
        copies: tempfile::TempDir,
    ) -> Result<sandbox::Output> {
        ensure!(
            !self.link.revoked.load(Ordering::Acquire),
            "executor removed"
        );
        let (reply, rx) = mpsc::channel();
        self.link
            .send
            .try_send(Delivery {
                instrument: job.instrument.clone(),
                id: job.id,
                turn: job.turn,
                code: job.code.clone(),
                inputs: job.inputs.clone(),
                copies,
                cancel: job.cancelled.clone(),
                reply,
            })
            .map_err(|_| anyhow::anyhow!("executor not ready"))?;
        Ok(rx.recv()?)
    }
}
impl Registry {
    pub fn dirty(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }
    pub fn remove(&self, id: &str) {
        if let Some(link) = self.links.lock().unwrap().remove(id) {
            link.revoked.store(true, Ordering::Release);
            self.changed.store(true, Ordering::Release);
        }
    }
    pub fn state(&self, id: &str) -> (bool, bool) {
        let links = self.links.lock().unwrap();
        let Some(link) = links.get(id) else {
            return (false, false);
        };
        (
            !link.send.is_closed() && !link.revoked.load(Ordering::Acquire),
            link.busy.load(Ordering::Acquire),
        )
    }
    fn sample(&self, id: &str, stamp: &str) -> Sample {
        self.links
            .lock()
            .unwrap()
            .get(id)
            .filter(|l| {
                l.stamp == stamp && !l.send.is_closed() && !l.revoked.load(Ordering::Acquire)
            })
            .map(|l| l.capacity.lock().unwrap().clone())
            .unwrap_or_default()
    }
    pub fn refresh(&self) {
        self.changed.store(true, Ordering::Release);
    }
    pub fn targets(&self, db: &Connection) -> Result<Vec<Value>> {
        let mut q = db.prepare(
            "SELECT e.device,n.label,e.arch,e.version,d.revoked,
             EXISTS(SELECT 1 FROM automatic_workers w WHERE w.device=e.device),
             b.stamp,b.python,d.last_attach,unixepoch(),
             (SELECT c.turn FROM calculations c JOIN run_routes r ON r.run=c.id
                WHERE c.state='running' AND r.device=e.device AND r.stamp=b.stamp
              UNION ALL SELECT a.turn FROM lab_active a JOIN run_routes r ON r.run=-a.id
                WHERE r.device=e.device AND r.stamp=b.stamp LIMIT 1)
             FROM executors e JOIN enrolled n ON n.id=e.device JOIN devices d ON d.id=e.device
             LEFT JOIN executor_bindings b ON b.device=e.device ORDER BY n.label,e.device",
        )?;
        Ok(q.query_map([], |r| {
            let id: String = r.get(0)?;
            let disabled: bool = r.get(4)?;
            let stamp = r.get::<_, Option<String>>(6)?.unwrap_or_default();
            let sample = self.sample(&id, &stamp);
            let (online, busy) = self.state(&id);
            let online = online && !disabled;
            let selection = (!stamp.is_empty()).then(|| format!("{id}.{stamp}"));
            let seen=sample.last_seen(r.get(9)?, r.get(8)?);
            let seen_label = db.query_row("SELECT strftime('%Y-%m-%d %H:%M',?,'unixepoch','localtime')",[seen],|r|r.get::<_,Option<String>>(0))?;
            let prerequisite = if disabled {
                "在设备设置中恢复后，重新连接执行端"
            } else if stamp.is_empty() {
                "请更新并重新连接执行端，再选这台设备"
            } else if !online {
                "请在这台电脑启动执行端并连接主服务"
            } else if !sample.fresh() {
                "等待执行端重新报告隔离环境和可用资源"
            } else if !sample.ready() {
                "请释放内存或临时空间，等待执行端重新检查"
            } else if busy {
                "等待当前步骤完成"
            } else {
                ""
            };
            Ok(json!({
                "id":id,"name":r.get::<_,String>(1)?,"arch":r.get::<_,String>(2)?,
                "version":r.get::<_,String>(3)?,"online":online,"busy":online && busy,
                "automatic":r.get::<_,bool>(5)?,"capacity":sample.summary(),"disabled":disabled,
                "os":"Linux","python":r.get::<_,Option<String>>(7)?,
                "selection":selection,"available":online && sample.ready(),"sandbox":online && sample.fresh(),
                "last_seen":seen,"last_seen_label":seen_label,"slots":1,
                "active_turn":r.get::<_,Option<i64>>(10)?,"permit_seconds":permit::SECONDS,
                "scope":"Python 只读本次输入，限临时目录写入，不联网。工程工具逐次批准。",
                "prerequisite":prerequisite
            }))
        })?.collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn select(&self, db: &Connection, selection: &str, queued: bool) -> Result<Target> {
        let (id, stamp) = selection.split_once('.').context("reselect the executor")?;
        if id == "local" {
            ensure!(inventory::current(stamp), "主服务环境已更新，请重新选择");
            return Ok(Target::Host(stamp.to_string()));
        }
        let (online, busy) = self.state(id);
        ensure!(
            online && (queued || !busy) && self.sample(id, stamp).ready(),
            "executor unavailable"
        );
        Ok(db.query_row(
            "SELECT e.device,n.label,e.arch,b.stamp FROM executors e JOIN enrolled n ON n.id=e.device
            JOIN devices d ON d.id=e.device JOIN executor_bindings b ON b.device=d.id
            WHERE d.revoked=0 AND d.kind='executor' AND e.device=? AND b.stamp=?",
            [id, stamp],
            Target::read,
        )?)
    }
    fn reserve(&self, id: &str, stamp: &str) -> Option<Seat> {
        let link = self.links.lock().unwrap().get(id)?.clone();
        if link.stamp != stamp
            || !link.capacity.lock().unwrap().ready()
            || link.send.is_closed()
            || link.revoked.load(Ordering::Acquire)
            || link
                .busy
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return None;
        }
        self.changed.store(true, Ordering::Release);
        Some(Seat {
            link,
            changed: self.changed.clone(),
        })
    }

    pub async fn serve(
        &self,
        dir: &Path,
        id: String,
        mut tls: impl AsyncRead + AsyncWrite + Unpin,
    ) -> Result<()> {
        let hello = read(&mut tls).await?;
        ensure!(hello["role"] == "linux-python-v1", "unsupported executor");
        // The original role name lets an older hub answer "ready". A new
        // worker checks the protocol too and will then explain the upgrade.
        if hello["protocol"] != permit::PROTOCOL {
            send(&mut tls, json!({"event":"disabled","reason":"upgrade"})).await?;
            return Ok(());
        }
        ensure!(
            hello["device"].is_null() || hello["device"] == id,
            "identity changed"
        );
        let db = Connection::open_with_flags(
            dir.join("chat.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Delivery>(1);
        let revoked = Arc::new(AtomicBool::new(false));
        let capacity = Arc::new(Mutex::new(Sample::from(&hello["capacity"])));
        let stamp = {
            // Serialize competing hellos without blocking the service's
            // connection map on a SQLite writer. A second copy of a profile
            // must not change the version under a live link.
            let _registration = self.registering.lock().unwrap();
            ensure!(
                !self.links.lock().unwrap().contains_key(&id),
                "executor already running"
            );
            let stamp = register(&db, &id, &hello)?;
            if let Some(stamp) = &stamp {
                let mut links = self.links.lock().unwrap();
                ensure!(current(&db, &id, stamp)?, "revoked");
                links.insert(
                    id.clone(),
                    Link {
                        stamp: stamp.clone(),
                        capacity: capacity.clone(),
                        send: tx,
                        revoked: revoked.clone(),
                        busy: Arc::default(),
                    },
                );
            }
            stamp
        };
        let Some(stamp) = stamp else {
            send(&mut tls, json!({"event":"disabled"})).await?;
            return Ok(());
        };
        let identity = permit::identity(&id, &stamp, &hello);
        let tools = routing::tool_versions(&hello["capacity"]);
        self.changed.store(true, Ordering::Release);
        let session = async {
            send(&mut tls, json!({"event":"ready","identity":identity})).await?;
            while !revoked.load(Ordering::Acquire) {
                tokio::select! {
                    job=rx.recv()=>{
                        let Some(job)=job else {break};
                        tokio::select!{
                            result=dispatch(&db,&identity,&mut tls,&job,&capacity)=>{
                                let _=job.reply.send(result?);
                            }
                            _=stopped(&job.cancel)=>anyhow::bail!("cancelled")
                        }
                    }
                    _=tokio::time::sleep(Duration::from_secs(4))=>{
                        send(&mut tls,json!({"event":"ping"})).await?;
                        let msg=read(&mut tls).await?;
                        ensure!(msg["event"]=="pong","heartbeat");
                        ensure!(current(&db,&id,&stamp)?,"revoked");
                        let mut prev=capacity.lock().unwrap();
                        let next=Sample::from(&msg["capacity"]);
                        ensure!(!next.fresh() || routing::tool_versions(&msg["capacity"])==tools,"tool version changed");
                        if prev.state()!=next.state(){ self.refresh(); }
                        *prev=next;
                    }
                }
            }
            Ok::<(), anyhow::Error>(())
        };
        let result = tokio::select! {
            r=session=>r,
            _=stopped(&revoked)=>Ok(()),
        };
        let last_seen = capacity.lock().unwrap().last_seen(permit::now(), 0);
        let _ = db.execute(
            "UPDATE devices SET last_attach=max(last_attach,?) WHERE id=? AND revoked=0",
            params![last_seen, id],
        );
        let mut links = self.links.lock().unwrap();
        if links
            .get(&id)
            .is_some_and(|l| Arc::ptr_eq(&l.revoked, &revoked))
        {
            links.remove(&id);
        }
        self.changed.store(true, Ordering::Release);
        result
    }
}

async fn stopped(flag: &AtomicBool) {
    while !flag.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn current(db: &Connection, id: &str, stamp: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM executor_bindings b JOIN devices d ON d.id=b.device
            WHERE d.kind='executor' AND d.revoked=0 AND b.device=? AND b.stamp=?)",
        [id, stamp],
        |r| r.get(0),
    )?)
}

fn register(db: &Connection, id: &str, hello: &Value) -> Result<Option<String>> {
    let arch = hello["arch"]
        .as_str()
        .filter(|s| matches!(*s, "x86_64" | "aarch64"))
        .context("architecture")?;
    let label = hello["label"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .context("name")?;
    let version = hello["version"]
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
        })
        .context("version")?;
    let python = hello["python"]
        .as_str()
        .filter(|s| {
            s.starts_with("3.")
                && s.split('.').count() == 3
                && s.split('.').all(|part| part.parse::<u16>().is_ok())
        })
        .context("Python version")?;
    ensure!(
        hello["sandbox"] == true && Sample::from(&hello["capacity"]).fresh(),
        "missing probe"
    );
    let tools = routing::tool_versions(&hello["capacity"]);
    let tx = db.unchecked_transaction()?;
    if tx.execute(
        "INSERT INTO devices(id,kind,last_attach) VALUES(?,'executor',unixepoch())
        ON CONFLICT(id) DO UPDATE SET last_attach=unixepoch() WHERE revoked=0 AND kind='executor'",
        [id],
    )? != 1
    {
        return Ok(None);
    }
    tx.execute(
        "INSERT OR IGNORE INTO enrolled(id,label,platform) VALUES(?,?,'Linux')",
        params![id, label],
    )?;
    if tx.execute(
        "INSERT INTO executors VALUES(?,?,?) ON CONFLICT(device)
        DO UPDATE SET version=excluded.version WHERE arch=excluded.arch",
        params![id, arch, version],
    )? != 1
    {
        return Ok(None);
    }
    tx.execute(
        "DELETE FROM executor_bindings WHERE device=? AND (python!=? OR tools!=?)",
        params![id, python, tools],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO executor_bindings(device,stamp,python,tools)
        VALUES(?,lower(hex(randomblob(16))),?,?)",
        params![id, python, tools],
    )?;
    let stamp = tx.query_row(
        "SELECT stamp FROM executor_bindings WHERE device=?",
        [id],
        |r| r.get(0),
    )?;
    tx.commit()?;
    Ok(Some(stamp))
}

// Only a matching live, unrevoked registration may receive data. Persist the
// point of no automatic retry before granting permission to start the program.
async fn dispatch(
    db: &Connection,
    identity: &Value,
    s: &mut (impl AsyncRead + AsyncWrite + Unpin),
    job: &Delivery,
    capacity: &Mutex<Sample>,
) -> Result<sandbox::Output> {
    let id = identity["device"].as_str().context("device")?;
    let stamp = permit::token(&identity["stamp"])?;
    let serial = job
        .instrument
        .as_ref()
        .is_some_and(|v| v["tool"] == "serial");
    let authorized = || -> Result<bool> {
        Ok(!job.cancel.load(Ordering::Acquire)
            && crate::changes::allowed(db, job.turn, serial)?
            && db.query_row(
                "SELECT EXISTS(
                SELECT 1 FROM dispatchable d JOIN current_remote_routes r USING(run,device)
                JOIN executor_bindings b ON b.device=d.device
                WHERE d.run=?1 AND d.device=?2 AND b.stamp=?3 AND (
                  EXISTS(SELECT 1 FROM calculations WHERE id=?1 AND turn=?4)
                  OR EXISTS(SELECT 1 FROM lab_active WHERE id=-?1 AND turn=?4)))",
                params![job.id, id, stamp, job.turn],
                |r| r.get::<_, bool>(0),
            )?)
    };
    ensure!(
        authorized()? && capacity.lock().unwrap().fresh(),
        "inactive"
    );
    ensure!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM dispatched WHERE run=?)",
            [job.id],
            |r| r.get::<_, bool>(0)
        )?,
        "already dispatched"
    );
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let tag = crate::progress::trace(db, job.turn);
    let operation = match (job.id < 0, job.instrument.is_some()) {
        (_, true) => "engineering",
        (true, false) => "experiment",
        (false, false) => "python",
    };
    let mut offer = json!({"event":"offer","nonce":nonce,"trace":tag,
        "identity":identity,"turn":job.turn,"job":job.id,"operation":operation});
    if let Some(grant) = &job.instrument {
        ensure!(
            job.id < 0
                && job.inputs.is_empty()
                && grant["device"] == id
                && grant["stamp"] == stamp
                && grant["arch"] == identity["arch"],
            "invalid trial"
        );
        offer["instrument"] =
            json!({"tool":grant["tool"],"label":grant["label"],"ticket":grant["ticket"]});
    }
    permit::check_offer(&offer, identity)?;
    send(s, offer.clone()).await?;
    let ack = read(s).await?;
    ensure!(
        ack["accepted"] == nonce && ack["identity"] == *identity,
        "wrong acceptance"
    );
    if let Some(grant) = &job.instrument {
        ensure!(
            ack["instrument"] == grant["ticket"],
            "executor has not confirmed this adapter"
        );
    }
    ensure!(authorized()?, "approval changed during handoff");
    let program = send_blob(s, job.code.as_bytes(), job.code.len() as u64).await?;
    let mut contents = permit::Contents::new(program);
    for asset in &job.inputs {
        ensure!(authorized()?, "authorization changed");
        let input = File::open(job.copies.path().join(asset.to_string()))?;
        let size = input.metadata()?.len();
        send(s, json!({"input":asset})).await?;
        let digest = send_blob(s, input, size).await?;
        if let Some(previous) = db
            .query_row("SELECT digest FROM uploads WHERE asset=?", [asset], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            ensure!(permit::hex(&digest) == previous, "input version changed");
        }
        contents.input(*asset, digest);
    }
    let started = std::time::Instant::now();
    send(s, json!({"event":"end"})).await?;
    let prepared = read(s).await?;
    let release = permit::release(&offer, &prepared, &contents.finish())?;
    {
        // Pin the scope, destination and last applicable decision in the same
        // write transaction as the dispatch receipt. Never await under this lock.
        let tx =
            rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
        ensure!(authorized()? && permit::timely(started), "inactive");
        if serial {
            ensure!(
                tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM trials t JOIN experiments e
                ON e.id=t.experiment WHERE t.id=? AND unixepoch()-e.touched BETWEEN 0 AND 30)",
                    [-job.id],
                    |r| r.get::<_, bool>(0)
                )?,
                "serial approval expired"
            );
        }
        ensure!(
            tx.execute(
                "INSERT INTO dispatched SELECT run FROM dispatchable WHERE run=? AND device=?",
                params![job.id, id]
            )? == 1,
            "no longer authorized"
        );
        tx.commit()?;
    }
    ensure!(permit::timely(started) && authorized()?, "retired");
    send(s, release.clone()).await?;
    crate::diagnostics::tagged("dispatched", tag.as_deref(), Some(job.turn), None, None);
    loop {
        let state = read(s).await?;
        ensure!(
            state["nonce"] == nonce
                && state["permit"] == release["permit"]
                && state["device"] == id,
            "wrong receipt"
        );
        if state["event"] == "running" {
            ensure!(authorized()?, "revoked");
            if let Some(v) = state.get("capacity") {
                *capacity.lock().unwrap() = Sample::from(v);
            }
            send(s, json!({"event":"continue","permit":release["permit"]})).await?;
            continue;
        }
        ensure!(state["event"] == "output", "executor failed");
        let ok = state["ok"].as_bool().context("result")?;
        let mut stream = tempfile::tempfile()?;
        receive(s, &mut stream).await?;
        ensure!(authorized()?, "retired");
        if let Some(v) = state.get("capacity") {
            *capacity.lock().unwrap() = Sample::from(v);
        }
        return Ok(sandbox::Output { stream, ok });
    }
}

#[cfg(test)]
mod tests;
