//! Local suggestions are derived from their original messages. A paired client
//! receives the resulting inbox, never the service credentials or an open proxy.
mod attachments;
mod follow;
mod interests;
pub use attachments::NoticeDownload;
mod related;
mod review;
pub use follow::FollowUp;
pub use review::TopicReview;

use crate::{Store, encode, read_pref, set_pref, spaces};
use agent_domain::{Invalid, inbox as rules, web};
use agent_protocol::{
    Details, Send, Space,
    inbox::{Badge, Inbox, Notice, NoticeAction, Origin, Policy},
    new_id, now_ms,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone)]
struct Settings {
    policy: Policy,
    version: i64,
    local_from: i64,
    web_from: i64,
    #[serde(default = "disabled")]
    discovery_from: i64,
    #[serde(default = "disabled")]
    review_from: i64,
}
fn disabled() -> i64 {
    i64::MAX
}
fn settings(db: &Connection) -> Result<Settings> {
    Ok(read_pref(db, "inbox")?.unwrap_or_else(|| Settings {
        policy: Policy::initial(),
        version: 0,
        local_from: i64::MAX,
        web_from: i64::MAX,
        discovery_from: i64::MAX,
        review_from: i64::MAX,
    }))
}
pub(crate) fn local(db: &Connection) -> Result<bool> {
    Ok(settings(db)?.policy.local)
}

pub(crate) fn withdraw_anchor(db: &Connection, id: &str) -> Result<()> {
    db.execute("DELETE FROM inbox_interests WHERE anchor=?1", [id])?;
    db.execute("DELETE FROM topic_review WHERE anchor=?1", [id])?;
    db.execute("DELETE FROM notices WHERE anchor=?1 OR peer=?1", [id])?;
    let mut p = settings(db)?;
    if p.policy.network() {
        p.version += 1;
        set_pref(db, "inbox", &p)?;
    }
    Ok(())
}

