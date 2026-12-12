use crate::{Store, documents, read_pref, set_pref};
use agent_domain::{Invalid, pdf_text};
use agent_protocol::Reading;
use anyhow::{Result, bail};
use rusqlite::params;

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
