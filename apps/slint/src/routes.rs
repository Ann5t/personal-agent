//! Viewer-local selection. Only a matching service receipt changes a choice.
use super::*;
use super::{json_i32 as n, json_text as t};

mod methods;
mod records;
mod study;
mod supply;

fn button(cmd: &str, label: &str, choice: i32) -> RouteLine {
    RouteLine {
        cmd: cmd.into(),
        action: label.into(),
        choice,
        ..Default::default()
    }
}

fn line(title: &str, body: &str) -> RouteLine {
    RouteLine {
        title: title.into(),
        body: body.into(),
        ..Default::default()
    }
}

fn note(v: &Value) -> RouteCard {
    if v["document"]["kind"] == "test" {
        return records::card(v);
    }
    if v["document"]["kind"] == "method" {
        return methods::card(v);
    }
    if v["document"]["kind"] == "guide" {
        return study::card(v);
    }
    let d = &v["document"];
    let choice = n(&v["choice"]);
    let mut lines = supply::lines(&v["build"]);
    let changed = v["build"].is_object() && !matches!(t(&v["build"]["state"]), "planned" | "draft");
    if changed {
        lines.push(line("原方案 · 保留当时的判断", t(&d["judgement"])));
    }
    lines.extend([
        line("依据", t(&d["facts"])),
        line("原理", t(&d["principle"])),
        line("仍是假设", t(&d["assumptions"])),
        line("比较方案", "这里只记录倾向，不会自动运行、购买或联系他人。"),
    ]);
    for (i, o) in d["options"].as_array().into_iter().flatten().enumerate() {
        let index = i as i32 + 1;
        let selected = index == choice;
        let title = format!(
            "{}{} · {}",
            if selected {
                "你倾向方案 "
            } else {
                "方案 "
            },
            index,
            t(&o["name"])
        );
        let body = format!(
            "{}\n金额　{}\n时间　{}\n套餐　{}\n设备　{}\n需要你　{}\n风险　{}\n能否撤回　{}",
            t(&o["effect"]),
            t(&o["money"]),
            t(&o["time"]),
            t(&o["allowance"]),
            t(&o["devices"]),
            t(&o["human"]),
            t(&o["risk"]),
            t(&o["undo"])
        );
        lines.push(RouteLine {
            choice: if (changed || v["late"] == true) && !selected {
                0
            } else {
                index
            },
            selected,
            ..line(&title, &body)
        });
    }
    lines.push(line("还缺什么", t(&d["missing"])));
    lines.push(line("先做的小试验", t(&d["trial"])));
    lines.push(line("停止条件", t(&d["stop"])));
    for (name, label, action) in [
        ("relay", "请你转达", "复制转达内容"),
        ("inquiry", "询价草稿 · 未发送", "复制草稿"),
    ] {
        let msg = if changed { "" } else { t(&d[name]) };
        if !msg.is_empty() {
            lines.push(RouteLine {
                copy: msg.into(),
                action: action.into(),
                ..line(label, msg)
            });
        }
    }
    RouteCard {
        id: n(&v["id"]),
        order: n(&v["order"]),
        version: n(&v["revision"]),
        build_version: n(&v["build"]["revision"]),
        open_label: if v["build"].is_object() {
            "查看加工清单"
        } else {
            ""
        }
        .into(),
        header: format!(
            "比较记录 {} · {} · {}",
            n(&v["id"]),
            t(&v["recorded"]),
            if choice > 0 {
                "已记录倾向"
            } else {
                "助手建议"
            }
        )
        .into(),
        title: t(&d["goal"]).into(),
        summary: if v["build"].is_object() {
            t(&v["build"]["title"])
        } else {
            t(&d["judgement"])
        }
        .into(),
        lines: Rc::new(VecModel::from(lines)).into(),
        ..Default::default()
    }
}

fn annotate(v: &Value, mut card: RouteCard) -> RouteCard {
    if v["late"] == true {
        card.late = true;
        let warning = v["warning"]
            .as_str()
            .unwrap_or("条件已变，这份记录仅供回顾。");
        card.summary = format!("{warning}\n{}", card.summary).trim().into();
    }
    card
}

