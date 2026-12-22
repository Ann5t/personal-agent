//! Admission for optional work. All money-free local operations and ordinary
//! requests stay independent of estimated subscription headroom.
#[cfg(test)]
use crate::discovery;
use crate::{Session, execution, store::immediate};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::{Book, Window};
mod monitor;
mod windows;
mod worker;
pub(crate) use monitor::Monitor;
pub(crate) use worker::{Review, material_ready, worker_op, worker_ready};
#[cfg(test)]
mod tests;
#[cfg(test)]
use crate::Store;

const AGE: i64 = 300;
const SETTLE: i64 = 30;
const OBSERVATIONS: i64 = 3;
const GUARD: f64 = 5.0;
const FLOOR: i64 = 50;
const ACCOUNT_PAUSE: &str = "账号其他用量增长较快，等待再次核对";
const UNKNOWN: &str = "余量待确认";
const COLD: &str = "还没有足够的同类用量记录";
pub(crate) fn schema(tx: &Connection) -> Result<()> {
    tx.execute_batch(include_str!("budget/schema.sql"))?;
    Ok(())
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn current(db: &Connection) -> Result<Book> {
    let raw: String = db.query_row("SELECT book FROM quota_runtime WHERE id=1", [], |r| {
        r.get(0)
    })?;
    Ok(Book::load(&serde_json::from_str(&raw)?))
}
fn policy(db: &Connection, b: &Book) -> Result<(i64, i64)> {
    Ok(db
        .query_row(
            "SELECT floor,revision FROM quota_policy WHERE account=?",
            [&b.account],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or((FLOOR, 0)))
}

struct Assessment {
    book: Book,
    allowed: bool,
    reason: String,
    rows: Vec<Value>,
}
fn active(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE state='running')
        OR EXISTS(SELECT 1 FROM work_steps s WHERE s.mode='normal' AND s.ended IS NULL
          AND (s.state!='queued' OR NOT EXISTS(SELECT 1 FROM work_obsolete WHERE id=s.id)))
        OR EXISTS(SELECT 1 FROM margin_posts WHERE state='running')
        OR EXISTS(SELECT 1 FROM experiments WHERE state IN ('running','queued') AND background=0)
        OR EXISTS(SELECT 1 FROM quota_calls WHERE state='sent' AND mode='ordinary')",
        [],
        |r| r.get(0),
    )?)
}

