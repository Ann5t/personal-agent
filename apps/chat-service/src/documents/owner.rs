use super::*;

pub(crate) fn decorate(db: &Connection, room: i64, turns: &mut [Value]) -> Result<()> {
    if room == 0 || turns.is_empty() {
        return Ok(());
    }
    tracking::decorate(db, room, turns)?;
    let mut q = db.prepare_cached(
        "SELECT l.turn,l.doc,l.version,l.linked,l.reason,
        (SELECT max(version) FROM document_prints p WHERE p.doc=l.doc)
        FROM document_views l WHERE l.entry=?1 AND l.turn BETWEEN ?2 AND ?3 ORDER BY l.turn,l.doc",
    )?;
    let mut map: HashMap<_, _> = turns
        .iter_mut()
        .filter_map(|r| Some((r["seq"].as_i64()?, r)))
        .collect();
    let Some(&low) = map.keys().min() else {
        return Ok(());
    };
    let high = *map.keys().max().unwrap();
    let mut rows = q.query([room, low, high])?;
    while let Some(r) = rows.next()? {
        let Some(t) = map.get_mut(&r.get::<_, i64>(0)?) else {
            continue;
        };
        let (doc, version) = (r.get(1)?, r.get(2)?);
        let (title, _) = current(db, doc, version)?;
        if !t["documents"].is_array() {
            t["documents"] = json!([]);
        }
        t["documents"].as_array_mut().unwrap().push(json!({
            "doc":doc,"title":title,"version":version,"linked":r.get::<_,i64>(3)?,
            "reason":r.get::<_,String>(4)?,"print":r.get::<_,Option<i64>>(5)?}));
    }
    Ok(())
}

fn owner_view(db: &Connection, room: i64, doc: i64) -> Result<Access> {
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM document_entries WHERE entry=? AND doc=?)",
        [room, doc],
        |r| r.get::<_, bool>(0),
    )? {
        return access(db, room, doc, true);
    }
    // The citation grants an owner-only reading surface, never model access.
    let version = db.query_row(
        "SELECT version FROM document_views WHERE entry=? AND doc=? LIMIT 1",
        [room, doc],
        |r| r.get(0),
    )?;
    Ok(Access {
        doc,
        version,
        edit: false,
    })
}

pub(crate) fn check_print(db: &Connection, room: i64, doc: i64, version: i64) -> Result<String> {
    owner_view(db, room, doc)?;
    Ok(db.query_row(
        "SELECT sha FROM document_prints WHERE doc=? AND version=?",
        [doc, version],
        |r| r.get(0),
    )?)
}

pub(crate) fn download(db: &Connection, room: i64, device: &str, v: &Value) -> Result<String> {
    let tx = db.unchecked_transaction()?;
    ensure!(
        device_ok(&tx, device)? && v["room"] == room,
        "wrong context"
    );
    let doc = positive(v, "doc")?;
    let version = positive(v, "version")?;
    let sha = check_print(&tx, room, doc, version)?;
    ensure!(v["sha"] == sha, "edition changed");
    let paper = paper::render(&parts(&tx, doc, version)?, version)?;
    ensure!(
        sha256_text(&paper.html) == sha,
        "print no longer reproducible"
    );
    tx.commit()?;
    Ok(paper.html)
}

fn page(db: &Connection, a: &Access, version: i64, at: usize, review: i64) -> Result<Value> {
    let doc = a.doc;
    let (title, limit) = current(db, doc, version)?;
    let rows = parts(db, doc, version)?;
    let mut entries = vec![];
    let mut count = 0;
    for p in &rows {
        if p.body.is_empty() {
            continue;
        }
        if count >= at && entries.len() < 12 {
            entries.push(p.value())
        }
        count += 1;
    }
    let detail = db.query_row(
        "SELECT CASE WHEN hidden THEN '已保存的修订，讨论来源暂不可用'
            WHEN EXISTS(SELECT 1 FROM turns t WHERE t.seq=author AND t.state IN ('interrupted','failed'))
            THEN detail||' · 回复中断，已保留草稿，请核对' ELSE detail END,created,CASE WHEN hidden THEN -1 ELSE author END,
        (SELECT max(version) FROM document_versions WHERE doc=?1 AND version<?2),
        (SELECT min(version) FROM document_versions WHERE doc=?1 AND version>?2),
        (SELECT max(version) FROM document_prints WHERE doc=?1)
        FROM document_versions, (SELECT EXISTS(SELECT 1 FROM document_hidden_versions
         WHERE doc=?1 AND version=?2) AS hidden) WHERE doc=?1 AND version=?2",
        [doc, version],
        |r| {
            Ok(
                json!({"description":r.get::<_,String>(0)?,"created":r.get::<_,i64>(1)?,
          "author":r.get::<_,i64>(2)?,"previous":r.get::<_,Option<i64>>(3)?,
          "next":r.get::<_,Option<i64>>(4)?,"last_print":r.get::<_,Option<i64>>(5)?}),
            )
        },
    )?;
    let printed = db
        .query_row(
            "SELECT sha,pages,bytes FROM document_prints WHERE doc=? AND version=?",
            [doc, version],
            |r| {
                Ok(
                    json!({"sha":r.get::<_,String>(0)?,"pages":r.get::<_,i64>(1)?,
           "bytes":r.get::<_,i64>(2)?}),
                )
            },
        )
        .optional()?;
    let layout = match paper::render(&rows, version) {
        Ok(ed) => ed.summary(limit),
        Err(_) => {
            json!({"fits":false,"max_pages":limit,"error":"正文为空或过长，请补充内容或分册。"})
        }
    };
    let mut reviews = vec![];
    let mut pending = 0;
    if version == a.version {
        pending = db.query_row(
            "SELECT count(*) FROM document_visible_reviews WHERE doc=? AND decision IS NULL",
            [doc],
            |r| r.get::<_, i64>(0),
        )?;
        let mut query = db.prepare_cached(
            "SELECT id,part,reason,proposed,based,seen FROM document_visible_reviews
          WHERE doc=? AND decision IS NULL ORDER BY id DESC LIMIT 4 OFFSET ?",
        )?;
        let mut result = query.query([doc, review])?;
        while let Some(r) = result.next()? {
            let id = r.get::<_, i64>(1)?;
            if let Some(p) = rows.iter().find(|p| p.id == id) {
                reviews.push(json!({"id":r.get::<_,i64>(0)?,"part":id,
                    "reason":r.get::<_,String>(2)?,"proposed":r.get::<_,String>(3)?,
                    "based":r.get::<_,i64>(4)?,"seen":p.version,"current":p.body,
                    "outdated":p.version!=r.get::<_,i64>(5)?}));
            }
        }
    }
    Ok(
        json!({"doc":doc,"title":title,"version":version,"current":a.version,"writable":a.edit && version==a.version,
        "can_reuse":a.edit && version<a.version,
        "can_mark":a.edit,"parts":entries,"count":count,"at":at,"print":printed,"layout":layout,"detail":detail,
        "suggestions":reviews,"review":review,"pending":pending,"follow":tracking::describe(db,doc,version)?}),
    )
}

