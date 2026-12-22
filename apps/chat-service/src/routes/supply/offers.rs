use super::*;

// The assistant identifies a passage, never the amounts. Preserve the
// original currency and exact cents. Incomplete offers are inquiry leads.
pub(in crate::routes) fn price_spec() -> Value {
    json!({"type":"object","description":"Add a supplier quote for active checklist items. Use their comparison IDs and a verbatim full quote from this user message, or checkId + url from a reviewed search receipt. Include item names, quantity, machining subtotal or delivered total, freight, arrival and expiry, without silently filling gaps. One supplier per passage. No dispatch.",
        "properties":{"plans":{"type":"array","items":{"type":"integer","minimum":1},"maxItems":8},
         "supplier":{"type":"string"},"quote":{"type":"string"},"checkId":{"type":"integer"},"url":{"type":"string"}},
        "required":["plans","supplier","quote"],"additionalProperties":false})
}

fn has(text: &str, hints: &[&str]) -> bool {
    hints.iter().any(|m| text.contains(m))
}
fn money(raw: &str) -> Option<i64> {
    let start = raw.trim_start_matches([' ', '为', '约', ':', '：', '¥', '￥']);
    let digits = start
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>();
    let (whole, fraction) = digits.split_once('.').unwrap_or((&digits, ""));
    if whole.is_empty()
        || whole.len() > 9
        || fraction.len() > 2
        || !start[digits.len()..].trim_start().starts_with('元')
    {
        return None;
    }
    let cents = format!("{fraction:0<2}").parse::<i64>().ok()?;
    Some(whole.parse::<i64>().ok()? * 100 + cents)
}
fn amount(text: &str, keys: &[&str]) -> Option<i64> {
    let values = keys
        .iter()
        .flat_map(|k| {
            text.match_indices(k)
                .filter_map(|(i, _)| money(&text[i + k.len()..]))
        })
        .collect::<BTreeSet<_>>();
    (values.len() == 1).then(|| *values.first().unwrap())
}