fn list(db: &Connection, sql: &str) -> Result<Vec<String>> {
    let mut stmt = db.prepare(sql)?;
    Ok(stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
pub(crate) fn badge(db: &Connection, now: i64) -> Result<Badge> {
    let p = settings(db)?.policy;
    Ok(Badge {
        unread:db.query_row("SELECT count(*) FROM visible_notices WHERE archived=0 AND seen=0",[],|r|r.get::<_,i64>(0))? as usize,
        latest:db.query_row("SELECT id FROM visible_notices WHERE archived=0 AND seen=0 ORDER BY created DESC,id DESC LIMIT 1",[],|r|r.get(0)).optional()?,
        quiet:(p.local||p.network()) && rules::quiet(&p,now),
        enabled:p.local||p.network()||db.query_row("SELECT EXISTS(SELECT 1 FROM visible_notices WHERE archived=0 AND seen=0 AND via IN ('定时提醒','定时简报'))",[],|r|r.get::<_,bool>(0))?,
        excluded:list(db,"SELECT space FROM inbox_excluded")?,
    })
}
const SELECT: &str = "SELECT id,created,topic,title,summary,url,via,seen,archived,reply,
  scope,anchor,location,other,peer,related,topic IN (SELECT topic FROM inbox_muted),
  url<>'' AND EXISTS(SELECT 1 FROM messages WHERE id=visible_notices.anchor AND role='user'),
  (SELECT json_group_array(json_object('id',f.id,'name',f.name,'url',f.url,'digest',f.digest,'size',f.size,'mime',f.mime))
   FROM inbox_files f WHERE f.notice=visible_notices.id),download_issue,
      EXISTS(SELECT 1 FROM temp.notice_fetching WHERE id=visible_notices.id),brief
  FROM visible_notices";
fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Notice> {
    let mut sources = vec![Origin {
        space: r.get(10)?,
        message: r.get(11)?,
        title: r.get(12)?,
    }];
    if let Some(space) = r.get::<_, Option<String>>(13)? {
        sources.push(Origin {
            space,
            message: r.get(14)?,
            title: r.get(15)?,
        });
    }
    Ok(Notice {
        id: r.get(0)?,
        created: r.get(1)?,
        topic: r.get(2)?,
        title: r.get(3)?,
        summary: r.get(4)?,
        url: r.get(5)?,
        via: r.get(6)?,
        seen: r.get(7)?,
        archived: r.get(8)?,
        reply: r.get(9)?,
        sources,
        muted: r.get(16)?,
        from_chat: r.get(17)?,
        files: crate::decode(r.get(18)?)?,
        download_issue: r.get(19)?,
        downloading: r.get(20)?,
        brief: crate::decode(r.get(21)?)?,
    })
}
fn notice(db: &Connection, id: &str) -> Result<Notice> {
    Ok(db
        .query_row(&format!("{SELECT} WHERE id=?1"), [id], row)
        .optional()?
        .ok_or(Invalid("原讨论已归档或不再允许助手参考。"))?)
}
pub(crate) fn relate(db: &Connection, message: &str) -> Result<()> {
    let p = settings(db)?;
    if p.policy.local {
        related::match_new(db, &p, message)?;
    }
    if p.policy.discovery() {
        interests::add(db, message)?;
    }
    Ok(())
}

pub(crate) fn forget_source(db: &Connection, id: &str) -> Result<()> {
    let mut s = settings(db)?;
    if s.policy
        .topic_model
        .as_ref()
        .is_some_and(|m| m.service == id)
        || s.policy.discovery_source == id
    {
        s.version += 1;
        s.policy.topic_model = None;
        s.review_from = i64::MAX;
        db.execute("DELETE FROM topic_review", [])?;
        set_pref(db, "inbox", &s)?;
    }
    if s.policy.discovery_source == id {
        s.version += 1;
        s.policy.discovery_source.clear();
        s.policy.discovery_history = false;
        s.policy.offline_pdf &= s.policy.web;
        if !s.policy.offline_pdf {
            s.policy.offline_extra = false;
            db.execute("DELETE FROM inbox_files", [])?;
        }
        s.discovery_from = i64::MAX;
        db.execute("DELETE FROM inbox_interests", [])?;
        set_pref(db, "inbox", &s)?;
    }
    Ok(())
}

impl Store {
    /// No titles, messages, public queries or device details in a background check.
    pub fn inbox_signal(&self) -> Result<Option<String>> {
        let db = self.lock()?;
        let status = badge(&db, now_ms())?;
        Ok(if status.enabled && !status.quiet {
            status.latest
        } else {
            None
        })
    }
    pub fn inbox(&self, archived: bool, focus: Option<&str>) -> Result<Inbox> {
        self.inbox_page(archived, focus, None)
    }
    pub fn inbox_page(
        &self,
        archived: bool,
        focus: Option<&str>,
        before: Option<(i64, String)>,
    ) -> Result<Inbox> {
        let db = self.lock()?;
        let now = now_ms();
        let s = settings(&db)?;
        let mut stmt = db.prepare(&format!(
            "{SELECT} WHERE archived=?1 AND (created,id)<(?2,?3) ORDER BY created DESC,id DESC LIMIT 51"
        ))?;
        let (date, cursor) = before.unwrap_or((i64::MAX, String::new()));
        let mut notices = stmt
            .query_map(params![archived, date, cursor], row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let before = if notices.len() > 50 {
            notices.pop();
            notices.last().map(|n| (n.created, n.id.clone()))
        } else {
            None
        };
        if let Some(id) = focus
            && !notices.iter().any(|n| n.id == id)
        {
            notices.insert(0, notice(&db, id)?);
        }
        let (calls, failed, last) = follow::usage(&db, now)?;
        let (model_calls, model_failed) = review::usage(&db, now)?;
        let topics = follow::topics(&db, &s, now, true)?;
        Ok(Inbox {
            policy: s.policy,
            generation: s.version,
            topics: topics.len(),
            model_calls,
            model_failed,
            upcoming: topics.into_iter().map(|t| t.text).collect(),
            calls,
            notices,
            before,
            failed,
            last,
            muted: list(&db, "SELECT topic FROM inbox_muted ORDER BY rowid DESC")?,
        })
    }
    pub fn set_inbox(&self, policy: &Policy, generation: i64) -> Result<()> {
        rules::validate(policy)?;
        self.write(|db| {
            let mut old = settings(db)?;
            ensure!(
                old.version == generation,
                Invalid("助手设置已经变更，请重新打开后再试。")
            );
            let now = now_ms();
            review::configure(db, &mut old, policy, now)?;
            interests::configure(db, &mut old, policy, now)?;
            let start = if policy.history {
                now - rules::WINDOW
            } else {
                now
            };
            let rescan =
                policy.local && (!old.policy.local || policy.history != old.policy.history);
            if rescan {
                old.local_from = start;
            }
            if policy.web && (!old.policy.web || policy.history != old.policy.history) {
                old.web_from = start;
            }
            attachments::trim(db, policy)?;
            old.policy = policy.clone();
            old.version += 1;
            set_pref(db, "inbox", &old)?;
            if rescan && policy.history {
                related::scan(db, &old, now)?;
            }
            Ok(())
        })
    }

    pub fn allow_inbox(&self, space: &str, allow: bool) -> Result<()> {
        self.write(|db|{
            spaces::get(db,space)?;
            let changed=if allow{
                db.execute("DELETE FROM inbox_excluded WHERE space=?1",[space])?
            }else{
                db.execute("INSERT OR IGNORE INTO inbox_excluded VALUES(?1)",[space])?
            };
            if changed>0 {
                let mut s=settings(db)?;
                s.version+=1;
                set_pref(db,"inbox",&s)?;
                if !allow {
                    crate::reminders::pause_hidden(db,space)?;
                    db.execute("DELETE FROM topic_review WHERE anchor IN (SELECT m.id FROM messages m JOIN spaces s ON m.space=s.id WHERE s.id=?1 OR s.parent=?1)",[space])?;
                    db.execute("DELETE FROM inbox_interests WHERE anchor IN (SELECT m.id FROM messages m JOIN spaces s ON m.space=s.id WHERE s.id=?1 OR s.parent=?1)",[space])?;
                    db.execute("DELETE FROM notices WHERE anchor IN (SELECT m.id FROM messages m JOIN spaces s ON m.space=s.id WHERE s.id=?1 OR s.parent=?1)
                        OR peer IN (SELECT m.id FROM messages m JOIN spaces s ON m.space=s.id WHERE s.id=?1 OR s.parent=?1)",[space])?;
                }
            }
            Ok(())
        })
    }

    pub fn notice_action(&self, id: &str, action: NoticeAction) -> Result<()> {
        use NoticeAction::*;
        self.write(|db| {
            let item = notice(db, id)?;
            match action {
                Read => {
                    db.execute("UPDATE notices SET seen=1 WHERE id=?1 AND seen=0", [id])?;
                }
                Archive | Restore => {
                    db.execute(
                        "UPDATE notices SET archived=?1,seen=1 WHERE id=?2",
                        params![action == Archive, id],
                    )?;
                }
                Mute | Resume => {
                    if action == Mute {
                        db.execute(
                            "INSERT OR IGNORE INTO inbox_muted VALUES(?1)",
                            [&item.topic],
                        )?;
                        db.execute(
                            "UPDATE notices SET archived=1,seen=1 WHERE topic=?1",
                            [&item.topic],
                        )?;
                    } else {
                        db.execute("DELETE FROM inbox_muted WHERE topic=?1", [&item.topic])?;
                    }
                    let mut s = settings(db)?;
                    s.version += 1;
                    set_pref(db, "inbox", &s)?;
                }
            }
            Ok(())
        })
    }

    pub fn resume_topic(&self, topic: &str) -> Result<()> {
        self.write(|db| {
            if db.execute("DELETE FROM inbox_muted WHERE topic=?1", [topic])? > 0 {
                let mut s = settings(db)?;
                s.version += 1;
                set_pref(db, "inbox", &s)?;
            }
            Ok(())
        })
    }

    pub fn mute_topic(&self, topic: &str) -> Result<()> {
        self.write(|db| {
            let mut s = settings(db)?;
            ensure!(
                follow::topics(db, &s, now_ms(), true)?
                    .iter()
                    .any(|t| t.text == topic),
                Invalid("这个话题已经停止跟进。")
            );
            db.execute("INSERT OR IGNORE INTO inbox_muted VALUES(?1)", [topic])?;
            s.version += 1;
            set_pref(db, "inbox", &s)?;
            Ok(())
        })
    }
}

/// Caller is already in the same transaction as the new user message. There
/// is no empty chat on cancel, unavailable model, failed validation or double tap.
pub(crate) fn reply(db: &Connection, send: &Send, id: &str) -> Result<Space> {
    ensure!(
        send.space.is_none()
            && send.uploads.is_empty()
            && send.references.is_empty()
            && send.revises.is_none()
            && send.quote.is_empty()
            && send.choice.web == agent_protocol::WebMode::Off,
        Invalid("请从助手消息下直接发出第一句。")
    );
    let item = notice(db, id)?;
    ensure!(
        item.reply.is_none(),
        Invalid("已经回复过这条消息，请打开原对话继续。")
    );
    let space = spaces::create(
        db,
        agent_protocol::SpaceKind::Chat,
        &agent_domain::summary(&item.title, 32),
    )?;
    let mut details = Details {
        service_name: "助手".into(),
        ..Details::default()
    };
    let mut body = if let Some(brief) = &item.brief {
        details.citations.clone_from(&brief.links);
        format!("{}\n\n{}", item.title, item.summary)
    } else if item.url.is_empty() && item.via != "定时提醒" {
        format!("两次讨论提到了“{}”。这里仅带入共同话题。", item.topic)
    } else {
        format!("{}\n\n{}", item.title, item.summary)
    };
    if let Some(citation) = web::citation(&item.url, &item.title, &item.summary) {
        body.push_str("\n\n原文 ");
        body.push_str(&item.url);
        details.citations.push(citation);
    }
    db.execute("INSERT INTO messages(id,space,role,body,phase,created,details) VALUES(?1,?2,'assistant',?3,'complete',?4,?5)",
        params![new_id(),space.id,body,now_ms(),encode(&details)?])?;
    db.execute(
        "UPDATE notices SET reply=?1, seen=1 WHERE id=?2",
        params![space.id, id],
    )?;
    Ok(space)
}
