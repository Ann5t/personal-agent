//! A selection belongs to the local draft, never to the whole conversation.
use crate::{Chat, Executor};
use serde_json::Value;
use slint::{ComponentHandle, Model, VecModel};
use std::rc::Rc;

fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

fn key<'a>(row: &'a Value, id: &str) -> Option<&'a str> {
    let code = row["selection"].as_str()?;
    let (prefix, stamp) = code.split_once('.')?;
    (prefix == id && valid(stamp)).then_some(code)
}

fn identifier(id: &str, rows: &[Value]) -> String {
    for n in [6, 10, 16] {
        if !rows.iter().any(|x| {
            let other = field(x, "id");
            id != other && other.starts_with(&id[..n])
        }) {
            return id[..n].to_owned();
        }
    }
    id.to_owned()
}

fn descriptor(row: &Value, host: bool, identity: &str) -> String {
    let os = match field(row, "os") {
        "linux" | "" => "Linux",
        "windows" => "Windows",
        "macos" => "macOS",
        other => other,
    };
    let arch = field(row, "arch");
    let version = field(row, "version");
    if arch.is_empty() {
        return "请先更新主服务，再检查执行环境".into();
    }
    let mut line = format!("{os} {arch} · v{version}");
    if let Some(cores) = row["capacity"]["cpus"].as_u64() {
        line += &format!(" · {cores} 核")
    }
    if !host {
        line += &format!(" · {identity}")
    }
    line
}

fn activity(row: &Value) -> String {
    let mut line = match row["active_turn"].as_i64() {
        Some(turn) => format!("正在处理消息 #{turn}"),
        None if row["busy"] == true => "正在交接任务".to_owned(),
        None if row["capacity"]["busy"] == true => "系统负载较高".to_owned(),
        None if row["available"] == true => "空闲".to_owned(),
        None => "暂不可计算".to_owned(),
    };
    let cap = &row["capacity"];
    if let (Some(ram), Some(disk)) = (cap["memory_mib"].as_u64(), cap["space_mib"].as_u64()) {
        line += &format!("\n可用内存 {ram} MiB · 临时空间 {disk} MiB")
    }
    if let Some(seen) = row["last_seen_label"]
        .as_str()
        .filter(|_| row["last_seen"].as_i64().unwrap_or(0) > 0)
    {
        line += &format!("\n最近在线 {seen}（主服务时间）")
    }
    line
}

fn note(row: &Value, host: bool, online: bool) -> String {
    let mut lines = Vec::new();
    if online
        && row["sandbox"] == true
        && let Some(python) = row["python"].as_str()
    {
        lines.push(format!("Python {python} · 隔离自检通过"));
    }
    if online {
        let tools = if host {
            &row["adapters"]
        } else {
            &row["capacity"]["adapters"]
        };
        if let Some(tools) = tools.as_object() {
            lines.extend(
                tools
                    .values()
                    .filter_map(|v| v.as_str().map(str::to_string)),
            );
        }
    }
    if let Some(reason) = row["prerequisite"].as_str().filter(|s| !s.is_empty()) {
        lines.push(reason.to_string());
    } else if !host && row["selection"].is_null() {
        lines.push("请更新主服务和执行端，再重新连接。".into());
    }
    if !host && online && row["sandbox"] == true {
        lines.push(
            if row["automatic"] == true {
                "允许自动分配"
            } else {
                "仅手动指定"
            }
            .into(),
        );
    }
    lines.join("\n")
}

fn options(v: &Value) -> Vec<Executor> {
    let Some(rows) = v["executors"].as_array() else {
        return vec![];
    };
    rows.iter()
        .filter_map(|row| {
            let id = row["id"].as_str().filter(|id| valid(id))?;
            let code = key(row, id);
            let name = row["name"].as_str()?;
            let disabled = row["disabled"] == true;
            let online = !disabled && row["online"] == true;
            let busy = online && row["busy"] == true;
            let capacity = &row["capacity"];
            let available = online
                && code.is_some()
                && row["sandbox"] == true
                && row["available"] == true
                && capacity.is_object()
                && capacity["low"] != true;
            let state = if disabled {
                "已停用"
            } else if !online {
                "离线"
            } else if busy {
                "忙碌"
            } else if !capacity.is_object() {
                "待自检"
            } else if capacity["low"] == true {
                "资源不足"
            } else if capacity["busy"] == true {
                "负载高"
            } else if !available {
                "待复核"
            } else if row["automatic"] == true {
                "可自动分配"
            } else {
                "可指定"
            };
            let short = identifier(id, rows);
            Some(Executor {
                code: code.unwrap_or(id).into(),
                name: name.into(),
                status: state.into(),
                details: descriptor(row, false, &short).into(),
                tools: note(row, false, online).into(),
                activity: activity(row).into(),
                identity: format!("{name} · {short}").into(),
                available,
                busy,
            })
        })
        .collect()
}

