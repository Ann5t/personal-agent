use super::*;

pub(super) struct Passage {
    pub part: i64,
    pub page: i64,
    pub line: i64,
    pub body: String,
    pub note: Option<Value>,
}
pub(super) struct Source {
    pub asset: i64,
    pub sha: String,
    pub title: String,
    pub reference: Value,
    pub passages: Vec<Passage>,
    pub partial: bool,
    pub missing: usize,
}

pub(super) fn collect(db: &Connection, room: i64, turn: i64, v: &Value) -> Result<Vec<Source>> {
    let mut notes = HashMap::new();
    for n in v["notes"].as_array().context("notes")? {
        let mut body = json!({});
        for k in ["topic", "keys", "formula", "condition", "explain"] {
            body[k] = json!(text(n, k, if k == "topic" { 56 } else { 480 })?);
        }
        ensure!(notes.insert(anchor(n)?, body).is_none(), "duplicate note");
    }
    let mut sources = vec![];
    let mut seen = HashSet::new();
    let mut size = 0;
    let materials = v["materials"].as_array().context("materials")?;
    ensure!(
        (1..=96).contains(&materials.len()),
        "split large sets into volumes"
    );
    for m in materials {
        let asset = m["asset"].as_i64().context("asset")?;
        ensure!(seen.insert(asset), "duplicate original");
        crate::changes::check_input(db, turn, asset)?;
        crate::execution::input_len(db, room, asset)?;
        let (name, sha, version, pages, total) = db.query_row(
            "SELECT a.name,u.digest,x.number,a.pages,a.sections FROM assets a
             JOIN uploads u ON a.id=u.asset LEFT JOIN version_members x ON x.asset=a.id
             WHERE a.id=? AND a.kind NOT IN ('loading','indexing') AND a.sections>0
             AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=a.turn)",
            [asset],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )?;
        ensure!(
            sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "unverified file"
        );
        let first = m["first"].as_i64().unwrap_or(1);
        let last = m["last"].as_i64().unwrap_or(total);
        ensure!(first > 0 && first <= last && last <= total, "part range");
        let mut passages = vec![];
        let mut included = HashSet::new();
        let mut stmt=db.prepare("SELECT part,page,line,body FROM passages WHERE asset=? AND part BETWEEN ? AND ? ORDER BY part")?;
        let mut rows = stmt.query([asset, first, last])?;
        while let Some(r) = rows.next()? {
            let (part, page, line, body) = (
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
            );
            ensure!(part == first + passages.len() as i64, "incomplete index");
            size += body.len() + 32;
            ensure!(size <= 3_000_000, "use first/last for multiple volumes");
            if page > 0 && !body.trim().is_empty() {
                included.insert(page);
            }
            passages.push(Passage {
                part,
                page,
                line,
                body,
                note: notes.remove(&(asset, part)),
            });
        }
        ensure!(
            passages.len() as i64 == last - first + 1,
            "incomplete range"
        );
        let partial = first > 1 || last < total;
        // Only the first/last volume can claim the document boundaries.
        let start = if first == 1 {
            1
        } else {
            passages[0].page.max(1)
        };
        let end = if last == total {
            pages
        } else {
            passages.last().unwrap().page.min(pages)
        };
        let missing = if end >= start {
            let covered = included.iter().filter(|&&p| p >= start && p <= end).count();
            usize::try_from(end - start + 1)?.saturating_sub(covered)
        } else {
            0
        };
        let gap = if missing > 0 {
            let sample = (start..=end)
                .filter(|n| !included.contains(n))
                .take(8)
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join("、");
            let more = if missing > 8 { " 等" } else { "" };
            format!("原页 {sample}{more}，共 {missing} 页未取得正文，请另带原件。")
        } else {
            String::new()
        };
        let title = if let Some(n) = version {
            format!("{name} · v{n}")
        } else {
            name.clone()
        };
        let reference = json!({"asset":asset,"name":name,"version":version,"digest":sha,
            "first":first,"last":last,"total":total,"pages":pages,"missing":missing,"gap":gap});
        sources.push(Source {
            asset,
            sha,
            title,
            reference,
            passages,
            partial,
            missing,
        });
    }
    ensure!(notes.is_empty(), "note outside sources");
    Ok(sources)
}
