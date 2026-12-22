//! Results are searchable turns. They neither advance the conversation's
//! ordering cursor nor act as user replies. Read receipts name one result.
use super::*;

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TABLE discovery_results(
          seq INTEGER PRIMARY KEY,room INTEGER NOT NULL,origin TEXT NOT NULL,
          created INTEGER NOT NULL DEFAULT(unixepoch()),read_at INTEGER,UNIQUE(room,origin));
        CREATE INDEX finding_results ON discovery_results(room,seq);
        CREATE TABLE result_totals(room INTEGER PRIMARY KEY,entries INTEGER NOT NULL,
          unread INTEGER NOT NULL,latest INTEGER NOT NULL);
        CREATE VIEW readable_findings AS
          SELECT d.room FROM discoveries d JOIN rooms r ON r.id=d.room
          WHERE r.folder='inbox' AND NOT EXISTS(SELECT 1 FROM source_news n WHERE n.room=d.room AND n.retired=1)
          AND NOT EXISTS(SELECT 1 FROM project_state p WHERE p.project=d.project AND p.folder!='inbox');
        CREATE VIEW readable_results AS
          SELECT x.* FROM discovery_results x JOIN readable_findings f ON f.room=x.room
          JOIN turns t ON t.seq=x.seq AND t.room=x.room;
        CREATE TRIGGER add_result AFTER INSERT ON discovery_results BEGIN
          SELECT RAISE(ABORT,'missing result turn') WHERE NOT EXISTS(
            SELECT 1 FROM turns WHERE seq=NEW.seq AND room=NEW.room);
          INSERT INTO result_totals VALUES(NEW.room,1,NEW.read_at IS NULL,NEW.seq)
          ON CONFLICT(room) DO UPDATE SET entries=entries+1,unread=unread+excluded.unread,
            latest=max(latest,excluded.latest);
        END;
        CREATE TRIGGER mark_result AFTER UPDATE OF read_at ON discovery_results
        WHEN EXISTS(SELECT 1 FROM turns WHERE seq=NEW.seq AND room=NEW.room) BEGIN
          UPDATE result_totals SET unread=unread+(NEW.read_at IS NULL)-(OLD.read_at IS NULL)
            WHERE room=NEW.room;
        END;
        CREATE TRIGGER subtract_result AFTER DELETE ON discovery_results
        WHEN EXISTS(SELECT 1 FROM turns WHERE seq=OLD.seq AND room=OLD.room) BEGIN
          DELETE FROM result_totals WHERE room=OLD.room AND entries=1;
          UPDATE result_totals SET entries=entries-1,unread=unread-(OLD.read_at IS NULL),
            latest=CASE WHEN latest!=OLD.seq THEN latest ELSE
              (SELECT x.seq FROM discovery_results x JOIN turns t ON t.seq=x.seq AND t.room=x.room
               WHERE x.room=OLD.room ORDER BY x.seq DESC LIMIT 1) END
            WHERE room=OLD.room;
        END;
        CREATE TRIGGER moved_result AFTER UPDATE OF room ON turns
        WHEN OLD.room!=NEW.room AND EXISTS(SELECT 1 FROM discovery_results WHERE seq=NEW.seq) BEGIN
          DELETE FROM result_totals WHERE room=(SELECT room FROM discovery_results WHERE seq=NEW.seq);
          INSERT INTO result_totals SELECT x.room,count(*),sum(x.read_at IS NULL),max(x.seq)
            FROM discovery_results x JOIN turns t ON t.seq=x.seq AND t.room=x.room
            WHERE x.room=(SELECT room FROM discovery_results WHERE seq=NEW.seq) GROUP BY x.room;
        END;
        CREATE TRIGGER result_seen AFTER UPDATE OF read_at ON discovery_results
        WHEN NEW.read_at IS NOT NULL BEGIN DELETE FROM attention WHERE seq=NEW.seq; END;
        CREATE TRIGGER forget_discovery_result BEFORE DELETE ON turns BEGIN
          DELETE FROM discovery_results WHERE seq=OLD.seq;
          DELETE FROM attention WHERE seq=OLD.seq;
        END;
        CREATE TRIGGER remove_source_results AFTER UPDATE OF retired ON source_news
        WHEN NEW.retired=1 BEGIN
          DELETE FROM turns WHERE seq IN (SELECT seq FROM discovery_results WHERE room=NEW.room);
          DELETE FROM bindings WHERE room=NEW.room;
        END;")?;
    Ok(())
}