fn matching<'a>(b: &'a Book, w: &Window) -> Option<&'a Window> {
    b.windows.iter().find(|v| {
        v.limit == w.limit && v.label == w.label && v.minutes == w.minutes && v.reset == w.reset
    })
}
/// Estimate against same-account observations of this kind of operation.
/// A larger prompt needs at least the same input size band. An online check
/// specifically requires observed searches. Tokens are for tracing only.
fn estimate(
    db: &Connection,
    b: &Book,
    w: &Window,
    category: &str,
    bytes: i64,
    at: i64,
) -> Result<(i64, f64)> {
    let threshold = if bytes <= 4096 {
        0
    } else {
        ((bytes.max(1) as u64)
            .checked_next_power_of_two()
            .unwrap_or(i64::MAX as u64)
            / 2) as i64
    };
    let (count, peak): (i64, f64) = db.query_row(
        "SELECT count(*),coalesce(max(points),0) FROM quota_samples
       WHERE account=? AND bucket=? AND label=? AND length=? AND observed BETWEEN ? AND ?
       AND bytes>=? AND (category=? OR (?='review' AND category IN ('chat','search')))",
        params![
            b.account,
            w.limit,
            w.label,
            w.minutes,
            at - 30 * 86400,
            at,
            threshold,
            category,
            category
        ],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok((count, peak.ceil() + 2.))
}

fn ordinary_peak(db: &Connection, b: &Book, w: &Window, at: i64) -> Result<f64> {
    // High-water usage of normal work in comparable reset-length periods.
    let high: f64 = db.query_row(
        "SELECT coalesce(max(points),0) FROM quota_demand WHERE account=? AND bucket=? AND label=? AND length=?
       AND observed BETWEEN ? AND ?",
        params![
            b.account,
            w.limit,
            w.label,
            w.minutes,
            at - 30 * 86400,
            at
        ],
        |r| r.get(0),
    )?;
    Ok(high.ceil())
}

// Include normal requests even when another normal or spare request makes
// attribution ambiguous. Use the whole observed increase as a conservative
// estimate. Overlapping receipts and repeated full readings share a mark.
fn ordinary_demand(db: &Connection, b: &Book) -> Result<()> {
    let mut oldest = db.prepare_cached(
        "SELECT min(CASE WHEN h.resets=?5 THEN h.initial
        WHEN h.resets<=?6 AND h.resets<?5 THEN 0 END)
        FROM quota_calls c JOIN quota_holds h ON c.ticket=h.ticket
        WHERE c.account=?1 AND c.state!='settled' AND c.mode='ordinary' AND c.opened<=?6
          AND h.bucket=?2 AND h.label=?3 AND h.length=?4",
    )?;
    let mut save = db.prepare_cached(
        "INSERT INTO quota_demand
        VALUES(?1,?2,?3,?4,?5,?6,?7,max(0,?7-?8))
        ON CONFLICT(account,bucket,label,length,resets) DO UPDATE SET
          points=points+max(0,excluded.mark-max(mark,?8)),
          mark=max(mark,excluded.mark),observed=excluded.observed
        WHERE excluded.observed>=observed",
    )?;
    for w in &b.windows {
        let initial: Option<f64> = oldest.query_row(
            params![b.account, w.limit, w.label, w.minutes, w.reset, w.observed],
            |r| r.get(0),
        )?;
        if let Some(initial) = initial {
            save.execute(params![
                b.account, w.limit, w.label, w.minutes, w.reset, w.observed, w.used, initial
            ])?;
        }
    }
    Ok(())
}
fn in_flight(db: &Connection, b: &Book, w: &Window) -> Result<f64> {
    // An in-flight call may cross a reset or be billed to a new group.
    // Keep it unresolved until we have a receipt and a later full reading.
    Ok(db.query_row("SELECT min(100,coalesce(sum(coalesce(h.points,100)),0)) FROM quota_calls c
         LEFT JOIN quota_holds h ON h.ticket=c.ticket AND h.bucket=?2 AND h.label=?3 AND h.length=?4 AND h.resets=?5
         WHERE c.account=?1 AND c.state!='settled'",
         params![b.account,w.limit,w.label,w.minutes,w.reset],|r|r.get(0))?)
}
// Reuse the same account, foreground state, high-water mark and unsettled
// charges for a scheduling pass. Dispatch always takes a fresh transaction.
struct Forecast {
    book: Book,
    at: i64,
    reason: String,
    resource: bool,
    floor: i64,
    queued: i64,
    reserves: Vec<(f64, f64)>,
}
impl Forecast {
    fn snapshot(db: &Connection, at: i64, preflight: bool) -> Result<Option<Self>> {
        let b = current(db)?;
        let (beat, busy, resource, blocked, reason): (i64, bool, bool, i64, String) = db
            .query_row(
                "SELECT beat,busy,resource_ok,blocked,reason FROM quota_runtime WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
        let why = if let Err(e) = b.eligible(at, AGE) {
            if !reason.is_empty() { reason } else { e.into() }
        } else if !(0..=20).contains(&at.saturating_sub(beat)) {
            UNKNOWN.into()
        } else if blocked > 0 {
            ACCOUNT_PAUSE.into()
        } else if busy || active(db)? {
            "先处理你交办的工作".into()
        } else {
            String::new()
        };
        if preflight && (!why.is_empty() || !resource || !execution::spare_ready(db)) {
            return Ok(None);
        }
        let (floor, _) = policy(db, &b)?;
        let queued: i64 = db.query_row("SELECT count(*) FROM waiting", [], |r| r.get(0))?;
        let mut reserves = Vec::new();
        for w in &b.windows {
            reserves.push((ordinary_peak(db, &b, w, at)?, in_flight(db, &b, w)?));
        }
        Ok(Some(Self {
            book: b,
            at,
            reason: why,
            resource,
            floor,
            queued,
            reserves,
        }))
    }
    fn assess(&self, db: &Connection, category: &str, bytes: i64) -> Result<Assessment> {
        let b = &self.book;
        let mut why = self.reason.clone();
        let mut rows = vec![];
        for (w, &(high, held)) in b.windows.iter().zip(&self.reserves) {
            let (samples, bound) = estimate(db, b, w, category, bytes, self.at)?;
            let pending = self.queued as f64 * bound;
            let reserve = high.max(self.floor as f64).max(pending).min(100.);
            let source = if reserve <= self.floor as f64 {
                "floor"
            } else if high >= pending {
                "peak"
            } else {
                "queue"
            };
            let free = 100. - w.used - reserve - held - GUARD;
            if why.is_empty() {
                if samples < OBSERVATIONS {
                    why = COLD.into()
                } else if free < bound {
                    why = "余量已留给日常工作".into()
                }
            }
            rows.push(json!({"limit":w.limit,"name":w.label,"minutes":w.minutes,"reset":w.reset,
            "used":w.used,"observed":w.observed,"reserve":reserve,"reserved_for":source,"held":held,"guard":GUARD,
            "samples":samples,"expected":(samples>=OBSERVATIONS).then_some(bound),"free":(samples>=OBSERVATIONS).then_some(free.max(0.))}));
        }
        if rows.is_empty() && why.is_empty() {
            why = UNKNOWN.into();
        }
        if !self.resource && why.is_empty() {
            why = "尚未确认主服务空闲且磁盘充足".into();
        }
        Ok(Assessment {
            book: b.clone(),
            allowed: why.is_empty(),
            reason: why,
            rows,
        })
    }
}
fn assess(db: &Connection, category: &str, bytes: i64, at: i64) -> Result<Assessment> {
    Forecast::snapshot(db, at, false)?
        .context("quota snapshot")?
        .assess(db, category, bytes)
}

struct Call<'a> {
    ticket: &'a str,
    category: &'a str,
    bytes: i64,
    owner: &'a str,
    at: i64,
}
fn record(db: &Connection, b: &Book, call: Call<'_>, prices: Option<&[Value]>) -> Result<()> {
    if b.account.is_empty() || b.windows.is_empty() {
        return Ok(());
    }
    let Call {
        ticket,
        category,
        bytes,
        owner,
        at,
    } = call;
    // Concurrent ordinary turns are never delayed. They cannot calibrate a
    // per-call price since their effects on the same window are inseparable.
    let changed = db.execute(
        "UPDATE quota_calls SET isolated=0 WHERE account=? AND state!='settled'",
        [&b.account],
    )?;
    db.execute(
        "INSERT INTO quota_calls(ticket,owner,mode,category,bytes,account,opened,state,isolated)
        VALUES(?,?,?,?,?,?,?,'sent',?)",
        params![
            ticket,
            owner,
            if prices.is_some() {
                "spare"
            } else {
                "ordinary"
            },
            category,
            bytes,
            b.account,
            at,
            changed == 0 && b.eligible(at, AGE).is_ok()
        ],
    )?;
    for (i, w) in b.windows.iter().enumerate() {
        let ceiling = prices
            .and_then(|p| p.get(i))
            .and_then(|r| r["expected"].as_f64())
            .unwrap_or(100.);
        db.execute("INSERT INTO quota_holds(ticket,bucket,label,length,resets,initial,points) VALUES(?,?,?,?,?,?,?)",
            params![ticket,w.limit,w.label,w.minutes,w.reset,w.used,ceiling])?;
    }
    Ok(())
}

