use crate::{Store, documents, read_pref, set_pref};
use agent_domain::{Invalid, pdf_text};
use agent_protocol::{Cursor, CursorUpdate, Reading};
use anyhow::{Result, bail};
use rusqlite::params;

#[cfg(test)]
mod tests;

fn key(value: &str) -> Result<String> {
    if value.is_empty()
        || value.len() > 160
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_'))
    {
        bail!(Invalid("无法识别阅读位置。"))
    }
    Ok(format!("reading:{value}"))
}

impl Store {
    pub fn reading(&self, id: &str) -> Result<Option<Reading>> {
        let db = self.lock()?;
        read_pref(&db, &key(id)?)
    }

    pub fn bookmark(&self, id: &str, value: &Reading) -> Result<()> {
        let db = self.lock()?;
        if value.page > 1_000_000 || value.anchor.len() > 128 {
            bail!(Invalid("无效的阅读位置。"))
        }
        set_pref(&db, &key(id)?, value)
    }

    pub fn index_pdf(
        &self,
        id: &str,
        version: i64,
        digest: &str,
        pages: &[String],
    ) -> Result<bool> {
        let text = pdf_text(pages)?;
        self.write(|db|{
            let doc=documents::doc(db,id,Some(version))?;
            if doc.digest!=digest||doc.mime!="application/pdf"{bail!(Invalid("资料有变化，请重新打开。"))}
            if text.is_empty(){return Ok(false)}
            Ok(db.execute("UPDATE revisions SET extracted=?1 WHERE document=?2 AND version=?3 AND extracted=''",
                          params![text,id,version])?==1)
        })
    }
}

// Shared reading has its own revision per conversation or PDF version. It must
// never wake long polls, appear in project history or advance a draft.
fn cursor_key(id: &str) -> Result<String> {
    key(id)?;
    Ok(format!("cursor:{id}"))
}

fn validate(db: &rusqlite::Connection, id: &str, pos: &Reading) -> Result<()> {
    const BAD: Invalid = Invalid("无法识别这条阅读记录，请重新打开。");
    if pos.anchor.len() > 128
        || pos.offset.unsigned_abs() > 40_000_000
        || pos.paragraph.as_ref().is_some_and(|p| {
            p.index > 1_000_000
                || !(1..=40_000_000).contains(&p.height)
                || p.offset.unsigned_abs() > 40_000_000
        })
    {
        bail!(BAD)
    }
    let parts: Vec<_> = id.split(':').collect();
    let valid = match parts.as_slice() {
        ["chat", space] if pos.page == 0 && !pos.anchor.is_empty() => db.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1 AND space=?2)",
            params![pos.anchor, space],
            |row| row.get::<_, bool>(0),
        )?,
        ["pdf", file, number]
            if (1..=1_000_000).contains(&pos.page)
                && pos.anchor.is_empty()
                && !pos.bottom
                && pos.offset == 0
                && pos.paragraph.is_none() =>
        {
            let version = number.parse::<i64>().map_err(|_| BAD)?;
            version > 0
                && version.to_string() == *number
                && documents::doc(db, file, Some(version))?.mime == "application/pdf"
        }
        _ => false,
    };
    if !valid {
        bail!(BAD)
    }
    Ok(())
}

impl Store {
    pub fn cursor(&self, id: &str) -> Result<Cursor> {
        let db = self.lock()?;
        Ok(read_pref(&db, &cursor_key(id)?)?.unwrap_or_default())
    }

    pub fn save_cursor(&self, id: &str, base: i64, position: Reading) -> Result<CursorUpdate> {
        let name = cursor_key(id)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        validate(&tx, id, &position)?;
        let mut cursor: Cursor = read_pref(&tx, &name)?.unwrap_or_default();
        let accepted = base == cursor.revision;
        if accepted {
            cursor.revision += 1;
            cursor.position = Some(position);
            set_pref(&tx, &name, &cursor)?;
        }
        tx.commit()?;
        Ok(CursorUpdate {
            revision: cursor.revision,
            accepted,
        })
    }
}
