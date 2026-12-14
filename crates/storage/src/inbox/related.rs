use super::{Connection, Result, Settings, new_id, now_ms, params, rules};
use std::collections::BTreeSet;

struct Line {
    note: bool,
    message: String,
    work: String,
    phrases: BTreeSet<String>,
}
fn lines(db: &Connection, s: &Settings, now: i64) -> Result<Vec<Line>> {
    let mut query = db.prepare(
        "SELECT m.id,coalesce(s.parent,s.id),substr(m.body,1,420)
         FROM messages m JOIN assistant_spaces s ON m.space=s.id
         WHERE m.role='user' AND m.phase='complete' AND m.created>=?1 AND length(m.body)>=5 AND coalesce(json_extract(m.details,'$.private'),0)=0
           AND NOT EXISTS(SELECT 1 FROM memories k WHERE k.message=m.id)
         ORDER BY m.seq DESC LIMIT 80",
    )?;
    let iter = query.query_map([s.local_from.max(now - rules::WINDOW)], |r| {
        Ok(Line {
            note: false,
            message: r.get(0)?,
            work: r.get(1)?,
            phrases: rules::phrases(&r.get::<_, String>(2)?),
        })
    })?;
    let mut result = iter.collect::<rusqlite::Result<Vec<_>>>()?;
    // Personal notes are candidate matches for recent discussions, even when
    // the source fell out of the rolling conversation window. Never use them
    // to manufacture recommendations by matching two old notes.
    let mut saved = db.prepare(
        "SELECT k.message,coalesce(s.parent,s.id),k.body FROM memories k
        JOIN messages m ON m.id=k.message JOIN assistant_spaces s ON m.space=s.id
        WHERE k.personal AND k.body!='' AND k.updated>=?1
        AND NOT EXISTS(SELECT 1 FROM memory_paused p WHERE p.space=m.space)
        ORDER BY k.updated DESC LIMIT 300",
    )?;
    let since = if s.policy.history { 0 } else { s.local_from };
    let older = saved.query_map([since], |r| {
        Ok(Line {
            message: r.get(0)?,
            work: r.get(1)?,
            phrases: rules::phrases(&r.get::<_, String>(2)?),
            note: true,
        })
    })?;
    result.extend(older.collect::<rusqlite::Result<Vec<_>>>()?);
    Ok(result)
}
fn candidates(db: &Connection, first: &Line, older: &[Line], now: i64) -> Result<usize> {
    if first.note || first.phrases.is_empty() {
        return Ok(0);
    }
    let best = older
        .iter()
        .filter(|line| line.work != first.work)
        .filter_map(|line| Some((line, rules::overlap(&first.phrases, &line.phrases)?)))
        .max_by_key(|(_, topic)| topic.chars().count());
    let Some((other, topic)) = best else {
        return Ok(0);
    };
    let mut works = [first.work.as_str(), other.work.as_str()];
    works.sort_unstable();
    let identity =
        agent_domain::digest(format!("connection:{}:{}:{topic}", works[0], works[1]).as_bytes());
    let title = format!("两次讨论都提到了“{topic}”");
    let inserted = db.execute(
        "INSERT OR IGNORE INTO notices(id,identity,anchor,peer,topic,title,summary,url,via,created)
        SELECT ?1,?2,?3,?4,?5,?6,'','','本机关联',?7
        WHERE NOT EXISTS (SELECT 1 FROM inbox_muted WHERE topic=?5)",
        params![
            new_id(),
            identity,
            first.message,
            other.message,
            topic,
            title,
            now
        ],
    )?;
    Ok(inserted)
}
pub(super) fn match_new(db: &Connection, s: &Settings, message: &str) -> Result<()> {
    let now = now_ms();
    let all = lines(db, s, now)?;
    if let Some((first, older)) = all.split_first()
        && first.message == message
    {
        candidates(db, first, older, now)?;
    }
    Ok(())
}
pub(super) fn scan(db: &Connection, s: &Settings, now: i64) -> Result<()> {
    let recent = lines(db, s, now)?;
    let mut n = 0;
    for (i, line) in recent.iter().enumerate() {
        n += candidates(db, line, &recent[i + 1..], now)?;
        if n >= 3 {
            break;
        }
    }
    Ok(())
}
