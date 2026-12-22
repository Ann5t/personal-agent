//! Read-through project memory. Never duplicate chat bodies into a separate index.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead},
    path::Path,
};

pub(crate) fn query(db: &Connection, project: i64, req: &Value) -> Result<Value> {
    ensure!(
        project > 0 || (project == 0 && crate::discovery::allowed(db, 0)),
        "explicit scope required"
    );
    if let Some(hosts) = req.get("public_hosts") {
        return previous_sources(db, project, hosts);
    }
    if let Some(request) = req.get("trace") {
        return crate::history_graph::exploration::read(db, project, request);
    }
    let ids = req["ids"].as_array().context("ids")?;
    ensure!(
        ids.iter().all(|id| id.as_i64().is_some_and(|n| n > 0)),
        "invalid ids"
    );
    let needle = req["query"].as_str().context("query")?.to_lowercase();
    let read = !ids.is_empty();
    // A correction can itself have read the obsolete preference. In that
    // case expose only the owner's still-current verbatim statements.
    let mut q = db.prepare(
        "SELECT t.seq,t.room,
         CASE WHEN EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
              THEN (SELECT group_concat(quote,char(10)) FROM available_statements WHERE source=t.seq)
              ELSE t.prompt END
         FROM turns t JOIN rooms r ON r.id=t.room
         WHERE r.project=?1 AND r.folder IN ('inbox','archive') AND t.state='complete'
         AND t.room NOT IN (SELECT room FROM local_context)
         AND t.prompt<>'' AND (?2 OR t.seq IN (SELECT value FROM json_each(?3))) ORDER BY t.seq"
    )?;
    let mut rows = q.query(params![project, !read, serde_json::to_string(ids)?])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let Some(body) = row.get::<_, Option<String>>(2)? else {
            continue;
        };
        let start = if read || needle.is_empty() {
            0
        } else {
            let lower = body.to_lowercase();
            let Some(i) = lower.find(&needle) else {
                continue;
            };
            lower[..i].chars().count().saturating_sub(28)
        };
        let mut entry = json!({"id":row.get::<_,i64>(0)?,"room":row.get::<_,i64>(1)?});
        if read {
            entry["text"] = body.into()
        } else {
            entry["preview"] = body.chars().skip(start).take(84).collect::<String>().into();
            entry["length"] = body.chars().count().into();
        }
        out.push(entry);
    }
    Ok(Value::Array(out))
}

