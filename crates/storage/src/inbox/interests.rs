//! Separate consent and lifetime for names derived from user messages.
use super::{Connection, Policy, Result, Settings, params, rules};
use agent_domain::Invalid;
use anyhow::ensure;
use rusqlite::OptionalExtension;

fn index(db: &Connection, id: &str, text: &str) -> Result<()> {
    for query in rules::interests::extract(text) {
        db.execute(
            "INSERT OR IGNORE INTO inbox_interests VALUES (?1,?2)",
            params![id, query],
        )?;
    }
    Ok(())
}

const MESSAGES: &str = "SELECT m.id,m.body FROM messages m JOIN assistant_spaces s ON s.id=m.space
    WHERE m.role='user' AND m.phase='complete' AND length(m.body) BETWEEN 2 AND 4096 AND coalesce(json_extract(m.details,'$.private'),0)=0
      AND NOT EXISTS (SELECT 1 FROM memories k WHERE k.message=m.id)";

pub(super) fn add(db: &Connection, id: &str) -> Result<()> {
    let text = db
        .query_row(&format!("{MESSAGES} AND m.id=?1"), [id], |r| {
            r.get::<_, String>(1)
        })
        .optional()?;
    if let Some(body) = text {
        index(db, id, &body)?;
    }
    Ok(())
}

pub(super) fn configure(
    db: &Connection,
    old: &mut Settings,
    policy: &Policy,
    now: i64,
) -> Result<()> {
    if policy.discovery() {
        ensure!(
            crate::settings::service_at(db, &policy.discovery_source)?
                .is_some_and(|(s, _)| s.api.independent_search()),
            Invalid("请在助手设置里选一个可用的搜索来源。")
        );
    }
    if old.policy.discovery_source == policy.discovery_source
        && old.policy.discovery_history == policy.discovery_history
    {
        return Ok(());
    }
    db.execute("DELETE FROM inbox_interests", [])?;
    old.discovery_from = if !policy.discovery() {
        i64::MAX
    } else if !policy.discovery_history {
        now
    } else {
        now - rules::INTEREST_WINDOW
    };
    if policy.discovery_history {
        // Bound a one-time scan on imported or very large archives. Never scan on ordinary page loads.
        let mut stmt = db.prepare(&format!(
            "{MESSAGES} AND m.created>=?1 ORDER BY m.seq DESC LIMIT 20000"
        ))?;
        let mut rows = stmt.query([old.discovery_from])?;
        while let Some(r) = rows.next()? {
            index(db, &r.get::<_, String>(0)?, &r.get::<_, String>(1)?)?;
        }
    }
    Ok(())
}

pub(super) fn since(s: &Settings, now: i64) -> i64 {
    s.discovery_from.max(now - rules::INTEREST_WINDOW)
}

pub(super) fn visible(
    db: &Connection,
    s: &Settings,
    now: i64,
    manual: bool,
) -> Result<Vec<(String, String)>> {
    if !s.policy.discovery() {
        return Ok(vec![]);
    }
    let mut stmt=db.prepare(
        "SELECT m.id,i.term,m.created FROM follow_topics i JOIN messages m ON m.id=i.anchor
           JOIN assistant_spaces s ON m.space=s.id
         WHERE m.role='user' AND m.created>=?1 AND NOT EXISTS(SELECT 1 FROM inbox_muted WHERE topic=i.term)
         GROUP BY i.term HAVING max(m.seq)>0 ORDER BY max(m.seq) DESC,i.term LIMIT 120"
    )?;
    let mut rows = stmt.query([since(s, now)])?;
    let mut out = vec![];
    while let Some(row) = rows.next()? {
        if manual || rules::day(&s.policy, row.get(2)?) < rules::day(&s.policy, now) {
            out.push((row.get(0)?, row.get(1)?));
        }
    }
    Ok(out)
}
