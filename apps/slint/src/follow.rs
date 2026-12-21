//! A choice stays in this server profile until the service acknowledges its
//! opaque key. The local copy is never a grant and cannot change the label.
use super::*;
use std::{collections::BTreeSet, path::Path};

fn filename(room: i64) -> String {
    format!("choice-{room}")
}
pub fn requests(home: &Path) -> Vec<Value> {
    let mut out = vec![];
    for entry in std::fs::read_dir(home).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|n| n.strip_prefix("choice-"))
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|n| *n > 0)
        else {
            continue;
        };
        let Ok(raw) = std::fs::read(entry.path()) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        if v["op"] == "work" && v["id"] == id && v["key"].is_string() {
            out.push(v)
        }
    }
    out
}
pub fn pending() -> BTreeSet<i64> {
    if !direct_mode() {
        return BTreeSet::new();
    }
    requests(&profiles::home())
        .iter()
        .filter_map(|v| v["id"].as_i64())
        .collect()
}
pub fn confirm(home: &Path, v: &Value) {
    if v["retry_here"] == true {
        return;
    }
    let Some(id) = v["room"].as_i64().filter(|i| *i > 0) else {
        return;
    };
    let path = home.join(filename(id));
    if let Ok(raw) = std::fs::read(&path)
        && let Ok(saved) = serde_json::from_slice::<Value>(&raw)
        && saved["key"].is_string()
        && saved["key"] == v["key"]
    {
        let _ = std::fs::remove_file(path);
    }
}
pub fn from_row(r: &Value, waiting: &BTreeSet<i64>) -> FindingWork {
    let work = &r["work"];
    if !work["item"].is_i64() {
        return FindingWork::default();
    }
    let room = r["id"].as_i64().unwrap_or_default();
    let n = |k: &str| work[k].as_i64().unwrap_or_default() as i32;
    FindingWork {
        room: room as i32,
        item: n("item"),
        source: n("source"),
        manual: work["manual"] == true,
        revision: n("revision"),
        step: n("step"),
        title: r["title"]
            .as_str()
            .unwrap_or_default()
            .trim_start_matches("助手 · ")
            .into(),
        label: work["label"].as_str().unwrap_or_default().into(),
        scope: work["scope"].as_str().unwrap_or_default().into(),
        watching: work["watch"] == true,
        active: work["active"] == true,
        can_assign: work["can_assign"] == true,
        normal: work["normal"] == true,
        stopping: work["state"] == "stopping",
        allowed: work["allowed"] == true,
        issued: work["issued"] == true,
        waiting: waiting.contains(&room),
    }
}
fn alert(ui: &Chat, msg: &str) {
    ui.set_feedback_notice(msg.into());
    ui.set_work_notice(msg.into());
}
pub fn install(ui: &Chat) {
    ui.on_too_long(|text| text.chars().count() > 240);
    let weak = ui.as_weak();
    ui.on_change_work(move |mut item, action, scope| {
        let Some(ui) = weak.upgrade() else { return };
        if item.waiting || item.item <= 0 {
            return;
        }
        let v = json!({"op":"work","id":item.room,"item":item.item,"revision":item.revision,
            "manual":item.manual,"source":item.source,
            "step":item.step,"key":uuid::Uuid::new_v4().simple().to_string(),
            "action":action.as_str(),"scope":scope.as_str()});
        let queued = direct_mode();
        if queued {
            let name = filename(item.room.into());
            if cached(&name).is_some() {
                alert(&ui, "上次的更改还在等主服务确认。");
                return;
            }
            if persist(&name, &v).is_err() {
                alert(&ui, "未能保存更改，原安排仍有效。");
                return;
            }
        }
        if !write(v) && !queued {
            alert(&ui, "操作没有发出，请重连后再试。");
            return;
        }
        if ui.get_work_sheet().item == item.item {
            item.waiting = true;
            ui.set_work_sheet(item);
        }
        alert(&ui, "等待主服务确认，原安排仍有效。");
    });
}
pub fn receive(ui: &Chat, v: &Value) {
    let selected = v["room"] == ui.get_work_sheet().room;
    if let Some(next) = v["retry_room"].as_i64() {
        ui.set_retry_stop_room(next as i32);
    }
    if v["retry_here"] == true {
        alert(ui, "停止尚未确认。回到原对话时会重新核对这一步。");
        return;
    }
    if v["ok"] == true {
        if selected {
            ui.set_work_sheet(Default::default());
            ui.set_assigning(false);
        }
        alert(ui, "");
    } else {
        alert(
            ui,
            v["notice"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("原文或安排已变，未执行上次操作。请核对最新状态。"),
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_matching_receipt_in_the_right_profile_clears_a_choice() -> anyhow::Result<()> {
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        let request = json!({"op":"work","id":4,"key":"new","revision":4});
        profiles::save(a.path(), "choice-4", &request)?;
        profiles::save(b.path(), "choice-4", &request)?;
        profiles::save(
            a.path(),
            "choice-7",
            &json!({"op":"send","id":7,"key":"fake"}),
        )?;
        confirm(a.path(), &json!({"room":4,"key":"old"}));
        assert_eq!(requests(a.path()), vec![request.clone()]);
        confirm(
            a.path(),
            &json!({"room":4,"key":"new","ok":false,"retry_here":true}),
        );
        assert_eq!(requests(a.path()), vec![request.clone()]);
        confirm(a.path(), &json!({"room":4,"key":"new","ok":true}));
        assert!(requests(a.path()).is_empty());
        assert_eq!(requests(b.path()), vec![request]);
        Ok(())
    }
}
