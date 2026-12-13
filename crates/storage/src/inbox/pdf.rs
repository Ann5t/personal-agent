//! Cached public attachments are subordinate to the notice. This store does not
//! promote them to project documents, index them, or attach them to prompts.
use super::{Connection, Result, Store, new_id, params, settings};
use agent_domain::{
    Invalid, digest,
    inbox::documents::{pdf_name, public_page, valid_pdf},
};
use anyhow::ensure;
use rusqlite::OptionalExtension;

const BUDGET: i64 = 40 * 1024 * 1024;
pub struct NoticeDownload {
    pub(super) id: String,
    pub(super) url: String,
    pub(super) title: String,
    pub(super) generation: i64,
}
impl NoticeDownload {
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn title(&self) -> &str {
        &self.title
    }
}

fn permitted(db: &Connection, item: &NoticeDownload) -> Result<bool> {
    let s = settings(db)?;
    if !s.policy.offline_pdf || !s.policy.network() || s.version != item.generation {
        return Ok(false);
    }
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM visible_notices WHERE id=?1 AND url=?2 AND archived=0
         AND topic NOT IN (SELECT topic FROM inbox_muted) AND
         (SELECT count(*) FROM inbox_pdf WHERE notice=?1)<2)",
        params![item.id, item.url],
        |r| r.get(0),
    )?)
}

impl Store {
    pub fn can_download_notice(&self, item: &NoticeDownload) -> Result<bool> {
        let db = self.lock()?;
        permitted(&db, item)
    }

    pub fn cache_notice_pdf(
        &self,
        item: &NoticeDownload,
        name: &str,
        url: &str,
        bytes: &[u8],
    ) -> Result<bool> {
        if !valid_pdf(bytes) {
            return Ok(false);
        }
        let (Some(page), Some(link)) = (public_page(&item.url), public_page(url)) else {
            return Ok(false);
        };
        if page.origin() != link.origin() {
            return Ok(false);
        }
        let checksum = digest(bytes);
        self.write(|db|{
            if !permitted(db,item)?{return Ok(false);}
            let inserted=db.execute("INSERT OR IGNORE INTO inbox_pdf (id,notice,name,url,digest,body) VALUES(?1,?2,?3,?4,?5,?6)",
                params![new_id(),item.id,pdf_name(name),link.as_str(),checksum,bytes])?;
            if inserted==0{return Ok(false);}
            db.execute("DELETE FROM inbox_pdf WHERE rowid IN
                 (SELECT rowid FROM (SELECT rowid,sum(length(body)) OVER (ORDER BY rowid DESC) AS bytes FROM inbox_pdf)
                  WHERE bytes>?1)",[BUDGET])?;
            Ok(true)
        })
    }

    pub fn notice_pdf(&self, notice: &str, id: &str) -> Result<Vec<u8>> {
        let db = self.lock()?;
        let invalid = Invalid("此附件已清理或原对话不可用。可返回消息查看原文。");
        let (value,hash):(Vec<u8>,String)=db.query_row(
            "SELECT f.body,f.digest FROM inbox_pdf f JOIN visible_notices n ON n.id=f.notice WHERE f.notice=?1 AND f.id=?2",
            params![notice,id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or(invalid)?;
        drop(db);
        ensure!(
            valid_pdf(&value) && digest(&value) == hash,
            Invalid("附件校验失败，请查看原文。")
        );
        Ok(value)
    }
}
