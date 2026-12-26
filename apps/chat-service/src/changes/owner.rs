use super::*;

// A cheap badge in the authenticated room index. Fetch excerpts only if
// the owner opens the prompt, and recheck their visibility on every page.
pub fn status(db: &Connection, room: i64) -> Result<Value> {
    if room <= 0 {
        return Ok(Value::Null);
    }
    let (count, late) = db
        .prepare_cached(
            "SELECT count(*),coalesce(max(a.late),0)
        FROM change_steps a JOIN change_holds h ON h.turn=a.turn JOIN rooms r ON r.id=a.room
        WHERE a.room=? AND r.folder IN ('inbox','archive') AND r.project=a.project
        AND NOT a.stale AND h.level!='uncertain' AND NOT h.noted",
        )?
        .query_row([room], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)))?;
    let stamp = db
        .prepare_cached("SELECT token FROM change_stamps WHERE room=?")?
        .query_row([room], |r| r.get::<_, String>(0))
        .optional()?
        .unwrap_or_default();
    Ok(json!({"room":room,"count":count,"late":late,"local":local_room(db,room)?,"stamp":stamp}))
}

fn entry(db: &Connection, room: i64, after: i64, skip: i64) -> Result<Value> {
    let mut stmt = db.prepare_cached(
        "SELECT h.event,h.turn,h.level,c.kind,c.source,c.room,c.ref,s.isolated,
       substr(t.prompt,1,160),s.opened,s.late,s.project,r.folder FROM change_steps s
       JOIN rooms r ON r.id=s.room AND r.project=s.project JOIN turns t ON t.seq=s.turn
       JOIN change_holds h ON h.turn=s.turn JOIN change_stream c ON c.event=h.event
       WHERE s.room=?1 AND h.level!='uncertain' AND NOT h.noted AND NOT s.stale AND
        (?2=0 OR h.event<?2 OR (h.event=?2 AND h.turn<?3))
       ORDER BY h.event DESC,h.turn DESC LIMIT 2",
    )?;
    let mut rows = stmt.query([room, after, skip])?;
    let Some(r) = rows.next()? else {
        return Ok(Value::Null);
    };
    let (
        event,
        turn,
        level,
        kind,
        source,
        other,
        reference,
        private,
        task,
        basis,
        late,
        project,
        writable,
    ) = (
        r.get::<_, i64>(0)?,
        r.get::<_, i64>(1)?,
        r.get::<_, String>(2)?,
        r.get::<_, String>(3)?,
        r.get::<_, i64>(4)?,
        r.get::<_, i64>(5)?,
        r.get::<_, i64>(6)?,
        r.get::<_, bool>(7)?,
        r.get::<_, String>(8)?,
        r.get::<_, i64>(9)?,
        r.get::<_, bool>(10)?,
        r.get::<_, i64>(11)?,
        r.get::<_, String>(12)? == "inbox",
    );
    let mut info = json!({"event":event,"turn":turn,"task":task,"basis":basis,"late":late,"kind":kind,
    "more":rows.next()?.is_some(),"writable":writable,"can_dismiss":false,
    "reason":match level.as_str(){
        "hold"=>"另一条消息可能要求暂停这一步。",
        "revised"=>"这一步用到的条件可能已经更改。",
        "question" if kind=="flag"=>"助手认为这句话可能影响本轮，还需要你核对。",
        "input"=>"同名资料有新的选用记录。这一步仍然使用原先那份。",
        _=>"有新消息还没核对，先不操作设备。"
    }});
    if other != room && (private || local_room(db, other)?) {
        info["hidden"] = json!(true);
        return Ok(info);
    }
    if kind == "correction" {
        if let Some(quote) = db
            .query_row(
                "SELECT quote FROM current_corrections WHERE event=? AND project=?",
                [event, project],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            info["reason"] = json!("你更正过这一步的条件。请核对是否影响当前工作。");
            info["source_room"] = json!(other);
            info["source"] = json!(source);
            info["excerpt"] = json!(quote);
            info["complete"] = json!(true);
            info["can_dismiss"] = json!(writable && source != turn);
        } else {
            info["hidden"] = json!(true);
        }
        return Ok(info);
    }
    if kind == "supply" {
        info["reason"] = json!("加工条件有变。请在「路线与查证」核对清单，再决定是否继续。");
        info["excerpt"] = json!(
            db.query_row(
                "SELECT step FROM build_visible WHERE note=? AND project=?",
                [reference, project],
                |r| r.get::<_, String>(0)
            )
            .optional()?
        );
        return Ok(info);
    }
    if kind == "method_error" {
        info["reason"] = json!("这一步引用的旧结论有了更正。请先核对影响。");
        info["excerpt"] = json!(
            db.query_row(
                "SELECT substr(i.detail,1,500) FROM method_impact i
            JOIN history_turns h ON h.seq=i.turn AND h.origin=? AND NOT h.stale WHERE i.id=?",
                [project, reference],
                |r| r.get::<_, String>(0)
            )
            .optional()?
        );
        return Ok(info);
    }
    if kind == "preference" {
        info["excerpt"]=json!(db.query_row(
            "SELECT substr(p.body,1,320) FROM route_preferences p JOIN history_turns h ON h.seq=p.turn
             WHERE p.event=?1 AND h.project=?2 AND h.origin=?2 AND p.project=?2 AND NOT h.stale",
             [reference,project],|r|r.get::<_,String>(0)).optional()?);
        return Ok(info);
    }
    if kind == "selection" {
        let name=db.query_row("SELECT a.name || ' · 第 ' || m.number || ' 份原件' FROM assets a JOIN version_members m ON m.asset=a.id
          WHERE a.id=?1 AND a.project=?2 AND a.room IS NULL",[reference,project],|r|r.get::<_,String>(0)).optional()?;
        info["excerpt"] = json!(name);
        return Ok(info);
    }
    if kind == "queued" {
        info["excerpt"] = json!(
            db.query_row(
                "SELECT substr(w.body,1,240) FROM waiting w JOIN rooms r ON r.id=w.room
           WHERE w.id=? AND r.project=? AND r.folder='inbox'",
                [reference, project],
                |r| r.get::<_, String>(0)
            )
            .optional()?
        );
        return Ok(info);
    }
    let present = if kind == "review" {
        db.query_row(
            "SELECT CASE WHEN n.correction=0 THEN n.seq ELSE n.correction_turn END
            FROM history_reviews old JOIN history_current n ON n.node=old.node AND n.revision=old.id
            WHERE old.id=? AND old.project=?",
            [reference, project],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?
        .flatten()
    } else {
        Some(source)
    };
    if let Some(seq) = present {
        let origin=db.query_row("SELECT t.room,substr(t.prompt,1,320),h.state='complete'
            FROM history_turns h JOIN turns t ON t.seq=h.seq WHERE h.seq=?1 AND h.project=?2 AND h.origin=?2
             AND NOT h.stale AND (h.room=?4 OR (?3=0 AND h.room NOT IN (SELECT room FROM local_context)))",params![seq,project,private,room],
             |r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?))).optional()?;
        if let Some((id, quote, done)) = origin {
            info["source_room"] = json!(id);
            info["source"] = json!(seq);
            info["excerpt"] = json!(quote);
            info["complete"] = json!(done);
            info["can_dismiss"] = json!(writable && seq != turn && kind != "review");
        } else {
            info["hidden"] = json!(true)
        }
    } else {
        info["hidden"] = json!(true)
    }
    Ok(info)
}

