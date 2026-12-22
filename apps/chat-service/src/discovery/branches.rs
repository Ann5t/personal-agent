//! Novelty and occupancy are independent. Check both before external work
//! and again inside the transaction that queues the trial or publishes it.
use super::*;

pub(super) fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("branches.sql"))?;
    Ok(())
}

fn normalize(text: &str) -> String {
    // Keep signs and decimal points inside measurements.
    text.trim()
        .trim_matches(|c: char| "。！？!?；;，,、.「」『』“”‘’\"'".contains(c))
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}
pub(crate) fn key(text: &str) -> String {
    crate::store::sha256_text(&normalize(text))
}

struct Source {
    turn: i64,
    node: Option<i64>,
    origin: i64,
    quote: String,
    statement: String,
}
pub(crate) struct Choice {
    project: i64,
    pub root: String,
    method: String,
    probe: String,
    previous: Option<i64>,
    sources: Vec<Source>,
}

impl Choice {
    pub fn save(&self, db: &Connection, experiment: Option<i64>) -> Result<i64> {
        db.execute(
            "INSERT INTO research_paths(project,root,method,probe,previous,experiment)
             VALUES(?,?,?,?,?,?)",
            params![
                self.project,
                self.root,
                self.method,
                self.probe,
                self.previous,
                experiment
            ],
        )?;
        let path = db.last_insert_rowid();
        if let Some(exp) = experiment {
            db.execute(
                "INSERT INTO lab_tickets SELECT ?,ticket FROM lab_pool WHERE project=?",
                [exp, self.project],
            )?;
        }
        for source in &self.sources {
            if let Some(node) = source.node {
                db.execute(
                    "INSERT OR IGNORE INTO research_evidence(path,node,project) VALUES(?,?,?)",
                    [path, node, source.origin],
                )?;
            }
            db.execute(
                "INSERT OR IGNORE INTO research_basis VALUES(?,?,?,?)",
                params![path, source.turn, source.quote, source.statement],
            )?;
            if let Some(id) = experiment {
                db.execute(
                    "INSERT OR IGNORE INTO lab_sources VALUES(?,?)",
                    [id, source.turn],
                )?;
            }
        }
        Ok(path)
    }
}

pub(crate) fn connect(db: &Connection, path: i64, room: i64) -> Result<()> {
    db.execute(
        "INSERT INTO research_findings(room,path) VALUES(?,?)",
        [room, path],
    )?;
    db.execute("INSERT OR IGNORE INTO prior_reads(turn,source)
        SELECT d.initial,b.turn FROM research_basis b JOIN discoveries d ON d.room=? WHERE b.path=?",
        [room,path])?;
    Ok(())
}

pub(crate) fn inspect(db: &Connection, ticket: &str, project: i64, v: &Value) -> Result<Value> {
    let authorized = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM quota_workers q JOIN follows f ON f.project=q.project
         WHERE q.key=?1 AND q.project=?2 AND q.asset=0 AND f.allowed AND f.revision=q.rev)
         AND NOT EXISTS(SELECT 1 FROM turns WHERE state='running')",
        params![ticket, project],
        |r| r.get::<_, bool>(0),
    )?;
    Ok(json!({"allowed": authorized && choose(db,project,&v["branch"])?.is_some()}))
}

