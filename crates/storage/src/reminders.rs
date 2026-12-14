//! A plain reminder only delivers a local inbox message. A separate explicit
//! brief plan is required before the scheduler can call a model or a search.
mod briefs;
use crate::{Store, decode, encode, spaces};
use agent_domain::{Invalid, reminders as rules};
use agent_protocol::{
    Details, SpaceKind, new_id, now_ms,
    reminders::{Change, Reminder, Timing},
};
use anyhow::{Result, ensure};
pub(crate) use briefs::{pause_service, recover};
use rusqlite::{Connection, OptionalExtension, params};

const CHANGED: Invalid = Invalid("这条提醒已被修改或移除，请核对最新时间。");
const HIDDEN: Invalid = Invalid("原对话已归档、移除或已排除。请先恢复并允许助手参考。");
const BAD_TIME: Invalid = Invalid("请选一个还没到的时间。");

fn insert(db: &Connection, item: &Reminder, fingerprint: &str) -> Result<()> {
    db.execute(
        "INSERT INTO reminders(id,anchor,fingerprint,due,active,data) VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            item.id,
            item.anchor,
            fingerprint,
            item.timing.due,
            !item.paused && !item.done,
            encode(item)?
        ],
    )?;
    Ok(())
}
fn update(db: &Connection, item: &mut Reminder) -> Result<()> {
    item.revision = item.revision.checked_add(1).ok_or(CHANGED)?;
    db.execute(
        "UPDATE reminders SET data=?1,active=?2,due=?3 WHERE id=?4",
        params![
            encode(item)?,
            !item.paused && !item.done,
            item.timing.due,
            item.id
        ],
    )?;
    Ok(())
}
fn source(db: &Connection, space: &str, id: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages m JOIN assistant_spaces s ON s.id=m.space
        WHERE m.id=?1 AND s.id=?2 AND m.phase='complete')",
        params![id, space],
        |r| r.get(0),
    )?)
}
fn validate(db: &Connection, time: &Timing) -> Result<u8> {
    ensure!(time.due > now_ms(), BAD_TIME);
    if let Some(spec) = &time.brief {
        briefs::validate(db, spec)?;
        if !spec.native && spec.sources.is_empty() {
            let (_, day) = agent_domain::web::calendar(&time.title, time.due, time.offset_minutes)?;
            ensure!(day.is_none(), Invalid("请为当天的新闻简报选择联网来源。"));
        }
    }
    Ok(rules::validate(time)?)
}

fn add(
    db: &Connection,
    request: String,
    space: Option<String>,
    anchor: Option<String>,
    mut timing: Timing,
) -> Result<Reminder> {
    ensure!(
        matches!(request.len(), 32 | 36)
            && request.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-'),
        CHANGED
    );
    timing.title = timing.title.trim().to_string();
    let fingerprint = agent_domain::digest(&serde_json::to_vec(&(&space, &anchor, &timing))?);
    if let Some((hash, data)) = db
        .query_row(
            "SELECT fingerprint,data FROM reminders WHERE id=?1",
            [&request],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        ensure!(hash == fingerprint, CHANGED);
        return Ok(serde_json::from_str(&data)?);
    }
    let day = validate(db, &timing)?;
    let scope = match space {
        Some(id) => id,
        None => {
            ensure!(anchor.is_none(), HIDDEN);
            spaces::create(
                db,
                SpaceKind::Chat,
                &agent_domain::summary(&timing.title, 32),
            )?
            .id
        }
    };
    let origin = match anchor {
        Some(id) => id,
        None => {
            let id = new_id();
            let at = now_ms();
            let mut details = Details {
                private: true,
                local_note: true,
                ..Details::default()
            };
            let label = rules::label(&timing)?;
            db.execute(
                "INSERT INTO messages(id,space,role,body,phase,created,details)
                VALUES(?1,?2,'user',?3,'complete',?4,?5)",
                params![
                    id,
                    scope,
                    if timing.brief.is_some() {
                        format!("定时整理 · {}", timing.title)
                    } else {
                        format!("提醒我{}", timing.title)
                    },
                    at,
                    encode(&details)?
                ],
            )?;
            details.service_name = "提醒".into();
            details.reply_to = Some(id.clone());
            db.execute(
                "INSERT INTO messages(id,space,role,body,phase,created,details)
                VALUES(?1,?2,'assistant',?3,'complete',?4,?5)",
                params![
                    new_id(),
                    scope,
                    if timing.brief.is_some() {
                        format!("已设置定时简报。{label}")
                    } else {
                        format!("已设置提醒。{label}")
                    },
                    at,
                    encode(&details)?
                ],
            )?;
            db.execute(
                "UPDATE spaces SET updated=?1 WHERE id=?2",
                params![at, scope],
            )?;
            id
        }
    };
    ensure!(source(db, &scope, &origin)?, HIDDEN);
    let item = Reminder {
        running: false,
        id: request,
        space: scope,
        anchor: origin,
        day,
        timing,
        paused: false,
        done: false,
        revision: 1,
    };
    insert(db, &item, &fingerprint)?;
    Ok(item)
}

