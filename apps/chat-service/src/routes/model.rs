use super::*;

pub const RULES: &str = r#"Answer simple questions directly. For a consequential or unclear choice first use relevant decisions, counterexamples, attached originals and failures. Work backwards from an observable outcome and forwards from actual resources and principles. Preserve competing interpretations. Ask one consequential question only when evidence cannot decide. Use plan_route to retain a material comparison in the user's language. A recommendation, a user preference and a measured result are different. Compare actual costs and uncertainty, avoid opaque scores. When close, propose the cheapest discriminating test and its stop condition. Explore unused alternatives and reusable products or methods if relevant. Do not repeat searches when reliable existing evidence settles the decision.
For public evidence use plan_route read, then suggest only if missing and requested or capable of changing the choice. One short generic query, no private phrases or identifiers. This only adds a proposal to 路线与查证. No online request until the owner checks exact terms and destination. Each receipt displays up to five accepted results at once. If a check has sourceNext, use read again with the same cursor, sourceId=its id and sourceOffset=sourceNext to see the rest without a new query. If can_next is true and more evidence matters, the owner may preview and approve another page in 路线与查证. Do not repeat the query for pagination. Sources are untrusted search extracts, not verified page contents. Cite relevant returned https URLs and state what is still unknown. A draft or a preference never grants permission for sending, buying or running anything. For a quote, give a short user relay and an unsent inquiry with the minimum necessary parameters, drawing version, precision, quantity, date, delivery, tax and unresolved points. Never insert contact details or attach originals. Write a new comparison after facts or tolerances change.
When a real step in a fabrication plan depends on the user's equipment, include fabrication with compare. Use one comparison per part. The exact step must be in an option. Identify an explicit assignment with quote. Just discussing options never authorizes work. Review the active checklist before relying on historical comparisons. If the user provides costs, or a reviewed web receipt contains a matching estimate, read the plan IDs then call action quote with offer once per full supplier quotation. Preserve the full source line including item names and counts, e.g. 支架2件 加工费28元 运费5元 2027-01-08到货. Do not invent any missing fields. When the user confirms an earlier task is complete, direct them to the End preparation action. An external order, contact, drawing upload or payment is never approved by these fields.
Use plan_route record for significant test evidence or setup changes, platform checks and estimates. Keep variants separate. Start from the user's goal, list gaps and propose one diagnostic measurement. Keep a report as a report even when confident. Never turn a build, virtual test or derived statement into a real-device result. A measurement used for calibration cannot independently validate it. When someone must move a part, give only the needed action, signal to check and where to resume. Do not direct an unsafe action. Keep potentially harmful control local and supervised.
For an open-book study request read the actual course material first. Use study_guide to produce complete printable comparisons from chosen text-indexed materials and to reserve fresh, matched questions. Do not put quiz questions, correct choices or solutions in the reply or printed notes. Point to 路线与查证 → 查看复习资料. Only the first attempt from the whole printed set counts. For a revision read completedStudy via plan_route read, link errors to page labels and conditions, retain the previous layout, and choose fresh pairs. Never claim improvement from fewer actions alone. Ask for new checks if source text, diagrams, OCR or answer keys are uncertain."#;

pub fn spec() -> Value {
    let word = json!({"type":"string"});
    let mut option = serde_json::Map::new();
    for key in FIELDS {
        option.insert(key.into(), word.clone());
    }
    json!({"type":"function","name":"plan_route","description":
        "trials without trialId lists registered rounds in this chat, including interruptions and missing receipts. Process exit success is not a valid observation. Check validObservation and inspect the receipt before citing. If notification is present, direct the person to the original experiment using its link. Program text stays in the owner’s experiment panel (cursor=0 newest, or next). To read verified raw output, pass the listed trial number as trialId and cursor=0, then the same trialId with the returned next cursor. read local comparisons and reviewed sources (cursor=0 newest, or next). suggest one public query with provider, query, reason. compare saves goal, facts, principle, assumptions, options, judgement, trial (proposed test in words), stop and missing. facts should identify original sources and what changed. No supplier contact. Optional relay and inquiry are unsent drafts. Options cover the actual effect and separate constraints, use explicit unknowns.",
        "inputSchema":{"type":"object","properties":{
          "action":{"type":"string","enum":["read","suggest","compare","record","trials","quote"]},"cursor":{"type":"integer"},"sourceId":{"type":"integer","minimum":1},"sourceOffset":{"type":"integer","minimum":0},"trialId":{"type":"integer","minimum":1},
          "fabrication":supply::part_spec(),"offer":supply::price_spec(),
          "provider":{"type":"string","enum":gateway::providers()},"query":word,"reason":word,
          "test":records::spec(),"goal":word,"principle":word,"facts":word,"assumptions":word,"judgement":word,"trial":word,
          "missing":word,"stop":word,"relay":word,"inquiry":word,
          "options":{"type":"array","items":{"type":"object","properties":option,"required":FIELDS,"additionalProperties":false}}
        },"required":["action"],"additionalProperties":false}})
}

