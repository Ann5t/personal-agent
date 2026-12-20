//! Optional, local-only cursor metadata. Older clients can still read the
//! unchanged draft file. A stale marker must never move a different draft.
use crate::profiles;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub fn clear(file: &Path) {
    let _ = fs::remove_file(file.with_extension("caret"));
}

pub fn moved(old: &Path, new: &Path) {
    clear(new);
    let _ = fs::rename(old.with_extension("caret"), new.with_extension("caret"));
}

fn fingerprint(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

pub fn remember(file: &Path, text: &str, at: i32) {
    let Ok(at) = usize::try_from(at) else { return };
    if at >= text.len() {
        clear(file);
        return;
    }
    if !text.is_char_boundary(at) {
        return;
    }
    let dest = file.with_extension("caret");
    if let Some(dir) = dest.parent()
        && let Some(name) = dest.file_name().and_then(|s| s.to_str())
    {
        // Saving a cursor must never block a message or replace its body.
        let _ = profiles::save(dir, name, &json!([at, fingerprint(text)]));
    }
}

pub fn restore(file: &Path, text: &str) -> i32 {
    let load = || -> Option<i32> {
        let bytes = fs::read(file.with_extension("caret")).ok()?;
        let (at, saved): (usize, [u8; 32]) = serde_json::from_slice(&bytes).ok()?;
        (at < text.len() && text.is_char_boundary(at) && saved == fingerprint(text))
            .then_some(at as i32)
    };
    load().unwrap_or(text.len() as i32)
}

// Show the IME candidate without writing each intermediate spelling into
// the draft or sending it to the server. The host finalizes before a tap.
#[cfg(any(target_os = "android", test))]
pub fn compose(ui: &crate::Chat, text: &str, commit: bool, continuing: bool) -> bool {
    use i_slint_core::input::{InternalKeyEvent, KeyEventType};
    use slint::{ComponentHandle, platform::WindowEvent};
    if !ui.get_editing_draft() || (continuing && !ui.get_draft_composing()) {
        return false;
    }
    let mut event = InternalKeyEvent::default();
    if commit {
        event.event_type = KeyEventType::CommitComposition;
        event.key_event.text = text.into();
    } else {
        event.event_type = KeyEventType::UpdateComposition;
        event.preedit_text = text.into();
        let end = text.len() as i32;
        event.preedit_selection = Some(end..end);
    }
    ui.set_draft_composing(!commit && !text.is_empty());
    ui.window().dispatch_event(WindowEvent::internal(event));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_belongs_to_one_local_draft() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("draft-2-8");
        let other = dir.path().join("draft-0-8");
        let text = "周六🌿\n图书馆";
        let at = "周六🌿".len() as i32;
        let end = text.len() as i32;
        fs::write(&file, crate::encode_draft(text, "desk",false))?;
        assert_eq!(restore(&file, text), end);
        remember(&file, text, at);
        assert_eq!(crate::read_draft(&file)?, (text.into(), "desk".into(),false));
        assert_eq!(restore(&file, text), at);
        assert_eq!(restore(&other, text), end);
        assert_eq!(restore(&file, "周日🌿\n图书馆"), end);
        moved(&file, &other);
        assert_eq!(restore(&file, text), end);
        assert_eq!(restore(&other, text), at);
        remember(&other, text, 0);
        assert_eq!(restore(&other, text), 0);
        remember(&other, text, end);
        assert!(!other.with_extension("caret").exists());
        fs::write(
            file.with_extension("caret"),
            json!([1, fingerprint(text)]).to_string(),
        )?;
        assert_eq!(restore(&file, text), end);
        fs::write(file.with_extension("caret"), b"no")?;
        assert_eq!(restore(&file, text), end);
        Ok(())
    }
}
