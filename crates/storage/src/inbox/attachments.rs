//! Cached public attachments are subordinate to the notice. This store does not
//! promote them to project documents, index them, or attach them to prompts.
use super::{Connection, Result, Store, new_id, params, settings};
use agent_domain::{
    Invalid, digest,
    inbox::documents::{public_page, verified_name},
};
use anyhow::ensure;
use rusqlite::OptionalExtension;

use crate::{documents, parts, spaces};
use agent_domain::PreparedFile;
use agent_protocol::{Document, FILE_PART_BYTES, SpaceKind, StagedFile, inbox::Policy};
use std::io::{Read, Seek, SeekFrom, Write};

const EXPIRED: Invalid = Invalid("此附件已清理或原对话不可用。请从通知打开网站原件。");

#[derive(Clone)]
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

pub(super) fn trim(db: &Connection, policy: &Policy) -> Result<()> {
    if !policy.offline_pdf {
        db.execute(
            "UPDATE notices SET download_issue='' WHERE download_issue!=''",
            [],
        )?;
        db.execute("DELETE FROM inbox_files", [])?;
        return Ok(());
    }
    if !policy.offline_extra {
        db.execute("DELETE FROM inbox_files WHERE mime!='application/pdf'", [])?;
    }
    db.execute("DELETE FROM inbox_files WHERE rowid IN
        (SELECT rowid FROM (SELECT rowid,sum(size) OVER (ORDER BY rowid DESC) AS bytes FROM inbox_files)
        WHERE bytes>?1)",[policy.cache_bytes()])?;
    Ok(())
}

fn permitted(db: &Connection, item: &NoticeDownload) -> Result<Option<Policy>> {
    let s = settings(db)?;
    if !s.policy.offline_pdf || !s.policy.network() || s.version != item.generation {
        return Ok(None);
    }
    let ok = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM visible_notices WHERE id=?1 AND url=?2 AND archived=0
         AND topic NOT IN (SELECT topic FROM inbox_muted) AND
         (SELECT count(*) FROM inbox_files WHERE notice=?1)<8)",
        params![item.id, item.url],
        |r| r.get::<_, bool>(0),
    )?;
    Ok(ok.then_some(s.policy))
}

struct Cached {
    file: Document,
    bytes: Vec<u8>,
    payload: Option<String>,
}

fn cached(db: &Connection, id: &str, notice: Option<&str>) -> Result<Option<Cached>> {
    let mut statement = db.prepare(
        "SELECT f.id,f.name,f.mime,f.size,n.created,f.digest,f.url,f.payload,f.content
        FROM inbox_files f JOIN visible_notices n ON n.id=f.notice
        WHERE f.id=?1 AND (?2 IS NULL OR f.notice=?2)",
    )?;
    let item = statement
        .query_row(params![id, notice], |r| {
            Ok(Cached {
                file: Document {
                    origin: agent_protocol::FileOrigin::Notice,
                    id: r.get(0)?,
                    space: String::new(),
                    name: r.get(1)?,
                    mime: r.get(2)?,
                    size: r.get(3)?,
                    shared: false,
                    version: 1,
                    updated: r.get(4)?,
                    summary: String::new(),
                    digest: r.get(5)?,
                    source: r.get(6)?,
                    note_from: None,
                },
                payload: r.get(7)?,
                bytes: r.get(8)?,
            })
        })
        .optional()?;
    if let Some(c) = &item
        && c.payload.is_none()
    {
        ensure!(
            digest(&c.bytes) == c.file.digest,
            Invalid("附件校验失败，请查看原文。")
        );
    }
    Ok(item)
}

impl Store {
    pub fn start_notice_fetch(&self, item: &NoticeDownload) -> Result<bool> {
        self.write(|db| {
            if permitted(db, item)?.is_none()
                || db.execute(
                    "INSERT OR IGNORE INTO temp.notice_fetching(id) VALUES(?1)",
                    [&item.id],
                )? == 0
            {
                return Ok(false);
            }
            db.execute(
                "UPDATE notices SET download_issue='上次下载中断。' WHERE id=?1",
                [&item.id],
            )?;
            Ok(true)
        })
    }
    pub fn notice_issue(&self, item: &NoticeDownload, message: &str) -> Result<()> {
        self.write(|db| {
            db.execute("DELETE FROM temp.notice_fetching WHERE id=?1",[&item.id])?;
            let issue=if permitted(db,item)?.is_some(){message}else{""};
            db.execute(
                "UPDATE notices SET download_issue=?1 WHERE id=?2 AND download_issue!=?1 AND url=?3",
                params![issue, item.id,item.url],
            )?;
            Ok(())
        })
    }
    pub fn retry_notice(&self, id: &str) -> Result<NoticeDownload> {
        let db = self.lock()?;
        let generation = settings(&db)?.version;
        let n = db
            .query_row(
                "SELECT url,title FROM visible_notices WHERE id=?1 AND archived=0 AND url!=''",
                [id],
                |r| {
                    Ok(NoticeDownload {
                        id: id.into(),
                        url: r.get(0)?,
                        title: r.get(1)?,
                        generation,
                    })
                },
            )
            .optional()?
            .ok_or(EXPIRED)?;
        ensure!(
            permitted(&db, &n)?.is_some(),
            Invalid("请检查助手的附件下载设置。")
        );
        Ok(n)
    }

