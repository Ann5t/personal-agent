use super::*;

pub(crate) struct Packet {
    pub(super) project: i64,
    pub(super) note: i64,
    pub(super) source: i64,
    pub(super) family: i64,
    pub(super) change: i64,
    pub(super) through: i64,
    pub(super) more: bool,
    pub(super) root: String,
    pub(crate) stamp: String,
    pub(crate) data: Value,
}

// Clipping is explicit. It can lead to "insufficient evidence", never a
// correction based on an unseen fragment. No training examples or held keys.
fn excerpt(text: &str, n: usize) -> String {
    if text.chars().count() <= n {
        return text.to_owned();
    }
    format!(
        "{}…〔节选〕…{}",
        text.chars().take(n / 2).collect::<String>(),
        text.chars()
            .rev()
            .take(n / 2)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<String>()
    )
}
fn linked(db: &Connection, project: i64, turn: i64) -> Result<Vec<Value>> {
    let mut q=db.prepare_cached("WITH RECURSIVE edges(seq) AS (
      SELECT ?1 UNION SELECT h.turn FROM edges x JOIN history_events h ON h.via=x.seq
      JOIN history_turns t ON t.seq=h.turn AND t.origin=?2 AND t.project=t.origin
      WHERE h.turn>x.seq AND h.kind IN ('read','memory','resume','branch') AND NOT t.stale AND t.state='complete'
        AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=t.room)
        AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=t.room)
        AND NOT EXISTS(SELECT 1 FROM discoveries WHERE room=t.room)
        AND NOT EXISTS(SELECT 1 FROM unavailable_senders s WHERE s.turn=t.seq)
        AND NOT EXISTS(SELECT 1 FROM history_events u WHERE h.kind='branch' AND u.turn=h.turn AND u.via=h.via AND u.kind='unlink' AND u.ref=h.ref AND u.id>h.id)
        AND NOT EXISTS(SELECT 1 FROM history_events e JOIN history_reviews v ON e.id=v.node
          WHERE e.turn=t.seq AND (v.split OR v.correction!=0) AND v.id=(SELECT max(id) FROM history_reviews WHERE node=e.id))
      LIMIT 17)
      SELECT t.seq,t.prompt,t.reply FROM edges x JOIN turns t ON t.seq=x.seq WHERE t.seq!=?1 ORDER BY t.seq")?;
    let mut rows = q.query([turn, project])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let seq = r.get::<_, i64>(0)?;
        let ask = r.get::<_, String>(1)?;
        if !crate::changes::stopped_since(db, project, seq, &ask)? {
            out.push(json!({"turn":seq,"input":excerpt(&ask,400),"answer":excerpt(&r.get::<_,String>(2)?,600)}));
        }
    }
    Ok(out)
}

fn corrections(db: &Connection, id: i64, project: i64) -> Result<Vec<Value>> {
    let mut q=db.prepare_cached("SELECT DISTINCT t.seq,t.prompt FROM history_events e JOIN history_current n ON n.node=e.id
        JOIN history_turns h ON h.seq=n.correction_turn AND h.origin=n.project AND h.project=h.origin
        JOIN turns t ON t.seq=h.seq
        WHERE e.turn=?1 AND n.project=?2 AND n.correction>0 AND NOT n.split AND NOT h.stale AND h.state='complete'
        AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=h.room)
        AND NOT EXISTS(SELECT 1 FROM discoveries WHERE room=h.room)
        AND NOT EXISTS(SELECT 1 FROM unavailable_senders s WHERE s.turn=h.seq)
        ORDER BY t.seq DESC LIMIT 4")?;
    let mut rows = q.query([id, project])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let seq = r.get::<_, i64>(0)?;
        let raw = r.get::<_, String>(1)?;
        if crate::history_graph::timing::frame(&raw, None)["kind"] == "mistake"
            && !crate::changes::stopped_since(db, project, seq, &raw)?
        {
            out.push(json!({"turn":seq,"text":raw}));
        }
    }
    Ok(out)
}

