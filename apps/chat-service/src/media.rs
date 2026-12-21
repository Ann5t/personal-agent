//! Project audio and explicitly submitted public URLs. Keep inferred notes out of source text.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

pub fn init(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS source_tasks(asset INTEGER PRIMARY KEY,source TEXT NOT NULL,state TEXT NOT NULL,notes TEXT NOT NULL DEFAULT '[]');
 CREATE INDEX IF NOT EXISTS source_task_queue ON source_tasks(state,asset);
 CREATE TABLE IF NOT EXISTS review_pages(asset INTEGER PRIMARY KEY, started INTEGER NOT NULL, checked TEXT NOT NULL);
 CREATE TRIGGER IF NOT EXISTS clear_review AFTER UPDATE OF state ON source_tasks
 WHEN NEW.state NOT IN ('review','stalled') BEGIN DELETE FROM review_pages WHERE asset=OLD.asset; END;
 CREATE TRIGGER IF NOT EXISTS drop_review AFTER DELETE ON source_tasks BEGIN
   DELETE FROM review_pages WHERE asset=OLD.asset;
 END;
 CREATE TABLE IF NOT EXISTS seen_notes(asset INTEGER,idx INTEGER,PRIMARY KEY(asset,idx));
 CREATE TRIGGER IF NOT EXISTS drop_seen AFTER DELETE ON assets BEGIN DELETE FROM seen_notes WHERE asset=old.id; END;
 CREATE TABLE IF NOT EXISTS recordings(asset INTEGER,idx INTEGER,data BLOB NOT NULL,PRIMARY KEY(asset,idx));
 CREATE TRIGGER IF NOT EXISTS drop_recording AFTER DELETE ON assets BEGIN DELETE FROM recordings WHERE asset=old.id; END;
 CREATE TRIGGER IF NOT EXISTS drop_source AFTER DELETE ON assets BEGIN DELETE FROM source_tasks WHERE asset=old.id; END;")?;
    Ok(())
}
pub fn enqueue(db: &Connection, id: i64, source: &str) -> Result<()> {
    db.execute(
        "INSERT INTO source_tasks(asset,source,state) VALUES(?,?,'extract')",
        params![id, source],
    )?;
    Ok(())
}
pub fn resolve(files: &mut [serde_json::Value]) {
    use std::collections::HashSet;
    let mut retired = HashSet::new();
    for file in files.iter() {
        if let Some(notes) = file["notes"].as_array() {
            for note in notes {
                if note["conflicts"].as_array().is_none_or(Vec::is_empty)
                    && let Some(ids) = note["replaces"].as_array()
                {
                    retired.extend(ids.iter().filter_map(|v| v.as_str().map(str::to_owned)));
                }
            }
        }
    }
    for file in files {
        let id = file["id"].as_i64().unwrap_or_default();
        if let Some(notes) = file["notes"].as_array_mut() {
            for (i, note) in notes.iter_mut().enumerate() {
                if retired.contains(&format!("{id}:{i}")) && note["attention"] == true {
                    note["attention"] = false.into();
                    note["text"] =
                        format!("已更新 · {}", note["text"].as_str().unwrap_or_default()).into();
                }
            }
        }
    }
}
pub fn audio(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "wav" | "m4a" | "mp3" | "flac" | "ogg" | "aac" | "opus" | "webm"
        )
    })
}
pub fn start(path: PathBuf, done: mpsc::Sender<()>) -> Result<mpsc::Sender<()>> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut after = 0;
        while rx.recv().is_ok() {
            loop {
                let mut idle = None;
                let task = select_task(&db, &mut after, |id| {
                    *idle.get_or_insert_with(|| {
                        !foreground(&db).unwrap_or(true) && crate::execution::spare_ready(&db)
                    }) && crate::budget::material_ready(&db, id).unwrap_or(false)
                });
                let Ok(Some((id, source, state))) = task else {
                    if !db
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM source_tasks WHERE state='review')",
                            [],
                            |r| r.get::<_, bool>(0),
                        )
                        .unwrap_or(false)
                    {
                        break;
                    }
                    // A queued upload wakes extraction immediately. Allow a
                    // full pass with no ready reviews to cool down.
                    let seconds = if after == 0 { 10 } else { 2 };
                    if matches!(
                        rx.recv_timeout(Duration::from_secs(seconds)),
                        Err(mpsc::RecvTimeoutError::Disconnected)
                    ) {
                        return;
                    }
                    continue;
                };
                if process(&db, id, &source, &state).is_err()
                    && mark_failure(&db, id, &state).is_err()
                {
                    return;
                }
                if done.send(()).is_err() {
                    return;
                }
            }
        }
    });
    Ok(tx)
}
fn foreground(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE state='running')",
        [],
        |r| r.get(0),
    )
}

