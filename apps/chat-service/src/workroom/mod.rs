//! Ephemeral, opt-in windows. A view is not a controller. An approval belongs
//! to one foreground connection and one turn in this room, never the queue.
mod agent;
#[cfg(test)]
mod tests;
mod worker;

use crate::{Session, projects, send};
pub(crate) use agent::{RULES, spec};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use uuid::Uuid;

const EXPIRED: &str = "画面或控制权已变化，请看清当前画面再试。";
const UNCONFIRMED: &str = "窗口未返回画面，已关闭。操作结果未确认，不会自动重试。";
const UNAVAILABLE: &str = "未能打开独立窗口。请在 Linux 主服务运行 pa window-check 检查组件。";

fn token() -> String {
    Uuid::new_v4().simple().to_string()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Paused,
    Person(usize),
    Assistant(usize, Option<i64>),
}

impl Control {
    fn holder(self) -> Option<usize> {
        match self {
            Self::Person(id) | Self::Assistant(id, _) => Some(id),
            Self::Paused => None,
        }
    }
    fn label(self, client: usize) -> &'static str {
        match self {
            Self::Paused => "paused",
            Self::Person(i) if i == client => "me",
            Self::Person(_) => "other",
            Self::Assistant(_, None) => "ready",
            Self::Assistant(_, Some(_)) => "assistant",
        }
    }
}

enum Pending {
    Start,
    Watch,
    Input(usize),
    AfterRefresh(String, Value, Box<Pending>),
    Extract(usize, String),
    Model(Value, i64),
}

struct Window {
    pipe: worker::Pipe,
    state: State,
    pending: Option<Pending>,
    used: Instant,
    refreshed: Instant,
    // Only drawn frames are cached. Clipboard, keystrokes and sessions never
    // go into activity logs, search indexes, backups or the conversation.
    frame: Value,
}

struct State {
    id: String,
    stamp: String,
    kind: String,
    project: i64,
    control: Control,
    seen: bool,
}
impl State {
    fn changed(&mut self) {
        self.stamp = token();
        self.seen = false;
    }
    fn switch(&mut self, control: Control) {
        self.control = control;
        self.changed();
    }
    fn matches(&self, cmd: &Value) -> bool {
        cmd["session"] == self.id && cmd["frame"] == self.stamp
    }
    fn can_drive(&self, client: usize) -> bool {
        self.control == Control::Person(client)
    }
    fn can_assist(&self, seq: i64) -> bool {
        matches!(self.control, Control::Assistant(_,Some(s)) if s==seq)
    }
}

