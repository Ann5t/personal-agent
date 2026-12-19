//! Pairing a computer for calculation is distinct from pairing a chat client.
//! One explicit target follows a message through queueing, execution and review.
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
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Target {
    pub device: String,
    pub label: String,
    pub arch: String,
}
impl Target {
    pub fn queue(&self, db: &Connection, message: i64) -> Result<()> {
        db.execute(
            "INSERT INTO queued_targets VALUES(?,?,?,?)",
            params![message, self.device, self.label, self.arch],
        )?;
        Ok(())
    }
    pub fn attach(&self, db: &Connection, turn: i64) -> Result<()> {
        db.execute(
            "INSERT INTO turn_targets VALUES(?,?,?,?)",
            params![turn, self.device, self.label, self.arch],
        )?;
        Ok(())
    }
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            device: row.get(0)?,
            label: row.get(1)?,
            arch: row.get(2)?,
        })
    }
    pub fn queued(db: &Connection, id: i64) -> Result<Option<Self>> {
        Ok(db
            .query_row(
                "SELECT device,label,arch FROM queued_targets WHERE message=?",
                [id],
                Self::read,
            )
            .optional()?)
    }
    pub fn for_turn(db: &Connection, id: i64) -> Result<Option<Self>> {
        Ok(db
            .query_row(
                "SELECT device,label,arch FROM turn_targets WHERE turn=?",
                [id],
                Self::read,
            )
            .optional()?)
    }
    pub fn caption(&self) -> String {
        format!("{} · Linux {}", self.label, self.arch)
    }
}

struct Delivery {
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
    pub fn targets(&self, db: &Connection) -> Result<Vec<Value>> {
        let mut q=db.prepare("SELECT e.device,n.label,e.arch,e.version,d.revoked FROM executors e
            JOIN enrolled n ON n.id=e.device JOIN devices d ON d.id=e.device ORDER BY n.label,e.device")?;
        Ok(q.query_map([],|r|{
            let id:String=r.get(0)?;
            let (online,busy)=self.state(&id);
            Ok(json!({"id":id,"name":r.get::<_,String>(1)?,"arch":r.get::<_,String>(2)?,
                "version":r.get::<_,String>(3)?,"online":online,"busy":busy,"disabled":r.get::<_,bool>(4)?}))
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
        let link = Link {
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
                            result=dispatch(&db,&id,&mut tls,&job)=>{
                                let _=job.reply.send(result?);
                            }
                            _=stopped(&job.cancel)=>anyhow::bail!("cancelled")
                        }
                    }
                    _=tokio::time::sleep(Duration::from_secs(4))=>{
                        send(&mut tls,json!({"event":"ping"})).await?;
                        ensure!(read(&mut tls).await?["event"]=="pong","heartbeat");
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
) -> Result<sandbox::Output> {
    let authorized = || -> Result<bool> {
        Ok(!job.cancel.load(Ordering::Acquire) && db.query_row("SELECT EXISTS(
            SELECT 1 FROM calculations c JOIN turns t ON t.seq=c.turn JOIN turn_targets tt ON tt.turn=t.seq
            JOIN devices d ON d.id=tt.device JOIN executors e ON e.device=d.id
            WHERE c.id=? AND tt.device=? AND e.arch=tt.arch AND d.revoked=0
            AND t.state='running' AND c.state='running')",params![job.id,id],|r|r.get::<_,bool>(0))?)
    };
    ensure!(authorized()?, "inactive");
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let tag = crate::progress::trace(db, job.turn);
    send(s, json!({"event":"offer","nonce":nonce,"trace":tag})).await?;
    ensure!(read(s).await?["accepted"] == nonce, "wrong acceptance");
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
    ensure!(authorized()?, "inactive");
    ensure!(db.execute("INSERT INTO dispatched SELECT c.id FROM calculations c JOIN turn_targets t ON t.turn=c.turn
        JOIN devices d ON t.device=d.id WHERE c.id=? AND c.state='running' AND d.revoked=0 AND t.device=?",
        params![job.id,id])?==1,"no longer authorized");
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
        return Ok(sandbox::Output { stream, ok });
    }
}

#[cfg(test)]
mod tests;
