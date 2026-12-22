use super::*;
use std::{
    path::Path,
    sync::mpsc::{Receiver, channel},
    thread,
};

pub struct Suggestion<'a> {
    pub room: i64,
    pub turn: i64,
    pub watch: Option<i64>,
    pub provider: &'a str,
    pub term: &'a str,
    pub reason: &'a str,
}

pub fn suggest(db: &Connection, s: Suggestion<'_>) -> Result<Value> {
    prepare(db, s, 0)
}
pub(super) fn prepare(db: &Connection, s: Suggestion<'_>, series: i64) -> Result<Value> {
    let project = origin(db, s.room, s.turn)?;
    let source = if s.watch.is_some() { "watch" } else { "chat" };
    let url = gateway::address(s.provider, s.term)?;
    let mut row=db.prepare_cached("SELECT id,state,response FROM public_checks WHERE turn=? AND origin=? AND provider=? AND term=? AND room=? AND project=? AND page=1 AND series=?")?;
    if let Some((id, state, result)) = row
        .query_row(
            params![s.turn, source, s.provider, s.term, s.room, project, series],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?
    {
        let records = if state == "done" {
            serde_json::from_str(result.as_deref().context("missing receipt")?)?
        } else {
            Value::Null
        };
        let mut receipt = json!({"id":id,"state":state,"sources":records});
        review::batch(&mut receipt, 0)?;
        return Ok(receipt);
    }
    ensure!(
        db.query_row(
            "SELECT count(*) FROM public_checks WHERE turn=? AND origin=?",
            params![s.turn, source],
            |r| r.get::<_, i64>(0)
        )? < 5,
        "limit"
    );
    db.execute("INSERT INTO public_checks(project,room,turn,origin,scope,provider,term,address,reason,token,series)
        VALUES(?,?,?,?,?,?,?,?,?,?,?)",params![project,s.room,s.turn,source,s.watch.unwrap_or(0),s.provider,
         s.term,url,s.reason,uuid::Uuid::new_v4().to_string(),series])?;
    Ok(
        json!({"id":db.last_insert_rowid(),"state":"pending","instruction":"No search was sent. Point to 路线与查证 for the exact request."}),
    )
}

