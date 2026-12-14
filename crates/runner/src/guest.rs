//! A dedicated virtual computer, never the operator's real desktop. QMP
//! is connected by anonymous pipes. No VNC server, host network adapters,
//! filesystem sharing, clipboard, device passthrough or monitor commands.
use super::Guard;
use agent_protocol::windows::{Frame, Kind, MAX_FRAME, Operation};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, GenericImageView, codecs::jpeg::JpegEncoder};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

fn program() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("PERSONAL_AGENT_QEMU").map(PathBuf::from) {
        ensure!(
            p.is_absolute() && p.is_file(),
            "请核对 PERSONAL_AGENT_QEMU。"
        );
        return Ok(p);
    }
    #[cfg(target_os = "linux")]
    let path = PathBuf::from("/usr/bin/qemu-system-x86_64");
    #[cfg(windows)]
    let path = PathBuf::from(std::env::var_os("ProgramFiles").context("无法定位安装目录。")?)
        .join("qemu/qemu-system-x86_64.exe");
    ensure!(path.is_file(), "未安装 QEMU。");
    Ok(path)
}

/// Only copy a regular file chosen locally. Never pass a supplied device path
/// or a container with external backing references to the guest process.
pub fn import(to: &Path, source: &Path) -> Result<()> {
    ensure!(
        source.is_absolute()
            && source
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("img") || x.eq_ignore_ascii_case("raw")),
        "请选择本机 raw 格式的虚拟磁盘（.img 或 .raw）。"
    );
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        ensure!(
            matches!(source.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_))),
            "仅可选择本机文件。"
        );
    }
    let meta = source.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() >= 512 && meta.len() % 512 == 0,
        "请选择按扇区保存的原始磁盘镜像。"
    );
    let mut disk = File::open(source)?;
    let mut header = [0; 8];
    disk.read_exact(&mut header)?;
    ensure!(
        !header.starts_with(b"QFI\xfb") && !header.starts_with(b"KDMV") && header != *b"vhdxfile",
        "请先导出为 raw 格式。"
    );
    disk.rewind()?;
    let mut tmp = tempfile::NamedTempFile::new_in(to)?;
    ensure!(
        std::io::copy(&mut disk, &mut tmp)? == meta.len(),
        "复制磁盘失败。"
    );
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(to.join("guest.img"))?;
    Ok(())
}

pub struct Guest {
    child: Guard,
    send: ChildStdin,
    events: Receiver<Value>,
    root: PathBuf,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}

fn point(x: u16, y: u16, f: &Frame) -> Vec<Value> {
    let one = |axis: &str, i: u16, m: u16| json!({"type":"abs","data":{"axis":axis,"value":u32::from(i)*32767/u32::from(m-1)}});
    vec![one("x", x, f.width), one("y", y, f.height)]
}
fn button(name: &str, down: bool) -> Value {
    json!({"type":"btn","data":{"button":name,"down":down}})
}
fn key(name: &str, down: bool) -> Value {
    json!({"type":"key","data":{"key":{"type":"qcode","data":name},"down":down}})
}
fn stroke(name: &str, modifier: Option<&str>) -> Vec<Value> {
    let mut seq = vec![];
    if let Some(m) = modifier {
        seq.push(key(m, true))
    }
    seq.extend([key(name, true), key(name, false)]);
    if let Some(m) = modifier {
        seq.push(key(m, false))
    }
    seq
}
fn ascii(c: char) -> Result<Vec<Value>> {
    if c.is_ascii_alphanumeric() {
        return Ok(stroke(
            &c.to_ascii_lowercase().to_string(),
            c.is_ascii_uppercase().then_some("shift"),
        ));
    }
    let (name, shifted) = match c {
        ' ' => ("spc", false),
        '-' | '_' => ("minus", c == '_'),
        '=' | '+' => ("equal", c == '+'),
        '[' | '{' => ("bracket_left", c == '{'),
        ']' | '}' => ("bracket_right", c == '}'),
        '\\' | '|' => ("backslash", c == '|'),
        ';' | ':' => ("semicolon", c == ':'),
        '\'' | '"' => ("apostrophe", c == '"'),
        '\x60' | '~' => ("grave_accent", c == '~'),
        ',' | '<' => ("comma", c == '<'),
        '.' | '>' => ("dot", c == '>'),
        '/' | '?' => ("slash", c == '?'),
        x if ")!@#$%^&*(".contains(x) => {
            let n = ")!@#$%^&*(".find(x).context("未知按键。")?;
            return Ok(stroke(&n.to_string(), Some("shift")));
        }
        _ => bail!("虚拟机的键盘仅支持可打印的英文键位。"),
    };
    Ok(stroke(name, shifted.then_some("shift")))
}