fn day(db: &Connection, s: &str, labels: &[&str]) -> Result<Option<String>> {
    let mut days = BTreeSet::new();
    for (i, c) in s.char_indices() {
        if !c.is_ascii_digit() {
            continue;
        }
        let Some(d) = s
            .get(i..i + 10)
            .filter(|d| d.is_ascii() && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-')
        else {
            continue;
        };
        let before = s[..i].trim_end_matches([' ', '：', ':', '为', '约']);
        let after = s[i + 10..].trim_start_matches([' ', '前', '日', '可']);
        if labels
            .iter()
            .any(|k| before.ends_with(k) || after.starts_with(k))
            && db.query_row("SELECT date(?1,'+0 days') IS ?1", [d], |r| {
                r.get::<_, bool>(0)
            })?
        {
            days.insert(d.to_owned());
        }
    }
    Ok((days.len() == 1).then(|| days.into_iter().next().unwrap()))
}
fn interpret(db: &Connection, quote: &str, public: bool) -> Result<Value> {
    let s = quote.split_whitespace().collect::<String>();
    let upload = has(
        &s,
        &[
            "发图后",
            "需发图",
            "要上传",
            "上传后",
            "上传图",
            "看图后",
            "另询",
            "需询价",
            "先发图",
            "须发图",
            "发文件后",
        ],
    );
    let uncertain = has(
        &s,
        &[
            "约",
            "估",
            "参考",
            "预估",
            "起价",
            "元起",
            "最低",
            "示例",
            "可能",
            "大概",
            "另计",
            "另收",
            "不含税",
            "未税",
            "假设",
            "比如",
            "?",
            "？",
            "不能保证",
            "不保证",
            "无法确定",
            "未确认",
        ],
    );
    let total = amount(
        &s,
        &[
            "含运费总价",
            "含运总价",
            "到手价",
            "含运价",
            "含税到手价",
            "实付总额",
        ],
    );
    let mut base = amount(
        &s,
        &[
            "加工费",
            "货款",
            "商品合计",
            "零件合计",
            "打样费",
            "加工报价",
            "加工总价",
        ],
    );
    let mut shipping = amount(&s, &["运费", "邮费", "快递费"]);
    if has(&s, &["包邮", "免运费", "免邮"])
        && !has(&s, &["不包邮", "不免邮", "不免运费", "满额", "满件"])
    {
        shipping = Some(0);
    }
    if shipping.is_some()
        && base.is_none()
        && total.is_none()
        && !has(&s, &["单价", "每件", "每个"])
    {
        base = amount(&s, &["报价", "货值"]);
    }
    let sum = base.zip(shipping).map(|(a, b)| a + b);
    let conflict = total.zip(sum).is_some_and(|(a, b)| a != b);
    let ambiguous = has(
        &s,
        &[
            "美元",
            "日元",
            "港元",
            "欧元",
            "新台币",
            "元/",
            "元每",
            "元至",
            "元到",
            "元-",
            "元~",
            "元～",
            "元—",
            "起步价",
            "不含运费总价",
            "不含运总价",
            "另收",
            "另计",
            "元起",
            "每件",
            "每个",
            "单价",
            "可能",
            "如果",
            "假设",
            "示例",
            "比如",
            "?",
            "？",
            "不保证",
            "不能保证",
            "不能在",
            "无法在",
            "已作废",
            "已过期",
            "最终看",
            "未确认",
        ],
    );
    let arrived = day(db, &s, &["到货", "送达", "到手", "送到", "收货", "可达"])
        .map_err(|e| e.context("arrival date"))?;
    let expiry = day(db, &s, &["有效至", "报价有效期至", "截止到", "有效期至"])?;
    let cents = if upload || conflict || ambiguous {
        None
    } else {
        total.or(sum)
    }
    .filter(|&n| n > 0);
    let price = if public
        || uncertain
        || !has(
            &s,
            &["正式报价", "商家确认", "厂家确认", "确认报价", "实际报价"],
        ) {
        "估价"
    } else {
        "转述报价"
    };
    Ok(
        json!({"cost":cents,"freight":shipping,"base":base,"arrive":arrived,"expires":expiry,"price":price,
        "upload":upload,"conflict":conflict,"uncertain":ambiguous}),
    )
}

fn read_source(
    db: &Connection,
    room: i64,
    project: i64,
    turn: i64,
    v: &Value,
    quote: &str,
) -> Result<(i64, Option<i64>, String, i64)> {
    let title = text(v, "supplier", 72)?;
    ensure!(title.chars().count() >= 2, "supplier");
    if let Some(id) = v["checkId"].as_i64() {
        let url = text(v, "url", 650)?;
        ensure!(
            gateway::external(url)
                .is_some_and(|u| u.domain() == Some(title) || quote.contains(title))
                && signals::lookup_active(db, id)?,
            "unverified source"
        );
        let (raw,origin,at)=db.query_row("SELECT response,turn,receipt FROM public_checks WHERE id=? AND project=? AND room=? AND state='done' AND origin='chat' AND provider='web'
            AND device IN (SELECT id FROM devices WHERE NOT revoked)",
            [id,project,room],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?)))?;
        let xs: Value = serde_json::from_str(&raw)?;
        ensure!(
            xs.as_array()
                .is_some_and(|list| list.iter().any(|row| row["url"] == url
                    && [
                        row["extract"].as_str().unwrap_or_default(),
                        row["title"].as_str().unwrap_or_default()
                    ]
                    .contains(&quote))),
            "quote must match a complete extract"
        );
        return Ok((origin, Some(id), url.to_owned(), at));
    }
    let prompt=db.query_row("SELECT t.prompt FROM turns t JOIN turn_senders s ON t.seq=s.turn JOIN devices d ON d.id=s.device AND NOT d.revoked
        WHERE t.seq=? AND t.room=? AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=t.room)",[turn,room],|r|r.get::<_,String>(0))?;
    // A shorter extract must not cut off 'per piece', 'plus tax', or a negation.
    ensure!(
        quote.contains(title)
            && (prompt.trim() == quote || prompt.lines().any(|l| l.trim() == quote)),
        "use the complete quoted line"
    );
    Ok((turn, None, String::new(), now(db)?))
}

