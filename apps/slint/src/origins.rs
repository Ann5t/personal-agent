//! Drill down through one authorized page at a time. Back navigation retains
//! integer cursors, never another copy of deleted source text.
use super::*;
use super::{json_i32 as num, json_text as text};
use slint::Model;

#[derive(Clone, Default)]
struct Cursor {
    seq: i32,
    node: i32,
    at: i32,
    after: i32,
    mode: String,
}

fn row(v: &Value) -> OriginEntry {
    let mut flags = vec![];
    if v["split"] == true {
        flags.push("已拆开")
    } else if v["corrected"] == true {
        flags.push("已更正，保留原文")
    } else if v["adopted"] == true {
        flags.push("你已采纳")
    } else if v["can_edit"] == true
        && matches!(text(&v["kind"]), "proposal" | "assistant" | "finding")
    {
        flags.push("未标记采纳")
    }
    let time = text(&v["recorded"]);
    let reviewed = text(&v["changed"]);
    let mut stamp = if time.is_empty() {
        "原时间不详".to_owned()
    } else {
        format!("记录于 {time}")
    };
    if !reviewed.is_empty() {
        stamp.push_str(&format!("　修改于 {reviewed}"))
    }
    let effective=text(&v["timing"]["effective"]);
    match text(&v["timing"]["kind"]) {
        "mistake" => stamp.push_str("　可能是当初理解有误"),
        "change" if !effective.is_empty() => stamp.push_str(&format!("　原话提到的变化时间「{effective}」")),
        "change" => stamp.push_str("　可能有变化，时间不详"),
        "current_only" => stamp.push_str("　只说明当时的现状，更早的情况不详"),
        _=>{}
    }
    let joined = text(&v["joined"]);
    if !joined.is_empty() {
        stamp.push_str(&format!("　关联于 {joined}"))
    }
    if num(&v["selection"]) > 0 {
        stamp.push_str("　有选用记录")
    }
    OriginEntry {
        node: num(&v["node"]),
        seq: num(&v["seq"]),
        room: num(&v["room"]),
        kind: text(&v["kind"]).into(),
        label: text(&v["label"]).into(),
        relation: text(&v["relation"]).into(),
        stamp: stamp.into(),
        status: flags.join(" · ").into(),
        excerpt: text(&v["excerpt"]).into(),
        editable: v["can_edit"] == true,
        adopted: v["adopted"] == true,
        detached: v["split"] == true,
        changed: v["corrected"] == true,
        restore: v["can_restore"] == true,
        linked: v["linked"] == true,
        asset: num(&v["asset"]),
        experiment: num(&v["experiment"]),
    }
}

fn from_page(p: &OriginPage) -> Cursor {
    Cursor {
        seq: p.seq,
        node: p.node,
        at: if p.historical { p.at } else { 0 },
        after: p.after,
        mode: p.mode.to_string(),
    }
}

pub fn expired(ui: &Chat, msg: &str) {
    let p = ui.get_origin_page();
    if p.opened {
        ui.set_origin_page(OriginPage {
            room: ui.get_active(),
            seq: p.seq,
            mode: if p.mode == "changes" {
                p.mode
            } else {
                Default::default()
            },
            opened: true,
            notice: msg.into(),
            ..Default::default()
        });
    }
}

pub fn receive(ui: &Chat, v: &Value) {
    let p = ui.get_origin_page();
    if !p.opened
        || p.ticket.is_empty()
        || v["key"] != p.ticket.as_str()
        || v["room"] != ui.get_active()
    {
        return;
    }
    if v["ok"] != true {
        expired(ui, text(&v["reason"]));
        return;
    }
    let rows = v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(row)
        .collect::<Vec<_>>();
    ui.set_origin_page(OriginPage {
        opened: true,
        room: num(&v["room"]),
        seq: num(&v["seq"]),
        focus: num(&v["focus"]),
        node: num(&v["node"]),
        after: num(&v["after"]),
        previous: num(&v["previous"]),
        earliest: num(&v["earliest"]),
        next: num(&v["next"]),
        revision: num(&v["revision"]),
        at: num(&v["as_of"]),
        invalidations: num(&v["invalidations"]),
        historical: v["as_of"] != v["revision"],
        writable: v["writable"] == true,
        mode: p.mode,
        back: p.back,
        summary: text(&v["summary"]).into(),
        items: Rc::new(VecModel::from(rows)).into(),
        ..Default::default()
    });
}

fn send_page(ui: &Chat, c: Cursor, action: &str, revision: i32, source: i32, back: bool) {
    let key = uuid::Uuid::new_v4().simple().to_string();
    let room = ui.get_active();
    ui.set_origin_page(OriginPage {
        opened: true,
        ticket: key.as_str().into(),
        room,
        seq: c.seq,
        node: c.node,
        back,
        mode: c.mode.as_str().into(),
        ..Default::default()
    });
    if !ui.get_connected()
        || !write(json!({"op":"history_graph","id":room,"seq":c.seq,"key":key,
        "node":c.node,"revision":revision,"after":c.after,"as_of":c.at,"action":action,"source":source}))
    {
        expired(ui, "未能连接主服务。重连后请核对最新记录。");
        return;
    }
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_secs(12), move || {
        if let Some(ui) = weak.upgrade()
            && ui.get_origin_page().ticket.as_str() == key
        {
            expired(&ui, "还没有收到确认。请刷新查看主服务保存的记录。");
        }
    });
}
fn operation(mode: &str) -> &'static str {
    match mode {
        "timeline" => "timeline",
        "correct" | "link" => "sources",
        _ => "show",
    }
}