// Reject common sign-in and signed-download links before sharing the URL
// with a renderer. This cannot detect arbitrary application-specific secrets.
fn public_link(value: &str) -> bool {
    let Ok(mut url) = reqwest::Url::parse(value) else {
        return false;
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
        || url.scheme() != "https"
        || url.port().is_some()
    {
        return false;
    }
    let sensitive = |u: &reqwest::Url| {
        u.query_pairs().any(|(key, _)| {
            matches!(
                key.to_ascii_lowercase().as_str(),
                "access_token"
                    | "id_token"
                    | "refresh_token"
                    | "token"
                    | "api_key"
                    | "apikey"
                    | "password"
                    | "passwd"
                    | "sessionid"
                    | "session_id"
                    | "authorization"
                    | "x-amz-signature"
                    | "x-goog-signature"
                    | "client_secret"
                    | "oauth_token"
            )
        })
    };
    if sensitive(&url) {
        return false;
    }
    let fragment = url
        .fragment()
        .unwrap_or_default()
        .trim_start_matches('?')
        .to_owned();
    url.set_query(Some(&fragment));
    !sensitive(&url)
}

fn first(v: &Value) -> Result<Value> {
    let kind = v["kind"].as_str().context("kind")?;
    let mut req = json!({"action":"start","kind":kind,"wide":v["wide"]!=false});
    match kind {
        "html" => {
            let text = v["body"].as_str().context("html")?;
            ensure!(
                !text.trim().is_empty() && text.len() <= 1_048_576,
                "请粘贴 1 MiB 以内的单页 HTML。"
            );
            req["body"] = json!(text);
        }
        "web" => {
            let url = v["url"].as_str().context("url")?.trim();
            ensure!(
                url.starts_with("https://")
                    && url.len() <= 4096
                    && public_link(url)
                    && !url.contains(['\\', '@'])
                    && !url.chars().any(char::is_control),
                "请发公开 HTTPS 页面。需要登录时，请在自己的设备完成，只带回不含凭据的结果。"
            );
            req["url"] = json!(url);
        }
        "pad" | "calc" => {}
        _ => bail!("请选择要打开的窗口。"),
    }
    Ok(req)
}

fn input(v: &Value, kind: &str, frame: &Value) -> Result<Value> {
    let op = v["action"].as_str().context("action")?;
    match op {
        "tap" | "scroll" => {
            let valid = |key: &str, size: &str| {
                v[key]
                    .as_u64()
                    .is_some_and(|x| x < frame[size].as_u64().unwrap_or(0))
            };
            ensure!(
                valid("x", "width") && valid("y", "height"),
                "点按位置不在当前画面里。"
            );
            let mut req = json!({"action":op,"x":v["x"],"y":v["y"]});
            if op == "scroll" {
                ensure!(
                    v["dy"]
                        .as_i64()
                        .is_some_and(|dy| dy != 0 && (-700..=700).contains(&dy)),
                    "滚动距离无效。"
                );
                req["dy"] = v["dy"].clone();
            }
            Ok(req)
        }
        "text" if kind != "web" => {
            let text = v["value"].as_str().context("text")?;
            ensure!(
                !text.is_empty()
                    && text.chars().count() <= 512
                    && !text.chars().any(char::is_control),
                "每次请输入一行，最多 512 个字。"
            );
            if kind == "calc" {
                ensure!(
                    text.len() <= 64 && text.chars().all(|c| "0123456789.+-*/=()".contains(c)),
                    "计算器只接受数字、小数点、括号和四则运算符，最多 64 个字符。"
                );
            }
            Ok(json!({"action":"text","value":text}))
        }
        "key"
            if kind != "web"
                && matches!(
                    v["key"].as_str(),
                    Some("Enter" | "Backspace" | "Tab" | "Escape")
                ) =>
        {
            Ok(json!({"action":"key","key":v["key"]}))
        }
        "size" if matches!(kind, "html" | "web") && v["wide"].is_boolean() => {
            Ok(json!({"action":"size","wide":v["wide"]}))
        }
        _ => bail!("此窗口不支持该操作。"),
    }
}

fn valid_frame(frame: &Value) -> bool {
    let Some(data) = frame["image"]
        .as_str()
        .and_then(|s| STANDARD.decode(s).ok())
    else {
        return false;
    };
    let Ok(image) = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format()
    else {
        return false;
    };
    matches!(
        image.format(),
        Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
    ) && image.into_dimensions().is_ok_and(|(w, h)| {
        (1..=1100).contains(&w)
            && (1..=700).contains(&h)
            && frame["width"] == w
            && frame["height"] == h
    })
}

impl Window {
    fn start(v: &Value, project: i64) -> Result<Self> {
        let req = first(v)?;
        let mut pipe = worker::Pipe::new().map_err(|_| anyhow::anyhow!(UNAVAILABLE))?;
        pipe.write(req)?;
        Ok(Self {
            pipe,
            state: State {
                id: token(),
                stamp: token(),
                kind: v["kind"].as_str().unwrap_or_default().into(),
                project,
                control: Control::Paused,
                seen: false,
            },
            pending: Some(Pending::Start),
            used: Instant::now(),
            refreshed: Instant::now(),
            frame: Value::Null,
        })
    }
    fn run(&mut self, cmd: Value, pending: Pending) -> Result<()> {
        // A passive refresh must not eat a tap. Hold at most one intent
        // until the receipt, conditional on the exact frame and controller.
        if matches!(self.pending, Some(Pending::Watch)) {
            self.pending = Some(Pending::AfterRefresh(
                self.state.stamp.clone(),
                cmd,
                Box::new(pending),
            ));
            self.used = Instant::now();
            return Ok(());
        }
        ensure!(self.pending.is_none(), "正在更新画面，请稍后再试。");
        self.pipe
            .write(cmd)
            .map_err(|_| anyhow::anyhow!(UNCONFIRMED))?;
        if !matches!(pending, Pending::Watch) {
            self.state.changed();
        }
        self.pending = Some(pending);
        self.used = Instant::now();
        Ok(())
    }
    fn snapshot(&self, v: &Value, client: usize) -> Value {
        let mut result = json!({"session":self.state.id,"frame":self.state.stamp,"kind":self.state.kind,
            "mode":self.state.control.label(client),"busy":self.pending.is_some() && !matches!(self.pending,Some(Pending::Watch)),
            "width":self.frame["width"],"height":self.frame["height"],
            "url":self.frame["url"],"note":self.frame["note"],"issues":self.frame["issues"]});
        if !self.state.matches(v) {
            result["image"] = self.frame["image"].clone();
        }
        result
    }
    fn apply(&mut self, v: &Value, client: usize, turn: Option<i64>) -> Result<()> {
        let op = v["action"].as_str().context("action")?;
        if op == "watch" {
            self.used = Instant::now();
            if self.refreshed.elapsed() > Duration::from_millis(660) && self.pending.is_none() {
                self.run(json!({"action":"watch"}), Pending::Watch)?;
            }
            return Ok(());
        }
        ensure!(self.state.id == v["session"], "{EXPIRED}");
        // Closing a viewer may only relinquish that viewer's own turn.
        // Explicit pause is the emergency stop on any paired device.
        if op == "release" {
            if self.state.can_drive(client) {
                self.state.switch(Control::Paused);
            }
            return Ok(());
        }
        if op == "pause" {
            self.state.switch(Control::Paused);
            return Ok(());
        }
        ensure!(!self.frame.is_null(), "窗口正在打开。");
        ensure!(self.state.matches(v), "{EXPIRED}");
        if op == "take" {
            ensure!(
                !matches!(self.state.control, Control::Person(other) if other!=client),
                "另一台设备正在操作，请先暂停。"
            );
            self.state.switch(Control::Person(client));
        } else {
            ensure!(self.state.can_drive(client), "请先接管窗口。");
            if op == "give" {
                ensure!(
                    self.pending.is_none() || matches!(self.pending, Some(Pending::Watch)),
                    "请等本次操作完成。"
                );
                self.state.switch(Control::Assistant(client, turn));
            } else if op == "extract" && self.state.kind == "pad" {
                let key = v["request"]
                    .as_str()
                    .filter(|s| s.len() <= 64)
                    .context("request")?;
                self.run(
                    json!({"action":"extract"}),
                    Pending::Extract(client, key.into()),
                )?;
            } else {
                let req = input(v, &self.state.kind, &self.frame)?;
                self.run(req, Pending::Input(client))?;
            }
        }
        self.used = Instant::now();
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Rooms(HashMap<i64, Window>);
impl Rooms {
    pub fn busy(&self) -> bool {
        self.0.values().any(|w| w.pending.is_some())
    }
}

fn visible(presence: &crate::attention::Presence) -> bool {
    // The separate "background" preference permits notification delivery.
    !presence.mobile || presence.foreground.is_some()
}

impl Session {
    fn valid_stage(&self, room: i64, project: i64) -> bool {
        room>0 && projects::active(&self.db.db,project).unwrap_or(false) &&
        self.db.db.query_row("SELECT EXISTS(SELECT 1 FROM rooms WHERE id=?1 AND project=?2 AND folder='inbox')",
                [room,project],|r|r.get::<_,bool>(0)).unwrap_or(false)
    }
    fn viewing(&self, id: usize, room: i64, project: i64) -> bool {
        self.views.get(&id).is_some_and(|v| {
            v.out.is_some()
                && !v.device.is_empty()
                && (self.listener.is_none() || v.paired)
                && v.active == room
                && v.project == project
                && visible(&v.presence)
        })
    }

    fn end_room_window(&mut self, room: i64, why: &str) -> Result<()> {
        if let Some(mut window) = self.workroom.0.remove(&room) {
            let event =
                json!({"event":"workroom","room":room,"ended":window.state.id,"failure":why})
                    .to_string();
            let op = match window.pending.take() {
                Some(Pending::AfterRefresh(_, _, inner)) => Some(*inner),
                pending => pending,
            };
            if let Some(Pending::Model(id, _)) = op {
                self.window_reply(id, None)?;
            }
            for peer in self
                .views
                .values_mut()
                .filter(|p| p.active == room && (p.paired || self.listener.is_none()))
            {
                peer.deliver(event.clone());
            }
        }
        Ok(())
    }

    pub(super) fn workroom_command(&mut self, v: &Value) -> Result<()> {
        let client = self.current;
        let room = self.db.active;
        let project = self.db.project;
        let mut reply = json!({"event":"workroom","room":room,"request":v["request"].as_str().filter(|s|s.len()<=64),
                "installed":worker::installed()});
        if !self.viewing(client, room, project)
            || !self.valid_stage(room, project)
            || v["room"] != room
        {
            reply["failure"] = json!("请先打开一个可用的对话。");
            self.emit(client, reply);
            return Ok(());
        }
        let turn = self
            .jobs
            .values()
            .find(|g| g.room == room && g.stop.is_none())
            .map(|g| g.seq);
        let action = v["action"].as_str().unwrap_or_default();
        if action == "end"
            && self
                .workroom
                .0
                .get(&room)
                .is_some_and(|w| v["session"] == w.state.id)
        {
            return self.end_room_window(room, "");
        }
        let result = match self.workroom.0.entry(room) {
            std::collections::hash_map::Entry::Vacant(slot) if action == "start" => {
                Window::start(v, project).map(|w| {
                    slot.insert(w);
                })
            }
            std::collections::hash_map::Entry::Vacant(_) if action == "watch" => Ok(()),
            std::collections::hash_map::Entry::Occupied(mut slot)
                if slot.get().state.project == project =>
            {
                slot.get_mut().apply(v, client, turn)
            }
            _ => Err(anyhow::anyhow!(EXPIRED)),
        };
        if let Err(problem) = result {
            reply["failure"] = json!(problem.to_string());
        }
        if let Some(w) = self
            .workroom
            .0
            .get(&room)
            .filter(|w| w.state.project == project)
        {
            reply["window"] = w.snapshot(v, client);
        }
        self.emit(client, reply);
        Ok(())
    }

    pub(super) fn poll_workrooms(&mut self) -> Result<()> {
        if self.workroom.0.is_empty() {
            return Ok(());
        }
        let mut close = Vec::new();
        let mut results = Vec::new();
        let mut rejected = Vec::new();
        let mut extracted = Vec::new();
        for room in self.workroom.0.keys().copied().collect::<Vec<_>>() {
            let w = &self.workroom.0[&room];
            let project = w.state.project;
            let ctrl = w.state.control;
            let active = self
                .jobs
                .values()
                .find(|g| g.room == room && g.stop.is_none())
                .map(|g| g.seq);
            let alive = ctrl
                .holder()
                .is_none_or(|id| self.viewing(id, room, project))
                && !matches!(ctrl,Control::Assistant(_,Some(seq)) if active!=Some(seq) && !self.reserved(room));
            if !self.valid_stage(room, project) || w.used.elapsed() > Duration::from_secs(300) {
                close.push((room, "窗口已过期或对话已移走。"));
                continue;
            }
            let w = self.workroom.0.get_mut(&room).expect("active window");
            if !alive {
                w.state.switch(Control::Paused);
            }
            if w.pending.is_none() {
                continue;
            }
            let frame = match w.pipe.read() {
                Ok(None) => continue,
                Ok(Some(f)) if valid_frame(&f) => f,
                Ok(Some(f))
                    if f["error"]
                        .as_str()
                        .is_some_and(|e| e.starts_with("无法打开网页")) =>
                {
                    close.push((
                        room,
                        "打不开该网址。请检查公开 HTTPS 地址、域名解析和跨站跳转。",
                    ));
                    continue;
                }
                _ => {
                    close.push((
                        room,
                        if matches!(w.pending, Some(Pending::Start)) {
                            UNAVAILABLE
                        } else {
                            UNCONFIRMED
                        },
                    ));
                    continue;
                }
            };
            let pending = w.pending.take().expect("pending input");
            if !matches!(pending, Pending::Watch | Pending::AfterRefresh(..))
                || w.frame["image"] != frame["image"]
                || w.frame["url"] != frame["url"]
            {
                w.state.changed();
            }
            w.refreshed = Instant::now();
            w.frame = frame;
            match pending {
                Pending::AfterRefresh(stamp, cmd, next) => {
                    if w.state.stamp != stamp {
                        match *next{
                            Pending::Model(call,_)=>rejected.push(call),
                            Pending::Input(client)|Pending::Extract(client,_)=>extracted.push((client,
                                json!({"event":"workroom","room":room,"session":w.state.id,"cancelled":true,"failure":EXPIRED}))),
                            _=>{}
                        }
                    } else {
                        // If the process exits between the passive receipt and
                        // submission, still answer an outstanding model call.
                        let call = match &*next {
                            Pending::Model(id, _) => Some(id.clone()),
                            _ => None,
                        };
                        if w.run(cmd, *next).is_err() {
                            if let Some(id) = call {
                                rejected.push(id);
                            }
                            close.push((room, UNCONFIRMED));
                        }
                    }
                }
                Pending::Model(call, seq) => results.push((call, room, seq)),
                Pending::Extract(client, request) if w.state.can_drive(client) => {
                    let body = w.frame["body"].take();
                    extracted.push((
                        client,
                        json!({"event":"workroom","room":room,"session":w.state.id,
                        "extracted":body,"request":request}),
                    ));
                }
                _ => {}
            }
        }
        for (room, why) in close {
            self.end_room_window(room, why)?;
        }
        for (id, v) in extracted {
            self.emit(id, v);
        }
        for id in rejected {
            self.window_reply(id, None)?;
        }
        for (id, room, seq) in results {
            self.window_reply(id, Some((room, seq)))?;
        }
        Ok(())
    }
}