    pub fn notice_budget(&self, item: &NoticeDownload) -> Result<Option<(bool, i64)>> {
        let db = self.lock()?;
        Ok(permitted(&db, item)?.map(|p| (p.offline_extra, p.cache_bytes())))
    }

    pub fn cache_notice_file(
        &self,
        item: &NoticeDownload,
        label: &str,
        url: &str,
        mut data: impl Read + Seek,
    ) -> Result<bool> {
        let Some((extra, budget)) = self.notice_budget(item)? else {
            return Ok(false);
        };
        let (Some(page), Some(link)) = (public_page(&item.url), public_page(url)) else {
            return Ok(false);
        };
        if page.origin() != link.origin() {
            return Ok(false);
        }
        let size = i64::try_from(data.seek(SeekFrom::End(0))?)?;
        if size <= 0 || size > budget {
            return Ok(false);
        }
        let mut head = vec![0; size.min(1024) as usize];
        let mut tail = vec![0; size.min(65558) as usize];
        data.rewind()?;
        data.read_exact(&mut head)?;
        data.seek(SeekFrom::End(-(tail.len() as i64)))?;
        data.read_exact(&mut tail)?;
        let Some(name) = verified_name(&link, label, &head, &tail, extra) else {
            return Err(Invalid("网站没有返回可识别的附件。").into());
        };
        data.rewind()?;
        self.write(|db|{
            let Some(policy)=permitted(db,item)? else{return Ok(false)};
            let f=parts::restore_from(db,&name,size,&[],&mut data)?;
            let part=f.staged.map(|p|p.id);
            let inserted=db.execute("INSERT OR IGNORE INTO inbox_files(id,notice,name,url,digest,mime,size,content,payload) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![new_id(),item.id,f.name,link.as_str(),f.digest,f.mime,size,f.data,part])?;
            if let Some(part)=part{
                if inserted==0 {
                    db.execute("DELETE FROM payloads WHERE id=?1",[part])?;
                }else{
                    db.execute("UPDATE payloads SET owner='notice' WHERE id=?1",[part])?;
                }
            }
            trim(db,&policy)?;
            Ok(inserted!=0)
        })
    }

    /// Only the authenticated download handlers have this fallback. Assistant
    /// tools, normal file lookup, search and backups cannot see cached notices.
    pub fn download_header(&self, id: &str, version: i64) -> Result<Document> {
        let db = self.lock()?;
        if version == 1
            && let Some(item) = cached(&db, id, None)?
        {
            return Ok(item.file);
        }
        documents::doc(&db, id, Some(version))
    }
    pub fn download_part(
        &self,
        id: &str,
        version: i64,
        offset: i64,
        len: usize,
    ) -> Result<Vec<u8>> {
        ensure!(len <= FILE_PART_BYTES && offset >= 0, EXPIRED);
        if version == 1 {
            let db = self.lock()?;
            if let Some(item) = cached(&db, id, None)? {
                ensure!(offset <= item.file.size, EXPIRED);
                if let Some(payload) = item.payload {
                    return parts::read_at(&db, &payload, item.file.size, offset, len);
                }
                let start = usize::try_from(offset)?;
                return Ok(item.bytes[start..(start + len).min(item.bytes.len())].to_vec());
            }
        }
        self.document_part(id, version, offset, len)
    }

    /// Invoked only when opening a notice or explicitly keeping an attachment.
    /// The parser runs outside of the live store lock, in our ordinary worker.
    pub fn open_notice_file(
        &self,
        notice: &str,
        id: &str,
        project: Option<&str>,
    ) -> Result<(Document, String)> {
        let item = cached(&*self.lock()?, id, Some(notice))?.ok_or(EXPIRED)?;
        let mut text = String::new();
        if let Some(extract) = self.extractor
            && (project.is_some() || item.file.mime != "application/pdf")
            && agent_domain::formats::wants_extraction(&item.file.mime)
        {
            let mut snapshot = self.spool()?;
            if let Some(payload) = &item.payload {
                let db = Connection::open_with_flags(
                    self.location(),
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )?;
                ensure!(
                    parts::write_to(&db, payload, item.file.size, &mut snapshot)?
                        == item.file.digest,
                    EXPIRED
                );
            } else {
                snapshot.write_all(&item.bytes)?;
            }
            if let Ok(t) = extract(snapshot, &item.file.name) {
                text = t.chars().take(400_000).collect();
            }
        }
        if let Some(project) = project {
            let f = PreparedFile {
                staged: item.payload.map(|part| StagedFile {
                    id: part,
                    size: item.file.size,
                }),
                digest: item.file.digest,
                name: item.file.name,
                mime: item.file.mime,
                data: item.bytes,
                text,
                shared: true,
            };
            self.write(|db| {
                let current = cached(db, id, Some(notice))?.ok_or(EXPIRED)?;
                let space = spaces::get(db, project)?;
                ensure!(
                    space.kind == SpaceKind::Project && !space.archived,
                    Invalid("请先选择正在使用的项目。")
                );
                Ok((
                    documents::insert(db, project, &f, &current.file.source)?,
                    String::new(),
                ))
            })
        } else {
            ensure!(cached(&*self.lock()?, id, Some(notice))?.is_some(), EXPIRED);
            Ok((item.file, text))
        }
    }
}
