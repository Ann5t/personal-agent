//! When a mobile window is hidden Slint stops pulling UI events, but the
//! transport still needs to answer heartbeats and deliver system alerts.
//! Only replaceable view state is deferred. Never reorder a user action,
//! reattachment, explicit navigation or receipt across that state.
use serde_json::Value;
use std::sync::mpsc::{SendError, SyncSender};
use std::time::Duration;
use std::time::Instant;

pub const LINK_TIMEOUT: Duration = Duration::from_secs(24);

pub fn recent(last: Option<Instant>, now: Instant) -> bool {
    last.is_some_and(|t| now.saturating_duration_since(t) < LINK_TIMEOUT)
}

#[derive(Default)]
pub struct PausedView {
    pending: Vec<Value>,
}

impl PausedView {
    pub fn flush(&mut self, ui: &SyncSender<Value>) -> Result<(), SendError<Value>> {
        for update in self.pending.drain(..) {
            ui.send(update)?;
        }
        Ok(())
    }

    pub fn deliver(
        &mut self,
        ui: &SyncSender<Value>,
        paused: bool,
        update: Value,
    ) -> Result<(), SendError<Value>> {
        if paused {
            let event = update["event"].as_str();
            match event {
                // The server sends the full current reply in a history refresh.
                // Explicit opens and jumps may also carry a draft or bookmark.
                Some("history")
                    if update["refresh"] == true
                        && update["reattach"] != true
                        && update["jump"].is_null() =>
                {
                    self.pending
                        .retain(|p| matches!(p["event"].as_str(), Some("index"|"library"|"executors")));
                }
                Some("index" | "library" | "work" | "executors") => {
                    self.pending.retain(|p| p["event"] != update["event"]);
                }
                Some("delta" | "final") => {
                    if self.pending.iter().any(|p| {
                        matches!(p["event"].as_str(), Some("delta" | "final"))
                            && p["room"] != update["room"]
                    }) {
                        self.flush(ui)?;
                    }
                    self.pending.retain(|p| p["event"] != "work");
                    if event == Some("final") {
                        self.pending
                            .retain(|p| p["event"] != "delta" && p["event"] != "final");
                    } else if let Some(old) =
                        self.pending.iter_mut().find(|p| p["event"] == "delta")
                        && let Value::String(text) = &mut old["text"]
                    {
                        text.push_str(update["text"].as_str().unwrap_or_default());
                        return Ok(());
                    }
                }
                _ => {
                    self.flush(ui)?;
                    return ui.send(update);
                }
            }
            self.pending.push(update);
            Ok(())
        } else {
            self.flush(ui)?;
            ui.send(update)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stalled_reader_is_not_a_live_notification_transport() {
        let now = Instant::now();
        assert!(!recent(None, now));
        assert!(recent(Some(now), now + LINK_TIMEOUT / 2));
        assert!(!recent(Some(now), now + LINK_TIMEOUT));
    }

    #[test]
    fn paused_snapshots_and_deltas_are_bounded_and_resume_in_order() {
        let (ui, rx) = std::sync::mpsc::sync_channel(2049);
        let mut view = PausedView::default();
        for tick in 0..512 {
            for name in ["history", "index", "library", "executors"] {
                view.deliver(&ui, true, json!({"event":name,"refresh":true,"n":tick}))
                    .unwrap();
            }
        }
        for _ in 0..512 {
            view.deliver(&ui, true, json!({"event":"delta","room":1,"text":"中文"}))
                .unwrap();
        }
        assert!(rx.try_recv().is_err());
        view.flush(&ui).unwrap();
        let items: Vec<_> = rx.try_iter().collect();
        assert_eq!(items.len(), 5);
        for (name, item) in ["history", "index", "library", "executors"].iter().zip(&items) {
            assert_eq!(&item["event"], name);
            assert_eq!(item["n"], 511);
        }
        assert_eq!(items[4]["text"], "中文".repeat(512));
    }

    #[test]
    fn final_replaces_deltas_but_never_swallows_an_action_or_jump() {
        let (ui, rx) = std::sync::mpsc::sync_channel(10);
        let mut view = PausedView::default();
        for v in [
            json!({"event":"history","refresh":true,"jump":[15,1]}),
            json!({"event":"delta","room":1,"text":"草"}),
            json!({"event":"final","room":1,"text":"正确"}),
            json!({"event":"accepted","key":"a"}),
            json!({"event":"history","reattach":true}),
            json!({"event":"history","refresh":true}),
        ] {
            view.deliver(&ui, true, v).unwrap();
        }
        view.deliver(&ui, false, json!({"event":"ready"})).unwrap();
        let items: Vec<_> = rx.try_iter().collect();
        assert_eq!(items.len(), 6);
        assert_eq!(items[0]["jump"][0], 15);
        assert_eq!(items[1]["text"], "正确");
        assert_eq!(items[2]["key"], "a");
        assert_eq!(items[3]["reattach"], true);
        assert_eq!(items[4]["refresh"], true);
        assert_eq!(items[5]["event"], "ready");
    }
}
