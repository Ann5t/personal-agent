//! The sending client chooses a policy. Only the hub knows which workers
//! have been admitted to it. A queued request never gains new permissions.
use super::super::{Destination, available, bench};
use super::{Registry, Target};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

// Adapter tickets are scoped to a process. A plain reconnect or restart of
// the same installation must not invalidate a user's choice of computer.
pub(super) fn tool_versions(capacity: &Value) -> String {
    bench::descriptions(&capacity["tools"]).to_string()
}

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
      CREATE TABLE IF NOT EXISTS automatic_workers(device TEXT PRIMARY KEY, ticket TEXT NOT NULL UNIQUE);
      CREATE TABLE IF NOT EXISTS automatic_queue(message INTEGER PRIMARY KEY, tickets TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS automatic_turn(turn INTEGER PRIMARY KEY, tickets TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS run_routes(
          run INTEGER PRIMARY KEY,device TEXT NOT NULL,label TEXT NOT NULL,arch TEXT NOT NULL,
          ticket TEXT NOT NULL,note TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS executor_bindings(
          device TEXT PRIMARY KEY,stamp TEXT NOT NULL UNIQUE,python TEXT NOT NULL,tools TEXT NOT NULL);
      CREATE TRIGGER IF NOT EXISTS forget_executor_binding AFTER DELETE ON executors BEGIN
         DELETE FROM executor_bindings WHERE device=old.device;
      END;
      CREATE TRIGGER IF NOT EXISTS retire_executor_version AFTER UPDATE OF version,arch ON executors
        WHEN new.version!=old.version OR new.arch!=old.arch BEGIN
         DELETE FROM executor_bindings WHERE device=old.device;
      END;
      CREATE TRIGGER IF NOT EXISTS retire_executor_permission AFTER DELETE ON executor_bindings BEGIN
         DELETE FROM automatic_workers WHERE device=old.device;
      END;
      CREATE TRIGGER IF NOT EXISTS revoke_executor_binding AFTER UPDATE OF revoked ON devices WHEN new.revoked=1 BEGIN
         DELETE FROM executor_bindings WHERE device=new.id;
      END;
      DELETE FROM automatic_workers WHERE NOT EXISTS(
         SELECT 1 FROM executor_bindings b WHERE b.device=automatic_workers.device);
      CREATE TRIGGER IF NOT EXISTS forget_automatic_worker AFTER UPDATE OF revoked ON devices WHEN new.revoked=1 BEGIN
         DELETE FROM automatic_workers WHERE device=new.id;
      END;
      CREATE TRIGGER IF NOT EXISTS forget_automatic_queue AFTER DELETE ON waiting BEGIN
         DELETE FROM automatic_queue WHERE message=old.id;
      END;
      CREATE TRIGGER IF NOT EXISTS forget_automatic_turn AFTER DELETE ON turns BEGIN
         DELETE FROM automatic_turn WHERE turn=old.seq;
      END;
      CREATE TRIGGER IF NOT EXISTS forget_run_route AFTER DELETE ON calculations BEGIN
         DELETE FROM run_routes WHERE run=old.id;
      END;")?;
    // Older choices carry no proof of the reviewed environment. Keep their
    // captions for history but never bind them to today's installation.
    for table in ["queued_targets", "turn_targets", "run_routes"] {
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name='stamp')",
            [table],
            |r| r.get::<_, bool>(0),
        )? {
            db.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN stamp TEXT NOT NULL DEFAULT '';"
            ))?;
        }
    }
    db.execute_batch("
      CREATE VIEW IF NOT EXISTS current_remote_routes AS
        SELECT r.run,r.device FROM run_routes r
        JOIN executor_bindings b ON b.device=r.device AND b.stamp=r.stamp
        JOIN executors e ON e.device=r.device AND e.arch=r.arch
        JOIN devices d ON d.id=r.device AND d.kind='executor' AND d.revoked=0;
      DROP VIEW IF EXISTS active_remote_runs;
      CREATE VIEW active_remote_runs AS
        SELECT r.run,r.device FROM run_routes r
        JOIN current_remote_routes live ON live.run=r.run
        JOIN calculations c ON c.id=r.run AND c.state='running'
        JOIN turns t ON t.seq=c.turn AND t.state='running'
        JOIN rooms h ON h.id=t.room AND h.folder='inbox'
        JOIN devices d ON d.id=r.device AND d.revoked=0
        JOIN executors e ON e.device=r.device AND e.arch=r.arch
        WHERE (r.ticket='' AND EXISTS(
           SELECT 1 FROM turn_targets tt WHERE tt.turn=t.seq AND tt.device=d.id AND tt.arch=e.arch AND tt.stamp=r.stamp))
        OR (r.ticket!='' AND EXISTS(
           SELECT 1 FROM automatic_workers w JOIN automatic_turn a ON a.turn=t.seq
           WHERE w.device=d.id AND w.ticket=r.ticket AND w.ticket IN (SELECT value FROM json_each(a.tickets))));
     ")?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Capacity {
    cpus: u64,
    memory: u64,
    space: u64,
    load: u64,
    tools: Value,
}
const MIB: u64 = 1024 * 1024;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn measure() -> Option<Capacity> {
    use super::super::sandbox;
    let cpus = std::thread::available_parallelism().ok()?.get() as u64;
    let load = std::fs::read_to_string("/proc/loadavg").ok()?;
    let load = load.split_whitespace().next()?.parse::<f64>().ok()?;
    let load = (100. * load / cpus as f64).round() as u64;
    Some(Capacity {
        cpus,
        tools: bench::advertised(),
        load,
        memory: sandbox::free_bytes().ok()? / MIB,
        space: sandbox::free_disk().ok()? / MIB,
    })
}
#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
fn measure() -> Option<Capacity> {
    None
}