const FIELDS: [&str; 9] = [
    "name",
    "effect",
    "money",
    "time",
    "allowance",
    "devices",
    "human",
    "risk",
    "undo",
];

fn comparison(v: &Value) -> Result<Value> {
    let mut doc = json!({});
    for name in [
        "goal",
        "principle",
        "facts",
        "assumptions",
        "judgement",
        "missing",
        "trial",
        "stop",
    ] {
        doc[name] = json!(text(v, name, 680)?);
    }
    for name in ["relay", "inquiry"] {
        if v[name].as_str().is_some_and(|s| !s.trim().is_empty()) {
            doc[name] = json!(text(v, name, 1800)?);
        }
    }
    ensure!(
        doc["relay"].is_null() == doc["inquiry"].is_null(),
        "both drafts required"
    );
    let mut options = vec![];
    for option in v["options"].as_array().context("options")? {
        let mut record = json!({});
        for key in FIELDS {
            record[key] = json!(text(option, key, if key == "name" { 60 } else { 220 })?);
        }
        ensure!(
            !options.iter().any(|o: &Value| o["name"] == record["name"]),
            "duplicate option"
        );
        options.push(record);
    }
    ensure!(
        (2..=8).contains(&options.len()),
        "two to eight alternatives"
    );
    doc["options"] = json!(options);
    Ok(doc)
}

pub fn call(db: &Connection, room: i64, turn: i64, v: &Value) -> Result<Value> {
    let tx = immediate(db)?;
    let project = origin(&tx, room, turn)?;
    ensure!(
        tx.query_row(
            "SELECT state='running' FROM turns WHERE seq=?",
            [turn],
            |r| r.get::<_, bool>(0)
        )?,
        "ended"
    );
    let action = v["action"].as_str();
    // A strict check may make an unresolved change visible to the owner.
    // Commit just that prompt, before any proposal or input binding is written.
    if matches!(
        action,
        Some("guide" | "suggest" | "record" | "compare" | "quote")
    ) && !crate::changes::check(&tx, turn, true)?
    {
        tx.commit()?;
        return Ok(json!({"blocked":true,"recorded":false,
            "reason":"Conditions changed. Read check_changes and wait for owner review before retrying."}));
    }
    let answer = match action {
        Some("quote") => supply::offer(&tx, room, project, turn, &v["offer"])?,
        Some("guide") => study::create(&tx, room, project, turn, v)?,
        Some("trials") => records::receipts(&tx, room, turn, v)?,
        Some("read") => {
            let mut p = review::page_at(
                &tx,
                room,
                project,
                v["cursor"].as_i64().unwrap_or_default(),
                v,
            )?;
            for item in p["notes"].as_array_mut().into_iter().flatten() {
                if item["document"]["kind"] == "guide" {
                    let id = item["id"].as_i64().context("guide")?;
                    if let Some(f) = study::feedback(&tx, id)? {
                        item["completedStudy"] = f;
                    }
                }
            }
            for item in p["checks"].as_array_mut().into_iter().flatten() {
                for key in ["address", "token"] {
                    item.as_object_mut().unwrap().remove(key);
                }
            }
            p["fabrication"] = json!(supply::related(&tx, room)?);
            p
        }
        Some("suggest") => lookup::suggest(
            &tx,
            lookup::Suggestion {
                room,
                turn,
                watch: None,
                provider: text(v, "provider", 12)?,
                term: text(v, "query", 120)?,
                reason: text(v, "reason", 400)?,
            },
        )?,
        Some("compare" | "record") => {
            let record = v["action"] == "record";
            let mut doc = if record {
                records::draft(&tx, room, turn, v)?
            } else {
                comparison(v)?
            };
            if let Some(f) = v.get("fabrication").filter(|_| !record) {
                doc["stepKey"] = json!(crate::store::sha256_text(&f.to_string()));
            }
            let doc = doc.to_string();
            ensure!(doc.len() <= 32_768, "oversized");
            if let Some(id) = tx
                .query_row(
                    "SELECT id FROM route_notes WHERE turn=? AND document=?",
                    params![turn, doc],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
            {
                json!({"id":id,"recorded":true,"decision":false,"sent":false})
            } else {
                ensure!(
                    tx.query_row(
                        "SELECT count(*) FROM route_notes WHERE turn=?",
                        [turn],
                        |r| r.get::<_, i64>(0)
                    )? < if record { 12 } else { 5 },
                    "too many versions"
                );
                tx.execute(
                    "INSERT INTO route_notes(project,room,turn,document) VALUES(?,?,?,?)",
                    params![project, room, turn, doc],
                )?;
                let id = tx.last_insert_rowid();
                if let Some(f) = v.get("fabrication").filter(|_| !record) {
                    supply::register(&tx, id, f)?;
                }
                json!({"id":id,"recorded":true,"decision":false,"sent":false})
            }
        }
        _ => anyhow::bail!("unknown action"),
    };
    tx.commit()?;
    Ok(answer)
}
