//! Unread alerts remain on our server. A provider only sees a private registration,
//! an opaque, device-bound ticket and a fixed label. The chat owner never waits for HTTP.
mod huawei;
#[cfg(test)]
mod tests;
use crate::{Session, diagnostics};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use std::{path::Path, sync::mpsc, thread};
use uuid::Uuid;
use zeroize::Zeroizing;

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS push_dispatch(
          seq INTEGER PRIMARY KEY, device TEXT NOT NULL, ticket TEXT NOT NULL UNIQUE,
          status TEXT NOT NULL, code INTEGER NOT NULL DEFAULT 0, updated INTEGER NOT NULL DEFAULT(unixepoch()));
        CREATE TRIGGER IF NOT EXISTS retire_push AFTER DELETE ON attention BEGIN
          DELETE FROM push_dispatch WHERE seq=OLD.seq;
        END;
        CREATE TRIGGER IF NOT EXISTS retire_replaced_push AFTER INSERT ON attention BEGIN
          DELETE FROM push_dispatch WHERE seq NOT IN (SELECT seq FROM attention);
        END;
        CREATE TRIGGER IF NOT EXISTS retire_blocked_push AFTER UPDATE OF revoked ON devices WHEN NEW.revoked != 0 BEGIN
          DELETE FROM push_dispatch WHERE device=NEW.id;
          UPDATE attention SET destination=NULL,due=unixepoch() WHERE destination=NEW.id AND delivered IS NULL;
        END;")?;
    Ok(())
}

