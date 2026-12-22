//! A frozen pair of print layouts and a separate, single-attempt paper test.
//! The route note is an index only. It never contains the key or future tasks.
use super::*;
use crate::store::sha256_text as digest;
use std::collections::{HashMap, HashSet};
mod paper;
mod quiz;
mod sources;

pub(crate) fn spec() -> Value {
    let word = json!({"type":"string"});
    let id = json!({"type":"integer"});
    let picks = json!({"type":"array","items":word,"minItems":2,"maxItems":5});
    let question = json!({"type":"object","properties":{
        "task":word,"asset":id,"part":id,"formula":picks,"condition":picks,"answer":picks,"why":word},
        "required":["task","asset","part","formula","condition","answer","why"],"additionalProperties":false});
    json!({"type":"function","name":"study_guide",
        "description":"Create two complete printable editions from scoped materials in order. Choose original asset ids. Include all parts unless explicitly dividing a large set into named volumes (first..last inclusive). Text indexed only, check original images separately. feedback is optional verbatim user experience from the current message. notes anchor a topic, terms, formula, conditions and explanation to an indexed part. Optional matched pairs must have exactly two different unseen questions each, same topic and difficulty. Each question: asset and part where the answer can be found, task, arrays formula, condition and answer with correct choice FIRST and 1-4 plausible distractors, and why. Use at least two pairs for comparison. Do not disclose tasks or answers before the trial.",
        "inputSchema":{"type":"object","properties":{"goal":word,"feedback":word,
            "materials":{"type":"array","items":{"type":"object","properties":{"asset":id,"first":id,"last":id},"required":["asset"],"additionalProperties":false}},
            "notes":{"type":"array","items":{"type":"object","properties":{"topic":word,"keys":word,
                "asset":id,"part":id,"formula":word,"condition":word,"explain":word},
                "required":["topic","keys","asset","part","formula","condition","explain"],"additionalProperties":false}},
            "pairs":{"type":"array","items":{"type":"object","properties":{"topic":word,"difficulty":word,
                "questions":{"type":"array","items":question,"minItems":2,"maxItems":2}},
                "required":["topic","difficulty","questions"],"additionalProperties":false}}},
            "required":["goal","materials","notes"],"additionalProperties":false}})
}

type Anchor = (i64, i64);

