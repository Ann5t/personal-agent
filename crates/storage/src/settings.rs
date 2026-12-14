use crate::{Store, decode, encode, read_pref, set_pref};
use agent_domain::{self as rules, Invalid};
use agent_protocol::{Api, Choice, Service, ServiceInput, new_id, now_ms};
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use zeroize::Zeroizing;

pub(crate) fn services(db: &Connection) -> Result<Vec<Service>> {
    let mut stmt = db.prepare("SELECT config FROM services ORDER BY created,rowid")?;
    let rows = stmt.query_map([], |row| decode::<Service>(row.get(0)?))?;
    let mut services = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    services.retain(|s| rules::check_provider(s.api, &s.endpoint).is_ok());
    for service in &mut services {
        if service.api == Api::Deepseek
            && matches!(
                service.endpoint.trim_end_matches('/'),
                "https://api.deepseek.com" | "https://api.deepseek.com/v1"
            )
        {
            for model in service
                .models
                .iter_mut()
                .filter(|m| m.id == "deepseek-flash")
            {
                model.images = true;
            }
        }
    }
    Ok(services)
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
        if input.service.api == Api::Chatgpt {
            bail!(rules::USE_CHATGPT)
        }
        self.persist_provider(input, false)
    }

    // Only the verified OAuth exchange can call this. No command accepts a
    // serialized grant or opaque bearer from a client.
    pub fn save_chatgpt(&self, service: Service, grant: String) -> Result<Service> {
        if service.api != Api::Chatgpt || service.endpoint != rules::CHATGPT_API || grant.is_empty()
        {
            bail!(rules::USE_CHATGPT)
        }
        self.persist_provider(
            ServiceInput {
                service,
                key: Some(grant),
            },
            true,
        )
    }

    fn persist_provider(&self, input: ServiceInput, plan: bool) -> Result<Service> {
        let mut service = input.service;
        rules::service(&mut service)?;
        let new_key = input.key.map(Zeroizing::new);
        if new_key.as_ref().is_some_and(|k| {
            k.len() > (if plan { 131072 } else { 8192 }) || k.chars().any(char::is_control)
        }) {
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
                && !rules::same_credentials(old, &service)
            {
                bail!(Invalid(
                    "如需更换服务地址或接口，请单独添加，原来的对话不会自动改用新地址。"
                ));
            }
            service.id = id.clone();
            if prev.as_ref().is_some_and(|(old,_)|new_key.is_some() || *old!=service){
                crate::reminders::pause_service(db,&id)?;
                crate::runs::readout::revoke(db,Some(&id))?;
            }
            let label = if plan {
                format!("chatgpt:{id}")
            } else {
                id.clone()
            };
            // A newly entered key may identify a different account, even at
            // the same endpoint. Automatic refresh uses its own token path.
            if new_key.is_some() && prev.is_some(){
                crate::goals::revoke_service(db,&id)?;
                crate::inbox::forget_source(db,&id)?;
                db.execute("UPDATE spaces SET revision=revision+1 WHERE id IN (SELECT space FROM service_access WHERE service=?1)",[&id])?;
                db.execute("DELETE FROM service_access WHERE service=?1",[&id])?;
            }
            let sealed = match new_key {
                Some(key) => self.vault.seal(&label, key.trim())?,
                None => prev.map(|(_, bytes)| bytes).unwrap_or_default(),
            };
            service.has_key = !sealed.is_empty();
            db.execute(
                "INSERT INTO services VALUES (?1,?2,?3,?4)
                ON CONFLICT(id) DO UPDATE SET config=excluded.config, secret=excluded.secret",
                params![id, encode(&service)?, sealed, now_ms()],
            )?;
            let global = defaults(db)?;
            let configured =
                !global.service.is_empty() && services(db)?.iter().any(|s| s.id == global.service);
            if !configured && let Some(model) = service.models.first() {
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
        self.forget_service(id, false)
    }
    pub fn forget_chatgpt(&self, id: &str) -> Result<()> {
        self.forget_service(id, true)
    }
    fn forget_service(&self, id: &str, plan: bool) -> Result<()> {
        self.write(|db| {
            if let Some((service, _)) = service_at(db, id)?
                && (service.api == Api::Chatgpt) != plan
            {
                bail!(Invalid("请在 ChatGPT 登录页退出账号。"))
            }
            if db.execute("DELETE FROM services WHERE id=?1", [id])? == 0 {
                bail!(Invalid("服务已移除。"));
            }
            crate::goals::revoke_service(db, id)?;
            crate::runs::readout::revoke(db, Some(id))?;
            crate::reminders::pause_service(db, id)?;
            crate::inbox::forget_source(db, id)?;
            let defaults = defaults(db)?;
            if defaults.service == id {
                set_pref(db, "defaults", &Choice::default())?;
            } else if defaults.sources.iter().any(|src| src == id) {
                set_pref(
                    db,
                    "defaults",
                    &Choice {
                        web: agent_protocol::WebMode::Off,
                        sources: vec![],
                        ..defaults
                    },
                )?;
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
        if service.api == Api::Chatgpt || rules::openai_endpoint(&service.endpoint) {
            bail!(rules::USE_CHATGPT)
        }
        let db = self.lock()?;
        let (current, sealed) = service_at(&db, &service.id)?.ok_or(Invalid("服务已移除。"))?;
        if &current != service {
            bail!(Invalid("服务配置有变动，请重新确认。"));
        }
        self.vault.open(&current.id, sealed)
    }

    pub fn chatgpt_grant(&self, id: &str) -> Result<(Service, Zeroizing<String>)> {
        let db = self.lock()?;
        let (service, sealed) = service_at(&db, id)?.ok_or(Invalid("ChatGPT 登录已移除。"))?;
        if service.api != Api::Chatgpt || service.endpoint != rules::CHATGPT_API {
            bail!(rules::USE_CHATGPT)
        }
        let raw = self.vault.open(&format!("chatgpt:{id}"), sealed)?;
        Ok((service, raw))
    }

    pub fn chatgpt_host(&self) -> Result<String> {
        self.write(|db| {
            if let Some(id) = read_pref::<String>(db, "chatgpt.host")? {
                return Ok(id);
            }
            let id = format!("urn:uuid:{}", new_id());
            set_pref(db, "chatgpt.host", &id)?;
            Ok(id)
        })
    }
}
