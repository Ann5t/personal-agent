//! Topic labels come from the model. The same user sentence can acquire
//! several labels. Keep separate source rows for archive, restore and purge,
//! but answer and correct once per kind and sentence. Do not fuzzy-match.
use anyhow::Result;
use rusqlite::Connection;

// Same optional sentence endings as standalone(). Keep numbers, case,
// internal spacing, negation and all other punctuation significant.
pub(super) fn key(text: &str) -> &str {
    text.trim_end_matches(['。', '！', '!'])
}

pub(super) fn upgrade(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    // Only act when an older database proves a replacement: the same turn
    // read the retired id and wrote its successor under the original topic.
    // Do not invalidate a later, deliberate change back to the old wording.
    if tx.execute("INSERT OR IGNORE INTO personal_checks VALUES(2)", [])? == 1 {
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS personal_sentence ON personal(kind,rtrim(quote,'。！!'),retired);
             UPDATE personal SET retired=1 WHERE id IN (
              SELECT duplicate.id FROM personal original
              JOIN personal_reads read ON read.entry=original.id
              JOIN personal_sources src ON src.source=read.turn
              JOIN personal replacement ON replacement.id=src.entry AND replacement.topic=original.topic
              JOIN personal duplicate ON duplicate.kind=original.kind
                AND rtrim(duplicate.quote,'。！!')=rtrim(original.quote,'。！!')
              WHERE original.retired=1 AND replacement.id>original.id
                AND (replacement.kind<>original.kind OR rtrim(replacement.quote,'。！!')<>rtrim(original.quote,'。！!'))
                AND duplicate.retired=0 AND duplicate.id<replacement.id
                AND NOT EXISTS(SELECT 1 FROM personal_sources WHERE entry=duplicate.id AND source>=read.turn)
             );",
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn obsolete(db: &Connection, kind: &str, quote: &str) -> Result<bool> {
    // Repeating an explicitly reinstated sentence may add another source.
    // Otherwise require the model to read and replace the *current* entry.
    Ok(db.query_row(
        "SELECT coalesce(min(retired),0) FROM personal
         WHERE kind=? AND rtrim(quote,'。！!')=?",
        [kind, key(quote)],
        |row| row.get(0),
    )?)
}

pub(super) fn retire(db: &Connection, kind: &str, quote: &str) -> Result<()> {
    // Include temporarily hidden sources. Restoring a room should never
    // bring back a statement already corrected through another source.
    db.execute(
        "UPDATE personal SET retired=1 WHERE kind=? AND rtrim(quote,'。！!')=? AND retired=0",
        [kind, key(quote)],
    )?;
    Ok(())
}

// The losing turn may already contain the previous statement verbatim.
// Keep the conversation visible but never seed another model thread with it.
pub(super) fn conflict(db: &Connection, turn: i64) -> Result<()> {
    db.execute("INSERT OR IGNORE INTO stale_personal VALUES(?)", [turn])?;
    crate::recall::record(db, turn, "memory_conflict")
}
