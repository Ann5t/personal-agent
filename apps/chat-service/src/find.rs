//! Search is a local explicit action. A hit points to a turn, not just to a room.
mod similar;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::SyncSender,
    },
};

const PAGE: usize = 24;
const FLANK: usize = 25;

fn preview_line(text: &str) -> &str {
    let trimmed = text.trim_start();
    let heading = trimmed.trim_start_matches('#');
    match trimmed.len() - heading.len() {
        1..=6 => heading.strip_prefix(' ').unwrap_or(trimmed),
        _ => trimmed,
    }
}

fn excerpt(text: &str, terms: &[String]) -> Option<String> {
    let lower = text.to_lowercase();
    let mut at = lower.len();
    for term in terms {
        at = at.min(lower.find(term)?);
    }
    let start = lower[..at].chars().count().saturating_sub(FLANK);
    let piece = text.chars().skip(start).take(FLANK * 3).collect::<String>();
    let after = text.chars().nth(start + FLANK * 3).is_some();
    Some(format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        piece
            .lines()
            .map(preview_line)
            .flat_map(str::split_whitespace)
            .collect::<Vec<_>>()
            .join(" "),
        if after { "…" } else { "" }
    ))
}

// Titles are listed in recency order, but a title isn't evidence that
// the last message matched. Only offer it when there is no message hit.
// Use the same visibility rule as the page scan, including retired notices.
fn has_message(
    db: &Connection,
    room: i64,
    terms: &[String],
    similar: Option<&similar::Query>,
    obsolete: &impl Fn() -> bool,
) -> Result<bool> {
    let mut stmt = db.prepare_cached(
        "SELECT t.prompt,t.reply FROM turns t WHERE t.room=?
         AND NOT EXISTS (SELECT 1 FROM source_news n JOIN discoveries d ON d.room=n.room
             WHERE n.room=t.room AND n.retired=1 AND d.initial=t.seq)
         ORDER BY t.seq",
    )?;
    let mut rows = stmt.query([room])?;
    while let Some(row) = rows.next()? {
        ensure!(!obsolete(), "replaced search");
        for col in 0..2 {
            let body = row.get_ref(col)?.as_str()?;
            let text = body.to_lowercase();
            if terms.iter().all(|term| text.contains(term))
                || similar.is_some_and(|query| query.anchor(body).is_some())
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn page(
    db: &Connection,
    phrase: &str,
    trash: bool,
    before: i64,
    related: bool,
    obsolete: impl Fn() -> bool,
) -> Result<Value> {
    let terms = phrase
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    ensure!(!terms.is_empty() && before >= 0, "invalid query");
    let fuzzy = similar::Query::new(&terms);
    let mut stmt=db.prepare("SELECT t.seq,r.id,r.title,r.project,r.folder,coalesce(p.name,''),t.prompt,t.reply,
            t.seq=r.last_seq, d.initial FROM turns t JOIN rooms r ON t.room=r.id
            LEFT JOIN projects p ON p.id=r.project LEFT JOIN discoveries d ON d.room=r.id
            WHERE (?1=0 OR t.seq<?1) AND (r.folder='trash')=?2
            AND NOT EXISTS (SELECT 1 FROM source_news n WHERE n.room=t.room AND n.retired=1 AND d.initial=t.seq)
            ORDER BY t.seq DESC")?;
    let mut rows = stmt.query(params![before, trash])?;
    let mut out = Vec::new();
    let mut next = 0;
    while let Some(row) = rows.next()? {
        ensure!(!obsolete(), "replaced search");
        let title: String = row.get(2)?;
        let fields = [
            (1, row.get_ref(6)?.as_str()?),
            (2, row.get_ref(7)?.as_str()?),
            (
                0,
                if row.get::<_, bool>(8)? {
                    title.as_str()
                } else {
                    ""
                },
            ),
        ];
        let exact = fields.iter().find_map(|(kind, body)| {
            excerpt(body, &terms).map(|preview| (*kind, preview, String::new()))
        });
        let hit = if related {
            // Additional results come after all literal pages. A turn that
            // already matched on either side must not appear twice.
            if exact.is_some() {
                continue;
            }
            fields.iter().find_map(|(kind, body)| {
                let anchor = fuzzy.as_ref()?.anchor(body)?;
                let preview = excerpt(body, std::slice::from_ref(&anchor))?;
                Some((*kind, preview, anchor))
            })
        } else {
            exact
        };
        let Some((kind, preview, anchor)) = hit else {
            continue;
        };
        if kind == 0
            && has_message(
                db,
                row.get(1)?,
                &terms,
                if related { fuzzy.as_ref() } else { None },
                &obsolete,
            )?
        {
            continue;
        }
        if out.len() == PAGE {
            next = out
                .last()
                .and_then(|v: &Value| v["seq"].as_i64())
                .unwrap_or_default();
            break;
        }
        let project: String = row.get(5)?;
        let folder: String = row.get(4)?;
        let mut origin = if project.is_empty() {
            if row.get::<_, Option<i64>>(9)?.is_some() {
                "助手".to_owned()
            } else {
                "独立对话".to_owned()
            }
        } else {
            project
        };
        if folder == "archive" {
            origin.push_str(" · 归档");
        }
        if folder == "trash" {
            origin.push_str(" · 回收站");
        }
        out.push(json!({"seq":row.get::<_,i64>(0)?,"id":row.get::<_,i64>(1)?,"title":title,"origin":origin,
             "project":row.get::<_,i64>(3)?,"folder":folder,"kind":kind,"preview":if kind==0 {""} else {&preview},"anchor":anchor}));
    }
    Ok(json!({"items":out,"next":next,"canBroaden":!related && next==0 && fuzzy.is_some()}))
}

#[derive(Default)]
pub struct Search(Arc<AtomicUsize>);
impl Search {
    pub fn cancel(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    pub fn start(
        &self,
        path: PathBuf,
        tx: SyncSender<String>,
        phrase: String,
        trash: bool,
        before: i64,
        related: bool,
    ) {
        self.cancel();
        if phrase.trim().is_empty() {
            return;
        }
        let serial = self.0.load(Ordering::Relaxed);
        let latest = self.0.clone();
        std::thread::spawn(move || {
            let stale = || latest.load(Ordering::Relaxed) != serial;
            let result = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(anyhow::Error::from)
                .and_then(|db| page(&db, &phrase, trash, before, related, stale));
            if !stale() {
                let mut answer = result.unwrap_or_else(|_| json!({"failed":true}));
                answer["event"] = "matches".into();
                answer["text"] = phrase.into();
                answer["related"] = related.into();
                answer["before"] = before.into();
                answer["trash"] = trash.into();
                let _ = tx.send(answer.to_string());
            }
        });
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    #[test]
    fn related_pages_do_not_repeat_or_expand_the_scope() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        let query = "上次说的蓝桥几点集合？";
        let first = s.begin("chat", "活动")?;
        s.finish(
            first,
            &format!("{}集合地点在蓝桥南口。", "旧".repeat(3200)),
            "complete",
        )?;
        for _ in 0..PAGE {
            let seq = s.begin("chat", "集合，蓝桥北口")?;
            s.finish(seq, "周六上午", "complete")?;
        }
        let exact = s.begin("chat", "蓝桥集合")?;
        s.finish(exact, query, "complete")?;
        let split = s.begin("chat", "蓝桥")?;
        s.finish(split, "集合", "complete")?;
        let read = |cursor, related| page(&s.db, query, false, cursor, related, || false);
        let matches = read(0, false)?;
        assert_eq!(matches["items"].as_array().unwrap().len(), 1);
        assert_eq!(matches["items"][0]["seq"], exact);
        assert_eq!(matches["canBroaden"], true);
        let a = read(0, true)?;
        let hits = a["items"].as_array().unwrap();
        assert_eq!(hits.len(), PAGE);
        assert!(
            hits.iter()
                .all(|h| h["kind"] == 1 && h["seq"].as_i64().unwrap() < exact)
        );
        let b = read(a["next"].as_i64().unwrap(), true)?;
        let oldest = &b["items"][0];
        assert_eq!(oldest["seq"], first);
        assert_eq!(oldest["kind"], 2);
        assert_eq!(oldest["anchor"], "蓝桥");
        assert!(oldest["preview"].as_str().unwrap().contains("蓝桥南口"));
        assert_eq!(b["next"], 0);
        assert_eq!(b["canBroaden"], false);
        let room = s.active;
        s.manage("move", room, "trash")?;
        assert_eq!(
            page(&s.db, query, false, 0, true, || false)?["items"],
            json!([])
        );
        assert_eq!(
            page(&s.db, query, true, 0, true, || false)?["items"][0]["id"],
            room
        );
        assert!(page(&s.db, query, true, 0, true, || true).is_err());
        Ok(())
    }
    #[test]
    fn a_matching_title_must_not_point_at_an_unrelated_later_turn() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        let first = s.begin("trip", "周六带相机到哪里集合")?;
        s.finish(first, "公园南门。", "complete")?;
        let second = s.begin("trip", "还有别的选择吗")?;
        s.finish(second, "图书馆可以寄存相机。", "complete")?;
        let latest = s.begin("trip", "下午吃什么")?;
        s.finish(latest, "一起去吃面吧。", "complete")?;
        let hits = page(&s.db, "相机", false, 0, false, || false)?;
        let ids = |result: &Value| {
            result["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| (h["seq"].as_i64().unwrap(), h["kind"].as_i64().unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&hits), vec![(second, 2), (first, 1)]);
        let related = page(
            &s.db,
            "之前聊的周六带相机到哪里集合？",
            false,
            0,
            true,
            || false,
        )?;
        assert_eq!(ids(&related), vec![(first, 1)]);
        s.manage("rename", s.active, "我的游记")?;
        let only_title = page(&s.db, "游记", false, 0, false, || false)?;
        assert_eq!(ids(&only_title), vec![(latest, 0)]);
        assert_eq!(only_title["items"][0]["preview"], "");
        Ok(())
    }
    #[test]
    fn titles_and_ordinary_hashes() {
        assert_eq!(
            excerpt("## 蓝桥\n途经 #2 号门", &["蓝桥".into()]).as_deref(),
            Some("蓝桥 途经 #2 号门")
        );
        assert_eq!(preview_line("#include <chrono>"), "#include <chrono>");
    }
    #[test]
    fn beyond_first_page_archived_and_trash() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut s = Store::open(tmp.path())?;
        let mut first = 0;
        for i in 0..61 {
            let seq = s.begin("chat", "周末记录")?;
            if i == 0 {
                first = seq;
            }
            s.finish(
                seq,
                &format!("{}第{i}次，候鸟在山顶", "春".repeat(200)),
                "complete",
            )?;
        }
        s.manage("move", s.active, "archive")?;
        let active =
            s.db.query_row("SELECT id FROM rooms", [], |r| r.get::<_, i64>(0))?;
        let mut cursor = 0;
        let mut found = vec![];
        loop {
            let results = page(&s.db, "候鸟 山顶", false, cursor, false, || false)?;
            for row in results["items"].as_array().unwrap() {
                assert!(
                    row["preview"].as_str().unwrap().contains("候鸟") && row["folder"] == "archive"
                );
                found.push(row["seq"].as_i64().unwrap());
            }
            cursor = results["next"].as_i64().unwrap();
            if cursor == 0 {
                break;
            }
        }
        // The result can be very old. The initial window stays near it,
        // and every following record can still be reached in sequence.
        s.navigate(active)?;
        let window = s.window_after(first, 14)?;
        let near = s.read_window(30, window)?;
        assert_eq!(near.len(), 15);
        assert_eq!(near[0]["seq"], first);
        let next = s.window_after(window, 30)?;
        assert!(next > window);
        assert_eq!(s.read_window(60, next)?.len(), 45);
        assert_eq!(s.window_after(next, 30)?, 0);
        assert_eq!(s.read_window(90, 0)?.len(), 61);
        assert_eq!(found.len(), 61);
        assert_eq!(found.last(), Some(&first));
        s.manage("move", active, "trash")?;
        assert_eq!(
            page(&s.db, "山顶", false, 0, false, || false)?["items"],
            json!([])
        );
        assert_eq!(
            page(&s.db, "山顶", true, 0, false, || false)?["items"][0]["id"],
            active
        );
        assert!(page(&s.db, "山顶", true, 0, false, || true).is_err());
        Ok(())
    }
}
