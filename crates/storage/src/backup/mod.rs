//! An allowlisted, local-only exchange format. The archive contains no SQL,
//! preferences, access keys, peer credentials, receipts or queued commands.
//! Files stay binary. Each record is bounded independently of the total size.
mod collect;
mod crypto;
mod restore;

use crate::{Store, inbox};
use agent_domain::Invalid;
use agent_protocol::{Message, Space, SpaceKind, goals::Goal, now_ms, runs::Run};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::fs::File as ArchiveFile;

const MAX_ROW: usize = 8 * 1024 * 1024;
const MAX_ROWS: usize = 200_000;
const LARGE: Invalid = Invalid("备份记录数量或元数据超出可用范围。未截断任何内容。");
const FORMAT: Invalid = Invalid("无法识别这份备份。请选择由个人助手导出的文件，或更新软件再试。");
const BROKEN: Invalid = Invalid("备份内容校验失败，未写入本机。");
const OCCUPIED: Invalid = Invalid("本机已有项目或对话。为防止覆盖，请在空设备上恢复。");

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    id: String,
    space: String,
    name: String,
    shared: bool,
    latest: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    removed: Option<i64>,
    updated: i64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Version {
    file: String,
    version: i64,
    created: i64,
    source: String,
    digest: String,
    length: i64,
    // Derived, untrusted indexes. Plain text is reconstructed from raw bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    extracted: Option<String>,
    pdf: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Notice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    brief: Option<agent_protocol::reminders::Report>,
    id: String,
    identity: String,
    anchor: String,
    peer: Option<String>,
    topic: String,
    title: String,
    summary: String,
    url: String,
    via: String,
    created: i64,
    seen: bool,
    archived: bool,
    reply: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Entry {
    Space(Box<Space>),
    Message(Box<Message>),
    File(File),
    Revision(Version),
    Note(String, String),
    Run(Box<Run>),
    Result(String, String, i64),
    Goal(String, Box<Goal>),
    Notice(Box<Notice>),
    Excluded(String),
    Muted(String),
    Reminder(agent_protocol::reminders::Reminder),
    Memory(crate::memory::Saved),
    MemoryPaused(String),
    Skill(crate::skills::Saved),
}

#[derive(Debug, Default, PartialEq, Eq, Clone, Serialize)]
pub struct Summary {
    pub created: i64,
    pub projects: usize,
    pub chats: usize,
    pub skills: usize,
    pub messages: usize,
    pub files: usize,
    pub versions: usize,
    pub notices: usize,
    pub runs: usize,
}

pub struct Plan {
    summary: Summary,
    data: crypto::Archive,
}
impl Plan {
    pub fn summary(&self) -> &Summary {
        &self.summary
    }
}

fn available(db: &Connection) -> Result<()> {
    let used: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM spaces UNION ALL SELECT 1 FROM skills)",
        [],
        |r| r.get(0),
    )?;
    ensure!(!used, OCCUPIED);
    ensure!(
        !inbox::badge(db, now_ms())?.enabled,
        Invalid("请先在助手设置中关闭主动跟进，再恢复备份。")
    );
    Ok(())
}

impl Store {
    pub fn spool(&self) -> Result<ArchiveFile> {
        Ok(tempfile::tempfile_in(
            self.location().parent().ok_or(BROKEN)?,
        )?)
    }

    pub fn export_backup(&self, password: &[u8]) -> Result<ArchiveFile> {
        let mut writer = crypto::Writer::new(self.spool()?, password)?;
        // One WAL snapshot for all revisions without locking the service during I/O.
        let mut db = Connection::open_with_flags(
            self.location(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let tx = db.transaction()?;
        collect::snapshot(&tx, &mut writer)?;
        tx.commit()?;
        writer.finish()
    }

    /// SQLite's temporary database can spill pages; keep the original encrypted
    /// file for a second authenticated pass inside the final atomic transaction.
    pub fn inspect_backup(&self, file: ArchiveFile, password: &[u8]) -> Result<Plan> {
        available(&*self.lock()?)?;
        let mut data = crypto::Archive::new(file, password)?;
        let mut staging = Connection::open("")?;
        staging.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA journal_mode=OFF;",
        )?;
        for sql in crate::MIGRATIONS {
            staging.execute_batch(sql)?;
        }
        let tx = staging.transaction()?;
        let summary = restore::apply(&tx, data.records()?).map_err(|_| BROKEN)?;
        tx.commit().map_err(|_| BROKEN)?;
        Ok(Plan { summary, data })
    }

    /// The bytes are owned by the inspected plan, never reread from a path.
    pub fn restore_backup(&self, mut plan: Plan) -> Result<Summary> {
        self.write(|db| {
            available(db)?;
            let summary = restore::apply(db, plan.data.records()?)?;
            ensure!(summary == plan.summary, BROKEN);
            Ok(summary)
        })
    }
}

#[cfg(test)]
mod tests;
