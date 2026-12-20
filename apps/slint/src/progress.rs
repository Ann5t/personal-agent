//! Render only the service's bounded, structured task events. Model output
//! never supplies labels, actions or asset references for this panel.
use super::{Chat, Step, compute, write};
use serde_json::{Value, json};
use slint::{ComponentHandle, VecModel};
use std::rc::Rc;

fn counts(row: &Value) -> String {
    match (row["done"].as_u64(), row["total"].as_u64()) {
        (Some(n), Some(total)) if total > 0 && n <= total => format!("计划已完成 {n} / {total} 项"),
        _ => "计划已更新".into(),
    }
}

pub fn status(row: &Value) -> String {
    match row["kind"].as_str().unwrap_or_default() {
        "compute" => return compute::progress(row),
        "route" => "正在核对方案和依据…",
        "method" => "正在核对以往做法…",
        "guide" => "正在整理可打印资料…",
        "web" => "正在核实公开来源…",
        "material" => "正在阅读资料…",
        "history" => "正在回看之前的对话…",
        "plan" => return counts(row),
        "memory" => "正在核对个人记忆…",
        "stopping" => "正在停止…",
        "stop_failed" => "未能停止，请重试",
        "retry" => "正在重试…",
        "reply" => "正在回复…",
        _ => "正在处理…",
    }
    .into()
}

fn description(row: &Value) -> String {
    match row["kind"].as_str().unwrap_or_default() {
        "start" => "开始处理",
        "dequeued" => "开始处理排队消息",
        "rebuilt" => "从本地历史恢复对话",
        "route" => "核对方案和查证记录",
        "method" => "查阅或记录方法",
        "guide" => "整理复习资料",
        "web" => "开始搜索公开来源",
        "web_done" => "结束本次搜索",
        "compute" => "已提交计算",
        "computed" => "已收到计算结果",
        "compute_read" => "读取计算记录",
        "compute_unconfirmed" => "未取得可用的计算结果",
        "history" => "开始回看对话",
        "history_read" => "已返回历史查询结果",
        "history_unavailable" => "未能读取历史",
        "material" => "开始阅读资料",
        "material_read" => "已读取资料",
        "material_unavailable" => "未能读取资料",
        "memory" => "已调用个人记忆",
        "memory_unavailable" => "个人记忆操作未完成",
        "guided" => "收到补充要求",
        "plan" => return counts(row),
        "retry" => "尝试重新连接",
        "login_required" => "请在主服务重新登录 ChatGPT",
        "limited" => "已达用量限制，稍后再试",
        "context_full" => "上下文已满，建议新建对话",
        "upstream" => "模型服务暂时不可用",
        "unacknowledged" => "未确认任务是否启动，请先核对结果",
        "stopping" => "收到停止请求",
        "stop_failed" => "未能停止",
        "reply" => "开始输出回复",
        "complete" => "已完成",
        "failed" => "未完成",
        "interrupted" => "已中断",
        _ => "进度更新",
    }
    .into()
}

fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

pub fn duration(seconds: i32) -> String {
    if seconds < 0 {
        return String::new();
    }
    match seconds {
        0 => "不到 1 秒".into(),
        1..60 => format!("{seconds} 秒"),
        _ => clock(seconds as u64 * 1000),
    }
}

// The old turn remains intact. Only put its plain question back in an
// empty editor. A target, calculation, attachment or later guidance needs
// a fresh decision, and a missing execution receipt must not imply retry.
pub fn editable(row: &Value) -> Option<&str> {
    let text = row["prompt"].as_str()?;
    (matches!(row["state"].as_str(), Some("failed" | "interrupted"))
        && !text.trim().is_empty()
        && !text.contains("\n〔")
        && !text.contains("\n引导 · ")
        && row["unconfirmed"] != true
        && row["executor"].is_null()
        && row["calculations"].is_null())
    .then_some(text)
}

pub fn record(last: &Value) -> String {
    match last["kind"].as_str() {
        Some("failed") => return "未完成 · 查看经过".into(),
        Some("interrupted") => return "已中断 · 查看经过".into(),
        _ => (),
    }
    if let Some(ms) = last["ms"].as_u64() {
        format!("查看经过 · {}", duration((ms / 1000) as i32))
    } else {
        "查看经过".into()
    }
}

