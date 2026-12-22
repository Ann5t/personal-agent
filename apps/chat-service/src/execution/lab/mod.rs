//! User-reviewed experiments. Proposals have no effect until approved.
//! Background calculations have a separate, revocable project grant.
mod control;
mod engine;
pub(super) mod evidence;
pub(crate) use evidence::raw as raw_receipt;
pub(crate) fn verify_program(db: &Connection, id: i64) -> Result<()> {
    evidence::program(db, id).map(drop)
}
mod plan;
pub(super) mod space;
#[cfg(test)]
mod tests;
use super::remote::Target;
use anyhow::{Context, Result, ensure};
pub(crate) use control::command;
pub(crate) use engine::Runner;
pub(super) use engine::check;
pub(crate) use plan::{FORMAT, RULES, spec};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
     CREATE TABLE experiments(
        id INTEGER PRIMARY KEY AUTOINCREMENT,project INTEGER NOT NULL,turn INTEGER NOT NULL,
        key TEXT NOT NULL UNIQUE,plan TEXT NOT NULL,origin TEXT NOT NULL,background INTEGER NOT NULL,
        state TEXT NOT NULL,rev INTEGER NOT NULL DEFAULT 1,control INTEGER NOT NULL DEFAULT 1,completed INTEGER NOT NULL DEFAULT 0,
        best REAL,best_step INTEGER NOT NULL DEFAULT 0,reason TEXT NOT NULL DEFAULT '',
        touched INTEGER NOT NULL DEFAULT (unixepoch()),seen INTEGER NOT NULL DEFAULT 0,checked INTEGER NOT NULL DEFAULT 0);
     CREATE TABLE lab_sources(experiment INTEGER, turn INTEGER, PRIMARY KEY(experiment,turn)) WITHOUT ROWID;
     CREATE INDEX lab_origin ON lab_sources(turn);
     CREATE INDEX lab_scope ON experiments(project,id);
     CREATE INDEX lab_ready ON experiments(state,background,touched);
     CREATE INDEX lab_turn ON experiments(turn);
     CREATE TABLE lab_access(project INTEGER PRIMARY KEY,allowed INTEGER NOT NULL,revision INTEGER NOT NULL);
     -- Joining the normal automatic pool never grants access to spare trials.
     -- The owner opts in for a scope AND a particular generation of devices.
     CREATE TABLE lab_pool(project INTEGER,ticket TEXT,PRIMARY KEY(project,ticket)) WITHOUT ROWID;
     CREATE TABLE lab_tickets(experiment INTEGER,ticket TEXT,PRIMARY KEY(experiment,ticket)) WITHOUT ROWID;
     CREATE VIEW lab_permitted AS
        SELECT t.experiment,t.ticket,w.device FROM lab_tickets t
        JOIN experiments e ON e.id=t.experiment
        JOIN lab_pool p ON p.project=e.project AND p.ticket=t.ticket
        JOIN automatic_workers w ON w.ticket=t.ticket;
     CREATE TRIGGER retire_lab_worker AFTER DELETE ON automatic_workers BEGIN
        DELETE FROM lab_pool WHERE ticket=OLD.ticket;
        DELETE FROM lab_tickets WHERE ticket=OLD.ticket;
     END;
     CREATE TRIGGER retire_lab_grant AFTER DELETE ON lab_pool BEGIN
        DELETE FROM lab_tickets WHERE ticket=OLD.ticket AND experiment IN
             (SELECT id FROM experiments WHERE project=OLD.project);
     END;
     CREATE TABLE lab_inputs(
        experiment INTEGER NOT NULL,asset INTEGER NOT NULL,title TEXT NOT NULL,bytes INTEGER NOT NULL,digest TEXT NOT NULL,
        PRIMARY KEY(experiment,asset)) WITHOUT ROWID;
     CREATE INDEX lab_material ON lab_inputs(asset);
     CREATE TABLE trials(
        id INTEGER PRIMARY KEY AUTOINCREMENT,experiment INTEGER NOT NULL,step INTEGER NOT NULL,
        state TEXT NOT NULL,start INTEGER NOT NULL DEFAULT(unixepoch()),elapsed INTEGER NOT NULL DEFAULT 0,
        score REAL,note TEXT NOT NULL DEFAULT '',carry TEXT NOT NULL DEFAULT 'null',artifact TEXT NOT NULL DEFAULT '',
        machine TEXT NOT NULL DEFAULT '',resources TEXT NOT NULL DEFAULT '');
     CREATE INDEX lab_live ON trials(state) WHERE state='running';
     CREATE INDEX lab_step ON trials(experiment,step,id);
     CREATE TRIGGER forget_linked_lab_result AFTER DELETE ON experiments BEGIN
        DELETE FROM turns WHERE seq IN (SELECT seq FROM discovery_results WHERE origin='lab/' || old.id);
     END;
     CREATE TRIGGER forget_lab AFTER DELETE ON experiments BEGIN
        DELETE FROM lab_tickets WHERE experiment=OLD.id;
        UPDATE turns SET reply='这份实验记录已删除。'
         WHERE seq IN (SELECT initial FROM discoveries WHERE fingerprint='lab/' || old.id);
        DELETE FROM lab_sources WHERE experiment=old.id;
        DELETE FROM lab_inputs WHERE experiment=old.id;
        DELETE FROM trials WHERE experiment=old.id;
     END;
     CREATE TRIGGER forget_trial AFTER DELETE ON trials BEGIN
        DELETE FROM run_routes WHERE run=-old.id;
        DELETE FROM dispatched WHERE run=-old.id;
     END;
     CREATE TRIGGER forget_lab_source AFTER DELETE ON turns BEGIN
        DELETE FROM experiments WHERE turn=old.seq;
        DELETE FROM experiments WHERE id IN (SELECT experiment FROM lab_sources WHERE turn=old.seq);
     END;
     CREATE TRIGGER forget_lab_file AFTER DELETE ON assets BEGIN
        DELETE FROM experiments WHERE id IN (SELECT experiment FROM lab_inputs WHERE asset=old.id);
     END;
     CREATE TRIGGER forget_lab_project AFTER DELETE ON projects BEGIN
        DELETE FROM lab_pool WHERE project=OLD.id;
        DELETE FROM experiments WHERE project=old.id;
        DELETE FROM lab_access WHERE project=old.id;
     END;
     CREATE TRIGGER suspend_lab_on_move AFTER UPDATE OF project,folder ON rooms
          WHEN new.project!=old.project OR new.folder!='inbox' BEGIN
        UPDATE experiments SET state='paused',reason='原对话已移动或归档',rev=rev+1,control=control+1 WHERE state IN ('queued','running')
          AND (turn IN (SELECT seq FROM turns WHERE room=old.id)
              OR id IN (SELECT experiment FROM lab_sources WHERE turn IN (SELECT seq FROM turns WHERE room=old.id)));
     END;
     CREATE TRIGGER suspend_lab_project AFTER UPDATE OF folder ON project_state WHEN new.folder!='inbox' BEGIN
        UPDATE experiments SET state='paused',reason='项目已归档',rev=rev+1,control=control+1 WHERE state IN ('queued','running') AND project=new.project;
        UPDATE lab_access SET allowed=0,revision=revision+1 WHERE project=new.project;
     END;
     CREATE TRIGGER revoke_lab AFTER UPDATE OF allowed ON follows WHEN new.allowed=0 BEGIN
        UPDATE lab_access SET allowed=0,revision=revision+1 WHERE project=new.project;
     END;
     CREATE TRIGGER suspend_lab AFTER UPDATE OF allowed ON lab_access WHEN new.allowed=0 BEGIN
        DELETE FROM lab_pool WHERE project=NEW.project;
        UPDATE experiments SET state='paused',reason='已关闭主动实验',rev=rev+1,control=control+1
        WHERE background=1 AND project=new.project AND state IN ('queued','running');
     END;
     CREATE VIEW lab_active AS
        SELECT a.id,a.experiment,e.turn FROM trials a JOIN experiments e ON a.experiment=e.id
        WHERE a.state='running' AND e.state='running'
          AND (e.project=0 OR EXISTS(SELECT 1 FROM project_state p WHERE p.project=e.project AND p.folder='inbox'))
          AND (e.turn=0 OR EXISTS(SELECT 1 FROM turns t JOIN rooms h ON t.room=h.id
                WHERE t.seq=e.turn AND t.state='complete' AND h.project=e.project AND h.folder='inbox'))
          AND (e.background=0 OR EXISTS(SELECT 1 FROM lab_access g JOIN follows f ON f.project=g.project
                WHERE g.project=e.project AND g.allowed=1 AND f.allowed=1));

     CREATE VIEW dispatchable AS
        SELECT run,device FROM active_remote_runs
        UNION ALL
        SELECT r.run,r.device FROM run_routes r JOIN lab_active a ON r.run=-a.id
          JOIN current_remote_routes live ON live.run=r.run AND live.device=r.device
          JOIN devices d ON d.id=r.device AND d.revoked=0 JOIN executors e ON e.device=r.device AND e.arch=r.arch
        WHERE (r.ticket='' AND EXISTS(SELECT 1 FROM turn_targets tt WHERE tt.turn=a.turn AND tt.device=d.id AND tt.arch=e.arch AND tt.stamp=r.stamp))
          OR (r.ticket!='' AND EXISTS(
           SELECT 1 FROM automatic_workers w JOIN automatic_turn x ON x.turn=a.turn
           WHERE w.device=d.id AND w.ticket=r.ticket AND w.ticket IN (SELECT value FROM json_each(x.tickets))))
          OR (a.turn=0 AND r.ticket!='' AND EXISTS(SELECT 1 FROM lab_permitted x
              WHERE x.experiment=a.experiment AND x.device=d.id AND x.ticket=r.ticket));")?;
    evidence::schema(db)?;
    Ok(())
}