pub(in crate::execution) fn idle() -> bool {
    measure().is_some_and(|c| c.load < 60 && c.idle(0))
}
pub(in crate::execution) fn local_description() -> String {
    measure().map(|c| c.brief()).unwrap_or_default()
}
pub(super) fn report() -> Value {
    measure().map_or(
        Value::Null,
        |c| json!({"cpus":c.cpus,"memory_mib":c.memory,"space_mib":c.space,"load":c.load,"tools":c.tools}),
    )
}

impl Capacity {
    fn parse(v: &Value) -> Option<Self> {
        let cpus = v["cpus"].as_u64().filter(|n| (1..=65536).contains(n))?;
        Some(Self {
            cpus,
            tools: bench::public(&v["tools"]),
            memory: v["memory_mib"].as_u64()?,
            space: v["space_mib"].as_u64()?,
            load: v["load"].as_u64()?,
        })
    }
    // One isolated Python process per device. Keep headroom for interactive
    // use. These are admission estimates, never a runtime or output guarantee.
    fn fits(&self, bytes: u64) -> bool {
        self.memory >= 192 && self.space >= bytes.div_ceil(MIB).saturating_add(96)
    }
    fn idle(&self, bytes: u64) -> bool {
        self.fits(bytes) && self.load < 90
    }
    fn brief(&self) -> String {
        format!(
            "{} 核 · 可用内存 {} MiB · 临时空间 {} MiB · 每核负载 {:.2}",
            self.cpus,
            self.memory,
            self.space,
            self.load as f64 / 100.
        )
    }
}

#[derive(Default, Clone)]
pub(super) struct Sample(Option<(Instant, Capacity)>);
impl Sample {
    pub(super) fn from(v: &Value) -> Self {
        Self(Capacity::parse(v).map(|c| (Instant::now(), c)))
    }
    fn current(&self) -> Option<&Capacity> {
        self.0
            .as_ref()
            .filter(|(t, _)| t.elapsed() <= Duration::from_secs(12))
            .map(|(_, c)| c)
    }
    pub(super) fn fresh(&self) -> bool {
        self.current().is_some()
    }
    pub(super) fn ready(&self) -> bool {
        self.current().is_some_and(|c| c.fits(0))
    }
    pub(super) fn last_seen(&self, now: i64, attached: i64) -> i64 {
        self.0.as_ref().map_or(attached, |(when, _)| {
            attached.max(now.saturating_sub(when.elapsed().as_secs() as i64))
        })
    }
    pub(super) fn summary(&self) -> Value {
        self.current().map_or(Value::Null, |c| {
            json!({"cpus":c.cpus,"memory_mib":c.memory,"space_mib":c.space,
            "busy":c.load>=90,"low":!c.fits(0),"tools":bench::labels(&c.tools),"adapters":bench::descriptions(&c.tools)})
        })
    }
    pub(super) fn state(&self) -> Option<(u64, bool, bool)> {
        self.current().map(|c| (c.cpus, c.load >= 90, c.fits(0)))
    }
}

pub(crate) fn allow_automatic(db: &Connection, id: &str, stamp: &str) -> Result<bool> {
    // A worker can register a different environment while the dialog is open.
    Ok(db.execute(
        "INSERT OR IGNORE INTO automatic_workers SELECT d.id,? FROM devices d
          JOIN executors e ON e.device=d.id JOIN executor_bindings b ON b.device=d.id
          WHERE d.id=? AND d.revoked=0 AND d.kind='executor' AND b.stamp=? AND b.stamp!=''",
        params![uuid::Uuid::new_v4().simple().to_string(), id, stamp],
    )? == 1)
}

