//! A watch is permission to investigate. A live, separate lab grant is
//! required for each bounded offline trial. No real-world device or file.
use super::*;
use discovery::branches::key;

pub(super) fn grant(db: &Connection, step: i64) -> Result<Option<i64>> {
    Ok(db
        .prepare_cached(
            "SELECT l.revision FROM work_allowed a JOIN lab_access l ON l.project=a.project
        WHERE a.id=? AND a.mode='spare' AND l.allowed",
        )?
        .query_row([step], |r| r.get(0))
        .optional()?)
}

pub(super) fn history(db: &Connection, step: i64) -> Result<Vec<Value>> {
    let mut q = db.prepare_cached(
        "SELECT o.experiment,o.completed,o.best,o.state,
        json_extract(o.plan,'$.question'),json_extract(o.plan,'$.metric'),p.distinction
        FROM work_steps s JOIN work_observations o ON o.item=s.item AND o.experiment<=s.observation
        JOIN work_probes p ON p.experiment=o.experiment
        WHERE s.id=? ORDER BY o.experiment DESC LIMIT 4",
    )?;
    let mut receipts = vec![];
    let mut rows = q.query([step])?;
    while let Some(r) = rows.next()? {
        let id = r.get::<_, i64>(0)?;
        let observations = db
            .prepare_cached(
                "SELECT step,score,substr(note,1,480),length(note)>480 FROM trials
             WHERE experiment=? AND state='ok' ORDER BY step",
            )?
            .query_map([id], |t| {
                Ok(json!({
                "round":t.get::<_,i64>(0)?,"score":t.get::<_,Option<f64>>(1)?,
                "note":t.get::<_,String>(2)?,"partial":t.get::<_,bool>(3)?}))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        receipts.push(json!({"id":id,"rounds":r.get::<_,i64>(1)?,"best":r.get::<_,f64>(2)?,
            "stop":r.get::<_,String>(3)?,"question":r.get::<_,String>(4)?,
            "metric":r.get::<_,String>(5)?,"difference":r.get::<_,String>(6)?,"trials":observations}));
    }
    Ok(receipts)
}

pub(super) fn observed(db: &Connection, step: i64, quote: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_steps s JOIN trials t
        ON s.observation=t.experiment AND t.state='ok'
        WHERE s.id=? AND instr(substr(t.note,1,480),?))",
        params![step, quote],
        |r| r.get(0),
    )?)
}

fn program_key(source: &str) -> String {
    // Conservative duplicate filter. Whitespace, blank lines, full-line
    // comments or titles alone cannot buy another run. Preserve signs,
    // case and punctuation, in particular numeric coefficients.
    let mut hash = Sha256::new();
    for line in source
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        for word in line.split_whitespace() {
            hash.update(word.as_bytes())
        }
        hash.update(b"\n");
    }
    format!("{:?}", hash.finalize())
}

