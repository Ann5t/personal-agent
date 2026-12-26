use super::*;

#[derive(Clone)]
pub(super) struct Task {
    pub id: i64,
    pub doc: i64,
    pub origin: i64,
    pub room: i64,
    pub project: i64,
    pub device: String,
    pub tracking: bool,
    pub request: String,
    pub needs: Vec<Vec<String>>,
    pub cue: String,
    pub after: i64,
    pub round: i64,
    pub end: String,
    pub schedule_source: Option<i64>,
    pub occasion: String,
}
impl Task {
    pub(super) fn load(db: &Connection, id: i64) -> Result<Option<Task>> {
        Self::lookup(db, id, false)
    }
    // A change of date can update the displayed bound of a manual review,
    // but cannot release it for execution.
    pub(super) fn lookup(db: &Connection, id: i64, include_review: bool) -> Result<Option<Task>> {
        let mut q=db.prepare_cached("SELECT doc,origin,room,project,device,kind,request,needs,cue,
          first_file,round,coalesce(date(deadline,'unixepoch','localtime'),''),schedule_source,occasion
          FROM eligible_document_tasks WHERE id=? AND (state!='check' OR ?)")?;
        let mut r = q.query(params![id, include_review])?;
        Ok(if let Some(r) = r.next()? {
            Some(Self {
                id,
                doc: r.get(0)?,
                origin: r.get(1)?,
                room: r.get(2)?,
                project: r.get(3)?,
                device: r.get(4)?,
                tracking: r.get::<_, String>(5)? == "use",
                request: r.get(6)?,
                needs: serde_json::from_str(&r.get::<_, String>(7)?)?,
                cue: r.get(8)?,
                after: r.get(9)?,
                round: r.get(10)?,
                end: r.get(11)?,
                schedule_source: r.get(12)?,
                occasion: r.get(13)?,
            })
        } else {
            None
        })
    }
    pub(super) fn stopped(&self, db: &Connection) -> Result<bool> {
        let mut q=db.prepare_cached("SELECT t.prompt,t.room FROM turns t JOIN rooms r ON r.id=t.room
          WHERE t.seq>? AND r.project=? AND r.folder!='trash' AND t.prompt!=''
          AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=t.room)
          AND (instr(t.prompt,'停') OR instr(t.prompt,'取消') OR instr(t.prompt,'接手') OR instr(t.prompt,'接管')
           OR instr(t.prompt,'我来') OR instr(t.prompt,'不用') OR instr(t.prompt,'不再') OR instr(t.prompt,'结束')
           OR instr(t.prompt,'别') OR instr(t.prompt,'不要') OR instr(t.prompt,'考完') OR t.prompt LIKE '%stop%'
           OR t.prompt LIKE '%pause%' OR t.prompt LIKE '%cancel%')")?;
        let mut rows = q.query([self.origin, self.project])?;
        while let Some(r) = rows.next()? {
            let msg = r.get::<_, String>(0)?;
            let same = r.get::<_, i64>(1)? == self.room;
            if same
                && (matches!(crate::work::speech::command(&msg), Some("stop" | "unwatch"))
                    || matches!(
                        clean(&msg),
                        "我来"
                            | "我自己来"
                            | "我接手"
                            | "我接手了"
                            | "我来接管"
                            | "我接管"
                            | "我来弄"
                            | "先别做了"
                            | "不用跟进了"
                            | "停一下"
                            | "我来做"
                            | "我来处理"
                            | "我自己来做"
                            | "我自己处理"
                            | "不用了"
                    )
                    || self.tracking
                        && matches!(
                            clean(&msg),
                            "我考完了" | "考完了" | "考试结束了" | "已经考完了" | "结束跟进"
                        ))
                || (same || self.project != 0)
                    && crate::changes::impact(&self.request, &msg) == Some("hold")
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(super) fn confirmed(&self, db: &Connection) -> Result<Option<i64>> {
        if self.cue.is_empty() {
            return Ok(Some(0));
        }
        let mut q = db.prepare_cached(
            "SELECT t.seq,t.prompt FROM turns t JOIN turn_senders s ON t.seq=s.turn
         JOIN devices d ON d.id=s.device AND NOT d.revoked
         WHERE t.room=? AND t.seq>? AND t.state='complete' AND length(t.prompt)<96
         ORDER BY t.seq DESC",
        )?;
        let mut rows = q.query([self.room, self.origin])?;
        while let Some(r) = rows.next()? {
            let msg = r.get::<_, String>(1)?;
            if !msg.trim().ends_with(['?', '？'])
                && if self.cue == "*" {
                    matches!(
                        clean(&msg),
                        "好了"
                            | "传好了"
                            | "可以了"
                            | "都传完了"
                            | "传完了"
                            | "全部传完了"
                            | "发完了"
                            | "齐了"
                            | "都齐了"
                            | "开始"
                            | "可以开始了"
                            | "开始吧"
                    )
                } else {
                    clean(&msg) == clean(&self.cue)
                }
            {
                return Ok(Some(r.get(0)?));
            }
        }
        Ok(None)
    }
}
fn clean(s: &str) -> &str {
    s.trim()
        .trim_end_matches(['。', '！', '!', '吧', '，', '.'])
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Input {
    pub limit: i64,
    pub asset: i64,
    pub turn: i64,
    pub digest: String,
    pub name: String,
    pub part: i64,
}
impl Input {
    pub(super) fn key(&self) -> Value {
        json!({"asset":self.asset,"turn":self.turn,"digest":self.digest,"part":self.part})
    }
    pub(super) fn current(&self, db: &Connection, t: &Task) -> Result<bool> {
        if self.asset == 0 {
            let current = message(db, t, self.turn)?;
            return Ok(current.is_some_and(|s| sha256_text(&s) == self.digest));
        }
        Ok(record(db, t, self.asset)?
            .is_some_and(|a| a.turn == self.turn && a.digest == self.digest))
    }
}
pub(super) fn message(db: &Connection, t: &Task, turn: i64) -> Result<Option<String>> {
    Ok(db.query_row("SELECT x.prompt FROM turns x JOIN history_turns h ON x.seq=h.seq JOIN turn_senders s ON s.turn=x.seq
       JOIN devices y ON y.id=s.device AND NOT y.revoked
       WHERE h.seq=? AND h.project=? AND h.seq>? AND h.state='complete' AND NOT h.stale
        AND h.room NOT IN (SELECT room FROM local_context) AND (h.project>0 OR h.room=?)
        AND NOT EXISTS(SELECT 1 FROM history_events m JOIN history_reviews v ON m.id=v.node
           WHERE m.turn=h.seq AND m.kind='user' AND (v.split OR v.correction!=0)
             AND v.id=(SELECT max(id) FROM history_reviews WHERE node=m.id))",
      [turn,t.project,t.origin,t.room],|r|r.get(0)).optional()?)
}
fn record(db: &Connection, t: &Task, id: i64) -> Result<Option<Input>> {
    let out=db.prepare_cached("SELECT coalesce(a.turn,0),u.digest,a.name,a.room IS NULL,
        g.selected,EXISTS(SELECT 1 FROM material_pins p WHERE p.room=?1 AND p.asset=a.id)
        FROM assets a JOIN uploads u ON u.asset=a.id
        LEFT JOIN version_groups g ON a.project=g.project AND g.name=a.name
        LEFT JOIN history_turns h ON h.seq=a.turn AND h.room=a.room
        WHERE a.id=?2 AND a.project=?3 AND a.kind='text' AND a.sections>0
        AND (a.room IS NULL AND a.project>0 OR h.state='complete' AND NOT h.stale AND h.project=a.project
          AND h.seq>=?4 AND h.room NOT IN (SELECT room FROM local_context)
          AND (a.room=?1 OR ?5 AND a.project>0 OR EXISTS(SELECT 1 FROM document_entries e WHERE e.doc=?6 AND e.entry=a.room)))")?
        .query_row(params![t.room,id,t.project,t.origin,t.tracking,t.doc],|r|Ok((Input{asset:id,turn:r.get(0)?,digest:r.get(1)?,name:r.get(2)?,part:0,limit:0},
            r.get::<_,bool>(3)?,r.get::<_,Option<i64>>(4)?,r.get::<_,bool>(5)?))).optional()?;
    let Some((a, shared, chosen, locked)) = out else {
        return Ok(None);
    };
    // Parsing can finish after the owner moved the exam. Use the original
    // message's order too. Wait tasks still need their earlier recordings.
    if t.tracking && a.turn > 0 && t.schedule_source.is_some_and(|seq| a.turn < seq) {
        return Ok(None);
    }
    if shared
        && (crate::versions::excludes_asset(db, t.room, id)?
            || !locked && chosen.is_some_and(|n| n != id))
    {
        return Ok(None);
    }
    Ok(Some(a))
}

pub(super) enum Match {
    Full(Vec<Input>),
    Missing(String),
}

// A name can narrow a list for a human. It can never satisfy an input.
// Verify each literal in the indexed body across the entire file, and
// require a concrete passage again before committing a derived change.
pub(super) fn find(db: &Connection, t: &Task) -> Result<Match> {
    let mut groups = vec![vec![]; t.needs.len()];
    let mut candidates=db.prepare_cached("SELECT a.id FROM document_ready d JOIN assets a ON d.asset=a.id WHERE
     d.signal>?1 AND a.project=?2 AND a.kind='text' AND (a.room IS NULL OR a.turn IS NOT NULL) ORDER BY d.signal")?;
    let mut matches =
        db.prepare_cached("SELECT min(part) FROM passages WHERE asset=?1 AND instr(folded,?2)>0")?;
    let mut rows = candidates.query([t.after, t.project])?;
    while let Some(row) = rows.next()? {
        let Some(mut a) = record(db, t, row.get(0)?)? else {
            continue;
        };
        if !t.tracking && t.needs.len()==1 && db.query_row("SELECT EXISTS(SELECT 1 FROM document_runs r
           JOIN document_bases b ON b.run=r.id WHERE r.task=? AND r.state='irrelevant' AND b.digest=?)",
           params![t.id,a.digest],|r|r.get::<_,bool>(0))? {continue}
        'group: for (i, words) in t.needs.iter().enumerate() {
            if groups[i].iter().any(|f: &Input| f.digest == a.digest) {
                continue;
            }
            for word in words {
                let Some(part) = matches
                    .query_row(params![a.asset, fold(word)], |r| r.get::<_, Option<i64>>(0))?
                else {
                    continue 'group;
                };
                a.part = part;
            }
            if t.tracking {
                let Some((at, limit)) = limits::file(db, &a, t)? else {
                    continue;
                };
                a.part = at;
                a.limit = limit;
            }
            groups[i].push(a.clone());
        }
    }
    if t.tracking {
        let mut q=db.prepare_cached("SELECT t.seq FROM turn_senders s JOIN turns t ON t.seq=s.turn JOIN rooms r ON r.id=t.room WHERE t.seq>? AND r.project=? ORDER BY t.seq")?;
        let mut rows = q.query([t.schedule_source.unwrap_or(t.origin), t.project])?;
        while let Some(row) = rows.next()? {
            let turn = row.get(0)?;
            if let Some(msg) = message(db, t, turn)?
                && !reschedule::date_message(&msg)
                && t.needs[0].iter().all(|w| fold(&msg).contains(&fold(w)))
                && let Some(limit) = limits::applicable(&msg, t)
            {
                groups[0].push(Input {
                    limit,
                    asset: 0,
                    turn,
                    digest: sha256_text(&msg),
                    name: "补充消息".into(),
                    part: 1,
                });
            }
        }
        let mut old = db.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM document_runs r JOIN document_bases b ON b.run=r.id
            WHERE r.task=? AND r.state IN ('applied','irrelevant') AND b.digest=?)",
        )?;
        for input in groups.remove(0) {
            if !old.query_row(params![t.id, input.digest], |r| r.get::<_, bool>(0))? {
                return Ok(Match::Full(vec![input]));
            }
        }
        return Ok(Match::Missing(String::new()));
    }
    let mut ready = vec![];
    for (i, mut candidates) in groups.into_iter().enumerate() {
        if candidates.is_empty() {
            return Ok(Match::Missing(format!(
                "等可读资料「{}」",
                t.needs[i].join("、")
            )));
        }
        if candidates.len() > 1 {
            return Ok(Match::Missing(format!(
                "「{}」有多份匹配，请在资料中选定版本",
                t.needs[i].join("、")
            )));
        }
        let candidate = candidates.pop().unwrap();
        if !ready.iter().any(|v: &Input| v.digest == candidate.digest) {
            ready.push(candidate);
        }
    }
    Ok(Match::Full(ready))
}
