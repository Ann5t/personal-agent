use super::*;

fn number(v: &Value) -> String {
    v.as_number()
        .map(ToString::to_string)
        .unwrap_or_else(|| "待核对".into())
}

fn fields(doc: &Value, keys: &[(&str, &str)]) -> String {
    keys.iter()
        .filter_map(|(key, label)| {
            let body = t(&doc[*key]);
            (!body.is_empty()).then(|| format!("{label}　{body}"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn source(src: &Value) -> String {
    let mut text = match t(&src["kind"]) {
        "report" => format!(
            "原话 · 消息编号 {}\n“{}”\n",
            n(&src["turn"]),
            t(&src["excerpt"])
        ),
        "file" => format!(
            "{}　{} 字节\n附件 {}{}\n",
            t(&src["name"]),
            src["bytes"],
            src["asset"],
            src["version"]
                .as_i64()
                .map(|v| format!(" · v{v}"))
                .unwrap_or_default()
        ),
        "proposal" => String::new(),
        _ => format!(
            "实验 {} 的第 {} 轮，原始记录 {}\n可回实验查看这一轮的程序和输出。\n",
            src["experiment"], src["step"], src["trial"]
        ),
    };
    if src["validObservation"] == false {
        text.push_str("无有效观测，不能作为样本。\n");
    }
    text.push_str(t(&src["limit"]));
    text
}

fn measurement(lines: &mut Vec<RouteLine>, doc: &Value) {
    let unit = t(&doc["unit"]);
    let q = &doc["numeric"];
    if !q["value"].is_null() || !q["target"].is_null() {
        let mut body = format!("{}　{} {unit}", t(&doc["metric"]), number(&q["value"]));
        if !q["target"].is_null() {
            body.push_str(&format!("\n目标　{} {unit}", number(&q["target"])));
        }
        if !q["tolerance"].is_null() {
            body.push_str(&format!("\n允许偏差　±{} {unit}", number(&q["tolerance"])));
        }
        if !q["error"].is_null() {
            body.push_str(&format!("\n偏差　{} {unit}", number(&q["error"])));
        }
        if let Some(ok) = q["within"].as_bool() {
            body.push_str(if ok {
                "\n按记录值计算，在范围内。"
            } else {
                "\n按记录值计算，超出范围。"
            });
        }
        lines.push(line("数值核算 · 仍需核实原始数据", &body));
    }
    if let Some(id) = doc["baseline"].as_i64() {
        let c = &doc["comparison"];
        let mut body = if c["version"].is_null() {
            String::new()
        } else {
            format!(
                "{} · {}\n{}\n{}　{} {}\n",
                t(&c["version"]),
                t(&c["label"]),
                t(&c["conditions"]),
                t(&c["metric"]),
                number(&c["value"]),
                t(&c["unit"])
            )
        };
        if c["aligned"] == true {
            body.push_str(&format!(
                "两次记录相差 {} {unit}。请核对装配和校准对结果的影响。",
                number(&c["delta"])
            ));
        } else {
            let why = c["why"]
                .as_array()
                .into_iter()
                .flatten()
                .map(t)
                .collect::<Vec<_>>()
                .join("、");
            body.push_str(&format!("暂不计算差值，请先核对{why}。"));
        }
        lines.push(line(&format!("对照记录 {id}"), &body));
    }
    let setup = fields(
        doc,
        &[
            ("parts", "零件"),
            ("drawing", "图纸"),
            ("assembly", "装配"),
            ("calibration", "校准"),
            ("cohort", "样本组"),
        ],
    );
    if !setup.is_empty() {
        lines.push(line("现场情况", &setup));
    }
    let action = fields(
        doc,
        &[
            ("movePart", "位置与动作"),
            ("signal", "确认信号"),
            ("resume", "接着从这里做"),
        ],
    );
    if !action.is_empty() {
        lines.push(line("需要现场确认 · 不会自动执行", &action));
    }
}

pub(super) fn card(v: &Value) -> RouteCard {
    let d = &v["document"];
    let src = &d["source"];
    let kind = match t(&d["form"]) {
        "compatibility" => "兼容性",
        "quote" => match t(&d["priceKind"]) {
            "reply" => "报价答复 · 待核对",
            "requested" => "询价草稿 · 未发送",
            _ => "价格估计",
        },
        _ => "试验记录",
    };
    let mut lines = vec![
        line(t(&src["label"]), &source(src)),
        line(
            "版本与条件",
            &format!("{}\n{}", t(&d["version"]), t(&d["conditions"])),
        ),
    ];
    match t(&d["form"]) {
        "compatibility" => lines.push(line(
            "只适用于记录的环境",
            &fields(
                d,
                &[
                    ("system", "系统"),
                    ("architecture", "架构"),
                    ("package", "安装包"),
                    ("host", "宿主"),
                    ("environment", "验证方式"),
                    ("permissions", "初始权限"),
                    ("operation", "操作"),
                    ("outcome", "结果"),
                ],
            ),
        )),
        "quote" => lines.push(line(
            "核价条件 · 未下单",
            &fields(
                d,
                &[
                    ("amount", "金额"),
                    ("quantity", "数量"),
                    ("date", "日期"),
                    ("validUntil", "有效期"),
                    ("drawing", "图纸"),
                    ("precision", "精度"),
                    ("tax", "税费"),
                    ("delivery", "交期"),
                ],
            ),
        )),
        _ => measurement(&mut lines, d),
    }
    lines.push(line("还有哪些风险", t(&d["risk"])));
    lines.push(line("还缺什么", t(&d["missing"])));
    lines.push(line("下一次怎么验证", t(&d["next"])));
    if !t(&src["digest"]).is_empty() && src["kind"] != "report" {
        let hash = t(&src["digest"]);
        lines.push(RouteLine {
            copy: hash.into(),
            action: "复制校验值".into(),
            ..line("文件或输出的 SHA-256", hash)
        });
    }
    let choice = n(&v["choice"]);
    let state = match choice {
        1 => "已核对记录",
        2 => "用于拟合",
        3 => "留作复核",
        4 => "需要更正",
        _ => "待核对",
    };
    lines.push(line("记录用途", state));
    if v["late"] == true {
        lines.push(line(
            "只供回顾",
            v["warning"]
                .as_str()
                .unwrap_or("条件已变，这份记录仅供回顾。"),
        ));
    }
    let plain = format!(
        "{} · {}\n{}\n{}\n独立复核仍待确认。",
        kind,
        t(&d["goal"]),
        t(&d["judgement"]),
        lines
            .iter()
            .map(|l| format!("{}\n{}", l.title, l.body))
            .collect::<Vec<_>>()
            .join("\n")
    );
    lines.push(RouteLine {
        copy: plain.into(),
        action: "复制完整记录".into(),
        ..line(
            "用于技术说明",
            "包含现场记录和待验证事项。分享前请检查是否含有私人资料。",
        )
    });
    for why in v["blocked"].as_array().into_iter().flatten() {
        lines.push(line(
            "需另取样本",
            &format!("这份数据或同组样本已有其他用途，不能再标成“{}”。", t(why)),
        ));
    }
    for (i, name, detail) in [
        (1, "已核对记录", "仅确认记录内容。独立复核仍待完成。"),
        (
            2,
            "用于拟合",
            "同一原件或同组样本不能用于独立复核。撤回标记也会保留这一限制。",
        ),
        (
            3,
            "留作复核",
            "这批数据不再用于拟合。撤回标记也会保留这一限制，仍需核实来源和独立性。",
        ),
        (4, "需要更正", "保留原记录。回到对话说明差异，可另记一版。"),
    ] {
        if v["late"] != true
            && v["allowed"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|v| *v == i)
            || choice == i
        {
            lines.push(RouteLine {
                action: match i {
                    1 => "确认与原文相符",
                    2 => "标为拟合样本",
                    3 => "预留这批样本",
                    _ => "标为待更正",
                }
                .into(),
                choice: i,
                selected: choice == i,
                ..line(
                    if i == 1 && choice != i {
                        "核对内容"
                    } else {
                        name
                    },
                    detail,
                )
            });
        }
    }
    RouteCard {
        id: n(&v["id"]),
        order: n(&v["order"]),
        version: n(&v["revision"]),
        header: format!("{} {} · {} · {}", kind, v["id"], t(&v["recorded"]), state).into(),
        title: t(&d["goal"]).into(),
        summary: t(&d["judgement"]).into(),
        open_label: "查看依据".into(),
        lines: Rc::new(VecModel::from(lines)).into(),
        ..Default::default()
    }
}