impl Guest {
    fn boot(root: &Path, check: bool) -> Result<Self> {
        let mut cmd = Command::new(program()?);
        cmd.current_dir(root)
            .env_clear()
            .env("HOME", root)
            .args([
                "-no-user-config",
                "-nodefaults",
                "-display",
                "none",
                "-serial",
                "none",
                "-monitor",
                "none",
                "-nic",
                "none",
                "-qmp",
                "stdio",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if check {
            cmd.args(["-machine", "none", "-S"]);
        } else {
            ensure!(
                root.join("guest.img").symlink_metadata()?.is_file(),
                "专用虚拟磁盘不可用。"
            );
            cmd.args([
                "-machine",
                "pc",
                "-m",
                "1536",
                "-smp",
                "2",
                "-vga",
                "std",
                "-usb",
                "-device",
                "usb-tablet",
                "-drive",
                "file=guest.img,format=raw,if=ide,index=0,cache=writethrough",
            ]);
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            if File::open("/dev/kvm").is_ok() {
                cmd.args(["-accel", "kvm", "-accel", "tcg"]);
            }
            #[cfg(all(windows, target_arch = "x86_64"))]
            cmd.args(["-accel", "whpx", "-accel", "tcg"]);
        }
        #[cfg(target_os = "linux")]
        {
            cmd.env("PATH", "/usr/bin:/bin")
                .env("LANG", "C.UTF-8")
                .args([
                    "-sandbox",
                    "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny",
                ]);
            // XDG / Wayland / X11 / user shell variables are not inherited.
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
            let root = PathBuf::from(std::env::var_os("SystemRoot").context("缺少系统目录")?);
            cmd.env("SystemRoot", &root)
                .env("WINDIR", &root)
                .env("PATH", root.join("System32"));
        }
        let mut child = Guard(cmd.spawn()?);
        #[cfg(windows)]
        let job = super::windows::limit_job(&child.0, 6, 3072)?;
        let send = child.0.stdin.take().context("无法连接虚拟机。")?;
        let mut reader = BufReader::new(child.0.stdout.take().context("无法读取虚拟机。")?);
        let (tx, events) = mpsc::sync_channel(16);
        thread::spawn(move || {
            loop {
                let mut line = Vec::new();
                if reader
                    .by_ref()
                    .take(65536)
                    .read_until(b'\n', &mut line)
                    .is_err()
                    || line.last() != Some(&b'\n')
                {
                    break;
                }
                let Ok(event) = serde_json::from_slice::<Value>(&line) else {
                    break;
                };
                if event.get("event").is_none() && tx.send(event).is_err() {
                    break;
                }
            }
        });
        let mut guest = Self {
            child,
            send,
            events,
            root: root.into(),
            #[cfg(windows)]
            _job: job,
        };
        let banner = guest.events.recv_timeout(Duration::from_secs(8))?;
        ensure!(
            banner["QMP"]["version"]["qemu"]["major"]
                .as_u64()
                .is_some_and(|m| m >= 7),
            "需要较新版本的 QEMU。"
        );
        guest.command("qmp_capabilities", json!({}))?;
        Ok(guest)
    }

    pub fn start(root: &Path) -> Result<Self> {
        Self::boot(root, false)
    }
    pub fn probe() -> Result<()> {
        let empty = tempfile::tempdir()?;
        let _guest = Self::boot(empty.path(), true)?;
        Ok(())
    }
    fn command(&mut self, name: &'static str, args: Value) -> Result<()> {
        let data = json!({"execute":name,"arguments":args});
        writeln!(self.send, "{data}")?;
        self.send.flush()?;
        let result = self.events.recv_timeout(Duration::from_secs(6))?;
        ensure!(result.get("return").is_some(), "虚拟机没有接受该操作。");
        Ok(())
    }
    fn keys(&mut self, events: Vec<Value>) -> Result<()> {
        self.command("input-send-event", json!({"events":events}))
    }

    pub fn input(&mut self, frame: &Frame, operation: &Operation) -> Result<()> {
        use Operation::*;
        ensure!(frame.allows(Kind::Desktop, operation), "无效的虚拟机操作。");
        match operation {
            Power => self.command("system_powerdown", json!({})),
            Click {
                x,
                y,
                double,
                right,
            } => {
                let which = if *right { "right" } else { "left" };
                let mut sequence = point(*x, *y, frame);
                sequence.extend([button(which, true), button(which, false)]);
                self.keys(sequence)?;
                if *double {
                    thread::sleep(Duration::from_millis(55));
                    self.keys(vec![button(which, true), button(which, false)])?;
                }
                Ok(())
            }
            Move { x, y } => self.keys(point(*x, *y, frame)),
            Drag { x, y, to_x, to_y } => {
                let mut begin = point(*x, *y, frame);
                begin.push(button("left", true));
                self.keys(begin)?;
                for i in 1..=8 {
                    let axis = |a: &u16, b: &u16| {
                        ((u32::from(*a) * (8 - i) + u32::from(*b) * i) / 8) as u16
                    };
                    self.keys(point(axis(x, to_x), axis(y, to_y), frame))?;
                    thread::sleep(Duration::from_millis(14));
                }
                self.keys(vec![button("left", false)])
            }
            Scroll { x, y, dy } => {
                let which = if *dy < 0 { "wheel-up" } else { "wheel-down" };
                let mut sequence = point(*x, *y, frame);
                for _ in 0..dy.unsigned_abs().div_ceil(110) {
                    sequence.extend([button(which, true), button(which, false)]);
                }
                self.keys(sequence)
            }
            Type { text } => {
                // Generate all keys first: unsupported input cannot be entered partly.
                let events = text.chars().map(ascii).collect::<Result<Vec<_>>>()?;
                for group in events.chunks(4) {
                    self.keys(group.iter().flatten().cloned().collect())?;
                    thread::sleep(Duration::from_millis(28));
                }
                Ok(())
            }
            Key { key: k } => {
                let name = match k.as_str() {
                    "SelectAll" => return self.keys(stroke("a", Some("ctrl"))),
                    "Enter" => "ret",
                    "Tab" => "tab",
                    "Backspace" => "backspace",
                    "Escape" => "esc",
                    "PageDown" => "pgdn",
                    "PageUp" => "pgup",
                    "ArrowLeft" => "left",
                    "ArrowRight" => "right",
                    "ArrowUp" => "up",
                    "ArrowDown" => "down",
                    "Home" => "home",
                    "End" => "end",
                    "Delete" => "delete",
                    "Space" => "spc",
                    _ => bail!("未知按键。"),
                };
                self.keys(stroke(name, None))
            }
            _ => bail!("不支持此操作。"),
        }
    }

    pub fn screen(&mut self) -> Result<Frame> {
        let path = self.root.join("current.ppm");
        self.command("screendump", json!({"filename":"current.ppm"}))?;
        let captured = Self::encode(&path);
        let _ = fs::remove_file(path);
        captured
    }
    fn encode(path: &Path) -> Result<Frame> {
        ensure!(
            path.metadata()?.len() <= 55 * 1024 * 1024,
            "请在虚拟机内降低分辨率。"
        );
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(5120);
        limits.max_image_height = Some(3200);
        limits.max_alloc = Some(112 * 1024 * 1024);
        let mut reader = image::ImageReader::with_format(
            BufReader::new(File::open(path)?),
            image::ImageFormat::Pnm,
        );
        reader.limits(limits);
        let original = reader.decode()?;
        let image = if original.width() > 1280 || original.height() > 960 {
            original.thumbnail(1280, 960)
        } else {
            original
        };
        Self::jpeg(&image)
    }
    fn jpeg(image: &DynamicImage) -> Result<Frame> {
        let (width, height) = image.dimensions();
        for quality in [78, 54, 34] {
            let mut bytes = Vec::new();
            JpegEncoder::new_with_quality(&mut bytes, quality).encode_image(image)?;
            let image = STANDARD.encode(bytes);
            if image.len() <= MAX_FRAME {
                let f = Frame {
                    width: width as u16,
                    height: height as u16,
                    image,
                    site: String::new(),
                    private: false,
                    note: String::new(),
                };
                ensure!(f.valid(Kind::Desktop), "虚拟机画面不可用。");
                return Ok(f);
            }
        }
        bail!("未能生成虚拟机画面。")
    }
}
impl Drop for Guest {
    fn drop(&mut self) {
        let _ = writeln!(self.send, "{{\"execute\":\"quit\"}}");
        let _ = self.send.flush();
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if !matches!(self.child.0.try_wait(), Ok(None)) {
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
        let _ = fs::remove_file(self.root.join("current.ppm"));
    }
}
