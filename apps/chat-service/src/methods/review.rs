use super::*;

fn feedback_label(cmd: &str) -> &'static str {
    match cmd {
        "good" => "本人反馈有帮助",
        "failed" => "本人指出结果有误",
        "wrong" => "本人指出不适用",
        "reproduced" => "助手复核发现原依据有误",
        "missed" => "本人指出应当参考",
        _ => "还没有本人评价",
    }
}

pub fn excerpt(db: &Connection, node: i64) -> Result<String> {
    let r=db.query_row(
        "SELECT m.version,json_extract(m.body,'$.name'),e.version,u.hint,u.opened,u.applied,u.decision,u.effect,r.feedback
         FROM history_events e JOIN method_turns u ON e.ref=u.note AND e.turn=u.turn
         JOIN method_defs m ON m.note=u.note
         LEFT JOIN method_reviews r ON r.note=e.ref AND r.turn=e.turn AND r.revision=e.version-10
         WHERE e.id=? AND e.kind='method'",[node],|r|{
            let text=|i|r.get::<_,Option<String>>(i).map(|s|s.unwrap_or_default());
            let detail=match r.get::<_,i64>(2)?{
                0=>{let hint=text(3)?;if hint.is_empty(){"查找方法".into()}else{format!("提示来源　{hint}")}}
                1=>"已查阅".into(),
                2=>format!("{}　{}",if r.get::<_,Option<i64>>(5)?.is_some(){"助手说明采用"}else{"助手说明跳过"},text(6)?),
                3=>format!("助手对结果的判断　{}",text(7)?),
                _=>feedback_label(&text(8)?).to_string()
            };
            Ok(format!("{} · 第 {} 版 · {detail}",text(1)?,r.get::<_,i64>(0)?))
        }).optional()?;
    Ok(r.unwrap_or_else(|| "原记录已不可用".to_string()))
}

