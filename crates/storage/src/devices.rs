use crate::{Store, drafts, read_pref, set_pref};
use agent_domain::Invalid;
use agent_protocol::{Draft, Upload};
use anyhow::{Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use zeroize::Zeroizing;

// Host certificates and per-device credentials never enter Overview or the conversation DB schema.
const LINK_KEY: &str = "device-link:v1";
fn key(server: &str, space: Option<&str>) -> Result<String> {
    let space = space.unwrap_or_default();
    if ![server, space]
        .iter()
        .all(|s| s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    {
        bail!(Invalid("无法识别草稿所属的设备或对话。"));
    }
    Ok(format!("linked:{server}:{space}"))
}

impl Store {
    pub fn device_settings<T: DeserializeOwned>(&self) -> Result<Option<T>> {
        let db = self.lock()?;
        let Some(value) = read_pref::<Vec<u8>>(&db, LINK_KEY)? else {
            return Ok(None);
        };
        let text = self.vault.open(LINK_KEY, value)?;
        Ok(Some(serde_json::from_str(&text)?))
    }
    pub fn save_device_settings(&self, value: &impl Serialize, publish: bool) -> Result<()> {
        let text = Zeroizing::new(serde_json::to_string(value)?);
        let sealed = self.vault.seal(LINK_KEY, &text)?;
        let next = {
            let mut db = self.lock()?;
            let tx = db.transaction()?;
            set_pref(&tx, LINK_KEY, &sealed)?;
            let next = if publish {
                crate::bump(&tx)?;
                Some(crate::revision(&tx)?)
            } else {
                None
            };
            tx.commit()?;
            next
        };
        if let Some(next) = next {
            self.notify_revision(next);
        }
        Ok(())
    }
    pub fn peer_draft(&self, server: &str, space: Option<&str>) -> Result<(Draft, Vec<Upload>)> {
        let scoped = key(server, space)?;
        Ok((self.draft(Some(&scoped))?, self.draft_files(Some(&scoped))?))
    }
    pub fn save_peer_draft(
        &self,
        server: &str,
        space: Option<&str>,
        draft: &Draft,
        files: Option<&[Upload]>,
    ) -> Result<()> {
        self.persist_draft(Some(&key(server, space)?), draft, files, false)
    }
    pub fn submitted_peer_draft(
        &self,
        server: &str,
        space: Option<&str>,
        request: &str,
    ) -> Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let scoped = key(server, space)?;
        drafts::submitted(&tx, Some(&scoped), request)?;
        set_pref(&tx, &format!("last-submitted:draft:{scoped}"), &request)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paired_drafts_cannot_overwrite_local_or_reappear_after_send() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(dir.path()).unwrap();
        let item = Draft {
            request: agent_protocol::new_id(),
            text: "留在手机上".into(),
            ..Default::default()
        };
        db.save_peer_draft("hub", None, &item, None).unwrap();
        assert!(db.draft(None).unwrap().text.is_empty());
        assert_eq!(db.peer_draft("hub", None).unwrap().0.text, item.text);
        db.submitted_peer_draft("hub", None, &item.request).unwrap();
        db.save_peer_draft("hub", None, &item, None).unwrap();
        assert!(db.peer_draft("hub", None).unwrap().0.text.is_empty());
        let marker = "synthetic-test-device-credential";
        db.save_device_settings(&marker, false).unwrap();
        assert_eq!(
            db.device_settings::<String>().unwrap().as_deref(),
            Some(marker)
        );
        let text: String = db
            .lock()
            .unwrap()
            .query_row("select value from prefs where key=?1", [LINK_KEY], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(!text.contains(marker));
    }
}
