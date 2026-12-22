//! Printable guides use the existing file picker. The current question and
//! first responses come from the service, not a second client-side key.
use super::*;
use sha2::{Digest, Sha256};

fn edition(tag: &str) -> &'static str {
    if tag == "a" {
        "A 原序版"
    } else {
        "B 导读版"
    }
}

fn elapsed(v: &Value) -> String {
    format!("{:.1} 秒", v.as_i64().unwrap_or_default() as f64 / 1000.0)
}

fn downloads(lines: &mut Vec<RouteLine>, d: &Value) {
    for (tag, name) in [("a", "原序版"), ("b", "导读版")] {
        lines.push(button(tag, &format!("保存{name} · {} 页", d[tag]), 0));
    }
}

fn overview(lines: &mut Vec<RouteLine>, d: &Value) {
    let mut list = vec![];
    for f in d["materials"].as_array().into_iter().flatten() {
        let version = f["version"]
            .as_i64()
            .map(|k| format!(" · v{k}"))
            .unwrap_or_default();
        let mut item = format!(
            "{}{}\n第 {}–{} 段 / 共 {} 段",
            t(&f["name"]),
            version,
            f["first"],
            f["last"],
            f["total"]
        );
        if n(&f["missing"]) > 0 {
            item.push_str(&format!("\n{}", t(&f["gap"])));
        }
        list.push(item);
    }
    lines.push(line(
        if d["partial"] == true {
            "本册选段"
        } else {
            "收录的文字"
        },
        &list.join("\n"),
    ));
}

fn review(lines: &mut Vec<RouteLine>, data: &Value) {
    let versions = &data["versions"];
    let mut totals = vec![];
    for tag in ["a", "b"] {
        let s = &versions[tag];
        totals.push(format!(
            "{}　{} 题\n首次找对 {} · 公式 {} · 条件 {} · 答对 {}\n四项全对 {} · 总计 {}",
            edition(tag),
            s["tested"],
            s["found"],
            s["formula"],
            s["condition"],
            s["answer"],
            s["all"],
            elapsed(&s["ms"])
        ));
    }
    lines.push(line("整套查找结果", &totals.join("\n\n")));
    lines.push(line("怎样看这些结果","仅统计成对的陌生题。页码按你的首次填写，计时包含离开页面的时间。参考选项由助手整理，先核原文和题目难度，再判断改版效果。"));
    let causes = ["目录", "页眉", "关键词", "解释", "其他原因"];
    for q in data["attempts"].as_array().into_iter().flatten() {
        let title = format!(
            "第 {} 组 · {} · {} · {}",
            q["pair"],
            edition(t(&q["edition"])),
            t(&q["topic"]),
            t(&q["level"])
        );
        if q["excluded"] == true {
            lines.push(line(&title, "标记为见过，整对不参加比较。"));
            continue;
        }
        let mut body = format!(
            "{}\n首次填写 {} · {}\n原文在本册第 {} 页 · 材料 {} 第 {} 段",
            t(&q["task"]),
            if n(&q["page"]) == 0 {
                "未找到".into()
            } else {
                format!("{} 页", q["page"])
            },
            elapsed(&q["pageMs"]),
            if n(&q["through"]) > n(&q["expectedPage"]) {
                format!("{}–{}", q["expectedPage"], q["through"])
            } else {
                q["expectedPage"].to_string()
            },
            q["asset"],
            q["part"]
        );
        if let Some(page) = q["guidePage"]
            .as_i64()
            .filter(|&p| p != i64::from(n(&q["expectedPage"])))
        {
            body.push_str(&format!(
                "\n第 {page} 页导读也有公式和适用条件，翻到这里同样算找对。"
            ));
        }
        if q["paired"] != true {
            body += "\n配对题见过，本题单列。";
        }
        for (k, tag) in [
            ("formula", "公式"),
            ("condition", "条件"),
            ("answer", "作答"),
        ] {
            let a = &q[k];
            body.push_str(&format!(
                "\n{tag} · {}　{}",
                elapsed(&q[format!("{k}Ms")]),
                t(&a["chose"])
            ));
            if a["ok"] != true {
                body.push_str(&format!("\n参考　{}", t(&a["expected"])));
            }
        }
        body.push_str(&format!("\n{}", t(&q["why"])));
        lines.push(line(&title, &body));
        if q["located"] != true {
            let cause = n(&q["cause"]);
            if cause == 0 {
                lines.push(line("当时卡在哪里？", "可以留到以后再记。"));
                for (i, c) in causes.iter().enumerate() {
                    lines.push(button("cause", c, 10 * n(&q["index"]) + i as i32 + 1));
                }
            } else if let Some(c) = causes.get((cause - 1) as usize) {
                lines.push(line("你标记的误翻原因", c));
            }
        }
    }
}