pub(super) fn local_busy(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM trials t LEFT JOIN run_routes r ON r.run=-t.id
        WHERE t.state='running' AND coalesce(r.device,'')='')",
        [],
        |r| r.get(0),
    )?)
}

fn key(value: &str) -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(value.as_bytes()))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn active(db: &Connection, project: i64) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM lab_access l JOIN follows f ON f.project=l.project
                  WHERE l.project=? AND l.allowed=1 AND f.allowed=1)",
        [project],
        |r| r.get(0),
    )
    .unwrap_or(false)
}
pub(crate) fn automatic(
    db: &Connection,
    project: i64,
    plan: &Value,
    root: Option<&str>,
) -> Result<bool> {
    if !active(db, project)
        || !crate::projects::active(db, project)?
        || plan::validate(plan, true).is_err()
    {
        return Ok(false);
    }
    let identity = format!(
        "research/{project}/{}",
        key(plan["question"].as_str().unwrap_or_default().trim())
    );
    Ok(db.execute(
        "INSERT OR IGNORE INTO experiments(project,turn,key,plan,origin,background,state,checked)
      SELECT ?1,0,?2,?3,'auto',1,'queued',(SELECT revision FROM changes_latest)
      WHERE NOT EXISTS(SELECT 1 FROM experiments e LEFT JOIN research_paths p ON p.experiment=e.id
       WHERE e.project=?1 AND e.background=1 AND e.state IN ('running','queued')
       AND (?4 IS NULL OR p.root IS NULL OR p.root=?4))",
        params![project, identity, plan.to_string(), root],
    )? == 1)
}