/// Call in the transaction recording the final trial or the finished step.
pub fn publish(tx: &Connection, room: i64, origin: &str, body: &str) -> Result<bool> {
    let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM discoveries d JOIN rooms r ON r.id=d.room
        WHERE r.id=?1 AND r.folder='inbox' AND NOT EXISTS(SELECT 1 FROM source_news WHERE room=?1 AND retired=1)
        AND NOT EXISTS(SELECT 1 FROM project_state p WHERE p.project=d.project AND p.folder!='inbox')
        AND NOT EXISTS(SELECT 1 FROM discovery_results WHERE room=?1 AND origin=?2))",
        params![room,origin],|r|r.get(0))?;
    if !valid {
        return Ok(false);
    }
    let seq: i64 = tx.query_row(
        "INSERT INTO turns(seq,room,prompt,reply,state)
        VALUES((SELECT high+1 FROM chat_ids WHERE kind='turn'),?,'',?,'complete') RETURNING seq",
        params![room, body],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO discovery_results(seq,room,origin) VALUES(?,?,?)",
        params![seq, room, origin],
    )?;
    tx.execute(
        "INSERT INTO attention(room,seq,kind) VALUES(?,?,'result')",
        [room, seq],
    )?;
    Ok(true)
}

/// Each device can expand one finding. Other rooms send counts, never excerpts.
#[derive(Default)]
pub struct Totals {
    count: i64,
    unread: i64,
    latest: i64,
}
const TOTALS_SQL: &str = "SELECT x.room,x.entries,x.unread,x.latest
        FROM result_totals x JOIN readable_findings f ON f.room=x.room";
pub fn totals(db: &Connection) -> Result<HashMap<i64, Totals>> {
    let mut q = db.prepare_cached(TOTALS_SQL)?;
    Ok(q.query_map([], |row| {
        Ok((
            row.get(0)?,
            Totals {
                count: row.get(1)?,
                unread: row.get(2)?,
                latest: row.get(3)?,
            },
        ))
    })?
    .collect::<rusqlite::Result<_>>()?)
}
impl Totals {
    pub fn attach(
        &self,
        db: &Connection,
        row: &mut Value,
        page: Option<(i64, i64)>,
    ) -> Result<bool> {
        row["result_count"] = json!(self.count);
        row["result_unread"] = json!(self.unread);
        row["result_latest"] = json!(self.latest);
        if let Some((room, before)) = page
            && row["id"] == room
            && self.count > 1
        {
            let mut entries = items(db, room, before)?;
            if entries.len() > PAGE {
                entries.pop();
                row["result_next"] = entries[PAGE - 1]["seq"].clone();
            }
            row["result_before"] = json!(before);
            row["results"] = Value::Array(entries);
        }
        Ok(self.unread > 0)
    }
}
/// A receipt follows an exact result even when it is on another page.
pub fn state(db: &Connection, open: Option<(i64, i64)>) -> Result<Value> {
    let Some((room, seq)) = open else {
        return Ok(Value::Null);
    };
    let unread = db
        .prepare_cached("SELECT read_at IS NULL FROM readable_results WHERE room=? AND seq=?")?
        .query_row([room, seq], |r| r.get::<_, bool>(0))
        .optional()?;
    Ok(json!({"room":room,"seq":seq,"available":unread.is_some(),"unread":unread.unwrap_or(false)}))
}

const PAGE: usize = 8;
#[cfg(test)]
pub fn list(db: &Connection, room: i64) -> Result<Value> {
    Ok(Value::Array(items(db, room, 0)?))
}
fn items(db: &Connection, room: i64, before: i64) -> Result<Vec<Value>> {
    let mut q = db.prepare_cached(
        "SELECT x.seq,x.read_at IS NULL,substr(t.reply,1,72),
        strftime('%m-%d %H:%M',x.created,'unixepoch','localtime') FROM readable_results x
        JOIN turns t ON t.seq=x.seq WHERE x.room=? AND x.seq<? ORDER BY x.seq DESC LIMIT ?",
    )?;
    Ok(q.query_map(
        [
            room,
            if before > 0 { before } else { i64::MAX },
            PAGE as i64 + 1,
        ],
        |r| {
            Ok(json!({"seq":r.get::<_,i64>(0)?,
        "unread":r.get::<_,bool>(1)?,"excerpt":r.get::<_,String>(2)?,"date":r.get::<_,String>(3)?}))
        },
    )?
    .collect::<rusqlite::Result<_>>()?)
}

