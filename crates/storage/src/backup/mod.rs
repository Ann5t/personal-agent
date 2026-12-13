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
use zeroize::Zeroizing;

pub const MAX_BYTES: usize = 48 * 1024 * 1024;
const MAX_ROW: usize = 8 * 1024 * 1024;
const MAX_ROWS: usize = 200_000;
const LARGE: Invalid =
    Invalid("备份超过此版本的容量限制（48 MB 或 20 万条记录）。未截断任何内容。");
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
    length: usize,
    // Plain text is reconstructed from raw bytes. Only PDFs need a page index.
    pdf: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Notice {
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
}

#[derive(Debug, Default, PartialEq, Eq, Clone, Serialize)]
pub struct Summary {
    pub created: i64,
    pub projects: usize,
    pub chats: usize,
    pub messages: usize,
    pub files: usize,
    pub versions: usize,
    pub notices: usize,
    pub runs: usize,
}

pub struct Plan {
    summary: Summary,
    data: Zeroizing<Vec<u8>>,
}
impl Plan {
    pub fn summary(&self) -> &Summary {
        &self.summary
    }
}

fn available(db: &Connection) -> Result<()> {
    let used: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM spaces)", [], |r| r.get(0))?;
    ensure!(!used, OCCUPIED);
    ensure!(
        !inbox::badge(db, now_ms())?.enabled,
        Invalid("请先在助手设置中关闭主动跟进，再恢复备份。")
    );
    Ok(())
}

impl Store {
    pub fn export_backup(&self, password: &[u8]) -> Result<Vec<u8>> {
        let file = {
            let mut db = self.lock()?;
            let tx = db.transaction()?;
            let file = collect::snapshot(&tx)?;
            tx.commit()?;
            file
        };
        // Do not hold the workspace lock during the KDF.
        crypto::seal(file, password)
    }

    /// Validate through the exact restore path against an empty in-memory
    /// schema. The live database has no import side effects before approval.
    pub fn inspect_backup(&self, mut data: Zeroizing<Vec<u8>>, password: &[u8]) -> Result<Plan> {
        available(&*self.lock()?)?;
        crypto::open(&mut data, password)?;
        let mut staging = Connection::open_in_memory()?;
        staging.execute_batch(
            "PRAGMA temp_store=MEMORY; PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;",
        )?;
        for sql in crate::MIGRATIONS {
            staging.execute_batch(sql)?;
        }
        let tx = staging.transaction()?;
        let summary = restore::apply(&tx, crypto::records(&data)).map_err(|_| BROKEN)?;
        tx.commit().map_err(|_| BROKEN)?;
        Ok(Plan { summary, data })
    }

    /// The bytes are owned by the inspected plan, never reread from a path.
    pub fn restore_backup(&self, plan: Plan) -> Result<Summary> {
        self.write(|db| {
            available(db)?;
            let summary = restore::apply(db, crypto::records(&plan.data))?;
            ensure!(summary == plan.summary, BROKEN);
            Ok(summary)
        })
    }
}

#[cfg(test)]
mod tests;