// The reader registration permits a suggestion. It has no dispatch capability
// and cannot submit any model-supplied URL, scope or impersonated user vote.
pub fn from_watch(db: &Connection, key: &str, project: i64, v: &Value) -> Result<Value> {
    let tx = immediate(db)?;
    let rev = tx.query_row(
        "SELECT w.rev FROM quota_workers w JOIN follows f ON f.project=w.project
        WHERE w.key=? AND w.project=? AND w.asset=0 AND f.allowed=1 AND f.revision=w.rev",
        params![key, project],
        |r| r.get(0),
    )?;
    if v["list"] == true {
        let mut stmt=tx.prepare("SELECT q.turn,q.provider,q.term,q.state,q.page FROM public_checks q JOIN rooms r ON r.id=q.room
            JOIN turns t ON t.seq=q.turn AND t.room=r.id
            WHERE q.project=?1 AND q.origin='watch' AND r.project=?1 AND r.folder='inbox' AND t.state='complete'
            AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
            AND NOT EXISTS(SELECT 1 FROM change_steps WHERE turn=t.seq AND late)
            ORDER BY q.id DESC LIMIT 12")?;
        let items = stmt
            .query_map([project], |r| {
                Ok(
                    json!({"source":r.get::<_,i64>(0)?,"provider":r.get::<_,String>(1)?,
            "query":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?,"page":r.get::<_,i64>(4)?}),
                )
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        return Ok(json!({"providers":gateway::providers(),"checks":items}));
    }
    let quote = text(v, "quote", 320)?;
    let (turn, node) = if let Some(id) = v["node"].as_i64() {
        let entry =
            crate::history_graph::exploration::evidence(&tx, project, id)?.context("scope")?;
        ensure!(
            entry["corrected"] == false
                && entry["project"] == project
                && entry["text"].as_str().is_some_and(|s| s.contains(quote)),
            "stale evidence"
        );
        (entry["turn"].as_i64().context("turn")?, true)
    } else {
        (v["source"].as_i64().context("source")?, false)
    };
    let room = tx.query_row(
        "SELECT t.room FROM turns t JOIN rooms r ON r.id=t.room WHERE t.seq=?
        AND t.state='complete' AND r.project=? AND (instr(t.prompt,?)>0 OR ?)
        AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
        AND NOT EXISTS(SELECT 1 FROM local_context l WHERE l.room=t.room)
        AND NOT EXISTS(SELECT 1 FROM change_steps WHERE turn=t.seq AND late)",
        params![turn, project, quote, node],
        |r| r.get(0),
    )?;
    let record = suggest(
        &tx,
        Suggestion {
            room,
            turn,
            watch: Some(rev),
            provider: text(v, "provider", 12)?,
            term: text(v, "query", 120)?,
            reason: text(v, "reason", 400)?,
        },
    )?;
    tx.commit()?;
    Ok(record)
}

pub struct Job {
    id: i64,
    room: i64,
    project: i64,
    turn: i64,
    watch: bool,
    device: String,
    provider: String,
    address: String,
    page: i64,
}

impl Job {
    fn allowed(&self, db: &Connection) -> Result<bool> {
        Ok(device_ok(db,&self.device)? && origin(db,self.room,self.turn).ok()==Some(self.project)
           && !db.query_row("SELECT EXISTS(SELECT 1 FROM change_steps WHERE turn=? AND late)",
                 [self.turn], |r|r.get::<_,bool>(0))?
           && (!self.watch || db.query_row("SELECT EXISTS(SELECT 1 FROM follows f JOIN public_checks p ON p.project=f.project
                 WHERE p.id=? AND f.allowed AND f.revision=p.scope)",[self.id],|r|r.get::<_,bool>(0))?)
           && supply::lookup_active(db,self.id)?
           && crate::changes::check_lookup(db,self.turn,self.id)?)
    }
}

pub fn authorize(db: &Connection, room: i64, project: i64, device: &str, v: &Value) -> Result<Job> {
    let tx = immediate(db)?;
    let id = v["id"].as_i64().context("id")?;
    let (owner, turn, watch, provider, term, address, page) = tx.query_row(
        "SELECT room,turn,origin='watch',provider,term,address,page
        FROM public_checks WHERE id=?1 AND project=?2 AND (room=?3 OR (?3=0 AND origin='watch'))
        AND token=?4 AND state='pending'",
        params![id, project, room, text(v, "token", 64)?],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get(6)?,
            ))
        },
    )?;
    ensure!(
        v["action"] == "allow"
            && v["address"] == address
            && address == gateway::page_address(&provider, &term, page)?,
        "request changed"
    );
    let job = Job {
        id,
        room: owner,
        project,
        turn,
        watch,
        device: device.into(),
        provider,
        address,
        page,
    };
    // An unrelated new message also advances the subscription revision.
    // A fresh, explicit approval may bind the identical pending request to
    // today's active subscription. Revocation already withdrew its token.
    if job.watch {
        ensure!(tx.execute("UPDATE public_checks SET scope=f.revision FROM follows f
             WHERE public_checks.id=? AND public_checks.state='pending' AND f.project=public_checks.project
             AND f.allowed=1",[id])?==1,"subscription changed");
    }
    let allowed = job.allowed(&tx)?;
    if allowed {
        tx.execute(
            "UPDATE public_checks SET state='approved',device=?,decided=unixepoch() WHERE id=?",
            params![device, id],
        )?;
    }
    tx.commit()?;
    ensure!(allowed, "approval invalid");
    Ok(job)
}

pub fn run(db: &Connection, job: Job, fetch: impl FnOnce(&str) -> Result<Value>) -> Result<()> {
    let tx = immediate(db)?;
    let ready = job.allowed(&tx)?
        && tx.execute(
            "UPDATE public_checks SET state='sent',sent=unixepoch()
       WHERE id=? AND state='approved' AND device=? AND address=?",
            params![job.id, job.device, job.address],
        )? == 1;
    if !ready {
        tx.execute(
            "UPDATE public_checks SET state='withdrawn' WHERE id=? AND state='approved'",
            [job.id],
        )?;
        return Ok(tx.commit()?);
    }
    tx.commit()?;
    // No DB handle, model key, reason, conversation or owner reaches the HTTP adapter.
    let result = fetch(&job.address).and_then(|data| {
        let more = gateway::has_more(&job.provider, job.page, &data);
        gateway::sources(&job.provider, &data).map(|sources| (sources, more))
    });
    let tx = immediate(db)?;
    let state = if !job.allowed(&tx)? {
        "late"
    } else if result.is_ok() {
        "done"
    } else {
        "failed"
    };
    let more = state == "done" && result.as_ref().is_ok_and(|(_, more)| *more);
    let body = result.ok().map(|(v, _)| json!(v).to_string());
    let changed=tx.execute("UPDATE public_checks SET state=?,receipt=unixepoch(),response=?,more=? WHERE id=? AND state='sent'",
         params![state,body,more,job.id])?;
    if changed > 0 && state == "done" && job.watch {
        // A new fact can wake a prior review once. It cannot change the quota
        // policy, resurrect a previously delivered item or itself re-send a request.
        tx.execute(
            "UPDATE follows SET revision=revision+1 WHERE project=? AND allowed=1",
            [job.project],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[derive(Default)]
pub struct Worker(Vec<(i64, i64, Receiver<bool>)>);
impl Worker {
    pub fn start(
        &mut self,
        db: &Connection,
        room: i64,
        project: i64,
        device: &str,
        v: &Value,
    ) -> Result<()> {
        ensure!(self.0.len() < 3, "busy");
        let path = Path::new(db.path().context("no database")?).to_owned();
        let job = authorize(db, room, project, device, v)?;
        let (id, owner) = (job.id, job.room);
        let (send, rx) = channel();
        self.0.push((id, owner, rx));
        thread::Builder::new().spawn(move || {
            let operation = || -> Result<()> {
                let db =
                    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                db.busy_timeout(std::time::Duration::from_secs(4))?;
                run(&db, job, gateway::fetch)
            };
            let _ = send.send(operation().is_ok());
        })?;
        Ok(())
    }

    pub fn busy(&self) -> bool {
        !self.0.is_empty()
    }

    pub fn poll(&mut self, db: &Connection) -> Result<Vec<i64>> {
        let mut completed = Vec::new();
        for i in (0..self.0.len()).rev() {
            let ok = match self.0[i].2.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => continue,
                Err(_) => false,
            };
            let (id, room, _) = self.0.swap_remove(i);
            if !ok {
                db.execute("UPDATE public_checks SET state=CASE WHEN state='sent' THEN 'unknown' ELSE 'withdrawn' END WHERE id=? AND state IN ('sent','approved')",[id])?;
            }
            completed.push(room);
        }
        Ok(completed)
    }
}