pub(super) fn suggest(db: &Connection, c: &Check, v: &Value) -> Result<Review> {
    let plan = &v["experiment"];
    let quote = v["quote"].as_str().unwrap_or("").trim();
    let difference = v["difference"].as_str().unwrap_or("").trim();
    if !c.spare
        || c.reading.unread > 0
        || v.as_object().is_none_or(|o| o.len() != 3)
        || !(4..=320).contains(&quote.chars().count())
        || !(4..=400).contains(&difference.chars().count())
        || plan.as_object().is_none_or(|obj| {
            obj.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "title"
                        | "question"
                        | "metric"
                        | "direction"
                        | "target"
                        | "rounds"
                        | "patience"
                        | "seconds"
                        | "fixed"
                        | "program"
                        | "inputs"
                        | "protocol"
                )
            })
        })
    {
        return Ok(Review::Invalid);
    }
    let Some((project,item,source,observation,root,parent))=db.query_row(
        "SELECT w.project,w.id,w.source,s.observation,coalesce(p.root,'watch/'||w.source),p.id
         FROM work_steps s JOIN work_visible w ON s.item=w.id
         LEFT JOIN research_findings f ON f.room=w.room LEFT JOIN research_paths p ON p.id=f.path
         WHERE s.id=? AND s.mode='spare' AND s.state='running' AND s.issued IS NOT NULL AND w.watching",
        [c.id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,Option<i64>>(3)?,
         r.get::<_,String>(4)?,r.get::<_,Option<i64>>(5)?))).optional()? else{return Ok(Review::Invalid)};
    if !execution::lab::active(db, project) {
        return Ok(Review::Waiting("需要另开本项目的主动实验权限，未执行"));
    }
    if c.reading.lab_grant.is_none() || c.reading.lab_grant != grant(db, c.id)? {
        return Ok(Review::Waiting("核对期间实验权限已变，未采用原提议"));
    }
    if observation.is_some() {
        if !observed(db, c.id, quote)? {
            return Ok(Review::Invalid);
        }
        // A new title attached to unchanged observations is not progress.
        if db.query_row("SELECT EXISTS(SELECT 1 FROM work_observations a JOIN work_observations b
             ON a.item=b.item AND b.experiment<a.experiment AND b.best=a.best AND b.completed=a.completed
             WHERE a.experiment=? AND NOT EXISTS(
              SELECT 1 FROM trials x LEFT JOIN trials y ON y.experiment=b.experiment AND x.step=y.step AND y.state='ok'
              WHERE x.experiment=a.experiment AND x.state='ok' AND (y.score IS NOT x.score OR y.carry IS NOT x.carry)))",
             [observation],|r|r.get::<_,bool>(0))? {
            return Ok(Review::Waiting("前后两次观察相同，等新依据再试"))
        }
    } else if !c.quoted(db, quote)? {
        return Ok(Review::Invalid);
    }
    let program = program_key(plan["program"].as_str().unwrap_or(""));
    let question = plan["question"].as_str().unwrap_or("");
    let hypothesis = key(question);
    if db.query_row("SELECT EXISTS(SELECT 1 FROM work_probes WHERE item=? AND (program=? OR hypothesis=? OR distinction=?))
         OR EXISTS(SELECT 1 FROM research_paths WHERE project=? AND root=? AND method=? AND probe=?)",
        params![item,program,hypothesis,difference,project,root,program,hypothesis],|r|r.get::<_,bool>(0))? {
        return Ok(Review::Waiting("原实验已做过，等待能区分结果的新办法"))
    }
    if crate::changes::stopped_since(db, project, source, question)?
        || !execution::lab::automatic(db, project, plan, Some(&root))?
    {
        return Ok(Review::Waiting("实验条件不满足，未执行"));
    }
    let experiment = db.last_insert_rowid();
    db.execute("INSERT INTO work_probes(experiment,item,step,program,hypothesis,distinction) VALUES(?,?,?,?,?,?)",
        params![experiment,item,c.id,program,hypothesis,difference])?;
    db.execute("INSERT INTO research_paths(project,root,method,probe,previous,experiment) VALUES(?,?,?,?,?,?)",
        params![project,root,program,hypothesis,parent,experiment])?;
    db.execute(
        "INSERT OR IGNORE INTO lab_tickets SELECT ?,ticket FROM lab_pool WHERE project=?",
        [experiment, project],
    )?;
    db.execute(
        "INSERT OR IGNORE INTO lab_sources SELECT ?1,turn FROM (
        SELECT ?2 turn UNION SELECT source FROM prior_reads WHERE turn=?2
        UNION SELECT turn FROM work_supplements WHERE step=?3
        UNION SELECT basis FROM work_steps WHERE id=?3 AND basis IS NOT NULL
        UNION SELECT turn FROM lab_sources WHERE experiment=?4)",
        params![experiment, source, c.id, observation],
    )?;
    Ok(Review::Waiting("已安排一次离线对照，等结果后再判断"))
}
