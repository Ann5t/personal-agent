use super::*;

fn button(cmd: &str, label: &str, turn: i32) -> RouteLine {
    RouteLine {
        cmd: cmd.into(),
        action: label.into(),
        choice: turn,
        ..Default::default()
    }
}
fn uses(lines: &mut Vec<RouteLine>, m: &Value, active: bool) {
    if let Some(q) = m["unnoticed"]["question"].as_str() {
        lines.push(line("最近这次没有提示", q));
        lines.push(button("missed", "这次应该参考", n(&m["unnoticed"]["turn"])));
    }
    for a in m["attempts"].as_array().into_iter().flatten() {
        let used = a["used"].is_number();
        let stage = if used {
            "助手说明采用"
        } else if a["skipped"].is_number() {
            "助手说明跳过"
        } else if a["opened"].is_number() {
            "已查阅，未记录采用"
        } else {
            "未打开方法"
        };
        let mut body = t(&a["question"]).to_string();
        for (key, label) in [
            ("hint", "提示"),
            ("reason", "理由"),
            ("effect", "助手对结果的判断"),
            ("feedback", "反馈"),
        ] {
            if let Some(v) = a[key].as_str().filter(|s| !s.is_empty()) {
                body.push_str(&format!("\n{label}　{v}"));
            }
        }
        let elapsed = a["elapsed"]
            .as_i64()
            .map(|n| format!("{:.1} 秒", n as f64 / 1000.0))
            .unwrap_or_else(|| "用时未知".into());
        let tokens = a["tokens"]
            .as_i64()
            .map(|n| {
                format!(
                    "{}{} tokens",
                    if a["partial"] == true {
                        "已记录 "
                    } else {
                        ""
                    },
                    n
                )
            })
            .unwrap_or_else(|| "用量未知".into());
        body.push_str(&format!("\n整次回答　{elapsed} · {tokens}"));
        let seq = n(&a["turn"]);
        lines.push(line(&format!("消息 {seq} · {stage}"), &body));
        if a["state"] != "complete" {
            continue;
        }
        if used {
            lines.push(button("good", "对这次有帮助", seq));
            lines.push(button(
                "failed",
                if active {
                    "结果有误，暂停这版"
                } else {
                    "结果有误"
                },
                seq,
            ));
        } else {
            lines.push(button("missed", "这次应该参考", seq));
        }
        lines.push(button(
            "wrong",
            if active {
                "不适用，先暂停"
            } else {
                "这次不适用"
            },
            seq,
        ));
    }
}

fn explain(lines: &mut Vec<RouteLine>, m: &Value) {
    let c = &m["card"];
    let src = &c["source"];
    let title = match t(&src["kind"]) {
        "report" => format!("当事人原话 · 消息 {}", src["turn"]),
        "file" => format!("文件记录 · {}", t(&src["name"])),
        "proposal" => "助手推测".to_owned(),
        _ => format!(
            "{} · 实验 {} 第 {} 轮",
            t(&src["label"]),
            src["experiment"],
            src["step"]
        ),
    };
    let mut source = t(&src["excerpt"]).to_string();
    if !source.is_empty() {
        source.push('\n');
    }
    source.push_str(t(&src["limit"]));
    lines.push(line(&title, &source));
    let signals = c["signals"]
        .as_array()
        .into_iter()
        .flatten()
        .map(t)
        .collect::<Vec<_>>()
        .join("、");
    lines.push(line("可能用得上的线索", &signals));
    lines.push(line("为什么", t(&c["principle"])));
    let steps = c["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, s)| format!("{}. {}", i + 1, t(s)))
        .collect::<Vec<_>>()
        .join("\n");
    lines.push(line("具体做法", &steps));
    for (k, label) in [
        ("tools", "要用什么"),
        ("verify", "怎么验收"),
        ("exception", "什么情况会出错"),
        ("counterexample", "反例"),
        ("recover", "出错后怎么办"),
        ("alternative", "还可以怎么做"),
        ("environment", "记录时的条件"),
    ] {
        lines.push(line(label, t(&c[k])));
    }
    let brief = lines
        .iter()
        .filter(|l| l.cmd.is_empty())
        .map(|l| format!("{}\n{}", l.title, l.body))
        .collect::<Vec<_>>()
        .join("\n");
    lines.push(RouteLine {
        action: "复制做法与依据".into(),
        copy: format!("{}\n适用条件　{}\n{brief}", t(&c["name"]), t(&c["when"])).into(),
        ..line("复制前请核对", "包含来源和原话。方法文字不会授予权限。")
    });
    let key = t(&m["fingerprint"]);
    lines.push(RouteLine {
        action: "复制版本校验值".into(),
        copy: key.into(),
        ..line("用于独立对照的版本校验值", key)
    });
}

pub(super) fn card(v: &Value) -> RouteCard {
    let m = &v["method"];
    let d = &v["document"];
    let current = n(&v["id"]);
    let active = m["active"] == current;
    let status = if m.is_null() {
        "暂不可用"
    } else if active && m["policy"] == "project" {
        "在项目中提示"
    } else if active {
        "本对话试用中"
    } else if m["policy"] == "off" {
        "暂停"
    } else {
        "候选"
    };
    let mut lines = vec![];
    if !m.is_null() {
        lines.push(line(
            "使用范围",
            "方法只供参考。试用不代表已经验证，没有运行设备、外发或购买权限。",
        ));
        if !active {
            lines.push(button("trial", "只在本对话试用", 0));
        }
        if active || m["policy"] == "candidate" {
            lines.push(button("pause", "暂停这套做法", 0));
        }
        if n(&m["previous"]) > 0 && (active || n(&m["active"]) == 0) {
            lines.push(button("restore", "恢复先前试用版", 0));
        }
        uses(&mut lines, m, active);
        explain(&mut lines, m);
    } else {
        lines.push(line(
            "等这轮结束后刷新",
            "如果来源已撤回或对话已归档，暂时不能使用。",
        ));
    }
    RouteCard {
        id: current,
        order: n(&v["order"]),
        version: n(&v["revision"]),
        method: true,
        header: format!("专业方法 {} · {} · {status}", current, t(&v["recorded"])).into(),
        title: t(&d["goal"]).into(),
        summary: t(&d["judgement"]).into(),
        lines: Rc::new(VecModel::from(lines)).into(),
        open_label: "查看做法与效果".into(),
        ..Default::default()
    }
}
