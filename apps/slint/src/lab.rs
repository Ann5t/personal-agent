//! The experiments panel is scoped to the current project. Never replay a
//! mutation after reconnecting or switch rooms behind the user's draft.
mod record;
use crate::{Chat, LabDesk, LabRow, Native, Pick, Services, write};
use serde_json::{Value, json};
use slint::{ComponentHandle, VecModel};
use std::{
    cell::RefCell,
    io::Write,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct State {
    scope: i32,
    page: Value,
    offset: i32,
    trial: i64,
    id: i64,
    action: String,
    waiting: Option<Instant>,
    poll: Option<Instant>,
    content: String,
    part: usize,
}
pub type Panel = Rc<RefCell<State>>;
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn clean(v: &Value) -> String {
    s(v).split_whitespace().collect::<Vec<_>>().join(" ")
}
fn num(v: &Value) -> i64 {
    v.as_i64().unwrap_or_default()
}
fn score(v: &Value) -> String {
    v.as_f64()
        .map(crate::measurement::summary)
        .unwrap_or_else(|| "暂无".to_owned())
}
fn status(v: &Value) -> &'static str {
    match s(v) {
        "proposal" => "待确认",
        "queued" => "等待运行",
        "running" => "运行中",
        "paused" => "已暂停",
        "target" => "达到数值目标",
        "limit" => "已到轮数上限",
        "flat" => "连续多轮未改善",
        "ended" => "程序提前结束",
        "ok" => "已记录",
        "unknown" => "结果待核实",
        "timeout" => "超时",
        "error" => "程序报错",
        "invalid" => "没有有效观测",
        "stopped" => "已停止",
        "failed" => "未取到结果",
        "yield" => "已为交办任务让路",
        "unavailable" => "设备不可用",
        _ => "请刷新",
    }
}
fn test_name(plan: &Value) -> String {
    match s(&plan["bench"]["tool"]) {
        "serial" => format!("USB 串口 · {}", clean(&plan["bench"]["label"])),
        "serial-demo" => "虚拟串口 · 示例数据".to_owned(),
        "ngspice" => "ngspice · 电路仿真".to_owned(),
        "iverilog" => "Icarus Verilog · 逻辑仿真".to_owned(),
        "avr" => "AVR GCC + simavr · ATmega328P".to_owned(),
        _ => String::new(),
    }
}

fn record_label(p: &Value) -> &'static str {
    if p["target"].is_number() {
        "最佳"
    } else if p["direction"] == "min" {
        "最低"
    } else {
        "最高"
    }
}

fn conditions(p: &Value) -> String {
    if p["bench"].is_object() {
        return match s(&p["bench"]["tool"]) {
            "serial" => {
                "只接收文本，最多 5 秒或 32 行。打开串口可能使开发板复位。不会发送命令或烧录。"
                    .into()
            }
            "serial-demo" => "使用独立的虚拟串口，接收三条模拟读数。不会连接实物。".into(),
            "avr" => "只在模拟器里运行一次，时钟 16 MHz，限时 30 秒。不会连接或烧录实物。".into(),
            _ => "在离线环境仿真一次，限时 30 秒。结果仅供核对，仍需实物验证。".into(),
        };
    }
    let marker = if p["direction"] == "min" {
        "≤"
    } else {
        "≥"
    };
    let goal = if let Some(target) = p["target"].as_f64() {
        format!(
            "{} {marker} {} 时停止",
            clean(&p["metric"]),
            crate::measurement::exact(target)
        )
    } else {
        let metric = clean(&p["metric"]);
        let rounds = num(&p["rounds"]);
        let patience = num(&p["patience"]);
        let seconds = num(&p["seconds"]);
        let stop = if patience < rounds - 1 {
            format!("连续 {patience} 轮没有刷新{}值就停。", record_label(p))
        } else {
            String::new()
        };
        return format!("记录{metric}，未设目标值。最多 {rounds} 轮。{stop}每轮限时 {seconds} 秒。");
    };
    format!(
        "{goal}。最多 {} 轮，连续 {} 轮没有改善就停。每轮限时 {} 秒。",
        num(&p["rounds"]),
        num(&p["patience"]),
        num(&p["seconds"])
    )
}
fn inputs(v: &Value) -> String {
    let mut out = vec![];
    for file in v["inputs"].as_array().into_iter().flatten() {
        out.push(format!(
            "{} · {} 字节\n/input/{} · SHA-256 {}",
            clean(&file["title"]),
            file["bytes"],
            file["id"],
            s(&file["digest"])
        ))
    }
    if out.is_empty() {
        "只运行计划里的程序，不读取附件。".into()
    } else {
        out.join("\n\n")
    }
}
fn summary(v: &Value) -> String {
    let scope = record::limits(v);
    if scope.is_empty() {
        return observation(v);
    }
    format!("{}\n{}", scope, observation(v))
}
fn progress_label(v: &Value) -> String {
    let p = &v["plan"];
    format!(
        "第 {} 轮{}，{} {}",
        v["best_step"],
        record_label(p),
        clean(&p["metric"]),
        score(&v["best"])
    )
}

