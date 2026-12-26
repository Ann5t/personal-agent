//! Deleting a conversation is not a request to undo its edits.
//! Run inside the deletion transaction, before removing any assets or turns.
use super::*;

const DETACHED: &str = "修订已保留，原讨论或依据已删除";

/// Only these messages, never database errors, may be shown verbatim.
#[derive(Debug)]
pub(crate) struct Notice(String);

impl std::fmt::Display for Notice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Notice {}

// Removing a link must not make an inaccessible manuscript visible in
// another scope, even if the link is not the original request.
fn check_entries(db: &Connection, room: Option<i64>, project: Option<i64>) -> Result<()> {
    let conflict = db
        .query_row(
            "SELECT d.id,d.version,r.project<>d.project FROM documents d
         JOIN turns s ON s.seq=d.source JOIN document_links l ON l.doc=d.id
         JOIN turns t ON t.seq=l.turn JOIN rooms r ON r.id=t.room
         WHERE (d.project=?2 OR r.project=?2 OR d.id IN (
             SELECT x.doc FROM document_links x JOIN turns y ON x.turn=y.seq WHERE y.room=?1))
         AND (r.project<>d.project OR (t.room<>s.room AND EXISTS(
             SELECT 1 FROM local_context WHERE room IN(t.room,s.room)))) LIMIT 1",
            params![room, project],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, bool>(2)?)),
        )
        .optional()?;
    if let Some((doc, version, moved)) = conflict {
        let title = current(db, doc, version)?.0;
        let action = if moved {
            "编辑入口不在原项目。请先恢复，再把编辑对话移回原项目。"
        } else {
            "有编辑入口仅限本对话。请先恢复，核对各对话的使用范围。"
        };
        bail!(Notice(format!("文稿《{title}》{action}")));
    }
    Ok(())
}

