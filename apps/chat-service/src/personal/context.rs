//! Invalidate model context, never the owner's copy of the conversation.
//! Explicit reads have citations. Thread continuity and the short excerpt
//! supplied on rebuild are dependencies too, but must not invent citations.
use anyhow::Result;
use rusqlite::Connection;

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
        CREATE TABLE context_links(turn INTEGER PRIMARY KEY,source INTEGER NOT NULL);
        CREATE INDEX context_source ON context_links(source,turn);
        CREATE TRIGGER forget_context AFTER DELETE ON turns BEGIN
            DELETE FROM context_links WHERE turn=OLD.seq OR source=OLD.seq;
            DELETE FROM stale_personal WHERE turn=OLD.seq;
        END;
        CREATE TRIGGER detach_history BEFORE DELETE ON prior_reads BEGIN
            INSERT OR IGNORE INTO stale_personal VALUES(OLD.turn);
        END;
        CREATE TRIGGER refresh_discovery AFTER INSERT ON stale_personal BEGIN
            UPDATE follows SET revision=revision+1 WHERE project=(
                SELECT r.project FROM turns t JOIN rooms r ON r.id=t.room WHERE t.seq=NEW.turn
                AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=t.room));
        END;
        CREATE TRIGGER invalidate_context AFTER INSERT ON stale_personal BEGIN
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

    Ok(())
}