pub fn install(ui: &Chat) {
    let weak = ui.as_weak();
    ui.on_task_time(|s| duration(s).into());
    ui.on_request_steps(move |seq, before| {
        if let Some(ui) = weak.upgrade()
            && ui.get_connected()
            && seq > 0
            && !write(json!({"op":"progress","id":seq,"before":before}))
        {
            ui.set_task_state("无法连接，稍后重试".into());
            ui.set_task_running(false);
        }
    });
}

pub fn refresh(ui: &Chat) {
    let seq = ui.get_viewing_task();
    if seq > 0 && ui.get_connected() {
        ui.invoke_request_steps(seq, ui.get_task_cursor());
    }
}

fn usage(sample: &Value) -> String {
    let Some(n) = sample["tokens"].as_u64() else {
        return "本次用量未知".to_owned();
    };
    let label = if sample["partial"] == true {
        "记录不全，已计"
    } else {
        "本次已计"
    };
    let digits = n.to_string();
    let mut number = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            number.push(',');
        }
        number.push(c);
    }
    format!("{label} {number} token")
}

pub fn receive(ui: &Chat, v: &Value) {
    if ui.get_viewing_task() <= 0
        || v["room"] != ui.get_active()
        || v["seq"] != ui.get_viewing_task()
        || v["before"] != ui.get_task_cursor()
    {
        return;
    }
    let rows = v["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|event| {
            let kind = event["kind"].as_str().unwrap_or_default();
            Step {
                caption: description(event).into(),
                time: event["ms"]
                    .as_u64()
                    .map(clock)
                    .unwrap_or_else(|| "—".into())
                    .into(),
                warning: kind.ends_with("_unavailable")
                    || matches!(
                        kind,
                        "failed" | "interrupted" | "stop_failed" | "compute_unconfirmed"
                    ),
            }
        })
        .collect::<Vec<_>>();
    let state = match v["state"].as_str() {
        Some("running") => "进行中",
        Some("complete") => "已完成",
        Some("failed") => "未完成",
        Some("interrupted") => "已中断",
        _ => "当前无法查看",
    };
    ui.set_task_tag(
        v["trace"]
            .as_str()
            .filter(|tag| super::diagnostics::valid_tag(tag))
            .unwrap_or_default()
            .into(),
    );
    ui.set_task_usage(usage(&v["usage"]).into());
    ui.set_task_steps(Rc::new(VecModel::from(rows)).into());
    ui.set_task_running(v["state"] == "running");
    ui.set_task_seconds(v["ms"].as_u64().map_or(-1, |n| (n / 1000) as i32));
    ui.set_task_state(state.into());
    ui.set_task_next(v["next"].as_i64().unwrap_or_default() as i32);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn task_usage_is_separate_from_the_thread_total() {
        assert_eq!(usage(&Value::Null), "本次用量未知");
        assert_eq!(usage(&json!({"tokens":0})), "本次已计 0 token");
        assert_eq!(
            usage(&json!({"tokens":1023456,"partial":true})),
            "记录不全，已计 1,023,456 token"
        );
    }
    #[test]
    fn only_plain_failed_questions_can_be_reopened() {
        let mut row = json!({"state":"interrupted","prompt":"帮我看看"});
        assert_eq!(editable(&row), Some("帮我看看"));
        for (key, value) in [
            ("state", json!("complete")),
            ("unconfirmed", json!(true)),
            ("executor", json!("workstation")),
            ("calculations", json!(1)),
            ("prompt", json!("看看\n〔文件 · 本轮附件〕")),
            ("prompt", json!("看看\n引导 · 重新算")),
        ] {
            let saved = std::mem::replace(&mut row[key], value);
            assert_eq!(editable(&row), None);
            row[key] = saved;
        }
    }
    #[test]
    fn incomplete_steps_keep_their_meaning_and_missing_time_stays_unknown() {
        assert_eq!(
            description(&json!({"kind":"plan","done":1,"total":3,"text":"private"})),
            "计划已完成 1 / 3 项"
        );
        assert_eq!(
            description(&json!({"kind":"plan","done":9,"total":3})),
            "计划已更新"
        );
        assert_eq!(
            description(&json!({"kind":"compute_unconfirmed"})),
            "未取得可用的计算结果"
        );
        assert_eq!(record(&json!({"ms":null})), "查看经过");
        assert_eq!(duration(0), "不到 1 秒");
        assert_eq!(duration(3661), "1:01:01");
        assert_eq!(clock(71498), "01:11");
    }
}