fn local(v: &Value) -> Executor {
    let h = &v["host"];
    Executor {
        code: key(h, "local").unwrap_or("local").into(),
        name: "仅主服务".into(),
        identity: "主服务".into(),
        status: if h["available"] == true {
            "可计算"
        } else {
            "可对话"
        }
        .into(),
        details: descriptor(h, true, "").into(),
        tools: note(h, true, true).into(),
        activity: activity(h).into(),
        available: true,
        busy: h["active_turn"].is_i64(),
    }
}

fn features(v: &Value, devices: &[Executor]) -> Vec<Executor> {
    let mut result = std::collections::BTreeMap::<&str, Vec<String>>::new();
    result.entry("隔离计算 · Python").or_default();
    let rows = v["executors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| valid(field(row, "id")) && row["name"].is_string())
        .zip(devices);
    let host = local(v);
    for (i, (r, device)) in std::iter::once((&v["host"], &host)).chain(rows).enumerate() {
        let is_host = i == 0;
        if (!is_host && !device.available) || r["available"] != true {
            continue;
        }
        let status = if device.busy {
            " · 占用中"
        } else if r["capacity"]["busy"] == true {
            " · 负载高"
        } else {
            ""
        };
        if let Some(python) = r["python"].as_str() {
            result
                .get_mut("隔离计算 · Python")
                .unwrap()
                .push(format!("{} · {python}{status}", device.identity));
        }
        let adapters = if is_host {
            &r["adapters"]
        } else {
            &r["capacity"]["adapters"]
        };
        for (k, a) in adapters.as_object().into_iter().flatten() {
            let label = match k.as_str() {
                "ngspice" => "电路仿真",
                "iverilog" => "数字电路仿真",
                "avr" => "AVR 仿真",
                "serial" => "实物串口 · 只读",
                "serial-demo" => "虚拟串口 · 示例",
                _ => continue,
            };
            if let Some(value) = a.as_str() {
                result
                    .entry(label)
                    .or_default()
                    .push(format!("{} · {value}{status}", device.identity));
            }
        }
    }
    result
        .into_iter()
        .map(|(title, lines)| Executor {
            name: title.into(),
            details: if lines.is_empty() {
                "暂无可用设备。请检查隔离环境或配对执行端。".into()
            } else {
                lines.join("\n").into()
            },
            ..Executor::default()
        })
        .collect()
}

fn can_route(v: &Value) -> bool {
    v["executors"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|r| r["automatic"] == true && r["disabled"] != true)
    })
}

pub fn refresh(ui: &Chat, v: &Value) {
    let devices = options(v);
    ui.set_auto_compute(v["host"].is_object() && can_route(v));
    ui.set_compute_host(local(v));
    ui.set_inventory_ready(v["host"].is_object());
    ui.set_compute_features(Rc::new(VecModel::from(features(v, &devices))).into());
    ui.set_executors(Rc::new(VecModel::from(devices)).into());
    describe(ui);
}

pub fn describe(ui: &Chat) {
    let code = ui.get_compute_target();
    let item = ui.get_executors().iter().find(|x| x.code == code);
    let label = match item {
        _ if code == ui.get_compute_host().code && !code.is_empty() => "仅主服务".to_owned(),
        _ if code.is_empty() && ui.get_auto_compute() => "自动选择".to_owned(),
        _ if code.is_empty() => "计算设备".to_owned(),
        Some(x) if !x.available || x.busy => format!("{} · {}", x.status, x.name),
        Some(x) => format!("计算 · {}", x.name),
        None => "指定设备不可用".to_owned(),
    };
    ui.set_compute_label(label.into());
}

pub fn install(ui: &Chat) {
    let weak = ui.as_weak();
    ui.on_reload_compute(|| {
        let _ = crate::write(serde_json::json!({"op":"executors"}));
    });
    ui.on_choose_compute(move |code| {
        let Some(ui) = weak.upgrade() else { return };
        if !code.is_empty()
            && code != ui.get_compute_host().code
            && !ui
                .get_executors()
                .iter()
                .any(|x| x.code == code && x.available && (!x.busy || ui.get_busy()))
        {
            ui.set_status("这台设备的状态已变，请重新选择。".into());
            return;
        }
        ui.set_compute_target(code);
        describe(&ui);
        if crate::direct_mode() {
            crate::save_offline(&ui, ui.get_draft().as_str());
        }
    });
}