fn query(v: &Value) -> RouteCard {
    let state = t(&v["state"]);
    let status = match state {
        "pending" if v["late"] == true => "条件已变，未发送",
        "pending" => "等你确认",
        "approved" => "已确认，等待发送",
        "sent" => "已发出，等待回执",
        "done" => "已返回",
        "failed" => "未取得可用结果",
        "refused" => "已跳过",
        "late" => "条件已更改，结果未采用",
        "withdrawn" => "许可已失效，未发送",
        _ => "送达情况不明，未重发",
    };
    let target = match t(&v["provider"]) {
        "github" => "GitHub 仓库",
        "crossref" => "Crossref 论文",
        "wiki" => "中文维基",
        _ => "SearXNG，可能转交其他搜索服务",
    };
    let page = n(&v["page"]).max(1);
    let mut lines = vec![line(target, t(&v["address"]))];
    if state == "done" {
        if let Some(list) = v["sources"].as_array() {
            lines.push(if list.is_empty() {
                line(
                    "本页没有可用结果",
                    "没有找到可用的链接，可以换个关键词再试。",
                )
            } else {
                let start = n(&v["sourceOffset"]);
                let end = start + list.len() as i32;
                let total = n(&v["sourceCount"]).max(end);
                line(
                    &format!("本页第 {}–{end} 条，共 {total} 条", start + 1),
                    if total > 5 {
                        "换组只查看已返回的内容。摘要有待核实，可复制链接查看原文。"
                    } else {
                        "摘要有待核实，可以复制链接查看原文，或回到对话继续比较。"
                    },
                )
            });
            for hit in list {
                let url = t(&hit["url"]);
                lines.push(RouteLine {
                    copy: url.into(),
                    action: "复制链接".into(),
                    ..line(
                        t(&hit["title"]),
                        &format!("{}\n{}", t(&hit["extract"]), url),
                    )
                });
            }
        }
    } else if state == "withdrawn" {
        lines.push(line(
            "已撤回这次查询",
            "原条件或权限发生了变化。先核对当前方案，需要时再发起查询。",
        ));
    } else if matches!(state, "failed" | "unknown") {
        lines.push(line("没有重试", "可检查网络或变动，回到对话重新提出查询。"));
    }
    let via = if v["origin"] == "watch" {
        "助手发现"
    } else {
        "对话"
    };
    RouteCard {
        id: n(&v["id"]),
        order: n(&v["order"]),
        pending: state == "pending",
        source_offset: n(&v["sourceOffset"]),
        source_next: n(&v["sourceNext"]),
        can_next: state == "done"
            && v["can_next"] == true
            && v["late"] != true
            && n(&v["sourceNext"]) == 0,
        header: format!(
            "{} · {} · 第 {page} 页 · {}",
            via,
            t(&v["recorded"]),
            status
        )
        .into(),
        title: t(&v["term"]).into(),
        summary: t(&v["reason"]).into(),
        token: t(&v["token"]).into(),
        address: t(&v["address"]).into(),
        lines: Rc::new(VecModel::from(lines)).into(),
        ..Default::default()
    }
}

pub fn clear(ui: &Chat) {
    ui.set_affected_plans(Default::default());
    ui.set_route_step("".into());
    ui.set_has_routes(false);
    ui.set_route_count(0);
    ui.set_watched_queries(Default::default());
    ui.set_route_page(Default::default())
}