pub(crate) fn stop_automatic(db: &Connection, id: &str) -> Result<()> {
    let changed = db.execute("DELETE FROM automatic_workers WHERE device=?", [id])?;
    ensure!(changed == 1, "stale permission");
    Ok(())
}

impl Target {
    pub(crate) fn automatic(db: &Connection) -> Result<Option<Self>> {
        let tickets = db
            .prepare("SELECT ticket FROM automatic_workers ORDER BY ticket")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok((!tickets.is_empty()).then_some(Self::Auto(tickets)))
    }
}

pub(super) struct Candidate {
    pub(super) id: String,
    stamp: String,
    label: String,
    arch: String,
    ticket: String,
    capacity: Capacity,
}

impl Registry {
    fn busy_member(&self, db: &Connection, tickets: &[String]) -> Result<bool> {
        let mut q=db.prepare("SELECT w.device FROM automatic_workers w JOIN devices d ON d.id=w.device AND d.revoked=0
            WHERE w.ticket IN (SELECT value FROM json_each(?))")?;
        for id in q.query_map([serde_json::to_string(tickets)?], |r| r.get::<_, String>(0))? {
            if self.state(&id?) == (true, true) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(super) fn candidates(
        &self,
        db: &Connection,
        tickets: &[String],
        bytes: u64,
    ) -> Result<Vec<Candidate>> {
        // Never hold the connection lock while SQLite waits on a writer.
        let mut rows = db.prepare(
            "SELECT w.device,n.label,e.arch,w.ticket,b.stamp FROM automatic_workers w
             JOIN devices d ON d.id=w.device AND d.revoked=0
             JOIN enrolled n ON n.id=d.id JOIN executors e ON e.device=d.id
             JOIN executor_bindings b ON b.device=d.id
             WHERE w.ticket IN (SELECT value FROM json_each(?)) ORDER BY w.device",
        )?;
        let mut found = vec![];
        let mut rows = rows.query([serde_json::to_string(tickets)?])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let stamp: String = row.get(4)?;
            let sample = self.sample(&id, &stamp);
            if let Some(c) = sample.current().filter(|c| c.idle(bytes)) {
                found.push(Candidate {
                    id,
                    stamp,
                    label: row.get(1)?,
                    arch: row.get(2)?,
                    ticket: row.get(3)?,
                    capacity: c.clone(),
                });
            }
        }
        // Load in 10% bands avoids hopping for tiny sample differences.
        found.sort_by_key(|x| {
            let c = &x.capacity;
            (
                c.load / 10,
                std::cmp::Reverse(c.memory),
                std::cmp::Reverse(c.cpus),
            )
        });
        Ok(found)
    }
}
struct Decision<'a> {
    device: &'a str,
    stamp: &'a str,
    label: &'a str,
    arch: &'a str,
    ticket: &'a str,
    note: &'a str,
}
impl Decision<'_> {
    fn save(&self, db: &Connection, id: i64) -> Result<()> {
        db.execute(
            "INSERT INTO run_routes(run,device,label,arch,ticket,note,stamp)
             VALUES(?,?,?,?,?,? || coalesce((SELECT char(10) || '执行端 v' || e.version || ' · Python ' || b.python
                  FROM executors e JOIN executor_bindings b ON b.device=e.device WHERE e.device=?2 AND b.stamp=?7),''),?7)",
            params![
                id,
                self.device,
                self.label,
                self.arch,
                self.ticket,
                self.note,
                self.stamp
            ],
        )?;
        Ok(())
    }
}