fn request(db: &Connection, room: i64, project: i64, v: &Value) -> Result<Value> {
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    ensure!(
        room > 0 && v["id"] == room && crate::projects::active(&tx, project)?,
        "scope"
    );
    let folder = tx.query_row(
        "SELECT folder FROM rooms WHERE id=? AND project=? AND folder IN ('inbox','archive')",
        [room, project],
        |r| r.get::<_, String>(0),
    )?;
    let after = v["before"].as_i64().unwrap_or_default();
    let skip = v["skip"].as_i64().unwrap_or_default();
    let mut reset = false;
    if after > 0 || v["action"] != "show" {
        ensure!(v["stamp"] == status(&tx, room)?["stamp"], "changed");
    }
    match v["action"].as_str() {
        Some("show") => (),
        Some(action @ ("dismiss" | "noted")) => {
            ensure!(folder == "inbox", "readonly");
            let shown = entry(&tx, room, after, skip)?;
            ensure!(
                (action == "noted" || shown["can_dismiss"] == true)
                    && shown["event"] == v["change"]
                    && shown["turn"] == v["turn"],
                "changed"
            );
            ensure!(
                tx.execute(
                    if action=="noted" {"UPDATE change_alerts SET noted=1 WHERE event=? AND turn=? AND dismissed=0"}else{"UPDATE change_alerts SET dismissed=1 WHERE event=? AND turn=? AND dismissed=0"},
                    params![v["change"].as_i64().context("event")?, v["turn"].as_i64().context("turn")?]
                )? == 1,
                "changed"
            );
            reset = true;
        }
        _ => anyhow::bail!("action"),
    }
    let next = if reset {
        entry(&tx, room, 0, 0)?
    } else {
        entry(&tx, room, after, skip)?
    };
    let reply = json!({"ok":true,"invalidations":crate::history_graph::invalidations(&tx)?,"status":status(&tx,room)?,"entry":next,"before":if reset{0}else{after},"skip":if reset{0}else{skip}});
    tx.commit()?;
    Ok(reply)
}

pub fn command(db: &Connection, room: i64, project: i64, v: &Value) -> Value {
    let mut value = request(db, room, project, v).unwrap_or_else(|_| json!({"ok":false}));
    value["event"] = json!("changes");
    value["id"] = json!(room);
    value["key"] = json!(v["key"].as_str().filter(|s| s.len() <= 80));
    value
}