// Intersect externally reviewed public hosts with live project citations.
// Never export the reply, URL path or a host supplied solely by chat content.
fn previous_sources(db: &Connection, project: i64, hosts: &Value) -> Result<Value> {
    let mut allowed = std::collections::BTreeSet::new();
    for item in hosts.as_array().context("public_hosts")? {
        let host = item.as_str().context("host")?;
        ensure!(
            host.contains('.')
                && host.split('.').all(|part| !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')),
            "invalid host"
        );
        allowed.insert(host);
    }
    let mut result = Vec::new();
    let mut q = db.prepare(
        "SELECT t.reply FROM turns t JOIN rooms r ON r.id=t.room
         WHERE r.project=?1 AND r.folder IN ('inbox','archive') AND t.state='complete'
         AND t.room NOT IN (SELECT room FROM local_context)
         AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
         AND instr(t.reply,'https://')>0 ORDER BY t.seq DESC",
    )?;
    let mut rows = q.query([project])?;
    while !allowed.is_empty() {
        let Some(row) = rows.next()? else { break };
        let body: String = row.get(0)?;
        for link in body.split("https://").skip(1) {
            let host = link
                .split(['/', '?', '#', ')', '>', ' ', '\n'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if allowed.remove(host.as_str()) {
                result.push(host);
            }
        }
    }
    Ok(json!(result))
}

// Only the filtered statements cross this pipe. The temporary view has
// no workspace path and cannot be used for quota operations.
pub fn serve_export() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA temp_store=MEMORY")?;
    let tx = db.transaction()?;
    crate::store::initialize(&tx)?;
    tx.execute_batch(
        "INSERT INTO projects VALUES(1,'export');
        INSERT INTO rooms(id,remote,title,folder,project) VALUES(1,'export','export','archive',1);",
    )?;
    let mut lines = io::stdin().lock().lines();
    {
        let mut insert =
            tx.prepare("INSERT INTO turns(room,prompt,state) VALUES(1,?,'complete')")?;
        while let Some(text) =
            serde_json::from_str::<Option<String>>(&lines.next().context("incomplete export")??)?
        {
            insert.execute([text])?;
        }
    }
    tx.commit()?;
    for line in lines {
        crate::send(
            &mut io::stdout().lock(),
            query(&db, 1, &serde_json::from_str(&line?)?)?,
        )?;
    }
    Ok(())
}

pub fn serve(path: &Path, project: i64) -> Result<()> {
    ensure!(
        path.file_name().is_some_and(|v| v == "chat.sqlite3")
            && crate::store::current_directory(path.parent().unwrap_or(Path::new(".")))?,
        "请选择本版服务数据目录"
    );
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    crate::store::require_current(&db)?;
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        if request.get("quota").is_some() {
            let reply = crate::budget::worker_op(path, project, &request)
                .unwrap_or_else(|_| serde_json::json!({}));
            crate::send(&mut io::stdout().lock(), reply)?;
            continue;
        }
        if std::env::var_os("PA_CHECK_SCOPE").is_some() {
            ensure!(crate::discovery::allowed(&db, project), "scope withdrawn");
        }
        crate::send(&mut io::stdout().lock(), query(&db, project, &request)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prior_hosts_follow_project_scope() -> Result<()> {
        let db = Connection::open_in_memory()?;
        crate::store::initialize(&db)?;
        db.execute_batch("INSERT INTO rooms(id,project,folder,remote,title)
        VALUES(1,1,'archive','a','a'),(2,2,'inbox','b','b');
        INSERT INTO turns(room,reply,state,prompt) VALUES(1,'https://example.org/path?k=private https://other.org/','complete','sample'),
        (2,'https://excluded.org/','complete','sample'),(1,'https://excluded.org@other.org/','complete','sample');")?;
        let req = json!({"public_hosts":["example.org","excluded.org"]});
        assert_eq!(query(&db, 1, &req)?, json!(["example.org"]));
        db.execute("UPDATE rooms SET folder='trash' WHERE id=1", [])?;
        assert_eq!(query(&db, 1, &req)?, json!([]));
        Ok(())
    }

    #[test]
    fn late_match_and_scope_changes() -> Result<()> {
        let db = Connection::open_in_memory()?;
        crate::store::initialize(&db)?;
        db.execute_batch("INSERT INTO rooms(id,project,folder,remote,title)
          VALUES(1,1,'archive','a','a'),(2,2,'inbox','b','b'),(3,1,'trash','c','c');
          INSERT INTO turns(seq,room,prompt,state) VALUES(2,2,'private','complete'),(3,3,'trash','complete'),(4,1,'draft','running');")?;
        let text = format!("{}尾部", "课".repeat(180000));
        db.execute(
            "INSERT INTO turns(seq,room,prompt,state) VALUES(1,1,?,'complete')",
            [&text],
        )?;
        let all = json!({"ids":[1,2,3,4],"query":""});
        let found = query(&db, 1, &json!({"ids":[],"query":"尾部"}))?;
        assert!(found[0]["preview"].as_str().unwrap().contains("尾部"));
        let result = query(&db, 1, &all)?;
        assert_eq!(result.as_array().unwrap().len(), 1);
        assert_eq!(result[0]["text"], text);
        db.execute("UPDATE rooms SET folder='trash' WHERE id=1", [])?;
        assert_eq!(query(&db, 1, &all)?, json!([]));
        assert!(query(&db, 0, &all).is_err());
        Ok(())
    }
}
