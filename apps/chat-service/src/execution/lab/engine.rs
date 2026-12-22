use super::*;
use crate::execution::{self, Destination, Task, remote, sandbox};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const MAX_REPORT: u64 = 1024 * 1024;

#[derive(Default)]
pub struct Runner {
    live: Vec<Trial>,
    next: Option<Instant>,
}
struct Trial {
    id: i64,
    experiment: i64,
    step: i64,
    project: i64,
    plan: Value,
    background: bool,
    cancel: Arc<AtomicBool>,
    recv: mpsc::Receiver<(Instant, Result<(bool, String)>)>,
    start: Instant,
    reason: Option<&'static str>,
}
impl Drop for Trial {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn active_run(db: &Connection, id: i64) -> Result<bool> {
    let exp = db
        .query_row(
            "SELECT a.experiment,a.turn FROM lab_active a WHERE a.id=?1 AND NOT EXISTS(
       SELECT 1 FROM run_routes rt WHERE rt.run=-a.id AND rt.device!='' AND NOT EXISTS(
         SELECT 1 FROM dispatchable WHERE run=-a.id))",
            [id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    match exp {
        Some((exp, 0)) => {
            Ok(control::source_ok(db, exp)? && crate::changes::automatic_ok(db, exp, false)?)
        }
        Some((_, turn)) => crate::changes::allowed(db, turn, false),
        None => Ok(false),
    }
}
pub(in crate::execution) fn check(db: &Connection, id: i64) -> Result<()> {
    ensure!(id < 0 && active_run(db, -id)?, "experiment closed");
    Ok(())
}

fn run(path: String, job: Task, digests: Vec<(i64, String)>) -> Result<(bool, String)> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let files = tempfile::tempdir()?;
    execution::stage(&db, &job, files.path())?;
    for (id, expected) in digests {
        let mut f = std::fs::File::open(files.path().join(id.to_string()))?;
        let mut sha = Sha256::new();
        let mut buf = [0; 65536];
        loop {
            ensure!(!job.cancelled.load(Ordering::Acquire), "stopped");
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            sha.update(&buf[..n]);
        }
        ensure!(hex(&sha.finalize()) == expected, "input changed");
    }
    job.check(&db)?;
    let result = match &job.destination {
        Destination::Server => match &job.instrument {
            Some(permit) => execution::bench::run(permit, &job.code, &job.cancelled)?,
            None => sandbox::run(&job.code, files.path(), &job.cancelled)?,
        },
        Destination::Selected(seat) => seat.calculate(&job, files)?,
        _ => anyhow::bail!("no slot"),
    };
    job.check(&db)?;
    let mut body = String::new();
    result
        .stream
        .take(MAX_REPORT + 1)
        .read_to_string(&mut body)?;
    ensure!(body.len() <= MAX_REPORT as usize, "too much output");
    Ok((result.ok, body))
}

fn skip(db: &Connection, id: i64, why: &str) -> Result<()> {
    db.execute(
        "UPDATE experiments SET state='paused',reason=?,rev=rev+1 WHERE id=? AND state='queued'",
        params![why, id],
    )?;
    Ok(())
}
type Work = (i64, i64, i64, i64, String, bool, i64, Option<f64>);

// A busy owner of one experiment must not block an unrelated device.
// Keep the chosen machine fixed and leave its experiment in place. Auto
// Python plans still go through schedule(), which evaluates input sizes.
pub(super) fn next_ready(
    db: &Connection,
    foreground: bool,
    local_busy: bool,
    busy: impl Fn(&str) -> bool,
) -> Result<Option<i64>> {
    let mut q = db.prepare_cached(
        "SELECT e.id,e.background,coalesce(json_extract(e.plan,'$.bench.device'),t.device,
                CASE WHEN a.turn IS NULL AND NOT (e.turn=0 AND e.background AND EXISTS(
                    SELECT 1 FROM lab_permitted p WHERE p.experiment=e.id)) THEN '' END),
                (unixepoch()-e.touched NOT BETWEEN 0 AND 30 AND json_extract(e.plan,'$.bench.tool') IS 'serial')
         FROM experiments e LEFT JOIN turn_targets t ON t.turn=e.turn
         LEFT JOIN automatic_turn a ON a.turn=e.turn
         WHERE e.state='queued' AND (e.background=0 OR ?=0)
         AND (e.background=0 OR NOT EXISTS (
             SELECT 1 FROM research_paths p JOIN occupied_research o
             ON o.project=p.project AND o.root=p.root AND o.running WHERE p.experiment=e.id))
         ORDER BY e.background,e.touched,e.id",
    )?;
    let mut rows = q.query([foreground])?;
    let mut waiting = false;
    while let Some(row) = rows.next()? {
        if waiting && row.get::<_, bool>(1)? {
            break;
        }
        let device: Option<String> = row.get(2)?;
        let blocked = match device.as_deref() {
            Some("") => local_busy,
            Some(id) => busy(id),
            None => false,
        };
        if !blocked || row.get::<_, bool>(3)? {
            return Ok(Some(row.get(0)?));
        }
        waiting = true;
    }
    Ok(None)
}

