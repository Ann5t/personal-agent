//! Local mode inherits model pipes. SSH mode inherits client pipes.
mod admission;
mod archive;
mod attention;
mod budget;
mod changes;
#[path = "../../diagnostics.rs"]
mod diagnostics;
mod discovery;
mod documents;
mod download;
#[cfg(test)]
mod download_tests;
mod execution;
mod find;
mod history_graph;
mod ingest;
mod isolation;
mod lifecycle;
mod margin;
mod materials;
#[path = "../../measurement.rs"]
mod measurement;
mod media;
mod memory;
mod methods;
mod mineru;
#[path = "../../pairing.rs"]
mod pairing;
mod peers;
mod personal;
mod print;
mod progress;
mod projects;
mod push;
mod queue;
mod reader;
mod reading;
mod recall;
mod routes;
mod setup;
mod store;
mod terminal_invite;
mod versions;
mod work;
mod workbook;
mod workroom;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};
use store::Store;

const REPLY_MATH: &str = r"Unless the user requests another format, in explanatory prose use inline LaTeX for all mathematical notation, even a single variable such as $P$, $y_2=y_1$, and physical quantities such as $80\,\mathrm{mm}$. Use upright unit symbols, including parenthetical abbreviations and compound units. Write products of units with \cdot and keep scientific notation together. Keep signs with numbers. For spelled-out units, typeset just the value, e.g. $-3$ 米. Leave function names in prose alone, but use operators like $\sin\theta$ in expressions. Keep equation numbers, dates and section labels in prose. Keep ordinary English, names, code, literal quotations, URLs and citation labels unchanged. Use $$ delimiters on separate lines for display equations.";
const MODEL: &str = "gpt-6.3-astra";
mod direct;
mod transport;
use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, VecDeque};

enum Event {
    Model(Value),
    ModelClosed,
    Join(usize, SyncSender<String>),
    Writable(usize, download::Window),
    Ui(usize, Value),
    Leave(usize),
}
fn send(w: &mut dyn Write, v: Value) -> Result<()> {
    writeln!(w, "{v}")?;
    w.flush()?;
    Ok(())
}
struct Generation {
    personal: personal::Episode,
    started: Instant,
    writing: bool,
    room: i64,
    turn: String,
    seq: i64,
    body: String,
    saved: Option<Instant>,
    stop: Option<u64>,
}
#[derive(Default)]
struct View {
    out: Option<SyncSender<String>>,
    device: String,
    active: i64,
    project: i64,
    upload: Option<(i64, i64)>,
    download: Option<download::Transfer>,
    window: Option<download::Window>,
    depth: i64,
    search: find::Search,
    comparison: Option<std::thread::JoinHandle<()>>,
    paired: bool,
    presence: attention::Presence,
    watch: bool,
    jump: Option<(i64, i64)>,
    result: Option<(i64, i64)>,
    result_page: Option<(i64, i64)>,
    result_notice: Option<(i64, i64)>,
    through: Option<i64>,
}
fn capabilities() -> Value {
    json!({"finding_results":1,"result_pages":1,"work":1,"budget":1,"history_graph":1,"changes":1,"routes":1})
}
struct Session {
    budget: budget::Monitor,
    next_idle_check: Instant,
    review_after: i64,
    listener: Option<std::net::SocketAddr>,
    endpoints: Vec<String>,
    unavailable: Vec<std::net::SocketAddr>,
    push: Option<push::Channel>,
    runs: execution::Pool,
    lab: execution::lab::Runner,
    workroom: workroom::Rooms,
    margins: margin::Jobs,
    archive_job: Option<archive::Job>,
    routes: routes::Worker,
    archive_readers: HashMap<usize, archive::Reader>,
    conversion: Option<mpsc::Sender<()>>,
    jobs: HashMap<String, Generation>,
    rx: Receiver<Event>,
    model: Box<dyn Write>,
    db: Store,
    seq: u64,
    views: HashMap<usize, View>,
    downloads: VecDeque<usize>,
    current: usize,
    deferred: VecDeque<Event>,
    // The last acknowledged model turn can differ from the newest local receipt.
    live: HashMap<i64, (String, i64)>,
    updated: Vec<i64>,
    advance: Vec<i64>,
    // Only a turn explicitly entrusted with queued instructions may drain them.
    // A restart drops all permits, never the instructions.
    chain: std::collections::HashSet<i64>,
    pending: HashMap<u64, admission::Pending>,
    online: bool,
    model_closed: bool,
    isolation_failed: bool,
}
impl View {
    // Disconnect lagging readers without invalidating a view during an RPC.
    // Leave releases the writer. Persisted blocks remain resumable.
    fn deliver(&mut self, line: String) {
        if let Some(out) = &self.out
            && out.try_send(line).is_err()
        {
            self.out = None;
        }
    }
}

