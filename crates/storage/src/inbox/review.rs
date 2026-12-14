//! Optional model review keeps co-occurring details in one conversation and one
//! already-used service. Recheck consent at dispatch and at completion.
use super::{Connection, Policy, Settings, Store, interests, new_id, params, rules, settings};
use agent_domain::{Invalid, inbox::suggestions};
use agent_protocol::{Choice, Prompt, Service};
use anyhow::{Result, ensure};

pub struct TopicReview {
    pub service: Service,
    pub choice: Choice,
    id: String,
    generation: i64,
    lines: Vec<(String, String)>,
}

impl TopicReview {
    pub fn prompt(&self) -> Prompt {
        let lines = self
            .lines
            .iter()
            .enumerate()
            .map(|(i, (_, text))| serde_json::json!({"line":i+1,"text":text}))
            .collect::<Vec<_>>();
        Prompt {
            message_only: true,
            instructions: suggestions::INSTRUCTIONS.into(),
            question: serde_json::Value::Array(lines).to_string(),
            ..Default::default()
        }
    }
}

pub(super) fn configure(
    db: &Connection,
    old: &mut Settings,
    next: &Policy,
    now: i64,
) -> Result<()> {
    if let Some(worker) = &next.topic_model {
        ensure!(
            crate::settings::service_at(db, &worker.service)?
                .is_some_and(
                    |(s, _)| s.api.is_model() && s.models.iter().any(|m| m.id == worker.model)
                ),
            Invalid("请选择用于发现话题的已接入模型。")
        );
    }
    if old.policy.topic_model != next.topic_model
        || old.policy.discovery_source != next.discovery_source
        || old.policy.discovery_history != next.discovery_history
    {
        db.execute("DELETE FROM topic_review", [])?;
        old.review_from = if next.topic_model.is_none() {
            i64::MAX
        } else if next.discovery_history {
            now - rules::INTEREST_WINDOW
        } else {
            now
        };
    }
    Ok(())
}

pub(super) fn usage(db: &Connection, now: i64) -> Result<(usize, usize)> {
    Ok(db.query_row(
        "SELECT count(*),coalesce(sum(state='failed'),0) FROM topic_batches WHERE started>?1",
        [now - rules::DAY],
        |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as usize)),
    )?)
}

// The user's own short text only. No attachment/quoted text, model responses,
// saved memories, one-turn private handoffs, archived or excluded projects.
const VISIBLE:&str=" FROM messages m JOIN assistant_spaces s ON m.space=s.id
   WHERE m.role='user' AND m.phase='complete' AND length(m.body) BETWEEN 4 AND 280
   AND coalesce(json_extract(m.details,'$.private'),0)=0
   AND coalesce(json_array_length(json_extract(m.details,'$.files')),0)=0
   AND coalesce(json_extract(m.details,'$.quote'),'')=''
   AND NOT EXISTS (SELECT 1 FROM memories k WHERE k.message=m.id)
   AND NOT EXISTS (SELECT 1 FROM memory_paused p WHERE p.space=s.id OR p.space=s.parent)
   AND EXISTS (SELECT 1 FROM messages a WHERE a.role='assistant' AND a.phase='complete'
        AND a.space=m.space AND json_extract(a.details,'$.choice.service')=?1 AND json_extract(a.details,'$.reply_to')=m.id)";

fn allowed(db: &Connection, job: &TopicReview) -> Result<bool> {
    let s = settings(db)?;
    if s.version != job.generation
        || !s.policy.discovery()
        || !s
            .policy
            .topic_model
            .as_ref()
            .is_some_and(|w| w.service == job.service.id && w.model == job.choice.model)
        || !crate::settings::service_at(db, &job.service.id)?
            .is_some_and(|(svc, _)| svc == job.service)
    {
        return Ok(false);
    }
    let sql = format!(
        "SELECT count(*){VISIBLE} AND m.id IN (SELECT anchor FROM topic_review WHERE batch=?2)"
    );
    let n: i64 = db.query_row(&sql, params![job.service.id, job.id], |r| r.get(0))?;
    Ok(n as usize == job.lines.len()
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM topic_batches WHERE id=?1 AND state='pending')",
            [&job.id],
            |r| r.get(0),
        )?)
}