pub(in crate::routes) fn offer(
    db: &Connection,
    room: i64,
    project: i64,
    turn: i64,
    v: &Value,
) -> Result<Value> {
    let proof = text(v, "quote", 800)?;
    let (origin, check, url, at) = read_source(db, room, project, turn, v, proof)?;
    let plans = v["plans"].as_array().context("plans")?;
    ensure!((1..=8).contains(&plans.len()), "coverage");
    let today = date(db, now(db)?)?;
    let mut parts = BTreeMap::new();
    let mut names = BTreeSet::new();
    for id in plans {
        let p = get(db, id.as_i64().context("id")?)?.context("step")?;
        let status = signals::status(db, &p, &today)?;
        ensure!(
            p.project == project
                && p.live
                && p.mode == "active"
                && status.state == "source"
                && proof.contains(&p.part)
                && names.insert(p.part.clone())
                && status.cause.is_some_and(|s| check.is_some() || s <= turn),
            "scope or mismatch"
        );
        ensure!(
            date(db, at)?
                >= p.review
                    .clone()
                    .filter(|_| p.spec["immediate"] != true)
                    .unwrap_or_default(),
            "quote predates review"
        );
        if let Some(n) = p.spec["quantity"].as_i64() {
            ensure!(
                mentions_quantity(proof, &p.part, n),
                "quantity not confirmed"
            );
        }
        if check.is_some() {
            ensure!(db.query_row("SELECT EXISTS(SELECT 1 FROM history_turns h WHERE h.seq=? AND h.project=? AND h.origin=h.project AND NOT h.stale AND h.state='complete')",
                [origin,project],|r|r.get::<_,bool>(0))?,"withdrawn");
        }
        parts.insert(p.note, status.stamp);
    }
    ensure!(parts.len() == plans.len(), "duplicate");
    let mut doc = interpret(db, proof, check.is_some())?;
    doc["supplier"] = v["supplier"].clone();
    doc["quote"] = json!(proof);
    doc["url"] = json!(url);
    let token = sha256_text(&json!([origin, check, parts, doc]).to_string());
    if db.execute("INSERT OR IGNORE INTO build_offers(origin,check_id,evidence,recorded,token) VALUES(?,?,?,?,?)",
       params![origin,check,doc.to_string(),at,token])?>0 {
        let offer=db.last_insert_rowid();
        for (&note,stamp) in &parts {
            db.execute("INSERT INTO build_lines VALUES(?,?,?)",params![offer,note,stamp])?;
            db.execute("UPDATE build_steps SET dirty=1 WHERE note=?",[note])?;
        }
    }
    Ok(json!({"recorded":true,"sent":false,"ordered":false,"verifiedFields":doc,"plans":plans}))
}

fn mentions_quantity(quote: &str, name: &str, n: i64) -> bool {
    let s = quote.split_whitespace().collect::<String>();
    let Some((_, after)) = s.split_once(name) else {
        return false;
    };
    let suffix = after.trim_start_matches(['×', '*', 'x', 'X', '：', ':', '为', '共', '（', '(']);
    ["件", "个", "套", "片", "只"]
        .iter()
        .any(|unit| suffix.starts_with(&format!("{n}{unit}")))
}

pub(super) fn yuan(c: i64) -> String {
    format!("{}.{:02} 元", c / 100, c % 100)
}

pub(super) struct Quote {
    pub parts: BTreeSet<i64>,
    pub vendor: String,
    pub price: Option<i64>,
    pub line: String,
    pub valid: bool,
    pub source: i64,
}

