//! Dispatches keep one in-flight key. An unanswered send belongs to one
//! editor even after the user starts working in another conversation.
use super::{Chat, LINK, cached, encode_draft, profiles, read_draft};
use serde_json::Value;
use slint::ComponentHandle;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

fn editor(project: i64, room: i64) -> String {
    if room > 0 {
        format!("review-room-{room}")
    } else {
        format!("review-new-{project}")
    }
}

fn source(submitted: &Value) -> Option<String> {
    let room = submitted["room"].as_i64()?;
    if room < 0 {
        return None;
    }
    // Room zero is shared by new editors. Its project disambiguates them.
    let project = if room == 0 {
        submitted["project"].as_i64()?
    } else {
        0
    };
    Some(editor(project, room))
}

pub fn mark_unconfirmed(root: &Path, pending: &Value) {
    if let Some(name) = source(pending) {
        // No text or device data in the marker. A subsequent send in a
        // different room can safely replace the single pending key.
        let _ = fs::write(root.join(name), []);
    }
}

pub fn clear(root: &Path, submitted: &Value) {
    if let Some(name) = source(submitted) {
        let _ = fs::remove_file(root.join(name));
    }
}

fn review_path(root: &Path, ui: &Chat) -> PathBuf {
    root.join(editor(ui.get_project().into(), ui.get_active().into()))
}

pub fn refresh(ui: &Chat) {
    let root = profiles::home();
    let path = review_path(&root, ui);
    let unresolved = path.is_file()
        || cached("pending")
            .and_then(|p| source(&p))
            .is_some_and(|name| root.join(name) == path);
    ui.set_unconfirmed(unresolved);
}

pub fn install(ui: &Chat) {
    let weak = ui.as_weak();
    ui.on_confirm_review(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.get_unconfirmed() || !ui.get_ready() || !ui.get_connected() {
            return;
        }
        let _guard = LINK.lock().unwrap();
        let root = profiles::home();
        let path = review_path(&root, &ui);
        if cached("pending")
            .and_then(|p| source(&p))
            .is_some_and(|name| root.join(name) == path)
        {
            let _ = fs::remove_file(root.join("pending"));
        }
        let _ = fs::remove_file(path);
        refresh(&ui);
    });
}

pub fn new_destination(receipt: &Value) -> Option<(i32, i32)> {
    let p = &receipt["submitted"];
    if p["room"] != 0 {
        return None;
    }
    let project = p["project"].as_i64()?.try_into().ok()?;
    let room: i32 = receipt["destination"].as_i64()?.try_into().ok()?;
    (room > 0).then_some((project, room))
}

// A first message can be accepted while the user is still typing offline.
// Never replace a draft already present in the newly created room. Keep
// the original file until the continuation has been saved successfully.
fn promote(root: &Path, project: i32, room: i32, text: &str, target: &str, only_here:bool) -> io::Result<()> {
    let old = root.join(format!("draft-{project}-0"));
    let dest = root.join(format!("draft-{project}-{room}"));
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(encode_draft(text, target,only_here).as_bytes())?;
    file.persist_noclobber(&dest).map_err(|e| e.error)?;
    if read_draft(&old).is_ok_and(|(body, id,scope)| body == text && id == target && scope==only_here) {
        crate::caret::moved(&old, &dest);
        let _ = fs::remove_file(old);
    }
    Ok(())
}

pub fn continue_editing(ui: &Chat, receipt: Option<(i32, i32)>, history: &Value) -> bool {
    let Some((project, room)) = receipt else {
        return false;
    };
    if ui.get_active() != 0
        || ui.get_project() != project
        || history["active"] != room
        || history["project"] != project
        || history["writable"] != true
    {
        return false;
    }
    let draft = ui.get_draft();
    let target = ui.get_compute_target();
    if draft.is_empty() && target.is_empty() {
        return false;
    }
    let result = promote(&profiles::home(), project, room, &draft, &target,ui.get_only_here());
    if result
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists)
    {
        ui.set_receipt_note("续写内容保留在「新对话」".into());
        return false;
    }
    // Keep the live text even if there is no space to save the new copy.
    ui.set_draft_unsaved(result.is_err());
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_original_editor_needs_review() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let new = json!({"room":0,"project":2});
        let existing = json!({"room":3,"project":2});
        mark_unconfirmed(root, &new);
        mark_unconfirmed(root, &existing);
        assert!(root.join(editor(2, 0)).is_file());
        assert!(!root.join(editor(1, 0)).exists());
        assert!(!root.join(editor(2, 4)).exists());
        assert!(root.join(editor(4, 3)).is_file());
        clear(root, &existing);
        assert!(!root.join(editor(2, 3)).exists());
        assert!(root.join(editor(2, 0)).is_file());
        assert_eq!(source(&json!({"room":0})), None);
        Ok(())
    }

    #[test]
    fn a_new_chat_only_follows_a_known_destination() {
        let mut r = json!({"submitted":{"room":0,"project":4}});
        assert_eq!(new_destination(&r), None);
        r["destination"] = json!(18);
        assert_eq!(new_destination(&r), Some((4, 18)));
        r["submitted"]["room"] = json!(3);
        assert_eq!(new_destination(&r), None);
    }

    #[test]
    fn continuation_moves_only_exact_text_and_target_without_overwriting() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let new = root.join("draft-2-0");
        let saved = root.join("draft-2-5");
        fs::write(&new, encode_draft("补充", "desk",false))?;
        promote(root, 2, 5, "补充", "desk",false)?;
        assert!(!new.exists());
        assert_eq!(read_draft(&saved)?, ("补充".into(), "desk".into(),false));
        fs::write(&new, encode_draft("下一份","",false))?;
        assert_eq!(
            promote(root, 2, 5, "下一份", "",false).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(read_draft(&saved)?.0, "补充");
        assert_eq!(read_draft(&new)?.0, "下一份");
        promote(root, 2, 6, "不同的文字", "",false)?;
        assert_eq!(read_draft(&new)?.0, "下一份");
        Ok(())
    }
}
