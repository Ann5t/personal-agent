//! A posted notification and a tap awaiting its page have different lifetimes.
//! Keep only identifiers in the current preview, never a title or message body.
use serde_json::Value;
use std::path::Path;
#[cfg(any(target_os = "android", test))]
use {
    serde_json::json,
    std::{fs, io},
};

#[cfg(any(target_os = "android", test))]
const FILE: &str = "notification-target";

#[derive(Default)]
pub(super) struct Target {
    pub(super) request: Option<Value>,
    saved: Option<(String, i64, i64)>,
}

impl Target {
    pub(super) const fn new() -> Self {
        Self {
            request: None,
            saved: None,
        }
    }

    pub(super) fn current(&self, profile: &str) -> Option<Value> {
        if self.saved.as_ref().is_some_and(|(id, _, _)| id != profile) {
            return None;
        }
        self.request.clone()
    }

    #[cfg(any(target_os = "android", test))]
    pub(super) fn open(
        &mut self,
        root: &Path,
        profile: &str,
        room: i64,
        seq: i64,
    ) -> io::Result<()> {
        if profile.is_empty() || room <= 0 || seq <= 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.saved = Some((profile.into(), room, seq));
        self.request = Some(json!({"id":room,"sequence":seq}));
        // Keep live navigation even if this device runs out of space.
        let result = crate::profiles::save(root, FILE, &json!([profile, room, seq]));
        if result.is_err() {
            let _ = fs::remove_file(root.join(FILE));
        }
        result
    }

    #[cfg(any(target_os = "android", test))]
    pub(super) fn restore(&mut self, root: &Path, profile: &str) {
        let Ok(bytes) = fs::read(root.join(FILE)) else {
            return;
        };
        if let Ok((owner, room, seq)) = serde_json::from_slice::<(String, i64, i64)>(&bytes)
            && !profile.is_empty()
            && owner == profile
            && room > 0
            && seq > 0
        {
            self.saved = Some((owner, room, seq));
            self.request = Some(json!({"id":room,"sequence":seq}));
        } else {
            self.clear(Some(root));
        }
    }

    pub(super) fn clear(&mut self, root: Option<&Path>) {
        self.request = None;
        self.saved = None;
        #[cfg(any(target_os = "android", test))]
        if let Some(root) = root {
            let _ = fs::remove_file(root.join(FILE));
        }
        #[cfg(not(any(target_os = "android", test)))]
        let _ = root;
    }

    // Only the matching server response can retire an open request. An
    // expired tap can bring back a completely unrelated unread resume page.
    pub(super) fn expired(&mut self, root: Option<&Path>, history: &Value) -> bool {
        if self.request.as_ref() != Some(&history["activation"]) {
            return false;
        }
        self.request = None;
        let Some((_, room, seq)) = self.saved.as_ref() else {
            return false;
        };
        let detail = &history["result_detail"];
        let result = detail["room"] == *room && detail["seq"] == *seq && detail["text"].is_string();
        let reply = history["active"] == *room
            && history["jump"][1] == 3
            && history["turns"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["seq"] == *seq));
        if !result && !reply {
            self.clear(root);
            return true;
        }
        false
    }

    pub(super) fn retry(&mut self) {
        // A connection can drop after the page was loaded but before the
        // first foreground frame. Reattach to that page instead of the cache.
        if let Some((_, room, seq)) = self.saved.as_ref() {
            self.request = Some(serde_json::json!({"id":room,"sequence":seq}));
        }
    }

    pub(super) fn visible(&mut self, root: Option<&Path>, profile: &str, room: i64, seq: i64) {
        if self.request.is_none()
            && self
                .saved
                .as_ref()
                .is_some_and(|(owner, r, s)| owner == profile && *r == room && *s == seq)
        {
            self.clear(root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_tap_survives_two_restarts_and_a_loaded_but_hidden_page() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut first = Target::new();
        first.open(root, "a", 1, 41).unwrap();
        let activation = json!({"id":1,"sequence":41});
        for _ in 0..2 {
            let mut next = Target::new();
            next.restore(root, "a");
            assert_eq!(next.current("a"), Some(activation.clone()));
            assert!(!next.expired(Some(root), &json!({"active":1,"turns":[{"seq":41}]})));
            assert!(next.current("a").is_some());
            assert!(!next.expired(
                Some(root),
                &json!({"activation":activation,"active":1,"jump":[0,3],"turns":[{"seq":41}]})
            ));
            assert_eq!(next.current("a"), None);
            next.visible(Some(root), "a", 1, 42);
            next.visible(Some(root), "b", 1, 41);
            assert!(root.join(FILE).exists());
            next.retry();
            assert_eq!(next.current("a"), Some(activation.clone()));
        }
        let mut tap = Target::new();
        tap.restore(root, "a");
        assert!(!tap.expired(
            Some(root),
            &json!({"activation":activation,"result_detail":{"room":1,"seq":41,"text":"ok"}})
        ));
        tap.visible(Some(root), "a", 1, 41);
        assert!(!root.join(FILE).exists());
    }

    #[test]
    fn changed_pairing_and_expired_targets_cannot_reopen_and_late_history_cannot_clear_a_new_tap() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut tap = Target::new();
        tap.open(root, "a", 1, 10).unwrap();
        assert!(tap.current("b").is_none());
        tap.restore(root, "b");
        tap.restore(root, "a");
        assert!(tap.current("a").is_none());
        tap.open(root, "a", 1, 10).unwrap();
        tap.open(root, "a", 2, 11).unwrap();
        assert!(!tap.expired(Some(root), &json!({"activation":{"id":1,"sequence":10}})));
        tap.visible(Some(root), "a", 1, 10);
        tap.visible(Some(root), "a", 2, 11);
        assert_eq!(tap.current("a"), Some(json!({"id":2,"sequence":11})));
        assert!(tap.expired(
            Some(root),
            &json!({"activation":{"id":2,"sequence":11},"active":1,"turns":[]})
        ));
        assert!(!root.join(FILE).exists());
        assert!(tap.current("a").is_none());
    }
}