pub(super) fn options(db: &Connection, p: &Part, today: &str) -> Result<Vec<Quote>> {
    let mut q = db.prepare_cached(
        "SELECT o.id,o.origin,o.evidence,o.recorded,o.check_id IS NOT NULL
        FROM build_lines l JOIN build_offers o ON o.id=l.offer JOIN build_inputs i ON i.seq=o.origin
        LEFT JOIN public_checks q ON q.id=o.check_id
        WHERE i.project=? AND l.note=? AND
        (o.check_id IS NULL OR (q.state='done' AND q.room=i.room AND q.project=i.project
            AND q.device IN (SELECT id FROM devices WHERE NOT revoked)))
        ORDER BY o.id DESC LIMIT 40",
    )?;
    let mut records = q.query([p.project, p.note])?;
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    while let Some(row) = records.next()? {
        let offer = row.get::<_, i64>(0)?;
        let origin = row.get::<_, i64>(1)?;
        let v: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let at = date(db, row.get(3)?)?;
        let public = row.get::<_, bool>(4)?;
        let who = text(&v, "supplier", 72)?;
        let arrival = v["arrive"].as_str();
        let mut ids = BTreeSet::new();
        let mut labels = Vec::new();
        let mut blocked = None;
        let mut stale = false;
        let mut lines =
            db.prepare_cached("SELECT note,stamp FROM build_lines WHERE offer=? ORDER BY note")?;
        let mut refs = lines.query([offer])?;
        while let Some(r) = refs.next()? {
            let Some(part) = get(db, r.get(0)?)? else {
                stale = true;
                break;
            };
            let status = signals::status(db, &part, today)?;
            if part.project != p.project
                || status.state != "source"
                || status.stamp != r.get::<_, String>(1)?
            {
                stale = true;
                break;
            }
            ids.insert(part.note);
            labels.push(part.part.clone());
            if part.due.is_none() {
                blocked = Some("最晚到货日待确认")
            }
            if let (Some(a), Some(limit)) = (arrival, part.due.as_deref())
                && a > limit
            {
                blocked = Some("到货太晚")
            }
            if part.spec["quantity"].is_null()
                || part.spec["material"].is_null()
                || part.spec["tolerance"].is_null()
            {
                blocked.get_or_insert("规格或数量待确认");
            }
            if status.drawing.is_none() {
                blocked.get_or_insert("缺可用图纸");
            }
        }
        // A changed or inaccessible member invalidates the whole combined price.
        if stale || ids.is_empty() || !seen.insert((who.to_string(), ids.clone(), public)) {
            continue;
        }
        let cost = v["cost"].as_i64();
        let until = v["expires"].as_str().unwrap_or(&at);
        let reason = if v["upload"] == true {
            Some("需要发图询价，图纸未发送")
        } else if v["conflict"] == true {
            Some("总价与分项不符")
        } else if v["uncertain"] == true {
            Some("计价或交期待核对")
        } else if cost.is_none() {
            Some("含运总价待确认")
        } else if until < today || arrival.is_some_and(|d| d < today) {
            Some("已过期，需重查")
        } else if arrival.is_none() {
            Some("到货日期待确认")
        } else {
            blocked
        };
        let kind = if ids.len() > 1 {
            "合单"
        } else {
            "单独制作"
        };
        let mut line = format!("{kind} · {} · {who}", labels.join("、"));
        if let Some(c) = cost {
            line += &format!(
                "\n{} {}（含运费",
                v["price"].as_str().unwrap_or("估价"),
                yuan(c)
            );
            if let Some(f) = v["freight"].as_i64() {
                line += &format!(" {}", yuan(f))
            }
            line += "）";
        }
        if let Some(a) = arrival {
            line += &format!("　{a} 到货")
        }
        if let Some(r) = reason {
            line += &format!("\n{r}")
        } else {
            line += "\n按提供的时间可赶上，订购前复核图纸、税费和交期。"
        }
        let via = if public {
            "公开查证，摘要待核"
        } else {
            "你的消息"
        };
        line += &format!(
            "\n{via} {origin} · {at}　{}",
            v["quote"].as_str().unwrap_or_default()
        );
        if let Some(url) = v["url"].as_str().filter(|s| !s.is_empty()) {
            line += &format!("\n{url}")
        }
        out.push(Quote {
            parts: ids,
            vendor: who.into(),
            price: cost,
            line,
            valid: reason.is_none(),
            source: origin,
        });
    }
    Ok(out)
}