const REVIEW_BATCH: i64 = 8;
type Task = (i64, String, String);

fn select_task(
    db: &Connection,
    after: &mut i64,
    mut ready: impl FnMut(i64) -> bool,
) -> rusqlite::Result<Option<Task>> {
    let extract = db
        .prepare_cached(
            "SELECT asset,source,state FROM source_tasks WHERE state='extract' ORDER BY asset LIMIT 1",
        )?
        .query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    if extract.is_some() {
        return Ok(extract);
    }
    // Resume past blocked reviews without changing their last claim time.
    let mut q = db.prepare_cached(
        "SELECT asset,source,state FROM source_tasks
         WHERE state='review' AND asset>? ORDER BY asset LIMIT ?",
    )?;
    let mut rows = q.query(params![*after, REVIEW_BATCH])?;
    for _ in 0..REVIEW_BATCH {
        let Some(row) = rows.next()? else {
            *after = 0;
            break;
        };
        let id = row.get(0)?;
        *after = id;
        if ready(id) {
            return Ok(Some((id, row.get(1)?, row.get(2)?)));
        }
    }
    Ok(None)
}
fn mark_failure(db: &Connection, id: i64, state: &str) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    let failed = if state == "extract" {
        "unreadable"
    } else {
        "unreviewed"
    };
    tx.execute(
        "UPDATE source_tasks SET state=? WHERE asset=? AND state=?",
        params![failed, id, state],
    )?;
    if state == "extract" {
        tx.execute("DELETE FROM recordings WHERE asset=?", [id])?;
        tx.execute("UPDATE assets SET kind='original' WHERE id=?", [id])?;
        tx.execute("DELETE FROM passages WHERE asset=?", [id])?;
    }
    tx.commit()?;
    Ok(())
}
fn review_text(db: &Connection, id: i64) -> Result<String> {
    let mut text = String::new();
    let mut q = db.prepare("SELECT line,body FROM passages WHERE asset=? ORDER BY part")?;
    let mut rows = q.query([id])?;
    let mut line = 1;
    while let Some(r) = rows.next()? {
        // The index omits all-whitespace blocks. Preserve the original
        // line numbers or a later verified quote points to the wrong line.
        let start = r.get::<_, i64>(0)?;
        for _ in line..start {
            text.push('\n');
        }
        let body = r.get_ref(1)?.as_str()?;
        text.push_str(body);
        line = start + body.bytes().filter(|&b| b == b'\n').count() as i64;
    }
    Ok(text)
}