impl Registry {
    pub(in crate::execution) fn choose_tool(
        &self,
        db: &Connection,
        target: Option<&Target>,
        tool: &str,
    ) -> Result<Option<Value>> {
        let offer =
            |tools: &Value, id: &str, stamp: &str, label: &str, arch: &str, consent: &str| {
                let mut spec = tools[tool].clone();
                if !spec.is_object() {
                    return None;
                }
                spec["tool"] = json!(tool);
                spec["device"] = json!(id);
                spec["stamp"] = json!(stamp);
                spec["machine"] = json!(label);
                spec["arch"] = json!(arch);
                spec["consent"] = json!(consent);
                Some(spec)
            };
        match target {
            Some(Target::Pinned {
                device,
                label,
                arch,
                stamp,
            }) => {
                if !super::current(db, device, stamp)? {
                    return Ok(None);
                }
                return Ok(self
                    .sample(device, stamp)
                    .current()
                    .and_then(|c| offer(&c.tools, device, stamp, label, arch, "")));
            }
            Some(Target::Auto(_)) if tool == "serial" => return Ok(None),
            Some(Target::Auto(tickets)) => {
                for c in self.candidates(db, tickets, 0)? {
                    if self.state(&c.id) == (true, false)
                        && let Some(v) = offer(
                            &c.capacity.tools,
                            &c.id,
                            &c.stamp,
                            &c.label,
                            &c.arch,
                            &c.ticket,
                        )
                    {
                        return Ok(Some(v));
                    }
                }
            }
            Some(Target::Host(stamp)) if !super::inventory::current(stamp) => return Ok(None),
            None | Some(Target::Host(_)) => {}
        }
        Ok(offer(
            &bench::advertised(),
            "",
            "",
            "主服务",
            std::env::consts::ARCH,
            "",
        ))
    }

    // Bind once, before approval. Never substitute another eligible device
    // if the one the person reviewed has gone offline or changed tools.
    pub(in crate::execution) fn schedule_tool(
        &self,
        db: &Connection,
        id: i64,
        target: Option<&Target>,
        spec: &Value,
        local_busy: bool,
    ) -> Result<Destination> {
        let missing = Destination::Unavailable;
        let Some(device) = spec["device"].as_str() else {
            return Ok(missing);
        };
        if device.is_empty() {
            if matches!(target, Some(Target::Pinned { .. }))
                || matches!(target,Some(Target::Host(stamp)) if !super::inventory::current(stamp))
                || !bench::authorized(spec)
            {
                return Ok(missing);
            }
            return Ok(if local_busy {
                Destination::Waiting(0)
            } else {
                Destination::Server
            });
        }
        let Some(consent) = spec["consent"].as_str() else {
            return Ok(missing);
        };
        let Some(stamp) = spec["stamp"].as_str().filter(|s| !s.is_empty()) else {
            return Ok(missing);
        };
        let matches = match target {
            Some(Target::Pinned {
                device: lock,
                arch,
                stamp: pinned,
                ..
            }) => lock == device && spec["arch"] == *arch && stamp == pinned && consent.is_empty(),
            Some(Target::Auto(tickets)) => spec["tool"] != "serial"
                && tickets.iter().any(|t| t == consent)
                && db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM automatic_workers WHERE device=? AND ticket=?)",
                    [device, consent],
                    |r| r.get::<_, bool>(0),
                )?,
            None | Some(Target::Host(_)) => false,
        };
        let Some(key) = spec["tool"].as_str() else {
            return Ok(missing);
        };
        let sample = self.sample(device, stamp);
        let Some(c) = sample.current() else {
            return Ok(missing);
        };
        if !matches
            || !super::current(db, device, stamp)?
            || !spec["ticket"].is_string()
            || c.tools[key]["ticket"] != spec["ticket"]
            || c.tools[key]["label"] != spec["label"]
            || !c.fits(0)
        {
            return Ok(missing);
        }
        if self.state(device) == (true, true) {
            return Ok(Destination::Waiting(0));
        }
        let Some(seat) = self.reserve(device, stamp) else {
            return Ok(missing);
        };
        Decision {
            device,
            stamp,
            label: spec["machine"].as_str().unwrap_or_default(),
            arch: spec["arch"].as_str().unwrap_or_default(),
            ticket: consent,
            note: &format!("已核对设备和工具，限本次运行\n{}", c.brief()),
        }
        .save(db, id)?;
        Ok(Destination::Selected(seat))
    }

    pub(in crate::execution) fn schedule(
        &self,
        db: &Connection,
        id: i64,
        target: Option<&Target>,
        bytes: u64,
        local_busy: bool,
    ) -> Result<Destination> {
        let Some(target) = target else {
            return Ok(if local_busy {
                Destination::Waiting(bytes)
            } else {
                Destination::Server
            });
        };
        let tickets = match target {
            Target::Pinned {
                device,
                label,
                arch,
                stamp,
            } => {
                let sample = self.sample(device, stamp);
                let seat = if sample.current().is_some_and(|c| c.fits(bytes))
                    && super::current(db, device, stamp)?
                {
                    self.reserve(device, stamp)
                } else {
                    None
                };
                let note = if seat.is_some() {
                    "本条消息指定的设备"
                } else {
                    "指定设备离线、忙碌、资源不足或版本授权已变，请核对后重新选择"
                };
                let note = sample
                    .current()
                    .map_or_else(|| note.to_owned(), |c| format!("{note}\n{}", c.brief()));
                Decision {
                    device,
                    stamp,
                    label,
                    arch,
                    ticket: "",
                    note: &note,
                }
                .save(db, id)?;
                return Ok(seat.map_or(Destination::Unavailable, Destination::Selected));
            }
            Target::Host(stamp) => {
                return Ok(if !super::inventory::current(stamp) || !available() {
                    Destination::Unavailable
                } else if local_busy {
                    Destination::Waiting(bytes)
                } else {
                    Destination::Server
                });
            }
            Target::Auto(tickets) => tickets,
        };
        let local = available()
            .then(measure)
            .flatten()
            .filter(|c| c.fits(bytes));
        // Avoid sending large inputs elsewhere if an idle local slot is available.
        let nearby =
            !local_busy && bytes >= 16 * MIB && local.as_ref().is_some_and(|c| c.idle(bytes));
        if !nearby {
            for c in self.candidates(db, tickets, bytes)? {
                if let Some(seat) = self.reserve(&c.id, &c.stamp) {
                    let note = format!("自动选择 · 空闲且资源充足\n{}", c.capacity.brief());
                    Decision {
                        device: &c.id,
                        stamp: &c.stamp,
                        label: &c.label,
                        arch: &c.arch,
                        ticket: &c.ticket,
                        note: &note,
                    }
                    .save(db, id)?;
                    return Ok(Destination::Selected(seat));
                }
            }
        }
        // Wait only for work already owning a slot. A disconnected node or
        // an old version with no capacity sample must never block the queue.
        if (local_busy && local.is_some()) || self.busy_member(db, tickets)? {
            return Ok(Destination::Waiting(bytes));
        }
        let (destination, label, note) = if let Some(c) = local {
            let why = if nearby {
                "素材较大，优先在原处计算"
            } else {
                "没有合适的空闲计算设备，使用主服务"
            };
            (
                Destination::Server,
                "主服务",
                format!("自动选择 · {why}\n{}", c.brief()),
            )
        } else {
            (
                Destination::Unavailable,
                "未分配",
                "没有可用的隔离环境。检查设备的连接、版本、授权和剩余资源。".to_string(),
            )
        };
        Decision {
            device: "",
            stamp: "",
            label,
            arch: "",
            ticket: "",
            note: &note,
        }
        .save(db, id)?;
        Ok(destination)
    }
}