pub(super) fn card(v: &Value) -> RouteCard {
    let d = &v["document"];
    let s = &v["study"];
    let phase = t(&s["stage"]);
    let mut lines = vec![];
    let active = matches!(phase, "page" | "formula" | "condition" | "answer");
    let title = if active {
        let step = match phase {
            "page" => "先从整套资料找页",
            "formula" => "哪条关系适用？",
            "condition" => "还要满足什么条件？",
            _ => "你的答案是？",
        };
        lines.push(line(step, t(&s["task"])));
        if phase == "page" {
            lines.push(line(
                "第一次翻到哪页？",
                "填写本册页脚的页码。第一处翻错也按实记录。",
            ));
            lines.push(button("page", "这次没找到", 0));
        } else {
            for (i, q) in s["options"].as_array().into_iter().flatten().enumerate() {
                let label = format!("选第 {} 项", i + 1);
                lines.push(RouteLine {
                    body: t(q).into(),
                    ..button("pick", &label, i as i32 + 1)
                });
            }
        }
        lines.push(button("seen", "这道题做过，排除这组", 0));
        lines.push(line(
            "重新保存整册",
            "换设备后也能保存。计时继续，已记录的答案不变。",
        ));
        downloads(&mut lines, d);
        format!(
            "{} · 第 {} / {} 题",
            edition(t(&s["edition"])),
            s["index"],
            s["count"]
        )
    } else {
        if phase == "review" {
            review(&mut lines, s);
        }
        let count = n(&d["checkedLinks"]);
        let checked = if count > 0 {
            format!("两册的 {count} 条目录链接和页码已核对。")
        } else {
            String::new()
        };
        lines.push(line("打印整套资料",&format!("{checked}在浏览器打开导出的 HTML。选择 A4、原尺寸，关闭浏览器页眉和页脚。打印前请核对原件中的图表、公式和转写。")));
        downloads(&mut lines, d);
        if phase == "ready" {
            lines.push(line(&format!("第 {} / {} 题 · 准备好 {}",s["index"],s["count"],edition(t(&s["edition"]))),
                "先保存或打印两册，拿好指定版本再开始。每一步只记录第一次回答，全部做完才显示参考选项。计时包含中途离开。做过的题请标记，整组将不参加比较。"));
            lines.push(button("begin", "开始这道题", 0));
        }
        if matches!(phase, "review" | "print") {
            let chosen = t(&s["preference"]);
            let status = match chosen {
                "a" => "你觉得原序版更顺手",
                "b" => "你觉得导读版更顺手",
                _ => "哪一册更顺手？",
            };
            lines.push(line(status, "可选。只记这次感受，不改变练习成绩。"));
            for (tag, choice, label) in [
                ("a", 1, "原序版更顺手"),
                ("b", 2, "导读版更顺手"),
                ("", 0, "清除这次评价"),
            ] {
                if tag != chosen {
                    lines.push(button("preference", label, choice));
                }
            }
        }
        overview(&mut lines, d);
        t(&d["goal"]).to_owned()
    };
    RouteCard {
        id: n(&v["id"]),
        order: n(&v["order"]),
        version: n(&v["revision"]),
        study: true,
        exercise: active || phase == "ready",
        enter_page: phase == "page",
        limit: n(&s["pages"]),
        header: format!("开卷复习 {} · {}", v["id"], t(&v["recorded"])).into(),
        title: title.into(),
        summary: if active {
            "已开始计时 · 可以在另一端接着作答".into()
        } else {
            t(&d["judgement"]).into()
        },
        open_label: match phase {
            "review" => "查看对照结果",
            "ready" | "print" => "查看复习资料",
            _ => "继续练习",
        }
        .into(),
        lines: Rc::new(VecModel::from(lines)).into(),
        ..Default::default()
    }
}

pub(super) fn save(ui: &Chat, p: &RoutePage, file: &Value) -> &'static str {
    let html = t(&file["html"]);
    let digest = Sha256::digest(html.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if !p.selected.study
        || file["id"] != p.selected.id
        || t(&file["edition"]) != p.download.as_str()
        || !html.starts_with("<!doctype html>")
        || t(&file["sha"]) != digest
    {
        return "这份资料没有收全，请刷新后重新保存。";
    }
    let name = format!("study-{}-{}.html", p.selected.id, p.download);
    let Some((path, mut out)) = Native::destination(ui, &name) else {
        return "这次没有保存，随时可以重试。";
    };
    if out.write_all(html.as_bytes()).is_err()
        || out.flush().is_err()
        || !Native::publish(path, out)
    {
        return "未保存，请检查可用空间和保存位置后再试。";
    }
    if cfg!(target_os = "android") {
        "请在系统界面选择保存位置。"
    } else {
        "已保存。用浏览器打开文件即可打印。"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receiving_the_other_devices_progress_never_enters_a_page_choice_for_you() {
        let raw = json!({"order":9,"id":4,"revision":6,"document":{"goal":"期末","kind":"guide","a":111,"b":113},
            "study":{"stage":"page","task":"找出条件","pages":113,"edition":"b","count":4,"index":2}});
        let q = card(&raw);
        assert_eq!(q.limit, 113);
        assert_eq!(q.version, 6);
        assert!(q.title.contains("导读版"));
        assert!(q.enter_page);
        assert!(!q.lines.iter().any(|l| l.choice > 0));
    }
}
