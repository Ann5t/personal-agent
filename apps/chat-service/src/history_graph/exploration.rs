//! One page of explicitly requested evidence. A stage is an entry point,
//! not a statement by the owner. Recheck each actual node at publication.
use super::*;

pub(crate) fn setting(db: &Connection) -> Result<Value> {
    Ok(db.query_row(
        "SELECT enabled,rev FROM exploration_recall WHERE id=1",
        [],
        |r| Ok(json!({"enabled":r.get::<_,bool>(0)?,"revision":r.get::<_,i64>(1)?})),
    )?)
}
pub(crate) fn set(db: &Connection, revision: i64, value: bool) -> Result<bool> {
    Ok(db.execute(
        "UPDATE exploration_recall SET enabled=?,rev=rev+1 WHERE id=1 AND rev=? AND enabled!=?",
        params![value, revision, value],
    )? == 1)
}

pub(crate) fn evidence(db: &Connection, project: i64, id: i64) -> Result<Option<Value>> {
    let raw=db.prepare_cached("SELECT n.seq,n.kind,n.project,n.ref,n.created,n.revision,n.adopted,n.correction,
         CASE n.kind WHEN 'user' THEN t.prompt WHEN 'assistant' THEN t.reply ELSE '' END,
         CASE WHEN n.project=0 THEN '独立对话' ELSE p.name END,n.room
       FROM research_nodes n JOIN turns t ON t.seq=n.seq LEFT JOIN projects p ON p.id=n.project
       WHERE n.node=?1 AND (n.project=?2 OR (SELECT enabled FROM exploration_recall))
         AND EXISTS(SELECT 1 FROM follows WHERE project=?2 AND allowed)")?
      .query_row([id,project],|r|Ok((json!({"node":id,"turn":r.get::<_,i64>(0)?,
         "kind":r.get::<_,String>(1)?,"project":r.get::<_,i64>(2)?,"recorded_at":r.get::<_,Option<i64>>(4)?,
         "revision":r.get::<_,i64>(5)?,"adopted":r.get::<_,bool>(6)?,"corrected":r.get::<_,i64>(7)?!=0,
         "scope":r.get::<_,Option<String>>(9)?,"room":r.get::<_,i64>(10)?}),
         r.get::<_,i64>(3)?,r.get::<_,String>(8)?))).optional()?;
    let Some((mut item, reference, mut text)) = raw else {
        return Ok(None);
    };
    let kind = item["kind"].as_str().context("kind")?.to_owned();
    if !matches!(kind.as_str(), "user" | "assistant") {
        text = detail::excerpt(db, &kind, reference, &mut item)?;
    }
    if kind == "user" {
        item["timing"] = timing::frame(&text, item["recorded_at"].as_i64());
    }
    item["role"] = json!(detail::label(&kind));
    item["text"] = json!(text);
    Ok(Some(item))
}

pub(crate) fn read(db: &Connection, project: i64, v: &Value) -> Result<Value> {
    let tx = db.unchecked_transaction()?;
    ensure!(crate::discovery::allowed(&tx, project), "no grant");
    let broad = setting(&tx)?["enabled"] == true;
    let after = v["after"].as_i64().unwrap_or(i64::MAX);
    let near = v["near"].as_i64().unwrap_or_default();
    let exact = v["node"].as_i64().unwrap_or_default();
    let needle = v["query"].as_str().unwrap_or("").trim().to_lowercase();
    ensure!(
        needle.chars().count() <= 240 && after > 0 && near >= 0 && exact >= 0,
        "cursor"
    );
    let global = broad && v["outside"] == true;
    let mut items = vec![];
    let mut next = None;
    if exact > 0 {
        if let Some(x) = evidence(&tx, project, exact)? {
            items.push(x);
        }
    } else {
        let focus = if near > 0 {
            evidence(&tx, project, near)?.context("no longer available")?["turn"]
                .as_i64()
                .context("focus")?
        } else {
            0
        };
        // Keep side and time for each edge. The reverse lookup must not
        // reduce a directed dependency to a 'same topic' relationship.
        let mut q=tx.prepare_cached("WITH edges(other,kind,direction,stamp) AS MATERIALIZED (
            SELECT dest,kind,'out',created FROM research_relations WHERE ?2>0 AND src=?2
            UNION ALL SELECT src,kind,'in',created FROM research_relations WHERE ?2>0 AND dest=?2)
           SELECT n.node, n.seq=?2, (SELECT json_group_array(json_object('role',kind,'direction',direction,'time',stamp))
              FROM edges WHERE other=n.seq)
           FROM history_events h CROSS JOIN research_nodes n ON n.node=h.id JOIN turns t ON n.seq=t.seq
           WHERE h.id<?1 AND (n.project=?3 OR ?4)
           AND (?2=0 OR n.seq=?2 OR n.seq IN (SELECT other FROM edges))
           AND (?5='' OR instr(lower(t.prompt),?5)>0 OR instr(lower(t.reply),?5)>0)
           ORDER BY h.id DESC LIMIT 13")?;
        let mut rows = q.query(params![
            after,
            focus,
            project,
            global || (near > 0 && broad),
            needle
        ])?;
        while let Some(r) = rows.next()? {
            if items.len() == 12 {
                next = items.last().and_then(|v: &Value| v["node"].as_i64());
                break;
            }
            let Some(mut item) = evidence(&tx, project, r.get(0)?)? else {
                continue;
            };
            item["edges"] = serde_json::from_str(r.get_ref(2)?.as_str()?)?;
            item["same_stage"] = json!(r.get::<_, bool>(1)?);
            let text = item["text"].as_str().context("body")?;
            let lower = text.to_lowercase();
            let at = lower
                .find(&needle)
                .map(|p| lower[..p].chars().count().saturating_sub(36))
                .unwrap_or_default();
            item["preview"] = json!(text.chars().skip(at).take(144).collect::<String>());
            item.as_object_mut().unwrap().remove("text");
            items.push(item);
        }
    }
    tx.commit()?;
    Ok(json!({"nodes":items,"before":next,"outside_available":broad}))
}
