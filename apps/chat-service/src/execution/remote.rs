//! Pairing a computer for calculation is distinct from pairing a chat client.
//! Device grants follow a message through queueing, execution and review.
pub(crate) mod routing;
use routing::Sample;
mod executor;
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
    },
    // Persist the generation of each grant. A revoked or newly added worker
    // cannot inherit an old queued message, even if the label is identical.
    Auto(Vec<String>),
}
impl Target {
    pub fn queue(&self, db: &Connection, message: i64) -> Result<()> {
        match self {
            Self::Pinned {
                device,
                label,
                arch,
            } => db.execute(
                "INSERT INTO queued_targets VALUES(?,?,?,?)",
                params![message, device, label, arch],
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
            } => db.execute(
                "INSERT INTO turn_targets VALUES(?,?,?,?)",
                params![turn, device, label, arch],
            )?,
            Self::Auto(t) => db.execute(
                "INSERT INTO automatic_turn VALUES(?,?)",
                params![turn, serde_json::to_string(t)?],
            )?,
        };
        Ok(())
    }
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self::Pinned {
            device: row.get(0)?,
            label: row.get(1)?,
            arch: row.get(2)?,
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
            "SELECT device,label,arch FROM queued_targets WHERE message=?",
            "SELECT tickets FROM automatic_queue WHERE message=?",
        )
    }
    pub fn for_turn(db: &Connection, id: i64) -> Result<Option<Self>> {
        Self::lookup(
            db,
            id,
            "SELECT device,label,arch FROM turn_targets WHERE turn=?",
            "SELECT tickets FROM automatic_turn WHERE turn=?",
        )
    }
    pub fn caption(&self) -> String {
        match self {
            Self::Pinned { label, arch, .. } => format!("{label} · Linux {arch}"),
            Self::Auto(_) => "自动选择".to_string(),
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
    send: tokio::sync::mpsc::Sender<Delivery>,
    revoked: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    capacity: Arc<Mutex<Sample>>,
}

#[derive(Default, Clone)]
pub struct Registry {
    links: Arc<Mutex<HashMap<String, Link>>>,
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
    fn sample(&self, id: &str) -> Sample {
        self.links
            .lock()
            .unwrap()
            .get(id)
            .map(|l| l.capacity.lock().unwrap().clone())
            .unwrap_or_default()
    }
    pub fn refresh(&self) {
        self.changed.store(true, Ordering::Release);
    }
    pub fn targets(&self, db: &Connection) -> Result<Vec<Value>> {
        let mut q=db.prepare("SELECT e.device,n.label,e.arch,e.version,d.revoked,EXISTS(SELECT 1 FROM automatic_workers w WHERE w.device=e.device) FROM executors e
            JOIN enrolled n ON n.id=e.device JOIN devices d ON d.id=e.device ORDER BY n.label,e.device")?;
        Ok(q.query_map([],|r|{
            let id:String=r.get(0)?;
            let (online,busy)=self.state(&id);
            Ok(json!({"id":id,"name":r.get::<_,String>(1)?,"arch":r.get::<_,String>(2)?,
                "version":r.get::<_,String>(3)?,"online":online,"busy":busy,"automatic":r.get::<_,bool>(5)?,"capacity":self.sample(&id).summary(),"disabled":r.get::<_,bool>(4)?}))
        })?.collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn select(&self, db: &Connection, id: &str, queued: bool) -> Result<Target> {
        let (online, busy) = self.state(id);
        ensure!(online && (queued || !busy), "executor unavailable");
        Ok(db.query_row(
            "SELECT e.device,n.label,e.arch FROM executors e JOIN enrolled n ON n.id=e.device
            JOIN devices d ON d.id=e.device WHERE d.revoked=0 AND e.device=?",
            [id],
            Target::read,
        )?)
    }
    pub(super) fn reserve(&self, id: &str) -> Option<Seat> {
        let link = self.links.lock().unwrap().get(id)?.clone();
        if link.send.is_closed()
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
        let db = Connection::open_with_flags(
            dir.join("chat.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        if !register(&db, &id, label, arch, version)? {
            send(&mut tls, json!({"event":"disabled"})).await?;
            return Ok(());
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Delivery>(1);
        let revoked = Arc::new(AtomicBool::new(false));
        let capacity = Arc::new(Mutex::new(Sample::from(&hello["capacity"])));
        let link = Link {
            capacity: capacity.clone(),
            send: tx,
            revoked: revoked.clone(),
            busy: Arc::default(),
        };
        {
            let mut links = self.links.lock().unwrap();
            ensure!(!links.contains_key(&id), "executor already running");
            // The owner may have revoked the registration before we took
            // the link lock. A later revocation will remove this link.
            ensure!(
                db.query_row("SELECT revoked=0 FROM devices WHERE id=?", [&id], |r| r
                    .get::<_, bool>(0))?,
                "revoked"
            );
            links.insert(id.clone(), link);
        }
        self.changed.store(true, Ordering::Release);
        let session = async {
            send(&mut tls, json!({"event":"ready"})).await?;
            while !revoked.load(Ordering::Acquire) {
                tokio::select! {
                    job=rx.recv()=>{
                        let Some(job)=job else {break};
                        tokio::select!{
                            result=dispatch(&db,&id,&mut tls,&job,&capacity)=>{
                                let _=job.reply.send(result?);
                            }
                            _=stopped(&job.cancel)=>anyhow::bail!("cancelled")
                        }
                    }
                    _=tokio::time::sleep(Duration::from_secs(4))=>{
                        send(&mut tls,json!({"event":"ping"})).await?;
                        let msg=read(&mut tls).await?;
                        ensure!(msg["event"]=="pong","heartbeat");
                        let mut prev=capacity.lock().unwrap();
                        let next=Sample::from(&msg["capacity"]);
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

fn register(db: &Connection, id: &str, label: &str, arch: &str, version: &str) -> Result<bool> {
    let tx = db.unchecked_transaction()?;
    if tx.execute(
        "INSERT INTO devices(id,kind,last_attach) VALUES(?,'executor',unixepoch())
        ON CONFLICT(id) DO UPDATE SET last_attach=unixepoch() WHERE revoked=0 AND kind='executor'",
        [id],
    )? != 1
    {
        return Ok(false);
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
        return Ok(false);
    }
    tx.commit()?;
    Ok(true)
}

// Only a matching live, unrevoked registration may receive data. Persist the
// point of no automatic retry before granting permission to start the program.
async fn dispatch(
    db: &Connection,
    id: &str,
    s: &mut (impl AsyncRead + AsyncWrite + Unpin),
    job: &Delivery,
    capacity: &Mutex<Sample>,
) -> Result<sandbox::Output> {
    let authorized = || -> Result<bool> {
        Ok(!job.cancel.load(Ordering::Acquire)
            && crate::changes::allowed(
                db,
                job.turn,
                job.instrument
                    .as_ref()
                    .is_some_and(|v| v["tool"] == "serial"),
            )?
            && db.query_row(
                "SELECT EXISTS(
            SELECT 1 FROM dispatchable WHERE run=? AND device=?)",
                params![job.id, id],
                |r| r.get::<_, bool>(0),
            )?)
    };
    ensure!(authorized()?, "inactive");
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let tag = crate::progress::trace(db, job.turn);
    let mut offer = json!({"event":"offer","nonce":nonce,"trace":tag});
    if let Some(grant) = &job.instrument {
        ensure!(job.id < 0 && job.inputs.is_empty(), "invalid trial");
        offer["instrument"] =
            json!({"tool":grant["tool"],"label":grant["label"],"ticket":grant["ticket"]});
    }
    send(s, offer).await?;
    let ack = read(s).await?;
    ensure!(ack["accepted"] == nonce, "wrong acceptance");
    if let Some(grant) = &job.instrument {
        ensure!(
            ack["instrument"] == grant["ticket"],
            "executor has not confirmed this adapter"
        );
    }
    ensure!(authorized()?, "approval changed during handoff");
    send_blob(s, job.code.as_bytes(), job.code.len() as u64).await?;
    for asset in &job.inputs {
        ensure!(authorized()?, "authorization changed");
        let input = File::open(job.copies.path().join(asset.to_string()))?;
        let size = input.metadata()?.len();
        send(s, json!({"input":asset})).await?;
        send_blob(s, input, size).await?;
    }
    send(s, json!({"event":"end"})).await?;
    ensure!(read(s).await?["prepared"] == nonce, "missing input");
    {
        // Pin the scope, destination and last applicable decision in the same
        // write transaction as the dispatch receipt. Never await under this lock.
        let tx =
            rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
        ensure!(authorized()?, "inactive");
        ensure!(
            tx.execute(
                "INSERT INTO dispatched SELECT run FROM dispatchable WHERE run=? AND device=?",
                params![job.id, id]
            )? == 1,
            "no longer authorized"
        );
        tx.commit()?;
    }
    send(s, json!({"run":nonce})).await?;
    crate::diagnostics::tagged("dispatched", tag.as_deref(), Some(job.turn), None, None);
    loop {
        let state = read(s).await?;
        ensure!(state["nonce"] == nonce, "wrong receipt");
        if state["event"] == "running" {
            ensure!(authorized()?, "revoked");
            send(s, json!({"event":"continue"})).await?;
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
