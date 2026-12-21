//! Acknowledging delivery is distinct from reading the result. Only one
//! connected client is offered a given result at any instant. No body or
//! conversation title goes to the system notification service.
use super::*;
use rusqlite::Connection;

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("
    CREATE TABLE attention(
        room INTEGER NOT NULL, seq INTEGER PRIMARY KEY, kind TEXT NOT NULL,
        due INTEGER NOT NULL DEFAULT (unixepoch()+2), destination TEXT, delivered INTEGER);
    CREATE UNIQUE INDEX latest_answer ON attention(room) WHERE kind!='result';
    CREATE INDEX room_alerts ON attention(room,seq);
    CREATE INDEX waiting_attention ON attention(due) WHERE delivered IS NULL;
    -- An inspection can append a newer turn while this reply is streaming.
    -- Keep that newer alert and any delivery already in flight.
    CREATE TRIGGER attention_done AFTER UPDATE OF state ON turns
      WHEN OLD.state='running' AND NEW.state IN ('complete','failed')
        AND NEW.seq=(SELECT last_seq FROM rooms WHERE id=NEW.room) BEGIN
        INSERT OR REPLACE INTO attention(room,seq,kind) VALUES(NEW.room,NEW.seq,NEW.state);
      END;
    CREATE TRIGGER attention_discovered AFTER INSERT ON discoveries BEGIN
        INSERT OR REPLACE INTO attention(room,seq,kind) VALUES(NEW.room,NEW.initial,'discovery');
      END;
    CREATE TRIGGER attention_forward AFTER UPDATE OF last_seq ON rooms BEGIN
        DELETE FROM attention WHERE room=NEW.id AND seq<NEW.last_seq AND kind!='result';
      END;
    CREATE TRIGGER attention_archive AFTER UPDATE OF folder ON rooms WHEN NEW.folder!='inbox' BEGIN
        DELETE FROM attention WHERE room=NEW.id;
      END;
    CREATE TRIGGER attention_purge AFTER DELETE ON rooms BEGIN
        DELETE FROM attention WHERE room=OLD.id;
      END;
    CREATE TRIGGER attention_withdraw AFTER UPDATE OF opened ON news_state WHEN NEW.opened IS NOT NULL BEGIN
        DELETE FROM attention WHERE room=NEW.room AND kind='discovery';
      END;
    CREATE TRIGGER retire_result_alert AFTER UPDATE OF retired ON source_news WHEN NEW.retired=1 BEGIN
        DELETE FROM attention WHERE room=NEW.room AND kind IN ('discovery','result');
      END;")?;

    Ok(())
}

#[derive(Default)]
pub struct Presence {
    // None while the app isn't in front. Mobile hosts can show a notification
    // in that case with the owner's explicit OS permission.
    pub foreground: Option<Instant>,
    pub background: bool,
    pub mobile: bool,
    pub last: Option<Instant>,
}
pub(super) fn device_kind(attach: &Value) -> &'static str {
    match attach["client"].as_str() {
        Some("android") => "android",
        Some("harmonyos") => "harmonyos",
        _ => "desktop",
    }
}

impl Presence {
    pub fn update(&mut self, v: &Value) {
        self.foreground = (v["foreground"] == true).then(Instant::now);
        self.background = v["background"] == true;
        self.last = Some(Instant::now());
    }
    fn rank(&self) -> (Option<Instant>, bool, Option<Instant>) {
        (self.foreground, self.mobile, self.last)
    }
}

