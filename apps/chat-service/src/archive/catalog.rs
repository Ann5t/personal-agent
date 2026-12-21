use super::*;
const PAGE: usize = 22;
const SEGMENT: i64 = 2400;

pub(super) fn index(db: &Connection, device: &str, v: &Value) -> Result<Value> {
    let q = v["query"].as_str().unwrap_or("").trim();
    let kind = v["kind"].as_str().unwrap_or("");
    let focus = v["focus"].as_i64().unwrap_or_default();
    let offset = v["offset"].as_i64().unwrap_or_default();
    let filter = v["source"].as_str().unwrap_or("");
    ensure!(
        q.len() <= 1024
            && offset >= 0
            && filter.len() <= 64
            && (KINDS.contains(&kind)
                || matches!(
                    kind,
                    "" | "clue" | "pending" | "versions" | "sources" | "group" | "thread"
                )),
        "filter"
    );
    let mut items = vec![];
    let pending: i64 = db.query_row(
        "SELECT count(*) FROM old_packs WHERE device=? AND phase!='ready'",
        [device],
        |r| r.get(0),
    )?;
    if kind == "pending" || kind == "sources" {
        let mut stmt=db.prepare(if kind=="pending"{
   "SELECT id,source,label,phase FROM old_packs WHERE device=?1 AND phase!='ready' ORDER BY id DESC LIMIT 23 OFFSET ?2"
  }else{
   "SELECT max(id),source,label,'source' FROM old_packs WHERE phase='ready' AND ?1!='' GROUP BY source ORDER BY max(id) DESC LIMIT 23 OFFSET ?2"
  })?;
        for item in stmt.query_map(params![device, offset], |r| {
            Ok(
                json!({"id":r.get::<_,i64>(0)?,"source":r.get::<_,String>(1)?,
   "title":r.get::<_,String>(2)?,"kind":r.get::<_,String>(3)?}),
            )
        })? {
            items.push(item?)
        }
    } else {
        let mut args = [String::new(), String::new(), String::new()];
        if matches!(kind, "group" | "thread" | "versions") {
            args = db.query_row(
                "SELECT source,kind,uid FROM old_history WHERE id=?",
                [focus],
                |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?]),
            )?;
            ensure!(
                (kind != "group" || args[1] == "project")
                    && (kind != "thread" || args[1] == "chat"),
                "scope"
            );
        }
        let from = if kind == "versions" {
            "old_history"
        } else {
            "old_current"
        };
        let order = match kind {
            "thread" => "ordinal,id",
            "" if q.is_empty() => {
                "CASE kind WHEN 'chat' THEN 1 WHEN 'project' THEN 2 WHEN 'memory' THEN 3 WHEN 'task' THEN 4 ELSE 5 END,id DESC"
            }
            _ => "id DESC",
        };
        let mut stmt = db.prepare(&format!(
            "SELECT id,kind,substr(title,1,128),
  substr(body, CASE WHEN ?2='' THEN 1 ELSE max(1,instr(lower(body),lower(?2))-28) END, CASE WHEN ?1='thread' THEN 1000 ELSE 125 END),
  label,stamp,role,state,selected,source,digest!='',uid,length(body),project
  FROM {from} WHERE (?3='' OR source=?3)
    AND (CASE ?1 WHEN '' THEN (kind!='message' OR ?2!='')
     WHEN 'clue' THEN (kind='memory' OR hint=1)
     WHEN 'versions' THEN (source=?4 AND kind=?5 AND uid=?6)
     WHEN 'group' THEN (source=?4 AND project=?6 AND kind!='message')
     WHEN 'thread' THEN (source=?4 AND chat=?6 AND kind='message')
     ELSE kind=?1 END)
    AND (?2='' OR instr(lower(title),lower(?2)) OR instr(lower(body),lower(?2))
         OR instr(lower(label),lower(?2)) OR instr(lower(uid),lower(?2)))
  ORDER BY {order} LIMIT 23 OFFSET ?7"
        ))?;
        let mut rows = stmt.query(params![kind, q, filter, args[0], args[1], args[2], offset])?;
        while let Some(r) = rows.next()? {
            let t = |i| r.get::<_, String>(i);
            let mut snippet = t(3)?;
            if t(1)? == "project" && snippet.is_empty() {
                let (chats,files,example):(i64,i64,String)=db.prepare_cached(
                  "SELECT count(*) FILTER(WHERE kind='chat'),count(*) FILTER(WHERE kind='file'),
                      coalesce(max(CASE WHEN kind='chat' THEN substr(title,1,38) END),
                      max(CASE WHEN kind='file' THEN substr(title,1,38) END),'')
                   FROM old_current WHERE source=? AND project=? AND kind IN ('chat','file')")?
                  .query_row(params![t(9)?,t(11)?],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
                snippet = format!("{chats} 条对话 · {files} 个附件");
                if !example.is_empty() {
                    snippet.push_str(" · ");
                    snippet.push_str(&example);
                } else {
                    snippet.push_str(&format!(" · 编号 {}", r.get::<_, i64>(0)?));
                }
            }
            items.push(
                json!({"id":r.get::<_,i64>(0)?,"kind":t(1)?,"title":t(2)?,"snippet":snippet,
    "label":t(4)?,"at":t(5)?,"role":t(6)?,"state":t(7)?,"selected":r.get::<_,bool>(8)?,
    "source":t(9)?,"original":r.get::<_,bool>(10)?,"uid":t(11)?,"length":r.get::<_,i64>(12)?,"project":t(13)?}),
            );
        }
    }
    let more = items.len() > PAGE;
    items.truncate(PAGE);
    Ok(
        json!({"mode":"list","items":items,"offset":offset,"pending":pending,"more":more,"next":offset+PAGE as i64}),
    )
}

