//! One local directory per pairing. Room ids and even host:port can be
//! identical after a restore. Only a user action can change the selection.
use crate::{Chat, HOME, prepare_profile};
use serde_json::{Value, json};
use slint::VecModel;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::RwLock;

const INDEX: &str = "profiles.json";
const PREVIEW: &str = env!("CARGO_PKG_VERSION");

static ACTIVE: RwLock<String> = RwLock::new(String::new());

pub enum Request {
    Invite(String),
    Saved(usize),
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub fn preview(base: impl AsRef<Path>) -> PathBuf {
    base.as_ref().join(PREVIEW)
}

pub fn directory(base: &Path, id: &str) -> PathBuf {
    base.join(format!("profile-{id}"))
}
fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn current() -> String {
    ACTIVE.read().unwrap().clone()
}

pub fn activate(id: &str) {
    *ACTIVE.write().unwrap() = id.to_owned();
}

pub fn home() -> PathBuf {
    directory(HOME.get().unwrap(), &current())
}

// The directory name alone cannot identify files copied from another preview.
fn read_record(path: PathBuf) -> io::Result<Value> {
    let record: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    if record["preview"] != PREVIEW {
        return Err(invalid());
    }
    Ok(record)
}

fn read_index(base: &Path) -> io::Result<Vec<String>> {
    let mut index = match read_record(base.join(INDEX)) {
        Ok(index) => index,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let ids: Vec<String> = serde_json::from_value(index["profiles"].take())?;
    let mut seen = std::collections::HashSet::new();
    if ids.is_empty()
        || ids
            .iter()
            .any(|id| !valid_id(id) || !seen.insert(id.to_ascii_lowercase()))
    {
        return Err(invalid());
    }
    Ok(ids)
}

fn credentials(dir: &Path) -> io::Result<Value> {
    let v = read_record(dir.join("connection"))?;
    let valid_hex = |v: &Value| {
        v.as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if v["address"].as_str().is_none_or(|s| s.trim().is_empty())
        || !valid_hex(&v["pin"])
        || !valid_hex(&v["token"])
        || v.get("invite").is_some()
        || v.get("short").is_some()
    {
        return Err(invalid());
    }
    Ok(v)
}

pub fn label(profile: &Value) -> String {
    let address = profile["address"].as_str().unwrap_or_default();
    let pin = profile["pin"].as_str().unwrap_or_default();
    format!("{address}  ·  证书 {}", pin.get(..8).unwrap_or_default())
}

fn read_selection(base: &Path) -> io::Result<(Vec<String>, Option<Value>)> {
    let ids = read_index(base)?;
    let profile = ids
        .first()
        .map(|id| credentials(&directory(base, id)))
        .transpose()?;
    Ok((ids, profile))
}

pub fn list(base: &Path) -> io::Result<Vec<String>> {
    read_selection(base).map(|(ids, _)| ids)
}

pub fn load(ui: &Chat, base: &Path) -> io::Result<(Vec<String>, Option<Value>)> {
    let (ids, profile) = read_selection(base)?;
    if let Some(id) = ids.first() {
        prepare_profile(&directory(base, id))?;
        activate(id);
    } else {
        activate("");
    }
    let saved = ids
        .iter()
        .skip(1)
        .map(|id| {
            credentials(&directory(base, id))
                .map(|p| label(&p))
                .unwrap_or_default()
                .into()
        })
        .collect::<Vec<_>>();
    ui.set_saved_servers(Rc::new(VecModel::from(saved)).into());
    ui.set_current_server(profile.as_ref().map(label).unwrap_or_default().into());
    Ok((ids, profile))
}

pub fn save(dir: &Path, name: &str, value: &Value) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut file, value)?;
    if matches!(name, "connection" | INDEX) {
        file.as_file().sync_all()?;
    }
    file.persist(dir.join(name))?;
    Ok(())
}

pub fn save_connection(dir: &Path, info: &mut Value) -> io::Result<()> {
    info["preview"] = json!(PREVIEW);
    save(dir, "connection", info)
}

// A background poll can finish after the foreground switches profiles.
// Update just the addresses belonging to the still-selected credential.
pub fn remember_addresses(base: &Path, id: &str, info: &Value) -> io::Result<()> {
    let guard = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(base.join("profiles.lock"))?;
    guard.try_lock().map_err(io::Error::from)?;
    let (ids, current) = read_selection(base)?;
    let mut current = current
        .filter(|c| {
            ids.first().is_some_and(|v| v == id)
                && c["pin"] == info["pin"]
                && c["token"] == info["token"]
        })
        .ok_or_else(invalid)?;
    if current["address"] == info["address"] && current["addresses"] == info["addresses"] {
        return Ok(());
    }
    current["address"] = info["address"].clone();
    current["addresses"] = info["addresses"].clone();
    save(&directory(base, id), "connection", &current)
}

// Publish one pointer only after the new credentials are safe. Until then
// the running client, offline drafts and any OS polls stay on the old profile.
pub fn select(base: &Path, ids: &[String], id: &str) -> io::Result<()> {
    if !valid_id(id) {
        return Err(invalid());
    }
    let guard = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(base.join("profiles.lock"))?;
    guard.try_lock().map_err(io::Error::from)?;
    if list(base)? != ids {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    if ids.first().is_some_and(|current| current == id) {
        return Ok(());
    }
    let dir = directory(base, id);
    credentials(&dir)?;
    prepare_profile(&dir)?;
    let mut next = ids.to_vec();
    next.retain(|x| x != id);
    next.insert(0, id.to_owned());
    save(base, INDEX, &json!({"preview":PREVIEW,"profiles":next}))
}

pub fn prepare(base: &Path) -> io::Result<(String, tempfile::TempDir)> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let dir = tempfile::Builder::new()
        .prefix(&format!("profile-{id}"))
        .rand_bytes(0)
        .tempdir_in(base)?;
    prepare_profile(dir.path())?;
    Ok((id, dir))
}

// A cold start can receive a notification before the window is ready.
// Check the durable selection, even when a server reuses the same sequence.
#[cfg(any(target_env = "ohos", test))]
pub fn selected(base: &Path, expected: &str) -> bool {
    for_poll(base, expected).is_ok()
}

#[cfg(any(target_os = "android", target_env = "ohos", test))]
pub fn for_poll(base: &Path, expected: &str) -> io::Result<Value> {
    let (ids, profile) = read_selection(base)?;
    profile
        .filter(|_| ids.first().is_some_and(|id| id == expected))
        .ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(dir: &Path, key: &str) -> io::Result<()> {
        let mut info =
            json!({"address":"127.0.0.1:1234","pin":key.repeat(64),"token":key.repeat(64)});
        save_connection(dir, &mut info)?;
        save(
            dir,
            "recent",
            &json!({"active":3,"project":1,"turns":[key]}),
        )?;
        save(dir, "pending", &json!({"key":key,"room":3}))?;
        save(dir, "position", &json!({"id":3,"anchor":key}))?;
        std::fs::write(dir.join("draft-1-3"), key)
    }

    fn first_profile(base: &Path) -> io::Result<String> {
        let (first, dir) = prepare(base)?;
        install(dir.path(), "a")?;
        select(base, &[], &first)?;
        let _ = dir.keep();
        Ok(first)
    }

    #[test]
    fn moving_to_a_second_address_keeps_the_profile_and_rejects_stale_background_writes()
    -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let base = root.path();
        let id = first_profile(base)?;
        let path = directory(base, &id);
        let mut after = for_poll(base, &id)?;
        after["address"] = json!("10.1.2.3:38126");
        after["addresses"] = json!(["10.1.2.3:38126", "server.example:443"]);
        remember_addresses(base, &id, &after)?;
        assert_eq!(for_poll(base, &id)?, after);
        assert_eq!(std::fs::read_to_string(path.join("draft-1-3"))?, "a");
        let mut wrong = after.clone();
        wrong["pin"] = json!("c".repeat(64));
        assert!(remember_addresses(base, &id, &wrong).is_err());
        let (second, dir) = prepare(base)?;
        install(dir.path(), "b")?;
        select(base, std::slice::from_ref(&id), &second)?;
        assert!(remember_addresses(base, &id, &after).is_err());
        assert_eq!(for_poll(base, &second)?["token"], "b".repeat(64));
        assert_eq!(credentials(&path)?, after);
        Ok(())
    }