impl Packet {
    pub(crate) fn next(db: &Connection, project: i64) -> Result<Option<Self>> {
        let mut q=db.prepare_cached("SELECT m.note,m.family,m.version,m.fingerprint,m.body,m.change,m.cursor,
            m.turn,t.prompt,(SELECT count(*) FROM method_challenges c WHERE c.note=m.note),
            (SELECT errors FROM method_exams WHERE note=m.note ORDER BY id DESC LIMIT 1)
            FROM method_reviewable m JOIN turns t ON t.seq=m.turn
            WHERE m.project=? AND NOT EXISTS(SELECT 1 FROM unavailable_senders s WHERE s.turn=m.turn)
            ORDER BY m.trigger_turn,m.note")?;
        let mut rows = q.query([project])?;
        while let Some(r) = rows.next()? {
            let note = r.get(0)?;
            let family = r.get(1)?;
            let version = r.get::<_, i64>(2)?;
            let fingerprint = r.get::<_, String>(3)?;
            let body = serde_json::from_str::<Value>(&r.get::<_, String>(4)?)?;
            let change = r.get::<_, i64>(5)?;
            let cursor = r.get::<_, i64>(6)?;
            let source = r.get::<_, i64>(7)?;
            let topic = r.get::<_, String>(8)?;
            let root = key(&topic);
            if crate::changes::stopped_since(db, project, source, &topic)?
                || db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM occupied_research WHERE project=? AND root=?)",
                    params![project, root],
                    |r| r.get::<_, bool>(0),
                )?
            {
                continue;
            }
            let mut references = corrections(db, source, project)?;
            let mut uses = Vec::new();
            let mut size = 0;
            let mut through = cursor;
            let mut more = false;
            let mut u=db.prepare_cached("SELECT a.turn,a.destination,t.prompt,t.reply,a.decision,a.effect,a.borrowed,
                (SELECT feedback FROM method_reviews WHERE note=a.note AND turn=a.turn ORDER BY revision DESC LIMIT 1),
                a.request,req.prompt
                FROM method_visible_uses a JOIN turns t ON t.seq=a.turn
                JOIN turns req ON req.seq=a.request
                WHERE a.note=? AND a.turn>? ORDER BY a.turn")?;
            let mut usages = u.query([note, cursor])?;
            while let Some(x) = usages.next()? {
                let turn = x.get::<_, i64>(0)?;
                let destination = x.get::<_, i64>(1)?;
                let response = x.get::<_, String>(2)?;
                let result = x.get::<_, String>(3)?;
                let request = x.get::<_, i64>(8)?;
                let prompt = x.get::<_, String>(9)?;
                if crate::changes::stopped_since(db, destination, request, &prompt)?
                    || (turn != request
                        && crate::changes::stopped_since(db, destination, turn, &response)?)
                {
                    continue;
                }
                if uses.len() >= 8 || size > 32_000 {
                    more = true;
                    break;
                }
                if destination == project {
                    references.extend(corrections(db, turn, project)?);
                }
                let entry = json!({"turn":turn,"project":destination,"request":request,"input":excerpt(&prompt,2000),"answer":excerpt(&result,3200),
                    "consent":(turn!=request).then(||excerpt(&response,600)),
                    "decision":x.get::<_,Option<String>>(4)?,"reported":x.get::<_,Option<String>>(5)?,
                    "borrowed":x.get::<_,bool>(6)?,"owner":x.get::<_,Option<String>>(7)?,
                    "downstream":linked(db,destination,turn)?});
                size += entry.to_string().len();
                uses.push(entry);
                through = turn;
            }
            if uses.is_empty() {
                continue;
            }
            let mut method = json!({});
            for field in [
                "name",
                "when",
                "principle",
                "steps",
                "verify",
                "counterexample",
                "exception",
            ] {
                method[field] = body[field].clone();
            }
            let data = json!({"note":note,"source":source,"version":version,"fingerprint":fingerprint,"change":change,
                "method":method,"challenges":r.get::<_,i64>(9)?,"errors":r.get::<_,Option<i64>>(10)?,
                "corrections":references,"uses":uses});
            let stamp = hash(&data.to_string());
            return Ok(Some(Self {
                project,
                note,
                source,
                family,
                change,
                through,
                more,
                root,
                stamp,
                data,
            }));
        }
        Ok(None)
    }
}
