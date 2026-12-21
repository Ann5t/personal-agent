use super::*;
use crate::store::sha256_hex as digest;

pub(crate) fn bind(db: &Connection, room: i64, turn: i64, s: &Value) -> Result<Value> {
    Ok(match s["source"].as_str() {
        Some("report") => {
            let excerpt = text(s, "excerpt", 900)?;
            let raw = db.query_row(
                "SELECT prompt FROM turns WHERE seq=? AND room=?",
                [turn, room],
                |r| r.get::<_, String>(0),
            )?;
            ensure!(raw.contains(excerpt), "excerpt must be verbatim");
            json!({"kind":"report","turn":turn,"label":"当事人报告","excerpt":excerpt,
                "digest":digest(raw.as_bytes()),
                "limit":"只核对了引文来自本轮消息，尚未核实现场情况。"})
        }
        Some("file") => {
            let asset = s["asset"].as_i64().context("asset")?;
            crate::changes::check_input(db, turn, asset)?;
            let bytes = crate::execution::input_len(db, room, asset)?;
            let (name, digest, version) = db.query_row(
                "SELECT a.name,u.digest,m.number FROM assets a
                JOIN uploads u ON a.id=u.asset LEFT JOIN version_members m ON a.id=m.asset
                WHERE a.id=? AND NOT EXISTS(SELECT 1 FROM stale_personal p WHERE p.turn=a.turn)",
                [asset],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                    ))
                },
            )?;
            ensure!(
                digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "missing digest"
            );
            json!({"kind":"file","asset":asset,"name":name,"digest":digest.to_lowercase(),"version":version,"bytes":bytes,
                "label":"文件记录","limit":"文件标识已固定。需另核实采集过程、引用位置和解读。"})
        }
        Some("trial") => {
            let id = s["trial"].as_i64().context("trial")?;
            let mut record=db.query_row("SELECT t.experiment,t.step,e.turn,r.snapshot,r.program_digest,r.output_digest,r.success FROM trials t
                 JOIN trial_receipts r ON r.trial=t.id JOIN experiments e ON t.experiment=e.id
                 JOIN turns origin ON origin.seq=e.turn JOIN rooms room ON room.id=origin.room AND e.project=room.project
                 WHERE t.id=? AND origin.room=? AND r.received IS NOT NULL
                 AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=e.turn)",
                 [id,room],|r|Ok(json!({"experiment":r.get::<_,i64>(0)?,"step":r.get::<_,i64>(1)?,"turn":r.get::<_,i64>(2)?,
                    "raw":r.get::<_,String>(3)?,"program":r.get::<_,String>(4)?,"digest":r.get::<_,String>(5)?,"runFinished":r.get::<_,bool>(6)?})))?;
            crate::execution::lab::raw_receipt(db, id)?;
            let snap: Value = serde_json::from_str(record["raw"].as_str().context("raw")?)?;
            record.as_object_mut().unwrap().remove("raw");
            let protocol = &snap["protocol"];
            record["trial"] = json!(id);
            record["kind"] = protocol["origin"].clone();
            record["label"] = protocol["label"].clone();
            record["limit"] = if record["runFinished"] == true {
                protocol["limit"].clone()
            } else {
                json!("这轮执行没有成功，只保留故障记录。")
            };
            record["environment"] = snap["environment"].clone();
            record
        }
        Some("proposal") => {
            json!({"kind":"proposal","label":"助手推测","limit":"尚无原始记录，只能用来安排下一次验证。"})
        }
        _ => anyhow::bail!("source"),
    })
}

pub(in crate::routes) fn receipts(db: &Connection, room: i64, v: &Value) -> Result<Value> {
    let cursor = v
        .get("cursor")
        .map_or(Some(0), Value::as_i64)
        .filter(|at| *at >= 0)
        .context("invalid receipt cursor")?;
    let trial = match (v.get("trialId"), v.get("trial")) {
        (None, None) => 0,
        (Some(id), None) | (None, Some(id)) => id
            .as_i64()
            .filter(|id| *id > 0)
            .context("invalid trial id")?,
        (Some(_), Some(_)) => anyhow::bail!("ambiguous trial id"),
    };
    let mut stmt=db.prepare("SELECT t.id,t.experiment,t.step,r.success,
            json_extract(r.snapshot,'$.goal'),json_extract(r.snapshot,'$.protocol'),r.output_digest
        FROM trials t JOIN trial_receipts r ON r.trial=t.id JOIN experiments e ON t.experiment=e.id
        JOIN turns origin ON origin.seq=e.turn JOIN rooms room ON room.id=origin.room AND e.project=room.project
        WHERE origin.room=?1 AND r.received IS NOT NULL AND
        ((?2=0 AND (?3=0 OR t.id<?3)) OR t.id=?2)
        AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=e.turn)
        ORDER BY t.id DESC LIMIT 7")?;
    let mut rows = stmt.query([room, trial, cursor])?;
    let mut items = vec![];
    let mut next = None;
    while let Some(row) = rows.next()? {
        if items.len() == 6 {
            next = Some(items.last().map(|i: &Value| i["trial"].clone()));
            break;
        }
        let id = row.get::<_, i64>(0)?;
        let protocol: Value = serde_json::from_str(&row.get::<_, String>(5)?)?;
        let item = json!({"trial":id,"experiment":row.get::<_,i64>(1)?,"step":row.get::<_,i64>(2)?,
            "runFinished":row.get::<_,bool>(3)?,"goal":row.get::<_,String>(4)?,"protocol":protocol,
            "digest":row.get::<_,String>(6)?});
        if trial > 0 {
            let raw = crate::execution::lab::raw_receipt(db, id)?;
            let at = usize::try_from(cursor)?;
            ensure!(
                at <= raw.len() && raw.is_char_boundary(at),
                "invalid output cursor"
            );
            let end = raw.floor_char_boundary((at + 6000).min(raw.len()));
            return Ok(json!({"receipt":item,"untrustedOutput":&raw[at..end],
                "next":(end<raw.len()).then_some(end)}));
        }
        items.push(item);
    }
    ensure!(trial == 0, "unknown receipt");
    Ok(json!({"trials":items,"next":next.flatten()}))
}
