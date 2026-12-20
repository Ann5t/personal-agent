//! Viewer-local selection. Only a matching service receipt changes a choice.
use super::*;
mod methods;
mod records;
mod study;
fn n(v: &Value) -> i32 {
    v.as_i64()
        .and_then(|x| x.try_into().ok())
        .unwrap_or_default()
}
fn t(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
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
    let mut lines = vec![
        line("依据", t(&d["facts"])),
        line("原理", t(&d["principle"])),
        line("仍是假设", t(&d["assumptions"])),
        line("比较方案", "这里只记录倾向，不会自动运行、购买或联系他人。"),
    ];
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
            choice: index,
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
        let msg = t(&d[name]);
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
        summary: t(&d["judgement"]).into(),
        lines: Rc::new(VecModel::from(lines)).into(),
        ..Default::default()
    }
}

fn query(v: &Value) -> RouteCard {
    let state = t(&v["state"]);
    let status = match state {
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
    let mut lines = vec![line(target, t(&v["address"]))];
    if state == "done" {
        if let Some(list) = v["sources"].as_array() {
            lines.push(if list.is_empty() {
                line("没有可用结果", "这次没有查到足够的公开信息。")
            } else {
                line(
                    "索引摘要",
                    "内容有待核实。可以复制链接查看原文，或回到对话继续比较。",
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
    } else if matches!(state, "failed" | "withdrawn" | "unknown") {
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
        header: format!("{} · {} · {}", via, t(&v["recorded"]), status).into(),
        title: t(&v["term"]).into(),
        summary: t(&v["reason"]).into(),
        token: t(&v["token"]).into(),
        address: t(&v["address"]).into(),
        lines: Rc::new(VecModel::from(lines)).into(),
        ..Default::default()
    }
}

pub fn clear(ui: &Chat) {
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
    if p.opened && (v["active"] != p.room || v["project"] != p.project || info["recent"].is_null())
    {
        ui.set_route_page(Default::default());
    }
    ui.set_has_routes(n(&info["recent"]) > 0);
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
        .map(note)
        .collect::<Vec<_>>();
    items.extend(v["checks"].as_array().into_iter().flatten().map(query));
    items.sort_by_key(|r| std::cmp::Reverse(r.order));
    let focus = if items.iter().any(|r| r.order == p.focus) {
        p.focus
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
            p.selected = p
                .records
                .iter()
                .find(|r| r.order == order)
                .unwrap_or_default();
            ui.set_route_page(p);
            return;
        }
        match action.as_str() {
            "open" | "newest" => request(&ui, json!({"action":"list"}), 0, 0),
            "reload" => request(&ui, json!({"action":"list"}), p.focus, p.cursor),
            "more" => request(&ui, json!({"action":"list"}), 0, p.next),
            cmd if cmd.starts_with("method-")
                && p.opened
                && p.focus == order
                && p.room == ui.get_active()
                && p.project == ui.get_project()
                && p.selected.method =>
            {
                request(
                    &ui,
                    json!({"action":"method","id":p.selected.id,"revision":p.selected.version,
                    "cmd":&cmd[7..],"turn":choice}),
                    order,
                    p.cursor,
                );
            }
            cmd if cmd.starts_with("study-")
                && p.opened
                && p.focus == order
                && p.room == ui.get_active()
                && p.project == ui.get_project()
                && p.selected.study =>
            {
                let mut cmd = &cmd[6..];
                let mut number = choice;
                if let Some(value) = cmd.strip_prefix("page/") {
                    let Ok(page) = value.trim().parse::<i32>() else {
                        p.notice = "请输入本册上的页码。".into();
                        ui.set_route_page(p);
                        return;
                    };
                    if page < 1 || page > p.selected.limit {
                        p.notice = "页码不在本册范围内，请核对页脚。".into();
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
            "allow" | "dismiss" | "prefer"
                if p.opened
                    && p.focus == order
                    && p.room == ui.get_active()
                    && p.project == ui.get_project() =>
            {
                if let Some(r) = p.records.iter().find(|r| r.order == order) {
                    request(
                        &ui,
                        json!({"action":action.as_str(),"id":r.id,"token":r.token.as_str(),
                        "address":r.address.as_str(),"revision":r.version,"choice":choice}),
                        order,
                        p.cursor,
                    );
                }
            }
            _ => {}
        }
    });
}
