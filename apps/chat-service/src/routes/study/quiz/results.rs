use super::*;

pub(super) fn finish(s: &State, out: &mut Value) {
    let mut trials = vec![];
    let empty = json!({"tested":0,"found":0,"formula":0,"condition":0,"answer":0,"all":0,"ms":0});
    let mut stats = json!({"a":empty,"b":empty});
    let seen = |i: usize| {
        s.answers
            .get(i)
            .and_then(|row| row.last())
            .is_none_or(|k| s.entries[*k].cmd == "seen")
    };
    for (i, q) in s.prompts.iter().enumerate() {
        let paired = !seen(i) && !seen(i ^ 1);
        let mut trial = json!({"index":i,"edition":q["edition"],"pair":q["pair"],"topic":q["topic"],
            "level":q["level"],"paired":paired,"excluded":seen(i)});
        if !seen(i) {
            let row = &s.answers[i];
            let input = |j: usize| &s.entries[row[j]];
            let located = located(q, input(1).choice);
            let mut ms = 0i64;
            let mut complete = located;
            let counters = &mut stats[q["edition"].as_str().unwrap()];
            let mut add = |key: &str, n: i64| {
                if paired {
                    counters[key] = json!(counters[key].as_i64().unwrap_or_default() + n);
                }
            };
            add("tested", 1);
            add("found", i64::from(located));
            for (j, &field) in PHASES.iter().enumerate() {
                let step = (input(j + 1).time - input(j).time).max(0);
                ms += step;
                trial[format!("{field}Ms")] = json!(step);
                if j == 0 {
                    continue;
                }
                let chose = input(j + 1).choice;
                let right = q[field]["right"].as_i64().unwrap_or(1);
                add(field, i64::from(chose == right));
                complete &= chose == right;
                let items = &q[field]["items"];
                trial[field] = json!({"ok":chose==right,"chose":items[(chose-1) as usize],"expected":items[(right-1) as usize]});
            }
            add("all", i64::from(complete));
            add("ms", ms);
            trial["ms"] = json!(ms);
            trial["page"] = json!(input(1).choice);
            trial["located"] = json!(located);
            trial["cause"] = json!(s.causes.get(&i));
            for k in ["task", "why", "asset", "part"] {
                trial[k] = q[k].clone();
            }
            trial["expectedPage"] = q["page"].clone();
            trial["through"] = q["until"].clone();
            trial["guidePage"] = q["guidePage"].clone();
        }
        trials.push(trial);
    }
    out["stage"] = json!("review");
    out["attempts"] = json!(trials);
    out["versions"] = stats;
}
