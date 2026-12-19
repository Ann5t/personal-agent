//! A cached page may be shown before authentication. It is not a new scroll.
//! An open reader keeps their place on reconnect. A fresh launch follows the
//! shared bookmark unless this device actually scrolled while offline.
use serde_json::{Value, json};

#[derive(Default)]
pub struct Reader {
    position: Value,
    live: bool,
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
    }

    pub fn hint(&self, room: &Value) -> Option<Value> {
        (room.as_i64()? > 0
            && self.position["id"] == *room
            && (self.live || self.position["base"].is_object()))
        .then(|| self.position.clone())
    }

    pub fn moved(&mut self, mut next: Value, sent: bool) -> &Value {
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
