use super::{BROKEN, Entry, File, LARGE, MAX_ROW, MAX_ROWS, Notice, Version};
use crate::{decode, spaces, turns};
use agent_domain::{Invalid, digest};
use agent_protocol::{
    Choice, Phase,
    goals::{Goal, Progress, State, StepState},
    now_ms,
    runs::Run,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, Row};
use zeroize::Zeroizing;

use std::io::Write;
struct Writer<W> {
    data: W,
    count: usize,
}
impl<W: Write> Writer<W> {
    fn add(&mut self, entry: Entry, bytes: &[u8]) -> Result<()> {
        let header = Zeroizing::new(serde_json::to_vec(&entry)?);
        ensure!(self.count < MAX_ROWS && header.len() <= MAX_ROW, LARGE);
        self.data.write_all(&(header.len() as u32).to_le_bytes())?;
        self.data.write_all(&header)?;
        self.data.write_all(bytes)?;
        self.count += 1;
        Ok(())
    }
    fn rows(
        &mut self,
        db: &Connection,
        sql: &str,
        f: impl Fn(&Row<'_>) -> rusqlite::Result<Entry>,
    ) -> Result<()> {
        let mut statement = db.prepare(sql)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            self.add(f(row)?, &[])?;
        }
        Ok(())
    }
}

fn close_paused(p: &mut Progress) {
    if !p.state.closed() {
        p.state = State::Stopped;
        p.label = "只保留换机前的进度，未在本机续跑。".to_owned();
    }
}

pub(super) fn snapshot(db: &Connection, data: impl Write) -> Result<()> {
    let working: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE phase IN ('pending','running'))
        OR EXISTS(SELECT 1 FROM runs WHERE active=1)
        OR EXISTS(SELECT 1 FROM runs WHERE json_extract(data,'$.readout.phase') IN ('pending','running'))",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        !working,
        Invalid("还有进行中或等待确认的工作。请等它完成、暂停或跳过后再导出。")
    );
    let mut out = Writer { data, count: 0 };
    out.data.write_all(&now_ms().to_le_bytes())?;
    let all = spaces::all(db)?;
    ensure!(
        !all.is_empty()
            || db.query_row("SELECT EXISTS(SELECT 1 FROM skills)", [], |r| r
                .get::<_, bool>(0))?,
        Invalid("本机还没有可导出的项目、对话或技能。")
    );
    for mut space in all.into_iter().rev() {
        space.defaults = Choice::default();
        space.access.clear();
        out.add(Entry::Space(Box::new(space)), &[])?;
    }
    out.rows(
        db,
        "SELECT id,space,role,body,phase,created,details FROM messages ORDER BY seq",
        |r| {
            let mut m = turns::row(r)?;
            if let Some(progress) = &mut m.details.progress {
                close_paused(progress);
                if m.phase == Phase::Interrupted {
                    m.phase = Phase::Stopped;
                }
            }
            Ok(Entry::Message(Box::new(m)))
        },
    )?;
    out.rows(
        db,
        "SELECT id,space,name,shared,version,updated,removed FROM documents ORDER BY rowid",
        |r| {
            Ok(Entry::File(File {
                id: r.get(0)?,
                space: r.get(1)?,
                name: r.get(2)?,
                shared: r.get(3)?,
                latest: r.get(4)?,
                updated: r.get(5)?,
                removed: r.get(6)?,
            }))
        },
    )?;
    let mut revisions = db.prepare(
        "SELECT document,version,created,source,digest,content,
        CASE WHEN mime='application/pdf' THEN extracted END,payload,coalesce(byte_count,length(content)),
        CASE WHEN mime NOT LIKE 'text/%' AND mime!='application/pdf' AND extracted!='' THEN extracted END FROM revisions ORDER BY rowid",
    )?;
    let mut rows = revisions.query([])?;
    while let Some(r) = rows.next()? {
        let bytes = r.get_ref(5)?.as_blob()?;
        let v = Version {
            file: r.get(0)?,
            version: r.get(1)?,
            created: r.get(2)?,
            source: r.get(3)?,
            digest: r.get(4)?,
            length: r.get(8)?,
            pdf: r.get(6)?,
            extracted: r.get(9)?,
        };
        let expected = v.digest.clone();
        let size = v.length;
        out.add(Entry::Revision(v), &[])?;
        let hash = if let Some(id) = r.get::<_, Option<String>>(7)? {
            crate::parts::write_to(db, &id, size, &mut out.data)?
        } else {
            out.data.write_all(bytes)?;
            digest(bytes)
        };
        ensure!(
            hash == expected,
            Invalid("本机有资料未通过内容校验，未导出备份。")
        );
    }
    out.rows(
        db,
        &format!("SELECT {} FROM memories k", crate::memory::FIELDS),
        |r| Ok(Entry::Memory(crate::memory::row(r)?)),
    )?;
    out.rows(
        db,
        "SELECT id,space,name,revision,automatic,description,body,resources FROM skills",
        |r| Ok(Entry::Skill(crate::skills::row(r)?)),
    )?;
    out.rows(db, "SELECT space FROM memory_paused", |r| {
        Ok(Entry::MemoryPaused(r.get(0)?))
    })?;
    out.rows(db, "SELECT message,document FROM project_notes", |r| {
        Ok(Entry::Note(r.get(0)?, r.get(1)?))
    })?;
    out.rows(db, "SELECT data FROM runs ORDER BY rowid", |r| {
        let run: Run = decode(r.get(0)?)?;
        Ok(Entry::Run(Box::new(run)))
    })?;
    out.rows(db, "SELECT run,document,version FROM run_results", |r| {
        Ok(Entry::Result(r.get(0)?, r.get(1)?, r.get(2)?))
    })?;
    out.rows(db, "SELECT message,data FROM goals", |r| {
        let mut goal: Goal = decode(r.get(1)?)?;
        close_paused(&mut goal.progress);
        for step in &mut goal.steps {
            if step.state == StepState::Active {
                step.state = StepState::Interrupted;
            }
        }
        Ok(Entry::Goal(r.get(0)?, Box::new(goal)))
    })?;
    out.rows(db,"SELECT id,identity,anchor,peer,topic,title,summary,url,via,created,seen,archived,reply,brief FROM notices ORDER BY rowid",
        |r|Ok(Entry::Notice(Box::new(Notice{
            brief:crate::decode(r.get(13)?)?,
            id:r.get(0)?,identity:r.get(1)?,anchor:r.get(2)?,peer:r.get(3)?,topic:r.get(4)?,title:r.get(5)?,
            summary:r.get(6)?,url:r.get(7)?,via:r.get(8)?,created:r.get(9)?,seen:r.get(10)?,archived:r.get(11)?,reply:r.get(12)?,
        }))))?;
    out.rows(db, "SELECT data FROM reminders", |r| {
        Ok(Entry::Reminder(decode(r.get(0)?)?))
    })?;
    out.rows(db, "SELECT space FROM inbox_excluded", |r| {
        Ok(Entry::Excluded(r.get(0)?))
    })?;
    out.rows(db, "SELECT topic FROM inbox_muted", |r| {
        Ok(Entry::Muted(r.get(0)?))
    })?;
    ensure!(out.count > 0, BROKEN);
    Ok(())
}