pub fn update(ui: &Chat, v: &Value) {
    let info = &v["routes"];
    if v["capabilities"]["routes"] != 1 || info["room"] != v["active"] {
        clear(ui);
        return;
    }
    let p = ui.get_route_page();
    let related = supply::updates(ui, info);
    if p.opened
        && (v["active"] != p.room
            || v["project"] != p.project
            || (info["recent"].is_null() && !related))
    {
        ui.set_route_page(Default::default());
    }
    ui.set_has_routes(n(&info["recent"]) > 0 || related);
    ui.set_route_count(n(&info["pending"]));
    let rooms = info["watch"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| Room {
            id: n(&r["id"]),
            title: t(&r["title"]).into(),
            unread: n(&r["pending"]),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    ui.set_watched_queries(Rc::new(VecModel::from(rooms)).into());
}

pub fn receive(ui: &Chat, v: &Value) {
    let p = ui.get_route_page();
    if !p.opened
        || p.key.is_empty()
        || p.key.as_str() != t(&v["key"])
        || v["room"] != ui.get_active()
        || v["project"] != ui.get_project()
    {
        return;
    }
    let downloaded = if !p.download.is_empty() && v["ok"] == true {
        Some(study::save(ui, &p, &v["download"]))
    } else {
        None
    };
    let mut items = v["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| annotate(v, note(v)))
        .collect::<Vec<_>>();
    items.extend(
        v["checks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| annotate(v, query(v))),
    );
    items.sort_by_key(|r| std::cmp::Reverse(r.order));
    let requested = v["focus"]
        .as_i64()
        .map(|_| n(&v["focus"]))
        .unwrap_or(p.focus);
    let focus = if items.iter().any(|r| r.order == requested) {
        requested
    } else {
        0
    };
    ui.set_route_page(RoutePage {
        opened: true,
        room: p.room,
        project: p.project,
        focus,
        cursor: n(&v["cursor"]),
        next: n(&v["next"]),
        selected: items
            .iter()
            .find(|r| r.order == focus)
            .cloned()
            .unwrap_or_default(),
        records: Rc::new(VecModel::from(items)).into(),
        notice: if let Some(message) = downloaded {
            message
        } else if v["blocked"] == true && v["recorded"] == false {
            "有变动需要核对，未保存倾向。请先查看本对话的变动提示。"
        } else if v["ok"] == true {
            ""
        } else {
            "条件已变或服务忙，操作未确认。请核对最新记录。"
        }
        .into(),
        ..Default::default()
    })
}

fn unavailable(ui: &Chat) {
    ui.set_route_page(RoutePage {
        opened: true,
        room: ui.get_active(),
        project: ui.get_project(),
        notice: "还没收到主服务确认。请刷新核对，避免重复操作。".into(),
        ..Default::default()
    });
}
fn request(ui: &Chat, mut v: Value, focus: i32, cursor: i32) {
    let room = ui.get_active();
    let project = ui.get_project();
    let ticket = uuid::Uuid::new_v4().simple().to_string();
    v["op"] = json!("routes");
    v["project"] = json!(project);
    v["room"] = json!(room);
    v["key"] = json!(ticket);
    v["cursor"] = json!(cursor);
    let mut p = ui.get_route_page();
    if !p.opened || p.room != room || p.project != project || p.cursor != cursor {
        p = Default::default();
    }
    if v["action"] == "list"
        && v.get("sourceId").is_none()
        && focus > 0
        && focus == p.selected.order
        && p.selected.source_offset > 0
    {
        v["sourceId"] = json!(p.selected.id);
        v["sourceOffset"] = json!(p.selected.source_offset);
    }
    ui.set_route_page(RoutePage {
        opened: true,
        room,
        project,
        focus,
        cursor,
        key: ticket.as_str().into(),
        download: if matches!(v["cmd"].as_str(), Some("a" | "b")) {
            t(&v["cmd"]).into()
        } else {
            Default::default()
        },
        ..p
    });
    if !ui.get_connected() || !write(v) {
        unavailable(ui);
        return;
    }
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_secs(12), move || {
        if let Some(ui) = weak.upgrade()
            && ui.get_route_page().key.as_str() == ticket
        {
            unavailable(&ui);
        }
    });
}
pub fn changed(ui: &Chat, v: &Value) {
    let p = ui.get_route_page();
    if p.opened && v["room"] == p.room && v["project"] == p.project && p.key.is_empty() {
        request(ui, json!({"action":"list"}), p.focus, p.cursor);
    }
}

pub fn install(ui: &Chat) {
    let weak = ui.as_weak();
    ui.on_route_action(move |action, order, choice| {
        let Some(ui) = weak.upgrade() else { return };
        let mut p = ui.get_route_page();
        if !p.key.is_empty() {
            return;
        }
        if action == "expand" {
            p.focus = order;
            p.page_error="".into();
            p.selected = p
                .records
                .iter()
                .find(|r| r.order == order)
                .unwrap_or_default();
            ui.set_route_page(p);
            return;
        }
        let current = || {
            p.opened
                && p.focus == order
                && p.room == ui.get_active()
                && p.project == ui.get_project()
        };
        match action.as_str() {
            "edit-page" if current() && p.selected.enter_page=>{
                p.page_error="".into();
                ui.set_route_page(p);
            }
            "open" | "newest" => request(&ui, json!({"action":"list"}), 0, 0),
            "reload" => request(&ui, json!({"action":"list"}), p.focus, p.cursor),
            "more" => request(&ui, json!({"action":"list"}), 0, p.next),
            cmd if cmd.starts_with("supply-") && current() && p.selected.build_version>0 => {
                request(&ui,json!({"action":"supply","id":p.selected.id,"revision":p.selected.build_version,"cmd":&cmd[7..]}),order,p.cursor);
            }
            cmd if cmd.starts_with("method-") && current() && p.selected.method => {
                request(
                    &ui,
                    json!({"action":"method","id":p.selected.id,"revision":p.selected.version,
                    "cmd":&cmd[7..],"turn":choice}),
                    order,
                    p.cursor,
                );
            }
            cmd if cmd.starts_with("study-") && current() && p.selected.study => {
                let mut cmd = &cmd[6..];
                let mut number = choice;
                if let Some(value) = cmd.strip_prefix("page/") {
                    let Ok(page) = value.trim().parse::<i32>() else {
                        p.page_error = "请输入本册上的页码。".into();
                        ui.set_route_page(p);
                        return;
                    };
                    if page < 1 || page > p.selected.limit {
                        p.page_error = format!("请填写本册第 1 到 {} 页，按页脚为准。",p.selected.limit).into();
                        ui.set_route_page(p);
                        return;
                    }
                    number = page;
                    cmd = "page";
                }
                request(
                    &ui,
                    json!({"action":"study","id":p.selected.id,"revision":p.selected.version,
                        "cmd":cmd,"choice":number}),
                    order,
                    p.cursor,
                );
            }
            "sources" if current() && choice>=0 && p.selected.id>0 && p.selected.order==order => {
                request(&ui,json!({"action":"list","sourceId":p.selected.id,"sourceOffset":choice}),order,p.cursor)
            }
            "allow" | "dismiss" | "prefer" | "next_query" if current() => {
                if let Some(r) = p.records.iter().find(|r| r.order == order) {
                    if (r.late && action == "allow") || (action == "next_query" && !r.can_next) {
                        return;
                    }
                    request(
                        &ui,
                        json!({"action":action.as_str(),"id":r.id,"token":r.token.as_str(),
                        "address":r.address.as_str(),"revision":r.version,"choice":choice,"sourceOffset":r.source_offset}),
                        order,
                        p.cursor,
                    );
                }
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuation_only_offered_on_a_current_receipt() {
        let first = query(
            &json!({"state":"done","can_next":true,"sourceNext":5,"sourceCount":10,"sources":[{}]}),
        );
        assert_eq!(first.source_next, 5);
        assert!(!first.can_next);
        let last = query(
            &json!({"state":"done","can_next":true,"sourceOffset":5,"sourceCount":6,"sources":[{"title":"独有结果"}]}),
        );
        assert_eq!(last.source_offset, 5);
        assert!(last.can_next);
        assert!(last.lines.row_data(1).unwrap().title.contains("6–6"));
        assert_eq!(last.lines.row_data(2).unwrap().title, "独有结果");
        let mut v = json!({"state":"done","can_next":true,"page":2});
        assert!(query(&v).can_next);
        assert!(query(&v).header.contains("第 2 页"));
        v["late"] = json!(true);
        assert!(!query(&v).can_next);
        v["late"] = json!(false);
        v["state"] = json!("pending");
        assert!(!query(&v).can_next);
    }
    #[test]
    fn late_queries_keep_the_withdrawal_button_and_explain_the_change() {
        let v = json!({"state":"pending","late":true,"reason":"有用","warning":"仅供回顾"});
        let card = annotate(&v, query(&v));
        assert!(card.pending && card.late);
        assert_eq!(card.summary, "仅供回顾\n有用");
        assert!(card.header.contains("未发送"));
        assert!(!annotate(&json!({}), query(&v)).late);
    }
    #[test]
    fn late_comparison_keeps_only_the_previous_choice_for_withdrawal() {
        let mut v = json!({"late":true,"warning":"仅供回顾","choice":2,
            "document":{"options":[{"name":"甲"},{"name":"乙"}],"judgement":"原判断"}});
        let choices = |data: &Value| {
            note(data)
                .lines
                .iter()
                .filter(|l| l.choice > 0)
                .map(|l| (l.choice, l.selected))
                .collect::<Vec<_>>()
        };
        assert_eq!(choices(&v), [(2, true)]);
        v["choice"] = json!(0);
        assert!(choices(&v).is_empty());
        v["late"] = json!(false);
        assert_eq!(choices(&v), [(1, false), (2, false)]);
    }
    #[test]
    fn copied_measurements_show_status_and_exact_digits_even_when_late() {
        for (choice, state) in [
            (0, "待核对"),
            (1, "已核对记录"),
            (2, "用于拟合"),
            (3, "留作复核"),
            (4, "需要更正"),
        ] {
            for late in [false, true] {
                let digits: Value = serde_json::from_str("1.1000000000000000001").unwrap();
                let v = json!({"choice":choice,"late":late,"warning":"仅供回顾",
                    "document":{"kind":"test","form":"field","numeric":{"value":digits,"within":false}}});
                let detail = records::card(&v);
                let content = detail
                    .lines
                    .iter()
                    .find(|l| l.action == "复制完整记录")
                    .unwrap()
                    .copy;
                assert!(content.contains(state));
                assert_eq!(content.contains("仅供回顾"), late);
                assert!(content.contains("1.1000000000000000001") && content.contains("超出范围"));
            }
        }
    }
    #[test]
    fn whole_books_can_be_saved_before_start_and_during_every_step() {
        for phase in [
            "ready",
            "page",
            "formula",
            "condition",
            "answer",
            "review",
            "print",
        ] {
            let row = study::card(&json!({"id":3,"revision":4,
                "document":{"kind":"guide","a":111,"b":112,"materials":[{"missing":1,"gap":"原页 2 未取得正文"}]},
                "study":{"stage":phase,"pages":111,"edition":"a","task":"首次回答"}}));
            let buttons = row
                .lines
                .iter()
                .map(|line| line.cmd.to_string())
                .collect::<Vec<_>>();
            let pos = |key: &str| buttons.iter().position(|button| button == key).unwrap();
            assert!(pos("a") < pos("b"), "{phase}");
            if phase == "ready" {
                assert!(pos("b") < pos("begin"));
                assert!(row.lines.iter().any(|l| l.body.contains("原页 2")));
            }
            assert_eq!(row.enter_page, phase == "page");
            if phase == "page" {
                assert_eq!(row.limit, 111);
            }
        }
    }

    #[test]
    fn isolated_and_historical_trials_do_not_offer_feedback_or_sharing() {
        let v = json!({"id":1,"document":{"kind":"method"},"method":{
            "active":1,"policy":"trial","project":true,"localOnly":true,
            "exam":{"id":1,"eligible":true},"attempts":[{"state":"complete","historical":true,"used":1}]}});
        let row = methods::card(&v);
        assert!(row.header.contains("本对话试用中"));
        assert!(row.lines.iter().any(|l| l.body.contains("来源对话已隔离")));
        assert!(row.lines.iter().any(|l| l.body.contains("不计入推广依据")));
        assert!(
            !row.lines
                .iter()
                .any(|l| matches!(l.cmd.as_str(), "broaden" | "good" | "wrong" | "failed"))
        );
    }

    #[test]
    fn late_method_is_readable_without_enabling_a_trial_or_an_old_version() {
        let mut v = json!({"id":3,"late":true,"document":{"kind":"method"},
            "method":{"active":0,"policy":"off","previous":2,"previousLate":true}});
        let commands = |data: &Value| {
            note(data)
                .lines
                .iter()
                .map(|l| l.cmd.to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        };
        assert!(commands(&v).is_empty());
        v["late"] = json!(false);
        assert_eq!(commands(&v), ["trial"]);
        v["method"]["previousLate"] = json!(false);
        assert_eq!(commands(&v), ["trial", "restore"]);
    }
}
