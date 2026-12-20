//! One owner decision per notice. Opening, dismissing and acknowledging
//! have different effects. An out-of-date tap cannot clear a newer notice.
use super::*;

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn id(v: &Value) -> i32 {
    v.as_i64()
        .and_then(|x| x.try_into().ok())
        .unwrap_or_default()
}

pub fn update(ui: &Chat, v: &Value) {
    let enabled = v["capabilities"]["changes"] == 1;
    ui.set_can_changes(enabled);
    let c = &v["change_status"];
    let room = id(&v["active"]);
    let valid = enabled && room > 0 && c["room"] == room;
    ui.set_change_count(if valid { id(&c["count"]) } else { 0 });
    ui.set_late_reply(valid && c["late"] == true);
    if valid || ui.get_active() != room || v["project"] != ui.get_project() {
        ui.set_only_here(valid && c["local"] == true);
    }
    let p = ui.get_origin_page();
    if p.opened
        && p.mode == "changes"
        && p.ticket.is_empty()
        && (!valid || c["stamp"] != p.stamp.as_str() || v["history_changes"] != p.invalidations)
    {
        origins::expired(ui, "记录已经更新，请核对最新的变动。");
    }
}

pub fn receive(ui: &Chat, v: &Value) {
    let p = ui.get_origin_page();
    if !p.opened
        || p.mode != "changes"
        || p.ticket.is_empty()
        || v["key"] != p.ticket.as_str()
        || v["id"] != ui.get_active()
    {
        return;
    }
    if v["ok"] != true {
        origins::expired(ui, "信息已变化，刚才的选择未生效。");
        return;
    }
    let c = &v["status"];
    ui.set_change_count(id(&c["count"]));
    ui.set_late_reply(c["late"] == true);
    let e = &v["entry"];
    let summary = if !e.is_object() {
        if p.task == "dismiss" {
            "已解除这次关联。停止命令和设备权限仍然有效。"
        } else if p.task == "noted" {
            "已收起提醒，暂停的步骤不会因此重启。"
        } else {
            "没有其他待核对的变动。"
        }
    } else {
        text(&e["reason"])
    };
    let quote = if e["hidden"] == true {
        "当前范围无法显示来源。请在有权限的原对话中核对。"
    } else if text(&e["excerpt"]).is_empty() {
        "原文已不可用。"
    } else {
        text(&e["excerpt"])
    };
    let task = if text(&e["task"]).is_empty() {
        "这条发现的后续工作"
    } else {
        text(&e["task"])
    };
    ui.set_origin_page(OriginPage {
        opened: true,
        mode: p.mode,
        room: p.room,
        stamp: text(&c["stamp"]).into(),
        invalidations: id(&v["invalidations"]),
        summary: summary.into(),
        after: id(&v["before"]),
        skip: id(&v["skip"]),
        seq: id(&e["turn"]),
        change: id(&e["event"]),
        source: id(&e["source"]),
        source_room: id(&e["source_room"]),
        task: task.into(),
        quote: quote.into(),
        late: e["late"] == true,
        dismissible: e["can_dismiss"] == true,
        more: e["more"] == true,
        writable: e["writable"] == true,
        ..Default::default()
    });
}

pub fn install(ui: &Chat) {
    let weak = ui.as_weak();
    ui.on_review_change(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        let p = ui.get_origin_page();
        let room = ui.get_active();
        if room <= 0
            || !ui.get_can_changes()
            || !p.ticket.is_empty()
            || (action != "show" && (p.room != room || p.mode != "changes"))
        {
            return;
        }
        if action == "original" || action == "task" {
            let (target, seq) = if action == "original" {
                (p.source_room, p.source)
            } else {
                (p.room, p.seq)
            };
            if target > 0 && seq > 0 {
                ui.set_origin_page(Default::default());
                ui.invoke_manage("original".into(), target, format!("{seq}:1").into());
            }
            return;
        }
        let (op, before, skip) = match action.as_str() {
            "next" if p.more => ("show", p.change, p.seq),
            "show" => ("show", 0, 0),
            "dismiss" if p.dismissible => ("dismiss", p.after, p.skip),
            "noted" if p.writable => ("noted", p.after, p.skip),
            _ => return,
        };
        let key = uuid::Uuid::new_v4().simple().to_string();
        ui.set_origin_page(OriginPage {
            opened: true,
            room,
            mode: "changes".into(),
            ticket: key.as_str().into(),
            task: op.into(),
            ..Default::default()
        });
        if !ui.get_connected()
            || !write(json!({"op":"changes","id":room,"action":op,"key":key,
            "before":before,"skip":skip,"turn":p.seq,"change":p.change,"stamp":p.stamp.as_str()}))
        {
            origins::expired(&ui, "连接中断，请重连后核对。");
            return;
        }
        let again = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_secs(12), move || {
            if let Some(ui) = again.upgrade()
                && ui.get_origin_page().ticket == key.as_str()
            {
                origins::expired(&ui, "还没收到确认，请重新查看结果。");
            }
        });
    });
}