fn observation(v: &Value) -> String {
    let p = &v["plan"];
    let r = &v["trial"];
    if p["bench"].is_object() {
        return format!(
            "{}\n{} · {}\n{}\n{}\n{}",
            clean(&p["title"]),
            test_name(p),
            clean(&v["device"]),
            clean(&p["question"]),
            status(&r["state"]),
            s(&r["note"])
        );
    }
    let mut text = format!(
        "{}\n{}\n{}\n{} · 完成 {} 轮",
        clean(&p["title"]),
        s(&p["question"]),
        conditions(p),
        status(&v["state"]),
        v["completed"]
    );
    if v["best"].is_number() {
        text += &format!("\n{}", progress_label(v))
    }
    if r["id"].is_number() {
        text += &format!(
            "\n第 {} 轮 · {} · {} · {} ms\n{} {}\n{}\n{}",
            r["step"],
            status(&r["state"]),
            clean(&r["machine"]),
            r["elapsed"],
            clean(&p["metric"]),
            score(&r["score"]),
            s(&r["note"]),
            s(&r["resources"])
        )
    }
    text
}
fn render_list(ui: &Chat, state: &mut State) {
    let a = ui.global::<LabDesk>();
    let v = &state.page;
    state.offset = num(&v["offset"]) as i32;
    let rows = v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, item)| {
            let tool = item["instrument"].is_string();
            let extra = if item["best"].is_number() {
                format!("{} {}", record_label(item), score(&item["best"]))
            } else if item["background"] == true {
                "主动实验".into()
            } else {
                clean(&item["metric"])
            };
            LabRow {
                at: i as i32,
                title: clean(&item["title"]).into(),
                status: if tool && item["state"] == "limit" {
                    "已完成"
                } else {
                    status(&item["state"])
                }
                .into(),
                sub: if tool {
                    format!("{} · 单次运行", clean(&item["instrument"]))
                } else {
                    format!("{} / {} 轮　{}", item["completed"], item["rounds"], extra)
                }
                .into(),
                pending: item["state"] == "proposal",
            }
        })
        .collect::<Vec<_>>();
    a.set_previous(state.offset > 0);
    a.set_more((state.offset as i64 + rows.len() as i64) < num(&v["count"]));
    a.set_rows(Rc::new(VecModel::from(rows)).into());
    a.set_enabled_here(v["access"]["enabled"] == true);
    a.set_other_computers(v["access"]["pool"] == true);
    a.set_available_computers(
        v["access"]["workers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("、")
            .into(),
    );
    a.set_eligible(v["access"]["eligible"] == true);
    a.set_why(s(&v["access"]["why"]).into());
    a.set_tab(0);
    a.set_loaded(true);
}
fn strip_duplicate_adapter_label(body: &str) -> &str {
    for prefix in [
        "虚拟串口样例，非实物读数",
        "USB 串口读数",
        "AVR 模拟器输出，未烧录或操作实物",
        "仿真程序输出，未验证实际电路",
    ] {
        if let Some(raw) = body.strip_prefix(&format!("{prefix}\n\n")) {
            return raw;
        }
    }
    body
}

