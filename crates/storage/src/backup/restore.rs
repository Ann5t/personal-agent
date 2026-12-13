//! Rebuild only the named domain records. No statement or destination path
//! originates in a backup. The same validator runs at review and at commit.
use super::{BROKEN, Entry, MAX_ROW, MAX_ROWS, SpaceKind, Summary, Version};
use crate::{documents, encode, runs};
use agent_domain as rules;
use agent_protocol::{
    Choice, MAX_SOURCE_BYTES, Message, Phase, Role, Space, goals::StepState, runs::Run,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};

fn check_id(id: &str) -> Result<()> {
    let valid = id.len() == 36
        && uuid::Uuid::try_parse(id).is_ok_and(|u| u.get_version_num() == 4 && u.to_string() == id);
    ensure!(valid, BROKEN);
    Ok(())
}
fn timestamp(ms: i64) -> Result<()> {
    ensure!((1..=253_402_300_799_999).contains(&ms), BROKEN);
    Ok(())
}
fn space(db: &Connection, s: Space, counts: &mut Summary) -> Result<()> {
    check_id(&s.id)?;
    timestamp(s.created)?;
    timestamp(s.updated)?;
    ensure!(rules::label(&s.title)? == s.title, BROKEN);
    let kind = match s.kind {
        SpaceKind::Project => {
            counts.projects += 1;
            "project"
        }
        SpaceKind::Chat => {
            counts.chats += 1;
            "chat"
        }
    };
    // Destination service choices must never come from the other computer.
    db.execute(
        "INSERT INTO spaces(id,kind,title,parent,archived,config,created,updated)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            s.id,
            kind,
            s.title,
            s.parent,
            s.archived,
            encode(&Choice::default())?,
            s.created,
            s.updated
        ],
    )?;
    Ok(())
}

fn message(db: &Connection, m: Message) -> Result<()> {
    check_id(&m.id)?;
    timestamp(m.created)?;
    let author = match m.role {
        Role::User => "user",
        Role::Assistant => "assistant",
    };
    let phase = match m.phase {
        Phase::Complete => "complete",
        Phase::Stopped => "stopped",
        Phase::Failed => "failed",
        Phase::Interrupted => "interrupted",
        _ => return Err(BROKEN.into()),
    };
    let info = &m.details;
    if let Some(progress) = &info.progress {
        ensure!(progress.state.closed(), BROKEN);
    }
    for c in info.files.iter().chain(&info.citations) {
        if !c.id.is_empty() {
            check_id(&c.id)?;
            ensure!(c.version > 0, BROKEN);
        }
        if !c.url.is_empty() {
            ensure!(rules::web::citation(&c.url, "", "").is_some(), BROKEN);
        }
    }
    db.execute("INSERT INTO messages(id,space,role,body,phase,created,details) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![m.id,m.space,author,m.body,phase,m.created,encode(info)?])?;
    Ok(())
}

fn version(db: &Connection, v: Version, bytes: &[u8]) -> Result<()> {
    timestamp(v.created)?;
    ensure!(
        (1..=MAX_ROWS as i64).contains(&v.version) && v.source.len() <= 2048,
        BROKEN
    );
    let name: String = db.query_row("SELECT name FROM documents WHERE id=?1", [&v.file], |r| {
        r.get(0)
    })?;
    let mut pages = vec![];
    if let Some(index) = &v.pdf {
        ensure!(
            index.split('\x0c').count() <= 240 && bytes.starts_with(b"%PDF-"),
            BROKEN
        );
        pages.extend(index.split('\x0c').map(String::from));
    }
    let file = rules::prepare_bytes(&name, bytes.to_vec(), false, &pages)?;
    ensure!(file.name == name && file.digest == v.digest, BROKEN);
    documents::write_revision(db, &v.file, v.version, &file, &v.source, v.created)
}

fn receipt(db: &Connection, run: Run) -> Result<()> {
    check_id(&run.ticket.id)?;
    timestamp(run.created)?;
    timestamp(run.updated)?;
    ensure!(
        !run.stage.active()
            && run.output.len() <= agent_protocol::runs::OUTPUT_LIMIT
            && rules::runs::fingerprint(&run.ticket)? == run.fingerprint,
        BROKEN
    );
    let space: String = db.query_row(
        "SELECT space FROM messages WHERE id=?1 AND role='assistant'",
        [&run.ticket.message],
        |r| r.get(0),
    )?;
    if let Some(input) = &run.ticket.input {
        let found:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM revisions r JOIN documents d ON r.document=d.id
            WHERE d.id=?1 AND r.version=?2 AND d.space=?3 AND r.digest=?4 AND length(r.content)=?5)",
            params![input.id,input.version,space,input.digest,input.size],|r|r.get(0))?;
        ensure!(found, BROKEN);
    }
    // There is no executable request or live lease for this history row.
    db.execute(
        "INSERT INTO runs(id,space,message,target,active,waiting,due,data,summary)
        VALUES(?1,?2,?3,?4,0,0,0,?5,?6)",
        params![
            run.ticket.id,
            space,
            run.ticket.message,
            run.ticket.proposal.target.id,
            encode(&run)?,
            runs::history(&run)
        ],
    )?;
    Ok(())
}

