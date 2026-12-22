//! One scheduler per server. Read grants belong to the user, not to a particular client.
pub(crate) mod branches;
pub mod feedback;
pub mod notes;
pub mod replies;
pub mod results;
pub mod retry;
use crate::*;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE discoveries(
        room INTEGER PRIMARY KEY, project INTEGER NOT NULL, fingerprint TEXT UNIQUE, initial INTEGER NOT NULL);
        CREATE TABLE exploration(project INTEGER PRIMARY KEY, due INTEGER, stamp TEXT, usage TEXT);
        CREATE TABLE follows(project INTEGER PRIMARY KEY,allowed INTEGER NOT NULL,revision INTEGER NOT NULL DEFAULT 1);
        CREATE TABLE discovery_failures(
            project INTEGER PRIMARY KEY, attempts INTEGER NOT NULL DEFAULT 1,
            retry_at INTEGER NOT NULL DEFAULT 0, ticket TEXT NOT NULL DEFAULT '', stalled_at INTEGER);
        CREATE TABLE source_news(room INTEGER PRIMARY KEY, asset INTEGER NOT NULL, idx INTEGER NOT NULL, line INTEGER NOT NULL,
           retired INTEGER NOT NULL DEFAULT 0, UNIQUE(asset,idx));
        CREATE TRIGGER retire_source AFTER DELETE ON assets BEGIN
          UPDATE source_news SET retired=1 WHERE asset=old.id;
          UPDATE news_state SET opened=coalesce(opened,unixepoch()) WHERE room IN (SELECT room FROM source_news WHERE asset=old.id);
        END;
        CREATE TRIGGER forget_source_news AFTER DELETE ON rooms BEGIN
          DELETE FROM source_news WHERE room=old.id;
        END;
        CREATE TABLE news_state(room INTEGER PRIMARY KEY,opened INTEGER,created INTEGER NOT NULL DEFAULT (unixepoch()),
            generated_title INTEGER NOT NULL DEFAULT 1);
        CREATE TRIGGER news_renamed AFTER UPDATE OF title ON rooms BEGIN
          UPDATE news_state SET generated_title=0 WHERE room=NEW.id;
        END;
        CREATE TRIGGER news_untitle AFTER UPDATE OF retired ON source_news
        WHEN OLD.retired=0 AND NEW.retired=1 BEGIN
          UPDATE rooms SET title='原提醒已撤回' WHERE id=NEW.room AND EXISTS(
            SELECT 1 FROM news_state WHERE room=NEW.room AND generated_title);
        END;

        CREATE TRIGGER forget_news AFTER DELETE ON rooms BEGIN
          DELETE FROM discoveries WHERE room=old.id;
          DELETE FROM news_state WHERE room=old.id;
        END;
        CREATE TRIGGER changed_history AFTER UPDATE OF state ON turns
        WHEN new.state='complete' AND old.state!='complete' AND new.prompt!=''
          AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=new.room) BEGIN
          UPDATE follows SET revision=revision+1 WHERE project=(SELECT project FROM rooms WHERE id=new.room);
        END;
        CREATE TRIGGER changed_scope AFTER UPDATE OF folder,project ON rooms
        WHEN (old.project!=new.project OR (old.folder='trash')!=(new.folder='trash'))
          AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=new.id) BEGIN
          UPDATE follows SET revision=revision+1 WHERE project IN(old.project,new.project);
        END;
        CREATE TRIGGER deleted_history BEFORE DELETE ON rooms
        WHEN NOT EXISTS(SELECT 1 FROM local_context WHERE room=old.id) BEGIN
          UPDATE follows SET revision=revision+1 WHERE project=old.project;
        END;")?;
    branches::schema(db)?;
    replies::schema(db)?;
    feedback::schema(db)?;
    Ok(())
}