fn render_detail(ui: &Chat, state: &State) {
    let a = ui.global::<LabDesk>();
    let v = &state.page;
    let p = &v["plan"];
    let title = clean(&p["title"]);
    let running = matches!(s(&v["state"]), "queued" | "running");
    let paused = v["state"] == "paused";
    let busy = v["busy"] == true;
    let active = running || paused && busy;
    let auto = v["background"] == true;
    let available = v["available"] == true;
    let tool = p["bench"].is_object();
    let read = matches!(s(&p["bench"]["tool"]), "serial" | "serial-demo");
    a.set_scope_note(record::limits(v).into());
    a.set_criteria(record::constraints(&v["protocol"]).into());
    a.set_recorded(v["trial"]["evidence"]["recorded"] == true);
    a.set_raw_ready(
        v["trial"]["evidence"]["bytes"]
            .as_u64()
            .is_some_and(|n| n > 0),
    );
    a.set_tool(tool);
    a.set_capture(read);
    a.set_physical(p["bench"]["tool"] == "serial");
    let label = if tool && v["state"] == "limit" {
        "已完成"
    } else if paused && busy {
        "正在停止"
    } else if v["state"] == "queued" && num(&v["completed"]) > 0 {
        "准备下一轮"
    } else {
        status(&v["state"])
    };
    let bench = test_name(p);
    let kind = if tool {
        bench.as_str()
    } else if auto {
        "主动实验 · 空闲时运行"
    } else if v["origin"] == "auto" {
        "你已接手"
    } else {
        "你交办的实验"
    };
    a.set_status(label.into());
    a.set_title(title.into());
    a.set_question(s(&p["question"]).trim().into());
    a.set_settings(conditions(p).into());
    a.set_inputs(if read {
        "本次仅在所示设备上采集，输出保存在主服务。".into()
    } else if tool {
        "只运行所示程序，不读取附件。请先核对程序和设备。".into()
    } else {
        inputs(v).into()
    });
    a.set_compute(
        format!(
            "{} · {}{}",
            kind,
            clean(&v["device"]),
            if p["fixed"] == true {
                " · 固定设备"
            } else {
                ""
            }
        )
        .into(),
    );
    a.set_reason(
        if !available {
            "原对话未完成或已移出这里，暂时无法启动。"
        } else if paused && busy {
            "等待设备确认停止。"
        } else if tool {
            if paused && v["spent"] == true && s(&v["reason"]).is_empty() {
                "本次串口授权已用完。请先核对采集记录。"
            } else {
                s(&v["reason"])
            }
        } else if !running && !paused && v["state"] != "target" && v["state"] != "proposal" {
            if v["best"]
                .as_f64()
                .zip(p["target"].as_f64())
                .is_some_and(|(best, limit)| crate::measurement::close_to_limit(best, limit))
            {
                "摘要显示的是近似值。原始值仍未达标，详见最佳轮的「本轮依据」。"
            } else if p["target"].is_number() {
                "未达到设定目标。"
            } else {
                "未设目标值，请结合每轮结果判断。"
            }
        } else {
            s(&v["reason"])
        }
        .into(),
    );
    let progress = if v["best"].is_number() {
        progress_label(v)
    } else {
        "还没有已确认的观测值".into()
    };
    let done = if running || paused {
        format!("{} / {} 轮", v["completed"], p["rounds"])
    } else {
        format!("共 {} 轮", v["completed"])
    };
    a.set_progress(format!("{done}　{progress}").into());
    a.set_fraction((num(&v["completed"]) as f32 / num(&p["rounds"]).max(1) as f32).clamp(0., 1.));
    a.set_can_pause(running);
    a.set_can_take(auto && (running || paused && !busy) && available);
    a.set_can_return(
        !auto && (running || paused && !busy) && available && p.get("bench").is_none(),
    );
    a.set_can_start(available && v["state"] == "proposal");
    a.set_can_resume(
        available
            && paused
            && !busy
            && v["expired"] != true
            && v["spent"] != true
            && (!auto || v["allowed"] == true),
    );
    a.set_can_delete(!active);
    let t = &v["trial"];
    a.set_has_trial(t["id"].is_number());
    a.set_trial(
        if tool {
            let outcome = if read && t["state"] == "error" {
                "未取得读数"
            } else {
                status(&t["state"])
            };
            format!("{} · {outcome}", test_name(p))
        } else {
            format!("第 {} 轮 · {}", t["step"], status(&t["state"]))
        }
        .into(),
    );
    let mut notes = vec![];
    if !tool && t["score"].is_number() {
        notes.push(format!("{} {}", clean(&p["metric"]), score(&t["score"])))
    }
    if !s(&t["note"]).is_empty() && s(&t["note"]) != a.get_reason().as_str() {
        let mut body = s(&t["note"]);
        if tool && v["protocol"].is_object() && t["state"] == "ok" {
            body = strip_duplicate_adapter_label(body);
        }
        notes.push(body.to_owned())
    }
    a.set_notes(notes.join("\n").into());
    let elapsed = if t["state"] == "running" {
        "".into()
    } else {
        format!(" · {} ms", t["elapsed"])
    };
    a.set_machine(
        format!(
            "{}{}\n{}",
            if tool {
                clean(&v["device"])
            } else {
                clean(&t["machine"])
            },
            elapsed,
            if tool { "" } else { s(&t["resources"]) }
        )
        .trim()
        .into(),
    );
    a.set_earlier(t["earlier"] == true);
    a.set_later(t["later"] == true);
    a.set_best(v["best"].is_number() && v["best_step"] != t["step"]);
    a.set_record_label(format!("看{}", record_label(p)).into());
    a.set_fixed_trial(state.trial > 0);
    a.set_artifact(t["artifact"] == true);
    a.set_preview(s(&t["preview"]).into());
    a.set_tab(1);
    a.set_loaded(true);
}
fn close_inner(ui: &Chat, state: &mut State) {
    let a = ui.global::<LabDesk>();
    a.set_tab(-1);
    a.set_rows(Default::default());
    a.set_ticket("".into());
    a.set_notice("".into());
    a.set_confirm("".into());
    a.set_content("".into());
    a.set_loaded(false);
    *state = State::default();
}