pub(crate) fn pause_hidden(db: &Connection, scope: &str) -> Result<()> {
    let items = db
        .prepare(
            "SELECT r.data FROM reminders r JOIN messages m ON r.anchor=m.id
        JOIN spaces s ON m.space=s.id LEFT JOIN assistant_spaces a ON a.id=s.id
        WHERE r.active AND a.id IS NULL AND (s.id=?1 OR s.parent=?1)",
        )?
        .query_map([scope], |r| decode(r.get(0)?))?
        .collect::<rusqlite::Result<Vec<Reminder>>>()?;
    for mut item in items {
        item.running = false;
        item.paused = true;
        update(db, &mut item)?;
    }
    Ok(())
}

pub(crate) fn restore(db: &Connection, mut item: Reminder) -> Result<()> {
    rules::validate(&item.timing)?;
    ensure!(
        item.revision > 0
            && item.revision < i64::MAX / 2
            && (1..=31).contains(&item.day)
            && matches!(item.id.len(), 32 | 36)
            && item.id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1 AND space=?2)",
                params![item.anchor, item.space],
                |r| r.get::<_, bool>(0)
            )?,
        CHANGED
    );
    // Do not create a second emitting scheduler when a backup is imported.
    item.running = false;
    item.paused = !item.done;
    item.revision += 1;
    insert(db, &item, "restored")
}

impl Store {
    pub fn reminders(&self) -> Result<Vec<Reminder>> {
        let db = self.lock()?;
        Ok(db
            .prepare(
                "SELECT r.data FROM reminders r JOIN messages m ON m.id=r.anchor
            JOIN spaces s ON s.id=m.space LEFT JOIN spaces p ON s.parent=p.id
            WHERE s.removed IS NULL AND p.removed IS NULL
            ORDER BY r.active DESC,r.due,r.id",
            )?
            .query_map([], |r| decode(r.get(0)?))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn reminder(&self, change: Change) -> Result<Option<Reminder>> {
        self.write(|db| {
            let (id, revision, edit) = match change {
                Change::Add {
                    request,
                    space,
                    anchor,
                    timing,
                } => return Ok(Some(add(db, request, space, anchor, timing)?)),
                Change::Edit {
                    id,
                    revision,
                    timing,
                } => (id, revision, Some(Some(timing))),
                Change::Pause { id, revision } => (id, revision, Some(None)),
                Change::Remove { id, revision } => (id, revision, None),
            };
            let mut item: Reminder = db
                .query_row("SELECT data FROM reminders WHERE id=?1", [&id], |r| {
                    decode(r.get(0)?)
                })
                .optional()?
                .ok_or(CHANGED)?;
            ensure!(item.revision == revision, CHANGED);
            item.running = false;
            match edit {
                Some(Some(mut timing)) => {
                    ensure!(source(db, &item.space, &item.anchor)?, HIDDEN);
                    timing.title = timing.title.trim().to_string();
                    let day = validate(db, &timing)?;
                    if item.timing.due != timing.due
                        || item.timing.repeat != timing.repeat
                        || item.timing.offset_minutes != timing.offset_minutes
                    {
                        item.day = day;
                    }
                    item.timing = timing;
                    item.paused = false;
                    item.done = false;
                }
                Some(None) => {
                    ensure!(!item.done && !item.paused, CHANGED);
                    item.paused = true;
                }
                None => {
                    db.execute("DELETE FROM reminders WHERE id=?1", [&id])?;
                    return Ok(None);
                }
            }
            update(db, &mut item)?;
            Ok(Some(item))
        })
    }
    pub fn due_reminders(&self, now: i64) -> Result<usize> {
        self.write(|db|{
            let due=db.prepare("SELECT data FROM reminders WHERE active AND due<=?1 AND json_extract(data,'$.timing.brief') IS NULL ORDER BY due LIMIT 100")?
                .query_map([now],|r|decode(r.get(0)?))?.collect::<rusqlite::Result<Vec<Reminder>>>()?;
            let n=due.len();
            for mut item in due {
                if !source(db,&item.space,&item.anchor)? {
                    item.paused=true;
                } else {
                    let key=format!("reminder:{}:{}",item.id,item.timing.due);
                    db.execute("INSERT OR IGNORE INTO notices(id,identity,anchor,topic,title,summary,url,via,created)
                    VALUES(?1,?2,?3,?4,?5,?6,'','定时提醒',?7)",params![new_id(),key,item.anchor,item.id,item.timing.title,rules::label(&item.timing)?,now])?;
                    if let Some(next)=rules::next(&item.timing,item.day,now)?{item.timing.due=next}
                    else{item.done=true}
                }
                update(db,&mut item)?;
            }
            Ok(n)
        })
    }
}