pub(crate) fn affected(db: &Connection, room: i64) -> Result<Vec<i64>> {
    let mut stmt = db.prepare(
        "SELECT DISTINCT l.doc FROM document_links l JOIN turns t ON l.turn=t.seq WHERE t.room=?",
    )?;
    Ok(stmt
        .query_map([room], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

fn sever_version(db: &Connection, doc: i64, version: i64) -> Result<()> {
    // Accepting a proposal wrote a separate owner edit. Removing its discussion
    // (including the proposal text) cannot change that edit or its print hash.
    db.execute(
        "DELETE FROM document_reviews WHERE doc=? AND proposed_at=?",
        [doc, version],
    )?;
    db.execute(
        "UPDATE document_versions SET author=-1,detail=? WHERE doc=? AND version=?",
        params![DETACHED, doc, version],
    )?;
    db.execute(
        "UPDATE document_links SET reason=? WHERE doc=? AND version=?",
        params![DETACHED, doc, version],
    )?;
    Ok(())
}

// Keep the committed text of a completed job, but discard evidence and authority
// from the deleted scope. Explicit removal of an individual original still goes
// through withdraw_revision_file, as do device and source revocation.
fn unlink_runs(db: &Connection, room: Option<i64>, project: Option<i64>) -> Result<()> {
    let mut stmt = db.prepare(
        "SELECT r.id,w.id,coalesce(r.companion,w.doc),r.version,r.companion IS NOT NULL
         FROM document_runs r JOIN document_tasks w ON w.id=r.task
         WHERE w.project=?2 OR w.room=?1 OR EXISTS(
           SELECT 1 FROM document_bases b JOIN turns t ON t.seq=b.turn
           WHERE b.run=r.id AND t.room=?1)",
    )?;
    let rows = stmt
        .query_map(params![room, project], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (run, task, doc, version, child) in rows {
        if let Some(version) = version {
            sever_version(db, doc, version)?;
            db.execute(
                "INSERT OR IGNORE INTO document_withdrawals
                 SELECT ?1,?2,b.asset,CASE WHEN ?3 THEN b.turn ELSE 0 END
                 FROM document_bases b LEFT JOIN assets a ON a.id=b.asset
                 WHERE b.run=?4 AND ((a.id IS NOT NULL AND a.room IS NULL) OR (?3 AND b.turn>0))",
                params![doc, version, child, run],
            )?;
        }
        if child {
            db.execute(
                "UPDATE documents SET goal='保留的考场摘录 · '||id WHERE id=?",
                [doc],
            )?;
        }
        db.execute("UPDATE document_tasks SET state='closed',dirty=0,reason='来源已删除，已停止跟进' WHERE id=?", [task])?;
        db.execute(
            "UPDATE document_runs SET companion=NULL,version=NULL WHERE id=?",
            [run],
        )?;
        db.execute("DELETE FROM document_runs WHERE id=?", [run])?;
    }
    Ok(())
}

/// Move only the manuscript and its existing entries. Project 0 normally
/// allows discovery by all independent rooms; never use that default here.
pub(crate) fn project(db: &Connection, project: i64) -> Result<()> {
    ensure!(project > 0 && !db.is_autocommit(), "purge transaction");
    check_entries(db, None, Some(project))?;
    unlink_runs(db, None, Some(project))?;
    db.execute(
        "DELETE FROM document_withdrawals WHERE asset IN
        (SELECT id FROM assets WHERE project=? AND room IS NULL)",
        [project],
    )?;
    db.execute("DELETE FROM document_tasks WHERE project=?", [project])?;
    // A reference moved out before deletion must not acquire access merely
    // because both conversations now happen to have project = 0.
    db.execute(
        "DELETE FROM document_citations AS c WHERE EXISTS(
        SELECT 1 FROM documents d JOIN turns t ON t.seq=c.turn JOIN rooms r ON r.id=t.room
        WHERE d.id=c.doc AND (d.project=?1 OR r.project=?1) AND d.project<>r.project)",
        [project],
    )?;
    db.execute(
        "DELETE FROM document_reads WHERE doc IN(SELECT id FROM documents WHERE project=?)",
        [project],
    )?;
    db.execute(
        "DELETE FROM document_intents WHERE doc IN(SELECT id FROM documents WHERE project=?)",
        [project],
    )?;
    db.execute(
        "UPDATE documents SET project=0,scope='linked' WHERE project=?",
        [project],
    )?;
    Ok(())
}

fn private_copy(db: &Connection, doc: i64, version: i64) -> Result<i64> {
    let (title, _) = current(db, doc, version)?;
    let room: i64 = db.query_row(
        "INSERT INTO rooms(id,remote,title,reader)
        VALUES((SELECT high+1 FROM chat_ids WHERE kind='room'),?,?,1) RETURNING id",
        params![
            uuid::Uuid::new_v4().to_string(),
            format!("保留文稿 · {title}")
        ],
        |r| r.get(0),
    )?;
    db.execute("INSERT INTO local_context VALUES(?)", [room])?;
    let turn: i64 = db.query_row(
        "INSERT INTO turns(seq,room,prompt,reply,state)
        VALUES((SELECT high+1 FROM chat_ids WHERE kind='turn'),?,'',
        '原对话已删除。这里仅保留文稿、版本和打印记录，不会继续原来的委托。','complete') RETURNING seq",
        [room],|r|r.get(0),
    )?;
    db.execute("UPDATE rooms SET last_seq=? WHERE id=?", [turn, room])?;
    link(db, doc, version, turn, "保留的文稿")?;
    Ok(turn)
}

pub(crate) fn room(db: &Connection, room: i64, discard: Option<(i64, i64)>) -> Result<()> {
    ensure!(!db.is_autocommit(), "purge transaction");
    let owned = db.prepare(
        "SELECT d.id,d.version,d.scope FROM documents d JOIN turns t ON t.seq=d.source WHERE t.room=?",
    )?.query_map([room], |r| Ok((r.get::<_,i64>(0)?, r.get::<_,i64>(1)?, r.get::<_,String>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if let Some((doc, version)) = discard {
        ensure!(
            owned
                .iter()
                .any(|(id, v, scope)| *id == doc && *v == version && scope == "private"),
            "stale confirmation"
        );
    }
    check_entries(db, Some(room), None)?;
    unlink_runs(db, Some(room), None)?;
    db.execute(
        "DELETE FROM document_withdrawals WHERE notice IN
        (SELECT seq FROM turns WHERE room=?)",
        [room],
    )?;
    let versions = db.prepare(
        "SELECT v.doc,v.version FROM document_versions v JOIN turns t ON t.seq=v.author WHERE t.room=?",
    )?.query_map([room],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (doc, version) in versions {
        sever_version(db, doc, version)?;
    }
    for (doc, version, scope) in owned {
        if scope == "private" {
            ensure!(
                discard == Some((doc, version)),
                "confirm private manuscript"
            );
            db.execute("DELETE FROM documents WHERE id=?", [doc])?;
            continue;
        }
        // A read-only citation is never promoted. Prefer an active editor.
        let editor = db.query_row(
            "SELECT l.turn FROM document_links l JOIN document_members h ON h.seq=l.turn
            JOIN rooms r ON r.id=h.room JOIN documents d ON d.id=l.doc
            WHERE l.doc=?1 AND h.room!=?2 AND h.project=d.project
            AND NOT EXISTS(SELECT 1 FROM local_context WHERE room IN(h.room,?2))
            ORDER BY CASE r.folder WHEN 'inbox' THEN 0 WHEN 'archive' THEN 1 ELSE 2 END,l.version DESC,l.turn LIMIT 1",
            [doc,room], |r|r.get::<_,i64>(0),
        ).optional()?;
        let (source, scope) = if let Some(turn) = editor {
            (turn, "linked")
        } else {
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM document_links l JOIN turns t ON t.seq=l.turn
                WHERE l.doc=? AND t.room<>?)",
                [doc, room],
                |r| r.get::<_, bool>(0),
            )? {
                let title = current(db, doc, version)?.0;
                bail!(Notice(format!(
                    "文稿《{title}》的其他编辑入口暂不可用。请先恢复相关对话或项目。"
                )));
            }
            (private_copy(db, doc, version)?, "private")
        };
        db.execute("UPDATE documents SET source=?1,scope=?2,project=(SELECT r.project FROM turns t JOIN rooms r ON t.room=r.id WHERE t.seq=?1),
            goal='保留的协作文稿 · '||id WHERE id=?3",params![source,scope,doc])?;
        if scope == "private" {
            db.execute("DELETE FROM document_citations WHERE doc=?", [doc])?;
            db.execute("DELETE FROM document_tasks WHERE doc=?", [doc])?;
        }
    }
    db.execute("DELETE FROM document_requests WHERE origin IN (SELECT 'turn/'||seq FROM turns WHERE room=?)",[room])?;
    db.execute("DELETE FROM document_reads WHERE doc IN (SELECT l.doc FROM document_links l JOIN turns t ON t.seq=l.turn WHERE t.room=?)",[room])?;
    db.execute("DELETE FROM document_intents WHERE doc IN (SELECT l.doc FROM document_links l JOIN turns t ON t.seq=l.turn WHERE t.room=?)",[room])?;
    Ok(())
}
