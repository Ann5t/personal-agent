use crate::platform::{Native,Publication,Services};
use super::{Asset, Chat, write};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use slint::{ComponentHandle, VecModel};
use std::sync::mpsc;
use std::{cell::RefCell, io::Write, rc::Rc};

pub type Upload = Rc<RefCell<Option<mpsc::Sender<u64>>>>;

// Track the identity, not the quoted text. A second device can replace
// a finding or change the current version while this page stays open.
pub enum Preview {
    Offer(String),
    Notice(i32),
    Note(i64,i64,usize),
    Comparison(i64,i64,i64),
}
impl Preview {
    pub fn watch(v:&Value, room:i32, project:i32)->Option<Self> {
        let asset=v["asset"].as_i64()?;
        if let Some(key)=v["offer_key"].as_str(){return Some(Self::Offer(key.to_owned()));}
        if let Some(stamp)=v["version_stamp"].as_i64(){
            return Some(Self::Comparison(project as i64,asset,stamp));
        }
        let idx=v["proof_index"].as_u64()? as usize;
        Some(if v["proof_project"]==project {
            Self::Note(project as i64,asset,idx)
        } else {
            Self::Notice(room)
        })
    }
    pub fn obsolete(&self,v:&Value)->bool{
        let file=|p:i64,a:i64|v["files"].as_array()?.iter().find(|f|v["project"]==p && f["id"]==a);
        match *self {
            Self::Offer(ref key)=>v["event"]=="library" && v["suggestion"]["token"]!=key.as_str(),
            Self::Notice(id)=>v["event"]=="index" && v["rooms"].as_array().is_some_and(|rows|
                !rows.iter().any(|r|r["id"]==id && r["retired"]!=true && r["folder"]!="trash")),
            Self::Note(p,a,idx)=>v["event"]=="library" && file(p,a).is_none_or(|f| f["notes"][idx]["attention"]!=true),
            Self::Comparison(p,a,stamp)=>v["event"]=="library" && file(p,a).is_none_or(|f| f["version"]["stamp"]!=stamp),
        }
    }
}

pub(crate) fn begin(ui: &Chat, sending: &Upload, file: std::fs::File, name: String, shared: bool) {
    let archive = ui.global::<crate::ArchiveDesk>();
    let package=name.to_ascii_lowercase().ends_with(".pah");
    if archive.get_opened() {
        if !package {
            archive.set_notice("请选择工具生成的 .pah 迁入包，其他文件未上传。".into());
            return
        }
        if file.metadata().map_or(true, |m|m.len()==0 || m.len()>2*1024*1024*1024){
            archive.set_notice("文件为空、无法读取或超过 2 GiB。请在电脑上检查。".into());
            return
        }
        archive.set_transfer("正在检查文件…".into());
    }else if package{
        ui.set_file_notice("请在侧栏「旧助手」中迁入此文件。".into());
        return
    }
    enqueue(ui, sending, file, name, shared)
}

// Transfer a confirmed crop from memory. No full screenshot or temp file.
pub(crate) fn attach_png(ui: &Chat, sending: &Upload, bytes: Vec<u8>) {
    enqueue(ui, sending, std::io::Cursor::new(bytes), "窗口选区.png".to_owned(), false)
}

#[cfg(not(pa_mobile))]
pub(crate) fn attach_excerpt(ui: &Chat, sending: &Upload, bytes: Vec<u8>) {
    enqueue(ui, sending, std::io::Cursor::new(bytes), "网页摘录.txt".to_owned(), false)
}

fn enqueue(
    ui: &Chat,
    sending: &Upload,
    file: impl std::io::Read + std::io::Seek + Send + 'static,
    name: String,
    shared: bool,
) {
    let (room, project) = (ui.get_active(), ui.get_project());
    ui.set_ready(false);
    ui.set_status("正在保存原件…".into());
    let (tx, rx) = mpsc::channel();
    *sending.borrow_mut() = Some(tx);
    // Hashing can outlive a disconnect or profile change. Never resolve
    // the current transport again once the user has chosen a file.
    let direct = crate::direct_mode();
    let link = crate::LINK.lock().unwrap().clone();
    std::thread::spawn(move || {
        let send = |v| if direct {
            link.as_ref().is_some_and(|tx| tx.send(v).is_ok())
        } else { write(v) };
        if upload(file, name, room, project, shared, rx, &send).is_err() {
            send(json!({"op":"abort"}));
        }
    });
}

