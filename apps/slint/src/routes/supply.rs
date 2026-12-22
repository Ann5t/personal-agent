use super::*;
pub(super) fn updates(ui: &Chat, info: &Value) -> bool {
    let mut others = Vec::new();
    let mut local = "";
    for row in info["fabrication"].as_array().into_iter().flatten() {
        if !matches!(
            t(&row["state"]),
            "source" | "later" | "drawing" | "expired" | "available"
        ) {
            continue;
        }
        if row["room"] == info["room"] {
            if local.is_empty() {
                local = t(&row["action"])
            }
        } else {
            let mut body = t(&row["action"]).to_owned();
            if row["state"] == "later"
                && let Some(when) = row["review"].as_str()
            {
                body += &format!(" · {when} 复核");
            }
            others.push(RouteLine {
                choice: n(&row["room"]),
                ..line(t(&row["part"]), &body)
            });
        }
    }
    let any = !others.is_empty();
    ui.set_affected_plans(Rc::new(VecModel::from(others)).into());
    ui.set_route_step(local.into());
    any
}
pub(super) fn lines(v: &Value) -> Vec<RouteLine> {
    if !v.is_object() {
        return vec![];
    }
    let list = v["checklist"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut lines = vec![line("加工清单", &list)];
    if let Some(b) = v["basis"].as_str() {
        lines.push(line("变动依据", b))
    }
    if let Some(b) = v["comparison"].as_str() {
        lines.push(line("含运费比较", b))
    }
    for offer in v["offers"].as_array().into_iter().flatten() {
        let key = if offer["available"] == true {
            "可进一步核实"
        } else {
            "本次未采用"
        };
        lines.push(line(key, t(&offer["text"])));
    }
    for src in v["channels"].as_array().into_iter().flatten() {
        let url = t(&src["url"]);
        lines.push(RouteLine {
            copy: url.into(),
            action: "复制网址".into(),
            ..line(
                t(&src["title"]),
                &format!("{}\n{}", t(&src["extract"]), url),
            )
        });
    }
    for (key, title) in [("relay", "请你转达"), ("inquiry", "询价草稿 · 未发送")] {
        if let Some(s) = v[key].as_str() {
            lines.push(RouteLine {
                copy: s.into(),
                action: "复制".into(),
                ..line(title, s)
            });
        }
    }
    if v["live"] == true {
        match t(&v["mode"]) {
            "paused" | "draft" => lines.push(button("start", "跟进加工条件", 0)),
            "active" => lines.push(button("pause", "暂停跟进", 0)),
            _ => {}
        }
        if matches!(t(&v["mode"]), "paused" | "active") {
            lines.push(button("finish", "标记已结题", 0));
        }
    }
    lines
}