fn normalized(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn anchor(v: &Value) -> Result<Anchor> {
    Ok((
        v["asset"].as_i64().context("asset")?,
        v["part"].as_i64().context("part")?,
    ))
}
fn receipt(id: i64, doc: &Value) -> Value {
    let gaps = doc["materials"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["missing"].as_u64().is_some_and(|n| n > 0))
        .map(|r| json!({"asset":r["asset"],"missing":r["missing"],"gap":r["gap"]}))
        .collect::<Vec<_>>();
    json!({"recorded":true,"id":id,"print":doc["judgement"],"selectedPartsOnly":doc["partial"],"gaps":gaps,
        "caution":"These are text layouts. Tell the user about any gaps. Check diagrams, equations, transcripts and the proposed key separately."})
}
pub(super) fn create(
    db: &Connection,
    room: i64,
    project: i64,
    turn: i64,
    v: &Value,
) -> Result<Value> {
    let goal = text(v, "goal", 120)?;
    let key = digest(&v.to_string());
    let existing = db
        .query_row(
            "SELECT b.note FROM study_books b JOIN route_notes n ON b.note=n.id
        WHERE n.turn=? AND b.source_key=?",
            params![turn, key],
            |r| r.get::<_, i64>(0),
        )
        .optional()?;
    if let Some(id) = existing {
        let raw = db.query_row("SELECT document FROM route_notes WHERE id=?", [id], |r| {
            r.get::<_, String>(0)
        })?;
        return Ok(receipt(id, &serde_json::from_str(&raw)?));
    }
    let feedback = if v["feedback"].as_str().is_some_and(|s| !s.trim().is_empty()) {
        let q = text(v, "feedback", 600)?;
        ensure!(
            db.query_row(
                "SELECT instr(prompt,?1)>0 FROM turns WHERE seq=?2",
                params![q, turn],
                |r| r.get::<_, bool>(0)
            )?,
            "not a quotation"
        );
        q
    } else {
        ""
    };
    let Some(topics) = crate::methods::layout(db, room, turn)? else {
        return Ok(
            json!({"blocked":true,"recorded":false,"reason":"Waiting for the owner's current layout choice. Only check sources."}),
        );
    };
    let sources = sources::collect(db, room, turn, v)?;
    let entries = paper::note_count(&sources);
    if topics > 0 && (entries == 0 || entries.div_ceil(paper::INDEX) > topics) {
        return Ok(
            json!({"blocked":true,"recorded":false,"topics":entries,"perPage":paper::INDEX,
          "reason":if entries==0 {"An approved index needs anchored topics. Read the sources and supply notes."} else {"The owner allowed only one page. Report the number of topics, ask before changing the scope. Do not drop topics."}}),
        );
    }
    let a = paper::render(goal, feedback, &sources, false, 0)?;
    let b = paper::render(goal, feedback, &sources, true, topics)?;
    if topics > 0 {
        crate::methods::record_layout(db, turn)?;
    }
    let questions = quiz::prepare(v, &a, &b)?;
    let incomplete = sources.iter().any(|s| s.partial);
    let material = sources
        .iter()
        .map(|s| s.reference.clone())
        .collect::<Vec<_>>();
    let doc = json!({"kind":"guide","goal":goal,"a":a.count,"b":b.count,"materials":material,"partial":incomplete,
        "checkedLinks":a.links+b.links,"editionHash":{"a":digest(&a.html),"b":digest(&b.html)},
        "judgement":format!("{}份资料 · 原序版 {} 页 · 导读版 {} 页{} · {} 组配对练习",material.len(),a.count,b.count,if topics>0{"（含题型索引）"}else{""},questions.len()/2),
        "missing":"请核对原件中的图表、公式、转写和练习答案。"});
    db.execute(
        "INSERT INTO route_notes(project,room,turn,document) VALUES(?,?,?,?)",
        params![project, room, turn, doc.to_string()],
    )?;
    let note = db.last_insert_rowid();
    db.execute("INSERT INTO study_books(note,source_key,a,b,a_pages,b_pages,questions) VALUES(?,?,?,?,?,?,?)",
        params![note,key,a.html,b.html,a.count as i64,b.count as i64,serde_json::to_string(&questions)?])?;
    for s in sources {
        db.execute(
            "INSERT INTO study_materials VALUES(?,?,?)",
            params![note, s.asset, s.sha],
        )?;
    }
    Ok(receipt(note, &doc))
}

pub(super) fn command(
    db: &Connection,
    room: i64,
    project: i64,
    device: &str,
    v: &Value,
) -> Result<Option<Value>> {
    let tx = immediate(db)?;
    let id = v["id"].as_i64().context("note")?;
    let cmd = text(v, "cmd", 16)?;
    ensure!(device_ok(&tx, device)?, "device revoked");
    let turn = tx.query_row(
        "SELECT n.turn FROM route_notes n JOIN study_books g ON n.id=g.note
        WHERE n.id=? AND n.room=? AND n.project=? AND NOT EXISTS(SELECT 1 FROM study_materials m
        LEFT JOIN uploads u ON m.asset=u.asset WHERE m.note=n.id AND u.digest IS NOT m.digest)",
        [id, room, project],
        |r| r.get::<_, i64>(0),
    )?;
    ensure!(origin(&tx, room, turn)? == project, "scope");
    let download = if matches!(cmd, "a" | "b") {
        let (html, pages) = tx.query_row(
            "SELECT CASE ? WHEN 'a' THEN a ELSE b END,
            CASE ? WHEN 'a' THEN a_pages ELSE b_pages END FROM study_books WHERE note=?",
            params![cmd, cmd, id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )?;
        let hash = digest(&html);
        let original: String = tx.query_row(
            "SELECT json_extract(document,'$.editionHash.'||?) FROM route_notes WHERE id=?",
            params![cmd, id],
            |r| r.get(0),
        )?;
        ensure!(
            original == hash,
            "printed copy differs from the checked edition"
        );
        Some(json!({"id":id,"edition":cmd,"html":html,"pages":pages,"sha":hash}))
    } else {
        quiz::record(&tx, id, device, v)?;
        None
    };
    tx.commit()?;
    Ok(download)
}

pub(super) fn attach(db: &Connection, p: &mut Value) -> Result<()> {
    for n in p["notes"].as_array_mut().into_iter().flatten() {
        if n["document"]["kind"] == "guide" {
            let data = quiz::view(db, n["id"].as_i64().context("note")?)?;
            n["revision"] = data["revision"].clone();
            n["study"] = data;
        }
    }
    Ok(())
}

// Only expose performance after the whole set finishes. No question text,
// answer key or selected distractor becomes part of the model's next prompt.
pub(super) fn feedback(db: &Connection, note: i64) -> Result<Option<Value>> {
    let result = quiz::view(db, note)?;
    if result["stage"] != "review" {
        return Ok(result["preference"].as_str().map(|tag|json!({"preference":tag,"scope":"Owner preference for this layout only. No performance evidence."})));
    }
    let details=result["attempts"].as_array().into_iter().flatten().filter(|q|q["excluded"]==false)
        .map(|q|json!({"topic":q["topic"],"level":q["level"],"edition":q["edition"],"paired":q["paired"],
            "pair":q["pair"],"page":q["page"],"expectedPage":q["expectedPage"],"through":q["through"],"guidePage":q["guidePage"],
            "asset":q["asset"],"part":q["part"],"found":q["located"],"formula":q["formula"]["ok"],
            "condition":q["condition"]["ok"],"answer":q["answer"]["ok"],"pageMs":q["pageMs"],"totalMs":q["ms"],
            "ownerNote":match q["cause"].as_i64(){Some(1)=>"目录",Some(2)=>"页眉",Some(3)=>"关键词",Some(4)=>"解释",Some(5)=>"其他",_=>""}
        })).collect::<Vec<_>>();
    Ok(Some(
        json!({"paired":result["versions"],"attempts":details,"preference":result["preference"],
        "limits":"First reported lookup on paper. Elapsed time includes interruptions. Question matching and answer key are provisional. Preserve the old layout. Use new unseen tasks for a revision."}),
    ))
}