fn upload(
    mut file: impl std::io::Read + std::io::Seek,
    name: String,
    room: i32,
    project: i32,
    shared: bool,
    acks: mpsc::Receiver<u64>,
    write: &impl Fn(Value) -> bool,
) -> std::io::Result<()> {
    use std::io::SeekFrom;
    let size = file.seek(SeekFrom::End(0))?;
    file.rewind()?;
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
        if name.to_ascii_lowercase().ends_with(".pah") {
            json!({"op":"archive_begin","sha256":digest})
        } else {
            json!({"op":"upload","text":name,"id":room,"project":project,"shared":shared,"sha256":digest})
        },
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
    pub print_request: i32,
}
impl Download {
    pub fn chunk(&mut self, s: &str) -> Option<()> {
        let data = STANDARD.decode(s).ok()?;
        self.remaining = self.remaining.checked_sub(data.len() as u64)?;
        self.file.write_all(&data).ok()
    }
    pub fn complete(mut self) -> Publication {
        if self.remaining != 0 || self.file.flush().is_err() {
            return Publication::Failed;
        }
        Native::publish_download(self.target, self.file, self.print_request)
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
        if op=="document_save" {
            let n=ui.global::<crate::Manuscript>();
            let p=n.get_page();
            if !n.get_opened() || p.id!=id || p.sha.is_empty() || n.get_room()!=ui.get_active(){return}
            let name=format!("文稿-{}-第{}版.html",p.id,p.version);
            n.set_save_request(0);
            n.set_notice("".into());
            let Some((path,file))=Native::destination(&ui,&name) else {
                if cfg!(target_os = "android") {
                    n.set_notice("无法接收打印版，请检查存储空间。".into());
                }
                return;
            };
            let print_request = crate::documents::begin_download(&ui);
            *dest.borrow_mut()=Some(Download{target:path,file,remaining:p.size.parse().unwrap_or(u64::MAX),print_request});
            ui.set_ready(false);
            if !write(json!({"op":"document_save","room":ui.get_active(),"doc":id,"version":p.version,"sha":p.sha.as_str()})){
                n.set_save_request(0);
                dest.borrow_mut().take();
                ui.set_ready(true);
                n.set_notice("连接已断开，请重试。".into());
            }
            return;
        }
        if matches!(op.as_str(),"pick"|"share"){
            Native::pick(&ui,&sending,op=="share");
            return;
        }
        if op=="archive_save" {
            let a=ui.global::<crate::ArchiveDesk>();
            if !a.get_opened() || a.get_current()!=id || a.get_filename().is_empty(){return}
            let Some((path,file))=Native::destination(&ui,a.get_filename().as_str()) else{return};
            *dest.borrow_mut()=Some(Download{target:path,file,remaining:a.get_filesize().parse().unwrap_or(u64::MAX),print_request:0});
            a.set_transfer("正在取回原件…".into());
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
                print_request: 0,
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
fn attachment_source(f:&Value)->Option<String>{
    let ordinal=f["ordinal"].as_i64()?;
    let bytes=f["bytes"].as_u64()?;
    let size=match bytes {
        n if n<1024 => format!("{n} B"),
        n if n<1024*1024 => format!("{:.1} KiB",n as f64 / 1024.),
        n => format!("{:.1} MiB",n as f64 / 1048576.),
    };
    let from=f["generated_by"].as_str().map(|s|format!(" · {s}")).unwrap_or_default();
    Some(format!("第 {ordinal} 轮 · {size}{from}"))
}
#[test]
fn same_named_results_show_their_turn_size_and_origin(){
    assert_eq!(attachment_source(&json!({"ordinal":12,"bytes":30,"generated_by":"书房"})).unwrap(),"第 12 轮 · 30 B · 书房");
    assert_eq!(attachment_source(&json!({"ordinal":5,"bytes":1536})).unwrap(),"第 5 轮 · 1.5 KiB");
    assert!(attachment_source(&json!({"bytes":10})).is_none());
}
pub fn library(ui: &Chat, v: &Value) {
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
            Some("stalled") => "可阅读 · 重复核对已暂停",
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
            .enumerate()
            .filter_map(|(idx,n)| {
                let conflict=n["conflicts"].as_array().is_some_and(|a| !a.is_empty());
                let change=n["replaces"].as_array().is_some_and(|a| !a.is_empty());
                let line=n["line"].as_i64()?;
                Some(super::Note {
                    location:if conflict || change {format!("note:{idx}")} else {line.to_string()}.into(),
                    text: if n["attention"] == true {
                        let label=if conflict {"对照冲突原文"}else if change {"查看更正"}else{"待核对"};
                        format!("{label} · {}", n["text"].as_str()?).into()
                    } else {
                        n["text"].as_str()?.into()
                    },
                })
            })
            .collect::<Vec<_>>();
        let version=&f["version"];
        let number=version["number"].as_i64().unwrap_or_default();
        let current=number>0 && version["current"]==number;
        let status=match f["conversion"].as_str() {
            Some(s) if !s.is_empty() && f["converted"] != true => s.to_owned(),
            _ if f["in_project"]==true => f["ordinal"].as_i64().map_or_else(||"项目中已有相同内容".to_owned(),|n|format!("第 {n} 轮 · 项目中已有相同内容")),
            _ if scope.is_empty() => kind.to_owned(),
            _ if kind.is_empty() => attachment_source(f).unwrap_or_else(||scope.to_owned()),
            _ => format!("{scope} · {kind}"),
        };
        let locked=number>0 && version["locked"]==number;
        let multiple=version["multiple"]!=false;
        let label=if !multiple || number==0 {status} else {
            let state=if current {format!("当前版本 {}",version["version"])}
                else if version["current"].is_null() {"同名资料".to_string()}
                else if version["previously_used"]==true {"曾采用".to_string()}
                else {"备选".to_string()};
            let suffix=if status.is_empty(){String::new()}else{format!(" · {status}")};
            format!("第 {number} 份 · {state}{suffix}")
        };
        assets.push(Asset {
            locked,
            dismissed:f["dismissed"].as_str().unwrap_or_default().into(),
            shareable:f["shared"]==false && f["pending"]==false && f["in_project"]!=true && matches!(f["kind"].as_str(),Some("original"|"text")),
            edition:if multiple {number as i32}else{0},
            current,
            previous:version["previously_used"]==true,
            stamp:version["stamp"].as_i64().unwrap_or_default() as i32,
            source: f["source"].as_str().unwrap_or_default().into(),
            copies: f["copies"].as_i64().unwrap_or(1) as i32,
            shared: f["shared"] == true,
            retry: matches!(f["state"].as_str(), Some("unreadable" | "unreviewed" | "stalled")),
            notes: Rc::new(VecModel::from(notes)).into(),
            id: f["id"].as_i64().unwrap_or_default() as i32,
            parsing: f["parsing"] == true,
            pdf: f["shared"] == true
                && f["converted"] != true
                && name.to_ascii_lowercase().ends_with(".pdf"),
            name: name.into(),
            label: if locked {let prefix=format!("第 {number} 份"); if multiple {format!("锁定{label}").into()}else if label.is_empty(){format!("锁定{prefix}").into()}else{format!("锁定{prefix} · {label}").into()}}else{label.into()},
            size: f["bytes"].to_string().into(),
            removable: f["kind"] != "indexing" && (f["pending"] == true || f["shared"] == true),
        });
    }
    ui.set_project(v["project"].as_i64().unwrap_or_default() as i32);
    let c=&v["suggestion"];
    ui.set_material_hint(super::MaterialHint{
        room:v["room"].as_i64().unwrap_or_default() as i32,
        missing:v["missing_pin"].as_i64().unwrap_or_default() as i32,
        id:c["id"].as_i64().unwrap_or_default() as i32,
        name:c["name"].as_str().unwrap_or_default().into(),
        reads:c["count"].as_i64().unwrap_or_default() as i32,
        token:c["token"].as_str().unwrap_or_default().into(),compare:c["other"].is_i64(),
    });
    let (shared, local): (Vec<_>, Vec<_>) = assets.iter().cloned().partition(|a| a.shared);
    ui.set_shared_files(Rc::new(VecModel::from(shared)).into());
    ui.set_local_files(Rc::new(VecModel::from(local)).into());
    ui.set_assets(Rc::new(VecModel::from(assets)).into());
    ui.set_waiting(waiting);
    ui.set_pending(pending.join("、").into());
}

pub fn preview(ui: &Chat, v: &Value) {
    ui.set_comparing(v["version_project"].is_i64() || v["offer_room"].is_i64());
    ui.set_jump_text("".into());
    ui.set_jump_error("".into());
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
    fn only_close_an_outdated_material_preview(){
        let notice=json!({"asset":3,"proof_project":1,"proof_index":2});
        let active=Preview::watch(&notice,9,0).unwrap();
        let project=Preview::watch(&notice,0,1).unwrap();
        let comparison=Preview::watch(&json!({"asset":3,"version_stamp":4}),0,1).unwrap();
        let mut index=json!({"event":"index","rooms":[{"id":9,"retired":false}]});
        let mut library=json!({"event":"library","project":1,"files":[{"id":3,"version":{"stamp":4},"notes":[{},{},{"attention":true}]}]});
        assert!(!active.obsolete(&index));
        assert!(!project.obsolete(&library));
        assert!(!comparison.obsolete(&library));
        index["rooms"][0]["retired"]=true.into();
        library["files"][0]["notes"][2]=json!({});
        assert!(active.obsolete(&index));
        assert!(project.obsolete(&library));
        assert!(!comparison.obsolete(&library));
        library["files"][0]["version"]["stamp"]=5.into();
        assert!(comparison.obsolete(&library));
    }
    #[test]
    fn publish_complete_download_only() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("output");
        let download = || Download {
            file: tempfile::NamedTempFile::new_in(dir.path()).unwrap(),
            target: target.clone(),
            remaining: 3,
            print_request: 0,
        };
        let mut partial = download();
        partial.chunk("YQ==").unwrap();
        assert_eq!(partial.complete(), Publication::Failed);
        assert!(!target.exists());
        let mut valid = download();
        valid.chunk("YWJj").unwrap();
        assert_eq!(valid.complete(), Publication::Saved);
        let mut conflict = download();
        conflict.chunk("MTIz").unwrap();
        assert_eq!(conflict.complete(), Publication::Failed);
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
