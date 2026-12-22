//! Keys never leave storage during the test. Record first responses in order,
//! including time spent between pages and any gap while disconnected.
use super::*;
use paper::Edition;
mod results;

const PHASES: [&str; 4] = ["page", "formula", "condition", "answer"];

fn options(q: &Value, phase: &str) -> Result<Value> {
    let xs = q[phase].as_array().context("choices")?;
    ensure!((2..=5).contains(&xs.len()), "choices");
    let mut seen = HashSet::new();
    let mut list = vec![];
    for (i, x) in xs.iter().enumerate() {
        let s = x
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.chars().count() <= 250)
            .context("empty choice")?;
        ensure!(seen.insert(normalized(s)), "duplicate choice");
        list.push((uuid::Uuid::new_v4(), i, s));
    }
    list.sort_by_key(|a| a.0);
    let right = list.iter().position(|a| a.1 == 0).context("key")? + 1;
    Ok(json!({"right":right,"items":list.iter().map(|a|a.2).collect::<Vec<_>>()}))
}

pub(super) fn prepare(v: &Value, a: &Edition, b: &Edition) -> Result<Vec<Value>> {
    let mut quiz = vec![];
    let mut seen = HashSet::new();
    if v.get("pairs").is_none() {
        return Ok(quiz);
    }
    let pairs = v["pairs"].as_array().context("pairs")?;
    ensure!(pairs.len() <= 24, "split practice sets");
    for (i, pair) in pairs.iter().enumerate() {
        let topic = text(pair, "topic", 80)?;
        let level = text(pair, "difficulty", 50)?;
        let prompts = pair["questions"]
            .as_array()
            .filter(|v| v.len() == 2)
            .context("two questions per pair")?;
        for (j, q) in prompts.iter().enumerate() {
            let task = text(q, "task", 600)?;
            let needle = normalized(task);
            let key = digest(&needle);
            ensure!(seen.insert(key.clone()), "same task");
            let (edition, book) = if i % 2 == j { ("a", a) } else { ("b", b) };
            ensure!(
                !a.visible.contains(&needle) && !b.visible.contains(&needle),
                "question in materials"
            );
            let origin = anchor(q)?;
            let page = book.pages.get(&origin).context("invalid locator")?;
            let mut record = json!({"key":key,"task":task,"why":text(q,"why",680)?,
                "pair":i+1,"topic":topic,"level":level,"edition":edition,"page":page.0,"until":page.1,"pages":book.count,
                "asset":origin.0,"part":origin.1,"guidePage":book.guide_page(origin,q)});
            for name in &PHASES[1..] {
                record[*name] = options(q, name)?;
            }
            quiz.push(record);
        }
    }
    Ok(quiz)
}

fn located(q: &Value, page: i64) -> bool {
    let first = q["page"].as_i64().unwrap_or(1);
    (first..=q["until"].as_i64().unwrap_or(first)).contains(&page)
        || q["guidePage"].as_i64() == Some(page)
}

struct Entry {
    cmd: String,
    choice: i64,
    time: i64,
}
struct State {
    prompts: Vec<Value>,
    entries: Vec<Entry>,
    answers: Vec<Vec<usize>>,
    causes: HashMap<usize, usize>,
}

