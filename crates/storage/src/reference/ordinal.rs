//! Resolve ordinals against the upload order, not the order in which an
//! assistant happened to cite the same files. Deleted slots must not collapse.
use super::{Focus, Kind, any, decode, documents, kind, matches_type, relative_page};
use agent_protocol::Citation;
use anyhow::Result;
use rusqlite::{Connection, params};

const NUMBERS: [&str; 12] = [
    "一", "二", "三", "四", "五", "六", "七", "八", "九", "十", "十一", "十二",
];
const ENGLISH: [&str; 12] = [
    "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth",
    "eleventh", "twelfth",
];

fn read_number(s: &str) -> Option<(usize, &str)> {
    let digits = s.trim_start();
    let end = digits
        .find(|c: char| !c.is_ascii_digit() && !"一二三四五六七八九十".contains(c))
        .unwrap_or(digits.len());
    let (number, rest) = digits.split_at(end);
    let position = NUMBERS
        .iter()
        .position(|n| *n == number)
        .or_else(|| number.parse::<usize>().ok()?.checked_sub(1))?;
    Some((position, rest.trim_start()))
}

#[derive(Default)]
struct Request {
    indices: Vec<usize>,
    photos: bool,
}

impl Request {
    fn parse(q: &str) -> Self {
        let mut request = Request::default();
        let embedded = any(
            q,
            &[
                "第几页",
                "pdf",
                "讲义",
                "教材",
                "报告中",
                "书中",
                "书里",
                "论文里",
                "课本",
                "文档里的",
                "插图",
                "幻灯片",
                "ppt",
            ],
        ) || !agent_domain::page_requests(q).is_empty();
        let mut add = |index, photos, head: &str| {
            if photos && embedded {
                return;
            }
            let head = head.trim_end();
            if [
                "不看",
                "别看",
                "不要看",
                "忽略",
                "不要用",
                "排除",
                "跳过",
                "不用",
                "不是",
                "不要",
                "除了",
                "ignore",
                "not",
            ]
            .iter()
            .any(|term| head.ends_with(term))
            {
                return;
            }
            if !request.indices.contains(&index) && request.indices.len() < 12 {
                request.indices.push(index)
            }
            request.photos |= photos;
        };
        for (i, ch) in q.match_indices(['第', '图']) {
            let rest = &q[i + ch.len()..];
            let Some((index, tail)) = read_number(rest) else {
                continue;
            };
            if ch == "图" {
                // E.g. “地图一共有几条线” and “这张图一眼就能看出” are not ordinals.
                if q[..i].ends_with('地')
                    || ["共", "眼", "样", "起", "半", "下", "直"]
                        .iter()
                        .any(|s| tail.starts_with(s))
                {
                    continue;
                }
                add(index, true, &q[..i]);
            } else if tail.starts_with('张') || tail.starts_with("幅图") {
                add(index, true, &q[..i]);
            } else if tail.starts_with('份')
                || tail.starts_with("个文件")
                || tail.starts_with("个附件")
            {
                add(index, false, &q[..i]);
            }
        }
        for (i, word) in q.match_indices(" ") {
            let before = &q[..i];
            let Some(token) = before.split_whitespace().next_back() else {
                continue;
            };
            let Some(index) = ENGLISH.iter().position(|e| e == &token) else {
                continue;
            };
            let rest = q[i + word.len()..].trim_start();
            let photo = ["picture", "photo", "image", "screenshot"]
                .iter()
                .any(|w| rest.starts_with(w));
            if photo
                || ["file", "attachment", "upload", "document", "spreadsheet"]
                    .iter()
                    .any(|w| rest.starts_with(w))
            {
                add(
                    index,
                    photo,
                    &before[..before.trim_end().len() - token.len()],
                );
            }
        }
        request
    }
}

pub(super) fn photos(q: &str) -> bool {
    if !q.contains(['第', '图', ' ']) {
        return false;
    }
    Request::parse(q).photos
}

pub(super) fn select(
    db: &Connection,
    space: &str,
    q: &str,
    parent: Option<&str>,
    before: i64,
) -> Result<Option<Focus>> {
    let request = Request::parse(q);
    if request.indices.is_empty() {
        return Ok(None);
    }
    let category = if request.photos {
        Some(Kind::Picture)
    } else {
        matches_type(q)
    };
    // Read the immutable name from the upload itself for removed entries.
    // A missing join is *only* an unavailable position, never permission to read it.
    let mut stmt = db.prepare(
        "SELECT f.seq,f.ref,d.name,r.mime,r.version IS NOT NULL
           FROM conversation_files f
           LEFT JOIN documents d ON d.id=json_extract(f.ref,'$.id')
              AND d.removed IS NULL AND (d.space=?1 OR (d.space=?3 AND d.shared=1))
           LEFT JOIN revisions r ON r.document=d.id AND r.version=json_extract(f.ref,'$.version')
          WHERE f.space=?1 AND f.origin='upload' AND f.seq<?2
          ORDER BY f.seq, f.batch, f.ordinal",
    )?;
    let mut rows = stmt.query(params![space, before, parent])?;
    let mut first = Vec::new();
    let mut last = Vec::new();
    let mut previous = None;
    while let Some(row) = rows.next()? {
        let c: Citation = decode(row.get(1)?)?;
        let name = row.get_ref(2)?.as_str_or_null()?.unwrap_or(&c.title);
        if !name.is_empty() && q.contains(&name.to_lowercase()) {
            return Ok(None);
        }
        let mime = row.get_ref(3)?.as_str_or_null()?.unwrap_or("");
        if category.is_some() && category != kind(name, mime) {
            continue;
        }
        let seq = row.get::<_, i64>(0)?;
        if previous.replace(seq) != Some(seq) {
            last.clear()
        }
        let file = row.get::<_, bool>(4)?.then_some(c);
        if first.len() < 12 {
            first.push(file.clone())
        }
        if last.len() < 12 {
            last.push(file)
        }
    }
    if first.is_empty() {
        return Ok(None);
    }
    // The most recent multi-file message defines its own list. If the user sent
    // them one at a time, count from the first upload instead.
    let group = if last.len() > 1 && !any(q, &["最初", "最早", "从头", "整个对话", "first ever"])
    {
        last
    } else {
        first
    };
    let mut result = Focus {
        files: vec![],
        targeted: true,
        missing: false,
    };
    for index in request.indices {
        let Some(Some(c)) = group.get(index) else {
            result.missing = true;
            continue;
        };
        let doc = documents::doc(db, &c.id, Some(c.version))?;
        result.files.push((doc, relative_page(q, c)));
    }
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinals_disambiguate_photos_and_document_figures() {
        assert_eq!(Request::parse("对比图一和图 3").indices, vec![0, 2]);
        assert_eq!(Request::parse("图二，不要看图一").indices, vec![1]);
        assert_eq!(Request::parse("只读第 2 个附件").indices, vec![1]);
        assert_eq!(
            Request::parse("second photo, first photo").indices,
            vec![1, 0]
        );
        assert_eq!(Request::parse("第十一张").indices, vec![10]);
        assert!(!photos("教材第 6 页图二是什么意思？"));
        assert!(!photos("这份pdf里的图二"));
        assert!(!photos("这张图一共几个点？"));
    }
}
