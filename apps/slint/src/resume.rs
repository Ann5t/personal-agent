//! A cached page may be shown before authentication. It is not a new scroll.
//! An open reader keeps their place on reconnect. A fresh launch follows the
//! shared bookmark except for offline edits and an explicit jump past an
//! unread answer. In the latter case the server still checks the answer ID.
use serde_json::{Value, json};

// A live connection can keep receiving history while the window is hidden.
// Notice a completion once, without moving someone who is already reading.
#[derive(Default)]
pub struct Arrivals(Option<(i64, i64)>);

fn unread(history: &Value) -> Option<(i64, i64)> {
    if history["answer_unread"] != true {
        return None;
    }
    Some((history["active"].as_i64()?, history["answer_seq"].as_i64()?))
}

impl Arrivals {
    pub fn hidden_reply(&mut self, history: &Value, front: bool, following: bool) -> bool {
        let reply = unread(history);
        let arrived = reply.is_some() && self.0 != reply;
        self.0 = reply;
        arrived && !front && following
    }
}

// A notification and the explicit "latest" command can both carry jump 3.
// Only a validated notification points to an answer. Ordinary history refreshes
// must leave a reader where they are, including while text is streaming.
pub fn open_answer(history: &Value, entering: bool) -> Option<i64> {
    let tap = history["jump"][1] == 3 && history["activation"].is_object();
    // A cold launch may show an older cached history before the first live
    // snapshot arrives. The latter has reattach=true but no room switch.
    let fresh = (entering || history["reattach"] == true)
        && history["jump"].is_null()
        && history["local_tail"] != true
        && history["answer_unread"] == true
        && history["bookmark"].as_f64().is_some_and(|n| n < 0.);
    if !(tap || fresh) || history["result_detail"].is_object() {
        return None;
    }
    history["answer_seq"].as_i64().filter(|seq| *seq > 0)
}

#[test]
fn a_reply_finishing_out_of_view_only_moves_a_tail_reader_once() {
    let mut arrivals = Arrivals::default();
    let mut h = json!({"active":4,"answer_seq":19,"answer_unread":false,"bookmark":-1});
    assert!(!arrivals.hidden_reply(&h, false, true));
    h["answer_unread"] = json!(true);
    let arrived = arrivals.hidden_reply(&h, false, true);
    assert_eq!(open_answer(&h, arrived), Some(19));
    assert!(!arrivals.hidden_reply(&h, false, true));
    h["answer_seq"] = json!(20);
    assert!(!arrivals.hidden_reply(&h, true, true));
    assert!(!arrivals.hidden_reply(&h, false, true));
    h["answer_seq"] = json!(21);
    assert!(!arrivals.hidden_reply(&h, false, false));
    h["jump"] = json!([21,2]);
    h["answer_seq"] = json!(22);
    assert_eq!(open_answer(&h, arrivals.hidden_reply(&h, false, true)), None);
}

#[test]
fn unread_opens_at_the_answer_without_displacing_an_existing_reader() {
    let mut h = json!({"answer_seq":17,"answer_unread":true,"bookmark":-1});
    assert_eq!(open_answer(&h, true), Some(17));
    assert_eq!(open_answer(&h, false), None);
    h["reattach"] = json!(true);
    assert_eq!(open_answer(&h, false), Some(17));
    h["answer_unread"] = json!(false);
    assert_eq!(open_answer(&h, true), None);
    h["answer_unread"] = json!(true);
    h["bookmark"] = json!(180);
    assert_eq!(open_answer(&h, true), None);
    h["jump"] = json!([0,3]);
    assert_eq!(open_answer(&h, true), None);
    h["activation"] = json!({"id":4,"sequence":17});
    assert_eq!(open_answer(&h, false), Some(17));
    h["jump"] = json!([12,2]);
    assert_eq!(open_answer(&h, true), None);
}

#[derive(Default)]
pub struct Reader {
    position: Value,
    live: bool,
    answer: Option<(i64, i64)>,
}

fn at(history: &Value) -> Value {
    json!({"id":history["active"], "bookmark":history["bookmark"],
        "anchor":history["anchor"], "ratio":history["ratio"]})
}

fn latest(room: &Value) -> Value {
    json!({"id":room,"bookmark":-1,"anchor":"","ratio":0})
}

impl Reader {
    pub fn load(&mut self, history: &mut Value, saved: Option<Value>) {
        self.position = saved
            .filter(|p| p["id"] == history["active"])
            .unwrap_or_else(|| at(history));
        for field in ["bookmark", "anchor", "ratio"] {
            history[field] = self.position[field].clone();
        }
        self.prepare(history);
    }

