//! An ordinary conversation can get one explicit inspection. A visible
//! candidate is a projection, not a subscription or even a stored work item.
use super::*;

pub fn inspection(db: &Connection, room: i64) -> Result<Value> {
    let Some((source, project)) = db
        .query_row(
            "SELECT t.seq,r.project FROM turns t JOIN rooms r ON r.id=t.room
        WHERE r.id=?1 AND r.folder='inbox' AND t.state='complete' AND t.prompt!=''
        AND NOT EXISTS(SELECT 1 FROM discoveries WHERE room=?1)
        AND NOT EXISTS(SELECT 1 FROM project_folders WHERE room=?1)
        ORDER BY t.seq DESC LIMIT 1",
            [room],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?
    else {
        return Ok(Value::Null);
    };
    let mut v = status(db, room)?;
    if v["source"] != source && v["active"] != true {
        v = json!({"item":source,"source":source,"project":project,"revision":0,"can_assign":true});
    }
    v["manual"] = json!(true);
    if v["active"] != true && !super::can_inspect(db, source)? {
        v["can_assign"] = false.into();
        v["label"] = "这轮答复已过期或依据有变动，请先核对变动或取得新答复。".into();
    }
    let busy = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE room=? AND state='running')",
        [room],
        |r| r.get::<_, bool>(0),
    )?;
    if busy && v["active"] != true {
        return Ok(Value::Null);
    }
    Ok(v)
}

pub(super) fn manual(store: &Store, room: i64, v: &Value) -> Result<()> {
    let request = v["key"].as_str().context("key")?;
    let action = v["action"].as_str().context("action")?;
    ensure!(matches!(action, "assign" | "stop"), "one check only");
    let source = v["source"].as_i64().context("source")?;
    let step = v["step"].as_i64().unwrap_or_default();
    let scope = v["scope"].as_str().unwrap_or_default().trim();
    let scope = if action == "assign" && scope.is_empty() {
        "请核对这轮问答的依据、反例和遗漏"
    } else {
        scope
    };
    let tx =
        rusqlite::Transaction::new_unchecked(&store.db, rusqlite::TransactionBehavior::Immediate)?;
    let rev = v["revision"].as_i64().context("revision")?;
    let replay = tx
        .query_row(
            "SELECT item,expected FROM work_actions a JOIN work_items w ON a.item=w.id
        WHERE a.device=? AND a.request=? AND w.source=? AND w.room=?",
            params![store.device, request, source, room],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    let (item, expected) = if let Some(known) = replay {
        known
    } else {
        let current = inspection(&tx, room)?;
        ensure!(
            current["source"] == source
                && current["project"] == store.project
                && room == store.active,
            "stale scope"
        );
        if action == "assign" {
            ensure!(
                current["can_assign"] == true && current["revision"] == rev,
                "stale check"
            );
        }
        if rev == 0 {
            ensure!(action == "assign", "stale revision");
            tx.execute(
                "INSERT INTO work_items(room,source,project) VALUES(?,?,?)",
                [room, source, store.project],
            )?;
            (tx.last_insert_rowid(), 1)
        } else {
            (current["item"].as_i64().context("item")?, rev)
        }
    };
    change(
        &tx,
        &Change {
            device: &store.device,
            room,
            item,
            request,
            expected,
            action,
            step,
            scope,
        },
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn publish(tx: &Connection, room: i64, item: i64, body: &str) -> Result<i64> {
    let (source,question): (i64,String) = tx.query_row(
        "SELECT w.source,substr(t.prompt,1,60) FROM work_visible w JOIN turns t ON t.seq=w.source WHERE w.id=? AND w.room=?",
        [item, room],
        |r| Ok((r.get(0)?,r.get(1)?)),
    )?;
    // The reviewer sees plain conversation text, not the result cards. Read
    // only this turn's receipts here, in the transaction publishing the check.
    // Neither filenames nor file data are added to the model input.
    let (generated, available): (i64, i64) = tx.query_row(
        "SELECT count(*),count(a.id) FROM calculations c
         JOIN turns t ON t.seq=c.turn JOIN rooms r ON r.id=t.room
         LEFT JOIN assets a ON a.id=c.asset AND a.turn=t.seq AND a.room=t.room
           AND a.project=r.project AND a.kind!='loading'
           AND a.bytes=coalesce((SELECT sum(length(data)) FROM parts WHERE asset=a.id),0)
         WHERE c.turn=? AND t.room=? AND c.state='complete' AND c.asset IS NOT NULL",
        [source, room],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let files = if generated > 0 {
        format!(
            "本轮计算生成 {generated} 个文件，核对时 {available} 个可下载。未检查文件内容和本机保存情况。\n\n"
        )
    } else {
        String::new()
    };
    let seq: i64 = tx.query_row(
        "INSERT INTO turns(seq,room,prompt,reply,state)
        VALUES((SELECT high+1 FROM chat_ids WHERE kind='turn'),?,'',?,'complete') RETURNING seq",
        params![
            room,
            format!(
                "这一次核对 · {}\n\n{files}{body}",
                question.split_whitespace().collect::<Vec<_>>().join(" ")
            )
        ],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO context_links(turn,source) VALUES(?,?)",
        [seq, source],
    )?;
    tx.execute("UPDATE rooms SET last_seq=? WHERE id=?", [seq, room])?;
    tx.execute(
        "INSERT OR REPLACE INTO attention(room,seq,kind) VALUES(?,?,'complete')",
        [room, seq],
    )?;
    Ok(seq)
}
