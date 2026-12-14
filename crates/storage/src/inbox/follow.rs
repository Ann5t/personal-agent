//! Follow previously reviewed terms, or a locally extracted public name only
//! when a separate destination has explicitly been enabled for that purpose.
use super::{
    Connection, Details, Result, Settings, Store, interests, new_id, now_ms, params, rules,
    settings, web,
};
use agent_domain::{Invalid, digest};
use agent_protocol::{Citation, Service, WebMode};
use anyhow::ensure;
use std::collections::{BTreeSet, HashMap, HashSet};

pub struct FollowUp {
    pub service: Service,
    pub terms: String,
    offset_minutes: i32,
    day: Option<agent_protocol::SearchDay>,
    id: String,
    anchor: String,
    generation: i64,
    started: i64,
    previous: BTreeSet<String>,
    from_chat: bool,
}
pub(super) struct Topic {
    anchor: String,
    pub(super) text: String,
    from_chat: bool,
    sources: Vec<String>,
    previous: BTreeSet<String>,
}
impl FollowUp {
    pub fn query(&self) -> String {
        web::query_for_day(&self.terms, self.day.as_ref())
    }
    fn viable(&self, c: &Citation) -> bool {
        !c.url.is_empty()
            && !self.previous.contains(&rules::evidence::identity(c))
            && self.day.as_ref().is_none_or(|d| web::on_day(c, d))
            && !rules::evidence::ended(c, self.started, self.offset_minutes)
            && (self.from_chat || rules::evidence::related(&self.terms, &self.previous, c))
            && rules::viable(&c.title, &c.excerpt)
            && (!self.from_chat
                || rules::interests::matches(&self.terms, &c.title, &c.excerpt, self.started))
    }
    pub fn best_match(&self, hits: &[Citation]) -> Option<rules::evidence::Priority> {
        hits.iter()
            .filter(|c| self.viable(c))
            .map(|c| rules::evidence::priority(&self.terms, c))
            .max()
    }
}

