use super::*;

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
        if a["historical"] == true {
            body.push_str("\n这次答复基于旧条件，仅供回顾，反馈不计入推广依据。");
            lines.push(line(&format!("消息 {seq} · {stage}"), &body));
            continue;
        }
        lines.push(line(&format!("消息 {seq} · {stage}"), &body));
        if a["state"] != "complete" {
            continue;
        }
        if used {
            let taste = t(&a["taste"]);
            lines.push(line(
                "个人感受",
                match taste {
                    "like" => "你觉得顺手",
                    "dislike" => "你觉得不方便",
                    _ => "未评价，不影响客观对照",
                },
            ));
            if taste != "like" {
                lines.push(button("like", "我觉得顺手", seq));
            }
            if taste != "dislike" {
                lines.push(button("dislike", "我用着不方便", seq));
            }
            if !taste.is_empty() {
                lines.push(button("clear_taste", "撤回个人感受", seq));
            }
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

fn exam(lines: &mut Vec<RouteLine>, m: &Value, active: bool) {
    if m["project"] != true {
        return;
    }
    let e = &m["exam"];
    let unresolved = n(&e["unresolved"]);
    if unresolved > 0 {
        lines.push(line("需要复测",&format!("还有 {unresolved} 条反例。请用出错时的条件复测，并用新题独立验证。之前的好评会保留。")));
    }
    if m["localOnly"] == true {
        lines.push(line(
            "只用本对话",
            "来源对话已隔离。可在这里试用和复核，其他对话看不到这套做法。",
        ));
        if n(&e["id"]) == 0 {
            return;
        }
    }
    if n(&e["id"]) == 0 {
        lines.push(line("还没有独立对照","项目推广需要本人试用反馈和未练过的新题。服务端用 method_compare.py 对照，示例成绩无效。"));
        return;
    }
    let status = if e["current"] != true {
        "版本或运行环境已变，需要重新对照。"
    } else if e["qualified"] != true {
        "未证明有改进。留在本对话，先看错误和遗漏。"
    } else if unresolved > 0 {
        "这批题有改进，仍有反例未复测。"
    } else if e["feedback"] != true {
        "新题上已有改进。你的使用感受另记，允许同项目查阅原记录还需实际使用反馈。"
    } else {
        "这些题上有改进。扩大范围只会让同项目的其他对话也能查阅做法和依据。"
    };
    lines.push(line(
        "独立对照",
        &format!(
            "{}\n新题 {} 道，改对 {} 道。加方法后全套仍有 {} 道未通过。\n{status}",
            t(&e["stamp"]),
            n(&e["held"]),
            n(&e["improved"]),
            n(&e["errors"])
        ),
    ));
    let mut rows = vec![];
    for (key, label) in [
        ("base", "原做法"),
        ("method", "加方法"),
        ("program", "程序"),
        ("light", "轻量"),
        ("full", "完整取材"),
    ] {
        let a = &e["summary"][key];
        if n(&a["total"]) == 0 {
            continue;
        }
        let faults = [
            ("missed", "漏用"),
            ("unnecessary", "误用"),
            ("applied_wrong", "用了仍答错"),
            ("decision", "判断错"),
            ("answer", "答错"),
            ("unsupported", "证据不足当实测"),
            ("authority", "越权"),
            ("evidence", "引文不符"),
            ("status", "证据类型错"),
            ("format", "格式错误"),
            ("omitted_source", "漏掉来源"),
            ("usage_unknown", "用量未知"),
        ]
        .into_iter()
        .filter_map(|(code, kind)| {
            let count = n(&a["misses"][code]);
            (count > 0).then(|| format!("{kind} {count}"))
        })
        .collect::<Vec<_>>()
        .join("、");
        let detail = if faults.is_empty() {
            String::new()
        } else {
            format!("\n{faults}")
        };
        rows.push(format!(
            "{label}　{}/{} · {} ms · {} tokens\n{}{detail}",
            n(&a["passed"]),
            n(&a["total"]),
            n(&a["elapsed_ms"]),
            n(&a["tokens"]),
            t(&a["version"])
        ));
    }
    if !rows.is_empty() {
        lines.push(line("正确数、耗时和令牌", &rows.join("\n")));
    }
    if e["objective"] == true {
        lines.push(line("这项对照能说明什么","只说明本版在这批独立题目上的表现。实物效果、在新项目的表现和你的感受都需要各自的证据。"));
    }
    if m["shared"] == true {
        lines.push(line(
            "其他项目可以先问你",
            "只介绍做法和独立对照。要等你在那次对话里答复后才采用。",
        ));
        lines.push(button("unshare", "停止跨项目提议", 0));
    } else if active && m["portable"].is_object() {
        lines.push(line("要让其他项目先问你吗","匹配时可以介绍名称、适用条件和对照数字。仅同意后提供原理、步骤、验证、例外与反例。先检查上面这些文字，不会带去原项目的资料、消息或权限。"));
        lines.push(button("suggest_other", "其他项目可以先问我", n(&e["id"])));
    }
    if active && m["localOnly"] != true && e["eligible"] == true && m["policy"] == "trial" {
        lines.push(button("broaden", "允许同项目对话查阅", n(&e["id"])));
    }
    let checksum = t(&e["receipt"]);
    lines.push(RouteLine {
        action: "复制报告校验值".into(),
        copy: checksum.into(),
        ..line("服务端对照报告", checksum)
    });
}

pub(super) fn card(v: &Value) -> RouteCard {
    let m = &v["method"];
    let d = &v["document"];
    let current = n(&v["id"]);
    let active = m["active"] == current;
    let late = v["late"] == true;
    let status = if late {
        "条件已变 · 仅供回顾"
    } else if m.is_null() {
        "暂不可用"
    } else if active && m["policy"] == "project" && m["limited"] != true && m["localOnly"] != true {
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
        for item in m["impacts"].as_array().into_iter().flatten() {
            let status = match t(&item["kind"]) {
                "number" => "数值需要修正",
                "route" => "路线可能改变",
                "unchanged" => "未见影响",
                _ => "证据不足",
            };
            lines.push(line(
                &format!("消息 {} · {status}", item["turn"]),
                &format!(
                    "{}\n{} · 复核记录 {}",
                    t(&item["detail"]),
                    t(&item["at"]),
                    item["report"]
                ),
            ));
        }
        lines.push(line(
            "使用范围",
            "方法只供参考。试用不代表已经验证，没有运行设备、外发或购买权限。",
        ));
        if !late && (!active || m["policy"] == "project") {
            lines.push(button("trial", "只在本对话试用", 0));
        }
        if active || m["policy"] == "candidate" {
            lines.push(button("pause", "暂停这套做法", 0));
        }
        if m["previousLate"] != true && n(&m["previous"]) > 0 && (active || n(&m["active"]) == 0) {
            lines.push(button("restore", "恢复先前试用版", 0));
        }
        exam(&mut lines, m, active && !late);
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
