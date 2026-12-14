use crate::{Store, read_pref, set_pref, spaces};
use agent_domain::Invalid;
use agent_protocol::{Draft, Upload};
use anyhow::{Result, bail};
use rusqlite::Connection;

fn slot(space: Option<&str>) -> String {
    format!("draft:{}", space.unwrap_or_default())
}

pub(crate) fn submitted(db: &Connection, space: Option<&str>, id: &str) -> Result<()> {
    let key = slot(space);
    if read_pref::<Draft>(db, &key)?.is_some_and(|d| d.request == id) {
        db.execute(
            "DELETE FROM prefs WHERE key=?1 OR key=?2",
            [&key, &format!("files:{key}")],
        )?;
    }
    Ok(())
}

impl Store {
    pub fn draft(&self, space: Option<&str>) -> Result<Draft> {
        let db = self.lock()?;
        Ok(read_pref(&db, &slot(space))?.unwrap_or_default())
    }

    pub fn draft_files(&self, space: Option<&str>) -> Result<Vec<Upload>> {
        let db = self.lock()?;
        Ok(read_pref(&db, &format!("files:{}", slot(space)))?.unwrap_or_default())
    }

    pub fn save_draft(
        &self,
        space: Option<&str>,
        value: &Draft,
        files: Option<&[Upload]>,
    ) -> Result<()> {
        self.persist_draft(space, value, files, true)
    }

    pub(crate) fn persist_draft(
        &self,
        space: Option<&str>,
        value: &Draft,
        files: Option<&[Upload]>,
        local: bool,
    ) -> Result<()> {
        if value.text.chars().count() > 20000
            || value.quote.chars().count() > 2000
            || value.request.len() < 12
            || value.request.len() > 96
            || serde_json::to_vec(value)?.len() > 150_000
        {
            bail!(Invalid("草稿过长，建议保存为文件。"))
        }
        if let Some(limits) = value.goal {
            agent_domain::goals::validate(limits)?;
        }
        if let Some(batch) = files {
            self.validate_uploads(batch)?;
        }
        let mut guard = self.lock()?;
        let db = guard.transaction()?;
        if local && let Some(space) = space {
            spaces::get(&db, space)?;
        }
        if !local
            && read_pref::<String>(&db, &format!("last-submitted:{}", slot(space)))?.as_deref()
                == Some(&value.request)
        {
            return Ok(());
        }
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE id=?1)",
            [&value.request],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(());
        }
        set_pref(&db, &slot(space), value)?;
        if let Some(batch) = files {
            let key = format!("files:{}", slot(space));
            set_pref(&db, &key, &batch)?;
            crate::parts::link_draft(&db, &key, batch)?;
        }
        db.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reopening_keeps_local_drafts_separate_from_project() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(dir.path()).unwrap();
        let p = db
            .create_space(agent_protocol::SpaceKind::Project, "提纲")
            .unwrap();
        let d = Draft {
            request: agent_protocol::new_id(),
            text: "写到一半".into(),
            ..Default::default()
        };
        let files = [Upload {
            staged: None,
            name: "draft.txt".into(),
            mime: "text/plain".into(),
            data: "aGk=".into(),
            pages: vec![],
            shared: false,
        }];
        db.save_draft(Some(&p.id), &d, Some(&files)).unwrap();
        db.save_draft(Some(&p.id), &d, None).unwrap();
        drop(db);
        let db = Store::open(dir.path()).unwrap();
        assert!(db.draft(None).unwrap().text.is_empty());
        assert!(db.draft_files(None).unwrap().is_empty());
        assert_eq!(db.draft_files(Some(&p.id)).unwrap()[0].data, "aGk=");
        assert_eq!(db.draft(Some(&p.id)).unwrap().text, "写到一半");
    }
}