pub(super) fn detail(db: &Connection, id: i64, offset: i64) -> Result<Value> {
    ensure!((0..=4194304).contains(&offset), "range");
    let mut record=db.query_row(
 "SELECT source,kind,uid,title,substr(body,?2+1,?3),length(body),label,stamp,role,state,
 chat,project,node,parent,original,digest,size,coalesce((SELECT selected FROM old_heads WHERE id=?1),selected),hint FROM old_history WHERE id=?1",
 params![id,offset,SEGMENT],|r|{
  let s=|i|r.get::<_,String>(i);
  Ok(json!({"mode":"read","id":id,"source":s(0)?,"kind":s(1)?,"uid":s(2)?,"title":s(3)?,
  "body":s(4)?,"length":r.get::<_,i64>(5)?,"label":s(6)?,"at":s(7)?,"role":s(8)?,
  "state":s(9)?,"chat":s(10)?,"project":s(11)?,"node":s(12)?,"parent":s(13)?,"original":s(14)?,
  "digest":s(15)?,"bytes":r.get::<_,i64>(16)?,"selected":r.get::<_,bool>(17)?,"hint":r.get::<_,bool>(18)?,
  "offset":offset,"next":offset+SEGMENT}))
 })?;
    record["more"] = json!(record["next"].as_i64() < record["length"].as_i64());
    let s = |key: &str| record[key].as_str().unwrap_or_default();
    let source = s("source");
    let uid = s("uid");
    let kind = s("kind");
    let chat = if kind == "chat" { uid } else { s("chat") };
    let project = if kind == "project" { uid } else { s("project") };
    let link = |k: &str, u: &str| -> Result<i64> {
        if u.is_empty() {
            return Ok(0);
        }
        Ok(db
            .query_row(
                "SELECT id FROM old_current WHERE source=? AND kind=? AND uid=?",
                params![source, k, u],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default())
    };
    let latest = link(kind, uid)?;
    let chat_id = link("chat", chat)?;
    let project_id = link("project", project)?;
    let count: i64 = db.query_row(
        "SELECT count(*) FROM old_history WHERE source=? AND kind=? AND uid=?",
        params![source, kind, uid],
        |r| r.get(0),
    )?;
    let (files,missing):(i64,i64)=db.query_row(
 "SELECT count(nullif(digest,'')),count(*)-count(nullif(digest,'')) FROM old_branch_files WHERE source=?1
 AND ((?2!='' AND project=?2 AND chat='') OR (?3!='' AND chat=?3 AND (project=?2 OR project='')))",
 params![source,project,chat],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let (chosen, total): (i64, i64) = if chat.is_empty() {
        (0, 0)
    } else {
        db.query_row(
  "SELECT coalesce(sum(selected),0),count(*) FROM old_current WHERE source=? AND chat=? AND kind='message'",
  params![source,chat],|r|Ok((r.get(0)?,r.get(1)?)))?
    };
    let siblings: i64 = if kind == "memory" && !s("title").is_empty() {
        db.query_row(
            "SELECT count(*) FROM old_current WHERE kind='memory' AND title=? AND id!=?",
            params![s("title"), id],
            |r| r.get(0),
        )?
    } else {
        0
    };
    let adopted: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM old_links WHERE source=? AND kind='memory' AND uid=?)",
        params![source, json!([kind, uid]).to_string()],
        |r| r.get(0),
    )?;
    let origin = |k: &str, id: &str| -> Result<String> {
        if id.is_empty() {
            return Ok(String::new());
        }
        Ok(db
            .query_row(
                "SELECT substr(title,1,150) FROM old_current WHERE source=? AND kind=? AND uid=?",
                params![source, k, id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default())
    };
    let name = origin("project", project)?;
    let conversation = origin("chat", chat)?;
    let version = stamp(db, source)?;
    for (k, n) in [
        ("chat_id", chat_id),
        ("project_id", project_id),
        ("latest", latest),
        ("versions", count),
        ("available", files),
        ("missing", missing),
        ("selected_count", chosen),
        ("messages", total),
        ("related", siblings),
    ] {
        record[k] = n.into();
    }
    record["stamp"] = version.into();
    record["adopted"] = adopted.into();
    record["project_name"] = name.into();
    record["chat_title"] = conversation.into();
    Ok(record)
}

pub(super) fn stamp(db: &Connection, source: &str) -> Result<String> {
    let (latest, total): (i64, i64) = db.query_row(
        "SELECT coalesce((SELECT count(*) FROM old_packs WHERE source=?1 AND phase='ready'),0),
        (SELECT count(*) FROM old_removed WHERE source=?1)",
        [source],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(format!("{latest}/{total}"))
}

pub(super) fn forget(db: &Connection, id: i64, v: &Value) -> Result<Value> {
    let tx = db.unchecked_transaction()?;
    let whole = v["action"] == "forget_source";
    let (source, kind, uid): (String, String, String) = if whole {
        tx.query_row(
            "SELECT source,'source','' FROM old_packs WHERE id=? AND phase='ready'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?
    } else {
        tx.query_row(
            "SELECT source,kind,uid FROM old_current WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?
    };
    ensure!(
        v["confirm"] == true
            && if whole {
                v["source"] == source
                    && tx.query_row(
                        "SELECT max(id)=? FROM old_packs WHERE source=? AND phase='ready'",
                        params![id, source],
                        |r| r.get(0),
                    )?
            } else {
                v["stamp"] == stamp(&tx, &source)?
            },
        "changed"
    );
    ensure!(
        !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM old_packs WHERE source=? AND phase IN ('read','review'))",
            [&source],
            |r| r.get::<_, bool>(0)
        )?,
        "busy"
    );
    tx.execute(
        "INSERT OR IGNORE INTO old_removed VALUES(?,?,?)",
        params![source, kind, uid],
    )?;
    if whole {
        tx.execute("DELETE FROM old_packs WHERE source=?", [&source])?;
        tx.execute("DELETE FROM old_links WHERE source=?", [&source])?;
    } else {
        // Tombstone children too. A later old package with a changed parent must
        // not bring back a deleted attachment or an edited chat branch.
        let mut children=tx.prepare("SELECT DISTINCT uid FROM old_data WHERE source=? AND kind='chat' AND project=? AND ?!=''")?;
        let chats = if kind == "project" {
            children
                .query_map(params![source, uid, uid], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            vec![]
        };
        drop(children);
        for child in chats {
            tx.execute(
                "INSERT OR IGNORE INTO old_removed VALUES(?,'chat',?)",
                params![source, child],
            )?;
        }
        tx.execute("INSERT OR IGNORE INTO old_removed SELECT source,kind,uid FROM old_data d WHERE d.source=?1
     AND ((?2='project' AND project=?3) OR EXISTS(SELECT 1 FROM old_removed r WHERE r.source=?1 AND r.kind='chat' AND r.uid=d.chat))",
     params![source,kind,uid])?;
        tx.execute(
            "DELETE FROM old_links WHERE source=?1 AND kind IN ('chat','with')
             AND uid IN (SELECT d.chat FROM old_current d JOIN old_removed r
                ON r.source=d.source AND r.kind=d.kind AND r.uid=d.uid
                WHERE d.source=?1 AND d.kind='message' AND d.selected)",
            [&source],
        )?;
        tx.execute("DELETE FROM old_data WHERE source=?1 AND EXISTS
      (SELECT 1 FROM old_removed r WHERE r.source=?1 AND r.kind=old_data.kind AND r.uid=old_data.uid)",[&source])?;
    }
    prune(&tx)?;
    tx.commit()?;
    Ok(json!({"mode":"forgotten"}))
}
