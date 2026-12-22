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
            let item = trial_page(db, room, turn, id, 0)?;
            let receipt = &item["receipt"];
            ensure!(item["untrustedOutput"].is_string(), "unavailable receipt");
            let protocol = &receipt["protocol"];
            let mut record = json!({"experiment":receipt["experiment"],"step":receipt["step"],"turn":receipt["turn"],
                "program":receipt["programDigest"],"digest":receipt["digest"],"runFinished":receipt["runFinished"],
                "validObservation":receipt["validObservation"],"state":receipt["state"],
                "trial":id,"kind":protocol["origin"],"label":protocol["label"],"environment":receipt["environment"]});
            record["limit"] = if record["validObservation"] == true {
                protocol["limit"].clone()
            } else {
                record["label"] = json!("故障记录 · 非有效观测");
                json!("本轮没有有效观测，只供排查，不能用作拟合或复核样本。")
            };
            record
        }
        Some("proposal") => {
            json!({"kind":"proposal","label":"助手推测","limit":"尚无原始记录，只能用来安排下一次验证。"})
        }
        _ => anyhow::bail!("source"),
    })
}

pub(in crate::routes) fn receipts(
    db: &Connection,
    room: i64,
    turn: i64,
    v: &Value,
) -> Result<Value> {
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
    trial_page(db, room, turn, trial, cursor)
}

// The independent notification is a pointer, not access to the original
// conversation. Only the person at the client can follow this link.
pub(crate) fn notice_link(db: &Connection, room: i64) -> Result<Option<Value>> {
    if let Some(link) = db
        .prepare_cached(
            "SELECT e.id,e.project FROM work_visible w JOIN work_probes p ON w.id=p.item
        JOIN experiments e ON e.id=p.experiment AND e.project=w.project
        WHERE w.room=? ORDER BY e.id DESC LIMIT 1",
        )?
        .query_row([room], |r| {
            Ok(json!({"experiment":r.get::<_,i64>(0)?,"project":r.get::<_,i64>(1)?,"room":0}))
        })
        .optional()?
    {
        return Ok(Some(link));
    }
    Ok(db.prepare_cached("SELECT e.id,e.project,coalesce(t.room,0)
        FROM discoveries d JOIN readable_findings f ON f.room=d.room
        JOIN experiments e ON e.id=CAST(substr(d.fingerprint,5) AS INTEGER)
           AND d.fingerprint='lab/' || e.id AND e.project=d.project
        LEFT JOIN turns t ON t.seq=e.turn LEFT JOIN rooms r ON r.id=t.room
        WHERE d.room=? AND (e.turn=0 OR (r.folder='inbox' AND r.project=e.project
            AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=e.turn)
            AND NOT EXISTS(SELECT 1 FROM change_steps WHERE turn=e.turn AND stale)))")?
        .query_row([room],|r|Ok(json!({"experiment":r.get::<_,i64>(0)?,"project":r.get::<_,i64>(1)?,"room":r.get::<_,i64>(2)?}))).optional()?)
}

fn available(db: &Connection, room: i64, turn: i64, inputs: &Value) -> Result<bool> {
    for input in inputs.as_array().into_iter().flatten() {
        let id = input["id"].as_i64().context("receipt input")?;
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM assets a JOIN uploads u ON u.asset=a.id
            WHERE a.id=? AND u.digest=? AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=a.turn))",
            params![id,input["digest"].as_str().context("digest")?],|r|r.get::<_,bool>(0))?
            || crate::execution::input_len(db,room,id).is_err()
            || crate::changes::check_input(db,turn,id).is_err(){return Ok(false);}
    }
    Ok(true)
}

fn trial_page(db: &Connection, room: i64, turn: i64, trial: i64, cursor: i64) -> Result<Value> {
    let mut stmt=db.prepare_cached("SELECT t.id,t.experiment,t.step,t.state,e.turn,e.state,e.reason,
            r.snapshot,r.program_digest,r.output_digest,r.success,r.received,
            EXISTS(SELECT 1 FROM change_steps WHERE turn=e.turn AND late)
        FROM experiments e JOIN trials t ON t.experiment=e.id LEFT JOIN trial_receipts r ON r.trial=t.id
        JOIN turns origin ON origin.seq=e.turn JOIN rooms room ON room.id=origin.room AND e.project=room.project
        WHERE origin.room=?1 AND room.folder='inbox' AND
        ((?2=0 AND (?3=0 OR t.id<?3)) OR t.id=?2)
        AND NOT EXISTS(SELECT 1 FROM stale_personal WHERE turn=e.turn)
        AND NOT EXISTS(SELECT 1 FROM change_steps WHERE turn=e.turn AND stale)
        ORDER BY t.id DESC LIMIT 7")?;
    let mut rows = stmt.query([room, trial, cursor])?;
    let mut items = vec![];
    let mut next = None;
    while let Some(row) = rows.next()? {
        if items.len() == 6 {
            next = items.last().map(|i: &Value| i["trial"].clone());
            break;
        }
        let id = row.get::<_, i64>(0)?;
        let state = row.get::<_, String>(3)?;
        let snapshot = row.get::<_, Option<String>>(7)?;
        let received = row.get::<_, Option<i64>>(11)?;
        let success = row.get::<_, Option<bool>>(10)?;
        let late = row.get::<_, bool>(12)?;
        let mut item = json!({"trial":id,"experiment":row.get::<_,i64>(1)?,"step":row.get::<_,i64>(2)?,
            "state":state,"turn":row.get::<_,i64>(4)?,"experimentState":row.get::<_,String>(5)?,
            "hasReceipt":received.is_some(),"received":received,"runFinished":success,"late":late,
            "validObservation":state=="ok" && received.is_some() && success==Some(true) && !late});
        let snap: Value = snapshot
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default();
        let visible = available(db, room, turn, &snap["inputs"])?;
        if visible {
            item["reason"] = json!(row.get::<_, String>(6)?);
            if snapshot.is_some() {
                for key in [
                    "goal",
                    "protocol",
                    "inputs",
                    "tool",
                    "adapter",
                    "service",
                    "metric",
                    "threshold",
                ] {
                    item[key] = snap[key].clone();
                }
                let env = &snap["environment"];
                item["environment"] = json!({"os":env["os"],"arch":env["arch"],"route":env["route"],"version":env["version"],"python":env["python"]});
                item["programDigest"] = json!(row.get::<_, String>(8)?);
                item["analysisDigest"] = snap["analysis_digest"].clone();
                item["digest"] = json!(row.get::<_, Option<String>>(9)?);
            }
        } else {
            item["unavailable"] = json!("Input no longer available in this conversation.");
            item["validObservation"] = json!(false);
        }
        if trial > 0 {
            ensure!(visible, "inputs unavailable");
            if received.is_none() {
                ensure!(cursor == 0, "invalid output cursor");
                return Ok(json!({"receipt":item,"next":null}));
            }
            crate::execution::lab::verify_program(db, id)?;
            let raw = crate::execution::lab::raw_receipt(db, id)?;
            item["integrityChecked"] = json!(true);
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
    let mut page = json!({"trials":items,"next":next});
    if let Some(link) = notice_link(db, room)? {
        page["notification"] = json!({"experiment":link["experiment"],"scope":if link["room"]==0 {"project"} else {"original_chat"},
            "hint":"These results belong to another scope. Use the experiment link in the notification. No access to its raw data here."});
    }
    Ok(page)
}
