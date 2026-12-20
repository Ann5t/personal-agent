//! Read-only archive navigation is independent of live room/project navigation.
use crate::{ArchiveDesk, ArchiveRow, Chat, Native, Services, files::Upload, write};
use serde_json::{Value, json};
use slint::{ComponentHandle, VecModel};
use std::{cell::RefCell, rc::Rc};

fn value(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn n(v: &Value) -> i32 {
    v.as_i64()
        .and_then(|i| i.try_into().ok())
        .unwrap_or_default()
}
fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn kind(s: &str) -> &'static str {
    match s {
        "project" => "项目",
        "chat" => "对话",
        "message" => "消息",
        "memory" => "旧记忆",
        "task" => "任务",
        "file" => "附件",
        "setting" => "设置",
        "plugin" => "插件",
        "clue" => "记忆",
        "group" => "项目记录",
        "thread" => "原对话",
        "versions" => "历史版本",
        "pending" => "待处理",
        "sources" => "来源",
        "read" => "正在校验",
        "parts" => "传输中断",
        "review" => "待确认",
        "failed" => "校验失败",
        "source" => "来源",
        _ => "全部",
    }
}
fn source(v: &Value) -> String {
    let k = value(&v["kind"]);
    let state = match value(&v["state"]) {
        "archived" => "已归档",
        "summary" => "交接摘要 · 无原件，未核实",
        "unavailable" | "missing" => "原件缺失",
        "available" => "含原件",
        "unfinished" => "未完成",
        "installed" => "已安装",
        "used" => "用过",
        "inferred" | "hypothesis" => "旧助手推断",
        "superseded" | "retired" => "已更正",
        "active" => "",
        "rejected" => "已否定",
        s => s,
    };
    let who = if state == "旧助手推断" {
        ""
    } else {
        match value(&v["role"]) {
            "assistant" => "旧助手",
            "user" => "你",
            _ => "",
        }
    };
    let branch = if k == "message" && v["selected"] != true {
        "其他分支"
    } else {
        ""
    };
    [
        if who.is_empty() || k != "message" {
            kind(k)
        } else {
            ""
        },
        who,
        state,
        branch,
        value(&v["label"]),
        value(&v["at"]),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}
fn line(v: &Value, i: usize) -> ArchiveRow {
    let body = clean(value(&v["snippet"]));
    let title = clean(value(&v["title"]));
    let pending = match value(&v["kind"]) {
        "read" | "parts" | "review" | "failed" => format!("迁入包 {}", n(&v["id"])),
        _ => String::new(),
    };
    let label = if !title.is_empty() {
        title.clone()
    } else if !body.is_empty() {
        body.clone()
    } else if !pending.is_empty() {
        pending
    } else {
        value(&v["uid"]).into()
    };
    ArchiveRow {
        at: i as i32,
        title: label.into(),
        sub: source(v).into(),
        content: format!(
            "{}{}",
            value(&v["snippet"]),
            if n(&v["length"]) > 1000 { "…" } else { "" }
        )
        .into(),
        human: v["role"] == "user",
        snippet: if !title.is_empty() {
            body.into()
        } else {
            Default::default()
        },
    }
}
fn report(v: &Value) -> String {
    let r = &v["report"];
    if v["phase"] == "failed" {
        return value(&r["error"]).into();
    }
    if v["phase"] == "read" {
        return "正在本地检查完整性、去重和整理线索。可以关闭这里，稍后到「待处理」查看。".into();
    }
    if v["phase"] == "parts" {
        return format!(
            "主服务保留了 {} 字节。请重新选择原包，从中断处继续。",
            v["size"]
        );
    }
    let mut lines = vec![];
    let amounts = |k| r[k].as_u64().unwrap_or_default();
    if r["summary"]==true{lines.push("仅交接摘要，无原件，内容未核实。".to_string());}
    if v["phase"]=="ready"{lines.push("这份包已保存。以下是首次迁入时的统计，重复选择不会再添加。".to_string());}
    lines.push(format!(
        "新增 {} 条，其中新版本 {} 条。跳过重复 {} 条、已清除 {} 条。",
        amounts("added"),
        amounts("revisions"),
        amounts("duplicates"),
        amounts("removed")
    ));
    let categories = [
        "chat", "message", "project", "file", "memory", "task", "setting", "plugin",
    ]
    .into_iter()
    .filter_map(|k| Some(format!("{} {}", kind(k), r["counts"][k].as_u64()?)))
    .collect::<Vec<_>>();
    lines.push(format!(
        "包内记录\n{}",
        categories
            .chunks(3)
            .map(|r| r.join("　"))
            .collect::<Vec<_>>()
            .join("\n")
    ));
    lines.push(format!(
        "附件原件 {} 份，找到 {} 条待核对的偏好或更正。",
        amounts("objects"),
        amounts("clues")
    ));
    let mut warnings = vec![];
    for (id, label) in [
        ("redacted_fields", "已脱敏的字段"),
        ("missing_files", "缺少原件的引用"),
        ("uninspected_binary_files", "无法自动检查的二进制文件"),
        ("ambiguous_branches", "未确定当前分支"),
        ("unknown_branch", "分支标记缺失"),
        ("non_display_nodes", "跳过的非展示节点"),
        ("generated_ids", "补建的对话编号"),
        ("duplicates", "打包时已去重"),
    ] {
        if let Some(i) = r["omissions"][id].as_u64().filter(|i| *i > 0) {
            warnings.push(format!("{label} {i}"))
        }
    }
    if !warnings.is_empty() {
        lines.push(warnings.join("　"));
    }
    lines.push(if v["phase"]=="ready"{"已存入旧助手历史。可以查阅、接续或逐条核对记忆。工作区没有自动增加内容。"}else{"确认后，连接此主服务的设备都能查看。旧记录不会自动发给模型，旧任务、设置和插件不会自动启用。"}.into());
    lines.join("\n\n")
}

#[derive(Default, Clone)]
struct Route {
    kind: String,
    focus: i32,
    offset: i32,
    query: String,
    source: String,
    label: String,
    id: i32,
    report: bool,
}
#[derive(Default)]
pub struct State {
    route: Route,
    history: Vec<Route>,
    page: Value,
}
pub type Browser = Rc<RefCell<State>>;

fn clear(a: &ArchiveDesk) {
    a.set_ticket("".into());
    a.set_notice("".into());
    a.set_rows(Default::default());
    a.set_body("".into());
    a.set_meta("".into());
    a.set_proof("".into());
    a.set_title("".into());
    a.set_details("".into());
    a.set_keyword("".into());
    a.set_topic("".into());
    a.set_source_label("".into());
    a.set_confirm("".into());
    a.set_phase("".into());
    a.set_current(0);
    a.set_filter("".into());
    a.set_back(false);
    a.set_more(false);
    a.set_offset(0);
    a.set_extra(false);
    a.set_pending(0);
    a.set_filename("".into());
    a.set_filesize("".into());
    a.set_tab(-1);
    a.set_transfer("".into());
}
pub fn close(ui: &Chat, state: &Browser) {
    clear(&ui.global::<ArchiveDesk>());
    *state.borrow_mut() = State::default();
}
pub fn offline(ui: &Chat) {
    let a = ui.global::<ArchiveDesk>();
    if a.get_opened() {
        a.set_transfer("".into());
        a.set_ticket("".into());
        a.set_confirm("".into());
        a.set_notice("连接已断开。恢复后请刷新列表，未确认的操作不会重发。".into());
    }
}
fn request(ui: &Chat, mut v: Value) {
    let a = ui.global::<ArchiveDesk>();
    if !ui.get_connected() || !ui.get_ready() {
        a.set_notice("连接恢复或文件传完后再试。".into());
        return;
    }
    let key = uuid::Uuid::new_v4().simple().to_string();
    v["op"] = "archive".into();
    v["ticket"] = key.clone().into();
    a.set_notice("".into());
    a.set_ticket(key.clone().into());
    if !write(v) {
        a.set_ticket("".into());
        a.set_notice("请检查主服务的连接。".into());
        return;
    }
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_secs(45), move || {
        if let Some(ui) = weak.upgrade() {
            let a = ui.global::<ArchiveDesk>();
            if a.get_ticket() == key {
                a.set_ticket("".into());
                a.set_notice("操作还未确认。重新打开后核对结果。".into());
            }
        }
    });
}
fn load(ui: &Chat, state: &State) {
    let r = &state.route;
    let action = if r.report {
        "report"
    } else if r.id > 0 {
        "read"
    } else {
        "browse"
    };
    request(
        ui,
        json!({"action":action,"kind":r.kind,"focus":r.focus,"source":r.source,"query":r.query,"offset":r.offset,"id":r.id}),
    )
}
impl State {
    fn visit(&mut self, route: Route) {
        if self.history.len() > 31 {
            self.history.remove(0);
        }
        self.history.push(std::mem::replace(&mut self.route, route));
    }
}
fn render(ui: &Chat, state: &State) {
    let a = ui.global::<ArchiveDesk>();
    let v = &state.page;
    let r = &state.route;
    a.set_title("".into());
    a.set_body("".into());
    a.set_meta("".into());
    a.set_details("".into());
    a.set_offset(r.offset);
    a.set_more(v["more"] == true);
    a.set_back(!state.history.is_empty());
    a.set_keyword(r.query.clone().into());
    a.set_filter(r.kind.clone().into());
    a.set_source_label(r.label.clone().into());
    a.set_current(n(&v["id"]));
    a.set_phase(value(&v["phase"]).into());
    a.set_heading(kind(&r.kind).into());
    a.set_extra(false);
    a.set_kind(value(&v["kind"]).into());
    a.set_filename("".into());
    a.set_filesize("".into());
    a.set_topic("".into());
    a.set_confirm("".into());
    a.set_tab(match value(&v["mode"]) {
        "list" => {
            let rows = v["items"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(i, x)| line(x, i))
                .collect::<Vec<_>>();
            a.set_rows(Rc::new(VecModel::from(rows)).into());
            a.set_pending(n(&v["pending"]));
            0
        }
        "report" => {
            a.set_title(
                match value(&v["phase"]) {
                    "ready" => "已迁入",
                    "parts" => "继续传输",
                    "failed" => "未迁入",
                    "read" => "正在核对",
                    _ => "核对迁入范围",
                }
                .into(),
            );
            a.set_meta(value(&v["label"]).into());
            a.set_body(report(v).into());
            2
        }
        _ => {
            let k = value(&v["kind"]);
            let role = value(&v["role"]);
            let mut details = vec![];
            let mut title = clean(value(&v["title"]));
            if title.is_empty() {
                title = kind(k).into()
            }
            a.set_title(title.into());
            a.set_meta(source(v).into());
            a.set_summary(v["state"]=="summary");
            a.set_body(value(&v["body"]).into());
            a.set_latest(n(&v["latest"]) == n(&v["id"]));
            a.set_versions(n(&v["versions"]));
            a.set_chat(n(&v["chat_id"]));
            a.set_project(n(&v["project_id"]));
            a.set_can_adopt(
                v["adopted"] != true
                    && role == "user"
                    && n(&v["length"]) <= 384
                    && n(&v["length"]) >= 3
                    && ((k == "memory"
                        && !matches!(
                            value(&v["state"]),
                            "superseded" | "inferred" | "rejected" | "retired" | "hypothesis"
                        ))
                        || (k == "message" && v["selected"] == true)),
            );
            a.set_messages(n(&v["messages"]));
            a.set_selected(n(&v["selected_count"]));
            a.set_available(n(&v["available"]));
            if v["adopted"] == true {
                details.push("已核对过这句话。需要更正时请在对话中说明。".into());
            }
            if k != "project" && !value(&v["project_name"]).is_empty() {
                details.push(format!("项目 · {}", value(&v["project_name"])));
            }
            if k != "chat" && !value(&v["chat_title"]).is_empty() {
                details.push(format!("来自「{}」", value(&v["chat_title"])));
            }
            if k == "chat" {
                details.push(format!(
                    "共 {} 条消息，当前分支 {} 条。接续时将保留原记录，单独打开一份对话。",
                    n(&v["messages"]),
                    n(&v["selected_count"])
                ));
            }
            if matches!(k, "chat" | "project") {
                details.push(format!(
                    "可带回 {} 份原件，缺失 {} 份。",
                    n(&v["available"]),
                    n(&v["missing"])
                ));
            }
            if n(&v["related"]) > 0 {
                details.push(format!(
                    "另有 {} 条同名记忆。请先核对是否有更正。",
                    n(&v["related"])
                ));
            }
            if matches!(k, "task" | "plugin" | "setting") {
                details.push("仅供查阅。没有运行任务、更改设置或恢复授权。".into());
            }
            if k == "file" {
                if value(&v["digest"]).is_empty() {
                    details.push("仅有引用，原件未随包迁入。".into());
                } else {
                    details.push(format!(
                        "{} 字节 · SHA-256\n{}",
                        v["bytes"],
                        value(&v["digest"])
                    ));
                    let name = value(&v["title"])
                        .rsplit(['\\', '/'])
                        .next()
                        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
                        .unwrap_or("附件");
                    a.set_filename(name.into());
                    a.set_filesize(v["bytes"].to_string().into());
                }
            }
            let mut proof = vec![];
            for (field, label) in [
                ("original", "原始编号"),
                ("node", "原节点"),
                ("parent", "上一级"),
                ("uid", "记录编号"),
                ("project", "项目编号"),
            ] {
                if !value(&v[field]).is_empty() {
                    proof.push(format!("{label}  {}", value(&v[field])))
                }
            }
            a.set_proof(proof.join("\n").into());
            a.set_details(details.join("\n").into());
            1
        }
    });
    a.set_revision(a.get_revision().wrapping_add(1));
}

