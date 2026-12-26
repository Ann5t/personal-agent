//! Topic labels come from the model. The same user sentence can acquire
//! several labels. Keep separate source rows for archive, restore and purge,
//! but answer and correct once per kind and sentence. Do not fuzzy-match.
use anyhow::Result;
use rusqlite::Connection;

// Same optional sentence endings as Episode::stage(). Keep numbers, case,
// internal spacing, negation and all other punctuation significant.
pub(super) fn key(text: &str) -> &str {
    text.trim_end_matches(['。', '！', '!'])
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