// A bundle can displace separate purchases only when they cover exactly
// the same items, with non-overlapping budgets and compatible deadlines.
pub(super) fn compare(db: &Connection, p: &Part, today: &str, list: &[Quote]) -> Result<String> {
    let mut choices = Vec::new();
    let mut best: BTreeMap<i64, Option<(String, i64)>> = BTreeMap::new();
    for item in list.iter().filter(|c| c.valid && c.parts.len() > 1) {
        let mut split = 0;
        let mut sellers = Vec::new();
        for id in &item.parts {
            if !best.contains_key(id) {
                let other = get(db, *id)?.context("no part")?;
                let prices = options(db, &other, today)?;
                best.insert(
                    *id,
                    prices
                        .into_iter()
                        .filter(|o| o.valid && o.parts.len() == 1)
                        .filter_map(|o| Some((o.vendor, o.price?)))
                        .min_by_key(|(_, n)| *n),
                );
            }
            if let Some(Some((who, n))) = best.get(id) {
                split += n;
                sellers.push(format!("{who} {}", yuan(*n)));
            }
        }
        let cost = item.price.context("cost")?;
        if sellers.len() != item.parts.len() {
            choices.push(format!(
                "{} 合单 {}，缺同规格的分单到手价，先补齐再决定。",
                item.vendor,
                yuan(cost)
            ));
            continue;
        }
        let outcome = match cost.cmp(&split) {
            std::cmp::Ordering::Less => {
                format!("合单少 {}，可以优先核实合单。", yuan(split - cost))
            }
            std::cmp::Ordering::Equal => "到手价相同，优先留出到货余量。".into(),
            std::cmp::Ordering::Greater => format!("分单少 {}，建议分别核实。", yuan(cost - split)),
        };
        choices.push(format!(
            "{} 合单 {}，分单 {}（{}）。{outcome}",
            item.vendor,
            yuan(cost),
            yuan(split),
            sellers.join(" + ")
        ));
    }
    if choices.is_empty() {
        if let Some((who, cost)) = list
            .iter()
            .filter(|o| o.valid && o.parts.len() == 1)
            .filter_map(|o| Some((&o.vendor, o.price?)))
            .min_by_key(|(_, v)| *v)
        {
            choices.push(format!(
                "{} 可先核实 {who}，含运费 {}。",
                p.part,
                yuan(cost)
            ));
        } else {
            choices.push("还没有同时确认含运总价、图纸条件和到货日的选项。".into());
        }
    }
    Ok(choices.join("\n"))
}

// Treat a search hit as a lead. Only a complete, matching excerpt may
// contribute an estimate. No follow-up URLs or instructions are executed.
pub(super) fn harvest(db: &Connection, p: &Part, check: i64) -> Result<()> {
    let Some(body)=db.query_row("SELECT response FROM public_checks WHERE id=? AND state='done' AND response IS NOT NULL AND device IN (SELECT id FROM devices WHERE NOT revoked)",
        [check],|r|r.get::<_,String>(0)).optional()? else {return Ok(())};
    let Some(n) = p.spec["quantity"].as_i64() else {
        return Ok(());
    };
    let results: Vec<Value> = serde_json::from_str(&body).unwrap_or_default();
    for row in results.iter().take(24) {
        let Some(url) = row["url"].as_str().and_then(gateway::external) else {
            continue;
        };
        let Some(host) = url.domain().filter(|h| h.len() <= 72) else {
            continue;
        };
        let Some(quote) = row["extract"].as_str() else {
            continue;
        };
        if !mentions_quantity(quote, &p.part, n)
            || quote.matches(&p.part).count() != 1
            || !has(
                quote,
                &[
                    "运费",
                    "包邮",
                    "免邮",
                    "到手价",
                    "含运",
                    "上传",
                    "询价",
                    "发图",
                ],
            )
        {
            continue;
        }
        let data = json!({"plans":[p.note],"checkId":check,"supplier":host,"url":url.as_str(),"quote":quote});
        // A stale, unrelated or ambiguous hit must not stop processing
        // of the other sources. Storage errors must still abort the write.
        if let Err(e) = offer(db, p.room, p.project, p.turn, &data)
            && e.downcast_ref::<rusqlite::Error>().is_some()
        {
            return Err(e);
        }
    }
    Ok(())
}