pub(crate) fn command(db: &Connection, room: i64, device: &str, v: &Value) -> Result<Value> {
    let tx = immediate(db)?;
    ensure!(
        room > 0 && v["room"] == room && device_ok(&tx, device)?,
        "device or room"
    );
    let doc = positive(v, "doc")?;
    let mut a = owner_view(&tx, room, doc)?;
    let action = text(v, "action", 16)?;
    let mut changed = false;
    let mut replay = false;
    let mut note = "";
    if action != "read" {
        ensure!(a.edit, "read only");
        let key = text(v, "key", 128)?;
        let origin = format!("peer/{device}");
        let signature = sha256_text(&v.to_string());
        if let Some((accepted, _)) = receipt(&tx, &origin, key, &signature)? {
            ensure!(accepted == doc, "receipt");
            replay = true;
        } else {
            let before = a.version;
            let version = match action {
                "edit" => {
                    let result = editing::apply(&tx, &a, 0, v, "手动修改")?;
                    if result["rebased"] == true {
                        note = "已合并其他段落的更新。";
                    }
                    positive(&result, "version")?
                }
                "accept" | "dismiss" => editing::review(&tx, &a, v)?,
                "printed" | "stop_follow" | "retry" => {
                    note = tracking::owner_action(&tx, &a, v)?;
                    before
                }
                "publish" => {
                    let answer = paper::publish(&tx, &a, positive(v, "base")?)?;
                    if answer["published"] == false {
                        note = "超出页数，保留上一份打印版。";
                    } else {
                        note = "已生成可打印的文件。";
                    }
                    before
                }
                _ => bail!("action"),
            };
            remember(&tx, &origin, key, &signature, doc, version)?;
            a.version = version;
            changed = before != version
                || matches!(
                    action,
                    "dismiss" | "accept" | "publish" | "printed" | "stop_follow" | "retry"
                );
        }
    }
    let ver = if action == "read" {
        v["version"]
            .as_i64()
            .filter(|n| *n > 0)
            .unwrap_or(a.version)
    } else {
        a.version
    };
    let at = v["at"].as_u64().unwrap_or_default().min(20000) as usize;
    let review = v["review"].as_u64().unwrap_or_default().min(1000000) as i64;
    let mut data = page(&tx, &a, ver, at, review)?;
    // Both manuscripts have their own edit history. Offer a switch only
    // from a room that can actually open both.
    if let Some((id,name))=tx.query_row(
        "SELECT l.doc,CASE WHEN w.doc=?1 THEN '打开考场摘录' ELSE '打开完整稿' END
         FROM document_runs r JOIN document_tasks w ON w.id=r.task
         JOIN document_entries l ON l.entry=?2 AND l.doc=CASE WHEN w.doc=?1 THEN r.companion ELSE w.doc END
         WHERE (w.doc=?1 OR r.companion=?1) AND r.companion IS NOT NULL AND r.state='applied'
         ORDER BY r.id DESC LIMIT 1",[doc,room],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional()?{
        data["other"]=json!({"doc":id,"label":name});
    }
    if let Some(compare) = v["compare"].as_i64().filter(|id| *id > 0) {
        data["compare"] = parts(&tx, doc, ver)?
            .into_iter()
            .find(|p| p.id == compare)
            .context("missing original")?
            .value();
    }
    data["changed"] = json!(changed);
    data["replay"] = json!(replay);
    data["note"] = json!(note);
    tx.commit()?;
    Ok(data)
}
