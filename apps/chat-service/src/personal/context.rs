//! Invalidate model context, never the owner's copy of the conversation.
//! Explicit reads have citations. Thread continuity and the short excerpt
//! supplied on rebuild are dependencies too, but must not invent citations.
use anyhow::Result;
use rusqlite::Connection;

pub(super) fn schema(db: &Connection) -> Result<()> {
    let upgrade: bool = db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='context_links')",
        [],
        |r| r.get(0),
    )?;
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS context_links(turn INTEGER PRIMARY KEY,source INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS context_source ON context_links(source,turn);
        CREATE TRIGGER IF NOT EXISTS forget_context AFTER DELETE ON turns BEGIN
            DELETE FROM context_links WHERE turn=OLD.seq OR source=OLD.seq;
            DELETE FROM stale_personal WHERE turn=OLD.seq;
        END;
        CREATE TRIGGER IF NOT EXISTS detach_history BEFORE DELETE ON prior_reads BEGIN
            INSERT OR IGNORE INTO stale_personal VALUES(OLD.turn);
        END;
        CREATE TRIGGER IF NOT EXISTS refresh_discovery AFTER INSERT ON stale_personal BEGIN
            UPDATE follows SET revision=revision+1 WHERE project=(
                SELECT r.project FROM turns t JOIN rooms r ON r.id=t.room WHERE t.seq=NEW.turn);
        END;
        CREATE TRIGGER IF NOT EXISTS invalidate_context AFTER INSERT ON stale_personal BEGIN
            INSERT OR IGNORE INTO stale_personal
            SELECT id FROM (
                WITH RECURSIVE affected(id) AS (
                  VALUES(NEW.turn)
                  UNION SELECT p.turn FROM affected a JOIN prior_reads p ON p.source=a.id
                  UNION SELECT p.turn FROM affected a JOIN context_links p ON p.source=a.id)
                SELECT id FROM affected)
            WHERE id NOT IN (SELECT turn FROM stale_personal);
        END;",
    )?;
    if upgrade {
        // Older databases retained explicit reads. Do not guess which earlier
        // turns the model actually resumed when that information is missing.
        tx.execute_batch(
            "
            UPDATE follows SET revision=revision+1 WHERE project IN (
                SELECT r.project FROM stale_personal s JOIN turns t ON t.seq=s.turn
                JOIN rooms r ON r.id=t.room);
            INSERT OR IGNORE INTO stale_personal
            SELECT p.turn FROM prior_reads p JOIN stale_personal s ON p.source=s.turn
            WHERE p.turn NOT IN (SELECT turn FROM stale_personal);",
        )?;
    }
    tx.commit()?;
    Ok(())
}