pub fn allowed(db: &Connection, project: i64) -> bool {
    db.query_row(
        "SELECT allowed FROM follows WHERE project=?",
        [project],
        |r| r.get(0),
    )
    .unwrap_or(false)
}
pub fn authorize(db: &Connection, project: i64, value: bool) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    ensure!(
        project == 0
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?)",
                [project],
                |r| r.get::<_, bool>(0)
            )?,
        "unknown scope"
    );
    ensure!(
        !value || crate::projects::active(&tx, project)?,
        "project inactive"
    );
    set_grant(&tx, project, value)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn set_grant(tx: &Connection, project: i64, value: bool) -> Result<()> {
    if !value {
        tx.execute(
            "INSERT OR IGNORE INTO follows(project,allowed) VALUES(?,0)",
            [project],
        )?;
    }
    if allowed(tx, project) != value {
        tx.execute(
            "INSERT INTO follows(project,allowed) VALUES(?,?) ON CONFLICT(project)
            DO UPDATE SET allowed=excluded.allowed,revision=revision+1",
            params![project, value],
        )?;
        tx.execute("DELETE FROM exploration WHERE project=?", [project])?;
        tx.execute("DELETE FROM discovery_failures WHERE project=?", [project])?;
        if value && project > 0 {
            tx.execute("INSERT OR IGNORE INTO source_tasks(asset,source,state)
                SELECT id,'document','review' FROM assets WHERE project=? AND kind='text' AND room IS NULL
                AND id NOT IN (SELECT asset FROM repeated_material)",[project])?;
            tx.execute(
                "UPDATE source_tasks SET state='review' WHERE state='indexed'
                AND asset IN (SELECT id FROM assets WHERE project=? AND room IS NULL)",
                [project],
            )?;
        } else if !value {
            tx.execute(
                "UPDATE source_tasks SET state='indexed' WHERE state IN ('review','stalled','unreviewed')
                AND asset IN (SELECT id FROM assets WHERE project=? AND room IS NULL)",
                [project],
            )?;
        }
    }

    Ok(())
}

fn stamp(db: &Connection, project: i64) -> Result<String> {
    Ok(db
        .query_row(
            "SELECT CAST(revision AS TEXT) FROM follows WHERE project=? AND allowed=1",
            [project],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default())
}

pub(crate) fn deliver(
    tx: &Connection,
    project: i64,
    key: &str,
    title: &str,
    body: &str,
) -> Result<Option<i64>> {
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM discoveries WHERE fingerprint=?1) OR EXISTS(SELECT 1 FROM forgotten_discoveries WHERE fingerprint=?1)",
        [&key],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    let room: i64 = tx.query_row(
        "INSERT INTO rooms(id,remote,title,project,reader) VALUES((SELECT high+1 FROM chat_ids WHERE kind='room'),?,?,0,1) RETURNING id",
        params![
            format!("discovery:{}", uuid::Uuid::new_v4()),
            format!("助手 · {title}")
        ],
        |r| r.get(0),
    )?;
    let seq: i64 = tx.query_row(
        "INSERT INTO turns(seq,room,prompt,reply,state) VALUES((SELECT high+1 FROM chat_ids WHERE kind='turn'),?,'',?,'complete') RETURNING seq",
        params![room, body],
        |r| r.get(0),
    )?;
    tx.execute("UPDATE rooms SET last_seq=? WHERE id=?", params![seq, room])?;
    tx.execute(
        "INSERT INTO discoveries VALUES(?,?,?,?)",
        params![room, project, key, seq],
    )?;
    tx.execute("INSERT INTO news_state(room) VALUES(?)", [room])?;
    Ok(Some(room))
}

fn publish(db: &mut Connection, project: i64, expected: &str, out: &Value) -> Result<bool> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if expected.is_empty()
        || stamp(&tx, project)? != expected
        || tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE state='running')",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM review_progress WHERE project=? AND asset=0",
        [project],
    )?;
    tx.execute(
        "DELETE FROM quota_deferred WHERE project=? AND asset=0",
        [project],
    )?;
    let mut changed = out["lookup"] == "pending";
    let items = out["items"].as_array().context("items")?;
    let choice = branches::choose(&tx, project, &out["branch"])?;
    // A proposal is speculative only up to delivery. Do not turn a
    // delivered suggestion (including a duplicate) into a standing order.
    if items.is_empty()
        && let Some(plan) = out.get("experiment")
        && let Some(route) = &choice
        && crate::execution::lab::automatic(&tx, project, plan, Some(&route.root))?
    {
        let exp = tx.last_insert_rowid();
        route.save(&tx, Some(exp))?;
        let start = out["started_at_event"].as_i64().context("start")?;
        tx.execute("UPDATE experiments SET checked=? WHERE id=?", [start, exp])?;
        crate::changes::automatic_ok(&tx, exp, true)?;
        changed = true;
    }
    let mut published = None;
    for item in items {
        let Some(route) = &choice else { break };
        let title = item["title"].as_str().context("title")?;
        let text = item["text"].as_str().context("text")?;
        let mut body = text.to_owned();
        for url in item["urls"].as_array().context("sources")? {
            body.push_str("\n\n");
            body.push_str(url.as_str().context("source")?);
        }
        let key = format!("{project}:{}", branches::key(text));
        if let Some(room) = deliver(&tx, project, &key, title, &body)? {
            let path = match published {
                Some(path) => path,
                None => *published.insert(route.save(&tx, None)?),
            };
            branches::connect(&tx, path, room)?;
            changed = true;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO exploration VALUES(?,?,?,?)",
        params![
            project,
            out["next"].as_i64().filter(|_| items.is_empty()),
            expected,
            out["usage"].to_string()
        ],
    )?;
    changed |= tx.execute("DELETE FROM discovery_failures WHERE project=?", [project])? > 0;
    tx.commit()?;
    Ok(changed)
}

