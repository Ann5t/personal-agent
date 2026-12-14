//! The model gets a few passages, not the project's most recent files.
//! For large projects use a connection-local, contentless FTS index. It is
//! disposable, never in a backup, and cannot grant access to a file.
use crate::documents;
use agent_protocol::Document;
use anyhow::Result;
use rusqlite::{Connection, params};
use std::collections::HashSet;

const SMALL: usize = 48;

// Overlapping pairs preserve two-character Chinese terms. A single alphanumeric
// pair is a *candidate*, not a match; ranking below still checks the real text.
fn pairs(text: &str) -> impl Iterator<Item = [char; 2]> + '_ {
    let mut previous = None;
    text.chars()
        .flat_map(char::to_lowercase)
        .filter_map(move |ch| {
            if !ch.is_alphanumeric() {
                previous = None;
                return None;
            }
            previous.replace(ch).map(|a| [a, ch])
        })
}

fn prepare(db: &Connection, project: &str, query: &str) -> Result<HashSet<i64>> {
    db.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS material_keys(
           key INTEGER PRIMARY KEY, id TEXT NOT NULL, version INTEGER NOT NULL
         );
         CREATE VIRTUAL TABLE IF NOT EXISTS temp.material_terms USING fts5(
           terms, content='', contentless_delete=1, detail=none, tokenize='ascii'
         );",
    )?;
    // Row numbers can be reused after a purge. Check the immutable file ID
    // and version, and stop retaining terms once a document leaves the scope.
    db.execute(
        "DELETE FROM material_terms WHERE rowid IN (
           SELECT k.key FROM material_keys k WHERE NOT EXISTS(
             SELECT 1 FROM documents d JOIN spaces s ON s.id=d.space
              WHERE d.rowid=k.key AND d.id=k.id AND d.version=k.version AND d.shared=1
                AND d.removed IS NULL AND s.removed IS NULL
           )
         )",
        [],
    )?;
    db.execute(
        "DELETE FROM material_keys WHERE key NOT IN (SELECT rowid FROM material_terms)",
        [],
    )?;
    let mut missing = db.prepare(
        "SELECT d.rowid,d.id,d.version,r.extracted FROM documents d
           JOIN revisions r ON r.document=d.id AND r.version=d.version
          WHERE d.space=?1 AND d.shared=1 AND d.removed IS NULL AND r.extracted<>''
            AND NOT EXISTS(SELECT 1 FROM material_keys k WHERE k.key=d.rowid)",
    )?;
    let mut new = missing.query([project])?;
    let mut keys = db.prepare("INSERT INTO material_keys VALUES (?1,?2,?3)")?;
    let mut index = db.prepare("INSERT INTO material_terms(rowid,terms) VALUES(?1,?2)")?;
    let mut terms = String::new();
    while let Some(row) = new.next()? {
        let key = row.get::<_, i64>(0)?;
        let text = row.get_ref(3)?.as_str()?;
        terms.clear();
        for [a, b] in pairs(text) {
            terms.push(a);
            terms.push(b);
            terms.push(' ');
        }
        index.execute(params![key, terms])?;
        keys.execute(params![
            key,
            row.get_ref(1)?.as_str()?,
            row.get::<_, i64>(2)?
        ])?;
    }
    let search = pairs(query)
        .take(160)
        .map(|[a, b]| format!("\"{a}{b}\""))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(" OR ");
    if search.is_empty() {
        return Ok(HashSet::new());
    }
    let mut hits = db.prepare(
        "SELECT t.rowid FROM material_terms t JOIN documents d ON d.rowid=t.rowid
         WHERE material_terms MATCH ?1 AND d.space=?2 AND d.shared=1 AND d.removed IS NULL",
    )?;
    Ok(hits
        .query_map(params![search, project], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn suggest(
    db: &Connection,
    project: &str,
    query: &str,
    selected: &mut Vec<Document>,
    targeted: bool,
) -> Result<()> {
    let q = query.to_lowercase();
    let explicitly_requested = super::wants_project(&q);
    let wants_notes = super::any(
        &q,
        &[
            "项目笔记",
            "之前的决定",
            "之前定的",
            "上次定的",
            "之前的笔记",
            "我的笔记",
        ],
    );
    let generic = super::any(
        &q,
        &[
            "项目资料",
            "项目文件",
            "刚上传",
            "参考资料",
            "已上传",
            "这份文档",
            "project files",
        ],
    );
    let fallback = generic || (selected.is_empty() && targeted && super::mentions_material(&q));
    let titles_only = !selected.is_empty() && !explicitly_requested;
    let has_image = selected.iter().any(|d| d.mime.starts_with("image/"));
    let count = db.query_row(
        "SELECT count(*) FROM documents WHERE space=?1 AND shared=1 AND removed IS NULL",
        [project],
        |r| r.get::<_, i64>(0),
    )?;
    let indexed = if titles_only || count <= SMALL as i64 {
        None
    } else {
        Some(prepare(db, project, &q)?)
    };
    // Never treat an index row as permission. Fetch the eligible titles and
    // current version again inside this very same transaction.
    let mut stmt = db.prepare(
        "SELECT d.rowid,d.id,d.name,r.mime,n.message IS NOT NULL FROM documents d
          JOIN revisions r ON r.document=d.id AND r.version=d.version
          LEFT JOIN project_notes n ON n.document=d.id
         WHERE d.space=?1 AND d.shared=1 AND d.removed IS NULL
         ORDER BY d.updated DESC,d.rowid DESC",
    )?;
    let mut body=db.prepare(
        "SELECT r.extracted FROM documents d JOIN revisions r ON r.document=d.id AND r.version=d.version
         WHERE d.id=?1 AND d.shared=1 AND d.removed IS NULL",
    )?;
    let mut files = stmt.query([project])?;
    let mut ranked = vec![];
    let mut seen = 0;
    while let Some(row) = files.next()? {
        let key = row.get::<_, i64>(0)?;
        let id = row.get_ref(1)?.as_str()?;
        let name = row.get_ref(2)?.as_str()?;
        let mime = row.get_ref(3)?.as_str()?;
        if selected.iter().any(|d| d.id == id) || !super::accepts(query, name, mime) {
            continue;
        }
        let exact = q.contains(&name.to_lowercase());
        let title = name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(name);
        let by_title =
            !has_image && title.chars().count() >= 3 && q.contains(&title.to_lowercase());
        if titles_only && !exact && !by_title {
            continue;
        }
        let note = row.get::<_, bool>(4)? && wants_notes;
        let title_points = agent_domain::relevance(query, name, "");
        let score = if !titles_only
            && (seen < SMALL || indexed.as_ref().is_some_and(|m| m.contains(&key)))
        {
            body.query_row([id], |r| {
                Ok(agent_domain::relevance(
                    query,
                    name,
                    &r.get::<_, String>(0)?,
                ))
            })?
        } else {
            title_points
        };
        seen += 1;
        let score = score + if note { 30 } else { 0 };
        if exact || by_title || score >= 4 || fallback {
            ranked.push((id.to_string(), exact, by_title, score))
        }
    }
    ranked.sort_by_key(|(_, exact, title, score)| std::cmp::Reverse((*exact, *title, *score)));
    if let Some((_, exact, title, best)) = ranked.first().cloned() {
        // A request mentioning the project does not mean "pad with three
        // unrelated files". Preserve multiple real matches for comparisons.
        let limit = if exact {
            12
        } else if !generic && best == 0 {
            1
        } else {
            3
        };
        for (id, full, stem, score) in ranked.into_iter().take(limit) {
            if (exact && !full)
                || (!exact && title && !stem)
                || (!exact && !title && best >= 4 && score < 4)
            {
                break;
            }
            selected.push(documents::doc(db, &id, None)?);
        }
    }
    Ok(())
}
