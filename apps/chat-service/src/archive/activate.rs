//! Materialise exactly the scope the owner picked. A continuation has a fresh
//! local thread with no binding and cannot run anything on its own.
use super::*;
use crate::{personal, projects};
use uuid::Uuid;

fn linked(db: &Connection, source: &str, kind: &str, uid: &str) -> Result<Option<i64>> {
    Ok(db
        .query_row(
            "SELECT dest FROM old_links WHERE source=? AND kind=? AND uid=?",
            params![source, kind, uid],
            |r| r.get(0),
        )
        .optional()?)
}
fn remember(db: &Connection, source: &str, kind: &str, uid: &str, dest: i64) -> Result<()> {
    db.execute(
        "INSERT INTO old_links(source,kind,uid,dest) VALUES(?,?,?,?)",
        params![source, kind, uid, dest],
    )?;
    Ok(())
}
fn title(value: &str, alt: &str) -> String {
    let plain = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.is_empty() {
        alt.to_string()
    } else {
        plain.chars().take(50).collect()
    }
}

fn project(db: &Connection, src: &str, uid: &str) -> Result<i64> {
    if uid.is_empty() {
        return Ok(0);
    }
    if let Some(id) = linked(db, src, "project", uid)? {
        ensure!(projects::active(db, id)?, "inactive");
        return Ok(id);
    }
    let name = db
        .query_row(
            "SELECT title FROM old_current WHERE source=? AND kind='project' AND uid=?",
            params![src, uid],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .unwrap_or_default();
    let mut name = title(&name, "迁入项目");
    let base = name.clone();
    let mut i = 1;
    // Apply the normal project's name equivalence rules. Never merge by title.
    while !projects::name_available(db, &name)? {
        i += 1;
        name = format!("{base} ({i})");
    }
    let id = projects::create(db, &name)?;
    remember(db, src, "project", uid, id)?;
    Ok(id)
}

fn room(db: &Connection, project: i64, label: &str, archived: bool) -> Result<i64> {
    db.execute(
        "INSERT INTO rooms(id,remote,title,project,reader,folder)
 VALUES((SELECT high+1 FROM chat_ids WHERE kind='room'),?,?,?,1,?)",
        params![
            format!("old-{}", Uuid::new_v4()),
            label,
            project,
            if archived { "archive" } else { "inbox" }
        ],
    )?;
    Ok(db.last_insert_rowid())
}

fn turn(db: &Connection, room: i64, prompt: &str, reply: &str) -> Result<i64> {
    db.execute(
        "INSERT INTO turns(seq,room,prompt,reply,state) VALUES
 ((SELECT high+1 FROM chat_ids WHERE kind='turn'),?,?,?,'complete')",
        params![room, prompt, reply],
    )?;
    let id = db.last_insert_rowid();
    db.execute("UPDATE rooms SET last_seq=? WHERE id=?", [id, room])?;
    Ok(id)
}

fn copy_thread(db: &Connection, src: &str, chat: &str, p: &str, room: i64) -> Result<i64> {
    let mut q=db.prepare("SELECT role,body,project FROM old_current WHERE kind='message' AND source=? AND chat=? AND selected ORDER BY ordinal,id")?;
    let mut rows = q.query([src, chat])?;
    let mut user = None::<String>;
    let mut last = 0;
    while let Some(r) = rows.next()? {
        let project: String = r.get(2)?;
        ensure!(project.is_empty() || project == p, "scope");
        let text: String = r.get(1)?;
        if r.get::<_, String>(0)? == "user" {
            if let Some(prompt) = user.replace(text) {
                last = turn(db, room, &prompt, "")?;
            }
        } else {
            last = turn(db, room, user.take().as_deref().unwrap_or(""), &text)?;
        }
    }
    if let Some(prompt) = user {
        last = turn(db, room, &prompt, "")?;
    }
    ensure!(last > 0, "branch");
    Ok(last)
}

const BRANCH_FILES: &str = "SELECT title,digest,size,chat,uid,id FROM old_branch_files WHERE source=?1
 AND digest!='' AND ((?2!='' AND project=?2 AND chat='') OR (?3!='' AND chat=?3 AND (project=?2 OR project='')))
 ORDER BY id";

// Each id denotes an immutable revision, including the file digest, owner and node.
// Hash the exact same ordered set used for copying, without loading file bodies.
fn signature(db: &Connection, src: &str, p: &str, chat: &str, with_files: bool) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(p.as_bytes());
    hash.update([0]);
    let mut q=db.prepare("SELECT id FROM old_current WHERE kind='message' AND source=? AND chat=? AND selected ORDER BY ordinal,id")?;
    for id in q.query_map([src, chat], |r| r.get::<_, i64>(0))? {
        hash.update(id?.to_be_bytes());
    }
    if with_files {
        hash.update([0]);
        let mut q = db.prepare(BRANCH_FILES)?;
        for id in q.query_map(params![src, p, chat], |r| r.get::<_, i64>(5))? {
            hash.update(id?.to_be_bytes());
        }
    }
    Ok(hex(&hash.finalize()))
}