pub fn detail(db: &Connection, open: Option<(i64, i64)>) -> Result<Option<Value>> {
    let Some((room, seq)) = open else {
        return Ok(None);
    };
    Ok(db.query_row("SELECT r.title,t.reply,x.read_at IS NULL FROM readable_results x JOIN rooms r ON r.id=x.room
         JOIN turns t ON t.seq=x.seq WHERE x.room=? AND x.seq=?", [room,seq],
         |r|Ok(json!({"room":room,"seq":seq,"title":r.get::<_,String>(0)?,"text":r.get::<_,String>(1)?,"unread":r.get::<_,bool>(2)?}))).optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_follow_valid_turns_and_each_page_has_constant_history_cost() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let tx = store.db.transaction()?;
        let room = discovery::deliver(&tx, 0, "demo", "跟进", "消息")?.unwrap();
        let steps = || -> Result<i32> {
            let mut q = tx.prepare(TOTALS_SQL)?;
            assert_eq!(q.query([])?.next()?.unwrap().get::<_, i64>(0)?, room);
            Ok(q.get_status(rusqlite::StatementStatus::VmStep))
        };
        let check = |expected: Option<(i64, i64, i64)>| -> Result<()> {
            let actual = totals(&tx)?
                .remove(&room)
                .map(|v| (v.count, v.unread, v.latest));
            assert_eq!(actual, expected);
            Ok(())
        };
        assert!(publish(&tx, room, "one", "初版")?);
        let first = steps()?;
        for i in 2..=1001 {
            assert!(publish(&tx, room, &format!("run/{i}"), "完毕")?);
        }
        assert!(steps()? <= first + 5);
        let last = totals(&tx)?[&room].latest;
        check(Some((1001, 1001, last)))?;
        for _ in 0..2 {
            tx.execute(
                "UPDATE discovery_results SET read_at=unixepoch() WHERE seq=?",
                [last],
            )?;
        }
        check(Some((1001, 1000, last)))?;
        tx.execute("UPDATE rooms SET folder='archive' WHERE id=?", [room])?;
        check(None)?;
        tx.execute("UPDATE rooms SET folder='inbox' WHERE id=?", [room])?;
        check(Some((1001, 1000, last)))?;
        tx.execute("UPDATE turns SET room=0 WHERE seq=?", [last])?;
        check(Some((1000, 1000, last - 1)))?;
        tx.execute("UPDATE turns SET room=? WHERE seq=?", [room, last])?;
        check(Some((1001, 1000, last)))?;
        tx.execute("DELETE FROM turns WHERE seq=?", [last])?;
        check(Some((1000, 1000, last - 1)))?;
        tx.execute("DELETE FROM turns WHERE room=?", [room])?;
        check(None)
    }

    fn events(n: i64, act: impl FnOnce(i64, i64, &mut Vec<Value>)) -> Result<Vec<Value>> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let room = discovery::deliver(&store.db, 0, "demo", "练习", "原始提醒")?.unwrap();
        store.active = room;
        let ordinary = store.begin(&store.thread()?.unwrap(), "我的新问题")?;
        store.finish(ordinary, "普通回复", "complete")?;
        let tx = store.db.transaction()?;
        for i in 1..=n {
            assert!(publish(
                &tx,
                room,
                &format!("step/{i}"),
                &format!("分页摘要标记 {i}")
            )?);
        }
        tx.commit()?;
        let (send, recv) = mpsc::channel();
        let (out, lines) = mpsc::sync_channel(128);
        send.send(Event::Join(1, out))?;
        let mut req = vec![json!({"op":"attach","device":"desk","id":room,"foreground":true})];
        act(room, ordinary, &mut req);
        for v in req {
            send.send(Event::Ui(1, v))?;
        }
        drop(send);
        Session::new(store, recv).serve(dir.path())?;
        Ok(lines
            .try_iter()
            .map(|s| serde_json::from_str(&s).unwrap())
            .collect())
    }

    #[test]
    fn opened_finding_keeps_the_sidebar_dot_until_its_last_result_is_read() -> Result<()> {
        for read in 0..=2 {
            let snapshots = events(2, |room, seq, requests| {
                requests.push(json!({"op":"activate","id":room,"sequence":seq}));
                requests.push(json!({"op":"observed","id":room,"sequence":seq}));
                requests.push(json!({"op":"open","id":room}));
                for n in 1..=read {
                    requests.push(json!({"op":"read_result","id":room,"text":(seq+n).to_string()}));
                    requests.push(json!({"op":"observed","id":room,"sequence":seq+n}));
                    requests
                        .push(json!({"op":"close_result","id":room,"text":(seq+n).to_string()}));
                }
            })?;
            let last = snapshots.iter().rfind(|e| e["event"] == "index").unwrap();
            let row = &last["rooms"][0];
            assert_eq!(row["opened"], true);
            assert_eq!(row["result_unread"], 2 - read);
            if read < 2 {
                assert_eq!(last["news"]["id"], row["id"]);
            } else {
                assert!(last["news"].is_null());
            }
        }
        Ok(())
    }

    #[test]
    fn index_is_bounded_and_expansion_only_reads_the_requested_page() -> Result<()> {
        let run = |n| {
            events(n, |room, seq, v| {
                v.push(json!({"op":"result_page","id":room,"text":"0"}));
                v.push(json!({"op":"result_page","id":room,"text":(seq+n-7).to_string()}));
                v.push(json!({"op":"result_page","id":0,"text":"0"}));
            })
        };
        let small = run(12)?;
        let large = run(1012)?;
        let indexes = |events: Vec<Value>| {
            events
                .into_iter()
                .filter(|e| e["event"] == "index")
                .collect::<Vec<_>>()
        };
        let small = indexes(small);
        let large = indexes(large);
        assert!(!large[0].to_string().contains("分页摘要标记"));
        assert!(large[0].to_string().len() < small[0].to_string().len() + 80);
        let row = |i: usize| &large[i]["rooms"][0];
        assert_eq!(row(0)["result_count"], 1012);
        assert_eq!(row(0)["result_unread"], 1012);
        assert_eq!(row(1)["results"].as_array().unwrap().len(), 8);
        assert_eq!(row(1)["results"][7]["seq"], row(1)["result_next"]);
        assert_eq!(row(1)["results"][0]["excerpt"], "分页摘要标记 1012");
        assert_eq!(row(2)["results"][0]["excerpt"], "分页摘要标记 1004");
        assert!(row(3)["results"].is_null());
        Ok(())
    }

    #[test]
    fn an_answer_alert_lands_on_its_reply_even_with_many_later_results() -> Result<()> {
        let v = events(75, |room, seq, v| {
            v.push(json!({"op":"activate","id":room,"sequence":seq}));
            v.push(json!({"op":"observed","id":room,"sequence":seq}));
        })?;
        let target = v.iter().find(|e| e["activation"].is_object()).unwrap();
        assert_eq!(
            target["turns"].as_array().unwrap().last().unwrap()["seq"],
            2
        );
        assert_eq!(target["newer"], true);
        let last = v.iter().rfind(|e| e["event"] == "index").unwrap();
        assert_eq!(last["rooms"][0]["answer_unread"], false);
        assert_eq!(last["rooms"][0]["result_unread"], 75);
        Ok(())
    }

    #[test]
    fn stale_close_cannot_clear_a_new_detail_or_consume_the_underlying_reply() -> Result<()> {
        let v = events(2, |room, seq, v| {
            for i in [1, 2] {
                v.push(json!({"op":"read_result","id":room,"text":(seq+i).to_string()}));
            }
            v.push(json!({"op":"close_result","id":room,"text":(seq+1).to_string()}));
            v.push(json!({"op":"observed","id":room,"sequence":seq+2}));
            v.push(json!({"op":"observed","id":room,"sequence":seq}));
            v.push(json!({"op":"open","id":room}));
        })?;
        let history = v.iter().find(|x| x["event"] == "history").unwrap();
        assert_eq!(history["answer_seq"], 2);
        assert_eq!(history["turns"][3]["seq"], 4);
        let last = v.iter().rfind(|x| x["event"] == "index").unwrap();
        assert_eq!(last["open_result"]["seq"], 4, "{last}");
        assert_eq!(last["open_result"]["unread"], false);
        assert_eq!(last["rooms"][0]["answer_unread"], true);
        assert_eq!(last["rooms"][0]["result_unread"], 1);
        Ok(())
    }
}
