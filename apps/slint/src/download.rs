//! One temporary destination per user action. Only a fresh, positive receipt
//! for the verified edition may pass that destination to the OS.
use crate::{
    ArchiveDesk, Chat, Manuscript, documents,
    platform::{Native, Publication, Services},
    profiles, write,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    io::{Read, Write},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use tempfile::NamedTempFile;

pub type Active = Rc<RefCell<Option<Download>>>;

#[cfg(all(test, not(pa_mobile)))]
#[path = "download_tests.rs"]
pub(crate) mod tests;

struct Verification {
    result: mpsc::Receiver<bool>,
    stop: Arc<AtomicBool>,
    digest: String,
}
impl Drop for Verification {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

enum Stage {
    Paused,
    Receiving,
    Checking(Verification),
    Awaiting(String),
}

pub struct Download {
    send: Box<dyn Fn(Value) -> bool>,
    profile: String,
    request: Value,
    target: PathBuf,
    file: NamedTempFile,
    print: i32,
    size: u64,
    offset: u64,
    stage: Stage,
}

impl Download {
    fn new(
        mut request: Value,
        (target, file): (PathBuf, NamedTempFile),
        size: u64,
        print: i32,
    ) -> Self {
        request["offset"] = json!(0);
        Self {
            send: Box::new(write),
            profile: profiles::current(),
            request,
            target,
            file,
            print,
            size,
            offset: 0,
            stage: Stage::Paused,
        }
    }
    fn attempt(&mut self) -> Value {
        let key = uuid::Uuid::new_v4().simple().to_string();
        self.request["key"] = json!(key);
        self.request["download_id"] = json!(key);
        self.request["offset"] = json!(self.offset);
        self.stage = Stage::Receiving;
        self.request.clone()
    }
    fn matches(&self, v: &Value) -> bool {
        !matches!(self.stage, Stage::Paused)
            && v["download_id"].is_string()
            && v["download_id"] == self.request["download_id"]
    }
    fn receive(&mut self, v: &Value) -> Result<()> {
        ensure!(self.matches(v) && matches!(self.stage, Stage::Receiving));
        ensure!(v["size"] == self.size && v["stamp"].as_str().is_some_and(|s| s.len() == 64));
        if self.request["stamp"].is_null() {
            self.request["stamp"] = v["stamp"].clone();
        }
        ensure!(v["stamp"] == self.request["stamp"]);
        if v["event"] == "part" {
            ensure!(
                v["offset"] == self.offset && v["cursor"].as_array().is_some_and(|a| a.len() == 2)
            );
            let data = v["data"].as_str().context("data")?;
            ensure!(data.len() <= 64 * 1024);
            let bytes = STANDARD.decode(data)?;
            ensure!(!bytes.is_empty() && bytes.len() as u64 <= self.size - self.offset);
            self.file.write_all(&bytes)?;
            self.offset += bytes.len() as u64;
            self.request["cursor"] = v["cursor"].clone();
            return Ok(());
        }
        ensure!(v["event"] == "download_check" && v["failed"] == false && self.offset == self.size);
        let digest = v["sha256"].as_str().context("digest")?.to_string();
        ensure!(
            digest.len() == 64 && (self.request["sha"].is_null() || self.request["sha"] == digest)
        );
        self.file.flush()?;
        let mut file = self.file.reopen()?;
        let (tx, result) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let check = Verification {
            result,
            stop: stop.clone(),
            digest: digest.clone(),
        };
        // Read back the temporary file, not just the bytes decoded off the wire.
        // Reopen keeps the writer's cursor intact through another disconnect.
        std::thread::Builder::new().spawn(move || {
            let mut hash = Sha256::new();
            let mut buf = vec![0; 64 * 1024];
            while !stop.load(Ordering::Relaxed) {
                match file.read(&mut buf) {
                    Ok(0) => {
                        let actual = hash
                            .finalize()
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<String>();
                        drop(file);
                        let _ = tx.send(actual == digest);
                        break;
                    }
                    Ok(n) => hash.update(&buf[..n]),
                    Err(_) => break,
                }
            }
        })?;
        self.stage = Stage::Checking(check);
        Ok(())
    }
    fn verified(&mut self) -> Result<Option<Value>> {
        let Stage::Checking(check) = &self.stage else {
            return Ok(None);
        };
        match check.result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return Ok(None),
            state => ensure!(state == Ok(true), "checksum"),
        }
        let receipt = json!({"op":"download_verified","key":self.request["key"],
            "download_id":self.request["download_id"],"stamp":self.request["stamp"],"sha256":check.digest});
        self.stage = Stage::Awaiting(check.digest.clone());
        Ok(Some(receipt))
    }
    fn publish(self, v: &Value) -> Publication {
        if !self.matches(v)
            || self.profile != profiles::current()
            || v["event"] != "transferred"
            || v["failed"] != false
            || v["stamp"] != self.request["stamp"]
            || v["size"] != self.size
            || !matches!(&self.stage,Stage::Awaiting(hash) if v["sha256"]==*hash)
        {
            return Publication::Failed;
        }
        Native::publish_download(self.target, self.file, self.print)
    }
    fn status(&self) -> String {
        let percent = self
            .offset
            .saturating_mul(100)
            .checked_div(self.size)
            .unwrap_or(100);
        match self.stage {
            Stage::Paused => format!("等待重连 · 已接收 {percent}%"),
            Stage::Receiving => format!("正在接收 · {percent}%"),
            Stage::Checking(_) => "正在校验文件…".into(),
            Stage::Awaiting(_) => "正在等待主服务确认…".into(),
        }
    }
    fn show(&self, ui: &Chat, message: &str, finished: bool) {
        ui.set_download_message(message.into());
        ui.set_download_running(!finished);
        ui.set_ready(finished && ui.get_connected());
        if self.request["op"] == "archive_save" {
            let a = ui.global::<ArchiveDesk>();
            a.set_transfer(if finished { "" } else { message }.into());
            if a.get_opened() {
                a.set_notice(if finished { message } else { "" }.into());
            }
        }
        let n = ui.global::<Manuscript>();
        if self.print != 0 && self.print == n.get_save_request() {
            n.set_notice(message.into());
            if finished {
                n.set_save_request(0);
            }
        }
    }
    fn start(&mut self, ui: &Chat) {
        // An already queued disconnect can reach the UI just after a save
        // dialog returns and submits on the new link. Retire only that attempt.
        if self.request["download_id"].is_string() {
            self.stop();
        }
        let request = self.attempt();
        if !(self.send)(request) {
            self.stage = Stage::Paused;
        }
        self.show(ui, &self.status(), false);
    }
    fn stop(&self) {
        (self.send)(json!({"op":"cancel_download","download_id":self.request["download_id"]}));
    }
    fn cancel(self, ui: &Chat, message: &str) {
        if self.profile == profiles::current() && !matches!(self.stage, Stage::Paused) {
            self.stop();
        }
        self.show(ui, message, true);
    }
}

pub fn install(ui: &Chat) -> Active {
    let active = Active::default();
    let weak = ui.as_weak();
    let transfer = active.clone();
    ui.on_download_action(move || {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(d) = transfer.borrow_mut().take() {
            d.cancel(&ui, "已取消下载，未保存文件。");
        } else {
            ui.set_download_message("".into());
        }
    });
    active
}

pub fn begin(
    ui: &Chat,
    active: &Active,
    dest: (PathBuf, NamedTempFile),
    size: &str,
    print: i32,
    mut request: Value,
) {
    request["project"] = json!(ui.get_project());
    request["room"] = json!(ui.get_active());
    let Ok(size) = size.parse() else {
        documents::downloaded(ui, print, Publication::Failed);
        ui.set_download_message("无法确定文件大小，请刷新后重试。".into());
        return;
    };
    let mut d = Download::new(request, dest, size, print);
    d.start(ui);
    active.replace(Some(d));
}

pub fn printing(active: &Active) -> bool {
    active.borrow().as_ref().is_some_and(|d| d.print != 0)
}

pub fn event(ui: &Chat, active: &Active, v: &Value) -> bool {
    let mut slot = active.borrow_mut();
    let kind = v["event"].as_str();
    // Even after cancellation, never let a late download receipt finish an upload.
    let tagged = v["download_id"].is_string()
        || (kind == Some("notice")
            && matches!(
                v["op"].as_str(),
                Some("download" | "archive_save" | "document_save" | "download_verified")
            ));
    if matches!(kind, Some("revoked" | "client_profile_changed")) {
        slot.take();
        ui.set_download_running(false);
        ui.set_download_message("".into());
        return false;
    }
    let Some(d) = slot.as_mut() else {
        return tagged;
    };
    if d.profile != profiles::current() {
        slot.take();
        ui.set_download_running(false);
        ui.set_download_message("".into());
        return tagged;
    }
    match kind {
        Some("closed" | "mobile_offline") if kind == Some("closed") || v["reason"].is_string() => {
            slot.take()
                .unwrap()
                .cancel(ui, "无法继续下载，请检查连接和设备授权。");
        }
        Some("mobile_offline" | "offline") => {
            d.stage = Stage::Paused;
            d.show(ui, &d.status(), false);
        }
        Some("ready")
            if matches!(d.stage, Stage::Paused)
                && (!crate::direct_mode() || v["initial"] == true) =>
        {
            if d.request["room"] != ui.get_active() || d.request["project"] != ui.get_project() {
                slot.take().unwrap().cancel(ui, "会话已变化，下载已取消。");
            } else {
                d.start(ui);
            }
        }
        Some("notice") if tagged && v["request"] == d.request["key"] => {
            slot.take()
                .unwrap()
                .cancel(ui, "主服务未能继续下载，请重试。");
        }
        _ if !d.matches(v) => {}
        Some("part" | "download_check") => {
            if d.receive(v).is_err() {
                slot.take()
                    .unwrap()
                    .cancel(ui, "文件接收不完整或无法写入，请重试。");
            }
        }
        Some("upload_failed") => {
            slot.take()
                .unwrap()
                .cancel(ui, "原件不可用或已更改，请刷新后重试。");
        }
        Some("transferred") => {
            let d = slot.take().unwrap();
            let print = d.print;
            // Android's picker owns its own success/cancellation receipt.
            let message = if v["failed"] == false {
                ""
            } else {
                "主服务未确认原件，未保存文件。"
            };
            if print == 0 {
                d.show(ui, message, true);
            }
            let outcome = d.publish(v);
            documents::downloaded(ui, print, outcome);
            ui.set_ready(ui.get_connected());
            ui.set_download_running(false);
            ui.set_download_message(
                match outcome {
                    Publication::Saved => "文件已保存。",
                    #[cfg(any(target_os = "android", test))]
                    Publication::Pending => "",
                    Publication::Failed if !message.is_empty() => message,
                    Publication::Failed => "文件未保存，请检查文件名和存储空间。",
                }
                .into(),
            );
        }
        _ => {}
    }
    tagged
}

pub fn tick(ui: &Chat, active: &Active) {
    let mut slot = active.borrow_mut();
    let Some(d) = slot.as_mut() else { return };
    match d.verified() {
        Ok(Some(v)) => {
            if d.profile != profiles::current() || !(d.send)(v) {
                d.stage = Stage::Paused;
            }
        }
        Ok(None) => {}
        Err(_) => {
            slot.take()
                .unwrap()
                .cancel(ui, "文件校验失败，未保存。请重新下载。");
            return;
        }
    }
    let status = d.status();
    if ui.get_download_message() != status.as_str() || ui.get_ready() {
        d.show(ui, &status, false);
    }
}