fn files(
    db: &Connection,
    src: &str,
    p: &str,
    chat: &str,
    project: i64,
    room: i64,
    last: i64,
) -> Result<usize> {
    let mut q = db.prepare(BRANCH_FILES)?;
    let mut entries = q.query(params![src, p, chat])?;
    let mut copied = 0;
    while let Some(r) = entries.next()? {
        let sha: String = r.get(1)?;
        let size: i64 = r.get(2)?;
        let private = !r.get::<_, String>(3)?.is_empty();
        let file_room = private.then_some(room);
        let file_turn = private.then_some(last);
        ensure!(
            if private {
                room > 0 && last > 0
            } else {
                project > 0
            },
            "scope"
        );
        let uid: String = r.get(4)?;
        let name = title(&r.get::<_, String>(0)?.replace(['\\', '/'], "_"), "旧附件");
        let existing = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM assets a JOIN uploads u ON a.id=u.asset
   WHERE project=? AND room IS ? AND u.digest=? AND a.kind!='loading')",
            params![project, file_room, sha],
            |r| r.get::<_, bool>(0),
        )?;
        if existing {
            continue;
        }
        // No file name is ever used as a path. Old URLs and recordings are kept
        // offline. Only the usual local, read-only indexer receives their bytes.
        ensure!(
            db.query_row(
                "SELECT sum(length(data)) FROM old_bytes WHERE digest=?",
                [&sha],
                |r| r.get::<_, Option<i64>>(0)
            )? == Some(size),
            "object"
        );
        db.execute("INSERT INTO material_ids DEFAULT VALUES", [])?;
        let asset = db.last_insert_rowid();
        db.execute("INSERT INTO assets(id,project,room,turn,name,bytes,kind) VALUES(?,?,?,?,?,?,'indexing')",
    params![asset,project,file_room,file_turn,name,size])?;
        db.execute("INSERT INTO uploads VALUES(?,?,?)", params![asset, "", sha])?;
        db.execute("INSERT INTO parts(asset,data) SELECT ?,data FROM old_bytes WHERE digest=? ORDER BY pos",params![asset,sha])?;
        db.execute(
            "INSERT INTO old_copies(asset,source,uid) VALUES(?,?,?)",
            params![asset, src, uid],
        )?;
        copied += 1;
    }
    Ok(copied)
}

fn memory(db: &Connection, src: &str, uid: &str, d: &Value, v: &Value) -> Result<Value> {
    ensure!(
        d["role"] == "user"
            && ((d["kind"] == "memory"
                && !matches!(
                    d["state"].as_str(),
                    Some("inferred" | "retired" | "superseded" | "rejected" | "hypothesis")
                ))
                || (d["kind"] == "message" && d["selected"] == true))
            && d["more"] == false,
        "memory"
    );
    let text = d["body"].as_str().context("memory")?.trim();
    let topic = v["topic"].as_str().context("memory")?.trim().to_lowercase();
    ensure!(!text.contains("[已隐去]") && !text.is_empty(), "memory");
    let key = json!([d["kind"], uid]).to_string();
    ensure!(linked(db, src, "memory", &key)?.is_none(), "remembered");
    // An old export cannot roll back a correction, even when re-labelled.
    ensure!(
        !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM personal WHERE topic=? OR rtrim(quote,'。！!')=rtrim(?,'。！!'))",
            params![topic, text],
            |r| r.get::<_, bool>(0)
        )?,
        "conflict"
    );
    let label = title(
        &format!(
            "已核对 · {} · {topic}",
            d["label"].as_str().unwrap_or_default()
        ),
        "旧记忆",
    );
    let id = room(db, 0, &label, true)?;
    let seq = turn(db, id, text, "")?;
    personal::adopt(db, seq, text, &topic).map_err(|_| anyhow::anyhow!("memory"))?;
    remember(db, src, "memory", &key, id)?;
    Ok(json!({"mode":"adopted","room":id}))
}

