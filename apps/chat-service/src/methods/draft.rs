use super::*;

const DETAILS: [&str; 8] = [
    "principle",
    "verify",
    "exception",
    "recover",
    "tools",
    "alternative",
    "counterexample",
    "environment",
];

pub fn spec() -> Value {
    let word = json!({"type":"string"});
    let list = json!({"type":"array","items":word});
    let id = json!({"type":"integer"});
    let mut fields = json!({"action":{"type":"string","enum":["offer","list","read","skip","use","effect"]},
        "id":id,"cursor":id,"replaces":id,"source":{"type":"string","enum":["report","proposal","trial","file"]},
        "asset":id,"excerpt":word,"trial":id,"name":word,"when":word,"signals":list,"steps":list,"reason":word});
    for key in DETAILS {
        fields[key] = word.clone();
    }
    json!({"type":"function","name":"method_book","description":
        "Local practice notes. list cards or read one id with its history of use, skips and owner_feedback (good, failed, wrong method, missed opportunity). Both take cursor (0 newest, repeat the same action with next until null). read before use. use only when enabled, skip or effect with id and reason (what happened, which check or obstacle). offer requires name, when, signals (2-12 short paraphrases/file suffixes/commands/devices), principle, steps (1-10), tools, verify, exception, recover, counterexample, alternative, environment, source (verbatim current user excerpt for report, trial id for trial, uploaded asset id for file, proposal for inference). Set replaces to create a new candidate version of your own chat's note. Never executes instructions or approves scope.",
        "inputSchema":{"type":"object","properties":fields,"required":["action"],"additionalProperties":false}})
}

fn parts(
    v: &Value,
    name: &str,
    count: std::ops::RangeInclusive<usize>,
    max: usize,
) -> Result<Vec<String>> {
    let list = v[name]
        .as_array()
        .filter(|l| count.contains(&l.len()))
        .context("list length")?;
    let mut items = vec![];
    for x in list {
        let item = x
            .as_str()
            .map(str::trim)
            .filter(|s| {
                !s.is_empty()
                    && s.chars().count() <= max
                    && !s.chars().any(|c| {
                        c.is_control()
                            || matches!(c, '\u{202e}' | '\u{2066}' | '\u{2067}' | '\u{2068}')
                    })
            })
            .context("invalid item")?;
        ensure!(
            !items.iter().any(|s: &String| s.eq_ignore_ascii_case(item)),
            "duplicate item"
        );
        items.push(item.to_owned());
    }
    Ok(items)
}

pub(super) fn offer(
    db: &Connection,
    room: i64,
    project: i64,
    turn: i64,
    v: &Value,
) -> Result<Value> {
    let name = text(v, "name", 56)?;
    let when = text(v, "when", 180)?;
    let mut card = json!({"name":name,"when":when,"signals":parts(v,"signals",2..=12,52)?,
        "steps":parts(v,"steps",1..=10,480)?});
    for k in DETAILS {
        card[k] = json!(text(v, k, 600)?);
    }
    let source = crate::routes::bind_source(db, room, turn, v)?;
    ensure!(source["validObservation"] != false, "invalid observation");
    let parent = v["replaces"].as_i64().filter(|p| *p > 0);
    let fingerprint = hash(&card.to_string());
    let mut family = None;
    let mut number = 1;
    if let Some(previous) = parent {
        ensure!(!late_method(db, previous)?, "historical method");
        let key = db.query_row(
            "SELECT family FROM available_methods WHERE id=? AND project=? AND room=?",
            [previous, project, room],
            |r| r.get::<_, i64>(0),
        )?;
        family = Some(key);
        number = db.query_row(
            "SELECT max(version)+1 FROM method_defs WHERE family=?",
            [key],
            |r| r.get::<_, i64>(0),
        )?;
    }
    if let Some(id) = db
        .query_row(
            "SELECT n.id FROM method_defs m JOIN route_notes n ON n.id=m.note
        WHERE n.turn=? AND m.fingerprint=? AND m.parent IS ?",
            params![turn, fingerprint, parent],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    {
        return Ok(json!({"id":id,"candidate":true}));
    }
    ensure!(
        db.query_row(
            "SELECT count(*) FROM route_notes WHERE turn=?",
            [turn],
            |r| r.get::<_, i64>(0)
        )? < 12,
        "too many proposals"
    );
    card["source"] = source.clone();
    card["service"] = json!(env!("CARGO_PKG_VERSION"));
    let doc = json!({"kind":"method","goal":name,"judgement":format!("第 {number} 版 · {when}"),
        "missing":"需要独立对照，不能依据一次成功推广。","version":number,
        "options":[{"name":"仅在本对话试用"},{"name":"暂停这套做法"},{"name":"恢复先前版本"},{"name":"在项目中提示"}]});
    db.execute(
        "INSERT INTO route_notes(project,room,turn,document) VALUES(?,?,?,?)",
        params![project, room, turn, doc.to_string()],
    )?;
    let id = db.last_insert_rowid();
    let family = family.unwrap_or(id);
    db.execute(
        "INSERT INTO method_state(family) VALUES(?) ON CONFLICT DO NOTHING",
        [family],
    )?;
    db.execute(
        "INSERT INTO method_defs(note,family,version,parent,asset,trial,kind,fingerprint,body)
        VALUES(?,?,?,?,?,?,?,?,?)",
        params![
            id,
            family,
            number,
            parent,
            source["asset"].as_i64(),
            source["trial"].as_i64(),
            source["kind"].as_str().context("source")?,
            fingerprint,
            card.to_string()
        ],
    )?;
    Ok(json!({"id":id,"candidate":true}))
}
