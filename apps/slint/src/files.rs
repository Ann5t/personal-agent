use crate::platform::{Native,Services};
use super::{Asset, Chat, write};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use slint::{ComponentHandle, SharedString, VecModel};
use std::sync::mpsc;
use std::{cell::RefCell, io::Write, rc::Rc};

pub type Upload = Rc<RefCell<Option<mpsc::Sender<u64>>>>;

pub(crate) fn begin(ui: &Chat, sending: &Upload, file: std::fs::File, name: String, shared: bool) {
    let (room, project) = (ui.get_active(), ui.get_project());
    ui.set_ready(false);
    ui.set_status("正在保存原件…".into());
    let (tx, rx) = mpsc::channel();
    *sending.borrow_mut() = Some(tx);
    std::thread::spawn(move || {
        if upload(file, name, room, project, shared, rx).is_err() {
            write(json!({"op":"abort"}));
        }
    });
}

fn upload(
    mut file: std::fs::File,
    name: String,
    room: i32,
    project: i32,
    shared: bool,
    acks: mpsc::Receiver<u64>,
) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let size = file.metadata()?.len();
    let mut hash = Sha256::new();
    let mut buf = vec![0; 192 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let digest = hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if !write(
        json!({"op":"upload","text":name,"id":room,"project":project,"shared":shared,"sha256":digest}),
    ) {
        return Ok(());
    }
    // One acknowledged block at a time. Dropping the sender on disconnect
    // stops this worker before it can feed data into another connection.
    while let Ok(offset) = acks.recv() {
        if offset > size {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        if offset == size {
            write(json!({"op":"commit","id":size}));
            break;
        }
        file.seek(SeekFrom::Start(offset))?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        if !write(json!({"op":"part","id":offset+n as u64,"text":STANDARD.encode(&buf[..n])})) {
            break;
        }
    }
    Ok(())
}

pub struct Download {
    file: tempfile::NamedTempFile,
    target: std::path::PathBuf,
    remaining: u64,
}
impl Download {
    pub fn chunk(&mut self, s: &str) -> Option<()> {
        let data = STANDARD.decode(s).ok()?;
        self.remaining = self.remaining.checked_sub(data.len() as u64)?;
        self.file.write_all(&data).ok()
    }
    pub fn complete(mut self)->bool {
        self.remaining==0 && self.file.flush().is_ok() && Native::publish(self.target,self.file)
    }
}
pub fn install(ui: &Chat, sending: Upload) -> Rc<RefCell<Option<Download>>> {
    let transfer = Rc::new(RefCell::new(None));
    let dest = transfer.clone();
    let weak = ui.as_weak();
    ui.on_file(move |op, id| {
        let Some(ui) = weak.upgrade() else { return };
        if op == "mineru" && ui.get_ready() && ui.get_connected() {
            write(json!({"op":"mineru","id":id,"project":ui.get_project()}));
            return;
        }
        if !ui.get_ready() || ui.get_busy() {
            return;
        }
        if matches!(op.as_str(),"pick"|"share"){
            Native::pick(&ui,&sending,op=="share");
            return;
        }
        if op == "download" {
            use slint::Model;
            let Some(item) = ui.get_assets().iter().find(|a| a.id == id) else {
                return;
            };
            let Some((path,file))=Native::destination(&ui,item.name.as_str()) else{return};
            *dest.borrow_mut() = Some(Download {
                target: path,
                file,
                remaining: item.size.parse().unwrap_or(u64::MAX),
            });
        }
        ui.set_status("正在处理…".into());
        ui.set_ready(false);
        if !write(json!({"op":op.as_str(),"id":id})){
            dest.borrow_mut().take();
            ui.set_ready(true);
            ui.set_status("连接已断开，请重试".into());
        }
    });
    transfer
}
pub fn library(ui: &Chat, v: &Value) {
    let mut spaces = vec![SharedString::from("独立对话")];
    for p in v["projects"].as_array().into_iter().flatten() {
        spaces.push(p["name"].as_str().unwrap_or_default().into());
    }
    let mut assets = vec![];
    let mut pending = vec![];
    let mut waiting = false;
    for f in v["files"].as_array().into_iter().flatten() {
        let name = f["name"].as_str().unwrap_or_default();
        let scope = if f["shared"] == true {
            ""
        } else if f["pending"] == true {
            waiting |= f["kind"] == "indexing";
            pending.push(name);
            "待发送"
        } else {
            "聊天"
        };
        let kind = match f["state"].as_str().or_else(|| f["kind"].as_str()) {
            Some("extract") => "后台读取中",
            Some("review") => "",
            Some("done") => "",
            Some("unreadable") => "读取失败 · 已保留原件",
            Some("unreviewed") => "可阅读 · 整理失败",
            Some("text") => "",
            Some("indexing") => "正在解析",
            Some("original") if f["pages"].as_i64().unwrap_or_default() > 0 => {
                "可逐页看图 · 无文字索引"
            }
            Some("original") => "仅保存原件",
            _ => "",
        };
        let notes = f["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| {
                Some(super::Note {
                    line: n["line"].as_i64()? as i32,
                    text: if n["attention"] == true {
                        format!("待核对 · {}", n["text"].as_str()?).into()
                    } else {
                        n["text"].as_str()?.into()
                    },
                })
            })
            .collect::<Vec<_>>();
        assets.push(Asset {
            source: f["source"].as_str().unwrap_or_default().into(),
            copies: f["copies"].as_i64().unwrap_or(1) as i32,
            shared: f["shared"] == true,
            retry: matches!(f["state"].as_str(), Some("unreadable" | "unreviewed")),
            notes: Rc::new(VecModel::from(notes)).into(),
            id: f["id"].as_i64().unwrap_or_default() as i32,
            parsing: f["parsing"] == true,
            pdf: f["shared"] == true
                && f["converted"] != true
                && name.to_ascii_lowercase().ends_with(".pdf"),
            name: name.into(),
            label: match f["conversion"].as_str() {
                Some(s) if !s.is_empty() && f["converted"] != true => s.into(),
                _ if scope.is_empty() => kind.into(),
                _ if kind.is_empty() => scope.into(),
                _ => format!("{scope} · {kind}").into(),
            },
            size: f["bytes"].to_string().into(),
            removable: f["kind"] != "indexing" && (f["pending"] == true || f["shared"] == true),
        });
    }
    ui.set_projects(Rc::new(VecModel::from(spaces)).into());
    ui.set_project(v["project"].as_i64().unwrap_or_default() as i32);
    let (shared, local): (Vec<_>, Vec<_>) = assets.iter().cloned().partition(|a| a.shared);
    ui.set_shared_files(Rc::new(VecModel::from(shared)).into());
    ui.set_local_files(Rc::new(VecModel::from(local)).into());
    ui.set_assets(Rc::new(VecModel::from(assets)).into());
    ui.set_waiting(waiting);
    ui.set_pending(pending.join("、").into());
}

