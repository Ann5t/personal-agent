//! One local directory per pairing. Room ids and even host:port can be
//! identical after a restore. Only a user action can change the selection.
use crate::{Chat, HOME, prepare_profile};
use serde_json::Value;
use slint::VecModel;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::RwLock;

const INDEX: &str = "profiles.json";
// Adopt the pre-upgrade flat layout only when it has a connection. Never
// attach a new pairing to orphaned cache files, drafts or pending sends.
const ORIGINAL: &str = "original";
static ACTIVE: RwLock<String> = RwLock::new(String::new());

pub enum Request {
    Invite(String),
    Saved(usize),
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub fn directory(base: &Path, id: &str) -> PathBuf {
    if id == ORIGINAL {
        base.to_path_buf()
    } else {
        base.join(format!("profile-{id}"))
    }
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

pub fn list(base: &Path) -> io::Result<Vec<String>> {
    let bytes = match std::fs::read(base.join(INDEX)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(if base.join("connection").try_exists()? {
                vec![ORIGINAL.into()]
            } else {
                Vec::new()
            });
        }
        Err(e) => return Err(e),
    };
    let ids: Vec<String> = serde_json::from_slice(&bytes)?;
    let mut seen = std::collections::HashSet::new();
    if ids.is_empty()
        || ids.iter().any(|id| {
            (id != ORIGINAL && (id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit())))
                || !seen.insert(id.to_ascii_lowercase())
        })
    {
        return Err(invalid());
    }
    Ok(ids)
}

fn credentials(dir: &Path) -> io::Result<Value> {
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join("connection"))?)?;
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

pub fn load(ui: &Chat, base: &Path) -> io::Result<(Vec<String>, Option<Value>)> {
    let ids = list(base)?;
    let profile = if let Some(id) = ids.first() {
        let dir = directory(base, id);
        let p = credentials(&dir)?;
        prepare_profile(&dir)?;
        activate(id);
        Some(p)
    } else {
        activate("");
        None
    };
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

// Publish one pointer only after the new credentials are safe. Until then
// the running client, offline drafts and any OS polls stay on the old profile.
pub fn select(base: &Path, ids: &[String], id: &str) -> io::Result<()> {
    let guard = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(base.join("profiles.lock"))?;
    guard.try_lock().map_err(io::Error::from)?;
    if list(base)? != ids {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let dir = directory(base, id);
    credentials(&dir)?;
    prepare_profile(&dir)?;
    let mut next = ids.to_vec();
    next.retain(|x| x != id);
    next.insert(0, id.to_owned());
    save(base, INDEX, &serde_json::json!(next))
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
#[cfg(any(target_os = "android", target_env = "ohos", test))]
pub fn selected(base: &Path, expected: &str) -> bool {
    !expected.is_empty() && list(base).is_ok_and(|ids| ids.first().is_some_and(|id| id == expected))
}

#[cfg(any(target_os = "android", test))]
pub fn for_poll(base: &Path, expected: &str) -> io::Result<Value> {
    if !selected(base, expected) {
        return Err(invalid());
    }
    credentials(&directory(base, expected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn install(dir: &Path, key: &str) -> io::Result<()> {
        let info = json!({"address":"127.0.0.1:1234","pin":key.repeat(64),"token":key.repeat(64)});
        save(dir, "connection", &info)?;
        save(
            dir,
            "recent",
            &json!({"active":3,"project":1,"turns":[key]}),
        )?;
        save(dir, "pending", &json!({"key":key,"room":3}))?;
        save(dir, "position", &json!({"id":3,"anchor":key}))?;
        std::fs::write(dir.join("draft-1-3"), key)
    }

    #[test]
    fn same_address_and_ids_never_transfer_drafts_receipts_or_notification_routes() -> io::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let base = temp.path();
        install(base, "a")?;
        let old = list(base)?;
        assert_eq!(old, [ORIGINAL]);
        let (id, new) = prepare(base)?;
        assert!(select(base, &old, &id).is_err());
        assert_eq!(list(base)?, old);
        install(new.path(), "b")?;
        select(base, &old, &id)?;
        let path = new.keep();
        let selected = list(base)?;
        assert_eq!(directory(base, &selected[0]), path);
        assert_eq!(for_poll(base, &id)?["token"], "b".repeat(64));
        assert!(for_poll(base, ORIGINAL).is_err());
        assert!(select(base, &old, ORIGINAL).is_err(), "stale window");
        assert_eq!(list(base)?, selected);
        select(base, &selected, ORIGINAL)?;
        assert_eq!(for_poll(base, ORIGINAL)?["token"], "a".repeat(64));
        assert!(for_poll(base, &id).is_err());
        for (p, k) in [(base, "a"), (path.as_path(), "b")] {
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
        std::fs::remove_file(base.join("connection"))?;
        assert!(list(base)?.is_empty());
        assert!(for_poll(base, ORIGINAL).is_err());

        let (id, new) = prepare(base)?;
        save(
            new.path(),
            "connection",
            &json!({"address":"127.0.0.1:1234","pin":"b".repeat(64),"token":"b".repeat(64)}),
        )?;
        select(base, &[], &id)?;
        let path = new.keep();
        assert_eq!(list(base)?, [id]);
        assert!(
            select(base, &[], ORIGINAL).is_err(),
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
        install(base, "a")?;
        let old = list(base)?;
        let (id, new) = prepare(base)?;
        install(new.path(), "b")?;
        std::fs::create_dir(base.join("profiles.lock"))?;
        assert!(select(base, &old, &id).is_err());
        drop(new);
        assert_eq!(list(base)?, old);
        assert!(!directory(base, &id).exists());
        for value in [
            json!([]),
            json!(["../outside"]),
            json!([ORIGINAL, ORIGINAL]),
            json!(42),
        ] {
            save(base, INDEX, &value)?;
            assert!(list(base).is_err());
            assert!(for_poll(base, ORIGINAL).is_err());
            assert!(for_poll(base, "../outside").is_err());
        }
        Ok(())
    }
}