pub fn progress(row: &Value) -> String {
    match row["executor"].as_str() {
        Some("等待空闲设备") => "正在等待空闲的计算设备…".into(),
        Some(target) => format!("正在计算 · {target}"),
        None => "正在主服务计算…".into(),
    }
}
pub fn record(row: &Value, total: i64) -> String {
    let ok = row["computed"].as_i64().unwrap_or_default();
    let status = if row["computing"] == true {
        "计算中"
    } else if row["unconfirmed"] == true {
        "结果未确认，未重试"
    } else if row["calculation_stopped"] == true && ok == 0 {
        "计算已中断"
    } else if ok == 0 {
        "计算未完成"
    } else if ok == total {
        "计算记录"
    } else {
        "计算记录（含失败尝试）"
    };
    match row["executor"].as_str() {
        Some(label) => format!("{status} · {label}"),
        None if row["calculation_stopped"] == true && ok == 0 => "计算已中断 · 查看记录".into(),
        None if row["computing"] == true => "正在主服务计算…".into(),
        None if ok == 0 => "计算未完成 · 查看记录".into(),
        None => format!("查看{status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn an_online_label_is_not_a_current_permit_and_a_draft_keeps_the_generation() {
        let id = "b".repeat(32);
        let mut row = json!({"id":id,"name":"同名","arch":"aarch64","version":"1","online":true,
             "available":false,"sandbox":false,"capacity":null});
        assert!(!options(&json!({"executors":[row]}))[0].available);
        let key = format!("{}.{}", id, "1".repeat(32));
        row["selection"] = json!(key);
        row["capacity"] = json!({"cpus":4,"low":false});
        row["available"] = json!(true);
        row["sandbox"] = json!(true);
        let prior = options(&json!({"executors":[row]}));
        assert!(prior[0].available);
        assert_eq!(prior[0].code, key);
        row["selection"] = json!(format!("{}.{}", id, "2".repeat(32)));
        assert_ne!(options(&json!({"executors":[row]}))[0].code, prior[0].code);
    }
    #[test]
    fn only_opted_in_devices_take_automatic_turns() {
        let mut row = json!({"id":"a".repeat(32),"name":"计算机","arch":"aarch64","version":"1.0","online":true});
        assert!(!can_route(&json!({"executors":[row]})));
        row["automatic"] = json!(true);
        assert!(can_route(&json!({"executors":[row]})));
        assert_eq!(options(&json!({"executors":[row]}))[0].status, "待自检");
        row["capacity"] = json!({"cpus":4,"busy":true});
        let mut list = options(&json!({"executors":[row]}));
        assert_eq!(list[0].status, "负载高");
        assert!(list.pop().unwrap().details.contains("4 核"));
        row["disabled"] = json!(true);
        assert!(!can_route(&json!({"executors":[row]})));
    }
    #[test]
    fn capability_search_uses_only_current_reports_and_disambiguates_names() {
        let item = |id: &str, online: bool| {
            json!({"id":id,"selection":format!("{id}.{}","a".repeat(32)),
            "name":"工作站","version":"1","arch":"arm","online":online,"available":true,"python":"3.13",
            "sandbox":true,"active_turn":12,"busy":true,"capacity":{"cpus":3,"low":false,
            "adapters":{"ngspice":"ngspice 45","serial-demo":"虚拟串口","serial":"测量板"}}})
        };
        let v = json!({"executors":[item(&"1".repeat(32),true),item(&format!("111111{}","2".repeat(26)),false)]});
        let cards = options(&v);
        assert_ne!(cards[0].identity, cards[1].identity);
        assert!(cards[0].activity.contains("#12"));
        let tools = features(&v, &cards);
        assert_eq!(tools.len(), 4);
        for tool in tools {
            assert!(tool.details.contains("1111111111"));
            assert!(!tool.details.contains("1111112222"));
            assert!(tool.details.contains("占用中"));
        }
    }
    #[test]
    fn disabled_is_unavailable_even_before_disconnect() {
        let row = json!({"id":"1".repeat(32),"name":"计算机","arch":"aarch64","version":"1.0","online":true,"disabled":true});
        let list = options(&json!({"executors":[row,{"id":""}]}));
        assert_eq!(list.len(), 1);
        assert!(!list[0].available);
        assert_eq!(list[0].status, "已停用");
        assert!(list[0].details.contains("aarch64"));
        assert!(options(&json!({})).is_empty());
    }
    #[test]
    fn an_incomplete_receipt_is_visible_even_after_an_earlier_success() {
        let active = json!({"computing":true,"executor":"工作站"});
        assert_eq!(record(&active, 1), "计算中 · 工作站");
        assert_eq!(progress(&active), "正在计算 · 工作站");
        let stopped = json!({"calculation_stopped":true,"executor":"工作站"});
        assert_eq!(record(&stopped, 1), "计算已中断 · 工作站");
        let row = json!({"computed":1,"unconfirmed":true,"executor":"工作站"});
        assert_eq!(record(&row, 2), "结果未确认，未重试 · 工作站");
    }
}
