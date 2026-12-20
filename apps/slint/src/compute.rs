//! A selection belongs to the local draft, never to the whole conversation.
use crate::{Chat, Executor};
use serde_json::Value;
use slint::{ComponentHandle, Model, VecModel};
use std::rc::Rc;

fn options(v: &Value) -> Vec<Executor> {
    v["executors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row["id"]
                .as_str()
                .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))?;
            let name = row["name"].as_str()?;
            let arch = row["arch"].as_str()?;
            let version = row["version"].as_str()?;
            let disabled = row["disabled"] == true;
            let online = !disabled && row["online"] == true;
            let busy = online && row["busy"] == true;
            let state = if disabled {
                "已停用"
            } else if busy {
                "忙碌"
            } else if online && row["automatic"]==true {
                match &row["capacity"] {
                    v if !v.is_object()=>"待自检",
                    v if v["low"]==true=>"资源不足",
                    v if v["busy"]==true=>"负载高",
                    _=>"可自动分配",
                }
            } else if online {
                "在线"
            } else {
                "离线"
            };
            Some(Executor {
                code: id.into(),
                name: name.into(),
                status: state.into(),
                details: match row["capacity"]["cpus"].as_u64(){
                    Some(cores) if online=>format!("{arch} · {cores} 核 · v{version} · {}",&id[..5]).into(),
                    _=>format!("Linux {arch}  ·  v{version}  ·  {}", &id[..5]).into(),
                },
                tools: row["capacity"]["tools"].as_str().filter(|_| online).unwrap_or_default().into(),
                available: online,
                busy,
            })
        })
        .collect()
}

fn can_route(v:&Value)->bool {
    v["executors"].as_array().is_some_and(|rows|rows.iter().any(|r|r["automatic"]==true && r["disabled"]!=true))
}

pub fn refresh(ui: &Chat, v: &Value) {
    ui.set_auto_compute(can_route(v));
    ui.set_executors(Rc::new(VecModel::from(options(v))).into());
    ui.set_local_compute(v["local_compute"] == true);
    ui.set_local_tools(v["local_tools"].as_str().unwrap_or_default().into());
    describe(ui);
}

pub fn describe(ui: &Chat) {
    let code = ui.get_compute_target();
    let item = ui.get_executors().iter().find(|x| x.code == code);
    let label = match item {
        _ if code=="local"=>"仅主服务".to_owned(),
        _ if code.is_empty() && ui.get_auto_compute()=> "自动选择".to_owned(),
        _ if code.is_empty() => "计算设备".to_owned(),
        Some(x) if !x.available || x.busy => format!("{} · {}", x.status, x.name),
        Some(x) => format!("计算 · {}", x.name),
        None => "指定设备不可用".to_owned(),
    };
    ui.set_compute_label(label.into());
}

pub fn install(ui: &Chat) {
    let weak = ui.as_weak();
    ui.on_choose_compute(move |code| {
        let Some(ui) = weak.upgrade() else { return };
        if !code.is_empty() && code!="local"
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
        Some("等待空闲设备")=>"正在等待空闲的计算设备…".into(),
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
    fn only_opted_in_devices_take_automatic_turns(){
        let mut row=json!({"id":"a".repeat(32),"name":"计算机","arch":"aarch64","version":"1.0","online":true});
        assert!(!can_route(&json!({"executors":[row]})));
        row["automatic"]=json!(true);
        assert!(can_route(&json!({"executors":[row]})));
        assert_eq!(options(&json!({"executors":[row]}))[0].status,"待自检");
        row["capacity"]=json!({"cpus":4,"busy":true});
        let mut list=options(&json!({"executors":[row]}));
        assert_eq!(list[0].status,"负载高");
        assert!(list.pop().unwrap().details.contains("4 核"));
        row["disabled"]=json!(true);
        assert!(!can_route(&json!({"executors":[row]})));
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