pub fn install(ui: &Chat, sending: Upload) -> Browser {
    let state = Browser::default();
    let shared = state.clone();
    let weak = ui.as_weak();
    ui.global::<ArchiveDesk>().on_action(move |action, num| {
        let Some(ui) = weak.upgrade() else { return };
        let a = ui.global::<ArchiveDesk>();
        let op = action.as_str();
        if op == "close" {
            return close(&ui, &shared);
        }
        if op == "back" {
            if !a.get_confirm().is_empty() {
                a.set_confirm("".into());
                return;
            }
            if a.get_tab() == 3 {
                a.set_tab(0);
                return;
            }
            if shared.borrow().history.is_empty() {
                return close(&ui, &shared);
            }
        }
        if op == "select" {
            if ui.get_connected() && ui.get_ready() {
                a.set_notice("".into());
                Native::pick(&ui, &sending, false)
            }
            return;
        }
        if a.get_waiting() && op != "back" {
            return;
        }
        let mut s = shared.borrow_mut();
        let current = s.route.id;
        if op == "confirm" && a.get_confirm() != "forget_source" && current != a.get_current() {
            a.set_notice("记录已变更。请重新打开后核对。".into());
            a.set_confirm("".into());
            return;
        }
        match op {
            "start" => {
                *s = State::default();
                clear(&a);
                a.set_tab(0);
            }
            "back" => {
                a.set_ticket("".into());
                s.route = s.history.pop().unwrap_or_default();
            }
            "main" => {
                s.route = Route::default();
                s.history.clear();
            }
            "find" => {
                s.route.query = a.get_keyword().to_string();
                s.route.offset = 0;
            }
            "type" => {
                s.route.kind = [
                    "", "chat", "project", "clue", "file", "task", "setting", "plugin",
                ]
                .get(num as usize)
                .copied()
                .unwrap_or("")
                .into();
                s.route.offset = 0;
                s.route.query = a.get_keyword().to_string();
            }
            "sources" | "pending" => s.visit(Route {
                kind: op.into(),
                ..Route::default()
            }),
            "versions" | "group" | "thread" => s.visit(Route {
                kind: op.into(),
                focus: current,
                ..Route::default()
            }),
            "pick" => {
                let row = &s.page["items"][num as usize];
                let id = n(&row["id"]);
                if id == 0 {
                    return;
                }
                let next = match s.route.kind.as_str() {
                    "sources" => Route {
                        source: value(&row["source"]).into(),
                        focus: id,
                        label: value(&row["title"]).into(),
                        ..Route::default()
                    },
                    "pending" => Route {
                        id,
                        report: true,
                        ..Route::default()
                    },
                    _ => Route {
                        id,
                        ..Route::default()
                    },
                };
                s.visit(next);
            }
            "view" => s.visit(Route {
                id: num,
                ..Route::default()
            }),
            "next" => {
                s.route.offset = n(&s.page["next"]);
            }
            "prev" => {
                s.route.offset = (s.route.offset - if current > 0 { 2400 } else { 22 }).max(0)
            }
            "refresh" => {}
            "confirm" => {
                let confirm = a.get_confirm();
                let action = confirm.as_str();
                if action.is_empty() {
                    return;
                }
                let id = if action == "forget_source" {
                    s.route.focus
                } else {
                    current
                };
                let cmd = json!({"action":action,"id":id,"confirm":true,"source":s.route.source,
       "stamp":s.page["stamp"],"topic":a.get_topic().as_str()});
                a.set_confirm("".into());
                request(&ui, cmd);
                return;
            }
            "approve" | "retry" => {
                request(&ui, json!({"action":op,"id":current,"confirm":true}));
                return;
            }
            _ => return,
        }
        load(&ui, &s);
    });
    state
}