pub fn close(ui: &Chat, state: &Panel) {
    close_inner(ui, &mut state.borrow_mut())
}
pub fn offline(ui: &Chat, state: &Panel) {
    let a = ui.global::<LabDesk>();
    if a.get_opened() {
        a.set_ticket("".into());
        a.set_confirm("".into());
        a.set_notice("连接已断开。恢复后请刷新，刚才的操作不会重发。".into());
        let mut state = state.borrow_mut();
        state.waiting = None;
        state.poll = None;
        state.action.clear();
    }
}

fn request(ui: &Chat, state: &mut State, action: &str, direction: &str) {
    let a = ui.global::<LabDesk>();
    if state.scope != ui.get_project() {
        return close_inner(ui, state);
    }
    if !ui.get_connected() || !ui.get_ready() {
        a.set_notice("请在连接恢复后刷新。".into());
        return;
    }
    let ticket = uuid::Uuid::new_v4().simple().to_string();
    let v = &state.page;
    let trial =
        if matches!(action, "program" | "artifact" | "raw" | "receipt") || !direction.is_empty() {
            num(&v["trial"]["id"])
        } else {
            state.trial
        };
    let cmd = json!({"op":"lab","action":action,"project":state.scope,"experiment":state.id,
        "control":v["control"],"review":v["plan"]["bench"]["ticket"],"trial":trial,"direction":direction,"offset":state.offset,"ticket":ticket,
        "grant":v["access"]["revision"],"scope_revision":v["access"]["scope_revision"],"pool_revision":v["access"]["pool_revision"],
        "busy":v["busy"],"rev":v["rev"]});
    if action != "poll" {
        a.set_notice("".into());
    }
    state.poll = None;
    let mut cmd = cmd;
    if action == "receipt" {
        cmd["action"] = json!("detail");
    }
    if !write(cmd) {
        a.set_notice("未发出，请检查连接。".into());
        return;
    }
    a.set_ticket(ticket.into());
    state.waiting = Some(Instant::now());
    state.action = action.to_owned();
    if !direction.is_empty() {
        state.action = direction.to_owned();
    }
}
pub fn tick(ui: &Chat, state: &Panel) {
    let a = ui.global::<LabDesk>();
    if !a.get_opened() {
        return;
    }
    let mut w = state.borrow_mut();
    if w.scope != ui.get_project() {
        return close_inner(ui, &mut w);
    }
    if w.waiting
        .is_some_and(|t| t.elapsed() >= Duration::from_secs(20))
    {
        a.set_ticket("".into());
        a.set_notice("未收到确认，请刷新核对最新进度。".into());
        w.waiting = None;
    }
    if a.get_confirm().is_empty()
        && ui.get_ready()
        && ui.get_connected()
        && w.waiting.is_none()
        && w.poll.is_some_and(|t| t <= Instant::now())
    {
        let op = if w.id == 0 { "list" } else { "poll" };
        request(ui, &mut w, op, "");
    }
}