impl Session {
    pub(super) fn activate_alert(&mut self, route: &Value, resume: Option<&Value>) -> Result<()> {
        let (room, seq, activation) = if let Some(ticket) = route["ticket"].as_str() {
            let (room, seq) = self.pushed_route(ticket)?.unwrap_or_default();
            (room, seq, json!({"ticket":ticket}))
        } else {
            let room = route["id"].as_i64().unwrap_or_default();
            let seq = route["sequence"].as_i64().unwrap_or_default();
            (room, seq, json!({"id":room, "sequence":seq}))
        };
        let kind: Option<String> = self.db.db.query_row(
            "SELECT a.kind FROM rooms r JOIN attention a ON a.room=r.id
             WHERE r.id=? AND r.folder='inbox' AND a.seq=?
             AND ((a.kind='result' AND a.destination=? AND EXISTS(SELECT 1 FROM readable_results x WHERE x.seq=a.seq))
               OR (a.kind!='result' AND a.seq=r.last_seq))
             AND NOT EXISTS(SELECT 1 FROM source_news n WHERE n.room=r.id AND n.retired=1 AND a.kind='discovery')",
            params![room,seq,self.db.device], |r|r.get(0)).optional()?;
        let valid = kind.is_some();
        if kind.as_deref() == Some("result") {
            self.views.get_mut(&self.current).unwrap().result = Some((room, seq));
        } else if valid {
            self.db.navigate(room)?;
            let view = self.views.get_mut(&self.current).unwrap();
            view.result = None;
            // A result does not advance last_seq. Keep the promised answer at
            // the bottom of this window even after dozens of later results.
            let trailing: bool = self.db.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE room=? AND seq>?)",
                [room, seq],
                |r| r.get(0),
            )?;
            view.through = Some(if trailing { seq } else { 0 });
            view.depth = 30;
            view.jump = Some((0, 3));
            self.save();
        }
        // An attempt is acknowledged only by its corresponding history. Other
        // events (including an unrelated refresh) must not consume this tap.
        self.history_for(true, Some(activation), if valid { None } else { resume })?;
        if !valid {
            self.notify(json!({"event":"notice","text":"消息已读或已移除。"}))?;
        }
        Ok(())
    }

    pub(super) fn observed(&mut self, room: i64, seq: i64) -> Result<()> {
        let view = self.views.get_mut(&self.current).unwrap();
        if let Some((source, result)) = view.result {
            if (source, result) == (room, seq) && view.presence.foreground.is_some() {
                let n = self.db.db.execute(
                    "UPDATE discovery_results SET read_at=unixepoch()
                    WHERE room=?1 AND seq=?2 AND read_at IS NULL
                      AND EXISTS(SELECT 1 FROM readable_results WHERE room=?1 AND seq=?2)",
                    [room, seq],
                )?;
                if n > 0 {
                    self.updated.push(0);
                    return Ok(());
                }
            }
            // A different device can remove the detail before this receipt arrives.
            // A still-readable detail, even one read elsewhere, covers the room.
            if self.db.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM readable_results WHERE room=? AND seq=?)",
                [source, result],
                |r| r.get::<_, bool>(0),
            )? {
                return Ok(());
            }
            view.result = None;
        }
        if room <= 0
            || seq <= 0
            || room != view.active
            || (view.through != Some(0) && view.through != Some(seq))
            || view.presence.foreground.is_none()
        {
            return Ok(());
        }
        // Reject stale acks from a previous render, including a room whose next
        // reply is already streaming. Never mark an unseen new turn as read.
        let tx = self.db.db.transaction()?;
        let n = tx.execute(
            "INSERT INTO seen(device,room,seq)
            SELECT ?1,r.id,t.seq FROM rooms r JOIN turns t ON t.seq=r.last_seq AND t.room=r.id
            WHERE r.id=?2 AND t.seq=?3 AND t.state!='running' AND r.folder='inbox'
            ON CONFLICT(device,room) DO UPDATE SET seq=excluded.seq WHERE excluded.seq>seen.seq",
            params![view.device, room, seq],
        )?;
        if n > 0 {
            tx.execute(
                "UPDATE news_state SET opened=unixepoch() WHERE room=? AND opened IS NULL",
                [room],
            )?;
            tx.execute(
                "DELETE FROM attention WHERE room=? AND seq<=? AND kind!='result'",
                params![room, seq],
            )?;
            self.updated.push(0);
        }
        tx.commit()?;
        if n > 0 {
            diagnostics::record("result_seen", None, Some(seq), None, None);
        }
        Ok(())
    }
    pub(super) fn delivery_ack(&self, device: &str, seq: i64) -> Result<()> {
        self.db.db.execute("UPDATE attention SET delivered=unixepoch() WHERE seq=? AND destination=? AND delivered IS NULL",
            params![seq,device])?;
        Ok(())
    }
    fn chosen_view(&self) -> Option<usize> {
        self.views
            .iter()
            .filter(|(_, v)| {
                v.paired
                    && v.out.is_some()
                    && (v.presence.foreground.is_some()
                        || (v.presence.mobile && v.presence.background))
            })
            .max_by_key(|(_, v)| v.presence.rank())
            .map(|(id, _)| *id)
    }
    // A taskbar hint is passive. An idle PC must not take the exclusive
    // delivery that can still wake the owner's phone.
    pub(super) fn passive(&self) -> Result<Option<Value>> {
        if self.chosen_view().is_some() {
            return Ok(None);
        }
        Ok(self
            .db
            .db
            .query_row(
                "SELECT a.seq,a.room,a.kind FROM attention a
            WHERE delivered IS NULL
            AND NOT EXISTS(SELECT 1 FROM push_dispatch p WHERE p.seq=a.seq AND p.status IN ('accepted','sending'))
            ORDER BY a.seq DESC LIMIT 1",
                [],
                |r| {
                    Ok(json!({"passive":true,"sequence":r.get::<_,i64>(0)?,
                "target":r.get::<_,i64>(1)?,"kind":r.get::<_,String>(2)?}))
                },
            )
            .optional()?)
    }
    pub(super) fn next_alert(&self, device: &str) -> Result<Option<Value>> {
        let tx = self.db.db.unchecked_transaction()?;
        let row=tx.query_row(
            "SELECT a.seq,a.room,a.kind FROM attention a JOIN rooms r ON a.room=r.id
             WHERE a.delivered IS NULL AND a.due<=unixepoch() AND r.folder='inbox'
               AND NOT EXISTS(SELECT 1 FROM push_dispatch p WHERE p.seq=a.seq AND
                    (p.status='accepted' OR (p.status='sending' AND p.updated>unixepoch()-30)))
               AND ((a.kind='result' AND a.seq IN (SELECT seq FROM readable_results))
                 OR (a.kind!='result' AND a.seq=r.last_seq AND NOT EXISTS(SELECT 1 FROM seen s WHERE s.room=a.room AND s.seq>=a.seq)))
               AND NOT EXISTS(SELECT 1 FROM source_news s WHERE s.room=a.room AND s.retired=1 AND a.kind='discovery')
             ORDER BY a.due,a.seq LIMIT 1",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?))).optional()?;
        let Some((seq, target, kind)) = row else {
            return Ok(None);
        };
        // Reserve the delivery and its cross-channel id in the same transaction.
        let message_id = self.local_message_id(&tx, device, seq)?;
        let mut event = json!({"event":"attention","target":target,"sequence":seq,"kind":kind});
        let lease_seconds = if let Some(id) = message_id {
            event["message_id"] = Value::String(id);
            // Give a background ability a few scheduler ticks to publish. A
            // frozen process can look connected much longer than that.
            3
        } else {
            30
        };
        let n = tx.execute(
            "UPDATE attention SET destination=?1,due=unixepoch()+?3
            WHERE seq=?2 AND delivered IS NULL AND due<=unixepoch()",
            params![device, seq, lease_seconds],
        )?;
        if n == 0 {
            return Ok(None);
        }
        tx.commit()?;
        Ok(Some(event))
    }
    pub(super) fn distribute(&mut self) -> Result<()> {
        let chosen = self.chosen_view();
        // A connected client gets the first opportunity. The system route
        // handles absent clients and expired offers, even for a frozen socket.
        if self.push_if_idle(chosen).unwrap_or_else(|_| {
            diagnostics::record("push_dispatch_failed", None, None, None, None);
            false
        }) {
            return Ok(());
        }
        if let Some(client) = chosen
            && let Some(v) = self.next_alert(&self.views[&client].device)?
        {
            self.emit(client, v);
        }
        Ok(())
    }
    // The platform scheduler only receives routing IDs. It is not a UI
    // session and must never reset the active conversation or pull its text.
    pub(super) fn poll_alert(
        &self,
        device: &str,
        received: i64,
        notice: Option<(i64, i64)>,
    ) -> Result<Value> {
        let outstanding = self
            .db
            .db
            .query_row(
                "SELECT seq FROM attention WHERE destination=? ORDER BY seq DESC LIMIT 1",
                [device],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        if received > 0 {
            self.delivery_ack(device, received)?;
        }
        if received == 0
            && !self
                .views
                .values()
                .any(|v| v.paired && v.presence.foreground.is_some() && v.out.is_some())
            && let Some(message) = self.next_alert(device)?
        {
            return Ok(message);
        }
        let state = discovery::results::state(&self.db.db, notice)?;
        Ok(json!({"event":"quiet","pending":outstanding,"result_notice":state}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn earlier_room_alert_survives_restart_and_two_new_results() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let room = crate::discovery::deliver(&store.db, 0, "abc", "早先记录", "新思路")?.unwrap();

        drop(store);
        let s = Store::open(dir.path())?;
        for key in ["1", "2"] {
            assert!(crate::discovery::results::publish(
                &s.db, room, key, "后续"
            )?);
        }
        // A database with existing calculation cleanup must install both triggers.
        assert!(crate::discovery::results::publish(
            &s.db,
            room,
            "retracted",
            "撤回"
        )?);
        s.db.execute("DELETE FROM turns WHERE seq=(SELECT seq FROM discovery_results WHERE origin='retracted')", [])?;
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM discovery_results", [], |r| r
                .get::<_, i64>(0))?,
            2
        );
        drop(s);
        let s = Store::open(dir.path())?;
        assert_eq!(
            s.db.query_row("SELECT count(*) FROM attention WHERE room=?", [room], |r| r
                .get::<_, i64>(0))?,
            3
        );
        Ok(())
    }
    #[test]
    fn lease_fails_over_once_read_cancels_and_archive_cancels() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path())?;
        let (_, rx) = mpsc::channel();
        let mut s = Session::new(store, rx);
        let seq = s.db.begin("m", "取回实验结果")?;
        s.db.finish(seq, "实验结束", "complete")?;
        let room = s.db.active;
        s.db.db.execute("UPDATE attention SET due=0", [])?;
        let offered = s.next_alert("A")?.unwrap();
        assert_eq!(offered["target"], room);
        assert!(s.next_alert("B")?.is_none());
        s.db.db.execute("UPDATE attention SET due=0", [])?;
        assert_eq!(s.next_alert("B")?.unwrap()["sequence"], seq);
        s.delivery_ack("A", seq)?;
        assert_eq!(
            s.db.db.query_row(
                "SELECT count(*) FROM attention WHERE delivered IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        s.delivery_ack("B", seq)?;
        s.db.db.execute("UPDATE attention SET due=0", [])?;
        assert!(s.next_alert("A")?.is_none());
        assert_eq!(
            s.db.db
                .query_row("SELECT count(*) FROM seen", [], |r| r.get::<_, i64>(0))?,
            0
        );
        s.db.db.execute("UPDATE rooms SET folder='archive'", [])?;
        assert_eq!(
            s.db.db
                .query_row("SELECT count(*) FROM attention", [], |r| r.get::<_, i64>(0))?,
            0
        );
        Ok(())
    }
    #[test]
    fn only_a_permitted_phone_can_take_background_delivery() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(Store::open(dir.path())?, rx);
        let mut readers = vec![];
        for (id, os) in [(1, "android"), (2, "harmonyos"), (3, "desktop")] {
            let (out, lines) = mpsc::sync_channel(64);
            readers.push(lines);
            tx.send(Event::Join(id, out))?;
            tx.send(Event::Ui(
                id,
                json!({
                    "op":"attach","device":format!("{id:032x}"),"platform":os,"client":os,
                    "paired":true, "foreground":false, "background":id==3
                }),
            ))?;
        }
        drop(tx);
        s.serve(dir.path())?;
        assert_eq!(s.chosen_view(), None);
        for id in [2, 1] {
            let permission = |s: &mut Session, allowed: bool| {
                s.views
                    .get_mut(&id)
                    .unwrap()
                    .presence
                    .update(&json!({"foreground":false, "background":allowed}));
            };
            permission(&mut s, true);
            assert_eq!(s.chosen_view(), Some(id));
            permission(&mut s, false);
            assert_eq!(s.chosen_view(), None);
        }
        let kind: String = s.db.db.query_row(
            "SELECT kind FROM devices WHERE id=?1",
            [format!("{:032x}", 2)],
            |row| row.get(0),
        )?;
        assert_eq!(kind, "harmonyos");
        Ok(())
    }
    #[test]
    fn tapped_notification_is_the_first_snapshot_and_invalid_taps_keep_prior_room() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let seq = store.begin("m", "把入场时间提前")?;
        let room = store.active;
        store.finish(seq, "一点五十分出发", "complete")?;
        store.project_select(0, "")?;
        let other = store.begin("another", "上次的草稿")?;
        let prior = store.active;
        store.finish(other, "保留", "complete")?;
        assert_ne!(room, prior);
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(store, rx);
        let mut results = Vec::new();
        for (id, desired) in [(1, seq), (2, other)] {
            let (out, lines) = mpsc::sync_channel(40);
            tx.send(Event::Join(id, out))?;
            tx.send(Event::Ui(
                id,
                json!({"op":"attach","device":format!("{id:032x}"),"paired":true,
                "client":"harmonyos","id":prior, "activation":{"id":room,"sequence":desired},
                "resume":{"id":prior,"bookmark":58,"anchor":format!("{other}/0"),"ratio":0.4}}),
            ))?;
            results.push(lines);
        }
        drop(tx);
        s.serve(dir.path())?;
        for (idx, lines) in results.into_iter().enumerate() {
            let all: Vec<Value> = lines
                .try_iter()
                .map(|v| serde_json::from_str(&v).unwrap())
                .collect();
            let views = all
                .iter()
                .filter(|v| v["event"] == "history")
                .collect::<Vec<_>>();
            assert_eq!(views.len(), 1);
            let snapshot = views[0];
            assert_eq!(snapshot["active"], if idx == 0 { room } else { prior });
            assert_eq!(snapshot["activation"]["id"], room);
            assert_eq!(snapshot["jump"] == json!([0, 3]), idx == 0);
            assert_eq!(
                snapshot["bookmark"].as_f64(),
                Some(if idx == 0 { -1. } else { 58. })
            );
            assert_eq!(all.iter().any(|v| v["event"] == "notice"), idx != 0);
        }
        assert_eq!(
            s.db.db
                .query_row("SELECT count(*) FROM seen", [], |r| r.get::<_, i64>(0))?,
            0
        );
        Ok(())
    }

    #[test]
    fn a_result_can_be_read_and_closed_without_navigating_away_from_the_reply() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let reply = store.begin("first", "A")?;
        let room = store.active;
        store.finish(reply, "答复", "complete")?;
        let finding = discovery::deliver(&store.db, 0, "topic", "B", "发现")?.unwrap();
        assert!(discovery::results::publish(
            &store.db, finding, "step", "跟进"
        )?);
        let result = discovery::results::list(&store.db, finding)?[0]["seq"]
            .as_i64()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let mut session = Session::new(store, rx);
        let device = "a".repeat(32);
        let card = Some((finding, result));
        assert_eq!(
            session.poll_alert(&device, result, card)?["result_notice"]["unread"],
            true
        );
        let (out, lines) = mpsc::sync_channel(64);
        tx.send(Event::Join(1, out))?;
        for v in [
            json!({"op":"attach","device":device,"id":room,"paired":true,"foreground":true,
                "result_notice":{"room":finding,"seq":result}}),
            json!({"op":"read_result","id":finding,"text":result.to_string()}),
            json!({"op":"observed","id":finding,"sequence":result}),
            json!({"op":"close_result","id":finding,"text":result.to_string()}),
            json!({"op":"observed","id":room,"sequence":reply}),
        ] {
            tx.send(Event::Ui(1, v))?;
        }
        drop(tx);
        session.serve(dir.path())?;
        let messages = lines
            .try_iter()
            .map(|s| serde_json::from_str::<Value>(&s).unwrap())
            .collect::<Vec<_>>();
        assert!(
            messages
                .iter()
                .any(|v| v["result_notice"]["unread"] == true)
        );
        assert!(
            messages
                .iter()
                .any(|v| v["event"] == "result_detail" && v["detail"]["text"] == "跟进")
        );
        assert!(session.views[&1].result.is_none());
        assert!(session.db.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM seen WHERE room=? AND seq=?)",
            [room, reply],
            |r| r.get::<_, bool>(0)
        )?);
        assert_eq!(
            session.poll_alert(&device, result, card)?["result_notice"]["unread"],
            false
        );
        Ok(())
    }

    #[test]
    fn stale_result_cannot_block_a_visible_reply_after_another_device_archives_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let reply = store.begin("m", "后续安排")?;
        let room = store.active;
        store.finish(reply, "改到周一", "complete")?;
        let finding = discovery::deliver(&store.db, 0, "topic", "背景", "原发现")?.unwrap();
        assert!(discovery::results::publish(
            &store.db, finding, "step", "进展"
        )?);
        let result = discovery::results::list(&store.db, finding)?[0]["seq"]
            .as_i64()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(store, rx);
        let mut readers = Vec::new();
        for id in [1, 2] {
            let (out, lines) = mpsc::sync_channel(64);
            readers.push(lines);
            tx.send(Event::Join(id, out))?;
            tx.send(Event::Ui(
                id,
                json!({"op":"attach","device":format!("{id:032x}"),"id":room,
                    "paired":true,"foreground":true}),
            ))?;
        }
        tx.send(Event::Ui(
            1,
            json!({"op":"read_result","id":finding,"text":result.to_string()}),
        ))?;
        drop(tx);
        s.serve(dir.path())?;
        s.select(1);
        let seen = |s: &Session| {
            s.db.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM seen WHERE room=? AND seq=?)",
                [room, reply],
                |r| r.get::<_, bool>(0),
            )
        };
        // An earlier room receipt cannot read through a still-open detail.
        s.observed(room, reply)?;
        assert!(!seen(&s)?);
        assert_eq!(s.views[&1].result, Some((finding, result)));
        s.select(2);
        s.db.manage("move", finding, "archive")?;
        s.select(1);
        assert!(discovery::results::detail(&s.db.db, s.views[&1].result)?.is_none());
        s.observed(room, reply)?;
        assert!(seen(&s)?);
        assert_eq!(s.views[&1].result, None);
        s.observed(finding, result)?;
        s.select(2);
        s.db.manage("move", finding, "inbox")?;
        assert_eq!(
            discovery::results::list(&s.db.db, finding)?[0]["unread"],
            true
        );
        Ok(())
    }

    #[test]
    fn loading_an_offscreen_result_cannot_read_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(dir.path())?;
        let seq = store.begin("m", "后续安排")?;
        let room = store.active;
        store.finish(seq, "改到周一", "complete")?;
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(store, rx);
        let (out, _lines) = mpsc::sync_channel(40);
        tx.send(Event::Join(1, out))?;
        tx.send(Event::Ui(
            1,
            json!({"op":"attach","device":"a".repeat(32),"id":room,"paired":true}),
        ))?;
        drop(tx);
        s.serve(dir.path())?;
        s.select(1);
        s.observed(room, seq)?;
        let unread = |s: &Session| {
            s.db.db
                .query_row("SELECT count(*) FROM attention", [], |r| r.get::<_, i64>(0))
        };
        assert_eq!(unread(&s)?, 1);
        s.views
            .get_mut(&1)
            .unwrap()
            .presence
            .update(&json!({"foreground":true}));
        s.observed(room, seq + 1)?;
        assert_eq!(unread(&s)?, 1);
        s.observed(room, seq)?;
        assert_eq!(unread(&s)?, 0);
        Ok(())
    }
}
