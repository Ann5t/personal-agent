use super::*;
use std::fmt::Write;

impl Packet {
    /// Match the original permit, exact inputs, stop decisions and identities
    /// again while holding the writer lock. Never trust ids from the model.
    pub(crate) fn finish(
        &self,
        db: &mut Connection,
        revision: &str,
        reply: &Value,
    ) -> Result<bool> {
        let tx = immediate(db)?;
        if reply["checked"]!=self.stamp || !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM follows WHERE project=? AND allowed AND CAST(revision AS TEXT)=?)
             AND NOT EXISTS(SELECT 1 FROM turns WHERE state='running')",
            params![self.project,revision],|r|r.get::<_,bool>(0))? || !valid(&tx,self.project,&self.stamp)? {
            return Ok(false)
        }
        let mut changed = false;
        let mut revisit = false;
        if let Some(fault) = replay::Fault::check(&self.data, &reply["decision"]["fault"]) {
            let cases = fault.cases(&self.data, &reply["decision"]);
            let known = tx
                .query_row(
                    "SELECT output FROM method_mistakes WHERE note=? AND issue=?",
                    params![self.note, fault.issue],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?;
            let output = if let Some(old) = known {
                tx.query_row(
                    "SELECT seq FROM history_turns WHERE seq=? AND NOT stale",
                    [old],
                    |r| r.get(0),
                )
                .optional()?
            } else {
                let output = self.notice(&tx, &fault, &cases)?;
                if let Some(seq) = output {
                    tx.execute(
                        "INSERT INTO method_mistakes VALUES(?,?,?)",
                        params![self.note, fault.issue, seq],
                    )?;
                    let prior: i64 = tx.query_row(
                        "SELECT cursor FROM method_watch WHERE note=?",
                        [self.note],
                        |r| r.get(0),
                    )?;
                    revisit = prior > 0;
                    // A finished project may be the first case, but its input
                    // is not eligible for another project's training. Prefer a
                    // reproducible, in-scope failing case for the later retest.
                    let mut sample = None;
                    for c in cases
                        .iter()
                        .filter(|c| matches!(c.kind, "number" | "route"))
                    {
                        sample.get_or_insert(c.turn);
                        if tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM method_replay_sources WHERE note=? AND turn=?)",
                            [self.note,c.turn],|r|r.get::<_,bool>(0))? {
                            sample = Some(c.turn);
                            break;
                        }
                    }
                    self.suspend(
                        &tx,
                        sample
                            .or_else(|| cases.first().map(|c| c.turn))
                            .context("missing use")?,
                    )?;
                    changed = true;
                }
                output
            };
            if let Some(output) = output {
                for item in &cases {
                    if tx.execute("INSERT OR IGNORE INTO method_impact(note,turn,issue,output,kind,detail,linked)
                        VALUES(?,?,?,?,?,?,?)",params![self.note,item.turn,fault.issue,output,item.kind,item.detail,item.linked])?==0 {continue}
                    let row = tx.last_insert_rowid();
                    if matches!(item.kind, "number" | "route") {
                        for input in [Some(item.turn), item.linked].into_iter().flatten() {
                            tx.execute("INSERT INTO change_stream(project,room,source,kind,ref)
                             SELECT origin,room,seq,'method_error',? FROM history_turns WHERE seq=? AND NOT stale", [row,input])?;
                        }
                    }
                    changed = true;
                }
            }
        }
        // A newly proven issue can affect earlier successful checks. Replay
        // once, never keep researching an ignored notice.
        ensure!(
            tx.execute(
                "UPDATE method_watch SET cursor=?,done=? WHERE note=? AND change=?",
                params![
                    if revisit { 0 } else { self.through },
                    !(self.more || revisit),
                    self.note,
                    self.change
                ]
            )? == 1,
            "superseded"
        );
        tx.execute(
            "DELETE FROM review_progress WHERE project=? AND asset=0 AND rev=? AND
          json_extract(decision,'$.review')=?",
            params![self.project, revision, self.stamp],
        )?;
        tx.execute(
            "DELETE FROM quota_deferred WHERE project=? AND asset=0",
            [self.project],
        )?;
        tx.execute(
            "DELETE FROM discovery_failures WHERE project=?",
            [self.project],
        )?;
        tx.commit()?;
        Ok(changed)
    }

    fn notice(
        &self,
        tx: &Connection,
        fault: &replay::Fault,
        cases: &[replay::Case],
    ) -> Result<Option<i64>> {
        let title = format!(
            "复核「{}」第 {} 版",
            self.data["method"]["name"].as_str().unwrap_or("原方法"),
            self.data["version"]
        );
        let mut body = format!(
            "{title}\n\n{}\n原方法见消息 {}。",
            fault.reason, self.source
        );
        for c in cases {
            write!(body, "\n\n消息 {} · {}\n{}", c.turn, c.label(), c.detail)?;
        }
        body += "\n\n已保留原稿和当时的结论。复核没有重启旧任务。";
        let fingerprint = format!("method/{}/{}", self.note, fault.issue);
        let Some(room) = crate::discovery::deliver(tx, self.project, &fingerprint, &title, &body)?
        else {
            return Ok(None);
        };
        let seq = tx.query_row(
            "SELECT initial FROM discoveries WHERE room=?",
            [room],
            |r| r.get::<_, i64>(0),
        )?;
        let path: i64 = tx.query_row(
            "INSERT INTO research_paths(project,root,method,probe) VALUES(?,?,?,?) RETURNING id",
            params![
                self.project,
                self.root,
                key(&format!("method/{}", self.note)),
                fault.issue
            ],
            |r| r.get(0),
        )?;
        let mut sources = std::collections::BTreeSet::from([self.source]);
        sources.extend(fault.witness);
        for c in cases {
            sources.insert(c.turn);
            sources.extend(c.linked);
            if let Some(request) = self.data["uses"]
                .as_array()
                .and_then(|rows| rows.iter().find(|u| u["turn"] == c.turn))
                .and_then(|u| u["request"].as_i64())
            {
                sources.insert(request);
            }
        }
        for src in sources {
            let (node, project, raw) = tx.query_row(
                "SELECT h.id,t.origin,x.prompt FROM history_events h
                JOIN history_turns t ON t.seq=h.turn JOIN turns x ON x.seq=h.turn
                WHERE h.turn=? AND h.kind='user' AND NOT t.stale",
                [src],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO research_evidence VALUES(?,?,?)",
                [path, node, project],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO research_basis VALUES(?1,?2,?3,?3)",
                params![path, src, key(&raw)],
            )?;
        }
        crate::discovery::branches::connect(tx, path, room)?;
        Ok(Some(seq))
    }

    fn suspend(&self, db: &Connection, turn: i64) -> Result<()> {
        // An obsolete parent may still invalidate inherited evidence. Never
        // reactivate it, and never turn machine findings into owner votes.
        let (rev,active):(i64,i64)=db.query_row("UPDATE method_state SET revision=revision+1,
          policy=CASE WHEN active=?1 THEN 'off' ELSE policy END,active=CASE WHEN active=?1 THEN 0 ELSE active END
          WHERE family=?2 RETURNING revision,active",[self.note,self.family],|r|Ok((r.get(0)?,r.get(1)?)))?;
        db.execute(
            "INSERT INTO method_reviews(family,revision,note,turn,feedback,device)
           VALUES(?,?,?,?,'reproduced','local-check')",
            [self.family, rev, self.note, turn],
        )?;
        db.execute(
            "INSERT INTO method_challenges VALUES(?,?)",
            [self.note, rev],
        )?;
        if active != 0
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM method_cases WHERE note=? AND original=?)",
                [active, self.note],
                |r| r.get::<_, bool>(0),
            )?
        {
            db.execute(
                "UPDATE method_state SET policy='trial' WHERE family=? AND policy='project'",
                [self.family],
            )?;
            db.execute("DELETE FROM portable_methods WHERE note=?", [active])?;
        }
        db.execute("DELETE FROM bindings WHERE room IN (SELECT t.room FROM turns t JOIN method_turns u ON t.seq=u.turn
            JOIN method_defs m ON m.note=u.note WHERE m.family=?)",[self.family])?;
        Ok(())
    }
}