pub fn preview(ui: &Chat, v: &Value) {
    if let (Some(w), Some(h), Some(data)) = (v["w"].as_u64(), v["h"].as_u64(), v["pixels"].as_str())
        && (1..=1800).contains(&w)
        && (1..=1800).contains(&h)
        && let Ok(pixels) = STANDARD.decode(data)
        && pixels.len() as u64 == w * h * 4
    {
        let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
            &pixels, w as u32, h as u32,
        );
        ui.set_focus_y(v["focus"].as_i64().unwrap_or_default() as i32);
        ui.set_photo(slint::Image::from_rgba8(buffer));
        ui.set_preview_text("".into());
    } else {
        ui.set_preview_text(v["text"].as_str().unwrap_or("无法预览").into());
    }
    let raw = ui.get_preview_text();
    let cues = raw
        .lines()
        .filter(|_| v["audio"] == true)
        .map(|line| {
            let parsed = (|| {
                let (_, rest) = line.split_once(" | [")?;
                let (stamp, body) = rest.split_once("] ")?;
                let (m, s) = stamp.split_once(':')?;
                let seconds = m
                    .parse::<i32>()
                    .ok()?
                    .checked_mul(60)?
                    .checked_add(s.parse().ok()?)?;
                Some(super::Cue {
                    seconds,
                    label: stamp.into(),
                    body: body.into(),
                })
            })();
            parsed.unwrap_or_else(|| super::Cue {
                seconds: -1,
                label: "".into(),
                body: line.into(),
            })
        })
        .collect::<Vec<_>>();
    ui.set_cues(Rc::new(VecModel::from(cues)).into());
    let formatted = if v["calculation"]!=true && raw.contains("<td>") {
        raw.replace("</td><td>", "  ·  ")
            .replace("</tr>", "\n")
            .replace("<table>", "")
            .replace("</table>", "")
            .replace("<tr>", "")
            .replace("<td>", "")
            .replace("</td>", "")
    } else {
        String::new()
    };
    ui.set_raw_view(false);
    ui.set_readable(formatted.into());
    ui.set_alternate(v["alternate"].as_str().unwrap_or_default().into());
    ui.set_alternate_title(v["alternate_title"].as_str().unwrap_or_default().into());
    ui.set_alternate_id(v["alternate_id"].as_i64().unwrap_or_default() as i32);
    ui.set_preview_id(v["asset"].as_i64().unwrap_or_default() as i32);
    ui.set_part(v["part"].as_i64().unwrap_or_default() as i32);
    ui.set_last_part(v["count"].as_i64().unwrap_or_default() as i32);
    ui.set_position(v["position"].as_str().unwrap_or_default().into());
    ui.set_warning(v["warning"].as_str().unwrap_or_default().into());
    ui.set_paged(v["pages"].as_i64().unwrap_or_default() > 0);
    ui.set_previewing(true);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publish_complete_download_only() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("output");
        let download = || Download {
            file: tempfile::NamedTempFile::new_in(dir.path()).unwrap(),
            target: target.clone(),
            remaining: 3,
        };
        let mut partial = download();
        partial.chunk("YQ==").unwrap();
        assert!(!partial.complete());
        assert!(!target.exists());
        let mut valid = download();
        valid.chunk("YWJj").unwrap();
        assert!(valid.complete());
        let mut conflict = download();
        conflict.chunk("MTIz").unwrap();
        assert!(!conflict.complete());
        assert_eq!(std::fs::read(target)?, b"abc");
        Ok(())
    }
}