    fn follows_answer(&self) -> bool {
        self.answer.is_some_and(|(room, seq)| {
            self.position["id"] == room
                && self.position["tail_answer"] == seq
                && self.position["bookmark"].as_f64() == Some(-1.)
        })
    }

    // Never apply "latest" to an older page ending at the unread answer.
    // That would scroll straight to its end and send a false read receipt.
    pub fn prepare(&mut self, history: &mut Value) {
        self.answer = unread(history);
        history["local_tail"] = json!(history["newer"] != true && self.follows_answer());
    }

    pub fn hint(&self, room: &Value) -> Option<Value> {
        (room.as_i64()? > 0
            && self.position["id"] == *room
            && (self.live || self.position["base"].is_object() || self.follows_answer()))
        .then(|| self.position.clone())
    }

    pub fn moved(&mut self, mut next: Value, sent: bool) -> &Value {
        if let Some((room, seq)) = self.answer
            && next["id"] == room
            && next["bookmark"].as_f64().is_some_and(|y| y < 0.)
        {
            next["tail_answer"] = json!(seq);
        }
        if !sent && self.position["id"] == next["id"] {
            // Keep the *first* pre-disconnect position across successive scrolls.
            next["base"] = self.position.get("base").unwrap_or(&self.position).clone();
        }
        self.position = next;
        &self.position
    }

    // The server also follows the tail on send, queue and steer. It may
    // already be showing the last page, in which case no jump is emitted.
    pub fn accepted(&mut self, room: &Value) -> Option<&Value> {
        if self.position["id"] != *room || room.as_i64()? <= 0 {
            return None;
        }
        self.position = latest(room);
        Some(&self.position)
    }

    // A scroll made during the handshake can require a completely different
    // page. Never replace it with a late initial snapshot.
    pub fn changed_during_attach(&self, sent: &Option<Value>, history: &Value) -> bool {
        history["reattach"] == true
            && history["jump"].is_null()
            && history["activation"].is_null()
            && self.position["base"].is_object()
            && self.position["id"] == history["active"]
            && sent.as_ref() != Some(&self.position)
    }