fn relations(db: &Connection) -> Result<()> {
    for sql in [
        "SELECT 1 FROM spaces c JOIN spaces p ON c.parent=p.id WHERE p.kind<>'project'",
        "SELECT 1 FROM documents d WHERE d.version<>(SELECT count(*) FROM revisions r WHERE r.document=d.id)
          OR d.version<>(SELECT max(version) FROM revisions r WHERE r.document=d.id)",
        "SELECT 1 FROM documents d JOIN spaces s ON s.id=d.space WHERE d.shared AND s.kind<>'project'",
        "SELECT 1 FROM project_notes n JOIN messages m ON m.id=n.message JOIN documents d ON d.id=n.document
           WHERE m.role<>'assistant' OR m.phase<>'complete' OR d.space<>m.space OR d.shared=0 OR lower(substr(d.name,-3))<>'.md'",
        "SELECT 1 FROM run_results rr JOIN runs r ON rr.run=r.id JOIN documents d ON d.id=rr.document WHERE r.space<>d.space",
        "SELECT 1 FROM messages m LEFT JOIN goals g ON m.id=g.message
           WHERE (json_type(m.details,'$.progress')='object' AND g.message IS NULL)
             OR (g.message IS NOT NULL AND (m.role<>'assistant' OR json_extract(m.details,'$.progress.state') IS NOT json_extract(g.data,'$.progress.state')))",
    ] {
        ensure!(!db.prepare(sql)?.exists([])?, BROKEN);
    }
    Ok(())
}

fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (out, rest) = data.split_at_checked(n).ok_or(BROKEN)?;
    *data = rest;
    Ok(out)
}

pub(super) fn apply(db: &Connection, mut data: &[u8]) -> Result<Summary> {
    let created = i64::from_le_bytes(take(&mut data, 8)?.try_into()?);
    timestamp(created)?;
    let mut counts = Summary {
        created,
        ..Summary::default()
    };
    let mut n = 0;
    db.execute_batch("PRAGMA defer_foreign_keys=ON;")?;
    while !data.is_empty() {
        let len = u32::from_le_bytes(take(&mut data, 4)?.try_into()?) as usize;
        n += 1;
        ensure!(n <= MAX_ROWS && len <= MAX_ROW, BROKEN);
        let entry: Entry = serde_json::from_slice(take(&mut data, len)?)?;
        match entry {
            Entry::Space(s) => space(db, *s, &mut counts)?,
            Entry::Message(m) => {
                message(db, *m)?;
                counts.messages += 1;
            }
            Entry::File(f) => {
                check_id(&f.id)?;
                timestamp(f.updated)?;
                ensure!((1..=MAX_ROWS as i64).contains(&f.latest), BROKEN);
                if let Some(when) = f.removed {
                    timestamp(when)?;
                    ensure!(f.shared, BROKEN);
                }
                db.execute("INSERT INTO documents(id,space,name,shared,version,updated,removed) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![f.id,f.space,f.name,f.shared,f.latest,f.updated,f.removed])?;
                counts.files += 1;
            }
            Entry::Revision(v) => {
                ensure!(v.length <= MAX_SOURCE_BYTES, BROKEN);
                let bytes = take(&mut data, v.length)?;
                version(db, v, bytes)?;
                counts.versions += 1;
            }
            Entry::Note(message, file) => {
                db.execute(
                    "INSERT INTO project_notes(message,document) VALUES(?1,?2)",
                    params![message, file],
                )?;
            }
            Entry::Run(r) => {
                receipt(db, *r)?;
                counts.runs += 1;
            }
            Entry::Result(run, file, v) => {
                db.execute(
                    "INSERT INTO run_results(run,document,version) VALUES(?1,?2,?3)",
                    params![run, file, v],
                )?;
            }
            Entry::Goal(id, g) => {
                ensure!(
                    g.progress.state.closed()
                        && g.steps.iter().all(|s| s.state != StepState::Active),
                    BROKEN
                );
                db.execute(
                    "INSERT INTO goals(message,prepared,data) VALUES(?1,NULL,?2)",
                    params![id, encode(&g)?],
                )?;
            }
            Entry::Notice(m) => {
                timestamp(m.created)?;
                check_id(&m.id)?;
                ensure!(
                    m.url.is_empty() || rules::web::citation(&m.url, "", "").is_some(),
                    BROKEN
                );
                db.execute("INSERT INTO notices(id,identity,anchor,peer,topic,title,summary,url,via,created,seen,archived,reply)
                            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                    params![m.id,m.identity,m.anchor,m.peer,m.topic,m.title,m.summary,m.url,m.via,m.created,m.seen,m.archived,m.reply])?;
                counts.notices += 1;
            }
            Entry::Excluded(id) => {
                db.execute("INSERT INTO inbox_excluded(space) VALUES(?1)", [id])?;
            }
            Entry::Muted(topic) => {
                db.execute(
                    "INSERT OR IGNORE INTO inbox_muted(topic) VALUES(?1)",
                    [topic],
                )?;
            }
        }
    }
    ensure!(counts.projects + counts.chats > 0, BROKEN);
    relations(db)?;
    Ok(counts)
}
