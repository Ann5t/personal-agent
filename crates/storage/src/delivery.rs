//! A turn may publish new files or candidate copies. Replacing the user's
//! working revision is a separate, explicit command against an exact base.
use crate::{Store, decode, documents, encode, missing, spaces};
use agent_domain::{Invalid, PreparedFile};
use agent_protocol::{Change, Citation, Details, Document, SpaceKind};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

pub struct Delivery {
    pub prepared: PreparedFile,
    pub original: Option<Citation>,
    pub reason: String,
}

fn comparable(original: &str, updated: &str) -> bool {
    (original.starts_with("text/") && updated.starts_with("text/"))
        || (original == "application/zip" && updated == original)
}

pub(crate) fn publish(
    db: &Connection,
    message: &str,
    details: &mut Details,
    files: &mut [Delivery],
) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let id: String = db.query_row(
        "SELECT space FROM messages WHERE id=?1 AND role='assistant' AND phase='running'",
        [message],
        |r| r.get(0),
    )?;
    let space = spaces::get(db, &id)?;
    for file in files {
        let reason = agent_domain::summary(&file.reason, 160);
        let target = if let Some(base) = &file.original {
            let d = documents::doc(db, &base.id, Some(base.version))?;
            ensure!(
                spaces::in_scope(db, &space, &d)? && comparable(&d.mime, &file.prepared.mime),
                Invalid("不能替换其他对话或不同格式的文件。")
            );
            if d.digest == file.prepared.digest {
                details.files.push(d.citation());
                continue;
            }
            Some(d)
        } else {
            None
        };
        // Generated files use the same bounded transfers as imported originals.
        if file.prepared.data.len() > agent_protocol::FILE_PART_BYTES {
            let f = &mut file.prepared;
            let mut payload = f.data.as_slice();
            let mut chunked =
                crate::parts::restore_from(db, &f.name, f.data.len() as i64, &[], &mut payload)?;
            ensure!(
                chunked.digest == f.digest,
                Invalid("生成文件校验失败，未保存。")
            );
            chunked.text = std::mem::take(&mut f.text);
            *f = chunked;
        }
        let name = &file.prepared.name;
        file.prepared.name = documents::available_name(db, &id, name)?;
        file.prepared.shared =
            target.is_none() && space.kind == SpaceKind::Project && !space.archived;
        let source = match &target {
            Some(d) => format!(
                "助手根据《{}》第 {} 版制作的副本 · {reason}",
                d.name, d.version
            ),
            None => format!("助手生成 · {reason}"),
        };
        let candidate = documents::insert(db, &id, &file.prepared, &source)?.citation();
        if let Some(doc) = target {
            details.changes.push(Change {
                original: doc.citation(),
                candidate: candidate.clone(),
                reason,
                accepted: None,
            });
        }
        details.files.push(candidate)
    }
    Ok(())
}

impl Store {
    pub fn accept_change(&self, message: &str, candidate: &str, base: i64) -> Result<Document> {
        self.write(|db|{
            let (space,mut details):(String,Details)=db.query_row(
                "SELECT space,details FROM messages WHERE id=?1 AND phase='complete' AND role='assistant'",[message],
                |r|Ok((r.get(0)?,decode(r.get(1)?)?))).optional()?.ok_or_else(missing)?;
            let change=details.changes.iter_mut().find(|c|c.candidate.id==candidate).ok_or_else(missing)?;
            ensure!(base >= change.original.version,Invalid("所选文件版本已变化，请重新查看。"));
            let original=documents::doc(db,&change.original.id,None)?;
            ensure!(spaces::in_scope(db,&spaces::get(db,&space)?,&original)? && change.original.id!=candidate,Invalid("原件已不在当前对话或项目里。"));
            if let Some(version)=change.accepted{
                return documents::doc(db,&original.id,Some(version));
            }
            ensure!(base == original.version, Invalid("资料有了新版本，请重新核对后采用。"));
            let copy=documents::fetch(db,candidate,Some(change.candidate.version))?;
            ensure!(copy.document.space==space&&comparable(&original.mime,&copy.document.mime),Invalid("副本不可用于本次更新。"));
            let mut file=if copy.chunked {
                let payload:String=db.query_row("SELECT payload FROM revisions WHERE document=?1 AND version=?2",params![candidate,copy.document.version],|row|row.get(0))?;
                PreparedFile{name:original.name.clone(),staged:Some(agent_protocol::StagedFile{id:payload,size:copy.document.size}),
                    mime:copy.document.mime,data:vec![],text:String::new(),shared:original.shared,digest:copy.document.digest}
            }else{agent_domain::prepare_bytes(&original.name,copy.data,original.shared,&[])?};
            file.text=copy.text;
            ensure!(file.mime==original.mime,Invalid("文件格式变化，已保留副本。"));
            ensure!(file.digest != original.digest, Invalid("副本与当前版本相同，无需替换。"));
            let source = if base==change.original.version {
                format!("采用助手修改 · {}",change.reason)
            } else {
                format!("采用基于第 {} 版的副本 · {}",change.original.version,change.reason)
            };
            let updated=documents::append(db,&original.id,base,&file,&source)?;
            change.accepted=Some(updated.version);
            db.execute("UPDATE messages SET details=?1 WHERE id=?2",params![encode(&details)?,message])?;
            Ok(updated)
        })
    }
}