fn process(db: &Connection, id: i64, source: &str, state: &str) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut command =
        Command::new(std::env::var_os("PA_MEDIA_PYTHON").unwrap_or_else(|| "python".into()));
    command
        .args(["-B", "-X", "utf8"])
        .arg(std::env::var_os("PA_MEDIA_WORKER").context("media helper")?)
        .current_dir(temp.path())
        .env_remove("MINERU_TOKEN")
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY")
        .env_remove("CODEX_ACCESS_TOKEN")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    if state == "extract" {
        let mut file = fs::File::create(temp.path().join("source"))?;
        {
            let mut q = db.prepare("SELECT data FROM parts WHERE asset=? ORDER BY idx")?;
            let mut rows = q.query([id])?;
            while let Some(row) = rows.next()? {
                file.write_all(row.get_ref(0)?.as_blob()?)?;
            }
        }
        drop(file);
        ensure!(
            command
                .arg(source)
                .stdout(Stdio::null())
                .status()?
                .success(),
            "extraction failed"
        );
        let text = fs::read_to_string(temp.path().join("text"))?;
        let recording = temp.path().join("recording");
        if recording.exists() {
            let mut file = fs::File::open(recording)?;
            db.execute("DELETE FROM recordings WHERE asset=?", [id])?;
            let mut buf = vec![0; 512 * 1024];
            for idx in 0_i64.. {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                ensure!(db.execute("INSERT INTO recordings SELECT ?1,?2,?3 WHERE EXISTS(SELECT 1 FROM source_tasks WHERE asset=?1)",params![id,idx,&buf[..n]])?==1,"removed");
            }
        }
        if let Ok(title) = fs::read_to_string(temp.path().join("title")) {
            db.execute(
                "UPDATE assets SET name=? WHERE id=?",
                params![format!("{title}.url"), id],
            )?;
        }
        crate::ingest::source_text(db, id, &text)?;
    } else {
        let text = review_text(db, id)?;
        ensure!(!text.is_empty(), "empty source");
        fs::write(temp.path().join("text"), text)?;
        let project: i64 = db.query_row(
            "SELECT project FROM assets WHERE id=? AND room IS NULL",
            [id],
            |row| row.get(0),
        )?;
        let Some((version, checked)) = begin_review(db, id, project)? else {
            db.execute(
                "UPDATE source_tasks SET state='indexed' WHERE asset=? AND state='review'
                 AND NOT EXISTS(SELECT 1 FROM follows WHERE project=? AND allowed=1)",
                params![id, project],
            )?;
            return Ok(());
        };
        fs::write(temp.path().join("checkpoint.json"), checked)?;
        command
            .env("PA_SCOPE_REVISION", version.to_string())
            .env("PA_CHECK_SCOPE", "1")
            .env("PA_MEMORY_READER", std::env::current_exe()?)
            .arg("project")
            .arg(db.path().context("db path")?)
            .arg(project.to_string())
            .arg(id.to_string());
        let guard = crate::budget::Review::open(db, project, version, id, &mut command)?;
        let output = command.output()?;
        drop(guard);
        // A changed scope invalidates any evidence already read by the worker.
        // Keep a still-authorized task queued for a fresh review. Revocation
        // or deletion has already removed it from the queue.
        if !output.status.success()
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM follows f JOIN assets a ON a.project=f.project
               JOIN source_tasks s ON s.asset=a.id WHERE a.id=? AND s.state='review'
               AND a.room IS NULL AND f.project=? AND f.allowed=1 AND f.revision=?)",
                params![id, project, version],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(());
        }
        ensure!(output.status.success(), "review failed");
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        crate::discovery::record_usage("material_usage", &reply["usage"]);
        if let Some(cause) = reply["paused"].as_str() {
            return pause_review(db, id, project, version, cause, &reply["progress"]);
        }
        let notes = reply["notes"].as_array().context("missing notes")?;
        db.execute(
            "UPDATE source_tasks SET state='done',notes=? WHERE asset=? AND state='review'
            AND EXISTS(SELECT 1 FROM follows f JOIN assets a ON a.project=f.project WHERE a.id=source_tasks.asset AND f.allowed=1 AND f.revision=?)",
            params![serde_json::to_string(&notes)?, id,version],
        )?;
    }
    Ok(())
}