fn summary(db: &Connection, id: i64, src: &str, d: &Value) -> Result<Value> {
    ensure!(
        d["state"] == "summary"
            && d["role"] == "assistant"
            && matches!(d["kind"].as_str(), Some("memory" | "task" | "project")),
        "scope"
    );
    let key = id.to_string();
    if let Some(seq) = linked(db, src, "summary", &key)? {
        let (room, dest): (i64, i64) = db
            .query_row(
                "SELECT r.id,r.project FROM turns t JOIN rooms r ON t.room=r.id
                 WHERE t.seq=? AND r.folder='inbox'",
                [seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .context("inactive")?;
        ensure!(dest == 0 || projects::active(db, dest)?, "inactive");
        return Ok(json!({"mode":"open","room":room,"project":dest,"existing":true}));
    }
    let p = if d["kind"] == "project" {
        &d["uid"]
    } else {
        &d["project"]
    };
    let p = p.as_str().context("scope")?;
    ensure!(p.is_empty() || d["project_id"] != 0, "scope");
    let dest = project(db, src, p)?;
    let heading = d["title"].as_str().unwrap_or("");
    let room = room(db, dest, &title(heading, "交接摘要"), false)?;
    let (source, at, body): (String, String, String) = db.query_row(
        "SELECT label,stamp,body FROM old_current WHERE id=? AND source=?",
        params![id, src],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let at = if at.is_empty() { "时间未知" } else { &at };
    let reply = format!(
        "旧助手交接摘要 · {source} · {at}\n无原件，内容未核实，仅供参考。旧任务和授权未生效。\n\n{heading}\n{body}"
    );
    let seq = turn(db, room, "", &reply)?;
    remember(db, src, "summary", &key, seq)?;
    Ok(json!({"mode":"open","room":room,"project":dest,"existing":false}))
}

pub(super) fn apply(db: &Connection, id: i64, action: &str, v: &Value) -> Result<Value> {
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    let d = catalog::detail(&tx, id, 0)?;
    ensure!(
        v["confirm"] == true && d["latest"] == id && v["stamp"] == d["stamp"],
        "changed"
    );
    let src = d["source"].as_str().context("source")?;
    let uid = d["uid"].as_str().context("uid")?;
    if action == "summary" {
        let out = summary(&tx, id, src, &d)?;
        tx.commit()?;
        return Ok(out);
    }
    ensure!(d["state"] != "summary", "scope");
    if action == "adopt" {
        let out = memory(&tx, src, uid, &d, v)?;
        tx.commit()?;
        return Ok(out);
    }
    let is_project = action == "project";
    let with_files = action != "chat";
    ensure!(
        (is_project && d["kind"] == "project") || (!is_project && d["kind"] == "chat"),
        "scope"
    );
    let p = if is_project {
        uid
    } else {
        d["project"].as_str().unwrap_or_default()
    };
    let signature = if is_project {
        String::new()
    } else {
        let sig = signature(&tx, src, p, uid, with_files)?;
        // Preserve the copied room. Only the shortcut expires.
        tx.execute(
            "DELETE FROM old_links WHERE source=? AND kind=? AND uid=? AND signature!=?",
            params![src, action, uid, sig],
        )?;
        sig
    };
    let existing = linked(&tx, src, action, uid)?;
    if let Some(room) = existing
        && !is_project
    {
        ensure!(
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM rooms WHERE id=? AND folder='inbox')",
                [room],
                |r| r.get::<_, bool>(0)
            )?,
            "inactive"
        );
        return Ok(json!({"mode":"open","room":room,"existing":true}));
    }
    let dest = if with_files { project(&tx, src, p)? } else { 0 };
    let (room, last, chat) = if is_project {
        (0, 0, "")
    } else {
        let title = title(d["title"].as_str().unwrap_or(""), "旧对话");
        let id = room(&tx, dest, &title, false)?;
        let seq = copy_thread(&tx, src, uid, p, id)?;
        remember(&tx, src, action, uid, id)?;
        tx.execute(
            "UPDATE old_links SET signature=? WHERE source=? AND kind=? AND uid=?",
            params![signature, src, action, uid],
        )?;
        (id, seq, uid)
    };
    let copied = if with_files {
        files(&tx, src, p, chat, dest, room, last)?
    } else {
        0
    };
    tx.commit()?;
    Ok(
        json!({"mode":"open","room":room,"project":dest,"files":copied,"existing":existing.is_some()}),
    )
}