pub(super) fn topics(db: &Connection, s: &Settings, now: i64, manual: bool) -> Result<Vec<Topic>> {
    if !s.policy.network() {
        return Ok(vec![]);
    }
    let mut stmt=db.prepare(
        "SELECT m.id,m.details,m.created FROM messages m JOIN assistant_spaces s ON m.space=s.id
         WHERE m.role='assistant' AND m.created>=?1 AND m.phase='complete'
           AND length(json_extract(m.details,'$.public_query'))>0
           AND NOT EXISTS (SELECT 1 FROM inbox_muted WHERE topic=json_extract(m.details,'$.public_query'))
         ORDER BY m.seq DESC LIMIT 80")?;
    let mut work = Vec::<Topic>::new();
    let mut same_day = HashSet::new();
    let configured = crate::settings::services(db)?;
    let available = |id: &String| {
        configured
            .iter()
            .any(|s| s.api.independent_search() && s.id == *id)
    };
    let since = if s.policy.web {
        s.web_from.max(now - rules::WINDOW)
    } else {
        i64::MAX
    };
    for row in stmt.query_map([since], |r| {
        Ok((
            r.get(0)?,
            crate::decode::<Details>(r.get(1)?)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (anchor, d, at) = row?;
        if d.choice.web != WebMode::Multiple || web::public_terms(&d.public_query).is_err() {
            continue;
        }
        let mut prior = d
            .citations
            .iter()
            .filter(|c| !c.url.is_empty())
            .map(rules::evidence::identity);
        if let Some(old) = work.iter_mut().find(|t| t.text == d.public_query) {
            old.previous.extend(prior);
            continue;
        }
        if !manual && rules::day(&s.policy, at) >= rules::day(&s.policy, now) {
            same_day.insert(d.public_query);
            continue;
        }
        if same_day.contains(&d.public_query) {
            continue;
        }
        let sources: Vec<_> = d
            .choice
            .sources
            .iter()
            .filter(|id| available(id))
            .cloned()
            .collect();
        if !sources.is_empty() {
            work.push(Topic {
                anchor,
                text: d.public_query,
                from_chat: false,
                sources,
                previous: prior.by_ref().collect(),
            });
        }
    }
    if s.policy.discovery() && available(&s.policy.discovery_source) {
        for (anchor, text) in interests::visible(db, s, now, manual)? {
            if work.iter().any(|t| t.text == text) || same_day.contains(&text) {
                continue;
            }
            work.push(Topic {
                anchor,
                text,
                from_chat: true,
                sources: vec![s.policy.discovery_source.clone()],
                previous: BTreeSet::new(),
            });
        }
    }
    Ok(work)
}
pub(super) fn usage(db: &Connection, now: i64) -> Result<(usize, usize, Option<i64>)> {
    Ok(db.query_row("SELECT count(*),coalesce(sum(state='failed'),0),max(started) FROM inbox_calls WHERE started>?1",
        [now-rules::DAY],|r|Ok((r.get::<_,i64>(0)? as usize,r.get::<_,i64>(1)? as usize,r.get(2)?)))?)
}

fn fingerprint(source: &str, text: &str) -> String {
    digest(format!("{source}\n{}", text.to_lowercase()).as_bytes())
}

// Prioritise topics that haven't had a turn, then the least recently checked
// source for each topic. Keep the most recent discussion first on ties.
fn rotate(db: &Connection, topics: &mut [Topic]) -> Result<()> {
    let mut stmt =
        db.prepare("SELECT fingerprint,max(started) FROM inbox_calls GROUP BY fingerprint")?;
    let history = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let last = |source: &String, text: &str| {
        history
            .get(&fingerprint(source, text))
            .copied()
            .unwrap_or(0)
    };
    for t in topics.iter_mut() {
        t.sources.sort_by_cached_key(|s| last(s, &t.text));
    }
    topics.sort_by_cached_key(|t| t.sources.last().map(|s| last(s, &t.text)).unwrap_or(0));
    Ok(())
}

impl Store {
    /// Daily limit is applied over a rolling 24 h as well as one claim per
    /// query/source/local date. Restarts, time zone changes and errors consume
    /// the same budget. A manual run can use today's terms and override quiet.
    pub fn reserve_inbox(&self, now: i64, manual: bool) -> Result<Vec<FollowUp>> {
        self.write(|db| {
            let s = settings(db)?;
            if !s.policy.network() || (!manual && rules::quiet(&s.policy, now)) {
                return Ok(vec![]);
            }
            let (used, _, _) = usage(db, now)?;
            let slots = (s.policy.daily as usize).saturating_sub(used).min(6);
            if slots == 0 {
                return Ok(vec![]);
            }
            db.execute(
                "DELETE FROM inbox_calls WHERE started<?1",
                [now - 35 * rules::DAY],
            )?;
            let mut pending = vec![];
            let today = rules::day(&s.policy, now);
            db.execute(
                "DELETE FROM inbox_visited WHERE observed<?1",
                [now - 35 * rules::DAY],
            )?;
            if s.policy.discovery(){
                db.execute("DELETE FROM inbox_interests WHERE anchor IN (SELECT id FROM messages WHERE created<?1)",[interests::since(&s,now)])?;
            }
            let mut topics = topics(db, &s, now, manual)?;
            rotate(db, &mut topics)?;
            // Spread the first requests across topics before adding more search engines.
            for n in 0..6 {
                for topic in &topics {
                    let Some(source) = topic.sources.get(n) else {
                        continue;
                    };
                    let Some((service, _)) = crate::settings::service_at(db, source)? else {
                        continue;
                    };
                    let fingerprint = fingerprint(source, &topic.text);
                    let id = new_id();
                    if db.execute(
                        "INSERT OR IGNORE INTO inbox_calls VALUES(?1,?2,?3,?4,'started')",
                        params![id, today, fingerprint, now],
                    )? == 1
                    {
                        pending.push(FollowUp {
                            id,
                            service,
                            terms: topic.text.clone(),
                            offset_minutes:s.policy.offset_minutes,
                            day:web::calendar(&topic.text,now,s.policy.offset_minutes)?.1,
                            from_chat:topic.from_chat,
                            anchor: topic.anchor.clone(),
                            generation: s.version,
                            started: now,
                            previous: topic.previous.clone(),
                        });
                    }
                    if pending.len() >= slots {
                        return Ok(pending);
                    }
                }
            }
            Ok(pending)
        })
    }

    pub fn can_follow(&self, request: &FollowUp) -> Result<bool> {
        let db = self.lock()?;
        allowed(&db, request)
    }

    pub fn finish_follow(
        &self,
        request: &FollowUp,
        results: std::result::Result<Vec<Citation>, String>,
    ) -> Result<bool> {
        Ok(self.deliver_follow(request, results)?.is_some())
    }

    pub fn deliver_follow(
        &self,
        request: &FollowUp,
        results: std::result::Result<Vec<Citation>, String>,
    ) -> Result<Option<super::NoticeDownload>> {
        self.write(|db| {
            let permitted = allowed(db, request)?;
            let state = if !permitted {
                "cancelled"
            } else if results.is_ok() {
                "done"
            } else {
                "failed"
            };
            let changed = db.execute(
                "UPDATE inbox_calls SET state=?1 WHERE id=?2 AND state='started'",
                params![state, request.id],
            )?;
            if changed == 0 || !permitted {
                return Ok(None);
            }
            let Ok(hits) = results else {
                return Ok(None);
            };
            let mut ranked = hits
                .into_iter()
                .filter(|c| request.viable(c))
                .collect::<Vec<_>>();
            ranked.sort_by_cached_key(|c| {
                std::cmp::Reverse(rules::evidence::priority(&request.terms, c))
            });
            let mut sent = None;
            let recent: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM notices WHERE topic=?1 AND created>?2 AND url<>'')",
                params![request.terms, request.started - rules::DAY],
                |r| r.get(0),
            )?;
            for c in ranked {
                let key = digest(format!("web:{}", rules::evidence::identity(&c)).as_bytes());
                let headline = rules::evidence::headline(&c);
                let mut fresh = true;
                for identity in std::iter::once(&key).chain(headline.iter()) {
                    let inserted = db.execute(
                        "INSERT OR IGNORE INTO inbox_visited VALUES(?1,?2)",
                        params![identity, request.started],
                    )? == 1;
                    if !inserted {
                        fresh = false;
                        db.execute(
                            "UPDATE inbox_visited SET observed=max(observed,?1) WHERE identity=?2",
                            params![request.started, identity],
                        )?;
                    }
                }
                if sent.is_some() || recent || !fresh {
                    continue;
                }
                if db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM notices WHERE identity=?1)",
                    [&key],
                    |r| r.get::<_, bool>(0),
                )? {
                    continue;
                }
                ensure!(
                    web::citation(&c.url, &c.title, &c.excerpt).is_some(),
                    Invalid("搜索结果的网址不正确。")
                );
                let id = new_id();
                db.execute(
                    "INSERT INTO notices(id,identity,anchor,topic,title,summary,url,via,created)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                    params![
                        id,
                        key,
                        request.anchor,
                        request.terms,
                        c.title,
                        c.excerpt,
                        c.url,
                        request.service.name,
                        request.started
                    ],
                )?;
                sent = Some(super::NoticeDownload {
                    id,
                    url: c.url,
                    title: c.title,
                    generation: request.generation,
                });
            }
            Ok(sent)
        })
    }
}

fn allowed(db: &Connection, request: &FollowUp) -> Result<bool> {
    let s = settings(db)?;
    if !s.policy.network() || s.version != request.generation {
        return Ok(false);
    }
    let Some((same, _)) = crate::settings::service_at(db, &request.service.id)? else {
        return Ok(false);
    };
    let since = if request.from_chat {
        if !s.policy.discovery()
            || s.policy.discovery_source != request.service.id
            || !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM follow_topics WHERE anchor=?1 AND term=?2)",
                params![request.anchor, request.terms],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(false);
        }
        interests::since(&s, now_ms())
    } else {
        if !s.policy.web {
            return Ok(false);
        }
        s.web_from.max(now_ms() - rules::WINDOW)
    };
    Ok(same==request.service && db.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages m JOIN assistant_spaces s ON s.id=m.space
          WHERE m.id=?1 AND m.created>=?2 AND NOT EXISTS(SELECT 1 FROM inbox_muted WHERE topic=?3))",
        params![request.anchor,since,request.terms],|r|r.get::<_,bool>(0))?)
}
