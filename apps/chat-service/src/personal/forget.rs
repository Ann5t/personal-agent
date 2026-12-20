//! An owner action on a visible quotation. No model tool can call it.
//! Keep a one-way match key so changing a topic or replaying an old import
//! cannot silently recreate a removed sentence.
use super::copies;
use anyhow::{Result, ensure};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};

fn fingerprint(text: &str) -> Vec<u8> {
    Sha256::digest(copies::key(text.trim()).as_bytes()).to_vec()
}

pub(super) fn blocked(db: &Connection, text: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM forgotten_statements WHERE fingerprint=?)",
        [fingerprint(text)],
        |r| r.get(0),
    )?)
}

pub fn forget(db: &Connection, room: i64, turn: i64, entry: i64) -> Result<Vec<i64>> {
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    // The owner must be able to see this exact quotation from this live trace.
    // A page index alone can point to another statement after a concurrent edit.
    let quote: String = tx.query_row(
        "SELECT a.quote FROM available_statements a JOIN turns t ON t.seq=?1
        JOIN rooms r ON r.id=t.room AND r.id=?2 AND r.folder!='trash'
        WHERE a.id=?3 AND (a.source=t.seq OR EXISTS(
         SELECT 1 FROM personal_reads u JOIN available_statements s ON s.id=u.entry
         WHERE u.turn=t.seq AND s.kind=a.kind AND rtrim(s.quote,'。！!')=rtrim(a.quote,'。！!')))",
        [turn, room, entry],
        |r| r.get(0),
    )?;
    let key = copies::key(&quote);
    ensure!(!key.is_empty(), "empty entry");
    let rooms = tx
        .prepare(
            "WITH RECURSIVE aliases(id) AS (SELECT id FROM personal WHERE rtrim(quote,'。！!')=?),
         deps(id) AS (
           SELECT u.turn FROM personal_reads u JOIN aliases a ON a.id=u.entry
           UNION SELECT s.source FROM personal_sources s JOIN aliases a ON a.id=s.entry
           UNION SELECT p.turn FROM deps a JOIN prior_reads p ON p.source=a.id
           UNION SELECT p.turn FROM deps a JOIN context_links p ON p.source=a.id)
         SELECT DISTINCT t.room FROM deps d JOIN turns t ON t.seq=d.id",
        )?
        .query_map([key], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    tx.execute(
        "INSERT OR IGNORE INTO forgotten_statements VALUES(?)",
        [fingerprint(&quote)],
    )?;
    // Retire first, while all source links still exist. Existing triggers
    // invalidate model bindings, indirect history consumers and derived views.
    tx.execute(
        "UPDATE personal SET retired=1 WHERE rtrim(quote,'。！!')=? AND retired=0",
        [key],
    )?;
    tx.execute("DELETE FROM personal_sources WHERE entry IN(SELECT id FROM personal WHERE rtrim(quote,'。！!')=?)",[key])?;
    tx.execute("DELETE FROM personal WHERE rtrim(quote,'。！!')=?", [key])?;
    tx.commit()?;
    Ok(rooms)
}