// A worker may only update the row opened under its grant. Withdrawal
// deletes it. A new grant cannot recreate the old worker's starting stamp.
fn begin_review(db: &Connection, id: i64, project: i64) -> Result<Option<(i64, String)>> {
    Ok(db
        .query_row(
            "INSERT INTO review_pages(asset,started,checked)
         SELECT a.id,f.revision,'{}' FROM follows f JOIN assets a ON a.project=f.project
         JOIN source_tasks s ON s.asset=a.id WHERE a.id=? AND a.room IS NULL
         AND f.project=? AND f.allowed=1 AND s.state='review'
         ON CONFLICT(asset) DO UPDATE SET started=excluded.started RETURNING started,checked",
            params![id, project],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

// Retain only verified, document-only pages across new chat turns. Never
// cache user history or a proposed reminder. A stall applies only to the
// conversation revision on which the model actually got stuck.
fn pause_review(
    db: &Connection,
    id: i64,
    project: i64,
    version: i64,
    cause: &str,
    progress: &serde_json::Value,
) -> Result<()> {
    ensure!(
        matches!(cause, "history" | "foreground" | "quota") && progress.is_object(),
        "review pause"
    );
    let tx = db.unchecked_transaction()?;
    let saved = tx.execute(
        "UPDATE review_pages SET checked=? WHERE asset=? AND started=?
        AND EXISTS(SELECT 1 FROM follows f JOIN assets a ON a.project=f.project
        JOIN source_tasks s ON s.asset=a.id WHERE a.id=review_pages.asset AND a.room IS NULL
        AND f.project=? AND f.allowed=1 AND s.state='review')",
        params![serde_json::to_string(progress)?, id, version, project],
    )?;
    if saved == 1 && cause == "history" {
        tx.execute(
            "UPDATE source_tasks SET state='stalled' WHERE asset=?
            AND EXISTS(SELECT 1 FROM follows WHERE project=? AND revision=?)",
            params![id, project, version],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn playable(db: &Connection, id: i64) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM source_tasks WHERE asset=?1 AND state IN ('indexed','review','done','unreviewed','stalled') AND (source='audio' OR EXISTS(SELECT 1 FROM recordings WHERE asset=?1)))",[id],|r|r.get(0))?)
}

pub fn clip(path: PathBuf, id: i64, seconds: u32) -> Result<Vec<u8>> {
    let out = Command::new(std::env::var_os("PA_MEDIA_PYTHON").unwrap_or_else(|| "python".into()))
        .args(["-B", "-X", "utf8"])
        .arg(std::env::var_os("PA_MEDIA_WORKER").context("worker")?)
        .arg("clip")
        .arg(path)
        .arg(id.to_string())
        .arg(seconds.to_string())
        .output()?;
    ensure!(
        out.status.success() && out.stdout.starts_with(b"RIFF"),
        "audio unavailable"
    );
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next_task(db: &Connection) -> Result<Task> {
        select_task(db, &mut 0, |_| true)?.context("no queued source")
    }

    #[test]
    fn a_deferred_large_review_does_not_block_a_ready_small_review() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = crate::store::Store::open(dir.path())?;
        s.project_select(-1, "课程")?;
        crate::discovery::authorize(&s.db, s.project, true)?;
        let upload = |name: &str, text: &str| -> Result<i64> {
            let id = s.upload(name, true)?;
            s.append(id, text.as_bytes())?;
            s.finish_upload(id, text.len() as i64)?;
            crate::ingest::build(&s.db, id)?;
            Ok(id)
        };
        let large = upload("讲义.txt", &"正文".repeat(4000))?;
        let small = upload("提纲.txt", "本周计划")?;
        let audio = s.upload("录音.wav", true)?;
        s.append(audio, b"audio")?;
        s.finish_upload(audio, 5)?;
        let db = &s.db;
        for (asset, bytes, age) in [(large, 24000, 30), (small, 512, 20)] {
            db.execute(
                "INSERT INTO quota_deferred(project,asset,reason,category,bytes,rev,checked)
                 SELECT project,?,'等待样本','review',?,revision,unixepoch()-?
                 FROM follows WHERE project=?",
                params![asset, bytes, age, s.project],
            )?;
        }
        let at: i64 = db.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
        let account = "a".repeat(64);
        let book = serde_json::json!({
            "account":account,"observed":at,"requested":at,"epoch":1,
            "conflict":false,"pending":false,"wait":null,
            "windows":[{"limit":"codex","label":"primary","minutes":120,
                "reset":at+6000,"used":2,"observed":at}]
        });
        db.execute(
            "UPDATE quota_runtime SET book=?,beat=?,busy=0,resource_ok=1",
            params![book.to_string(), at],
        )?;
        for i in 1..=3 {
            db.execute(
                "INSERT INTO quota_samples VALUES(?,?,'codex','primary',120,'review',512,1,?,1)",
                params![i, account, at],
            )?;
        }
        let choose = |after: &mut i64| {
            select_task(db, after, |id| {
                crate::budget::material_ready(db, id).unwrap()
            })
        };
        let mut after = 0;
        assert_eq!(
            choose(&mut after)?,
            Some((audio, "audio".into(), "extract".into()))
        );
        db.execute("DELETE FROM source_tasks WHERE asset=?", [audio])?;
        assert_eq!(choose(&mut after)?.unwrap().0, small);
        db.execute(
            "UPDATE source_tasks SET state='done' WHERE asset=?",
            [small],
        )?;
        assert!(choose(&mut after)?.is_none());
        assert!(choose(&mut after)?.is_none());
        db.execute("UPDATE quota_samples SET bytes=24000", [])?;
        assert_eq!(choose(&mut after)?.unwrap().0, large);
        db.execute("UPDATE quota_deferred SET checked=unixepoch()", [])?;
        assert!(choose(&mut 0)?.is_none());
        Ok(())
    }

    #[test]
    fn blocked_review_batches_resume_at_the_tail_and_yield_to_extraction() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE assets(id INTEGER PRIMARY KEY);")?;
        init(&db)?;
        let tail = REVIEW_BATCH * 2 + 1;
        for id in 1..=tail {
            db.execute(
                "INSERT INTO source_tasks VALUES(?,'document','review','[]')",
                [id],
            )?;
        }
        let mut after = 0;
        let mut visited = vec![];
        let mut ready = |id| {
            visited.push(id);
            id == tail
        };
        assert!(select_task(&db, &mut after, &mut ready)?.is_none());
        assert_eq!(after, REVIEW_BATCH);
        enqueue(&db, tail + 1, "audio")?;
        assert_eq!(
            select_task(&db, &mut after, &mut ready)?.unwrap().0,
            tail + 1
        );
        assert_eq!(after, REVIEW_BATCH);
        db.execute("DELETE FROM source_tasks WHERE asset=?", [tail + 1])?;
        assert!(select_task(&db, &mut after, &mut ready)?.is_none());
        assert_eq!(select_task(&db, &mut after, &mut ready)?.unwrap().0, tail);
        assert_eq!(visited, (1..=tail).collect::<Vec<_>>());
        Ok(())
    }

    #[test]
    fn checkpoints_cannot_outlive_their_source_or_grant() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = crate::store::Store::open(dir.path())?;
        s.project_select(-1, "出行")?;
        let project = s.project;
        let id = s.upload("时间表.txt", true)?;
        let text = "午后去码头";
        s.append(id, text.as_bytes())?;
        s.finish_upload(id, text.len() as i64)?;
        crate::ingest::build(&s.db, id)?;
        let db = &s.db;
        let count = || {
            db.query_row("SELECT count(*) FROM review_pages", [], |r| {
                r.get::<_, i64>(0)
            })
        };
        let version = || {
            db.query_row(
                "SELECT revision FROM follows WHERE project=?",
                [project],
                |r| r.get::<_, i64>(0),
            )
        };
        let progress = serde_json::json!({"part":[{"line":1,"quote":"码头","text":"码头"}]});
        crate::discovery::authorize(db, project, true)?;
        let initial = version()?;
        assert_eq!(begin_review(db, id, project)?, Some((initial, "{}".into())));
        db.execute(
            "UPDATE follows SET revision=revision+1 WHERE project=?",
            [project],
        )?;
        pause_review(db, id, project, initial, "foreground", &progress)?;
        assert_eq!(count()?, 1);
        pause_review(db, id, project, initial, "history", &progress)?;
        assert_eq!(next_task(db)?.0, id);
        let (now, checked) = begin_review(db, id, project)?.unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&checked)?,
            progress
        );
        pause_review(db, id, project, now, "history", &progress)?;
        assert!(next_task(db).is_err());
        crate::discovery::authorize(db, project, false)?;
        assert_eq!(count()?, 0);
        crate::discovery::authorize(db, project, true)?;
        pause_review(db, id, project, initial, "history", &progress)?;
        assert_eq!(count()?, 0);
        assert_eq!(next_task(db)?.0, id);
        let (current, empty) = begin_review(db, id, project)?.unwrap();
        assert_eq!(empty, "{}");
        pause_review(db, id, project, now, "history", &progress)?;
        assert_eq!(begin_review(db, id, project)?.unwrap().1, "{}");
        assert_eq!(next_task(db)?.0, id);
        pause_review(db, id, project, current, "history", &progress)?;
        assert_eq!(count()?, 1);
        db.execute("DELETE FROM assets WHERE id=?", [id])?;
        assert_eq!(count()?, 0);
        Ok(())
    }
    #[test]
    fn review_preserves_line_numbers_after_unindexed_blank_blocks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut s = crate::store::Store::open(dir.path())?;
        s.project_select(-1, "课程")?;
        let id = s.upload("话题.txt", true)?;
        let text = format!("开场{}更正：北门集合。", "\n".repeat(4000));
        s.append(id, text.as_bytes())?;
        s.finish_upload(id, text.len() as i64)?;
        crate::ingest::build(&s.db, id)?;
        assert_eq!(review_text(&s.db, id)?, text);
        Ok(())
    }
    #[test]
    fn only_superseded_notice_is_retired() {
        let mut files = vec![
            serde_json::json!({"id":2,"notes":[{"attention":true,"replaces":["1:0"]}]}),
            serde_json::json!({"id":1,"notes":[{"attention":true,"text":"old"},{"attention":true,"text":"unrelated"}]}),
        ];
        resolve(&mut files);
        assert_eq!(files[1]["notes"][0]["attention"], false);
        assert_eq!(files[1]["notes"][1]["attention"], true);
        assert_eq!(files[0]["notes"][0]["attention"], true);
    }
    #[test]
    fn project_transcript_uses_original_asset_and_drops_notes_on_delete() -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut s = crate::store::Store::open(home.path())?;
        s.project_select(-1, "lecture")?;
        let id = s.upload("voice.WAV", true)?;
        s.append(id, b"audio")?;
        s.finish_upload(id, 5)?;
        assert_eq!(next_task(&s.db)?, (id, "audio".into(), "extract".into()));
        crate::ingest::source_text(&s.db, id, "[00:00] Intro\n[00:12] Exam")?;
        assert_eq!(next_task(&s.db)?.2, "review");
        assert!(
            s.preview(id, "2")?["text"]
                .as_str()
                .unwrap()
                .contains("[00:12] Exam")
        );
        assert_eq!(s.bytes(id)?, b"audio");
        crate::discovery::authorize(&s.db, s.project, true)?;
        mark_failure(&s.db, id, "review")?;
        assert!(
            s.preview(id, "1")?["text"]
                .as_str()
                .unwrap()
                .contains("Intro")
        );
        assert!(playable(&s.db, id)?);
        crate::discovery::authorize(&s.db, s.project, false)?;
        assert_eq!(
            s.db.query_row("SELECT state FROM source_tasks WHERE asset=?", [id], |r| {
                r.get::<_, String>(0)
            })?,
            "indexed"
        );
        assert_eq!(s.preview(id, "1")?["audio"], true);
        assert!(next_task(&s.db).is_err());
        s.db.execute(
            "UPDATE source_tasks SET state='unreviewed' WHERE asset=?",
            [id],
        )?;
        let project = s.project;
        drop(s);
        let mut s = crate::store::Store::open(home.path())?;
        s.project_select(project, "")?;
        assert_eq!(
            s.db.query_row("SELECT state FROM source_tasks WHERE asset=?", [id], |r| {
                r.get::<_, String>(0)
            })?,
            "indexed"
        );
        assert_eq!(s.preview(id, "1")?["audio"], true);
        crate::discovery::authorize(&s.db, s.project, true)?;
        assert_eq!(next_task(&s.db)?.2, "review");
        s.db.execute("INSERT INTO recordings VALUES(?,1,x'00')", [id])?;
        s.db.execute("INSERT INTO seen_notes VALUES(?,0)", [id])?;
        s.discard(id)?;
        assert!(!playable(&s.db, id)?);
        for table in ["recordings", "seen_notes"] {
            assert_eq!(
                s.db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))?,
                0
            );
        }
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM source_tasks", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        Ok(())
    }
}