pub(crate) fn propose(db: &Connection, room: i64, turn: i64, message: &Value) -> Result<Value> {
    let p = &message["params"];
    let plan = &p["arguments"];
    ensure!(plan.get("bench").is_none(), "use engineering_trial");
    review(db, room, turn, plan)
}

pub(super) fn review(db: &Connection, room: i64, turn: i64, plan: &Value) -> Result<Value> {
    let files = plan::validate(plan, false)?;
    let tx = db.unchecked_transaction()?;
    ensure!(crate::changes::check(&tx, turn, false)?, "changed");
    let project: i64 = tx.query_row(
        "SELECT h.project FROM rooms h JOIN turns t ON h.id=t.room
        WHERE h.id=? AND t.seq=? AND h.folder='inbox' AND t.state='running'",
        [room, turn],
        |r| r.get(0),
    )?;
    let route = Target::for_turn(&tx, turn)?;
    ensure!(
        plan["fixed"] != true || !matches!(route, Some(Target::Auto(_))),
        "pin the device"
    );
    let identity = format!("asked/{turn}/{}", key(&plan.to_string()));
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO experiments(project,turn,key,plan,origin,background,state)
            VALUES(?,?,?,?,'user',0,'proposal')",
        params![project, turn, identity, plan.to_string()],
    )? == 1;
    if inserted {
        let exp = tx.last_insert_rowid();
        for id in files {
            crate::changes::check_input(&tx, turn, id)?;
            super::input_len(&tx, room, id)?;
            ensure!(
                tx.execute(
                    "INSERT INTO lab_inputs SELECT ?1,a.id,a.name,a.bytes,u.digest FROM assets a
            JOIN uploads u ON a.id=u.asset WHERE a.id=?2 AND u.digest!=''",
                    [exp, id]
                )? == 1,
                "unverified input"
            );
        }
    }
    tx.commit()?;
    Ok(
        json!({"ok":true,"status":"proposal only. The user can review and start it from 实验 after this reply."}),
    )
}
