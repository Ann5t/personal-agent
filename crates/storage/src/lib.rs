//! Short SQLite transactions. Network calls always happen after the transaction closes.
pub mod backup;
mod delivery;
mod devices;
mod documents;
pub use delivery::Delivery;
mod goals;
mod inbox;
mod trash;
pub use inbox::{FollowUp, NoticeDownload, TopicReview};
mod drafts;
mod memory;
pub mod skills;
pub use memory::Remember;
mod notes;
mod originals;
pub mod parts;
mod reading;
mod receipts;
mod recollection;
mod reference;
mod reminders;
pub use recollection::{Passage, Past};
mod results;
pub use results::ResultPreview;
mod runs;
pub use runs::readout::Interpretation;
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

pub use documents::{Content, CopyDestination, Revision};
pub use goals::{Follow, GoalClaim, Inputs as GoalInputs, Reply, Snapshot as GoalSnapshot};
pub use notes::NewerNote;
pub use spaces::EditSpace;
pub use turns::{Dispatch, Turn};

#[derive(Clone)]
pub struct Store {
    extractor: Option<Extractor>,
    uploader: String,
    db: Arc<Mutex<Connection>>,
    vault: Arc<vault::Vault>,
    location: PathBuf,
    observer: Option<Arc<dyn Fn(i64) + Send + Sync>>,
}

type Extractor = fn(fs::File, &str) -> Result<String>;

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
    include_str!("010_file_parts.sql"),
    include_str!("011_draft_references.sql"),
    include_str!("012_space_settings.sql"),
    include_str!("013_service_access.sql"),
    include_str!("014_memory.sql"),
    include_str!("015_notice_files.sql"),
    include_str!("016_inbox_model.sql"),
    include_str!("017_reminders.sql"),
    include_str!("018_conversation_files.sql"),
    include_str!("019_skills.sql"),
    include_str!("020_scheduled_briefs.sql"),
    include_str!("021_result_reading.sql"),
    include_str!("022_file_encoding.sql"),
    include_str!("023_imports.sql"),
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
        // Only this live process owns downloads. No stale busy indicator after restart or restore.
        db.execute_batch("CREATE TEMP TABLE notice_fetching(id TEXT PRIMARY KEY) WITHOUT ROWID")?;
        // An in-flight model request may have been billed. Never replay it automatically.
        let tx = db.transaction()?;
        receipts::recover(&tx)?;
        parts::expire(&tx)?;
        let goals_changed = goals::recover(&tx)?;
        let briefs_changed = reminders::recover(&tx)?;
        let readouts_changed = runs::readout::revoke(&tx, None)?;
        if goals_changed || briefs_changed || readouts_changed {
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
            extractor: None,
            uploader: String::new(),
            db: Arc::new(Mutex::new(db)),
            vault,
            location: path,
            observer: None,
        })
    }

    pub fn location(&self) -> &Path {
        &self.location
    }
    pub fn with_extractor(mut self, extract: Extractor) -> Self {
        self.extractor = Some(extract);
        self
    }
    /// Called exactly when a committed write advances the global revision:
    /// the argument is the new revision, the store lock has already been
    /// released, and reads or no-op writes never invoke it. Notification is
    /// deliberately tied to `bump`, so revision remains the single truth.
    pub fn with_observer(mut self, observer: impl Fn(i64) + Send + Sync + 'static) -> Self {
        self.observer = Some(Arc::new(observer));
        self
    }
    fn notify_revision(&self, revision: i64) {
        if let Some(observer) = &self.observer {
            observer(revision);
        }
    }
    fn lock(&self) -> Result<MutexGuard<'_, Connection>> {
        self.db
            .lock()
            .map_err(|_| anyhow::anyhow!("应用数据暂时不可用，请重启。"))
    }
    fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let (out, next) = {
            let mut db = self.lock()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let before = tx.total_changes();
            let out = f(&tx)?;
            let next = if tx.total_changes() != before {
                bump(&tx)?;
                Some(revision(&tx)?)
            } else {
                None
            };
            tx.commit()?;
            (out, next)
        };
        if let Some(next) = next {
            self.notify_revision(next);
        }
        Ok(out)
    }
    pub fn revision(&self) -> Result<i64> {
        let db = self.lock()?;
        revision(&db)
    }
    pub fn public_dns(&self) -> Result<agent_protocol::inbox::PublicDns> {
        Ok(read_pref(&*self.lock()?, "public_dns")?.unwrap_or_default())
    }
    pub fn set_public_dns(
        &self,
        expected: agent_protocol::inbox::PublicDns,
        chosen: agent_protocol::inbox::PublicDns,
    ) -> Result<()> {
        self.write(|db| {
            let current: agent_protocol::inbox::PublicDns =
                read_pref(db, "public_dns")?.unwrap_or_default();
            if expected != current {
                bail!(Invalid("另一台设备已修改解析方式，请重新选择。"))
            }
            set_pref(db, "public_dns", &chosen)
        })
    }
    pub fn overview(&self) -> Result<Overview> {
        let db = self.lock()?;
        let mut stmt = db.prepare(
            "SELECT space FROM messages WHERE phase IN ('pending','running')
              UNION SELECT space FROM runs WHERE active=1 AND waiting=0
              UNION SELECT space FROM runs WHERE json_extract(data,'$.readout.phase') IN ('pending','running')",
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
        let (spaces, removed_spaces) = spaces::all(&db)?
            .into_iter()
            .partition(|s| s.removed.is_none());
        Ok(Overview {
            skills: db.query_row("SELECT count(*) FROM skills", [], |r| r.get(0))?,
            public_dns: read_pref(&db, "public_dns")?.unwrap_or_default(),
            trash: trash::counts(&db)?,
            inbox: inbox::badge(&db, agent_protocol::now_ms())?,
            version: VERSION.into(),
            protocol: PROTOCOL,
            platform: std::env::consts::OS.into(),
            architecture: std::env::consts::ARCH.into(),
            revision: revision(&db)?,
            services: settings::services(&db)?,
            spaces,
            removed_spaces,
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