fn schedule(state: &mut State) {
    let v = &state.page;
    let running = |r: &Value| matches!(s(&r["state"]), "running" | "queued") || r["busy"] == true;
    let list = v["items"].as_array().is_some_and(|a| a.iter().any(running));
    state.poll = if running(v) || list {
        Some(Instant::now() + Duration::from_millis(if list { 2300 } else { 1200 }))
    } else {
        None
    };
}

fn show_content(ui: &Chat, state: &mut State) {
    let a = ui.global::<LabDesk>();
    // Draw at most one modest piece of a large UTF-8 artifact. Saving and
    // copying use the whole value, and never interpret it as a link or markup.
    let mut chars = state.content.chars().skip(state.part * 8000);
    let text = chars.by_ref().take(8000).collect::<String>();
    a.set_more_content(chars.next().is_some());
    a.set_part(state.part as i32);
    a.set_content(text.into());
    a.set_tab(match state.action.as_str() {
        "program" => 2,
        "receipt" => 4,
        "raw" => 5,
        _ => 3,
    });
    state.poll = None;
}
fn save(ui: &Chat, state: &State) -> bool {
    let name = format!(
        "experiment-{}-{}-{}.txt",
        state.id,
        num(&state.page["trial"]["step"]).max(1),
        match ui.global::<LabDesk>().get_tab() {
            2 if !state.page["trial"]["id"].is_number() => "preview",
            2 => "source",
            4 => "evidence",
            5 => "raw",
            _ => "result",
        }
    );
    let Some((path, mut file)) = Native::destination(ui, &name) else {
        return false;
    };
    file.write_all(state.content.as_bytes()).is_ok()
        && file.flush().is_ok()
        && Native::publish(path, file)
}

fn reset_list(ui: &Chat, w: &mut State) {
    w.id = 0;
    w.trial = 0;
    let a = ui.global::<LabDesk>();
    a.set_tab(0);
    a.set_loaded(false);
    a.set_rows(Default::default());
    a.set_confirm("".into());
    request(ui, w, "list", "");
}