impl State {
    fn load(db: &Connection, note: i64) -> Result<Self> {
        let raw = db.query_row(
            "SELECT questions FROM study_books WHERE note=?",
            [note],
            |r| r.get::<_, String>(0),
        )?;
        let prompts: Vec<Value> = serde_json::from_str(&raw)?;
        let entries = db
            .prepare(
                "SELECT action,choice,time_ms FROM study_actions WHERE note=? ORDER BY revision",
            )?
            .query_map([note], |r| {
                Ok(Entry {
                    cmd: r.get(0)?,
                    choice: r.get(1)?,
                    time: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut answers = vec![vec![]; prompts.len()];
        let mut causes = HashMap::new();
        let mut i = 0;
        for (idx, e) in entries.iter().enumerate() {
            if e.cmd == "preference" {
                continue;
            }
            if e.cmd == "cause" {
                causes.insert((e.choice / 10) as usize, (e.choice % 10) as usize);
                continue;
            }
            let row = answers.get_mut(i).context("corrupt attempts")?;
            row.push(idx);
            if row.len() == 5 || e.cmd == "seen" {
                i += 1;
            }
        }
        Ok(Self {
            prompts,
            entries,
            answers,
            causes,
        })
    }

    fn active(&self) -> Option<(usize, &Value, &'static str)> {
        self.prompts.iter().enumerate().find_map(|(i, q)| {
            let row = &self.answers[i];
            if row.len() == 5
                || row
                    .last()
                    .is_some_and(|idx| self.entries[*idx].cmd == "seen")
            {
                return None;
            }
            Some((
                i,
                q,
                if row.is_empty() {
                    "ready"
                } else {
                    PHASES[row.len() - 1]
                },
            ))
        })
    }
}

pub(super) fn view(db: &Connection, id: i64) -> Result<Value> {
    let s = State::load(db, id)?;
    let mut out = json!({"revision":s.entries.len(),"count":s.prompts.len()});
    out["preference"] = match s
        .entries
        .iter()
        .rev()
        .find(|e| e.cmd == "preference")
        .map(|e| e.choice)
    {
        Some(1) => json!("a"),
        Some(2) => json!("b"),
        _ => Value::Null,
    };
    if s.prompts.is_empty() {
        out["stage"] = json!("print");
    } else if let Some((i, q, stage)) = s.active() {
        out["index"] = json!(i + 1);
        out["stage"] = json!(stage);
        out["edition"] = q["edition"].clone();
        out["pages"] = q["pages"].clone();
        if stage != "ready" {
            out["task"] = q["task"].clone();
        }
        if matches!(stage, "formula" | "condition" | "answer") {
            out["options"] = q[stage]["items"].clone();
        }
    } else {
        results::finish(&s, &mut out);
    }
    Ok(out)
}

pub(super) fn record(db: &Connection, note: i64, device: &str, v: &Value) -> Result<()> {
    let s = State::load(db, note)?;
    let rev = s.entries.len();
    ensure!(v["revision"] == rev, "changed on another device");
    let mut cmd = text(v, "cmd", 16)?;
    let value = v["choice"].as_i64().unwrap_or_default();
    if let Some((_, q, phase)) = s.active() {
        match cmd {
            "begin" if phase == "ready" => {
                if db.execute(
                    "INSERT OR IGNORE INTO study_seen VALUES(?)",
                    [q["key"].as_str().context("task")?],
                )? == 0
                {
                    cmd = "seen";
                }
            }
            "seen" if phase != "ready" => {}
            "page"
                if phase == "page"
                    && (0..=q["pages"].as_i64().context("pages")?).contains(&value) => {}
            "pick"
                if matches!(phase, "formula" | "condition" | "answer")
                    && (1..=q[phase]["items"].as_array().context("options")?.len() as i64)
                        .contains(&value) => {}
            _ => anyhow::bail!("unexpected answer"),
        }
    } else if cmd == "preference" {
        ensure!((0..=2).contains(&value), "invalid layout preference");
    } else {
        let i = usize::try_from(value / 10)?;
        ensure!(
            cmd == "cause"
                && (1..=5).contains(&(value % 10))
                && !s.causes.contains_key(&i)
                && s.answers
                    .get(i)
                    .is_some_and(|row| row.len() == 5 && s.entries[row[4]].cmd != "seen")
                && !located(&s.prompts[i], s.entries[s.answers[i][1]].choice),
            "diagnosis"
        );
    }
    db.execute(
        "INSERT INTO study_actions(note,revision,action,choice,time_ms,device)
        VALUES(?,?,?,?,CAST(unixepoch('subsec')*1000 AS INTEGER),?)",
        params![note, rev as i64 + 1, cmd, value, device],
    )?;
    Ok(())
}