    #[test]
    fn only_the_current_preview_can_find_saved_servers_or_receive_alerts() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let other = first_profile(root.path())?;
        let old = root.path().join("another-preview");
        std::fs::create_dir(&old)?;
        let alternative = first_profile(&old)?;
        let here = preview(root.path());
        std::fs::create_dir(&here)?;
        assert!(list(&here)?.is_empty());
        for blocked in [&other, &alternative] {
            assert!(!selected(&here, blocked));
            assert!(for_poll(&here, blocked).is_err());
        }
        let paired = first_profile(&here)?;
        assert_eq!(list(&here)?, [paired]);
        assert_eq!(list(root.path())?, [other]);
        assert_eq!(list(&old)?, [alternative]);
        Ok(())
    }

    #[test]
    fn copied_index_cannot_replay_or_replace_offline_history() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let base = preview(root.path());
        std::fs::create_dir(&base)?;
        let id = first_profile(&base)?;
        let dir = directory(&base, &id);
        let history = std::fs::read(dir.join("recent"))?;
        let ids = list(&base)?;
        for index in [
            json!(ids),
            json!({"profiles":ids}),
            json!({"preview":"another-preview","profiles":ids}),
        ] {
            save(&base, INDEX, &index)?;
            let before = std::fs::read(base.join(INDEX))?;
            assert!(read_selection(&base).is_err());
            assert!(!selected(&base, &id));
            assert!(for_poll(&base, &id).is_err());
            assert!(select(&base, &ids, &id).is_err());
            assert_eq!(std::fs::read(base.join(INDEX))?, before);
            assert_eq!(std::fs::read(dir.join("recent"))?, history);
        }
        Ok(())
    }

    #[test]
    fn copied_connection_cannot_replay_poll_or_replace_a_valid_selection() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let base = root.path();
        let id = first_profile(base)?;
        let dir = directory(base, &id);
        let ids = list(base)?;
        let original = for_poll(base, &id)?;
        let mut info = original.clone();
        let index = std::fs::read(base.join(INDEX))?;
        info.as_object_mut().unwrap().remove("preview");
        save(&dir, "connection", &info)?;
        assert!(read_selection(base).is_err());
        assert!(for_poll(base, &id).is_err());
        info["preview"] = json!("another-preview");
        save(&dir, "connection", &info)?;
        assert!(read_selection(base).is_err());
        assert!(!selected(base, &id));
        assert!(for_poll(base, &id).is_err());
        assert_eq!(std::fs::read(base.join(INDEX))?, index);

        let (other, fresh) = prepare(base)?;
        install(fresh.path(), "b")?;
        assert!(select(base, &ids, &other).is_err());
        assert_eq!(std::fs::read(base.join(INDEX))?, index);
        save(&dir, "connection", &original)?;
        select(base, &ids, &other)?;
        let current = list(base)?;
        save(&dir, "connection", &info)?;
        assert!(select(base, &current, &id).is_err());
        assert_eq!(list(base)?, current);
        assert_eq!(for_poll(base, &other)?["token"], "b".repeat(64));
        assert_eq!(std::fs::read_to_string(dir.join("draft-1-3"))?, "a");
        Ok(())
    }

    #[test]
    fn same_address_and_ids_never_transfer_drafts_receipts_or_notification_routes() -> io::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let base = temp.path();
        let first = first_profile(base)?;
        let original = directory(base, &first);
        let old = list(base)?;
        let (id, new) = prepare(base)?;
        assert!(select(base, &old, &id).is_err());
        assert_eq!(list(base)?, old);
        install(new.path(), "b")?;
        select(base, &old, &id)?;
        let path = new.keep();
        let selected = list(base)?;
        assert_eq!(directory(base, &selected[0]), path);
        assert_eq!(for_poll(base, &id)?["token"], "b".repeat(64));
        assert!(for_poll(base, &first).is_err());
        assert!(select(base, &old, &first).is_err(), "stale window");
        assert_eq!(list(base)?, selected);
        select(base, &selected, &first)?;
        assert_eq!(for_poll(base, &first)?["token"], "a".repeat(64));
        assert!(for_poll(base, &id).is_err());
        for (p, k) in [(original.as_path(), "a"), (path.as_path(), "b")] {
            assert_eq!(std::fs::read_to_string(p.join("draft-1-3"))?, k);
            for (name, key) in [
                ("recent", "/turns/0"),
                ("pending", "/key"),
                ("position", "/anchor"),
            ] {
                let data: Value = serde_json::from_slice(&std::fs::read(p.join(name))?)?;
                assert_eq!(data.pointer(key).unwrap(), k);
            }
        }
        Ok(())
    }

    #[test]
    fn new_pairing_cannot_inherit_or_overwrite_an_unclaimed_profile() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path();
        install(base, "a")?;
        // A complete flat connection is outside the current profile index too.
        assert!(list(base)?.is_empty());
        assert!(for_poll(base, "original").is_err());

        let (id, new) = prepare(base)?;
        save_connection(
            new.path(),
            &mut json!({"address":"127.0.0.1:1234","pin":"b".repeat(64),"token":"b".repeat(64)}),
        )?;
        select(base, &[], &id)?;
        let path = new.keep();
        assert_eq!(list(base)?, [id]);
        assert!(
            select(base, &[], "original").is_err(),
            "stale first-time pairing"
        );
        for name in ["draft-1-3", "pending", "recent", "position"] {
            assert!(base.join(name).exists());
            assert!(!path.join(name).exists());
        }
        Ok(())
    }

    #[test]
    fn failed_switch_or_damaged_selection_cannot_reactivate_another_connection() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path();
        let first = first_profile(base)?;
        let old = list(base)?;
        let (id, new) = prepare(base)?;
        install(new.path(), "b")?;
        let other = std::fs::File::options()
            .write(true)
            .open(base.join("profiles.lock"))?;
        other.try_lock().map_err(io::Error::from)?;
        assert_eq!(
            select(base, &old, &id).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(other);
        drop(new);
        assert_eq!(list(base)?, old);
        assert_eq!(for_poll(base, &first)?["token"], "a".repeat(64));
        assert_eq!(
            std::fs::read_to_string(directory(base, &first).join("draft-1-3"))?,
            "a"
        );
        assert!(!directory(base, &id).exists());
        for value in [
            json!([]),
            json!(["../outside"]),
            json!([first, first]),
            json!(["original"]),
            json!(42),
        ] {
            save(base, INDEX, &json!({"preview":PREVIEW,"profiles":value}))?;
            assert!(list(base).is_err());
            assert!(for_poll(base, &first).is_err());
            assert!(for_poll(base, "../outside").is_err());
        }
        Ok(())
    }
}