/// Caller owns an IMMEDIATE transaction through the decision and debit.
fn reserve(
    tx: &Transaction<'_>,
    ticket: &str,
    category: &str,
    bytes: i64,
    owner: &str,
    at: i64,
) -> Result<Option<String>> {
    let q = assess(tx, category, bytes, at)?;
    if !q.allowed {
        return Ok(None);
    }
    record(
        tx,
        &q.book,
        Call {
            ticket,
            category,
            bytes,
            owner,
            at,
        },
        Some(&q.rows),
    )?;
    Ok(Some(ticket.into()))
}
pub(crate) fn observe_turn(db: &Connection, seq: i64, size: usize) -> Result<()> {
    ordinary(db, &format!("turn/{seq}"), "chat", size)
}
pub(crate) fn ordinary(db: &Connection, ticket: &str, kind: &str, size: usize) -> Result<()> {
    let b = current(db)?;
    if b.account.is_empty() {
        return Ok(());
    }
    let tx = immediate(db)?;
    record(
        &tx,
        &b,
        Call {
            ticket,
            category: kind,
            bytes: size as i64,
            owner: "",
            at: now(),
        },
        None,
    )?;
    tx.commit()?;
    Ok(())
}

/// Reconcile only against a *later* account reading. Time alone, a child
/// exiting, or a failed request is never a credit back to the account.
fn reconcile(db: &Connection, b: &Book, at: i64) -> Result<()> {
    if b.eligible(at, AGE).is_err() {
        return Ok(());
    }
    ordinary_demand(db, b)?;
    let mut statement = db.prepare(
        "SELECT ticket,category,bytes,isolated AND state='spent'
        FROM quota_calls WHERE account=? AND state IN ('spent','unknown') AND closed<=?",
    )?;
    let entries = statement
        .query_map(params![b.account, b.observed - SETTLE], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, bool>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (ticket, category, bytes, isolated) in entries {
        if isolated {
            for w in &b.windows {
                let mark: Option<f64> = db
                    .query_row(
                        "SELECT initial FROM quota_holds
                    WHERE ticket=? AND bucket=? AND label=? AND length=? AND resets=?",
                        params![ticket, w.limit, w.label, w.minutes, w.reset],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(initial) = mark.filter(|v| *v <= w.used) {
                    db.execute(
                        "INSERT OR IGNORE INTO quota_samples VALUES(?,?,?,?,?,?,?,?,?)",
                        params![
                            ticket,
                            b.account,
                            w.limit,
                            w.label,
                            w.minutes,
                            category,
                            bytes,
                            w.used - initial,
                            b.observed
                        ],
                    )?;
                }
            }
        }
        db.execute(
            "UPDATE quota_calls SET state='settled' WHERE ticket=?",
            [&ticket],
        )?;
        db.execute("DELETE FROM quota_holds WHERE ticket=?", [ticket])?;
    }
    Ok(())
}
fn publish_book(db: &Connection, prev: &Book, b: &Book, at: i64, full: bool) -> Result<()> {
    let tx = immediate(db)?;
    let mut surge = false;
    if prev.account == b.account {
        for w in &b.windows {
            if let Some(old) = matching(prev, w)
                && w.used - old.used > GUARD + in_flight(&tx, b, w)?
            {
                surge = true
            }
        }
    }
    if full {
        tx.execute("DELETE FROM review_progress WHERE account!=?", [&b.account])?;
        reconcile(&tx, b, at)?;
    }
    tx.execute(
        "UPDATE quota_runtime SET book=?,reason='',
        scope=CASE WHEN ? THEN lower(hex(randomblob(16))) ELSE scope END,
        blocked=CASE WHEN ? THEN ? WHEN ? AND blocked<=? THEN 0 ELSE blocked END WHERE id=1",
        params![
            b.snapshot().to_string(),
            b.account != prev.account,
            surge,
            at + 60,
            full,
            b.observed
        ],
    )?;
    tx.commit()?;
    Ok(())
}

fn preference(db: &Connection, v: &Value) -> Result<bool> {
    let Some(floor) = v["floor"].as_i64().filter(|n| (0..=100).contains(n)) else {
        return Ok(false);
    };
    let tx = immediate(db)?;
    let b = current(&tx)?;
    let scope: String = tx.query_row("SELECT scope FROM quota_runtime", [], |r| r.get(0))?;
    let (_, revision) = policy(&tx, &b)?;
    if b.account.is_empty()
        || b.conflict
        || scope.is_empty()
        || v["scope"] != scope
        || v["revision"] != revision
    {
        return Ok(false);
    }
    tx.execute(
        "INSERT OR REPLACE INTO quota_policy VALUES(?,?,?)",
        params![b.account, floor, revision + 1],
    )?;
    tx.commit()?;
    Ok(true)
}
pub(crate) fn details(db: &Connection) -> Result<Value> {
    let bytes = db.query_row(
        "SELECT coalesce(max(s.input_bytes),0) FROM work_steps s JOIN work_allowed a ON a.id=s.id
        WHERE s.mode='spare' AND s.state='queued' AND s.retry_at<=unixepoch()",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    let mut q = assess(db, "review", bytes, now())?;
    for w in &mut q.rows {
        for (src, dst) in [("observed", "read_time"), ("reset", "reset_time")] {
            let time: Option<String> = db.query_row(
                "SELECT strftime('%Y-%m-%d %H:%M',?,'unixepoch','localtime')",
                [w[src].as_i64()],
                |r| r.get(0),
            )?;
            w[dst] = json!(time);
        }
    }
    let scope: String = db.query_row("SELECT scope FROM quota_runtime", [], |r| r.get(0))?;
    let (floor, rev) = policy(db, &q.book)?;
    let mut stmt=db.prepare_cached(
        "SELECT f.project,e.stamp=CAST(f.revision AS TEXT),
        EXISTS(SELECT 1 FROM discoveries d WHERE d.project=f.project),
        (SELECT reason FROM quota_deferred d WHERE d.project=f.project AND d.rev=f.revision ORDER BY checked DESC LIMIT 1),
        EXISTS(SELECT 1 FROM quota_workers w WHERE w.project=f.project AND w.rev=f.revision),
        EXISTS(SELECT 1 FROM discovery_failures p WHERE p.project=f.project AND (p.retry_at>unixepoch() OR p.stalled_at=f.revision))
        FROM follows f LEFT JOIN exploration e ON e.project=f.project WHERE f.allowed=1")?;
    let mut projects = json!({});
    for item in stmt.query_map([], |r| {
        let checked = r.get::<_, Option<bool>>(1)?.unwrap_or(false);
        let deferred = r.get::<_, Option<String>>(3)?;
        let status = if r.get::<_, bool>(5)? {
            "检查未完成，请查看重试说明".to_string()
        } else if r.get::<_, bool>(4)? {
            "正在检查".into()
        } else if checked {
            if r.get::<_, bool>(2)? {
                "已查过，发现见助手".into()
            } else {
                "已查过，暂无新发现".into()
            }
        } else if let Some(reason) = deferred {
            format!("已暂停，{reason}")
        } else if !q.allowed {
            if q.reason == COLD || q.reason == UNKNOWN || q.book.windows.is_empty() {
                "还没查，余量待确认".into()
            } else {
                format!("还没查，{}", q.reason)
            }
        } else {
            "等待空闲检查".into()
        };
        Ok((r.get::<_, i64>(0)?, status))
    })? {
        let (p, status) = item?;
        projects[p.to_string()] = json!(status);
    }
    Ok(
        json!({"check_bytes":bytes,"windows":q.rows,"reason":q.reason,"ready":q.allowed,"floor":floor,"revision":rev,"scope":scope,"projects":projects}),
    )
}

pub(crate) struct Batch {
    forecast: Forecast,
    decisions: std::collections::HashMap<usize, String>,
}
impl Batch {
    pub(crate) fn open(db: &Connection) -> Result<Option<Self>> {
        let Some(forecast) = Forecast::snapshot(db, now(), true)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            forecast,
            decisions: Default::default(),
        }))
    }
    pub(crate) fn ready(&mut self, db: &Connection, id: i64, size: usize) -> Result<bool> {
        let band = size.max(4096).next_power_of_two();
        if !self.decisions.contains_key(&band) {
            let q = self.forecast.assess(db, "review", size as i64)?;
            self.decisions.insert(band, q.reason);
        }
        let reason = &self.decisions[&band];
        let label = if reason == COLD {
            format!("{reason}。照常使用就好，确认有余量后会自动核对")
        } else {
            reason.to_owned()
        };
        db.execute(
            "UPDATE work_steps SET reason=?1,input_bytes=?2 WHERE id=?3 AND state='queued'
           AND (reason!=?1 OR input_bytes!=?2)",
            params![label, size as i64, id],
        )?;
        Ok(reason.is_empty())
    }
}
pub(crate) fn issue(tx: &Transaction<'_>, id: i64, size: usize, spare: bool) -> Result<bool> {
    let ticket = format!("check/{id}");
    let at = now();
    if spare {
        Ok(execution::spare_ready(tx)
            && reserve(tx, &ticket, "review", size as i64, "", at)?.is_some())
    } else {
        let b = current(tx)?;
        record(
            tx,
            &b,
            Call {
                ticket: &ticket,
                category: "review",
                bytes: size as i64,
                owner: "",
                at,
            },
            None,
        )?;
        Ok(true)
    }
}

/// Another page can trigger more inference in the same model turn. Keep one
/// receipt and reserve the extra context against every live window first.
pub(crate) fn extend_check(tx: &Transaction<'_>, id: i64, size: usize, spare: bool) -> Result<()> {
    let ticket = format!("check/{id}");
    if spare {
        let q = assess(tx, "review", size as i64, now())?;
        ensure!(q.allowed, "insufficient headroom");
        let same:bool=tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM quota_calls WHERE ticket=? AND state='sent' AND account=? AND mode='spare')",
            params![ticket,q.book.account],|r|r.get(0))?;
        ensure!(same, "account changed");
        let held: i64 = tx.query_row(
            "SELECT count(*) FROM quota_holds WHERE ticket=?",
            [&ticket],
            |r| r.get(0),
        )?;
        ensure!(held == q.book.windows.len() as i64, "windows changed");
        for (w, row) in q.book.windows.iter().zip(&q.rows) {
            let extra = row["expected"].as_f64().context("estimate")?;
            ensure!(tx.execute("UPDATE quota_holds SET points=points+? WHERE ticket=? AND bucket=? AND label=? AND length=? AND resets=?",
                params![extra,ticket,w.limit,w.label,w.minutes,w.reset])?==1,"window changed");
        }
    }
    tx.execute(
        "UPDATE quota_calls SET bytes=? WHERE ticket=? AND state='sent'",
        params![size as i64, ticket],
    )?;
    Ok(())
}