pub(in crate::execution) fn details(db: &Connection, run: i64) -> Result<Option<(String, String)>> {
    Ok(db
        .query_row(
            "SELECT label,arch,note FROM run_routes WHERE run=?",
            [run],
            |r| {
                let label: String = r.get(0)?;
                let arch: String = r.get(1)?;
                let caption = if arch.is_empty() {
                    label
                } else {
                    format!("{label} · Linux {arch}")
                };
                Ok((caption, r.get(2)?))
            },
        )
        .optional()?)
}
pub(crate) fn latest(db: &Connection, turn: i64) -> Result<Option<String>> {
    let last = db.query_row(
        "SELECT max(id) FROM calculations WHERE turn=?",
        [turn],
        |r| r.get::<_, Option<i64>>(0),
    )?;
    if let Some(id) = last
        && let Some((label, _)) = details(db, id)?
    {
        return Ok(Some(label));
    }
    let target = Target::for_turn(db, turn)?;
    if matches!(target, Some(Target::Auto(_)))
        && let Some(id) = last
        && db.query_row(
            "SELECT state='running' FROM calculations WHERE id=?",
            [id],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(Some("等待空闲设备".to_string()));
    }
    Ok(target.map(|t| t.caption()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fresh_capacity_is_required_and_load_is_normalized() {
        let mut sample =
            Sample::from(&json!({"cpus":4,"memory_mib":192,"space_mib":112,"load":89}));
        let cap = sample.current().unwrap();
        assert!(cap.idle(16 * MIB));
        assert!(!cap.idle(16 * MIB + 1));
        sample.0.as_mut().unwrap().0 -= Duration::from_secs(13);
        assert!(sample.current().is_none());
        for invalid in [
            json!({}),
            json!({"cpus":0,"memory_mib":2048,"space_mib":2048,"load":0}),
            json!({"cpus":1,"load":-1}),
        ] {
            assert!(Sample::from(&invalid).current().is_none());
        }
        let old = Sample::from(&json!({"cpus":8,"memory_mib":2048,"space_mib":2048,"load":90}));
        assert!(!old.current().unwrap().idle(0));
    }
}