pub fn install(ui: &Chat) -> Panel {
    let shared = Panel::default();
    let inner = shared.clone();
    let weak = ui.as_weak();
    ui.global::<LabDesk>().on_action(move |action, idx| {
        let Some(ui) = weak.upgrade() else { return };
        let a = ui.global::<LabDesk>();
        let mut state = inner.borrow_mut();
        let mut op = action.to_string();
        if op == "close" {
            return close_inner(&ui, &mut state);
        }
        if op == "from-source" && idx > 0 {
            close_inner(&ui, &mut state);
            state.scope = ui.get_project();
            state.id = i64::from(idx);
            state.trial = 0;
            a.set_tab(1);
            a.set_loaded(false);
            return request(&ui, &mut state, "detail", "");
        }
        if op == "open" {
            close_inner(&ui, &mut state);
            state.scope = ui.get_project();
            return reset_list(&ui, &mut state);
        }
        if op == "back" {
            a.set_notice("".into());
            if !a.get_confirm().is_empty() {
                a.set_confirm("".into());
                schedule(&mut state);
                return;
            }
            if a.get_tab() >= 2 {
                a.set_tab(1);
                a.set_content("".into());
                state.content.clear();
                // Keep the displayed copy stable while reading, then catch
                // up even if the proposal was started on another device.
                state.poll = Some(Instant::now());
                return;
            }
            if state.id == 0 {
                return close_inner(&ui, &mut state);
            }
            return reset_list(&ui, &mut state);
        }
        if op == "cite" && a.get_tab() == 1 && a.get_has_trial() {
            let text = summary(&state.page);
            let quote = text
                .lines()
                .map(|line| format!("> {line}\n"))
                .collect::<String>();
            close_inner(&ui, &mut state);
            ui.invoke_append_to_draft(format!("实验记录（仅供参考）\n{quote}\n").into(), true);
            return;
        }
        if a.get_tab() >= 2 && (op == "before" || op == "after") {
            if op == "before" && state.part > 0 {
                state.part -= 1
            } else if op == "after" && a.get_more_content() {
                state.part += 1
            }
            show_content(&ui, &mut state);
            return;
        }
        if op == "copy" {
            let value = if a.get_tab() == 1 {
                summary(&state.page)
            } else {
                state.content.clone()
            };
            ui.global::<Pick>().invoke_copy_code(value.into());
            a.set_notice("已发送到剪贴板。".into());
            return;
        }
        if op == "save" {
            a.set_notice(
                if !save(&ui, &state) {
                    "文件未保存。"
                } else if ui.get_touch_mode() {
                    // Android reports the result after the picker and stream close.
                    ""
                } else {
                    "已保存完整文件。"
                }
                .into(),
            );
            return;
        }
        if a.get_waiting() && state.action != "poll" {
            return;
        }
        if op == "confirm" {
            op = a.get_confirm().to_string();
            a.set_confirm("".into());
        } else if matches!(
            op.as_str(),
            "on" | "off" | "pool" | "host" | "delete" | "take" | "return" | "start" | "resume"
        ) {
            state.poll = None;
            a.set_notice("".into());
            a.set_confirm(op.into());
            return;
        }
        let mut direction = String::new();
        match op.as_str() {
            "select" => {
                let id = num(&state.page["items"][idx as usize]["id"]);
                if id <= 0 {
                    return;
                }
                state.id = id;
                state.trial = 0;
                op = "detail".into();
            }
            "next" | "prev" => {
                state.offset = if op == "next" {
                    state.offset + 20
                } else {
                    (state.offset - 20).max(0)
                };
                return reset_list(&ui, &mut state);
            }
            "earlier" | "later" | "best" => {
                direction = op;
                op = "detail".into()
            }
            "current" => {
                state.trial = 0;
                op = "detail".into()
            }
            "refresh" => op = if state.id == 0 { "list" } else { "detail" }.into(),
            "start" | "resume" | "take" | "return" | "pause" | "delete" => state.trial = 0,
            _ => {}
        }
        request(&ui, &mut state, &op, &direction);
    });
    shared
}