impl Session {
    fn new(db: Store, rx: Receiver<Event>) -> Self {
        Self {
            budget: budget::Monitor::default(),
            next_idle_check: Instant::now(),
            review_after: 0,
            listener: None,
            endpoints: Vec::new(),
            unavailable: Vec::new(),
            push: None,
            runs: execution::Pool::default(),
            lab: execution::lab::Runner::default(),
            workroom: workroom::Rooms::default(),
            margins: margin::Jobs::default(),
            archive_job: None,
            routes: routes::Worker::default(),
            archive_readers: HashMap::new(),
            db,
            conversion: None,
            rx,
            model: Box::new(io::sink()),
            jobs: HashMap::new(),
            seq: 0,
            views: HashMap::new(),
            downloads: VecDeque::new(),
            current: 0,
            deferred: VecDeque::new(),
            live: HashMap::new(),
            updated: vec![],
            advance: vec![],
            chain: Default::default(),
            pending: HashMap::new(),
            online: false,
            model_closed: false,
            isolation_failed: false,
        }
    }
    fn select(&mut self, id: usize) {
        let v = &self.views[&id];
        self.current = id;
        self.db.active = v.active;
        self.db.project = v.project;
        self.db.device.clone_from(&v.device);
    }
    fn save(&mut self) {
        let v = self.views.get_mut(&self.current).unwrap();
        v.active = self.db.active;
        v.project = self.db.project;
    }
    fn emit(&mut self, id: usize, v: Value) {
        if let Some(peer) = self.views.get_mut(&id) {
            if v["event"] == "attention" && v["kind"] == "result" {
                peer.result_notice = v["target"].as_i64().zip(v["sequence"].as_i64());
            }
            peer.deliver(v.to_string());
        }
    }
    fn notify(&mut self, v: Value) -> Result<()> {
        self.emit(self.current, v);
        Ok(())
    }
    fn stream(&mut self, room: i64, v: Value) {
        let line = v.to_string();
        for peer in self
            .views
            .values_mut()
            .filter(|p| p.active == room && p.through.unwrap_or_default() == 0)
        {
            peer.deliver(line.clone());
        }
    }
    fn stage(&mut self, seq: i64, kind: &'static str, plan: Option<(i64, i64)>) -> Result<()> {
        let Some(g) = self.jobs.values_mut().find(|g| g.seq == seq) else {
            return Ok(());
        };
        if kind == "reply" && g.writing {
            return Ok(());
        }
        g.writing = kind == "reply";
        let room = g.room;
        progress::record(&self.db.db, seq, g.started, kind, plan)?;
        let executor = if kind == "compute" {
            execution::remote::routing::latest(&self.db.db, seq)?
        } else {
            None
        };
        let (done, total) = plan.unzip();
        let line=json!({"event":"work","kind":kind,"room":room,"seq":seq,"executor":executor,"done":done,"total":total}).to_string();
        // A reader in older history can inspect the active task without
        // receiving its deltas in the wrong transcript window.
        for peer in self.views.values_mut().filter(|p| p.active == room) {
            peer.deliver(line.clone());
        }
        Ok(())
    }
    fn refresh(&mut self, changed: i64) -> Result<()> {
        let ids = self.views.keys().copied().collect::<Vec<_>>();
        for id in ids {
            if self.views[&id].device.is_empty() {
                continue;
            }
            self.select(id);
            let retired = changed <= 0
                && self.db.active > 0
                && self.db.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM source_news WHERE room=? AND retired=1)",
                    [self.db.active],
                    |r| r.get::<_, bool>(0),
                )?;
            if retired {
                self.history(false)?;
            } else if changed > 0 && self.db.active == changed {
                let project = self
                    .db
                    .db
                    .query_row("SELECT project FROM rooms WHERE id=?", [changed], |r| {
                        r.get::<_, i64>(0)
                    })
                    .optional()?;
                if let Some(project) = project {
                    self.db.project = project;
                } else {
                    self.db.active = 0;
                    let view = self.views.get_mut(&id).unwrap();
                    view.through = None;
                    view.depth = 30;
                }
                self.save();
                self.history(false)?;
            } else {
                self.index()?;
                self.notify(self.db.library()?)?;
            }
        }
        Ok(())
    }
    fn memory_changed(&mut self, room: i64, turn: i64) -> Result<()> {
        self.notify_memory_change(room, personal::dependents(&self.db.db, room, turn)?);
        Ok(())
    }
    fn notify_memory_change(&mut self, room: i64, rooms: Vec<i64>) {
        for affected in rooms {
            let mut open = false;
            for view in self
                .views
                .values_mut()
                .filter(|v| !v.device.is_empty() && v.active == affected)
            {
                view.deliver(json!({"event":"personal_changed","room":affected}).to_string());
                open = true;
            }
            if open && affected != room && !self.updated.contains(&affected) {
                self.updated.push(affected);
            }
        }
    }
    fn index(&mut self) -> Result<()> {
        let mut rooms = self.db.index()?;
        let seen = self
            .db
            .db
            .prepare_cached("SELECT room,max(seq) FROM seen GROUP BY room")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<HashMap<_, _>>>()?;
        let mut totals = discovery::results::totals(&self.db.db)?;
        let mut tasks = work::statuses(&self.db.db, None)?;
        let page = self.views[&self.current].result_page;
        for r in &mut rooms {
            let id = r["id"].as_i64().unwrap();
            let mut fresh = false;
            if r["assistant"] == true {
                fresh = totals
                    .remove(&id)
                    .unwrap_or_default()
                    .attach(&self.db.db, r, page)?;
                r["work"] = tasks.remove(&id).unwrap_or_default();
            } else if id == self.db.active {
                r["work"] = work::inspection(&self.db.db, id)?;
            }
            r["running"] = json!(self.jobs.values().any(|g| g.room == id));
            let last = seen.get(&id).copied();
            r["answer_unread"] = json!(
                r["running"] != true
                    && last.unwrap_or(0) < r["seq"].as_i64().unwrap_or_default()
                    && (r["assistant"] != true || r["continued"] == true || r["opened"] != true)
            );
            r["new"] = json!(r["answer_unread"] == true || fresh);
        }
        // Reading the original finding and reading each follow-up are
        // separate actions. Use the same visible results as the feed.
        let news = self
            .db
            .db
            .prepare_cached(
                "SELECT d.room,r.title FROM readable_findings f JOIN discoveries d ON d.room=f.room
             JOIN rooms r ON r.id=d.room LEFT JOIN news_state n ON n.room=d.room
             LEFT JOIN result_totals t ON t.room=d.room
             WHERE n.opened IS NULL OR t.unread>0
             ORDER BY CASE WHEN t.unread>0 THEN t.latest ELSE d.initial END DESC LIMIT 1",
            )?
            .query_row([], |r| {
                Ok(json!({"id":r.get::<_,i64>(0)?,"title":r.get::<_,String>(1)?}))
            })
            .optional()?;
        let retries = discovery::retry::details(&self.db.db)?;
        let errors: Vec<_> = retries.iter().map(|v| &v["project"]).collect();
        let follows = self
            .db
            .db
            .prepare("SELECT project FROM follows WHERE allowed=1 ORDER BY project")?
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let projects = self.db.projects()?;
        let passive = if self
            .views
            .get(&self.current)
            .is_some_and(|v| v.paired && !v.presence.mobile && v.presence.background)
        {
            self.passive()?
        } else {
            None
        };
        let executors = self.runs.workers.targets(&self.db.db)?;
        let allowance = budget::details(&self.db.db)?;
        let view = self.views.get_mut(&self.current).unwrap();
        if let Some(p) = &passive
            && p["kind"] == "result"
        {
            view.result_notice = p["target"].as_i64().zip(p["sequence"].as_i64());
        }
        let open_result = discovery::results::state(&self.db.db, view.result)?;
        if open_result["available"] == false {
            view.result = None;
        }
        let result_notice = discovery::results::state(&self.db.db, view.result_notice)?;
        if result_notice["unread"] == false {
            view.result_notice = None;
        }
        let changed_graph = history_graph::invalidations(&self.db.db)?;
        let routes = routes::summary(&self.db.db, self.db.active, self.db.project)?;
        let change_status = changes::status(&self.db.db, self.db.active)?;
        let (host, local_tools) = execution::remote::inventory::host_with_labels(&self.db.db)?;
        self.notify(json!({
            "event":"index","open_result":open_result,"result_notice":result_notice,"history_changes":changed_graph,"routes":routes,"change_status":change_status,
            "capabilities":capabilities(),"budget":allowance,"executors":executors,"host":host,
            "local_compute":execution::available(),"local_tools":local_tools,"passive":passive,
            "projects":projects,"follows":follows,"recall_scope":history_graph::exploration::setting(&self.db.db)?,"background_errors":errors,"background_retries":retries,
            "can_follow":std::env::var_os("PA_DISCOVERY_WORKER").is_some(),"news":news,
            "rooms":rooms,"active":self.db.active,"project":self.db.project
        }))
    }

    fn executor_message(&self) -> Result<Value> {
        let executors = self.runs.workers.targets(&self.db.db)?;
        let (host, local_tools) = execution::remote::inventory::host_with_labels(&self.db.db)?;
        Ok(
            json!({"event":"executors","executors":executors,"host":host,
                  "local_compute":execution::available(),"local_tools":local_tools}),
        )
    }
    fn history(&mut self, ready: bool) -> Result<()> {
        self.history_for(ready, None, None)
    }
    fn history_for(
        &mut self,
        ready: bool,
        activation: Option<Value>,
        resume: Option<&Value>,
    ) -> Result<()> {
        let active = self.db.active;
        let reading::Position {
            offset,
            anchor,
            ratio,
        } = self.db.reading_position(resume)?;
        let (folder, answer_seq, unseen): (String, i64, bool) = if active == 0 {
            ("inbox".into(), 0, false)
        } else {
            self.db.db.query_row(
                "SELECT folder,last_seq, last_seq > COALESCE((SELECT max(seq) FROM seen WHERE room=?1),0)
                   FROM rooms WHERE id=?1",
                [active],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?
        };
        let job = self.jobs.values().find(|g| g.room == active);
        let unread = unseen && job.is_none() && folder == "inbox";
        let view = self.views.get_mut(&self.current).unwrap();
        let first = view.through.is_none() && view.result.is_none() && view.jump.is_none();
        if view.through.is_none() {
            let anchor_turn = anchor
                .split('/')
                .next()
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|n| *n > 0);
            view.through = Some(
                if offset >= 0.
                    && let Some(turn) = anchor_turn
                {
                    self.db.window_after(turn, 14)?
                } else {
                    0
                },
            );
        }
        let mut through = view.through.unwrap_or_default();
        let depth = view.depth;
        let jump = view.jump.take();
        let mut turns = self.db.read_window(depth + 1, through)?;
        // Separate follow-ups don't advance last_seq. If they fill the entire
        // page, keep the unread answer and offer the usual path to newer rows.
        // A saved position, search hit or explicit jump always wins.
        if first
            && unread
            && offset < 0.
            && !reading::following_tail(resume, active, answer_seq)
            && turns.len() > depth as usize
            && turns[0]["seq"].as_i64().is_some_and(|n| n >= answer_seq)
        {
            through = answer_seq;
            view.through = Some(through);
            turns = self.db.read_window(depth + 1, through)?;
        }
        documents::decorate(&self.db.db, active, &mut turns)?;
        methods::decorate(&self.db.db, active, &mut turns)?;
        methods::impact::decorate(&self.db.db, active, &mut turns)?;
        if let Some(g) = job
            && let Some(row) = turns.iter_mut().find(|row| row["seq"] == g.seq)
        {
            row["reply"] = json!(g.body);
        }
        let more = turns.len() > depth as usize;
        if more {
            turns.remove(0);
        }
        let queued = self.db.db.query_row(
            "SELECT count(*) FROM waiting WHERE room=?1",
            [active],
            |r| r.get::<_, i64>(0),
        )?;
        let stage = job
            .map(|g| progress::summary(&self.db.db, g.seq, "running"))
            .transpose()?
            .flatten();
        let detail = if activation.is_some() {
            discovery::results::detail(&self.db.db, view.result)?
        } else {
            None
        };
        let starting = self.advance.contains(&active) || (job.is_none() && self.reserved(active));
        let lab_link = routes::notice_link(&self.db.db, active)?;
        self.notify(json!({"event":"history","lab_link":lab_link,"history_graph":1,"answer_seq":answer_seq,"answer_at_edge":through>0 && through==answer_seq,"result_detail":detail,"margins":margin::list(&self.db.db,active)?,"stage":stage,"activation":activation,"folder":folder,"project":self.db.project,"stopping":job.is_some_and(|g|g.stop.is_some()),"turns":turns,"jump":jump,
      "answer_unread":unread,
      "active":active,"more":more,"newer":through>0,"writable":folder=="inbox","bookmark":offset,"anchor":anchor,"ratio":ratio,"depth":depth,"queued":queued,"queue_stamp":queue::stamp(&self.db.db,active)?,"queue_paused":queued>0 && !starting && job.is_none_or(|g|!self.chain.contains(&g.seq)),
      "generation":job.map(|g|g.seq),"refresh":!ready}))?;
        if self.views.contains_key(&self.current) {
            self.index()?;
        }
        self.notify(self.db.library()?)?;
        if ready {
            self.notify(json!({"event":"ready","capabilities":capabilities(),"model":MODEL,"online":self.online,"modelClosed":self.model_closed,"isolationFailed":self.isolation_failed,
                "push":self.push.is_some() && self.views.get(&self.current).is_some_and(|v|v.paired && v.presence.mobile)}))?;
        }
        Ok(())
    }
    fn owner_busy(&self) -> bool {
        self.margins.busy()
            || !self.jobs.is_empty()
            || !self.pending.is_empty()
            || self.runs.busy()
            || self.routes.busy()
            || self.archive_job.is_some()
            || self.lab.busy()
            || self.workroom.busy()
    }
    fn login(&mut self) -> Result<()> {
        self.isolation_failed = true;
        self.rpc("initialize",json!({"capabilities":{"experimentalApi":true},"clientInfo":{"name":"personal_agent_chat","version":env!("CARGO_PKG_VERSION")}}))?;
        send(&mut self.model, json!({"method":"initialized"}))?;
        let probe = self.rpc_raw("thread/start", isolation::challenge())?;
        ensure!(isolation::supported(&probe), "isolated tools unavailable");
        self.isolation_failed = false;
        self.account()
    }
    fn account(&mut self) -> Result<()> {
        ensure!(
            self.rpc("account/read", json!({"refreshToken":false}))?["account"]["type"]
                == "chatgpt",
            "login required"
        );
        Ok(())
    }
    fn devices(&mut self, op: &str, target: &str) -> Result<()> {
        if op != "--devices" {
            self.toggle_peer(target, op == "--revoke")?;
            self.refresh_peers()?;
        }
        let mut query = self.db.db.prepare(
            "SELECT id,kind,last_attach,revoked FROM devices ORDER BY last_attach DESC,id",
        )?;
        let items = query
            .query_map([], |r| {
                let device: String = r.get(0)?;
                let online = self
                    .views
                    .values()
                    .any(|v| v.device == device && v.out.is_some());
                Ok(
                    json!({"id":device,"client":r.get::<_,String>(1)?,"connected":online,
                "last_attach":r.get::<_,i64>(2)?,"revoked":r.get::<_,bool>(3)?}),
                )
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        self.notify(json!({"event":"devices","items":items}))
    }
    fn serve(&mut self, work: &Path) -> Result<()> {
        discovery::notes::collect(&self.db.db)?;
        let discoveries = discovery::start(self.db.db.path().context("path")?.into());
        let (wake, events) = mineru::start(self.db.db.path().context("database path")?.into())?;
        self.conversion = Some(wake);
        let worker = ingest::Worker::start(self.db.db.path().context("database path")?.into())?;
        let mut next_alert = Instant::now();
        let mut change_revision = -1;
        loop {
            self.expire(false)?;
            self.expire_margins(false)?;
            for room in changes::refresh(&self.db.db, &mut change_revision)? {
                self.updated.push(room);
                self.lab.kick();
            }
            let busy = self.owner_busy();
            self.budget_tick(busy)?;
            self.next_revision(work)?;
            self.next_check(work)?;
            self.archive_poll()?;
            for room in self.routes.poll(&self.db.db)? {
                self.routes_changed(room);
            }
            self.poll_workrooms()?;
            let foreground = self.margins.busy()
                || !self.jobs.is_empty()
                || !self.pending.is_empty()
                || self.runs.busy()
                || self.routes.busy()
                || self.archive_job.is_some();
            history_graph::tick(&self.db.db)?;
            match self.lab.poll(&self.db.db, &self.runs, foreground) {
                Ok(true) => self.refresh(0)?,
                Ok(false) => {}
                Err(_) => {
                    self.lab.suspend(&self.db.db);
                    diagnostics::record("experiment_suspended", None, None, None, None);
                }
            }
            if self.runs.workers.dirty() {
                self.refresh_peers()?;
                // A heartbeat or a busy indicator does not change reading
                // position, material lists, or transcript contents.
                let line = self.executor_message()?.to_string();
                for view in self.views.values_mut().filter(|v| !v.device.is_empty()) {
                    view.deliver(line.clone());
                }
            }
            let completed = self.runs.drain(&self.db.db)?;
            for seq in self.runs.started() {
                if self.jobs.values().any(|j| j.seq == seq && j.stop.is_none()) {
                    self.stage(seq, "compute", None)?;
                }
            }
            if !completed.is_empty() {
                worker.queue()?;
                for (seq, result) in completed {
                    if self.jobs.values().any(|g| g.seq == seq) {
                        self.stage(
                            seq,
                            if result["result"]["success"] == true {
                                "computed"
                            } else {
                                "compute_unconfirmed"
                            },
                            None,
                        )?;
                    } else if let Some(room) = self
                        .db
                        .db
                        .query_row("SELECT room FROM turns WHERE seq=?", [seq], |r| {
                            r.get::<_, i64>(0)
                        })
                        .optional()?
                        && !self.updated.contains(&room)
                    {
                        // A stop acknowledgement can beat the sandbox shutdown.
                        // Reconcile the final receipt on every open client.
                        self.updated.push(room);
                    }
                    if self.online {
                        send(&mut self.model, result)?;
                    }
                }
            }
            if Instant::now() >= next_alert {
                let today = self
                    .db
                    .db
                    .query_row("SELECT unixepoch()", [], |r| r.get(0))?;
                for room in documents::tracking::refresh(&self.db.db)? {
                    if !self.updated.contains(&room) {
                        self.updated.push(room);
                    }
                }
                for room in routes::update_steps(&self.db.db, today)? {
                    self.routes_changed(room);
                }
                if self.distribute().is_err() {
                    diagnostics::record("delivery_failed", None, None, None, None);
                }
                next_alert = Instant::now() + Duration::from_secs(1);
            }
            let mut progress = events.try_iter().peekable();
            if progress.peek().is_some() {
                if progress.any(|item| item) {
                    worker.queue()?;
                }
                self.refresh(0)?;
            }
            let finished = worker.finished.try_iter().count() > 0;
            if finished {
                discovery::notes::collect(&self.db.db)?;
            }
            if discoveries.try_iter().count() > 0 || finished {
                self.refresh(0)?;
            }
            while let Some(room) = self.updated.pop() {
                self.refresh(room)?;
            }
            if let Some(room) = self.advance.pop() {
                if self.next(room, work, None).is_err() {
                    diagnostics::record("queue_failed", None, None, None, None);
                    self.refresh(room)?;
                }
                continue;
            }
            let download_wait = self.pump_downloads();
            let event = if let Some(e) = self.deferred.pop_front() {
                e
            } else {
                match self.rx.recv_timeout(if let Some(wait) = download_wait {
                    wait
                } else if self.runs.busy()
                    || self.lab.busy()
                    || self.workroom.busy()
                    || !self.archive_readers.is_empty()
                    || self.archive_job.is_some()
                {
                    Duration::from_millis(60)
                } else {
                    Duration::from_secs(1)
                }) {
                    Ok(e) => e,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => return Ok(()),
                }
            };
            match event {
                Event::Join(id, out) => {
                    self.views.insert(
                        id,
                        View {
                            out: Some(out),
                            device: String::new(),
                            project: 0,
                            active: 0,
                            depth: 30,
                            upload: None,
                            download: None,
                            window: None,
                            search: find::Search::default(),
                            comparison: None,
                            paired: false,
                            watch: false,
                            presence: attention::Presence::default(),
                            jump: None,
                            result: None,
                            result_page: None,
                            result_notice: None,
                            through: None,
                        },
                    );
                }
                Event::Writable(id, window) => {
                    if let Some(view) = self.views.get_mut(&id) {
                        view.window = Some(window);
                    }
                }
                Event::Leave(id) => {
                    if self.views.remove(&id).is_some_and(|v| v.paired) {
                        self.refresh_peers()?;
                    }
                }
                Event::ModelClosed => {
                    self.online = false;
                    self.model_closed = true;
                    self.chain.clear();
                    self.advance.clear();
                    self.expire(true)?;
                    self.expire_margins(true)?;
                    self.live.clear();
                    for (_, g) in self.jobs.drain() {
                        self.runs.cancel(g.seq);
                        progress::record(&self.db.db, g.seq, g.started, "interrupted", None)?;
                        self.db.finish(g.seq, &g.body, "interrupted")?;
                        self.updated.push(g.room);
                    }
                    for id in self.views.keys().copied().collect::<Vec<_>>() {
                        self.emit(id,json!({"event":"notice","text":"模型已断开，已保留历史，请检查服务端。"}));
                    }
                }
                Event::Model(m) => self.acknowledge(work, m)?,
                Event::Ui(id, v) => {
                    if !self.views.contains_key(&id) {
                        continue;
                    }
                    self.select(id);
                    if self.db.device.is_empty() {
                        let op = v["op"].as_str().unwrap_or_default();
                        let device = v["device"].as_str().unwrap_or_default();
                        // The direct transport rejects owner commands before and after
                        // attachment. Only an authenticated local manager can stop.
                        if op == "--stop-owner" {
                            if self.owner_busy() {
                                self.emit(id, json!({"event":"busy"}));
                                self.views.remove(&id);
                                continue;
                            }
                            self.emit(id, json!({"event":"stopping"}));
                            return Ok(());
                        }
                        if op == "--status" {
                            // Report the owner's live socket, not the requesting
                            // shell's PA_LISTEN or another install's user unit.
                            let model = if self.isolation_failed {
                                "isolation"
                            } else if self.model_closed {
                                "closed"
                            } else if self.online {
                                "online"
                            } else {
                                "login"
                            };
                            self.emit(
                                id,
                                json!({"event":"service_state","address":self.listener,
                                "addresses":self.endpoints,"missing":self.unavailable,
                                "model":model,"version":env!("CARGO_PKG_VERSION")}),
                            );
                            self.views.remove(&id);
                            continue;
                        }
                        if op == "--pair" {
                            // Local owner socket only. Remote connections must attach first.
                            let reply = terminal_invite::issue(
                                &self.db.db,
                                self.listener,
                                &self.endpoints,
                                &v,
                            )
                            .unwrap_or_else(|e| json!({"event":"error","message":e.to_string()}));
                            self.emit(id, reply);
                            self.views.remove(&id);
                            continue;
                        }
                        if matches!(op, "--devices" | "--revoke" | "--restore-device") {
                            if self.devices(op, device).is_err() {
                                self.emit(id, json!({"event":"error"}));
                            }
                            self.views.remove(&id);
                            continue;
                        }
                        if op != "attach" || device.is_empty() {
                            self.views.remove(&id);
                            continue;
                        }
                        let kind = attention::device_kind(&v);
                        if self.db.db.execute("INSERT INTO devices(id,kind,last_attach) VALUES(?1,?2,unixepoch()) ON CONFLICT(id) DO UPDATE SET last_attach=unixepoch(),kind=excluded.kind WHERE revoked=0",params![device,kind])? == 0 {
                            self.emit(id,json!({"event":"revoked"}));
                            self.views.remove(&id);
                            continue;
                        }
                        if v["paired"] == true && v["poll_alert"] == true {
                            let response = self
                                .poll_alert(
                                    device,
                                    v["received"].as_i64().unwrap_or(0),
                                    v["result_notice"]["room"]
                                        .as_i64()
                                        .zip(v["result_notice"]["seq"].as_i64()),
                                )
                                .unwrap_or_else(|_| json!({"event":"error"}));
                            self.emit(id, response);
                            self.views.remove(&id);
                            continue;
                        }
                    } else if v["op"] == "attach" {
                        continue;
                    }
                    if let Err(problem) = self.handle(&v, work, &worker) {
                        self.problem(id, &v, problem)?;
                    }
                }
            }
        }
    }
    fn problem(&mut self, id: usize, v: &Value, problem: anyhow::Error) -> Result<()> {
        diagnostics::record("request_failed", v["key"].as_str(), None, None, None);
        if self.views.contains_key(&id) {
            self.select(id);
            self.history(true)?;
            // Confirm rejection only for checks after duplicate
            // detection and before creating a turn or queue entry.
            let unavailable = matches!(
                problem.to_string().as_str(),
                "model unavailable" | "login unavailable"
            );
            let rejected = matches!(v["op"].as_str(), Some("send" | "queue"))
                && (matches!(
                    problem.to_string().as_str(),
                    "target unavailable" | "reply conflict"
                ) || unavailable);
            let text = match v["op"].as_str() {
                _ if problem.to_string() == "reply conflict" => {
                    "请求编号冲突。原消息已保存，这次修改未发送，请核对草稿。"
                }
                _ if problem.to_string() == "reply access changed" => {
                    "发送设备或资料范围已变，消息仍在队列里。请核对后重新发送。"
                }
                _ if problem.to_string() == "duplicate project" => {
                    "已有同名项目。请换个名字，或在归档和回收站查找。"
                }
                _ if problem.to_string() == "project inactive" => {
                    "请先恢复项目，才能修改其中的内容。"
                }
                Some("project_change") if problem.to_string() == "project busy" => {
                    "请先结束上传、资料处理和排队中的任务。"
                }
                Some("project_change") if problem.to_string() == "finding draft" => {
                    "项目提醒里还有待发附件。请先恢复项目并处理附件。"
                }
                Some("project_change" | "purge")
                    if problem.is::<documents::retention::Notice>() =>
                {
                    self.emit(
                        id,
                        json!({"event":"notice","text":problem.to_string(),"op":v.get("op")}),
                    );
                    return Ok(());
                }
                Some("project_change") => "项目状态已变化，请重新核对。",
                Some("relocate" | "purge") if problem.to_string() == "room busy" => {
                    "还有附件或任务正在处理，请在结束后再操作。"
                }
                Some("relocate" | "purge" | "move") => "对话有变动或任务尚未结束。请核对后再试。",
                Some("part" | "upload" | "commit")
                    if matches!(
                        problem.to_string().as_str(),
                        "no upload" | "upload destination changed"
                    ) =>
                {
                    "上传已停止。请确认对话或项目仍可用，再重新选择文件。"
                }
                _ if problem.to_string() == "stale queue" => "队列已有变化，请重新查看后再操作。",
                Some("queue_view" | "queue_edit" | "queue_cancel") => {
                    "队列已变化或任务正在启动，请重新查看。"
                }
                Some("steer") => "引导未确认，请核对当前回复。输入已保留。",
                Some("stop") => "停止未确认，请核对任务状态。",
                Some("document_save") => "打印版不可用，未完成下载。请重新打开原对话中的文稿。",
                Some("send" | "queue" | "continue_queue") if self.isolation_failed => {
                    "无法隔离模型工具。请更新主服务的 Codex CLI 并重启主服务，输入和队列已保留。"
                }
                Some("continue_queue") if unavailable => {
                    "模型未连接，消息仍在排队。请检查主服务后继续。"
                }
                Some("send") if unavailable && self.model_closed => {
                    "未发送。请检查主服务上的 Codex 并重启主服务，输入已保留。"
                }
                Some("send") if unavailable => "未发送。请在主服务检查 ChatGPT 登录，输入已保留。",
                _ if rejected => "指定设备不可用或版本已变，未改派。请核对计算设备后重新发送。",
                Some("send" | "queue") if !self.online => {
                    "模型未连接，请检查服务端登录。输入已保留。"
                }
                Some("send" | "queue") => "发送未确认，请核对历史。输入已保留。",
                _ => "操作未完成，已重新读取当前状态。",
            };
            self.emit(id, json!({"event":"notice","text":text,"op":v.get("op"),"request":v.get("key"),"rejected":rejected.then_some(&v["key"])}));
        }
        Ok(())
    }
    fn handle(&mut self, v: &Value, work: &Path, worker: &ingest::Worker) -> Result<()> {
        let op = v["op"].as_str().context("operation")?;
        let id = v["id"].as_i64().unwrap_or(0);
        let arg = v["text"].as_str().unwrap_or_default();
        let client = self.current;
        if op == "attach" {
            let device = v["device"]
                .as_str()
                .filter(|d| !d.is_empty())
                .context("device")?;
            let view = self.views.get_mut(&client).unwrap();
            view.device = device.to_string();
            view.presence.mobile = attention::device_kind(v) != "desktop";
            view.result_notice = v["result_notice"]["room"]
                .as_i64()
                .zip(v["result_notice"]["seq"].as_i64());
            view.presence.update(v);
            self.db.device = device.to_string();
            if v["paired"] == true {
                self.enroll(v["platform"].as_str().unwrap_or(""))?;
            }
            let project = v["project"].as_i64().unwrap_or(0);
            // The room could have moved (or been purged) while the peer was offline.
            if (id <= 0 || self.db.navigate(id).is_err())
                && (project < 0 || self.db.project_select(project, "").is_err())
            {
                self.db.project_select(0, "")?;
            }
            let mut resume = v
                .get("resume")
                .filter(|p| p["id"] == id && id == self.db.active && id > 0);
            if let Some(key) = v["pending"].as_str()
                && let Some(room) = discovery::replies::receipt(&self.db.db, device, key)?
            {
                if id == 0 && room > 0 {
                    let _ = self.db.navigate(room);
                }
                if room == self.db.active {
                    resume = None;
                }
                self.notify(json!({"event":"accepted","key":key,"destination":room}))?;
            }
            self.save();
            // Resolve a notification in the authenticated device's first snapshot.
            // Do not render the previously open room before the requested one.
            if v["activation"].is_object() {
                return self.activate_alert(&v["activation"], resume);
            }
            return self.history_for(true, None, resume);
        }
        ensure!(!self.db.device.is_empty(), "attach first");
        // One transfer per view, including the final download verification.
        if self.views[&client].download.is_some()
            && matches!(
                op,
                "download"
                    | "document_save"
                    | "archive_save"
                    | "upload"
                    | "archive_begin"
                    | "part"
                    | "commit"
                    | "abort"
                    | "discard"
            )
        {
            anyhow::bail!("transfer busy");
        }
        if matches!(
            op,
            "upload"
                | "retry_source"
                | "source_link"
                | "mineru"
                | "save_to_project"
                | "accept_material"
                | "mute_material"
                | "unmute_material"
                | "pin_material"
                | "follow_material"
                | "choose_version"
                | "discard"
                | "rename"
                | "move"
                | "purge"
        ) {
            ensure!(
                projects::active(&self.db.db, self.db.project)?,
                "project inactive"
            );
            if matches!(op, "move" | "purge" | "rename") {
                ensure!(
                    !self.db.db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM project_folders WHERE room=?)",
                        [id],
                        |r| r.get::<_, bool>(0)
                    )?,
                    "project inactive"
                );
            }
        }
        match op {
            "document" => {
                let room = self.db.active;
                let body = documents::command(&self.db.db, room, &self.db.device, v);
                let changed = body.as_ref().is_ok_and(|b| b["changed"] == true);
                let note = match body.as_ref().err().map(ToString::to_string).as_deref() {
                    Some("owner changed the same part") => {
                        "另一端刚刚改了同一段。你的文字还在，请对照新版再保存。"
                    }
                    Some("check the new wording" | "review the changed passage" | "refresh") => {
                        "文稿已经更新，请对照新版后再操作。"
                    }
                    Some("empty draft" | "split into smaller volumes") => {
                        "请补充正文或分册，再生成打印版。"
                    }
                    Some(_) => "无法处理这次修改，请检查文稿内容和当前访问权限。",
                    None => "",
                };
                self.notify(json!({"event":"document","room":room,"ok":body.is_ok(),
                    "note":note,"key":v["key"].as_str().filter(|k|k.len()<=128),
                    "data":body.ok()}))?;
                if changed {
                    self.document_changed(v["doc"].as_i64().context("document")?, Some(client))?;
                }
            }
            "document_save" | "download" | "archive_save" => self.start_download(v)?,
            "cancel_download" | "download_verified" => self.finish_download(v)?,
            "routes" => {
                let active = self.db.active;
                let mut result = routes::command(
                    &mut self.routes,
                    &self.db.db,
                    active,
                    self.db.project,
                    &self.db.device,
                    v,
                );
                result["key"] = json!(v["key"].as_str().filter(|s| s.len() <= 80));
                let changed = result["ok"] == true
                    && v["action"] != "list"
                    && !matches!(v["cmd"].as_str(), Some("a" | "b"));
                let refused = result["blocked"] == true && result["recorded"] == false;
                self.notify(result)?;
                if refused {
                    self.updated.push(active);
                } else if changed {
                    self.routes_changed(active);
                }
            }
            "changes" => {
                let result = changes::command(&self.db.db, self.db.active, self.db.project, v);
                if result["ok"] == true && matches!(v["action"].as_str(), Some("dismiss" | "noted"))
                {
                    self.updated.push(self.db.active);
                }
                self.notify(result)?;
            }
            "history_graph" => {
                let mut result =
                    history_graph::command(&self.db.db, self.db.project, self.db.active, v);
                result["key"] = json!(v["key"].as_str().filter(|s| s.len() <= 80));
                let changed = result["ok"] == true
                    && matches!(
                        v["action"].as_str(),
                        Some("adopt" | "correct" | "restore" | "split" | "link" | "unlink")
                    );
                self.notify(result)?;
                if changed {
                    let notice =
                        json!({"event":"graph_changed","project":self.db.project}).to_string();
                    for (id, view) in &mut self.views {
                        if *id != client
                            && view.project == self.db.project
                            && !view.device.is_empty()
                        {
                            view.deliver(notice.clone())
                        }
                    }
                    self.updated.push(0);
                }
            }
            "workroom" => self.workroom_command(v)?,
            "lab" => {
                let paired = self.views[&client].paired || self.listener.is_none();
                // This connection serves one synchronous transaction here. A read
                // must not trigger another client's poll and a failed write rolls back.
                let before = self.db.db.total_changes();
                let result = execution::lab::command(&self.db.db, self.db.project, paired, v);
                if result["failure"].is_null() && self.db.db.total_changes() != before {
                    self.lab.kick();
                    let deleted = if v["action"] == "delete" {
                        v["experiment"].clone()
                    } else {
                        Value::Null
                    };
                    let line=json!({"event":"lab_changed","project":self.db.project,"id":v["experiment"],"deleted":deleted}).to_string();
                    for (id, view) in &mut self.views {
                        if *id != client
                            && view.project == self.db.project
                            && !view.device.is_empty()
                        {
                            view.deliver(line.clone());
                        }
                    }
                }
                self.notify(result)?;
            }
            "archive" => self.archive_command(v, worker)?,
            "work" => self.work_change(id, v)?,
            "margin" => self.margin(v, work)?,
            "presence" => self.views.get_mut(&client).unwrap().presence.update(v),
            "observed" => self.observed(id, v["sequence"].as_i64().unwrap_or_default())?,
            "received" => self.delivery_ack(&self.db.device, id)?,
            "push_registration" => {
                let ok = self.register_push(v).is_ok();
                self.notify(json!({"event":"push_registration","ok":ok}))?;
            }
            "activate" => self.activate_alert(v, None)?,
            "result_page" => {
                let before = arg.parse::<i64>().unwrap_or_default().max(0);
                self.views.get_mut(&client).unwrap().result_page = (id > 0).then_some((id, before));
                self.index()?;
            }
            "read_result" => {
                let open = (id, arg.parse()?);
                let detail = discovery::results::detail(&self.db.db, Some(open))?;
                let view = self.views.get_mut(&client).unwrap();
                if detail.is_some() {
                    view.result = Some(open);
                } else if view.result == Some(open) {
                    view.result = None;
                }
                self.notify(
                    json!({"event":"result_detail","room":id,"seq":open.1,"detail":detail}),
                )?;
            }
            "close_result" => {
                let view = self.views.get_mut(&client).unwrap();
                if view.result == Some((id, arg.parse()?)) {
                    view.result = None;
                }
            }
            "executors" => {
                let state = self.executor_message()?;
                self.notify(state)?;
            }
            "peers" => {
                if self.peer_change(v).is_err() {
                    self.notify(json!({"event":"peer_error"}))?;
                }
            }
            "feedback" => {
                let ok = std::env::var_os("PA_DISCOVERY_WORKER").is_some()
                    && discovery::feedback::apply(&self.db.db, id, arg)?;
                if !ok {
                    self.notify(json!({"event":"feedback_changed"}))?;
                }
                self.history(true)?;
                self.updated.push(0);
            }
            "retry_discovery" => {
                if std::env::var_os("PA_DISCOVERY_WORKER").is_some()
                    && discovery::retry::request(&self.db.db, id, arg)?
                {
                    self.updated.push(0);
                }
                self.history(true)?;
            }
            "quota_refresh" | "quota_policy" => self.budget_request(v)?,
            "recall_scope" => {
                ensure!(
                    matches!(arg, "allow" | "deny")
                        && (arg == "deny" || std::env::var_os("PA_DISCOVERY_WORKER").is_some()),
                    "not provisioned"
                );
                if !history_graph::exploration::set(&self.db.db, id, arg == "allow")? {
                    self.notify(json!({"event":"feedback_changed"}))?;
                }
                self.updated.push(0);
                self.history(true)?;
            }
            "follow" => {
                ensure!(
                    std::env::var_os("PA_DISCOVERY_WORKER").is_some()
                        && matches!(arg, "allow" | "deny"),
                    "not provisioned"
                );
                discovery::authorize(&self.db.db, id, arg == "allow")?;
                if arg == "allow" {
                    discovery::notes::collect(&self.db.db)?;
                }
                worker.queue()?;
                self.updated.push(0);
                self.history(true)?;
            }
            "relocate" | "purge" => {
                ensure!(id > 0 && !self.reserved(id), "room busy");
                if op == "purge" {
                    let affected = documents::retention::affected(&self.db.db, id)?;
                    if let Some((last, saved)) = arg.split_once(':') {
                        let (doc, version) = saved.split_once(':').context("private copy")?;
                        self.db.purge_selection(
                            id,
                            last.parse()?,
                            Some((doc.parse()?, version.parse()?)),
                        )?;
                    } else {
                        self.db.purge(id, arg.parse()?)?;
                    }
                    self.clear_deleted_uploads()?;
                    for doc in affected {
                        self.document_changed(doc, None)?;
                    }
                } else {
                    let (from, target) = arg.split_once(':').context("invalid destination")?;
                    self.db.relocate(id, from.parse()?, target)?;
                }
                self.live.remove(&id);
                for (peer, view) in &mut self.views {
                    if view.device.is_empty() {
                        continue;
                    }
                    view.deliver(json!({"event":"reorganized","room":id,"removed":op=="purge","to":if op=="relocate"{self.db.project}else{-1},"reveal":op=="relocate" && (*peer==client || view.active==id)}).to_string());
                }
                let view = self.views.get_mut(&client).unwrap();
                if op == "purge" || view.active != id {
                    view.through = None;
                    view.depth = 30;
                }
                self.save();
                self.history(true)?;
                self.updated.push(id);
            }
            "project_change" => self.project_change(id, arg)?,
            "rename_project" => {
                self.db.rename_project(id, arg)?;
                self.history(true)?;
                self.updated.push(-1);
            }
            "reorder" => {
                self.db.reorder(id, arg.parse()?)?;
                self.updated.push(-1);
            }
            "bookmark" => {
                if id > 0 && id == self.db.active {
                    self.db.save_position(
                        &reading::Position {
                            offset: v["offset"].as_f64().unwrap_or(-1.),
                            anchor: v["anchor"].as_str().unwrap_or("").to_owned(),
                            ratio: v["ratio"].as_f64().unwrap_or(0.).clamp(0., 1.),
                        },
                        self.views[&client].depth,
                    )?;
                }
            }
            "navigate" | "discovery" | "project" | "open" | "rename" | "move" | "more"
            | "lab_origin" => {
                let mut opened = None;
                if op == "lab_origin" {
                    ensure!(
                        (self.views[&client].paired || self.listener.is_none())
                            && id == self.db.active,
                        "not a current notice"
                    );
                    let link =
                        routes::notice_link(&self.db.db, id)?.context("missing experiment")?;
                    let exp = arg.parse::<i64>()?;
                    ensure!(exp > 0 && link["experiment"] == exp, "stale notice");
                    let room = link["room"].as_i64().context("subject")?;
                    if room > 0 {
                        self.db.navigate(room)?;
                    } else {
                        self.db
                            .project_select(link["project"].as_i64().context("project")?, "")?;
                    }
                    opened = Some(exp);
                } else if op == "navigate" {
                    self.db.navigate(id)?;
                } else if op == "discovery" {
                    ensure!(
                        self.db.db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM discoveries WHERE room=?)",
                            [id],
                            |r| r.get::<_, bool>(0)
                        )?,
                        "unknown discovery"
                    );
                    self.db.navigate(id)?;
                } else if op == "project" {
                    self.db.project_select(id, arg)?;
                } else if op != "more" {
                    if op == "move" {
                        ensure!(!self.reserved(id), "running");
                    }
                    self.db.manage(op, id, arg)?;
                    if op == "move" {
                        self.memory_changed(id, 0)?;
                        for doc in documents::retention::affected(&self.db.db, id)? {
                            self.document_changed(doc, None)?;
                        }
                        for view in self.views.values_mut().filter(|v| !v.device.is_empty()) {
                            view.deliver(json!({"event":"reorganized","room":id}).to_string());
                        }
                    }
                }
                let view = self.views.get_mut(&client).unwrap();
                view.search.cancel();
                if op == "more" {
                    view.depth += 30
                } else if view.active != self.db.active {
                    view.through = None;
                    view.depth = 30;
                }
                self.save();
                self.history(true)?;
                if let Some(experiment) = opened {
                    self.notify(json!({"event":"open_experiment","active":self.db.active,"project":self.db.project,"experiment":experiment}))?;
                }
                if matches!(op, "rename" | "move") || (op == "project" && id < 0) {
                    self.updated.push(id);
                }
            }
            "progress" => {
                let room = self.db.active;
                let before = v["before"].as_i64().unwrap_or_default();
                let start = self
                    .jobs
                    .values()
                    .find(|g| g.room == room && g.seq == id)
                    .map(|g| g.started);
                let answer=progress::page(&self.db.db,room,id,before,start)
                    .unwrap_or_else(|_|json!({"event":"progress","room":room,"seq":id,"before":before,"failed":true}));
                self.notify(answer)?;
            }
            "search" => {
                let view = &self.views[&client];
                view.search.start(
                    self.db.db.path().context("path")?.into(),
                    view.out.as_ref().context("closed")?.clone(),
                    arg.to_owned(),
                    v["trash"] == true,
                    id,
                    v["related"] == true,
                );
            }
            "later" | "latest" => {
                ensure!(id > 0 && id == self.db.active, "wrong view");
                let view = self.views.get_mut(&client).unwrap();
                if op == "latest" {
                    view.through = Some(0);
                    view.depth = 30;
                    view.jump = Some((0, 3));
                } else {
                    let end = view.through.context("window")?;
                    ensure!(end > 0, "already latest");
                    let next = self.db.window_after(end, 30)?;
                    view.through = Some(next);
                    view.depth += 30;
                }
                self.history(true)?;
            }
            "locate" => {
                let (seq, kind) = arg.split_once(':').context("bad anchor")?;
                let seq = seq.parse::<i64>()?;
                let kind = kind.parse::<i64>()?;
                self.db.db.query_row("SELECT 1 FROM turns t JOIN rooms r ON r.id=t.room WHERE t.room=?1 AND t.seq=?2 AND (r.folder='trash')=?3",
                    params![id,seq,v["trash"]==true],|_|Ok(()))?;
                self.db.navigate(id)?;
                let view = self.views.get_mut(&client).unwrap();
                view.search.cancel();
                if kind == 0 {
                    // A renamed conversation can match only by its title.
                    // Open like the sidebar and keep its saved reading position.
                    if view.active != id {
                        view.through = None;
                        view.depth = 30;
                    }
                    view.jump = None;
                } else {
                    view.depth = 30;
                    view.through = Some(self.db.window_after(seq, 14)?);
                    view.jump = Some((seq, kind));
                }
                self.save();
                self.history(true)?;
            }
            "send" | "steer" | "queue" => {
                ensure!(
                    id == self.db.active && self.db.writable()? && !arg.trim().is_empty(),
                    "wrong view"
                );
                let key = v["key"].as_str().context("missing request id")?;
                // Every queued instruction needs the same durable device, files
                // and replay check, including in an ordinary conversation.
                let signature = if op == "queue"
                    || (op == "send"
                        && self.db.db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM discoveries WHERE room=?)",
                            [id],
                            |r| r.get::<_, bool>(0),
                        )?) {
                    let Some(sig) = self.reply_signature(v)? else {
                        return Ok(());
                    };
                    Some(sig)
                } else {
                    None
                };
                ensure!(
                    !self.inflight(key)
                        && !self.db.db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM actions WHERE key=?1)",
                            [key],
                            |r| r.get::<_, bool>(0)
                        )?,
                    "duplicate"
                );
                let target = match v.get("executor") {
                    None => None,
                    Some(Value::String(id))
                        if id.is_empty() && op != "steer" && v["automatic"] == true =>
                    {
                        execution::remote::Target::automatic(&self.db.db)?
                    }
                    Some(Value::String(id))
                        if id.is_empty() || (id == "local" && op != "steer") =>
                    {
                        None
                    }
                    Some(Value::String(id)) if op != "steer" => Some(
                        self.runs
                            .workers
                            .select(&self.db.db, id, op == "queue")
                            .map_err(|_| anyhow::anyhow!("target unavailable"))?,
                    ),
                    _ => bail!("target unavailable"),
                };
                if let Some(sig) = signature {
                    if op == "queue" {
                        self.running(id, v)?;
                    }
                    return self.receive_reply(v, &sig, target);
                }
                return self.admit(work, v, target, None, Some(client));
            }
            "queue_view" | "queue_edit" | "queue_cancel" => self.queue_control(id, v)?,
            "continue_queue" => {
                ensure!(
                    id == self.db.active && id > 0 && self.db.writable()?,
                    "inactive"
                );
                queue::check(&self.db.db, id, arg)?;
                self.next(id, work, Some(client))?;
            }
            "stop" => {
                let (thread, turn) = self.running(id, v)?;
                self.chain.remove(&turn);
                let seq = self.request(
                    "turn/interrupt",
                    json!({"threadId":thread,"turnId":self.jobs[&thread].turn}),
                )?;
                self.runs.cancel(self.jobs[&thread].seq);
                self.jobs.get_mut(&thread).unwrap().stop = Some(seq);
                self.stage(self.jobs[&thread].seq, "stopping", None)?;
                self.updated.push(id);
            }
            _ => self.file_command(op, id, arg, v, worker)?,
        }
        Ok(())
    }
    fn accept(&mut self, client: usize, v: &Value) -> Result<()> {
        let key = v["key"].as_str().context("key")?;
        let room = self.db.active;
        let tx = self.db.db.transaction()?;
        tx.execute("INSERT INTO actions VALUES(?1,?2)", params![key, room])?;
        tx.execute(
            "UPDATE reading SET offset=-1,anchor='',ratio=0 WHERE room=?1",
            [room],
        )?;
        tx.commit()?;
        if !self.updated.contains(&room) {
            self.updated.push(room);
        }
        self.emit(
            client,
            json!({"event":"accepted","key":key,"destination":room}),
        );
        if let Some(view) = self.views.get_mut(&client)
            && v["id"] == view.active
            && view.project == self.db.project
        {
            view.active = room;
            if view.through.unwrap_or(0) > 0 {
                view.through = Some(0);
                view.depth = 30;
                view.jump = Some((0, 3));
            }
            self.select(client);
            self.history(true)?;
        }
        Ok(())
    }
    fn running(&self, id: i64, v: &Value) -> Result<(String, i64)> {
        ensure!(id == self.db.active && id > 0, "inactive");
        let (thread, g) = self
            .jobs
            .iter()
            .find(|(_, g)| {
                g.room == id && g.stop.is_none() && Some(g.seq) == v["generation"].as_i64()
            })
            .context("stale turn")?;
        Ok((thread.clone(), g.seq))
    }
    fn next(&mut self, room: i64, work: &Path, sender: Option<usize>) -> Result<()> {
        ensure!(!self.reserved(room), "busy");
        let Some((id, text)) = self
            .db
            .db
            .query_row(
                "SELECT id,body FROM waiting WHERE room=?1 ORDER BY id LIMIT 1",
                [room],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        else {
            return Ok(());
        };
        self.db.active = room;
        self.db.project = self.db.db.query_row(
            "SELECT project FROM rooms WHERE id=?1 AND folder='inbox'",
            [room],
            |r| r.get(0),
        )?;
        self.db.device = discovery::replies::owner(&self.db.db, id, self.db.project)?;
        let target = execution::remote::Target::queued(&self.db.db, id)?;
        let tag = self
            .db
            .db
            .query_row("SELECT tag FROM waiting_trace WHERE message=?", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .unwrap_or_else(|| diagnostics::trace_id(&uuid::Uuid::new_v4().to_string()));
        self.admit(
            work,
            &json!({"op":"continue_queue","id":room}),
            target,
            Some((id, text, tag)),
            sender,
        )
    }
    fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        if self.isolation_failed {
            ensure!(
                method == "initialize"
                    || (method == "thread/start" && params == isolation::challenge()),
                "model isolation unavailable"
            );
        }
        self.seq += 1;
        send(
            &mut self.model,
            json!({"method":method,"params":params,"id":self.seq}),
        )?;
        Ok(self.seq)
    }
    fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        let mut m = self.rpc_raw(method, params)?;
        ensure!(m.get("error").is_none(), "{method} rejected");
        Ok(m["result"].take())
    }
    fn rpc_raw(&mut self, method: &str, params: Value) -> Result<Value> {
        let seq = self.request(method, params)?;
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            match self
                .rx
                .recv_timeout(end.saturating_duration_since(Instant::now()))?
            {
                Event::Model(m) => {
                    if m.get("method").is_some() && m.get("id").is_some() {
                        self.progress(m)?;
                        continue;
                    }
                    if m["id"] == seq {
                        return Ok(m);
                    }
                    self.progress(m)?;
                }
                Event::ModelClosed => {
                    self.deferred.push_back(Event::ModelClosed);
                    bail!("closed during {method}")
                }
                other => self.deferred.push_back(other),
            }
        }
    }
    fn clear_deleted_uploads(&mut self) -> Result<()> {
        for view in self.views.values_mut() {
            if let Some((file, _)) = view.upload
                && file > 0
                && !self.db.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM assets WHERE id=? AND kind='loading')",
                    [file],
                    |r| r.get::<_, bool>(0),
                )?
            {
                view.upload = None;
            }
        }
        Ok(())
    }

    fn file_command(
        &mut self,
        op: &str,
        id: i64,
        arg: &str,
        v: &Value,
        worker: &ingest::Worker,
    ) -> Result<()> {
        let client = self.current;
        match op {
            "mute_material" | "unmute_material" | "pin_material" | "follow_material" => {
                let state = match op {
                    "mute_material" | "unmute_material" => self
                        .db
                        .remind_material(id, arg, op == "unmute_material")
                        .map(|_| {
                            if op == "mute_material" {
                                "该内容不再提醒，可在附件菜单恢复"
                            } else {
                                "已恢复提醒"
                            }
                        })
                        .ok(),
                    _ => {
                        let (room, stamp) = arg.split_once('.').context("missing room")?;
                        self.db
                            .pin_material(room.parse()?, id, stamp.parse()?, op == "pin_material")?
                            .then_some(if op == "pin_material" {
                                "仅此对话锁定了这份原件"
                            } else {
                                "本对话将跟随项目选择"
                            })
                    }
                };
                self.notify(json!({"event":"version_result","text":state.unwrap_or("资料已变化，请重新查看")}))?;
                self.history(true)?;
                self.updated.push(0);
            }
            "save_to_project" | "accept_material" => {
                let result = if op == "save_to_project" {
                    self.db.save_to_project(id, arg.parse()?)
                } else {
                    self.db.accept_material(id, arg)
                };
                let text = match result {
                    Ok(Some(name)) => format!("项目中已有 {name}"),
                    Ok(None) => {
                        worker.queue()?;
                        self.updated.push(0);
                        "已存入项目，原件已保留".to_owned()
                    }
                    Err(_) => "未保存，请核对项目和附件".to_owned(),
                };
                self.notify(json!({"event":"version_result","text":text}))?;
                self.history(true)?;
            }
            "choose_version" => {
                let next = self.db.choose_version(id, arg.parse()?)?;
                let text = next
                    .map(|n| format!("已采用版本 {n}，原件已保留"))
                    .unwrap_or_else(|| "请等资料更新后重选".to_string());
                self.notify(json!({"event":"version_result","text":text}))?;
                self.history(true)?;
                self.updated.push(0);
            }
            "compare_versions" | "compare_offer" => {
                let view = self.views.get_mut(&client).context("closed")?;
                let out = view.out.as_ref().context("closed")?.clone();
                let project = self.db.project;
                let path = Path::new(self.db.db.path().context("database")?).to_owned();
                let offer = (op == "compare_offer").then(|| arg.to_owned());
                let stamp = if offer.is_some() { 0 } else { arg.parse()? };
                let room = self.db.active;
                if view.comparison.as_ref().is_some_and(|j| !j.is_finished()) {
                    self.notify(json!({"event":"version_result","text":"仍在比较上一份资料"}))?;
                    return self.notify(json!({"event":"ready"}));
                }
                view.comparison = Some(std::thread::spawn(move || {
                    let result=rusqlite::Connection::open_with_flags(path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                        .map_err(anyhow::Error::from).and_then(|db|match &offer{
                           Some(key)=>versions::compare_offer(&db,project,room,id,key),
                           None=>versions::compare(&db,project,id,stamp)
                        })
                        .unwrap_or_else(|_|if offer.is_some(){json!({"event":"preview","offer_room":room,"offer_key":offer,"text":"附件或资料已变化，请重新查看。"})}
                        else{json!({"event":"preview","version_project":project,"text":"无法比较，资料可能已有变化。请返回项目重新选择。"})});
                    let _ = out.send(result.to_string());
                }));
            }
            "retry_source" => {
                let tx = self.db.db.unchecked_transaction()?;
                ensure!(tx.execute("UPDATE source_tasks SET state=CASE state WHEN 'unreadable' THEN 'extract' ELSE 'review' END
                    WHERE asset=?1 AND state IN ('unreadable','unreviewed','stalled')
                    AND (state='unreadable' OR EXISTS(SELECT 1 FROM follows WHERE project=?2 AND allowed=1))
                    AND EXISTS(SELECT 1 FROM assets WHERE id=?1 AND room IS NULL AND project=?2)",
                    rusqlite::params![id,self.db.project])?==1,"no failed source");
                tx.execute(
                    "UPDATE assets SET kind='processing' WHERE id=? AND kind='original'",
                    [id],
                )?;
                tx.commit()?;
                worker.queue()?;
                self.history(true)?;
            }
            "source_link" => {
                ensure!(
                    id == self.db.project
                        && id > 0
                        && arg.starts_with("https://")
                        && !arg.contains(['\n', '\r']),
                    "need public https"
                );
                let tx = self.db.db.unchecked_transaction()?;
                let host = arg[8..].split(['/', '?', '#']).next().unwrap_or_default();
                ensure!(!host.is_empty() && !host.contains('@'), "invalid link");
                // Only exact submissions match. Two paths or query strings on
                // the same host can denote entirely different materials.
                if let Some(name) = tx
                    .query_row(
                        "SELECT a.name FROM assets a JOIN source_tasks s ON s.asset=a.id
                     JOIN parts p ON p.asset=a.id WHERE a.project=? AND a.room IS NULL
                     AND s.source='link' AND p.data=? LIMIT 1",
                        params![id, arg.as_bytes()],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                {
                    drop(tx);
                    self.notify(json!({"event":"duplicate","text":name}))?;
                    return self.history(true);
                }
                let asset = self.db.upload(&format!("{host}.url"), true)?;
                self.db.append(asset, arg.as_bytes())?;
                tx.execute(
                    "UPDATE assets SET kind='processing',bytes=? WHERE id=?",
                    rusqlite::params![arg.len() as i64, asset],
                )?;
                media::enqueue(&tx, asset, "link")?;
                tx.commit()?;
                worker.queue()?;
                self.updated.push(0);
                self.history(true)?;
            }
            "mineru" => {
                ensure!(
                    v["project"].as_i64() == Some(self.db.project),
                    "wrong project"
                );
                mineru::submit(&self.db.db, self.db.project, id)?;
                self.conversion.as_ref().context("no worker")?.send(())?;
                self.notify(self.db.library()?)?;
            }
            "archive_begin" => {
                ensure!(self.views[&client].upload.is_none(), "transfer");
                let digest = v["sha256"].as_str().context("digest")?;
                let (file, offset) = archive::resume(&self.db.db, &self.db.device, digest)?;
                ensure!(
                    !self
                        .views
                        .values()
                        .any(|p| p.upload.is_some_and(|(f, _)| f == file)),
                    "busy"
                );
                if offset < 0 {
                    return self.archive_upload(file, 0);
                }
                self.views.get_mut(&client).unwrap().upload = Some((file, offset));
                self.notify(json!({"event":"upload_offset","offset":offset}))?;
            }
            "upload" => {
                ensure!(!arg.to_ascii_lowercase().ends_with(".pah"), "use history");
                ensure!(
                    self.views[&client].upload.is_none()
                        && id == self.db.active
                        && v["project"] == self.db.project,
                    "upload destination changed"
                );
                let digest = v["sha256"].as_str().context("digest")?;
                let (file, offset) = self.db.resume(arg, v["shared"] == true, digest)?;
                ensure!(
                    !self
                        .views
                        .values()
                        .any(|view| view.upload.is_some_and(|(f, _)| f == file)),
                    "upload in use"
                );
                self.views.get_mut(&client).unwrap().upload = Some((file, offset));
                self.notify(json!({"event":"upload_offset","offset":offset}))?;
            }
            "part" => {
                let slot = &mut self.views.get_mut(&client).unwrap().upload;
                let (file, offset) = slot.take().context("no upload")?;
                let bytes = STANDARD.decode(arg)?;
                let next = offset
                    .checked_add(i64::try_from(bytes.len())?)
                    .context("position")?;
                ensure!(next == id && next > offset, "wrong upload position");
                if file < 0 {
                    archive::append(&self.db.db, file, next, &bytes)?;
                } else {
                    self.db.append_upload(file, &bytes)?;
                }
                *slot = Some((file, next));
                self.notify(json!({"event":"upload_offset","offset":next}))?;
            }
            "commit" | "abort" | "discard" => {
                if op == "discard" {
                    self.db
                        .remove_material(id, v["copies"].as_i64().unwrap_or(1))?;
                    self.clear_deleted_uploads()?;
                } else if let Some((file, _)) = self.views.get_mut(&client).unwrap().upload.take() {
                    if file < 0 {
                        if op == "commit" {
                            return self.archive_upload(file, id);
                        }
                        archive::discard(&self.db.db, &self.db.device, -file)?;
                        self.notify(json!({"event":"upload_failed"}))?;
                        return self.notify(json!({"event":"transferred"}));
                    }
                    // A temporary move to trash pauses the upload. Do not treat
                    // a changed destination as an abort or a bad checksum.
                    if op == "commit" {
                        self.db.check_upload(file)?;
                    }
                    if op == "commit"
                        && let Ok(existing) = self.db.finish_upload(file, id)
                    {
                        if let Some(name) = existing {
                            self.notify(json!({"event":"duplicate","text":name}))?;
                        } else {
                            worker.queue()?;
                        }
                    } else {
                        self.db.cancel_upload(file)?;
                        self.notify(json!({"event":"upload_failed"}))?;
                    }
                } else if op == "commit" {
                    anyhow::bail!("no upload");
                } else {
                    self.notify(json!({"event":"upload_failed"}))?;
                }
                self.updated.push(0);
                self.notify(self.db.library()?)?;
                self.notify(json!({"event":"transferred"}))?;
            }
            "calculation" => {
                let view=execution::receipt(&self.db.db,self.db.active,id,arg.parse().unwrap_or(1))
                    .unwrap_or_else(|_|json!({"event":"preview","text":"当前无法查看计算记录，原资料或对话可能已移除。"}));
                self.notify(view)?;
            }
            "forget_statement" => {
                let entry: i64 = arg.parse()?;
                let message = match personal::forget(&self.db.db, self.db.active, id, entry) {
                    Ok(rooms) => {
                        self.notify_memory_change(self.db.active, rooms);
                        self.updated.push(self.db.active);
                        "已忘掉这句原话，原对话保留。"
                    }
                    Err(_) => "这条记忆已变化，请重新查看依据。",
                };
                self.history(true)?;
                self.notify(json!({"event":"memory_result","text":message}))?;
            }
            "trace" => {
                let view =
                    recall::evidence(&self.db.db, self.db.active, id, arg.parse().unwrap_or(1))
                        .unwrap_or_else(
                            |_| json!({"event":"preview","text":"原对话已移除或已不在当前范围。"}),
                        );
                self.notify(view)?;
            }
            "preview" => {
                let view=self.db.open_reference(id,arg).unwrap_or_else(|_| {
                    json!({"event":"preview","text":"无法打开引用。资料可能已移除或不属于当前对话。"})
                });
                self.notify(view)?;
            }
            "listen" => {
                let out = self.views[&client]
                    .out
                    .as_ref()
                    .context("client disconnected")?
                    .clone();
                let token = v["request"].as_u64();
                let seconds = arg.parse::<u32>()?;
                let path = Path::new(self.db.db.path().context("database")?).to_owned();
                let allowed = media::playable(&self.db.db, id)?
                    && self.db.preview(id, "1").is_ok_and(|p| p["audio"] == true);
                std::thread::spawn(move || {
                    let data = if allowed {
                        media::clip(path, id, seconds)
                            .ok()
                            .map(|b| STANDARD.encode(b))
                    } else {
                        None
                    };
                    let _ =
                        out.send(json!({"event":"clip","request":token,"data":data}).to_string());
                });
            }
            _ => bail!("operation"),
        }
        Ok(())
    }
    // Other threads can stream even while an RPC on the foreground thread is pending.
    fn document_changed(&mut self, doc: i64, acknowledged: Option<usize>) -> Result<()> {
        let mut q = self
            .db
            .db
            .prepare_cached("SELECT DISTINCT entry FROM document_views WHERE doc=?")?;
        for room in q.query_map([doc], |r| r.get::<_, i64>(0))? {
            let room = room?;
            if !self.updated.contains(&room) {
                self.updated.push(room)
            }
            for (_, view) in self.views.iter_mut().filter(|(id, v)| {
                Some(**id) != acknowledged && v.active == room && !v.device.is_empty()
            }) {
                view.deliver(json!({"event":"document_changed","room":room,"doc":doc}).to_string());
            }
        }
        Ok(())
    }
    fn routes_changed(&mut self, room: i64) {
        if !self.updated.contains(&room) {
            self.updated.push(room);
        }
        for view in self
            .views
            .values_mut()
            .filter(|p| !p.device.is_empty() && (p.active == room || p.active == 0 || room == 0))
        {
            view.deliver(
                json!({"event":"routes_changed","room":view.active,"project":view.project})
                    .to_string(),
            );
        }
    }
    fn progress(&mut self, m: Value) -> Result<()> {
        if m["method"] == "account/updated" {
            // A changed account must be verified before the next turn.
            if m["params"]["authMode"] != "chatgpt" {
                self.online = false;
                self.live.clear();
            }
            return Ok(());
        }
        if m["method"] == "item/tool/call" {
            let p = &m["params"];
            if matches!(
                p["tool"].as_str(),
                Some(
                    "plan_route" | "study_guide" | "method_book" | "check_changes" | "shared_draft"
                )
            ) {
                let job = p["threadId"]
                    .as_str()
                    .and_then(|id| self.jobs.get(id))
                    .filter(|g| p["turnId"] == g.turn && g.stop.is_none())
                    .map(|g| (g.room, g.seq));
                let tool = p["tool"].as_str();
                let answer = job.and_then(|(room, seq)| {
                    let args = &p["arguments"];
                    let db = &self.db.db;
                    match tool {
                        Some("check_changes") => changes::call(db, room, seq, args).ok(),
                        Some("method_book") => methods::call(db, room, seq, args).ok(),
                        Some("shared_draft") => documents::call(db, room, seq, args).ok(),
                        Some("study_guide") => {
                            let mut args = args.clone();
                            args.as_object_mut()?
                                .insert("action".into(), json!("guide"));
                            routes::call(db, room, seq, &args).ok()
                        }
                        _ => routes::call(db, room, seq, args).ok(),
                    }
                });
                let refused = answer
                    .as_ref()
                    .is_some_and(|v| v["blocked"] == true && v["recorded"] == false);
                if let Some((room, _)) = job
                    && refused
                {
                    self.updated.push(room);
                } else if let Some((room, seq)) = job
                    && answer.is_some()
                    && tool != Some("check_changes")
                {
                    self.stage(
                        seq,
                        match tool {
                            Some("method_book") => "method",
                            Some("study_guide" | "shared_draft") => "guide",
                            _ => "route",
                        },
                        None,
                    )?;
                    if tool == Some("shared_draft") {
                        if matches!(
                            p["arguments"]["action"].as_str(),
                            Some("create" | "update" | "publish" | "wait" | "use")
                        ) && let Some(doc) = answer.as_ref().and_then(|a| a["doc"].as_i64())
                        {
                            self.document_changed(doc, None)?;
                        }
                    } else if !matches!(p["arguments"]["action"].as_str(), Some("trials" | "read"))
                    {
                        self.routes_changed(room);
                    }
                }
                let ok = answer.is_some() && !refused;
                let body=answer.map(|value|value.to_string()).unwrap_or_else(||
                    match tool {
                        Some("check_changes") => "Unavailable. Do not infer the source or resume a blocked step.",
                        Some("shared_draft") => "No change. List and read the correct revision and targeted parts. Check changes, scope, size, and current user request. Never assume publication.",
                        Some("study_guide")=>"No book saved. Use text-indexed materials and valid part numbers, quote only the current prompt, keep questions distinct, or split long material into named volumes with first/last.",
                        Some("method_book")=>"No change. Check the source and current scope. Read before use. Only owners enable a trial. Candidates can be inspected without using them.",
                        _=>"No record or external action. Check fields, scope, changes and existing evidence."}.into());
                return send(
                    &mut self.model,
                    json!({"id":m["id"],"result":{"success":ok,"contentItems":[{"type":"inputText","text":body}]}}),
                );
            }
            if p["tool"] == "personal_memory" {
                let result = p["threadId"]
                    .as_str()
                    .and_then(|id| self.jobs.get_mut(id))
                    .filter(|job| p["turnId"] == job.turn && job.stop.is_none())
                    .and_then(|job| {
                        job.personal
                            .call(&self.db.db, job.room, job.seq, &p["arguments"])
                            .ok()
                    });
                let ok = result.is_some();
                if let Some(job) = p["threadId"].as_str().and_then(|id| self.jobs.get(id))
                    && p["turnId"] == job.turn
                    && job.stop.is_none()
                {
                    self.stage(
                        job.seq,
                        if ok { "memory" } else { "memory_unavailable" },
                        None,
                    )?;
                }
                let body=result.map(|v|v.to_string()).unwrap_or_else(||
                    "Unavailable. Do not claim a save. Use only a short, safe standalone sentence from this user's latest message. Search before correcting.".into());
                return send(
                    &mut self.model,
                    json!({"id":m["id"],"result":{"success":ok,
                    "contentItems":[{"type":"inputText","text":body}]}}),
                );
            }
            if p["tool"] == "isolated_window" {
                return self.window_tool(&m);
            }
            if p["tool"] == "engineering_trial" {
                let answer=p["threadId"].as_str().and_then(|id|self.jobs.get(id))
                    .filter(|j|p["turnId"]==j.turn && j.stop.is_none())
                    .and_then(|j|execution::bench::propose(&self.db.db,&self.runs.workers,j.room,j.seq,&p["arguments"]).ok())
                    .unwrap_or_else(||json!({"ok":false,"error":"No proposal saved. Check the engineering tool, single-file source and current turn. Do not attempt another execution path."}));
                return send(
                    &mut self.model,
                    execution::response(m["id"].clone(), Ok(answer)),
                );
            }
            if p["tool"] == "experiment" {
                let answer=p["threadId"].as_str().and_then(|id|self.jobs.get(id))
                  .filter(|j|p["turnId"]==j.turn && j.stop.is_none())
                  .and_then(|j|execution::lab::propose(&self.db.db,j.room,j.seq,&m).ok())
                  .unwrap_or_else(||json!({"ok":false,"error":"No proposal saved. Check the experiment format, input IDs and device choice. For a fixed machine do not use automatic assignment."}));
                return send(
                    &mut self.model,
                    execution::response(m["id"].clone(), Ok(answer)),
                );
            }
            if p["tool"] == "compute"
                && let Some(job) = p["threadId"].as_str().and_then(|id| self.jobs.get(id))
                && p["turnId"] == job.turn
                && job.stop.is_none()
            {
                let (room, seq) = (job.room, job.seq);
                match self.runs.submit(&self.db.db, room, seq, &m) {
                    Ok(None) => {
                        self.stage(seq, "compute", None)?;
                        recall::record(&self.db.db, seq, "compute")?;
                        diagnostics::record("compute_started", None, Some(seq), None, None);
                        return Ok(());
                    }
                    Ok(Some(result)) => {
                        self.stage(
                            seq,
                            if result["result"]["success"] == true {
                                "compute_read"
                            } else {
                                "compute_unconfirmed"
                            },
                            None,
                        )?;
                        return send(&mut self.model, result);
                    }
                    Err(e) => {
                        self.stage(seq, "compute_unconfirmed", None)?;
                        return send(
                            &mut self.model,
                            execution::response(m["id"].clone(), Err(e)),
                        );
                    }
                }
            }
            let result = if let Some(job) = p["threadId"].as_str().and_then(|id| self.jobs.get(id))
                && p["turnId"] == job.turn
                && job.stop.is_none()
                && matches!(p["tool"].as_str(), Some("read_material" | "read_history"))
            {
                let (room, seq) = (job.room, job.seq);
                let memory = p["tool"] == "read_history";
                let kind = if memory { "history" } else { "material" };
                self.stage(seq, kind, None)?;
                let output = if memory {
                    recall::read(&self.db.db, room, seq, &p["arguments"]).ok()
                } else {
                    self.db.read_for_turn(room, &p["arguments"], Some(seq)).ok()
                };
                if let Some(items) = &output {
                    recall::record(&self.db.db, seq, kind)?;
                    diagnostics::record(
                        if memory {
                            "history_read"
                        } else {
                            "material_read"
                        },
                        None,
                        Some(seq),
                        None,
                        None,
                    );
                    if !memory {
                        let chars = items
                            .iter()
                            .filter_map(|item| item["text"].as_str())
                            .map(|s| s.chars().count())
                            .sum::<usize>();
                        self.db.db.execute(
                            "INSERT INTO material_reads(turn,chars) VALUES(?1,?2)",
                            params![seq, chars as i64],
                        )?;
                    }
                } else {
                    diagnostics::record("read_unavailable", None, Some(seq), None, None);
                }
                self.stage(
                    seq,
                    match (memory, output.is_some()) {
                        (true, true) => "history_read",
                        (false, true) => "material_read",
                        (true, false) => "history_unavailable",
                        (false, false) => "material_unavailable",
                    },
                    None,
                )?;
                output
            } else {
                None
            };
            let ok = result.is_some();
            let items = result.unwrap_or_else(|| {
                vec![json!({"type":"inputText","text":"Unavailable in this conversation."})]
            });
            return send(
                &mut self.model,
                json!({"id":m["id"],"result":{"success":ok,"contentItems":items}}),
            );
        }
        if m.get("id").is_some() && m.get("method").is_some() {
            return send(
                &mut self.model,
                json!({"id":m["id"],"error":{"code":-32601,"message":"unsupported"}}),
            );
        }
        if m.get("error").is_some()
            && let Some(g) = self
                .jobs
                .values_mut()
                .find(|g| g.stop.is_some_and(|n| m["id"] == n))
        {
            g.stop = None;
            let room = g.room;
            let seq = g.seq;
            self.stage(seq, "stop_failed", None)?;
            self.stream(room, json!({"event":"stop_failed","room":room}));
            return Ok(());
        }
        let p = &m["params"];
        let Some(id) = p["threadId"].as_str() else {
            return Ok(());
        };
        let Some(g) = self.jobs.get_mut(id) else {
            return Ok(());
        };
        let room = g.room;
        let seq = g.seq;
        match m["method"].as_str() {
            Some("turn/plan/updated") if p["turnId"] == g.turn && g.stop.is_none() => {
                if let Some(counts) = progress::plan(p) {
                    self.stage(seq, "plan", Some(counts))?;
                }
            }
            Some("error")
                if p["turnId"] == g.turn && p["willRetry"] == true && g.stop.is_none() =>
            {
                self.stage(seq, "retry", None)?;
            }
            Some("item/started") if p["turnId"] == g.turn && p["item"]["type"] == "webSearch" => {
                let _ = self.db.db.execute(
                    "UPDATE quota_calls SET category='search' WHERE ticket=?",
                    [format!("turn/{seq}")],
                );
                self.stage(seq, "web", None)?;
                diagnostics::record("web_started", None, Some(seq), None, None);
            }
            Some("item/completed") if p["turnId"] == g.turn && p["item"]["type"] == "webSearch" => {
                recall::record(&self.db.db, g.seq, "web")?;
                diagnostics::record("web_completed", None, Some(g.seq), None, None);
                self.stage(seq, "web_done", None)?;
            }
            Some("thread/tokenUsage/updated") if p["turnId"] == g.turn => {
                // Diagnostics cannot interrupt a reply.
                let _ = progress::usage::record(&self.db.db, room, seq, id, &p["tokenUsage"]);
                let tag = progress::trace(&self.db.db, seq);
                for (event, field) in [("usage_snapshot", "total"), ("last_call", "last")] {
                    diagnostics::tagged(
                        event,
                        tag.as_deref(),
                        Some(seq),
                        None,
                        p["tokenUsage"][field]["totalTokens"].as_u64(),
                    );
                }
            }
            Some("item/completed")
                if p["turnId"] == g.turn
                    && p["item"]["type"] == "agentMessage"
                    && p["item"]["phase"] == "final_answer" =>
            {
                if let Some(answer) = p["item"]["text"].as_str()
                    && !answer.is_empty()
                    && g.body != answer
                {
                    g.body = answer.to_owned();
                    self.stream(room, json!({"event":"final","room":room,"text":answer}));
                }
            }
            Some("item/agentMessage/delta") if p["turnId"] == g.turn => {
                let delta = p["delta"].as_str().context("delta")?;
                g.body.push_str(delta);
                if g.saved
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(750))
                {
                    self.db.checkpoint(g.seq, &g.body)?;
                    g.saved = Some(Instant::now());
                }
                if !g.writing && g.stop.is_none() && !delta.is_empty() {
                    self.stage(seq, "reply", None)?;
                }
                self.stream(room, json!({"event":"delta","room":room,"text":delta}));
            }
            Some("turn/completed") if p["turn"]["id"] == g.turn => {
                let state = match p["turn"]["status"].as_str() {
                    Some("completed") if !g.body.trim().is_empty() => "complete",
                    Some("interrupted") => "interrupted",
                    _ => "failed",
                };
                self.runs.cancel(g.seq);
                // An exported file may be indexed as the reply arrives. Reserve
                // the write before reading changes, so a WAL snapshot upgrade
                // cannot abort the session between validation and completion.
                let tx = store::immediate(&self.db.db)?;
                if state == "failed"
                    && let Some(reason) = progress::reason(&p["turn"]["error"]["codexErrorInfo"])
                {
                    if reason == "login_required" {
                        self.online = false;
                        self.live.clear();
                    }
                    progress::record(&tx, g.seq, g.started, reason, None)?;
                }
                let valid = changes::check(&tx, g.seq, false)?;
                if !valid {
                    tx.execute("UPDATE change_steps SET late=1 WHERE turn=?", [g.seq])?;
                    tx.execute("DELETE FROM bindings WHERE room=?", [g.room])?;
                }
                progress::record(&tx, g.seq, g.started, state, None)?;
                self.db.finish(g.seq, &g.body, state)?;
                let changed = valid && state == "complete" && g.personal.changes();
                let seq = g.seq;
                if changed {
                    g.personal.commit(&tx, seq)?;
                }
                tx.commit()?;
                self.jobs.remove(id);
                if self.db.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM method_turns WHERE turn=?1)
                     OR EXISTS(SELECT 1 FROM route_notes WHERE turn=?1)
                     OR EXISTS(SELECT 1 FROM route_notes n JOIN method_defs m ON n.id=m.note WHERE n.room=?2)",
                    [seq,room],
                    |r| r.get::<_, bool>(0),
                )? {
                    self.routes_changed(room);
                }
                if changed {
                    self.memory_changed(room, seq)?;
                }
                if !self.updated.contains(&room) {
                    self.updated.push(room);
                }
                if self.chain.remove(&seq) && state == "complete" && valid {
                    self.advance.push(room);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    if std::env::args_os().nth(1).is_some_and(|v| v == "--setup") {
        return setup::run();
    }
    if std::env::args_os().nth(1).is_some_and(|v| v == "--version") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if cfg!(target_os = "linux")
        && std::env::args_os().nth(1).is_some_and(|arg| {
            arg == "--serve" || arg == "--listen" || arg == "--executor" || arg == "--stdio"
        })
    {
        // Self-tests run before accepting connections, never in a live turn.
        execution::bench::advertised();
    }
    transport::main()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_indexer_does_not_disconnect_a_completing_turn() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Session::new(Store::open(dir.path())?, mpsc::channel().1);
        let seq = s.db.begin("thread", "再算一下")?;
        s.jobs.insert(
            "thread".into(),
            Generation {
                personal: Default::default(),
                room: s.db.active,
                seq,
                turn: "turn".into(),
                started: Instant::now(),
                writing: false,
                saved: None,
                body: "合计 454".into(),
                stop: None,
            },
        );
        store::competing_writer(&mut s.db.db)?;
        s.progress(json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","status":"completed"}}}))?;
        assert!(s.jobs.is_empty());
        let reply = &s.db.recent(1)?[0];
        assert_eq!(reply["state"], "complete");
        assert_eq!(reply["reply"], "合计 454");
        assert_eq!(
            s.db.db.query_row(
                "SELECT count(*) FROM task_steps WHERE turn=? AND kind='complete'",
                [seq],
                |row| row.get::<_, i64>(0)
            )?,
            1
        );
        Ok(())
    }

    #[test]
    fn concurrent_indexer_does_not_hide_material_or_lose_its_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = Store::open(dir.path())?;
        s.project_select(-1, "里程")?;
        let file = s.upload("里程.csv", true)?;
        let data = b"173\n281\n";
        s.append(file, data)?;
        s.finish_upload(file, data.len() as i64)?;
        ingest::build(&s.db, file)?;
        let seq = s.begin("thread", "合计一下")?;
        store::competing_writer(&mut s.db)?;
        let items = s.read_for_turn(s.active, &json!({"asset":file,"part":1}), Some(seq))?;
        let text = items[0]["text"].as_str().unwrap();
        assert!(text.contains("173") && text.contains("281"));
        assert_eq!(s.db.query_row(
            "SELECT count(*) FROM material_spans WHERE turn=? AND asset=? AND first=1 AND last=2",
            [seq, file], |row| row.get::<_, i64>(0))?, 1);
        Ok(())
    }

    #[test]
    fn no_model_rejects_only_the_new_request_without_rpc_or_dequeue() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(Store::open(dir.path())?, rx);
        let turn = s.db.begin("first", "previous")?;
        s.db.finish(turn, "answer", "complete")?;
        let room = s.db.active;
        s.model_closed = true;
        s.db.db
            .execute("INSERT INTO waiting(room,body) VALUES(?,'next')", [room])?;
        s.db.db
            .execute("INSERT INTO actions VALUES('previous-key',?)", [room])?;
        let (out, answers) = mpsc::sync_channel(64);
        tx.send(Event::Join(1, out)).unwrap();
        for v in [
            json!({"op":"attach","device":"a","id":room}),
            json!({"op":"send","id":room,"text":"new","key":"fresh-key"}),
            json!({"op":"send","id":room,"text":"new","key":"previous-key"}),
            json!({"op":"continue_queue","id":room}),
        ] {
            tx.send(Event::Ui(1, v)).unwrap();
        }
        drop(tx);
        s.serve(dir.path())?;
        let events = answers
            .try_iter()
            .map(|line| serde_json::from_str::<Value>(&line))
            .collect::<serde_json::Result<Vec<_>>>()?;
        assert_eq!(s.seq, 0);
        assert!(
            events
                .iter()
                .any(|v| v["event"] == "ready" && v["modelClosed"] == true)
        );
        assert!(
            events
                .iter()
                .any(|v| v["event"] == "notice" && v["rejected"] == "fresh-key")
        );
        assert!(!events.iter().any(|v| v["rejected"] == "previous-key"));
        assert_eq!(
            s.db.db
                .query_row("SELECT count(*) FROM waiting", [], |r| r.get::<_, i64>(0))?,
            1
        );
        assert_eq!(
            s.db.db
                .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))?,
            1
        );
        Ok(())
    }
    #[test]
    fn progress_survives_device_handoff_and_ignores_stale_items() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(Store::open(dir.path())?, rx);
        let seq = s.db.begin("thread", "private question")?;
        let room = s.db.active;
        let start = Instant::now();
        progress::record(&s.db.db, seq, start, "start", None)?;
        s.jobs.insert(
            "thread".into(),
            Generation {
                personal: Default::default(),
                room,
                seq,
                turn: "active".into(),
                started: start,
                writing: false,
                saved: None,
                body: String::new(),
                stop: None,
            },
        );
        let (first, _a) = mpsc::sync_channel(64);
        let (second, b) = mpsc::sync_channel(64);
        let attach = json!({"op":"attach","device":"paired","id":room});
        tx.send(Event::Join(1, first)).unwrap();
        tx.send(Event::Ui(1, attach.clone())).unwrap();
        for step in [
            json!({"method":"turn/plan/updated","params":{"threadId":"thread","turnId":"active","plan":[{"step":"private name","status":"pending"}]}}),
            json!({"method":"item/started","params":{"threadId":"thread","turnId":"active","item":{"type":"webSearch","query":"private query"}}}),
            json!({"method":"item/completed","params":{"threadId":"thread","turnId":"other","item":{"type":"webSearch"}}}),
        ] {
            tx.send(Event::Model(step)).unwrap();
        }
        tx.send(Event::Leave(1)).unwrap();
        tx.send(Event::Join(2, second)).unwrap();
        tx.send(Event::Ui(2, attach)).unwrap();
        tx.send(Event::Ui(2, json!({"op":"progress","id":seq})))
            .unwrap();
        for delta in ["answer", " still", " coming"] {
            tx.send(Event::Model(json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"active","delta":delta}}))).unwrap();
        }
        tx.send(Event::Model(json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"active","status":"interrupted"}}}))).unwrap();
        tx.send(Event::Ui(2, json!({"op":"progress","id":seq})))
            .unwrap();
        drop(tx);
        s.serve(dir.path())?;
        let events = b
            .try_iter()
            .map(|line| serde_json::from_str::<Value>(&line))
            .collect::<serde_json::Result<Vec<_>>>()?;
        assert!(
            events
                .iter()
                .any(|v| v["event"] == "history" && v["stage"]["kind"] == "web")
        );
        let panels = events
            .iter()
            .filter(|v| v["event"] == "progress")
            .collect::<Vec<_>>();
        assert_eq!(panels.len(), 2);
        assert_eq!(panels[0]["steps"][0]["kind"], "web");
        assert_eq!(panels[0]["steps"][1]["total"], 1);
        assert!(!panels[0].to_string().contains("private"));
        assert_eq!(panels[1]["state"], "interrupted");
        assert_eq!(panels[1]["steps"].as_array().unwrap().len(), 5);
        assert_eq!(panels[1]["steps"][1]["kind"], "reply");
        Ok(())
    }
    #[test]
    fn revocation_closes_views_and_survives_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for restart in [false, true] {
            let (tx, rx) = mpsc::channel();
            let mut session = Session::new(Store::open(dir.path())?, rx);
            let mut responses = Vec::new();
            for (id, request) in [
                (1, json!({"op":"attach","device":"mobile"})),
                (2, json!({"op":"--revoke","device":"mobile"})),
                (3, json!({"op":"attach","device":"mobile"})),
                (4, json!({"op":"attach","device":"other"})),
                (5, json!({"op":"--restore-device","device":"mobile"})),
                (6, json!({"op":"attach","device":"mobile"})),
            ] {
                let (out, lines) = mpsc::sync_channel(32);
                responses.push(lines);
                if restart && id == 2 {
                    continue;
                }
                if !restart && id >= 5 {
                    break;
                }
                tx.send(Event::Join(id, out))?;
                tx.send(Event::Ui(id, request))?;
            }
            drop(tx);
            session.serve(dir.path())?;
            let events = |i: usize| {
                responses[i - 1]
                    .try_iter()
                    .map(|line| {
                        serde_json::from_str::<Value>(&line).unwrap()["event"]
                            .as_str()
                            .unwrap()
                            .to_owned()
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(events(1).last().unwrap(), "revoked");
            assert_eq!(events(3), ["revoked"]);
            assert!(events(4).iter().any(|s| s == "ready"));
            if restart {
                assert!(events(6).iter().any(|s| s == "ready"));
            }
        }
        Ok(())
    }

    #[test]
    fn resume_opens_the_local_paragraph_without_rolling_back_another_reader() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(Store::open(dir.path())?, rx);
        for i in 0..64 {
            let seq = s.db.begin("thread", &format!("question {i}"))?;
            s.db.finish(seq, "answer", "complete")?;
        }
        let room = s.db.active;
        s.db.db
            .execute("INSERT INTO reading VALUES(?1,80,30,'60/0',0.25)", [room])?;
        let mut outputs = Vec::new();
        let local = json!({"id":room,"bookmark":144,"anchor":"4/0","ratio":0.75});
        let mut offline = local.clone();
        offline["base"] = json!({"bookmark":12,"anchor":"3/0","ratio":0.1});
        let mut uncontested = local.clone();
        uncontested["base"] = json!({"bookmark":80,"anchor":"60/0","ratio":0.25});
        for (i, resume) in [
            local.clone(),
            offline,
            Value::Null,
            json!({"id":room+1,"bookmark":0,"anchor":"4/0","ratio":0.5}),
            json!({"id":room,"bookmark":0,"anchor":"9999/0","ratio":0.5}),
            uncontested,
            Value::Null,
            json!({"id":room,"bookmark":-1,"anchor":"","ratio":0}),
        ]
        .into_iter()
        .enumerate()
        {
            let (out, events) = mpsc::sync_channel(32);
            outputs.push(events);
            tx.send(Event::Join(i + 1, out)).unwrap();
            tx.send(Event::Ui(
                i + 1,
                json!({"op":"attach","device":format!("reader-{i}"),
                "id":room,"resume":resume}),
            ))
            .unwrap();
            tx.send(Event::Leave(i + 1)).unwrap();
        }
        drop(tx);
        s.serve(dir.path())?;
        let history = outputs
            .into_iter()
            .map(|events| {
                events
                    .try_iter()
                    .map(|line| serde_json::from_str::<Value>(&line).unwrap())
                    .find(|v| v["event"] == "history")
                    .unwrap()
            })
            .collect::<Vec<_>>();
        for i in [0, 1, 5, 6] {
            let h = &history[i];
            assert_eq!(h["anchor"], "4/0");
            assert_eq!(h["ratio"], 0.75);
            assert_eq!(h["newer"], true);
            assert!(h["turns"].as_array().unwrap().iter().any(|t| t["seq"] == 4));
        }
        for i in [2, 3, 4] {
            assert_eq!(history[i]["anchor"], "60/0");
            assert_eq!(history[i]["newer"], false);
        }
        assert_eq!(history[7]["bookmark"].as_f64(), Some(-1.));
        assert_eq!(history[7]["newer"], false);
        Ok(())
    }

    #[test]
    fn reattaching_a_new_chat_returns_the_original_destination_without_replay() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(Store::open(dir.path())?, rx);
        s.db.begin("example", "only once")?;
        let room = s.db.active;
        s.db.db
            .execute("INSERT INTO actions VALUES('sent',?1)", [room])?;
        let (out, events) = mpsc::sync_channel(64);
        tx.send(Event::Join(1, out)).unwrap();
        tx.send(Event::Ui(
            1,
            json!({"op":"attach","device":"mobile","id":0,"pending":"sent"}),
        ))
        .unwrap();
        drop(tx);
        s.serve(dir.path())?;
        let events = events
            .try_iter()
            .map(|line| serde_json::from_str::<Value>(&line))
            .collect::<serde_json::Result<Vec<_>>>()?;
        let accepted = events
            .iter()
            .position(|v| v["event"] == "accepted")
            .unwrap();
        assert_eq!(events[accepted]["destination"], room);
        assert!(
            events[accepted + 1..]
                .iter()
                .any(|v| v["event"] == "history" && v["active"] == room)
        );
        assert_eq!(
            s.db.db
                .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))?,
            1
        );
        Ok(())
    }

    #[test]
    fn disconnect_and_stale_controls_do_not_cancel_another_turn() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(Store::open(dir.path())?, rx);
        let seq = s.db.begin("thread", "first")?;
        let room = s.db.active;
        s.jobs.insert(
            "thread".into(),
            Generation {
                personal: Default::default(),
                room,
                seq,
                turn: "active".into(),
                started: Instant::now(),
                writing: false,
                saved: None,
                body: String::new(),
                stop: None,
            },
        );
        let (first, _a) = mpsc::sync_channel(32);
        let (second, b) = mpsc::sync_channel(64);
        for (id, out) in [(1, first), (2, second)] {
            tx.send(Event::Join(id, out)).unwrap();
            tx.send(Event::Ui(
                id,
                json!({"op":"attach","device":id.to_string(),"id":room}),
            ))
            .unwrap();
        }
        tx.send(Event::Leave(1)).unwrap();
        tx.send(Event::Ui(
            2,
            json!({"op":"stop","id":room,"generation":seq+1}),
        ))
        .unwrap();
        tx.send(Event::Ui(
            2,
            json!({"op":"bookmark","id":room,"offset":640,"anchor":"1/0","ratio":0.5}),
        ))
        .unwrap();
        let q = json!({"op":"queue","id":room,"generation":seq,"key":"once","text":"second"});
        for _ in 0..2 {
            tx.send(Event::Ui(2, q.clone())).unwrap();
        }
        tx.send(Event::Leave(2)).unwrap();
        tx.send(Event::Join(3, mpsc::sync_channel(1).0)).unwrap();
        tx.send(Event::Ui(
            3,
            json!({"op":"attach","device":"gone","id":room}),
        ))
        .unwrap();
        tx.send(Event::Model(json!({"method":"item/agentMessage/delta","params":{"threadId":"thread","turnId":"active","delta":"after close"}}))).unwrap();
        drop(tx);
        s.serve(dir.path())?;
        let events = b
            .try_iter()
            .map(|line| serde_json::from_str::<Value>(&line))
            .collect::<serde_json::Result<Vec<_>>>()?;
        assert_eq!(
            events
                .iter()
                .filter(|e| e["event"] == "accepted"
                    && e["destination"] == room
                    && e["replay"] != true)
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| e["event"] == "accepted"
                    && e["key"] == "once"
                    && e["replay"] == true
                    && e["status"] == "queued")
                .count(),
            1
        );
        assert!(events.iter().any(|e| e["event"] == "notice"));
        assert_eq!(
            s.db.db.query_row(
                "SELECT offset,anchor,ratio FROM reading WHERE room=?1",
                [room],
                |r| Ok((
                    r.get::<_, f64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?
                ))
            )?,
            (-1., String::new(), 0.)
        );
        assert_eq!(s.jobs["thread"].body, "after close");
        assert!(s.jobs["thread"].stop.is_none());
        assert_eq!(
            s.db.db
                .query_row("SELECT count(*) FROM waiting", [], |r| r.get::<_, i64>(0))?,
            1
        );
        Ok(())
    }

    #[test]
    fn interleaved_replies_survive_other_rpc() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(Store::open(dir.path())?, rx);
        for thread in ["a", "b"] {
            s.db.manage("open", 0, "")?;
            let seq = s.db.begin(thread, thread)?;
            s.jobs.insert(
                thread.into(),
                Generation {
                    personal: Default::default(),
                    room: s.db.active,
                    seq,
                    turn: thread.into(),
                    started: Instant::now(),
                    writing: false,
                    saved: None,
                    body: String::new(),
                    stop: None,
                },
            );
        }
        for (id, turn, delta) in [
            ("a", "a", "first"),
            ("b", "a", "stale"),
            ("b", "b", "second"),
        ] {
            tx.send(Event::Model(json!({"method":"item/agentMessage/delta","params":{"turnId":turn,"threadId":id,"delta":delta}}))).unwrap();
        }
        tx.send(Event::Model(json!({"id":1,"result":{}}))).unwrap();
        s.rpc("test", json!({}))?;
        for id in ["b", "a"] {
            s.progress(json!({"method":"turn/completed","params":{"threadId":id,"turn":{"id":id,"status":"completed"}}}))?;
        }
        assert_eq!(s.db.recent(1)?[0]["reply"], "second");
        s.db.manage("open", 1, "")?;
        assert_eq!(s.db.recent(1)?[0]["reply"], "first");
        Ok(())
    }
}