struct Alert {
    token: Zeroizing<String>,
    ticket: String,
    label: &'static str,
}
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Accepted,
    InvalidDevice,
    Retry,
    Rejected(u32),
}
struct Receipt {
    ticket: String,
    outcome: Outcome,
    token: Zeroizing<String>,
}
pub struct Channel {
    tx: mpsc::SyncSender<Alert>,
    rx: mpsc::Receiver<Receipt>,
    busy: bool,
}
impl Channel {
    pub fn start(dir: &Path, db: &Connection) -> Result<Option<Self>> {
        // This explicit opt-in belongs to one server, never to a user's global
        // model configuration, chat database, application bundle or backup.
        let Some(base) = dir.parent() else {
            return Ok(None);
        };
        let path = base.join("credentials/harmony-push.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        let provider = huawei::Huawei::load(&path)?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let dir = dir.join("push-targets.sqlite3");
        if !dir.try_exists()? {
            tempfile::NamedTempFile::new_in(dir.parent().context("data directory")?)?
                .persist_noclobber(&dir)?;
        }
        ensure!(dir.symlink_metadata()?.is_file(), "invalid destination");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                dir.metadata()?.permissions().mode() & 0o077 == 0,
                "private directory required"
            );
        }
        Self::targets(db, dir.to_str().context("push storage path")?)?;
        Ok(Some(Self::worker(move |alert| {
            rt.block_on(provider.deliver(alert))
        })?))
    }

    // The main database's ordinary SQLite backup cannot export this attachment.
    fn targets(db: &Connection, path: &str) -> Result<()> {
        db.execute("ATTACH DATABASE ? AS private_push", [path])?;
        db.execute_batch("PRAGMA private_push.secure_delete=ON;
            CREATE TABLE IF NOT EXISTS private_push.registrations(
              device TEXT PRIMARY KEY, token TEXT UNIQUE NOT NULL, updated INTEGER NOT NULL DEFAULT(unixepoch()));
            DELETE FROM private_push.registrations WHERE device NOT IN
              (SELECT id FROM devices WHERE revoked=0 AND kind='harmonyos');
            CREATE TEMP TRIGGER forget_registration AFTER UPDATE OF revoked,kind ON main.devices
              WHEN NEW.revoked!=0 OR NEW.kind!='harmonyos' BEGIN
              DELETE FROM registrations WHERE device=NEW.id;
            END;")?;
        Ok(())
    }

    fn worker(deliver: impl Fn(&Alert) -> Outcome + Send + 'static) -> Result<Self> {
        let (tx, jobs) = mpsc::sync_channel::<Alert>(1);
        let (done, rx) = mpsc::channel();
        thread::Builder::new()
            .name("system-reminders".into())
            .spawn(move || {
                for alert in jobs {
                    let outcome = deliver(&alert);
                    if done
                        .send(Receipt {
                            ticket: alert.ticket,
                            outcome,
                            token: alert.token,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self {
            tx,
            rx,
            busy: false,
        })
    }

    fn collect(&mut self, db: &Connection) -> Result<()> {
        while let Ok(receipt) = self.rx.try_recv() {
            self.busy = false;
            let tx = db.unchecked_transaction()?;
            let state = tx
                .query_row(
                    "SELECT seq,device FROM push_dispatch WHERE ticket=? AND status='sending'",
                    [&receipt.ticket],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?;
            let Some((seq, device)) = state else { continue };
            let (status, code, event) = match receipt.outcome {
                Outcome::Accepted => ("accepted", 80000000, "push_accepted"),
                Outcome::Retry => ("retry", 0, "push_unconfirmed"),
                Outcome::Rejected(code) => ("failed", code, "push_rejected"),
                Outcome::InvalidDevice => {
                    tx.execute(
                        "DELETE FROM private_push.registrations WHERE device=? AND token=?",
                        params![device, receipt.token.as_str()],
                    )?;
                    ("failed", 80300007, "push_bad_target")
                }
            };
            tx.execute(
                "UPDATE push_dispatch SET status=?,code=?,updated=unixepoch() WHERE ticket=?",
                params![status, code, receipt.ticket],
            )?;
            if status != "accepted" {
                // Re-enable the ordinary, connected-client path immediately.
                tx.execute("UPDATE attention SET due=unixepoch(),destination=NULL WHERE seq=? AND destination=? AND delivered IS NULL",params![seq,device])?;
            }
            tx.commit()?;
            diagnostics::record(event, None, Some(seq), None, None);
        }
        Ok(())
    }

    fn dispatch(&mut self, db: &Connection, has_live_client: bool) -> Result<bool> {
        if self.busy {
            return Ok(false);
        }
        let tx = db.unchecked_transaction()?;
        let Some((seq,kind,device,token,old_ticket))=tx.query_row(
            "SELECT a.seq,a.kind,d.id,t.token,CASE WHEN p.device=d.id THEN p.ticket END FROM attention a
             JOIN rooms r ON r.id=a.room AND r.folder='inbox'
             JOIN private_push.registrations t
             JOIN devices d ON d.id=t.device AND d.kind='harmonyos' AND d.revoked=0
             JOIN enrolled e ON e.id=d.id AND e.platform='HarmonyOS'
             LEFT JOIN push_dispatch p ON p.seq=a.seq
             WHERE a.delivered IS NULL AND a.due<=unixepoch()
             AND ((p.seq IS NULL AND (NOT ?1 OR a.destination IS NOT NULL)) OR p.status='direct' OR (p.status='retry' AND p.updated<=unixepoch()-30)
                  OR (p.status='sending' AND p.updated<=unixepoch()-30))
             AND ((a.kind='result' AND a.seq IN (SELECT seq FROM readable_results))
                 OR (a.kind!='result' AND a.seq=r.last_seq AND NOT EXISTS(SELECT 1 FROM seen s WHERE s.room=a.room AND s.seq>=a.seq)))
             AND NOT EXISTS(SELECT 1 FROM source_news n WHERE n.room=a.room AND n.retired=1 AND a.kind='discovery')
             ORDER BY a.due,a.seq,(p.device=d.id) DESC,d.last_attach DESC,t.updated DESC,d.id LIMIT 1",[has_live_client],
             |r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,Option<String>>(4)?))).optional()? else{return Ok(false)};
        let ticket = old_ticket.unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        tx.execute("INSERT INTO push_dispatch(seq,device,ticket,status) VALUES(?,?,?,'sending')
             ON CONFLICT(seq) DO UPDATE SET device=excluded.device,ticket=excluded.ticket,status='sending',updated=unixepoch()",
             params![seq,device,ticket])?;
        tx.execute(
            "UPDATE attention SET destination=?,due=unixepoch()+30 WHERE seq=?",
            params![device, seq],
        )?;
        tx.commit()?;
        let label = match kind.as_str() {
            "result" => "跟进有新结果",
            "discovery" => "有一条新消息",
            "failed" => "任务需要查看",
            _ => "回复已完成",
        };
        self.tx
            .try_send(Alert {
                ticket,
                label,
                token: Zeroizing::new(token),
            })
            .map_err(|_| anyhow::anyhow!("push unavailable"))?;
        self.busy = true;
        diagnostics::record("push_queued", None, Some(seq), None, None);
        Ok(true)
    }
}

impl Session {
    pub(super) fn register_push(&self, msg: &Value) -> Result<()> {
        let view = &self.views[&self.current];
        ensure!(view.paired && self.push.is_some(), "push unavailable");
        let device = &view.device;
        let db = &self.db.db;
        ensure!(
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM devices d JOIN enrolled e USING(id)
            WHERE d.id=? AND d.kind='harmonyos' AND e.platform='HarmonyOS' AND d.revoked=0)",
                [device],
                |r| r.get::<_, bool>(0)
            )?,
            "invalid platform"
        );
        if msg["enabled"] == false {
            db.execute(
                "DELETE FROM private_push.registrations WHERE device=?",
                [device],
            )?;
            db.execute("DELETE FROM push_dispatch WHERE device=?", [device])?;
            db.execute("UPDATE attention SET destination=NULL,due=unixepoch() WHERE destination=? AND delivered IS NULL",[device])?;
            diagnostics::record("push_disabled", None, None, None, None);
            return Ok(());
        }
        let token = msg["token"].as_str().context("registration unavailable")?;
        ensure!(
            msg["enabled"] == true
                && !token.is_empty()
                && token.bytes().all(|b| b.is_ascii_graphic()),
            "invalid registration"
        );
        let changed=db.execute("INSERT OR REPLACE INTO private_push.registrations(device,token)
             SELECT ?1,?2 WHERE NOT EXISTS(SELECT 1 FROM private_push.registrations WHERE device=?1 AND token=?2)",
             params![device,token])?;
        if changed > 0 {
            db.execute(
                "DELETE FROM push_dispatch WHERE device=? AND status='failed'",
                [device],
            )?;
            diagnostics::record("push_registered", None, None, None, None);
        }
        Ok(())
    }

    pub(super) fn pushed_route(&self, ticket: &str) -> Result<Option<(i64, i64)>> {
        let v = &self.views[&self.current];
        if !v.paired || ticket.len() != 32 || !ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        Ok(self.db.db.query_row(
            "SELECT a.room,a.seq FROM push_dispatch p JOIN attention a USING(seq) JOIN devices d ON d.id=p.device
              WHERE p.device=? AND p.ticket=? AND d.revoked=0 AND p.status IN ('accepted','sending','retry')",
            params![v.device,ticket],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
    }

    // Only a registered device needs the short direct-to-system handoff.
    // If the socket stays open while the ability freezes, the provider takes
    // over with the *same* opaque id. Neither path assumes a user saw it.
    pub(super) fn local_message_id(
        &self,
        db: &Connection,
        device: &str,
        seq: i64,
    ) -> Result<Option<String>> {
        if self.push.is_none() {
            return Ok(None);
        }
        db.execute(
            "INSERT OR IGNORE INTO push_dispatch(seq,device,ticket,status)
            SELECT ?,device,?,'direct' FROM private_push.registrations WHERE device=?",
            params![seq, Uuid::new_v4().simple().to_string(), device],
        )?;
        Ok(db
            .query_row(
                "SELECT ticket FROM push_dispatch WHERE seq=? AND device=? AND status!='failed'",
                params![seq, device],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub(super) fn push_if_idle(&mut self, selected: Option<usize>) -> Result<bool> {
        let Some(channel) = &mut self.push else {
            return Ok(false);
        };
        channel.collect(&self.db.db)?;
        if selected.is_some_and(|id| self.views[&id].presence.foreground.is_some()) {
            return Ok(false);
        }
        channel.dispatch(&self.db.db, selected.is_some())
    }
}
