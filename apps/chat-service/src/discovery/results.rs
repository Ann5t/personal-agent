//! Results are searchable turns. They neither advance the conversation's
//! ordering cursor nor act as user replies. Read receipts name one result.
use super::*;

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS discovery_results(
          seq INTEGER PRIMARY KEY,room INTEGER NOT NULL,origin TEXT NOT NULL,
          created INTEGER NOT NULL DEFAULT(unixepoch()),read_at INTEGER,UNIQUE(room,origin));
        CREATE INDEX IF NOT EXISTS finding_results ON discovery_results(room,seq);
        CREATE VIEW IF NOT EXISTS readable_results AS
          SELECT x.* FROM discovery_results x JOIN rooms r ON r.id=x.room
          JOIN discoveries d ON d.room=x.room JOIN turns t ON t.seq=x.seq AND t.room=x.room
          WHERE r.folder='inbox' AND NOT EXISTS(SELECT 1 FROM source_news n WHERE n.room=x.room AND n.retired=1)
          AND NOT EXISTS(SELECT 1 FROM project_state p WHERE p.project=d.project AND p.folder!='inbox');
        CREATE TRIGGER IF NOT EXISTS result_seen AFTER UPDATE OF read_at ON discovery_results
        WHEN NEW.read_at IS NOT NULL BEGIN DELETE FROM attention WHERE seq=NEW.seq; END;
        CREATE TRIGGER IF NOT EXISTS forget_discovery_result AFTER DELETE ON turns BEGIN
          DELETE FROM discovery_results WHERE seq=OLD.seq;
          DELETE FROM attention WHERE seq=OLD.seq;
        END;
        CREATE TRIGGER IF NOT EXISTS remove_source_results AFTER UPDATE OF retired ON source_news
        WHEN NEW.retired=1 BEGIN
          DELETE FROM turns WHERE seq IN (SELECT seq FROM discovery_results WHERE room=NEW.room);
          DELETE FROM bindings WHERE room=NEW.room;
        END;")?;
    Ok(())
}

/// Call in the transaction recording the final trial or the finished step.
pub fn publish(tx: &Connection, room: i64, origin: &str, body: &str) -> Result<bool> {
    let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM discoveries d JOIN rooms r ON r.id=d.room
        WHERE r.id=?1 AND r.folder='inbox' AND NOT EXISTS(SELECT 1 FROM source_news WHERE room=?1 AND retired=1)
        AND NOT EXISTS(SELECT 1 FROM project_state p WHERE p.project=d.project AND p.folder!='inbox')
        AND NOT EXISTS(SELECT 1 FROM discovery_results WHERE room=?1 AND origin=?2))",
        params![room,origin],|r|r.get(0))?;
    if !valid {
        return Ok(false);
    }
    let seq: i64 = tx.query_row(
        "INSERT INTO turns(seq,room,prompt,reply,state)
        VALUES((SELECT high+1 FROM chat_ids WHERE kind='turn'),?,'',?,'complete') RETURNING seq",
        params![room, body],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO discovery_results(seq,room,origin) VALUES(?,?,?)",
        params![seq, room, origin],
    )?;
    tx.execute(
        "INSERT INTO attention(room,seq,kind) VALUES(?,?,'result')",
        [room, seq],
    )?;
    Ok(true)
}

pub fn list(db: &Connection, room: i64) -> Result<Value> {
    let mut q = db.prepare_cached(
        "SELECT x.seq,x.read_at IS NULL,substr(t.reply,1,72),
        strftime('%m-%d %H:%M',x.created,'unixepoch','localtime') FROM readable_results x
        JOIN turns t ON t.seq=x.seq WHERE x.room=? ORDER BY x.seq DESC",
    )?;
    Ok(Value::Array(
        q.query_map([room], |r| {
            Ok(json!({"seq":r.get::<_,i64>(0)?,
        "unread":r.get::<_,bool>(1)?,"excerpt":r.get::<_,String>(2)?,"date":r.get::<_,String>(3)?}))
        })?
        .collect::<rusqlite::Result<_>>()?,
    ))
}

pub fn detail(db: &Connection, open: Option<(i64, i64)>) -> Result<Option<Value>> {
    let Some((room, seq)) = open else {
        return Ok(None);
    };
    Ok(db.query_row("SELECT r.title,t.reply,x.read_at IS NULL FROM readable_results x JOIN rooms r ON r.id=x.room
         JOIN turns t ON t.seq=x.seq WHERE x.room=? AND x.seq=?", [room,seq],
         |r|Ok(json!({"room":room,"seq":seq,"title":r.get::<_,String>(0)?,"text":r.get::<_,String>(1)?,"unread":r.get::<_,bool>(2)?}))).optional()?)
}
