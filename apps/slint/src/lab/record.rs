//! Readable, exportable context for one attempt. Keep raw data separate from
//! both the model's interpretation and the user's later assessment.
use super::{Value, clean, conditions, num, s, status};

fn value(v: &Value) -> String {
    if let Some(t) = v.as_str().filter(|t| !t.is_empty()) {
        return t.to_owned();
    }
    if v.is_number() {
        return v.to_string();
    }
    "未记录".into()
}

pub(super) fn limits(v: &Value) -> String {
    let t = &v["trial"];
    let p = if t["id"].is_number() {
        if t["evidence"]["recorded"] != true {
            return "本轮缺少执行记录，无法核对当时的程序和原始输出。".into();
        }
        &t["evidence"]["snapshot"]["protocol"]
    } else {
        &v["protocol"]
    };
    if !p.is_object() {
        return String::new();
    }
    let label = s(&p["label"]);
    let line = if label.is_empty() {
        "未独立复核".into()
    } else {
        format!("{label} · 未独立复核")
    };
    format!("{line}\n{}", s(&p["limit"])).trim_end().into()
}

pub(super) fn constraints(p: &Value) -> String {
    [
        ("unit", "单位"),
        ("tolerance", "可接受偏差"),
        ("baseline", "对照"),
        ("conditions", "共同条件"),
        ("parts", "零件与图纸"),
        ("assembly", "装配"),
        ("calibration", "校准"),
        ("risks", "风险"),
        ("next", "下一次测量"),
    ]
    .into_iter()
    .filter_map(|(key, title)| {
        p[key]
            .as_str()
            .filter(|t| !t.is_empty())
            .map(|t| format!("{title}　{t}"))
    })
    .collect::<Vec<_>>()
    .join("\n")
}

pub(super) fn report(v: &Value) -> String {
    let t = &v["trial"];
    let proof = &t["evidence"];
    let snap = &proof["snapshot"];
    let env = &snap["environment"];
    let p = &snap["protocol"];
    let mut lines = vec![
        clean(&v["plan"]["title"]),
        format!(
            "实验 #{} · 第 {} 轮 · 记录 #{} · {}",
            num(&v["id"]),
            num(&t["step"]),
            num(&t["id"]),
            status(&t["state"])
        ),
        limits(v),
        String::new(),
        "验证问题".into(),
        value(&snap["goal"]),
        conditions(&v["plan"]),
        format!(
            "单位　{}\n可接受偏差　{}\n对照　{}\n共同条件　{}",
            value(&p["unit"]),
            value(&p["tolerance"]),
            value(&p["baseline"]),
            value(&p["conditions"])
        ),
        format!(
            "零件与图纸　{}\n装配　{}\n校准　{}\n风险　{}",
            value(&p["parts"]),
            value(&p["assembly"]),
            value(&p["calibration"]),
            value(&p["risks"])
        ),
        String::new(),
        "执行环境".into(),
        format!(
            "{} · {} {} · v{}",
            clean(&t["machine"]),
            value(&env["os"]),
            value(&env["arch"]),
            value(&env["version"])
        ),
        format!(
            "主服务 v{} · Python {}",
            value(&snap["service"]),
            value(&env["python"])
        ),
    ];
    if !v["plan"]["bench"].is_object()
        && let Some(n) = t["score"].as_f64()
    {
        lines.insert(3, format!("原始记录值　{n}"));
    }
    if env["id"].is_string() {
        lines.push(format!("执行端编号　{}", value(&env["id"])))
    }
    if snap["adapter"].is_string() {
        lines.push(format!("适配器　{}", value(&snap["adapter"])))
    }
    if !s(&t["resources"]).is_empty() {
        lines.push(s(&t["resources"]).into())
    }
    lines.push(format!(
        "启动记录　{} · 用时 {} ms",
        value(&t["started_at"]),
        t["elapsed"]
    ));
    lines.push("\n输入版本".into());
    let inputs = snap["inputs"].as_array();
    if inputs.is_some_and(Vec::is_empty) {
        lines.push("本轮没有文件输入。".into())
    }
    for input in inputs.into_iter().flatten() {
        let version = input["version"]
            .as_i64()
            .map(|n| format!(" · v{n}"))
            .unwrap_or_default();
        lines.push(format!(
            "{}{version} · {} 字节\n/input/{}\nSHA-256 {}",
            clean(&input["name"]),
            input["bytes"],
            input["id"],
            value(&input["digest"])
        ));
    }
    lines.push(format!(
        "\n复现所需摘要（SHA-256）\n计划　{}\n分析脚本　{}\n实际程序　{}",
        value(&snap["plan_digest"]),
        value(&snap["analysis_digest"]),
        value(&proof["program_digest"])
    ));
    if proof["bytes"].is_number() {
        lines.push(format!(
            "适配器返回 {} 字节　{}\n完整输出按原样保存。程序也可能返回错误或不实说明。",
            proof["bytes"],
            value(&proof["output_digest"])
        ));
    } else {
        lines.push("未收到可核对的输出。请先查本轮执行状态。".into());
    }
    if !s(&t["note"]).is_empty() {
        lines.push(format!("\n本轮观察\n{}", s(&t["note"])))
    }
    lines.push(format!("\n下一次测量　{}", value(&p["next"])));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn a_short_label_never_changes_the_value_or_stop_condition_in_the_receipt() {
        let n = 0.1 * 0.1;
        let v = json!({"plan":{"metric":"偏差","target":n,"direction":"min"},
            "trial":{"step":1,"score":n,"state":"ok"}});
        assert_eq!(super::super::score(&v["trial"]["score"]), "约 0.01");
        assert!(report(&v).contains("原始记录值　0.010000000000000002"));
        assert!(conditions(&v["plan"]).contains("≤ 0.010000000000000002"));
    }

    #[test]
    fn missing_receipt_cannot_borrow_the_plans_claim() {
        let mut v = json!({"protocol":{"label":"模拟","limit":"仅限示例"}});
        assert!(limits(&v).contains("仅限示例"));
        v["trial"] = json!({"id":3,"evidence":{"recorded":false}});
        assert!(limits(&v).contains("缺少执行记录"));
        assert!(!report(&v).contains("仅限示例"));
    }

    #[test]
    fn report_keeps_unknowns_and_does_not_promote_a_synthetic_claim() {
        let v = json!({"plan":{"title":"测试","question":"q","rounds":2,"patience":2,"seconds":5},
            "trial":{"id":5,"step":1,"note":"达标","evidence":{"recorded":true,"snapshot":{
                "protocol":{"label":"虚拟接口","limit":"固定示例","unit":"mm"},
                "inputs":[{"name":"测试","version":2,"id":5,"bytes":3,"digest":"d"}]}}}});
        let line = report(&v);
        assert!(line.contains("未独立复核") && line.contains("固定示例"));
        assert!(
            line.contains("可接受偏差　未记录")
                && line.contains("测试 · v2")
                && line.contains("/input/5")
        );
    }
}
