//! Read-through project memory. Never duplicate chat bodies into a separate index.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead},
    path::Path,
};

// Standalone imports contain only user messages. A live server also knows
// which past answers have been superseded or lost access to their sources.
fn has_context(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='stale_personal')",
        [],
        |r| r.get(0),
    )?)
}

// Standalone exports predate the local-only marker. A project grant does
// not grant access to restricted conversations or the hosts they cited.
fn chat_scope(db: &Connection) -> Result<&'static str> {
    Ok(
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='local_context')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            "AND t.room NOT IN (SELECT room FROM local_context)"
        } else {
            ""
        },
    )
}

pub(crate) fn query(db: &Connection, project: i64, req: &Value) -> Result<Value> {
    ensure!(
        project > 0 || (project == 0 && crate::discovery::allowed(db, 0)),
        "explicit scope required"
    );
    if let Some(hosts) = req.get("public_hosts") {
        return previous_sources(db, project, hosts);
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
    let prompt = if has_context(db)? {
        "CASE WHEN EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
              THEN (SELECT group_concat(quote,char(10)) FROM available_statements WHERE source=t.seq)
              ELSE t.prompt END"
    } else {
        "t.prompt"
    };
    let scope = chat_scope(db)?;
    let mut q = db.prepare(&format!(
        "SELECT t.seq,t.room,{prompt} FROM turns t JOIN rooms r ON r.id=t.room
        WHERE r.project=?1 AND r.folder IN ('inbox','archive') AND t.state='complete'
        {scope} AND t.prompt<>'' AND (?2 OR t.seq IN (SELECT value FROM json_each(?3))) ORDER BY t.seq"
    ))?;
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
    let current = if has_context(db)? {
        "AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)"
    } else {
        ""
    };
    let scope = chat_scope(db)?;
    let mut q = db.prepare(&format!(
        "SELECT t.reply FROM turns t JOIN rooms r ON r.id=t.room
         WHERE r.project=?1 AND r.folder IN ('inbox','archive') AND t.state='complete'
         {scope} {current} AND instr(t.reply,'https://')>0 ORDER BY t.seq DESC"
    ))?;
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

pub fn serve(path: &Path, project: i64) -> Result<()> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    crate::store::require_reviewed(&db)?;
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
        db.execute_batch("CREATE TABLE rooms(id,project,folder);CREATE TABLE turns(seq INTEGER PRIMARY KEY,room,reply,state);
        INSERT INTO rooms VALUES(1,1,'archive'),(2,2,'inbox');
        INSERT INTO turns(room,reply,state) VALUES(1,'https://example.org/path?k=private https://other.org/','complete'),
        (2,'https://excluded.org/','complete'),(1,'https://excluded.org@other.org/','complete');")?;
        let req = json!({"public_hosts":["example.org","excluded.org"]});
        assert_eq!(query(&db, 1, &req)?, json!(["example.org"]));
        db.execute("UPDATE rooms SET folder='trash' WHERE id=1", [])?;
        assert_eq!(query(&db, 1, &req)?, json!([]));
        Ok(())
    }

    #[test]
    fn late_match_and_scope_changes() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE rooms(id,project,folder);CREATE TABLE turns(seq,room,prompt,state);
          INSERT INTO rooms VALUES(1,1,'archive'),(2,2,'inbox'),(3,1,'trash');
          INSERT INTO turns VALUES(2,2,'private','complete'),(3,3,'trash','complete'),(4,1,'draft','running');")?;
        let text = format!("{}尾部", "课".repeat(180000));
        db.execute("INSERT INTO turns VALUES(1,1,?,'complete')", [&text])?;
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
