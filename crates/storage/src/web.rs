//! Store results with the answer. Reserve a retry before making any external
//! request so simultaneous taps from two clients cannot double-charge.
use crate::{Store, decode, encode, settings};
use agent_domain::{Invalid, web};
use agent_protocol::{Citation, Details, Service, WebMode, now_ms};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

fn answer(db: &Connection, id: &str) -> Result<Details> {
    Ok(db.query_row("SELECT details FROM messages WHERE id=?1 AND phase IN ('complete','failed','interrupted') AND role='assistant'",
        [id],|r|decode(r.get(0)?)).optional()?.ok_or(Invalid("暂时不能补查，请稍后重试。"))?)
}

impl Store {
    /// Commit independently of the model stream. If the user stops the model
    /// they can still inspect the sources that had already returned.
    pub fn attach_search(&self, id: &str, details: &Details) -> Result<bool> {
        self.write(|db| {
            Ok(db.execute(
                "UPDATE messages SET details=?1 WHERE id=?2 AND phase='running'
                  AND json_extract(details,'$.progress.revision') IS ?3",
                params![
                    encode(details)?,
                    id,
                    details.progress.as_ref().map(|p| p.revision)
                ],
            )? == 1)
        })
    }

    pub fn start_retry(
        &self,
        id: &str,
        source: &str,
        attempt: u32,
    ) -> Result<(Service, String, u32)> {
        self.write(|db| {
            let mut details = answer(db, id)?;
            ensure!(
                details.choice.web == WebMode::Multiple
                    && details.choice.sources.iter().any(|s| s == source),
                Invalid("这次回答没有使用此搜索服务。")
            );
            let query = web::query_for_day(
                &web::public_terms(&details.public_query)?,
                details.search_day.as_ref(),
            );
            let item = details
                .checks
                .iter_mut()
                .find(|s| !s.native && s.source == source)
                .ok_or(Invalid("找不到原始搜索记录。"))?;
            ensure!(
                !item.error.is_empty() && item.attempt == attempt && now_ms() >= item.retry_until,
                Invalid("这项搜索已经更新，请查看最新结果。")
            );
            let (service, _) = settings::service_at(db, source)?
                .filter(|(s, _)| s.api.independent_search())
                .ok_or(Invalid("原搜索服务已移除，不会自动改用其他服务。"))?;
            item.attempt = attempt.checked_add(1).ok_or(Invalid("补查次数过多。"))?;
            let claim = item.attempt;
            item.retry_until = now_ms() + 12_000;
            item.error = "上次补查中断，无法确认是否已计费。".into();
            crate::goals::retry(db, id, &mut details)?;
            db.execute(
                "UPDATE messages SET details=?1 WHERE id=?2",
                params![encode(&details)?, id],
            )?;
            Ok((service, query, claim))
        })
    }

    pub fn complete_retry(
        &self,
        id: &str,
        service: &Service,
        claim: u32,
        result: std::result::Result<Vec<Citation>, String>,
    ) -> Result<()> {
        self.write(|db| {
            let mut details = answer(db, id)?;
            ensure!(
                details.checks.iter().any(|c| !c.native
                    && c.source == service.id
                    && c.attempt == claim
                    && c.retry_until > 0),
                Invalid("已收到更新的搜索记录。")
            );
            web::record(&mut details, service, false, result);
            db.execute(
                "UPDATE messages SET details=?1 WHERE id=?2",
                params![encode(&details)?, id],
            )?;
            Ok(())
        })
    }
}
