//! Short SQLite transactions. Network calls always happen after the transaction closes.
pub mod backup;
mod devices;
mod documents;
mod goals;
mod inbox;
mod trash;
pub use inbox::{FollowUp, NoticeDownload};
mod drafts;
mod notes;
mod reading;
mod receipts;
mod results;
pub use results::ResultPreview;
mod runs;
mod settings;
mod spaces;
mod turns;
mod vault;
mod web;

use agent_domain::Invalid;
use agent_protocol::{Overview, PROTOCOL, VERSION};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

pub use documents::{Content, Revision};
pub use goals::{Follow, Inputs as GoalInputs, Reply, Snapshot as GoalSnapshot};
pub use notes::NewerNote;
pub use spaces::EditSpace;
pub use turns::{Dispatch, Turn};

#[derive(Clone)]
pub struct Store {
    db: Arc<Mutex<Connection>>,
    vault: Arc<vault::Vault>,
    location: PathBuf,
}

const MIGRATIONS: &[&str] = &[
    include_str!("001_init.sql"),
    include_str!("002_runs.sql"),
    include_str!("003_inbox.sql"),
    include_str!("004_goals.sql"),
    include_str!("005_results.sql"),
    include_str!("006_notes.sql"),
    include_str!("007_trash.sql"),
    include_str!("008_interests.sql"),
    include_str!("009_inbox_pdf.sql"),
];

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        Self::with_secret(dir, None)
    }

    pub fn with_secret(dir: &Path, secret: Option<[u8; 32]>) -> Result<Self> {
        fs::create_dir_all(dir).context("无法创建应用数据目录")?;
        let path = dir.join("assistant.sqlite3");
        let vault = Arc::new(vault::Vault::load(dir, secret, path.exists())?);
        let mut db = Connection::open(&path)?;
        db.busy_timeout(Duration::from_secs(7))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;")?;
        let v =
            usize::try_from(db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?)?;
        if v > MIGRATIONS.len() {
            bail!("数据来自较新版本，请升级后再打开。");
        }
        if v > 0 && v < MIGRATIONS.len() {
            let to = dir.join(format!(
                "before-schema-{}-{}.sqlite3",
                v + 1,
                agent_protocol::new_id()
            ));
            db.backup(
                rusqlite::MAIN_DB,
                &to,
                None::<fn(rusqlite::backup::Progress)>,
            )?;
            let verified: String =
                Connection::open(to)?.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
            if verified != "ok" {
                bail!("备份没有通过校验，未迁移数据。");
            }
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(v) {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        // An in-flight model request may have been billed. Never replay it automatically.
        let tx = db.transaction()?;
        receipts::recover(&tx)?;
        if goals::recover(&tx)? {
            bump(&tx)?;
        }
        if tx.execute(
            "UPDATE inbox_calls SET state='failed' WHERE state='started'",
            [],
        )? > 0
        {
            bump(&tx)?;
        }
        if tx.execute(
            "UPDATE messages SET phase='interrupted' WHERE phase IN ('pending','running')",
            [],
        )? > 0
        {
            bump(&tx)?;
        }
        tx.commit()?;
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            vault,
            location: path,
        })
    }

    pub fn location(&self) -> &Path {
        &self.location
    }
    fn lock(&self) -> Result<MutexGuard<'_, Connection>> {
        self.db
            .lock()
            .map_err(|_| anyhow::anyhow!("应用数据暂时不可用，请重启。"))
    }
    fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut db = self.lock()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = tx.total_changes();
        let out = f(&tx)?;
        if tx.total_changes() != before {
            bump(&tx)?;
        }
        tx.commit()?;
        Ok(out)
    }
    pub fn revision(&self) -> Result<i64> {
        let db = self.lock()?;
        revision(&db)
    }
    pub fn overview(&self) -> Result<Overview> {
        let db = self.lock()?;
        let mut stmt = db.prepare(
            "SELECT space FROM messages WHERE phase IN ('pending','running')
              UNION SELECT space FROM runs WHERE active=1 AND waiting=0",
        )?;
        let attention = db
            .prepare(
                "SELECT DISTINCT space FROM runs WHERE waiting=1
                UNION SELECT m.space FROM messages m JOIN goals g ON g.message=m.id
                WHERE m.phase='interrupted' AND g.prepared IS NOT NULL",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let busy = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Overview {
            shared_reading: true,
            project_notes: true,
            extended_search: true,
            chatgpt: true,
            trash: Some(trash::counts(&db)?),
            page_preview: true,
            continuous: true,
            data_runs: true,
            inbox: inbox::badge(&db, agent_protocol::now_ms())?,
            version: VERSION.into(),
            protocol: PROTOCOL,
            platform: std::env::consts::OS.into(),
            architecture: std::env::consts::ARCH.into(),
            revision: revision(&db)?,
            services: settings::services(&db)?,
            spaces: spaces::all(&db)?,
            defaults: settings::defaults(&db)?,
            busy,
            attention,
        })
    }
}

fn bump(db: &Connection) -> Result<()> {
    db.execute(
        "UPDATE prefs SET value=CAST(value AS INTEGER)+1 WHERE key='revision'",
        [],
    )?;
    Ok(())
}
fn revision(db: &Connection) -> Result<i64> {
    Ok(db.query_row(
        "SELECT CAST(value AS INTEGER) FROM prefs WHERE key='revision'",
        [],
        |r| r.get(0),
    )?)
}
fn read_pref<T: DeserializeOwned>(db: &Connection, key: &str) -> Result<Option<T>> {
    Ok(db
        .query_row("SELECT value FROM prefs WHERE key=?1", [key], |r| {
            decode(r.get(0)?)
        })
        .optional()?)
}
fn set_pref(db: &Connection, key: &str, value: &impl Serialize) -> Result<()> {
    db.execute("INSERT INTO prefs(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,encode(value)?])?;
    Ok(())
}
fn encode(value: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}
fn decode<T: DeserializeOwned>(s: String) -> rusqlite::Result<T> {
    serde_json::from_str(&s).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })
}
fn missing() -> Invalid {
    Invalid("没有找到这条记录，可能已被移走。")
}