// Queue only explicit OS drops on a visible project. Never retarget a file
// to whichever conversation happens to be open when the previous one finishes.
#[derive(Clone, Default)]
pub struct Drops(Rc<RefCell<std::collections::VecDeque<(i32, std::path::PathBuf)>>>);

impl Drops {
    pub fn clear(&self) { self.0.borrow_mut().clear(); }

    pub fn next(&self, ui: &Chat, sending: &Upload) {
        let Some((project, path)) = self.0.borrow_mut().pop_front() else { return };
        if !ui.invoke_accepts_drop() || ui.get_project() != project {
            self.clear();
            ui.set_status("项目已切换，剩余文件未上传".into());
            return;
        }
        let Ok(file) = std::fs::File::open(&path) else {
            self.clear();
            ui.set_status("文件无法打开，请检查后重试".into());
            return;
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        begin(ui, sending, file, name, true);
    }

    pub fn install(ui: &Chat, sending: Upload) -> Self {
        let queue = Self::default();
        let drops = queue.clone();
        Native::watch_drops(ui, move |ui, path| {
            if !ui.invoke_accepts_drop(){return}
            if !path.is_file() {
                ui.set_status("请拖入文件".into());
            }else if ui.get_ready() || sending.borrow().is_some() {
                drops.0.borrow_mut().push_back((ui.get_project(), path));
                if sending.borrow().is_none(){drops.next(ui,&sending);}
            }
        });
        queue
    }
}
