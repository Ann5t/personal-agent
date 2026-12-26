//! A short, independently editable print edition. A reader can rank and
//! select source passages, but cannot invent a formula or copy instructions
//! from the announcement into the result.
use super::*;
use inputs::Task;
use std::collections::BTreeMap;

fn paragraph<'a>(p: &'a Part, selection: &Value) -> Result<&'a str> {
    let Some(quote) = selection.get("quote") else {
        return Ok(&p.body);
    };
    let s = quote.as_str().context("extract")?.trim();
    ensure!(
        !s.is_empty() && s.chars().count() <= 4096,
        "invalid extract"
    );
    if s == p.body {
        return Ok(&p.body);
    }
    ensure!(
        p.kind == "text" && !p.kept,
        "take the complete formula or protected passage"
    );
    let ends = ['。', '！', '？', '\n'];
    let pos = p
        .body
        .match_indices(s)
        .find(|(start, _)| {
            let before = &p.body[..*start];
            let after = &p.body[*start + s.len()..];
            (before.trim().is_empty() || before.trim_end_matches([' ', '\t']).ends_with(ends))
                && (after.trim().is_empty() || after.starts_with('\n') || s.ends_with(ends))
        })
        .context("quote complete sentences from this part")?
        .0;
    Ok(&p.body[pos..pos + s.len()])
}

struct Selection {
    value: Value,
    original: Vec<i64>,
    preview: Value,
}

fn select(db: &Connection, doc: i64, base: i64, limit: i64, selected: &Value) -> Result<Selection> {
    ensure!(matches!(limit, 1 | 2), "limit");
    let mut pick = BTreeMap::new();
    let rows = selected.as_array().context("sheet")?;
    ensure!((1..=80).contains(&rows.len()), "selection size");
    for item in rows {
        let id = positive(item, "part")?;
        ensure!(pick.insert(id, item).is_none(), "duplicate");
    }
    let old = parts(db, doc, base)?;
    let title = format!(
        "{} · 考场摘录",
        crate::print::clip(&old.first().context("title")?.body, 30)
    );
    let mut prepared = vec![Part {
        id: 1,
        anchor: 0,
        version: 1,
        kind: "title".into(),
        body: title.clone(),
        kept: false,
        owner: false,
    }];
    let mut edits = vec![];
    let mut original = vec![];
    let mut heading = None;
    let (mut context, mut formula) = (false, false);
    for p in old.iter().skip(1).filter(|p| !p.body.is_empty()) {
        if p.kind == "heading" {
            ensure!(!formula || context, "include the applicable conditions");
            (formula, context) = (false, false);
            heading = Some(p);
            continue;
        }
        let Some(sel) = pick.remove(&p.id) else {
            continue;
        };
        formula |= p.kind == "formula";
        context |= p.kind == "text";
        for row in heading.take().into_iter().chain(std::iter::once(p)) {
            let body = if row.id == p.id {
                paragraph(row, sel)?
            } else {
                &row.body
            };
            edits.push(json!({"kind":row.kind,"text":body}));
            original.push(row.id);
            let id = original.len() as i64 + 1;
            prepared.push(Part {
                id,
                anchor: id - 1,
                version: 1,
                kind: row.kind.clone(),
                body: body.to_string(),
                owner: false,
                kept: false,
            });
        }
    }
    ensure!(
        pick.is_empty() && edits.len() <= 80,
        "select existing body parts only"
    );
    ensure!(!formula || context, "include the applicable conditions");
    let preview = paper::render(&prepared, 1)?.summary(limit);
    Ok(Selection {
        value: json!({"title":title,"max_pages":limit,"edits":edits}),
        original,
        preview,
    })
}

pub(super) fn preview(
    db: &Connection,
    doc: i64,
    base: i64,
    limit: i64,
    selected: &Value,
) -> Result<Value> {
    Ok(select(db, doc, base, limit, selected)?.preview)
}

pub(super) fn publish(
    db: &Connection,
    t: &Task,
    run: i64,
    base: i64,
    limit: i64,
    ans: &Value,
) -> Result<(i64, String)> {
    ensure!(
        t.tracking && limits::for_exam(&t.request) && ans.get("edits").is_none(),
        "do not edit the long edition"
    );
    let reason = text(ans, "reason", 220)?;
    let detail = select(db, t.doc, base, limit, &ans["sheet"])?;
    ensure!(detail.preview["fits"] == true, "sheet overflow");
    let (turn, at, proof) = db.query_row(
        "SELECT turn,asset,quote FROM document_bases WHERE run=?",
        [run],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        },
    )?;
    ensure!(limits::pages(&proof) == Some(limit), "show the exact limit");
    let goal = format!(
        "{} · 考场摘录（第 {base} 版，依据{} {id}）",
        t.request,
        if at > 0 { "资料" } else { "消息" },
        id = if at > 0 { at } else { turn }
    );
    db.execute(
        "INSERT INTO documents(source,project,goal,scope)
         SELECT ?,?,?,scope FROM documents WHERE id=?",
        params![t.origin, t.project, goal, t.doc],
    )?;
    let child = db.last_insert_rowid();
    let a = Access {
        doc: child,
        version: 0,
        edit: true,
    };
    let data = editing::apply(db, &a, t.origin, &detail.value, reason)?;
    let version = positive(&data, "version")?;
    let a = Access { version, ..a };
    if turn > 0 {
        link(db, child, version, turn, "按通知另出考场稿，完整稿保留")?;
    }
    for (index, original) in detail.original.iter().enumerate() {
        db.execute(
            "INSERT INTO document_extracts VALUES(?,?,?)",
            params![run, index as i64 + 2, original],
        )?;
    }
    let printed = paper::publish(db, &a, version)?;
    ensure!(
        printed["published"] == true && printed["pages"] == detail.preview["pages"],
        "print verification failed"
    );
    db.execute(
        "UPDATE document_runs SET companion=? WHERE id=? AND task=? AND companion IS NULL",
        [child, run, t.id],
    )?;
    ensure!(access(db, t.room, child, true)?.edit, "source withdrawn");
    let pages = positive(&printed, "pages")?;
    Ok((
        version,
        format!("按新通知另出考场摘录，共 {pages} 页。完整稿保留在第 {base} 版。"),
    ))
}