pub fn receive(ui: &Chat, v: &Value, state: &Panel) {
    if v["event"] == "lab_changed" {
        let a = ui.global::<LabDesk>();
        if a.get_opened() && v["project"] == ui.get_project() {
            let mut w = state.borrow_mut();
            if v["deleted"] == w.id && w.id != 0 {
                w.page = Value::Null;
                w.content.clear();
                a.set_content("".into());
                reset_list(ui, &mut w);
                a.set_notice("这项实验已在另一台设备删除。".into());
            } else if a.get_tab() == 2 && !a.get_has_trial() && v["id"] == w.id {
                a.set_notice("实验状态已变化。这里仍是原方案，返回可看最新记录。".into());
            } else if a.get_tab() < 2
                && a.get_confirm().is_empty()
                && (w.id == 0 || v["id"] == w.id)
            {
                w.poll = Some(Instant::now());
            }
        }
        return;
    }
    let a = ui.global::<LabDesk>();
    if !a.get_opened() || !a.get_waiting() || s(&v["ticket"]) != a.get_ticket().as_str() {
        return;
    }
    let mut w = state.borrow_mut();
    w.waiting = None;
    a.set_ticket("".into());
    if w.scope != ui.get_project() {
        return close_inner(ui, &mut w);
    }
    if let Some(note) = v["failure"].as_str() {
        if w.action == "select" {
            w.id = 0;
        }
        a.set_notice(note.into());
        return;
    }
    let page = &v["page"];
    if page["project"] != w.scope {
        return;
    }
    if page["unchanged"] == true {
        schedule(&mut w);
        return;
    }
    if page["items"].is_array() {
        w.id = 0;
        w.page = page.clone();
        render_list(ui, &mut w);
        if w.action == "delete" {
            a.set_notice("已删除实验、每轮记录和产物。".into());
        }
    } else if page["id"] == w.id {
        if matches!(
            w.action.as_str(),
            "artifact" | "program" | "receipt" | "raw"
        ) {
            w.part = 0;
            w.content = match w.action.as_str() {
                "receipt" => record::report(page),
                "raw" => s(&page["trial"]["raw"]).into(),
                "artifact" => s(&page["trial"]["content"]).into(),
                _ => s(&page["trial"]["source"]).into(),
            };
            if !w.content.is_empty() {
                w.page = page.clone();
                render_detail(ui, &w);
                show_content(ui, &mut w);
            } else {
                a.set_notice("未取到内容，请刷新后重试。".into());
            }
            return;
        }
        if matches!(w.action.as_str(), "earlier" | "later" | "best") {
            w.trial = num(&page["trial"]["id"]);
        }
        w.page = page.clone();
        render_detail(ui, &w);
    }
    schedule(&mut w);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quoted_reading_identifies_the_simulator_and_never_claims_a_board_measurement() {
        let mut v = json!({"state":"limit","best":88,"device":"书房", "plan":{"title":"串口样例",
             "question":"查看温度","bench":{"tool":"serial-demo","label":"温度计"}},
             "trial":{"state":"ok","note":"sample 19.5"}});
        let text = summary(&v);
        assert!(text.contains("虚拟串口") && text.contains("书房") && text.contains("19.5"));
        assert!(!text.contains("88") && !text.contains("USB"));
        v["plan"]["bench"]["tool"] = json!("serial");
        assert!(test_name(&v["plan"]).contains("温度计"));
        assert!(conditions(&v["plan"]).contains("复位"));
    }

    #[test]
    fn no_target_distinguishes_the_lowest_reading_from_a_better_result() {
        let mut v = json!({"state":"limit","completed":5,"best":0.933,"best_step":5,
            "plan":{"metric":"两均值的差","direction":"min","target":null,"rounds":5,"patience":5,"seconds":5}});
        let text = summary(&v);
        assert!(text.contains("第 5 轮最低") && !text.contains("最佳"));
        assert!(!text.contains("越小越好") && !text.contains("刷新"));
        v["plan"]["direction"] = json!("max");
        v["plan"]["patience"] = json!(2);
        assert!(summary(&v).contains("连续 2 轮没有刷新最高值就停"));
    }

    #[test]
    fn distinguishes_ending_from_success_and_preserves_precision() {
        let v = json!({"state":"limit","completed":8,"best_step":5,"best":0.000000018,
            "plan":{"metric":"误差","direction":"min","target":0.00000001,"rounds":8,"patience":3,"seconds":5}});
        let text = summary(&v);
        assert!(text.contains("已到轮数上限") && !text.contains("已达目标"));
        assert!(text.contains("0.000000018") && text.contains("≤ 0.00000001"));
    }
}
