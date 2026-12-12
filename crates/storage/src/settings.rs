use crate::{Store, decode, encode, read_pref, set_pref};
use agent_domain::{self as rules, Invalid};
use agent_protocol::{Choice, Service, ServiceInput, new_id, now_ms};
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use zeroize::Zeroizing;

pub(crate) fn services(db: &Connection) -> Result<Vec<Service>> {
    let mut stmt = db.prepare("SELECT config FROM services ORDER BY created,rowid")?;
    let rows = stmt.query_map([], |r| decode(r.get(0)?))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn defaults(db: &Connection) -> Result<Choice> {
    Ok(read_pref(db, "defaults")?.unwrap_or_default())
}

pub(crate) fn service_at(db: &Connection, id: &str) -> Result<Option<(Service, Vec<u8>)>> {
    Ok(db
        .query_row(
            "SELECT config,secret FROM services WHERE id=?1",
            [id],
            |r| Ok((decode(r.get(0)?)?, r.get(1)?)),
        )
        .optional()?)
}

impl Store {
    pub fn configure(&self, input: ServiceInput) -> Result<Service> {
        let mut service = input.service;
        rules::service(&mut service)?;
        let new_key = input.key.map(Zeroizing::new);
        if new_key
            .as_ref()
            .is_some_and(|k| k.len() > 8192 || k.chars().any(char::is_control))
        {
            bail!(Invalid("密钥格式不正确，请重新粘贴。"))
        }
        self.write(|db| {
            let id = if service.id.is_empty() {
                new_id()
            } else {
                service.id.clone()
            };
            let prev = service_at(db, &id)?;
            if prev.is_none() && !service.id.is_empty() {
                bail!(Invalid("接入已移除，请重新添加。"));
            }
            if let Some((old, _)) = &prev
                && (old.endpoint != service.endpoint || old.api != service.api)
            {
                bail!(Invalid(
                    "如需更换服务地址或接口，请单独添加，原来的对话不会自动改用新地址。"
                ));
            }
            service.id = id.clone();
            let sealed = match new_key {
                Some(key) => self.vault.seal(&id, key.trim())?,
                None => match prev {
                    Some((old, bytes))
                        if old.endpoint == service.endpoint && old.api == service.api =>
                    {
                        bytes
                    }
                    Some((_, bytes)) if !bytes.is_empty() => {
                        bail!(Invalid("更换接口地址需要重新输入密钥。"))
                    }
                    _ => vec![],
                },
            };
            service.has_key = !sealed.is_empty();
            db.execute(
                "INSERT INTO services VALUES (?1,?2,?3,?4)
                ON CONFLICT(id) DO UPDATE SET config=excluded.config, secret=excluded.secret",
                params![id, encode(&service)?, sealed, now_ms()],
            )?;
            let global = defaults(db)?;
            if let Some(model) = service.models.first().filter(|_| global.service.is_empty()) {
                let choice = Choice {
                    service: id,
                    model: model.id.clone(),
                    ..Choice::default()
                };
                set_pref(db, "defaults", &choice)?;
            }
            Ok(service)
        })
    }

    pub fn remove_service(&self, id: &str) -> Result<()> {
        self.write(|db| {
            if db.execute("DELETE FROM services WHERE id=?1", [id])? == 0 {
                bail!(Invalid("服务已移除。"));
            }
            let defaults = defaults(db)?;
            if defaults.service == id || defaults.sources.iter().any(|src| src == id) {
                set_pref(db, "defaults", &Choice::default())?;
            }
            Ok(())
        })
    }

    pub fn set_defaults(&self, choice: &Choice) -> Result<()> {
        self.write(|db| {
            rules::check_choice(choice, &services(db)?)?;
            set_pref(db, "defaults", choice)
        })
    }

    pub fn credential(&self, service: &Service) -> Result<Zeroizing<String>> {
        let db = self.lock()?;
        let (current, sealed) = service_at(&db, &service.id)?.ok_or(Invalid("服务已移除。"))?;
        if &current != service {
            bail!(Invalid("服务配置有变动，请重新确认。"));
        }
        self.vault.open(&current.id, sealed)
    }
}