enum Pass {
    Quiet,
    Updated,
    Paused,
}

fn pass(db: &mut Connection, project: i64, worker: &str, before: &str) -> Result<Pass> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
    let state = db
        .query_row(
            "SELECT due,stamp FROM exploration WHERE project=?",
            [project],
            |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if before.is_empty()
        || state
            .as_ref()
            .is_some_and(|(due, old)| old == before && due.is_none_or(|at| at > now))
    {
        return Ok(Pass::Quiet);
    }
    let started_at_event = db.query_row(
        "SELECT coalesce(min(started),?2) FROM review_progress WHERE project=?1 AND asset=0",
        params![project, crate::changes::current(db)?],
        |r| r.get::<_, i64>(0),
    )?;
    let audit = crate::methods::impact::Packet::next(db, project)?;
    let history = if let Some(job) = &audit {
        json!({"method_review":job.data,"check":job.stamp})
    } else {
        json!(feedback::inbox(db, project)?)
    };
    let mut command =
        Command::new(std::env::var_os("PA_DISCOVERY_PYTHON").unwrap_or_else(|| "python".into()));
    let guard = budget::Review::open(db, project, before.parse()?, 0, &mut command)?;
    let mut child = command
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY")
        .env_remove("CODEX_ACCESS_TOKEN")
        .env_remove("MINERU_TOKEN")
        .env("PA_CHECK_SCOPE", "1")
        .env(
            "PA_LAB_FORMAT",
            if crate::execution::lab::active(db, project) && crate::execution::available() {
                crate::execution::lab::FORMAT
            } else {
                ""
            },
        )
        .env("PA_SCOPE_REVISION", before)
        .arg("-B")
        .arg(worker)
        .arg(std::env::current_exe()?)
        .arg(db.path().context("path")?)
        .arg(project.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    serde_json::to_writer(child.stdin.take().context("input")?, &history)?;
    let output = child.wait_with_output()?;
    drop(guard);
    if output.status.code() == Some(75) || stamp(db, project)? != before {
        return Ok(Pass::Quiet);
    }
    ensure!(output.status.success(), "discovery failed");
    let mut report: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(report.is_object(), "report");
    report["started_at_event"] = json!(started_at_event);
    record_usage("discovery_usage", &report["usage"]);
    if report["paused"] == "quota" {
        return Ok(Pass::Quiet);
    }
    if report["paused"] == "history" {
        return Ok(if retry::paused(db, project, before)? {
            Pass::Paused
        } else {
            Pass::Quiet
        });
    }
    let updated = if let Some(job) = audit {
        job.finish(db, before, &report)?
    } else {
        publish(db, project, before, &report)?
    };
    Ok(if updated { Pass::Updated } else { Pass::Quiet })
}

pub fn record_usage(event: &'static str, usage: &Value) {
    for call in usage.as_array().into_iter().flatten() {
        // Cached inputs and hidden reasoning are already part of the totals.
        let total = call["input_tokens"]
            .as_u64()
            .zip(call["output_tokens"].as_u64())
            .and_then(|(input, output)| input.checked_add(output));
        diagnostics::record(event, None, None, None, total);
    }
}

fn pending(db: &Connection) -> Result<Vec<i64>> {
    let mut q=db.prepare("SELECT f.project FROM follows f LEFT JOIN exploration e ON e.project=f.project
        WHERE f.allowed=1 AND (e.project IS NULL OR e.stamp!=CAST(f.revision AS TEXT) OR e.due<=unixepoch())
          AND NOT EXISTS(SELECT 1 FROM turns WHERE state='running')
          AND NOT EXISTS(SELECT 1 FROM discovery_failures d WHERE d.project=f.project
            AND (d.retry_at>unixepoch() OR d.stalled_at=f.revision))
        ORDER BY coalesce(e.due,0),f.project")?;
    Ok(q.query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn start(path: std::path::PathBuf) -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    if let Ok(worker) = std::env::var("PA_DISCOVERY_WORKER") {
        thread::spawn(move || {
            let Ok(mut db) = Connection::open(path) else {
                return;
            };
            let _ = db.busy_timeout(Duration::from_secs(5));
            loop {
                for project in pending(&db).unwrap_or_default() {
                    if !pending(&db).unwrap_or_default().contains(&project)
                        || !budget::worker_ready(&db, project, 0).unwrap_or(false)
                    {
                        continue;
                    }
                    let start = Instant::now();
                    let Ok(before) = stamp(&db, project) else {
                        continue;
                    };
                    match pass(&mut db, project, &worker, &before) {
                        Ok(outcome) => {
                            diagnostics::record(
                                match outcome {
                                    Pass::Paused => "discovery_paused",
                                    Pass::Updated => "discovery_updated",
                                    Pass::Quiet => "discovery_quiet",
                                },
                                None,
                                None,
                                Some(start.elapsed().as_millis() as u64),
                                None,
                            );
                            if !matches!(outcome, Pass::Quiet) && tx.send(()).is_err() {
                                return;
                            }
                        }
                        Err(_) => {
                            let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
                                continue;
                            };
                            if !retry::failed(&db, project, &before, now.as_secs() as i64)
                                .unwrap_or(false)
                            {
                                continue;
                            }
                            if tx.send(()).is_err() {
                                return;
                            }
                            diagnostics::record(
                                "discovery_failed",
                                None,
                                None,
                                Some(start.elapsed().as_millis() as u64),
                                None,
                            );
                        }
                    }
                }
                // Only polls the local queue. The model selects its next research time.
                thread::sleep(Duration::from_secs(2));
            }
        });
    }
    rx
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    fn branch(turn: i64, quote: &str, method: &str, test: &str) -> Value {
        json!({"sources":[{"id":turn,"quote":quote}],"method":method,"test":test})
    }
    #[test]
    fn isolated_messages_do_not_schedule_a_project_pass() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut s = Store::open(d.path())?;
        authorize(&s.db, 0, true)?;
        let before = stamp(&s.db, 0)?;
        publish(&mut s.db, 0, &before, &json!({"items":[]}))?;
        for i in 0..3 {
            let t = s.begin("local", &format!("只在这里讨论 {i}"))?;
            if i == 0 {
                s.db.execute("INSERT INTO local_context VALUES(?)", [s.active])?;
                s.db.execute("UPDATE change_steps SET isolated=1 WHERE turn=?", [t])?;
            }
            s.finish(t, "回答", "complete")?;
            let after = stamp(&s.db, 0)?;
            assert_eq!(after, before, "isolated turn {i}");
            assert!(matches!(
                pass(&mut s.db, 0, "must-not-run", &after)?,
                Pass::Quiet
            ));
        }
        let private = s.active;
        s.db.execute("UPDATE rooms SET folder='trash' WHERE id=?", [private])?;
        assert_eq!(stamp(&s.db, 0)?, before);
        let last =
            s.db.query_row("SELECT last_seq FROM rooms WHERE id=?", [private], |r| {
                r.get(0)
            })?;
        s.purge(private, last)?;
        assert_eq!(stamp(&s.db, 0)?, before);
        drop(s);
        let mut s = Store::open(d.path())?;
        let t = s.begin("shared", "新公开材料")?;
        s.finish(t, "回答", "complete")?;
        assert_ne!(stamp(&s.db, 0)?, before);
        Ok(())
    }
    fn simulated_trial(turn: i64, text: &str, at: i64) -> Value {
        json!({"items":[],"started_at_event":at,
          "branch":branch(turn,text,"调节转速","测量投影偏差"),
          "experiment":{"title":"另一种叫法","question":"旋转投影中比较转速和误差","metric":"误差","direction":"min",
          "rounds":4,"target":0.02,"patience":2,"seconds":12,"inputs":[],"fixed":false,
          "program":"print(json.dumps(dict(score=1,note='转速',state=1)))"}})
    }
    pub(crate) fn independent_trials(s: &mut Store) -> Result<()> {
        for (name, method) in [("旋转投影误差", "转速"), ("材料检索时长", "索引")] {
            let turn = s.begin("ideas", name)?;
            s.finish(turn, "记录", "complete")?;
            let mut v = simulated_trial(turn, name, crate::changes::current(&s.db)?);
            v["branch"] = branch(turn, name, method, name);
            v["experiment"]["question"] = name.into();
            let expected = stamp(&s.db, 0)?;
            assert!(publish(&mut s.db, 0, &expected, &v)?);
        }
        Ok(())
    }
    #[test]
    fn independent_problems_can_use_different_seats_but_a_stopped_root_cannot_reopen() -> Result<()>
    {
        let d = tempfile::tempdir()?;
        let mut s = Store::open(d.path())?;
        authorize(&s.db, 0, true)?;
        s.db.execute("INSERT INTO lab_access VALUES(0,1,1)", [])?;
        let mut subjects = vec![];
        for text in ["检查旋转投影的误差", "双目视差独立评估", "开卷资料检索"]
        {
            let turn = s.begin("ideas", text)?;
            s.finish(turn, "记录", "complete")?;
            subjects.push((turn, text));
        }
        let mut a = simulated_trial(
            subjects[0].0,
            subjects[0].1,
            crate::changes::current(&s.db)?,
        );
        let key = stamp(&s.db, 0)?;
        assert!(publish(&mut s.db, 0, &key, &a)?);
        a["branch"]["sources"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":subjects[1].0,"quote":subjects[1].1}));
        a["branch"]["method"] = "双目视差".into();
        a["branch"]["test"] = "独立测量深度".into();
        a["branch"]["difference"] = "不同设备".into();
        a["experiment"]["question"] = "独立测量深度".into();
        assert!(!publish(&mut s.db, 0, &key, &a)?);
        let mut c = simulated_trial(
            subjects[2].0,
            subjects[2].1,
            crate::changes::current(&s.db)?,
        );
        c["branch"]["method"] = "检索".into();
        c["branch"]["test"] = "定位耗时".into();
        c["experiment"]["question"] = "定位耗时".into();
        assert!(publish(&mut s.db, 0, &key, &c)?);
        assert_eq!(
            s.db.query_row(
                "SELECT count(DISTINCT root) FROM occupied_research",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            2
        );
        s.db.execute("UPDATE experiments SET state='flat' WHERE id=1", [])?;
        assert!(branches::choose(&s.db, 0, &a["branch"])?.is_some());
        let stop = s.begin("ideas", "停止旋转投影")?;
        s.finish(stop, "收到", "complete")?;
        let key = stamp(&s.db, 0)?;
        assert!(!publish(&mut s.db, 0, &key, &a)?);
        Ok(())
    }

    #[test]
    fn an_ignored_branch_is_not_an_invitation_to_experiment_under_a_new_name() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut s = Store::open(d.path())?;
        s.project_select(-1, "投影")?;
        let p = s.project;
        authorize(&s.db, p, true)?;
        s.db.execute("INSERT INTO lab_access VALUES(?,1,1)", [p])?;
        let prompt = "用旋转投影做三维重建，先比较转速和误差。";
        let src = s.begin("primary", prompt)?;
        s.finish(src, "先评估", "complete")?;
        let mut first = simulated_trial(src, prompt, 0);
        first["items"] = json!([{"title":"方案 B","text":"调节转速，测量投影偏差。","urls":[]}]);
        let fkey = stamp(&s.db, p)?;
        assert!(publish(&mut s.db, p, &fkey, &first)?);
        s.manage("open", 0, "")?;
        let quote = prompt.trim_end_matches('。');
        let twin = s.begin("elsewhere", quote)?;
        s.finish(twin, "转述", "complete")?;
        let key = stamp(&s.db, p)?;
        let at = crate::changes::current(&s.db)?;
        for id in [src, twin] {
            let mut old = simulated_trial(id, quote, at);
            old["branch"]["method"] = "调 节 转 速！".into();
            assert!(!publish(&mut s.db, p, &key, &old)?, "old {id}");
            old["branch"]["method"] = "换一种说法".into();
            assert!(!publish(&mut s.db, p, &key, &old)?);
        }
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM experiments", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        let t = s.begin("elsewhere", "还可以用双目视差独立验证深度")?;
        s.finish(t, "记录", "complete")?;
        let mut b2 = simulated_trial(src, quote, crate::changes::current(&s.db)?);
        b2["branch"] = json!({"sources":[{"id":src,"quote":quote},{"id":t,"quote":"双目视差独立验证深度"}],
            "method":"双目视差","test":"比较深度估计","difference":"不调转速，使用两路视角的数据"});
        b2["experiment"]["question"] = "双目视差的深度估计".into();
        let key = stamp(&s.db, p)?;
        assert!(publish(&mut s.db, p, &key, &b2)?);
        assert!(!publish(&mut s.db, p, &key, &b2)?);
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM experiments", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        Ok(())
    }
    #[test]
    fn delivering_a_finding_ends_its_retry_even_after_restart() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        let seq = s.begin("start", "对比两组数据")?;
        s.finish(seq, "准备中", "complete")?;
        authorize(&s.db, 0, true)?;
        let key = stamp(&s.db, 0)?;
        let mut response = json!({"next":1,"branch":branch(seq,"对比两组数据","测量","差异"),"items":[{"title":"方案 A","text":"比对两组数据","urls":[]}]});
        assert!(publish(&mut s.db, 0, &key, &response)?);
        drop(s);
        let mut s = Store::open(tmp.path())?;
        assert!(
            pending(&s.db)?.is_empty(),
            "no unsolicited second investigation"
        );
        response["items"][0]["title"] = json!("改标题");
        assert!(!publish(&mut s.db, 0, &key, &response)?);
        assert!(pending(&s.db)?.is_empty());
        let discoveries = s
            .index()?
            .into_iter()
            .filter(|v| v["assistant"] == true)
            .collect::<Vec<_>>();
        assert_eq!(discoveries.len(), 1);
        assert_eq!(discoveries[0]["continued"], false);
        Ok(())
    }
    #[test]
    fn scope_revocation_and_foreground_work_take_precedence() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        authorize(&s.db, 0, true)?;
        s.project_select(-1, "研究")?;
        let project = s.project;
        authorize(&s.db, project, true)?;
        assert_eq!(pending(&s.db)?, vec![0, project]);
        let key = stamp(&s.db, project)?;
        let seq = s.begin("w", "待核对")?;
        assert!(pending(&s.db)?.is_empty());
        s.finish(seq, "确认", "complete")?;
        let report = json!({"items":[],"next":4102444800_i64});
        publish(&mut s.db, project, &key, &report)?;
        assert!(pending(&s.db)?.contains(&project));
        let key = stamp(&s.db, project)?;
        publish(&mut s.db, project, &key, &report)?;
        assert_eq!(pending(&s.db)?, vec![0]);
        let seq = s.begin("w", "有变化")?;
        s.finish(seq, "好", "complete")?;
        assert!(pending(&s.db)?.contains(&project));
        let old = stamp(&s.db, project)?;
        authorize(&s.db, project, false)?;
        authorize(&s.db, project, true)?;
        assert_ne!(stamp(&s.db, project)?, old);
        let stale =
            json!({"items":[{"title":"已撤销","text":"旧建议","urls":["https://example.org"]}]});
        assert!(!publish(&mut s.db, project, &old, &stale)?);
        assert_eq!(
            s.db.query_row("SELECT COUNT(*) FROM discoveries", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        Ok(())
    }

    #[test]
    fn atomic_recovery_and_scope() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        s.project_select(-1, "demo")?;
        let p = s.project;
        let seq = s.begin("remote", "original")?;
        s.finish(seq, "ok", "complete")?;
        assert!(pending(&s.db)?.is_empty());
        authorize(&s.db, p, true)?;
        assert_eq!(pending(&s.db)?, vec![p]);
        let key = stamp(&s.db, p)?;
        let report = json!({"next":4102444800_i64,"branch":branch(seq,"original","check","sample"),"items":[{"title":"note","text":"message","urls":["https://example.org"]}]});
        assert!(publish(&mut s.db, p, &key, &report)?);
        assert!(pending(&s.db)?.is_empty());
        drop(s);
        let mut s = Store::open(tmp.path())?;
        assert!(!publish(&mut s.db, p, &key, &report)?);
        s.db.execute("UPDATE rooms SET folder='trash' WHERE project=?", [p])?;
        let more =
            json!({"items":[{"title":"more","text":"other","urls":["https://example.org"]}]});
        assert!(!publish(&mut s.db, p, &key, &more)?);
        s.project_select(0, "")?;
        let entries = s
            .index()?
            .into_iter()
            .filter(|row| row["assistant"] == true && row["folder"] == "inbox")
            .collect::<Vec<_>>();
        assert_eq!(entries.len(), 1);
        s.manage("open", entries[0]["id"].as_i64().unwrap(), "")?;
        let item = s.recent(1)?;
        assert_eq!(entries[0]["excerpt"], item[0]["reply"]);
        assert_eq!(entries[0]["continued"], false);
        let remote: String =
            s.db.query_row("SELECT remote FROM rooms WHERE id=?", [s.active], |row| {
                row.get(0)
            })?;
        s.begin(&remote, "请核对一下时间")?;
        let updated = s
            .index()?
            .into_iter()
            .find(|r| r["id"] == entries[0]["id"])
            .unwrap();
        assert_eq!(updated["continued"], true);
        assert_eq!(updated["excerpt"], entries[0]["excerpt"]);
        assert_eq!(item[0]["prompt"], "");
        assert_eq!(item[0]["reply"], "message\n\nhttps://example.org");
        Ok(())
    }
}