pub fn owner(db: &Connection, room: i64, project: i64, device: &str, v: &Value) -> Result<()> {
    let tx = immediate(db)?;
    ensure!(device_ok(&tx, device)?, "revoked");
    let id = v["id"].as_i64().context("note")?;
    let cmd = text(v, "cmd", 20)?;
    let (family, rev, active, previous, policy) = tx.query_row(
        "SELECT family,revision,active,previous,policy FROM available_methods
         WHERE id=? AND room=? AND project=?",
        [id, room, project],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
            ))
        },
    )?;
    ensure!(
        v["revision"] == rev && crate::projects::active(&tx, project)?,
        "newer decision"
    );
    let mut case = None;
    let mut prior = previous;
    let mut next = active;
    let mut scope = policy.as_str();
    let mut selection = 0;
    match cmd {
        "suggest_other" => {
            let proof = exams::evidence(&tx, id)?;
            let exam = v["turn"].as_i64().context("exact comparison")?;
            ensure!(
                project > 0
                    && active == id
                    && !late_method(&tx, id)?
                    && proof["localOnly"] != true
                    && proof["id"] == exam
                    && proof["objective"] == true
                    && sharing::portable(&tx, id)?.is_some(),
                "verified method and permission required"
            );
            tx.execute(
                "INSERT INTO portable_methods VALUES(?,?,?,?)",
                params![id, exam, device, rev + 1],
            )?;
        }
        "unshare" => {
            ensure!(
                tx.execute("DELETE FROM portable_methods WHERE note=?", [id])? == 1,
                "already private"
            );
        }
        "like" | "dislike" | "clear_taste" => {
            let turn = v["turn"].as_i64().context("usage")?;
            ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM method_turns u JOIN history_turns h ON h.seq=u.turn
                WHERE u.turn=? AND u.note=? AND h.project=? AND u.applied IS NOT NULL
                AND h.state='complete' AND NOT h.stale AND (h.room=? OR h.room NOT IN (SELECT room FROM local_context)))",
                [turn,id,project,room],|r|r.get::<_,bool>(0))?,"no accessible use");
            tx.execute(
                "DELETE FROM method_tastes WHERE note=? AND turn=?",
                [id, turn],
            )?;
            if cmd != "clear_taste" {
                tx.execute(
                    "INSERT INTO method_tastes VALUES(?,?,?,?)",
                    params![id, turn, cmd, rev + 1],
                )?;
            }
        }
        "trial" => {
            ensure!(!late_method(&tx, id)?, "historical method");
            ensure!(active != id || scope != "trial", "already trying");
            prior = if active > 0 && active != id {
                active
            } else {
                previous
            };
            next = id;
            scope = "trial";
            selection = 1;
        }
        "broaden" => {
            ensure!(!crate::changes::local_room(&tx, room)?, "local method");
            ensure!(!late_method(&tx, id)?, "historical method");
            let proof = exams::evidence(&tx, id)?;
            ensure!(
                project > 0
                    && active == id
                    && scope == "trial"
                    && proof["eligible"] == true
                    && proof["id"].as_i64().is_some()
                    && v["turn"] == proof["id"],
                "review required"
            );
            scope = "project";
            selection = 4;
        }
        "pause" => {
            ensure!(
                active == id || (active == 0 && scope == "candidate"),
                "not active"
            );
            next = 0;
            scope = "off";
            selection = 2;
        }
        "restore" => {
            ensure!(!late_method(&tx, previous)?, "historical method");
            ensure!((id==active || active==0) && previous>0 && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM available_methods WHERE id=? AND family=? AND room=?)",
                [previous,family,room],|r|r.get::<_,bool>(0))?,"no earlier choice");
            next = previous;
            scope = "trial";
            prior = 0;
            selection = 3;
        }
        "good" | "failed" | "wrong" | "missed" => {
            let turn = v["turn"].as_i64().context("turn")?;
            ensure!(
                !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM change_steps WHERE turn=? AND (late OR stale))",
                    [turn],
                    |r| r.get::<_, bool>(0)
                )?,
                "historical use"
            );
            if cmd == "missed" {
                tx.execute("INSERT OR IGNORE INTO method_turns(turn,note,revision,hint)
                    SELECT t.seq,n.id,?3,'本人补记，原先未提示' FROM turns t JOIN route_notes n ON n.room=t.room
                    WHERE t.seq=?1 AND n.id=?2 AND t.seq>n.turn AND t.state='complete'
                    AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)",[turn,id,rev])?;
            }
            let (read,used,skipped)=tx.query_row("SELECT u.opened IS NOT NULL,u.applied IS NOT NULL,u.skipped IS NOT NULL
                FROM method_turns u JOIN turns t ON t.seq=u.turn JOIN rooms r ON r.id=t.room
                WHERE u.turn=? AND u.note=? AND t.state='complete' AND r.project=? AND r.folder='inbox'
                AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=r.id)
                AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)",
                [turn,id,project],|r|Ok((r.get::<_,bool>(0)?,r.get::<_,bool>(1)?,r.get::<_,bool>(2)?)))?;
            ensure!(
                match cmd {
                    "good" | "failed" => used && read,
                    "wrong" => true,
                    "missed" => !used || skipped,
                    _ => false,
                },
                "wrong kind"
            );
            case = Some(turn);
            if cmd == "missed" && active == id && scope == "project" {
                scope = "trial";
                selection = 1;
            }
            if matches!(cmd, "failed" | "wrong")
                && (active == id || (active == 0 && scope == "candidate"))
            {
                next = 0;
                scope = "off";
                selection = 2;
            }
        }
        _ => bail!("invalid decision"),
    }
    tx.execute(
        "INSERT INTO method_reviews(family,revision,note,turn,feedback,device) VALUES(?,?,?,?,?,?)",
        params![family, rev + 1, id, case, cmd, device],
    )?;
    ensure!(
        tx.execute(
            "UPDATE method_state SET active=?,policy=?,previous=?,revision=revision+1
        WHERE family=? AND revision=?",
            params![next, scope, prior, family, rev]
        )? == 1,
        "newer revision"
    );
    if selection != 0 {
        let target = if selection == 3 { next } else { id };
        tx.execute(
            "INSERT INTO route_choices(note,rev,preference,device) VALUES(?,?,?,?)",
            params![target, rev + 1, selection, device],
        )?;
        tx.execute(
            "DELETE FROM bindings WHERE room=? OR room IN (
            SELECT t.room FROM method_turns u JOIN turns t ON t.seq=u.turn JOIN method_defs m
            ON m.note=u.note WHERE m.family=?)",
            [room, family],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn attempts(db: &Connection, id: i64, project: i64) -> Result<Vec<Value>> {
    let mut stmt=db.prepare("SELECT u.turn,u.hint,u.opened,u.applied,u.skipped,u.decision,u.effect,
        substr(t.prompt,1,160),coalesce((SELECT feedback FROM method_reviews v WHERE v.note=u.note AND v.turn=t.seq
        ORDER BY revision DESC LIMIT 1),''),t.state,usage.tokens,usage.partial,
        (SELECT max(elapsed) FROM task_steps x WHERE x.turn=u.turn),
        EXISTS(SELECT 1 FROM change_steps s WHERE s.turn=u.turn AND (s.late OR s.stale)),
        (SELECT choice FROM method_tastes WHERE note=u.note AND turn=u.turn)
        FROM method_turns u JOIN turns t ON t.seq=u.turn JOIN rooms r ON r.id=t.room
        LEFT JOIN task_usage usage ON usage.turn=t.seq WHERE u.note=? AND r.project=? AND r.folder='inbox'
        AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=r.id)
        AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
        AND (r.id=(SELECT room FROM route_notes WHERE id=u.note) OR r.id NOT IN (SELECT room FROM local_context))
        ORDER BY u.turn DESC LIMIT 6")?;
    let rows=stmt.query_map([id,project],|r|Ok(json!({
        "turn":r.get::<_,i64>(0)?,"hint":r.get::<_,String>(1)?,"opened":r.get::<_,Option<i64>>(2)?,
        "used":r.get::<_,Option<i64>>(3)?,"skipped":r.get::<_,Option<i64>>(4)?,"reason":r.get::<_,Option<String>>(5)?,
        "effect":r.get::<_,Option<String>>(6)?,"question":r.get::<_,String>(7)?,"feedback":feedback_label(&r.get::<_,String>(8)?),
        "state":r.get::<_,String>(9)?,"tokens":r.get::<_,Option<i64>>(10)?,"partial":r.get::<_,Option<bool>>(11)?,
        "elapsed":r.get::<_,Option<i64>>(12)?,"historical":r.get::<_,bool>(13)?,"taste":r.get::<_,Option<String>>(14)?
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn attach(db: &Connection, page: &mut Value) -> Result<()> {
    for n in page["notes"].as_array_mut().into_iter().flatten() {
        if n["document"]["kind"] != "method" {
            continue;
        }
        let id = n["id"].as_i64().context("method")?;
        let row=db.query_row("SELECT body,version,revision,active,policy,previous,fingerprint,project
            FROM available_methods WHERE id=?",[id],|r|Ok((
                r.get::<_,String>(0)?,json!({"version":r.get::<_,i64>(1)?,"revision":r.get::<_,i64>(2)?,
                "active":r.get::<_,i64>(3)?,"policy":r.get::<_,String>(4)?,"previous":r.get::<_,i64>(5)?,
                "fingerprint":r.get::<_,String>(6)?}),r.get::<_,i64>(7)?
            ))).optional()?;
        if let Some((body, mut meta, project)) = row {
            n["revision"] = meta["revision"].clone();
            meta["card"] = serde_json::from_str(&body)?;
            meta["project"] = json!(project > 0);
            if let Some(previous) = meta["previous"].as_i64().filter(|id| *id > 0)
                && late_method(db, previous)?
            {
                meta["previousLate"] = json!(true);
            }
            meta["exam"] = exams::evidence(db, id)?;
            meta["shared"] = json!(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM portable_methods WHERE note=?)",
                [id],
                |r| r.get::<_, bool>(0)
            )?);
            if project > 0 && meta["exam"]["localOnly"] != true && meta["exam"]["objective"] == true
            {
                meta["portable"] = sharing::portable(db, id)?.unwrap_or_default();
            }
            meta["localOnly"] = json!(meta["exam"]["localOnly"] == true);
            if meta["policy"] == "project"
                && meta["active"] == id
                && meta["exam"]["eligible"] != true
            {
                meta["limited"] = json!(true);
            }
            meta["attempts"] = json!(attempts(db, id, project)?);
            meta["impacts"] = json!(impact::history(db, id, project)?);
            meta["unnoticed"]=db.query_row("SELECT t.seq,substr(t.prompt,1,160) FROM turns t
                JOIN route_notes n ON n.room=t.room WHERE n.id=? AND t.seq>n.turn AND t.state='complete' AND length(t.prompt)>0
                AND t.seq=(SELECT max(seq) FROM turns WHERE room=t.room AND state='complete')
                AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=t.seq)
                AND NOT EXISTS(SELECT 1 FROM change_steps s WHERE s.turn=t.seq AND (s.stale OR s.late))
                AND NOT EXISTS(SELECT 1 FROM method_turns u WHERE u.turn=t.seq AND u.note=n.id)
                ORDER BY t.seq DESC LIMIT 1",[id],|r|Ok(json!({"turn":r.get::<_,i64>(0)?,"question":r.get::<_,String>(1)?})))
                .optional()?.unwrap_or_default();
            n["method"] = meta;
        }
    }
    Ok(())
}
