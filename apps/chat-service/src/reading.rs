//! A live reader can temporarily be looking at an older page than a second
//! device. Only a deliberate scroll changes the shared position.
use crate::Store;
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

#[derive(PartialEq)]
pub(super) struct Position {
    pub offset: f64,
    pub anchor: String,
    pub ratio: f64,
}

impl Position {
    fn parse(p: &Value) -> Option<Self> {
        let offset = p["bookmark"].as_f64()?;
        let anchor = p["anchor"].as_str()?;
        let ratio = p["ratio"].as_f64()?;
        if !(-1.0..=f32::MAX as f64).contains(&offset)
            || !(0.0..=1.0).contains(&ratio)
            || anchor.len() > 128
            || (offset < 0. && (offset != -1. || !anchor.is_empty()))
        {
            return None;
        }
        Some(Self {
            offset,
            anchor: anchor.to_owned(),
            ratio,
        })
    }
}

// "Latest" can be an entire page beyond the unread answer. Honor the
// reader's choice only for that room and answer, without changing seen.
pub(super) fn following_tail(resume: Option<&Value>, room: i64, answer: i64) -> bool {
    resume.is_some_and(|hint| {
        hint["id"] == room
            && hint["tail_answer"] == answer
            && Position::parse(hint).is_some_and(|p| p.offset < 0.)
    })
}

impl Store {
    pub(super) fn save_position(&self, p: &Position, depth: i64) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO reading VALUES(?1,?2,?3,?4,?5)",
            params![self.active, p.offset, depth, p.anchor, p.ratio],
        )?;
        Ok(())
    }

    pub(super) fn reading_position(&self, resume: Option<&Value>) -> Result<Position> {
        let shared = self
            .db
            .query_row(
                "SELECT offset,anchor,ratio FROM reading WHERE room=?",
                [self.active],
                |r| {
                    Ok(Position {
                        offset: r.get(0)?,
                        anchor: r.get(1)?,
                        ratio: r.get(2)?,
                    })
                },
            )
            .optional()?
            .unwrap_or(Position {
                offset: -1.,
                anchor: String::new(),
                ratio: 0.,
            });
        let Some(hint) = resume else {
            return Ok(shared);
        };
        let Some(local) = Position::parse(hint) else {
            return Ok(shared);
        };
        if local.offset >= 0. {
            let Some(turn) = local.anchor.split_once('/').and_then(|(id, part)| {
                if part.is_empty() {
                    None
                } else {
                    id.parse::<i64>().ok()
                }
            }) else {
                return Ok(shared);
            };
            let belongs: bool = self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE room=? AND seq=?)",
                params![self.active, turn],
                |r| r.get(0),
            )?;
            if !belongs {
                return Ok(shared);
            }
        }
        // Only offline edits carry the original position. The service serializes
        // view commands, so no other reader can move between this check and save.
        if local != shared && Position::parse(&hint["base"]).as_ref() == Some(&shared) {
            self.save_position(&local, 30)?;
        }
        Ok(local)
    }
}

#[test]
fn opening_a_reply_is_distinct_from_reaching_its_end_on_either_device() -> Result<()> {
    use crate::{Event, Session};
    use serde_json::json;
    use std::sync::mpsc;

    let home = tempfile::tempdir()?;
    let mut db = Store::open(home.path())?;
    let reply = db.begin("thread", "我们做到哪了")?;
    let room = db.active;
    db.finish(reply, &"一段还没看完的回答。\n\n".repeat(80), "complete")?;
    let (tx, rx) = mpsc::channel();
    let mut session = Session::new(db, rx);
    let mut readers = Vec::new();
    for id in 1..=3 {
        let (out, messages) = mpsc::sync_channel(64);
        tx.send(Event::Join(id, out))?;
        tx.send(Event::Ui(
            id,
            json!({"op":"attach","device":format!("{id:032x}"),"id":room,
                "paired":true,"foreground":true}),
        ))?;
        readers.push(messages);
        // The first view merely opened. The second one scrolled to the end.
        if id == 2 {
            tx.send(Event::Ui(
                id,
                json!({"op":"observed","id":room,"sequence":reply}),
            ))?;
        }
    }
    drop(tx);
    session.serve(home.path())?;
    for (messages, unread) in readers.into_iter().zip([true, true, false]) {
        let history = messages
            .try_iter()
            .map(|s| serde_json::from_str::<Value>(&s).unwrap())
            .find(|e| e["event"] == "history")
            .unwrap();
        assert_eq!(history["answer_seq"], reply);
        assert_eq!(history["answer_unread"], unread);
    }
    Ok(())
}

#[test]
fn pending_answer_precedes_separate_results_only_on_first_open() -> Result<()> {
    use crate::{Event, Session};
    use serde_json::json;
    use std::sync::mpsc;

    let home = tempfile::tempdir()?;
    let mut db = Store::open(home.path())?;
    let reply = db.begin("thread", "之前那份呢")?;
    let room = db.active;
    db.finish(reply, "先看这份答复。", "complete")?;
    // As with discovery results, appending these does not advance rooms.last_seq.
    for _ in 0..30 {
        db.db.execute(
            "INSERT INTO turns(seq,room,prompt,reply,state)
             VALUES((SELECT high+1 FROM chat_ids WHERE kind='turn'),?,'','后续进展','complete')",
            [room],
        )?;
    }
    let (tx, rx) = mpsc::channel();
    let mut session = Session::new(db, rx);
    let (out, messages) = mpsc::sync_channel(64);
    tx.send(Event::Join(1, out))?;
    tx.send(Event::Ui(
        1,
        json!({"op":"attach","device":format!("{:032x}",1),"id":room,
            "paired":true,"foreground":true}),
    ))?;
    tx.send(Event::Ui(1, json!({"op":"latest","id":room})))?;
    let mut reattached = Vec::new();
    for (id, owner, answer, latest) in [
        (2, room, reply, true),
        (3, room, reply + 1, false),
        (4, room + 1, reply, false),
    ] {
        let (out, pages) = mpsc::sync_channel(64);
        tx.send(Event::Join(id, out))?;
        tx.send(Event::Ui(
            id,
            json!({"op":"attach","device":format!("{id:032x}"),"id":room,
                "paired":true,"foreground":true,
                "resume":{"id":owner,"bookmark":-1,"anchor":"","ratio":0,"tail_answer":answer}}),
        ))?;
        reattached.push((pages, latest));
    }
    drop(tx);
    session.serve(home.path())?;
    let history = messages
        .try_iter()
        .map(|s| serde_json::from_str::<Value>(&s).unwrap())
        .filter(|e| e["event"] == "history")
        .collect::<Vec<_>>();
    let first = history.first().unwrap();
    assert_eq!(first["answer_at_edge"], true);
    assert_eq!(first["turns"][0]["seq"], reply);
    assert_eq!(first["newer"], true);
    let last = history.last().unwrap();
    assert_eq!(last["newer"], false);
    assert_eq!(last["turns"][29]["reply"], "后续进展");
    for (pages, latest) in reattached {
        let page = pages
            .try_iter()
            .map(|s| serde_json::from_str::<Value>(&s).unwrap())
            .find(|e| e["event"] == "history")
            .unwrap();
        assert_eq!(page["newer"], !latest);
        assert_eq!(page["answer_unread"], true);
        if latest {
            assert_eq!(page["turns"][29]["reply"], "后续进展");
        } else {
            assert_eq!(page["turns"][0]["seq"], reply);
        }
    }
    Ok(())
}