pub(crate) fn choose(db: &Connection, project: i64, spec: &Value) -> Result<Option<Choice>> {
    let Some(refs) = spec["sources"].as_array().filter(|r| !r.is_empty()) else {
        return Ok(None);
    };
    let method = normalize(spec["method"].as_str().unwrap_or_default());
    let probe = normalize(spec["test"].as_str().unwrap_or_default());
    let difference = normalize(spec["difference"].as_str().unwrap_or_default());
    let mut sources = vec![];
    let mut roots = std::collections::BTreeSet::new();
    // An unrelated extra quote cannot erase a previous match. Look up both
    // the cited span and its original statement across conversation ids.
    let mut has_new_basis = false;
    let mut previous = None;
    let mut used=db.prepare_cached(
        "SELECT p.id,p.root,p.method,p.probe FROM research_paths p WHERE p.project=?1 AND p.id IN (
          SELECT path FROM research_basis WHERE turn=?2 UNION SELECT path FROM research_basis WHERE quote=?3
          UNION SELECT path FROM research_basis WHERE statement=?4) ORDER BY p.id DESC")?;
    let mut read=db.prepare_cached(
        "SELECT t.prompt,n.node FROM turns t JOIN rooms r ON r.id=t.room JOIN history_turns h ON t.seq=h.seq
         JOIN history_events ev ON ev.turn=t.seq AND ev.kind='user'
         JOIN history_current n ON n.node=ev.id AND NOT n.correction AND NOT n.split
         WHERE t.seq=? AND r.project=? AND r.folder IN ('inbox','archive') AND h.project=h.origin
         AND t.prompt!='' AND t.state='complete' AND NOT h.stale
         AND NOT EXISTS(SELECT 1 FROM local_context l WHERE l.room=t.room)
         AND NOT EXISTS(SELECT 1 FROM discoveries d WHERE d.room=t.room)")?;
    let method_key = key(&method);
    let probe_key = key(&probe);
    for reference in refs {
        let Some(quote) = reference["quote"].as_str() else {
            return Ok(None);
        };
        let mut node = reference["node"].as_i64();
        let (turn, origin, text) = if let Some(id) = node {
            let Some(e) = crate::history_graph::exploration::evidence(db, project, id)? else {
                return Ok(None);
            };
            if e["corrected"] == true || reference.get("id").is_some() {
                return Ok(None);
            }
            (
                e["turn"].as_i64().context("reference")?,
                e["project"].as_i64().context("scope")?,
                e["text"].as_str().context("quote")?.to_owned(),
            )
        } else {
            let Some(turn) = reference["id"].as_i64() else {
                return Ok(None);
            };
            let Some((text, current)) = read
                .query_row([turn, project], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })
                .optional()?
            else {
                return Ok(None);
            };
            node = Some(current);
            (turn, project, text)
        };
        let span = normalize(quote);
        if span.is_empty()
            || !text.contains(quote)
            || crate::changes::stopped_since(db, origin, turn, &text)?
        {
            return Ok(None);
        }
        let source = Source {
            turn,
            node,
            origin,
            quote: key(&span),
            statement: key(&text),
        };
        let mut hits = used.query(params![project, turn, source.quote, source.statement])?;
        let mut known = false;
        while let Some(row) = hits.next()? {
            known = true;
            if method.is_empty()
                || probe.is_empty()
                || difference.is_empty()
                || row.get::<_, String>(2)? == method_key
                || row.get::<_, String>(3)? == probe_key
            {
                return Ok(None);
            }
            previous.get_or_insert(row.get::<_, i64>(0)?);
            roots.insert(row.get::<_, String>(1)?);
        }
        has_new_basis |= !known && method.chars().count() >= 2 && span.contains(&method);
        sources.push(source);
    }
    // Reading other contexts cannot open an investigation on their behalf.
    let Some(anchor) = sources.iter().find(|s| s.origin == project) else {
        return Ok(None);
    };
    if previous.is_some() && !has_new_basis {
        return Ok(None);
    }
    if !method.is_empty()
        && !probe.is_empty()
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM research_paths WHERE project=? AND method=? AND probe=?)",
            params![project, method_key, probe_key],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(None);
    }
    if roots.is_empty() {
        roots.insert(anchor.statement.clone());
    }
    for root in &roots {
        if db.query_row(
            "SELECT EXISTS(SELECT 1 FROM occupied_research WHERE project=? AND root=?)",
            params![project, root],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(None);
        }
    }
    Ok(Some(Choice {
        project,
        root: roots.into_iter().next().unwrap(),
        method: method_key,
        probe: probe_key,
        previous,
        sources,
    }))
}