impl Store {
    pub fn reserve_topic_review(&self, now: i64, manual: bool) -> Result<Option<TopicReview>> {
        self.write(|db| {
            let s = settings(db)?;
            let Some(worker) = &s.policy.topic_model else {
                return Ok(None);
            };
            if !s.policy.discovery()
                || (!manual && rules::quiet(&s.policy, now))
                || usage(db, now)?.0 >= usize::from(s.policy.model_daily)
                || super::follow::usage(db, now)?.0 >= usize::from(s.policy.daily)
            {
                return Ok(None);
            }
            let Some((service, _)) = crate::settings::service_at(db, &worker.service)? else {
                return Ok(None);
            };
            if !service.models.iter().any(|m| m.id == worker.model) {
                return Ok(None);
            }
            let sql = format!(
                "SELECT m.space,m.id,m.body,m.created{VISIBLE} AND m.created>=?2
              AND NOT EXISTS (SELECT 1 FROM topic_review t WHERE t.anchor=m.id)
              AND NOT EXISTS (SELECT 1 FROM inbox_interests i WHERE i.anchor=m.id)
              ORDER BY m.seq DESC LIMIT 512"
            );
            let mut select = db.prepare(&sql)?;
            let mut rows = select.query(params![
                service.id,
                interests::since(&s, now).max(s.review_from)
            ])?;
            let mut lines = vec![];
            let mut scope = None;
            while let Some(row) = rows.next()? {
                if !manual && rules::day(&s.policy, row.get(3)?) >= rules::day(&s.policy, now) {
                    continue;
                }
                let text = row.get::<_, String>(2)?;
                if !suggestions::eligible(&text) {
                    continue;
                }
                let space = row.get::<_, String>(0)?;
                if scope.get_or_insert_with(|| space.clone()) != &space {
                    continue;
                }
                lines.push((row.get::<_, String>(1)?, text));
                if lines.len() == 12 {
                    break;
                }
            }
            if lines.is_empty() {
                return Ok(None);
            }
            let id = new_id();
            db.execute(
                "DELETE FROM topic_batches WHERE started<?1",
                [now - rules::INTEREST_WINDOW],
            )?;
            db.execute(
                "INSERT INTO topic_batches VALUES(?1,?2,'pending')",
                params![id, now],
            )?;
            for (anchor, _) in &lines {
                db.execute(
                    "INSERT INTO topic_review VALUES(?1,?2)",
                    params![anchor, id],
                )?;
            }
            let choice = Choice {
                service: worker.service.clone(),
                model: worker.model.clone(),
                ..Default::default()
            };
            Ok(Some(TopicReview {
                id,
                service,
                choice,
                generation: s.version,
                lines,
            }))
        })
    }
    pub fn can_review_topics(&self, job: &TopicReview) -> Result<bool> {
        allowed(&*self.lock()?, job)
    }
    pub fn finish_topic_review(&self, job: &TopicReview, result: Option<&str>) -> Result<()> {
        let input = job
            .lines
            .iter()
            .map(|(key, text)| (key.as_str(), text.as_str()))
            .collect::<Vec<_>>();
        let selected = result.and_then(|s| suggestions::select(&input, s));
        self.write(|db| {
            let consent = allowed(db, job)?;
            let state = if !consent {
                "discarded"
            } else if selected.is_some() {
                "complete"
            } else {
                "failed"
            };
            let n = db.execute(
                "UPDATE topic_batches SET state=?2 WHERE id=?1 AND state='pending'",
                params![job.id, state],
            )?;
            if n == 1
                && consent
                && let Some(items) = selected
            {
                for (anchor, term) in items {
                    db.execute(
                        "INSERT OR IGNORE INTO topic_proposals VALUES(?1,?2)",
                        params![anchor, term],
                    )?;
                }
            }
            Ok(())
        })
    }
}