    pub fn received(&mut self, history: &Value) -> Option<&Value> {
        self.live = true;
        if history["reattach"] != true
            && self.position["id"] == history["active"]
            && history["jump"].is_null()
        {
            return None;
        }
        self.position = if history["jump"][1] == 3 {
            latest(&history["active"])
        } else {
            at(history)
        };
        // "Latest" may require fetching a different page. No scroll callback
        // is guaranteed in that case. Notification jumps still open the reply.
        let latest_page = history["jump"][1] == 3
            && history["activation"].is_null()
            && unread(history).is_some();
        if latest_page || (history["local_tail"] == true && history["jump"].is_null()) {
            self.position["tail_answer"] = history["answer_seq"].clone();
        }
        Some(&self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Value {
        json!({"active":7,"bookmark":22,"anchor":"4/0","ratio":0.3,"reattach":true})
    }

    #[test]
    fn first_open_follows_the_server_but_live_reconnect_keeps_the_page() {
        let mut reader = Reader::default();
        let mut h = page();
        let old = json!({"id":7,"bookmark":113,"anchor":"3/0","ratio":0.1});
        reader.load(&mut h, Some(old));
        assert_eq!(h["anchor"], "3/0");
        assert_eq!(reader.hint(&json!(7)), None);
        reader.received(&page());
        assert_eq!(reader.hint(&json!(7)), Some(at(&page())));
        assert!(reader.hint(&json!(0)).is_none() && reader.hint(&json!(8)).is_none());
        let mut refresh = page();
        refresh["reattach"] = json!(false);
        refresh["anchor"] = json!("61/0");
        assert!(reader.received(&refresh).is_none());
        assert_eq!(reader.hint(&json!(7)), Some(at(&page())));
    }

    #[test]
    fn confirmed_send_follows_tail_only_in_its_own_room() {
        let mut reader = Reader::default();
        reader.received(&page());
        assert!(reader.accepted(&json!(8)).is_none());
        assert_eq!(reader.hint(&json!(7)), Some(at(&page())));
        reader.accepted(&json!(7));
        let mut refresh = page();
        refresh["reattach"] = json!(false);
        reader.received(&refresh);
        assert_eq!(reader.hint(&json!(7)), Some(latest(&json!(7))));
    }

    #[test]
    fn latest_page_survives_reconnect_without_turning_a_notification_into_latest() {
        let mut reader = Reader::default();
        let mut h = json!({"active":7,"bookmark":-1,"anchor":"","ratio":0,
            "answer_unread":true,"answer_seq":84,"jump":[0,3]});
        reader.prepare(&mut h);
        reader.received(&h);
        assert_eq!(reader.hint(&json!(7)).unwrap()["tail_answer"], 84);
        h["jump"] = Value::Null;
        h["reattach"] = json!(true);
        reader.prepare(&mut h);
        reader.received(&h);
        assert_eq!(open_answer(&h, true), None);
        assert_eq!(reader.hint(&json!(7)).unwrap()["tail_answer"], 84);
        h["jump"] = json!([0,3]);
        h["activation"] = json!({"sequence":84});
        reader.prepare(&mut h);
        reader.received(&h);
        assert_eq!(open_answer(&h, true), Some(84));
        assert!(reader.hint(&json!(7)).unwrap()["tail_answer"].is_null());
    }

    #[test]
    fn cold_latest_requests_the_same_page_and_never_marks_an_older_page_read() {
        let mut live = Reader::default();
        let mut page = json!({"active":7,"bookmark":-1,"anchor":"","ratio":0,
            "answer_unread":true,"answer_seq":84,"newer":false,"jump":[0,3]});
        live.prepare(&mut page);
        let saved = live.received(&page).unwrap().clone();
        let expected = live.hint(&json!(7)).unwrap();
        page["jump"] = Value::Null;
        page["reattach"] = json!(true);
        let mut cold = Reader::default();
        cold.load(&mut page, Some(saved.clone()));
        assert_eq!(cold.hint(&json!(7)), Some(expected.clone()));
        assert_eq!(cold.hint(&json!(8)), None);
        assert_eq!(open_answer(&page, true), None);
        page["newer"] = json!(true);
        page["answer_at_edge"] = json!(true);
        cold.prepare(&mut page);
        assert_eq!(open_answer(&page, false), Some(84));
        page["answer_seq"] = json!(85);
        cold.load(&mut page, Some(saved));
        assert_eq!(cold.hint(&json!(7)), None);
        assert_eq!(open_answer(&page, true), Some(85));
    }

    #[test]
    fn offline_latest_applies_only_to_the_same_answer_after_reconnection() {
        let mut reader = Reader::default();
        let mut h = json!({"active":7,"bookmark":-1,"answer_unread":true,
            "answer_seq":84,"reattach":true});
        reader.prepare(&mut h);
        reader.received(&h);
        assert_eq!(open_answer(&h, false), Some(84));
        let saved = reader.moved(latest(&json!(7)), false).clone();
        reader.prepare(&mut h);
        assert_eq!(open_answer(&h, false), None);
        let mut cold = Reader::default();
        cold.load(&mut h, Some(saved));
        assert_eq!(open_answer(&h, true), None);
        cold.received(&h);
        cold.prepare(&mut h);
        assert_eq!(open_answer(&h, false), None);
        assert_eq!(h["answer_unread"], true);
        h["answer_seq"] = json!(85);
        cold.prepare(&mut h);
        assert_eq!(open_answer(&h, false), Some(85));
        h["active"] = json!(8);
        h["answer_seq"] = json!(84);
        cold.prepare(&mut h);
        assert_eq!(open_answer(&h, true), Some(84));
    }

    #[test]
    fn offline_edits_survive_restart_and_win_over_a_late_page_but_not_a_jump() {
        let mut reader = Reader::default();
        let mut h = page();
        reader.load(&mut h, None);
        let mut next = at(&h);
        next["anchor"] = json!("5/0");
        reader.moved(next.clone(), false);
        let sent = reader.hint(&json!(7));
        next["anchor"] = json!("6/0");
        let pending = reader.moved(next, false).clone();
        assert_eq!(pending["base"], at(&page()));
        assert!(reader.changed_during_attach(&sent, &h));
        let mut restarted = Reader::default();
        restarted.load(&mut h, Some(pending.clone()));
        assert_eq!(restarted.hint(&json!(7)), Some(pending));
        assert_eq!(h["anchor"], "6/0");
        h["jump"] = json!([0, 3]);
        assert!(!restarted.changed_during_attach(&sent, &h));
        restarted.received(&h);
        let tail = restarted.hint(&json!(7)).unwrap();
        assert_eq!(tail["bookmark"], -1);
        assert!(tail.get("base").is_none());
    }
}