pub fn install(ui: &Chat) {
    let stack = std::cell::RefCell::new(Vec::<Cursor>::new());
    let weak = ui.as_weak();
    ui.on_origin_action(move |command, index| {
        let Some(ui) = weak.upgrade() else { return };
        let p = ui.get_origin_page();
        let what = command.as_str();
        let mut trail = stack.borrow_mut();
        if what == "open" {
            trail.clear();
            send_page(
                &ui,
                Cursor {
                    seq: index,
                    ..Default::default()
                },
                "show",
                0,
                0,
                false,
            );
            return;
        }
        if !p.opened || p.room != ui.get_active() || !p.ticket.is_empty() {
            return;
        }
        let mut loc = from_page(&p);
        let mut request = "";
        let mut source = 0;
        match what {
            "back" => {
                let Some(prev) = trail.pop() else { return };
                loc = prev;
            }
            "refresh" => {
                trail.clear();
                loc = Cursor {
                    seq: p.seq,
                    ..Default::default()
                };
            }
            "timeline" | "link" => {
                trail.push(loc.clone());
                loc.after = 0;
                loc.mode = what.to_owned();
            }
            "previous" if p.previous > 0 => {
                trail.push(loc.clone());
                loc.node = p.earliest;
                loc.at = p.previous;
                loc.after = 0;
            }
            "latest" => {
                trail.push(loc.clone());
                loc.at = 0;
                loc.after = 0;
            }
            "next" if p.next > 0 => {
                trail.push(loc.clone());
                loc.after = p.next;
            }
            _ => {
                let Some(r) = p.items.row_data(index as usize) else {
                    return;
                };
                match what {
                    "expand" | "correct" => {
                        trail.push(loc.clone());
                        loc.node = r.node;
                        loc.after = 0;
                        loc.mode = if what == "correct" {
                            what.to_owned()
                        } else {
                            String::new()
                        };
                    }
                    "apply" if matches!(p.mode.as_str(), "link" | "correct") => {
                        source = r.seq;
                        request = p.mode.as_str();
                        loc.mode.clear();
                        loc.after = 0;
                        while trail.last().is_some_and(|t| !t.mode.is_empty()) {
                            trail.pop();
                        }
                    }
                    "adopt" | "split" | "restore" => {
                        loc.node = r.node;
                        loc.after = 0;
                        request = what;
                    }
                    "unlink" => {
                        source = r.seq;
                        loc.after = 0;
                        request = what;
                    }
                    "original" => {
                        ui.set_origin_page(Default::default());
                        if r.experiment > 0 {
                            ui.global::<LabDesk>()
                                .invoke_action("from-source".into(), r.experiment);
                        } else if r.asset > 0 && r.room == ui.get_active() {
                            ui.invoke_origin_file(r.asset);
                        } else {
                            let side = if matches!(r.kind.as_str(), "user" | "statement" | "stage")
                            {
                                1
                            } else {
                                2
                            };
                            ui.invoke_manage(
                                "original".into(),
                                r.room,
                                format!("{}:{side}", r.seq).into(),
                            );
                        }
                        return;
                    }
                    _ => return,
                }
            }
        }
        if trail.len() > 64 {
            trail.remove(0);
        }
        let action = if request.is_empty() {
            operation(&loc.mode)
        } else {
            request
        };
        send_page(&ui, loc, action, p.revision, source, !trail.is_empty());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_time_reference_is_read_against_the_date_of_the_original() {
        let v=row(&json!({"kind":"user","recorded":"12 月 20 日","timing":{"kind":"change","effective":"上周"}}));
        assert!(v.stamp.contains("12 月 20 日")&&v.stamp.contains("上周"));
        let v=row(&json!({"kind":"user","timing":{"kind":"mistake"}}));
        assert!(v.stamp.contains("可能是当初理解有误"));
    }
    #[test]
    fn an_unreviewed_experiment_is_not_a_decision_and_missing_dates_remain_unknown() {
        let proposal = row(&json!({"kind":"proposal","can_edit":true,"experiment":7}));
        assert_eq!(proposal.status, "未标记采纳");
        assert_eq!(proposal.stamp, "原时间不详");
        let record = row(&json!({"kind":"trial","experiment":7,"excerpt":"程序输出"}));
        assert!(!record.adopted && !record.editable);
        let old = row(
            &json!({"kind":"assistant","corrected":true,"can_restore":true,"recorded":"07:35","changed":"08:45"}),
        );
        assert!(
            old.status.contains("已更正")
                && old.stamp.contains("07:35")
                && old.stamp.contains("08:45")
        );
    }
}