fn start(
    db: &Connection,
    hub: &remote::Registry,
    foreground: bool,
    local_busy: bool,
    local_idle: fn() -> bool,
) -> Result<Option<Trial>> {
    let Some(id) = next_ready(db, foreground, local_busy, |id| {
        hub.state(id) == (true, true)
    })?
    else {
        return Ok(None);
    };
    let row = db
        .query_row(
            "SELECT e.id,e.project,e.turn,coalesce(t.room,0),e.plan,e.background,e.completed,e.best
        FROM experiments e LEFT JOIN turns t ON t.seq=e.turn
        WHERE e.id=? AND e.state='queued'",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((experiment, project, turn, room, raw, background, completed, best)): Option<Work> =
        row
    else {
        return Ok(None);
    };
    if background && !active(db, project) {
        skip(db, experiment, "主动实验已关闭")?;
        return Ok(None);
    }
    let plan: Value = serde_json::from_str(&raw)?;
    if turn == 0 && !control::source_ok(db, experiment)? {
        skip(db, experiment, "原始依据已不可用，请核对后再继续")?;
        return Ok(None);
    }
    if turn == 0 && !crate::changes::automatic_ok(db, experiment, true)? {
        return Ok(None);
    }
    if !crate::changes::check(db, turn, plan["bench"]["tool"] == "serial")? {
        skip(db, experiment, "依据有变动，已暂停。请回原对话查看更正")?;
        return Ok(None);
    }
    let inputs = plan::validate(&plan, background)?;
    let instrument = plan.get("bench").cloned();
    if instrument.as_ref().is_some_and(|v| v["tool"] == "serial")
        && db.query_row(
            "SELECT unixepoch()-touched NOT BETWEEN 0 AND 30 FROM experiments WHERE id=?",
            [experiment],
            |r| r.get::<_, bool>(0),
        )?
    {
        skip(
            db,
            experiment,
            "排队超过 30 秒，串口未打开。请重新核对后批准。",
        )?;
        return Ok(None);
    }
    let step = completed + 1;
    let last: Value = if completed == 0 {
        Value::Null
    } else {
        let carry: String = db.query_row(
            "SELECT carry FROM trials WHERE experiment=? AND step=? AND state='ok'",
            [experiment, completed],
            |r| r.get(0),
        )?;
        serde_json::from_str(&carry)?
    };
    let code = plan::program(&plan, step, &last, best)?;
    let target = if turn == 0 && background {
        let permits = db
            .prepare_cached("SELECT ticket FROM lab_permitted WHERE experiment=? ORDER BY ticket")?
            .query_map([experiment], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        (!permits.is_empty()).then_some(Target::Auto(permits))
    } else {
        Target::for_turn(db, turn)?
    };
    let mut digests = vec![];
    let mut bytes = 0u64;
    for id in &inputs {
        let Some((len,hash))=db.query_row("SELECT l.bytes,l.digest FROM lab_inputs l JOIN uploads u ON l.asset=u.asset AND l.digest=u.digest
             WHERE l.experiment=? AND l.asset=?", [experiment,*id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional()? else{
            skip(db,experiment,"输入已变更，请重新提出实验")?;return Ok(None)
        };
        let len = u64::try_from(len)?;
        if execution::input_len(db, room, *id).ok() != Some(len) {
            skip(db, experiment, "输入已不可用")?;
            return Ok(None);
        }
        digests.push((*id, hash));
        bytes = bytes.saturating_add(len);
    }
    let path = db.path().context("experiment store")?.to_owned();
    if !space::ready(&path, bytes) {
        skip(db, experiment, "主服务存储不足，已有记录保留")?;
        return Ok(None);
    }
    // A busy host should not be used as a fallback for an idle, approved
    // remote worker. Keep local-only work queued until the host is idle.
    let local_busy = local_busy || background && execution::available() && !local_idle();
    if local_busy && target.is_none() && instrument.is_none() {
        return Ok(None);
    }
    if let Some(Target::Pinned { device, .. }) = &target
        && hub.state(device) == (true, true)
    {
        return Ok(None);
    }
    let tx = db.unchecked_transaction()?;
    ensure!(tx.execute("UPDATE experiments SET state='running',rev=rev+1,reason='' WHERE id=? AND state='queued'",[experiment])?==1,"not queued");
    tx.execute(
        "INSERT INTO trials(experiment,step,state) VALUES(?,?,'running')",
        [experiment, step],
    )?;
    let id = tx.last_insert_rowid();
    // Negative run IDs belong to the separate experiment journal. Never
    // synthesize chat messages or allow a tool to read a trial as a chat run.
    let destination = match &instrument {
        Some(spec) => hub.schedule_tool(&tx, -id, target.as_ref(), spec, local_busy)?,
        None => hub.schedule(&tx, -id, target.as_ref(), bytes, local_busy)?,
    };
    if matches!(destination, Destination::Waiting(_))
        || local_busy && matches!(destination, Destination::Server)
    {
        return Ok(None);
    }
    let (machine, resources) = remote::routing::details(&tx, -id)?
        .unwrap_or_else(|| ("主服务".into(), remote::routing::local_description()));
    let unavailable = matches!(destination, Destination::Unavailable)
        || (instrument.is_none()
            && matches!(destination, Destination::Server)
            && !execution::available());
    tx.execute(
        "UPDATE trials SET machine=?,resources=? WHERE id=?",
        params![machine, resources, id],
    )?;
    super::evidence::prepare(&tx, id, experiment, project, &plan, &code, !unavailable)?;
    if unavailable {
        tx.execute("UPDATE trials SET state='unavailable' WHERE id=?", [id])?;
        let reason = if instrument.is_some() {
            "设备或工具已变化，本次没有启动。请核对环境后重新提出。"
        } else {
            "设备不可用，请检查连接和计算环境"
        };
        tx.execute(
            "UPDATE experiments SET state='paused',reason=?,rev=rev+1 WHERE id=?",
            params![reason, experiment],
        )?;
        tx.commit()?;
        return Ok(None);
    }
    if !active_run(&tx, id)? {
        drop(tx);
        skip(db, experiment, "原对话、授权范围或设备已变更")?;
        return Ok(None);
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let job = Task {
        instrument,
        id: -id,
        turn,
        room,
        code,
        inputs,
        file_name: String::new(),
        destination,
        cancelled: cancel.clone(),
    };
    let (send, recv) = mpsc::channel();
    tx.commit()?;
    // A spawn failure closes the channel, so the same finalization path
    // records an interrupted trial instead of leaving it active.
    let started = Instant::now();
    let _ = std::thread::Builder::new()
        .name("experiment".into())
        .spawn(move || {
            let res = run(path, job, digests);
            let _ = send.send((Instant::now(), res));
        });
    Ok(Some(Trial {
        id,
        experiment,
        project,
        step,
        plan,
        background,
        cancel,
        recv,
        start: started,
        reason: None,
    }))
}

fn finish(
    db: &Connection,
    t: &Trial,
    elapsed: Duration,
    result: Result<(bool, String)>,
) -> Result<bool> {
    let tx = db.unchecked_transaction()?;
    let elapsed = elapsed.as_millis() as i64;
    let id = t.id;
    let exp = t.experiment;
    let row = tx
        .query_row(
            "SELECT best,best_step,state,background FROM experiments WHERE id=?",
            [exp],
            |r| {
                Ok((
                    r.get::<_, Option<f64>>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((best, best_step, status, background)) = row else {
        return Ok(false);
    };
    let sent = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM dispatched WHERE run=?)",
        [-id],
        |r| r.get::<_, bool>(0),
    )?;
    let source = tx.query_row("SELECT turn FROM experiments WHERE id=?", [exp], |r| {
        r.get::<_, i64>(0)
    })?;
    let changed = !crate::changes::check(&tx, source, t.plan["bench"]["tool"] == "serial")?
        || source == 0 && !crate::changes::automatic_ok(&tx, exp, true)?;
    let valid = active_run(&tx, id)?;
    let mut reason = t.reason;
    if changed {
        reason = Some("changed");
    }
    if reason.is_none() && !valid {
        reason = Some("stopped")
    }
    let result = if reason.is_none() { result.ok() } else { None };
    if let Some((ok, body)) = &result {
        super::evidence::arrived(&tx, id, *ok, body)?;
    }
    let evaluated = result
        .as_ref()
        .filter(|p| p.0)
        .and_then(|p| plan::assess(&t.plan, t.step, best, best_step, &p.1).ok());
    let mut notified = false;
    if let Some(verdict) = evaluated {
        tx.execute(
            "UPDATE trials SET state='ok',elapsed=?,score=?,note=?,carry=?,artifact=? WHERE id=?",
            params![
                elapsed,
                verdict.score,
                verdict.note,
                verdict.state,
                verdict.artifact,
                id
            ],
        )?;
        let (best, best_step) = if verdict.improved {
            (Some(verdict.score), t.step)
        } else {
            (best, best_step)
        };
        let changed=tx.execute("UPDATE experiments SET state=?,completed=?,best=?,best_step=?,rev=rev+1,touched=unixepoch(),reason=''
                WHERE id=? AND state='running'",params![verdict.finish,t.step,best,best_step,exp])?;
        ensure!(changed == 1, "experiment no longer active");
        if verdict.finish != "queued" {
            notified = control::completed(&tx, t.project, exp, background, verdict.finish)?;
        }
    } else {
        let (state, why) = match (reason, sent, result.as_ref()) {
            (_, _, None) if t.plan["bench"]["tool"] == "serial" => (
                "unknown",
                "串口操作结果未确认。本次授权已用完，不会重新采集。",
            ),
            (Some("timeout"), _, _) => {
                ("timeout", "这轮超时，已请求停止，请检查程序或调整单轮时限")
            }
            (Some("yield"), false, _) => ("yield", "正在为交办任务让路"),
            (_, true, None) => ("unknown", "任务已发出，结果未确认，请核实后再继续"),
            (Some("changed"), _, _) => (
                "stopped",
                "依据已变动，这轮结果未用于后续实验。请回到原对话核对",
            ),
            (Some(_), _, _) => ("stopped", "已停止"),
            (_, _, Some((true, _))) => ("invalid", "程序没有按约定返回有效观测值"),
            (_, _, Some((false, _))) if t.plan["bench"]["tool"] == "serial" => {
                ("error", "串口没有返回可用读数。请核对采集记录后重新提出。")
            }
            (_, _, Some((false, _))) => ("error", "程序报错，已保留错误信息"),
            _ => ("failed", "没有取得可用输出，请检查设备、输入和单轮输出大小"),
        };
        let note = if let Some((_, text)) = result {
            text.chars().take(8192).collect::<String>()
        } else {
            why.to_string()
        };
        tx.execute(
            "UPDATE trials SET state=?,elapsed=?,note=? WHERE id=?",
            params![state, elapsed, note, id],
        )?;
        let next = if state == "yield" { "queued" } else { "paused" };
        if status == "running" && !(changed && source == 0) {
            tx.execute(
                "UPDATE experiments SET state=?,reason=?,rev=rev+1,touched=unixepoch() WHERE id=?",
                params![next, why, exp],
            )?;
        }
    }
    tx.commit()?;
    Ok(notified)
}

impl Runner {
    pub fn suspend(&mut self, db: &Connection) {
        // A damaged plan or failed result write cannot take down the chat service
        // or silently replay an operation. Keep the last confirmed checkpoint.
        self.live.clear();
        self.next = Some(Instant::now() + Duration::from_secs(5));
        let _=db.execute_batch("UPDATE experiments SET state='paused',reason='运行中断，请检查后继续',rev=rev+1
            WHERE state='running' OR (NOT EXISTS(SELECT 1 FROM trials WHERE state='running')
             AND id=(SELECT id FROM experiments WHERE state='queued' ORDER BY background,touched,id LIMIT 1));
            UPDATE trials SET state='unknown' WHERE state='running';");
    }
    pub fn busy(&self) -> bool {
        !self.live.is_empty()
    }
    pub fn kick(&mut self) {
        self.next = None;
    }
    pub fn poll(
        &mut self,
        db: &Connection,
        pool: &execution::Pool,
        foreground: bool,
    ) -> Result<bool> {
        self.poll_with_capacity(db, pool, foreground, remote::routing::idle)
    }
    pub(crate) fn poll_with_capacity(
        &mut self,
        db: &Connection,
        pool: &execution::Pool,
        foreground: bool,
        local_idle: fn() -> bool,
    ) -> Result<bool> {
        let now = Instant::now();
        if self.next.is_some_and(|t| t > now) {
            return Ok(false);
        }
        self.next = Some(now + Duration::from_millis(if self.busy() { 90 } else { 1000 }));
        let mut notify = false;
        // Poll every active device before attempting another dispatch. There
        // is one local seat. Each remote seat is acquired by the registry and
        // cannot be reused before the result or cancellation comes back.
        for i in (0..self.live.len()).rev() {
            if let Some(arrived) = poll_one(db, &mut self.live[i], foreground)? {
                self.live.swap_remove(i);
                notify |= arrived;
                self.kick();
            }
        }
        if self.next.is_some() {
            let local_busy = pool.pending.values().any(|p| p.local) || super::local_busy(db)?;
            if let Some(trial) = start(db, &pool.workers, foreground, local_busy, local_idle)? {
                self.live.push(trial);
                self.next = Some(now + Duration::from_millis(90));
            }
        }
        Ok(notify)
    }
}

fn poll_one(db: &Connection, live: &mut Trial, foreground: bool) -> Result<Option<bool>> {
    live.background = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM experiments WHERE id=? AND background=1)",
        [live.experiment],
        |r| r.get(0),
    )?;
    match live.recv.try_recv() {
        Err(mpsc::TryRecvError::Empty) => {
            let why=if !active_run(db,live.id)?{Some("stopped")}
                    else if live.start.elapsed()>=Duration::from_secs(live.plan["seconds"].as_u64().unwrap_or_default()){Some("timeout")}
                    else if live.background && (foreground || db.query_row("SELECT EXISTS(SELECT 1 FROM experiments WHERE background=0 AND state='queued')",[],|r|r.get::<_,bool>(0))?){Some("yield")}
                    else{None};
            if let Some(reason) = why {
                live.reason.get_or_insert(reason);
                live.cancel.store(true, Ordering::Release);
            }
            Ok(None)
        }
        response => {
            let (ended, result) =
                response.unwrap_or_else(|_| (Instant::now(), Err(anyhow::anyhow!("lost runner"))));
            let elapsed = ended.saturating_duration_since(live.start);
            if elapsed >= Duration::from_secs(live.plan["seconds"].as_u64().unwrap_or_default()) {
                live.reason.get_or_insert("timeout");
            }
            finish(db, live, elapsed, result).map(Some)
        }
    }
}

#[test]
fn interlock_same_room_pause_cancels_live_trial_and_rejects_late_result() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = crate::Store::open(d.path())?;
    let plan = super::tests::sample();
    let turn = s.begin("lab", "测试幂级数")?;
    s.finish(turn, "已提交", "complete")?;
    s.db.execute(
        "INSERT INTO experiments(project,turn,key,plan,origin,background,state)
        VALUES(0,?,'test',?,'user',0,'running')",
        params![turn, plan.to_string()],
    )?;
    s.db.execute(
        "INSERT INTO trials(experiment,step,state) VALUES(1,1,'running')",
        [],
    )?;
    let (send, recv) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut runner = Runner::default();
    runner.live.push(Trial {
        id: 1,
        experiment: 1,
        step: 1,
        project: 0,
        plan,
        background: false,
        cancel: cancel.clone(),
        recv,
        start: Instant::now(),
        reason: None,
    });
    let pool = execution::Pool::default();
    assert!(active_run(&s.db, 1)?);
    s.begin("lab", "暂停所有实验")?;
    runner.poll(&s.db, &pool, false)?;
    assert!(cancel.load(Ordering::Acquire));
    let body = json!({"score":0.3,"state":0.3,"note":"改善","artifact":"下一轮"}).to_string();
    send.send((Instant::now(), Ok((true, body)))).unwrap();
    for _ in 0..2 {
        runner.kick();
        runner.poll(&s.db, &pool, false)?;
    }
    assert!(!runner.busy());
    assert!(s.db.query_row(
        "SELECT state='paused' AND best IS NULL AND completed=0 AND
        (SELECT count(*)=1 AND max(score) IS NULL FROM trials) FROM experiments WHERE id=1",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    Ok(())
}

#[test]
fn result_in_the_gap_before_refresh_cannot_advance_an_automatic_trial() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut s = crate::Store::open(d.path())?;
    let plan = super::tests::sample();
    s.db.execute(
        "INSERT INTO experiments(project,turn,key,plan,origin,background,state)
        VALUES(0,0,'test',?,'auto',0,'running')",
        [plan.to_string()],
    )?;
    s.db.execute(
        "INSERT INTO trials(experiment,step,state) VALUES(1,1,'running')",
        [],
    )?;
    assert!(active_run(&s.db, 1)?);
    let trial = Trial {
        id: 1,
        experiment: 1,
        step: 1,
        project: 0,
        plan,
        background: false,
        cancel: Arc::new(AtomicBool::new(false)),
        recv: mpsc::channel().1,
        start: Instant::now(),
        reason: None,
    };
    s.begin("pause", "暂停整个项目的所有任务")?;
    let body = json!({"score":0.01,"state":0.01,"note":"改善","artifact":"达标"}).to_string();
    assert!(plan::assess(&trial.plan, 1, None, 0, &body).is_ok());
    assert!(!finish(
        &s.db,
        &trial,
        Duration::from_millis(10),
        Ok((true, body))
    )?);
    assert!(s.db.query_row("SELECT state='paused' AND best IS NULL AND completed=0 AND control=2
        AND (SELECT state='stopped' AND score IS NULL FROM trials WHERE id=1) FROM experiments WHERE id=1",
        [],|r|r.get::<_,bool>(0))?);
    Ok(())
}