pub fn receive(ui: &Chat, v: &Value, state: &Browser) {
    let a = ui.global::<ArchiveDesk>();
    if !a.get_opened() {
        return;
    }
    if v["event"] == "archive_removed" {
        close(ui, state);
        ui.set_status("旧记录已在另一台设备清除。".into());
        return;
    }
    let page = &v["page"];
    let completed = v["event"] == "archive_done";
    if completed && (a.get_tab() != 2 || a.get_current() != n(&page["id"]) || a.get_waiting()) {
        a.set_notice("迁入包已核对，请在「待处理」查看。".into());
        a.set_pending(a.get_pending().max(1));
        return;
    }
    if !completed && value(&v["ticket"]) != a.get_ticket().as_str() {
        return;
    }
    a.set_ticket("".into());
    a.set_transfer("".into());
    if let Some(reason) = v["failure"].as_str() {
        a.set_notice(reason.into());
        return;
    }
    if page["mode"] == "open" {
        close(ui, state);
        ui.invoke_archive_navigate();
        if page["existing"] == true {
            ui.set_status("已打开之前带回的内容。".into());
        }
        return;
    }
    if page["mode"] == "adopted" {
        a.set_notice("已保存为个人偏好，依据保存在归档对话中。".into());
        a.set_can_adopt(false);
        return;
    }
    let mut s = state.borrow_mut();
    if matches!(value(&page["mode"]), "forgotten" | "discarded") {
        *s = State::default();
        load(ui, &s);
        return;
    }
    if page["mode"] == "report" && (!s.route.report || s.route.id != n(&page["id"])) {
        s.visit(Route {
            id: n(&page["id"]),
            report: true,
            ..Route::default()
        });
    }
    a.set_notice("".into());
    s.page = page.clone();
    render(ui, &s);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_separates_repeats_from_revisions_and_missing_originals() {
        let summary = report(
            &json!({"phase":"review","report":{"added":7,"revisions":2,"duplicates":5,
    "removed":1,"counts":{"message":12},"omissions":{"missing_files":8,"redacted_fields":3}}}),
        );
        for part in [
            "新增 7",
            "新版本 2",
            "重复 5",
            "已清除 1",
            "缺少原件的引用 8",
            "脱敏的字段 3",
        ] {
            assert!(summary.contains(part));
        }
    }
    #[test]
    fn different_branch_and_inferred_preference_stay_distinguishable() {
        assert!(
            source(&json!({"kind":"message","selected":false,"role":"assistant"}))
                .contains("其他分支")
        );
        assert!(source(&json!({"kind":"memory","state":"inferred"})).contains("旧助手推断"));
    }
}
