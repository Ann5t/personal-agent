//! Run the fixed browser controller. The existing general Python execution
//! endpoint stays in its separate OS container. Only serialized browser actions
//! go to this process, and the browser keeps its own renderer sandbox enabled.
use super::{Guard, Stdio};
use agent_protocol::preview::{Action, Frame, MAX_IMAGE, PAGE_BYTES};
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::Command,
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};
const CONTROLLER: &str = include_str!("browser.py");

#[cfg(windows)]
fn programs() -> Result<(PathBuf, PathBuf)> {
    let python = super::windows::runtime()?.join("python.exe");
    let browser = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|p| PathBuf::from(p).join("Microsoft/Edge/Application/msedge.exe"))
        .find(|p| p.is_file())
        .context("未安装 Microsoft Edge。")?;
    Ok((python, browser))
}
#[cfg(target_os = "linux")]
fn programs() -> Result<(PathBuf, PathBuf)> {
    let python = PathBuf::from("/usr/bin/python3");
    let edge = [
        "/usr/bin/chromium",
        "/usr/bin/google-chrome-stable",
        "/usr/bin/microsoft-edge-stable",
        "/usr/bin/chromium-browser",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.is_file())
    .context("未安装 Chromium。")?;
    ensure!(python.is_file(), "未安装 Python 3。");
    Ok((python, edge))
}

/// Only the controller sees this handle. Bounding its streams also bounds the
/// data a misbehaving renderer can feed into the application.
pub struct Browser {
    child: Guard,
    send: SyncSender<Vec<u8>>,
    frames: Receiver<Vec<u8>>,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
    _dir: tempfile::TempDir,
}
impl Browser {
    pub fn new() -> Result<Self> {
        let (python, edge) = programs()?;
        let dir = tempfile::Builder::new().prefix("pa-preview-").tempdir()?;
        let mut cmd = Command::new(python);
        cmd.args(["-I", "-S", "-B", "-u", "-X", "utf8", "-c", CONTROLLER])
            .arg(edge)
            .current_dir(dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_clear();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
            cmd.creation_flags(CREATE_NO_WINDOW);
            for name in [
                "SystemRoot",
                "windir",
                "ProgramFiles(x86)",
                "ProgramFiles",
                "ProgramData",
                "SystemDrive",
            ] {
                if let Some(val) = std::env::var_os(name) {
                    cmd.env(name, val);
                }
            }
            cmd.env(
                "PATH",
                PathBuf::from(std::env::var_os("SystemRoot").context("缺少系统目录。")?)
                    .join("System32"),
            );
            // Edge resolves the Windows known folders before accepting a
            // non-default profile. Keep that layout inside the temporary root.
            for (name, folder) in [("APPDATA", "Roaming"), ("LOCALAPPDATA", "Local")] {
                let path = dir.path().join("AppData").join(folder);
                std::fs::create_dir_all(&path)?;
                cmd.env(name, path);
            }
            for name in ["TEMP", "TMP", "USERPROFILE"] {
                cmd.env(name, dir.path());
            }
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0)
                .env("HOME", dir.path())
                .env("TMPDIR", dir.path())
                .env("PATH", "/usr/bin:/bin")
                .env("LANG", "C.UTF-8");
        }
        let mut child = Guard(cmd.spawn()?);
        // The fixed controller waits for the first action before launching the browser.
        #[cfg(windows)]
        let job = super::windows::limit_job(&child.0, 36, 1536)?;
        let mut stdin = child.0.stdin.take().context("缺少预览输入。")?;
        let output = child.0.stdout.take().context("缺少预览输出。")?;
        let (send, wire) = mpsc::sync_channel::<Vec<u8>>(1);
        let (tx, frames) = mpsc::sync_channel(1);
        thread::spawn(move || {
            while let Ok(msg) = wire.recv() {
                if stdin.write_all(&msg).is_err() || stdin.flush().is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut out = Vec::new();
                let mut limited = reader.by_ref().take((MAX_IMAGE + 512) as u64);
                if limited.read_until(b'\n', &mut out).is_err()
                    || out.last() != Some(&b'\n')
                    || tx.send(out).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            send,
            frames,
            _dir: dir,
            #[cfg(windows)]
            _job: job,
        })
    }
    pub fn run(&mut self, action: &Action) -> Result<Frame> {
        let start = if let Action::Start { html } = action {
            ensure!(
                !html.is_empty() && html.len() <= PAGE_BYTES,
                "网页大小不适合预览。"
            );
            true
        } else {
            false
        };
        let mut bytes = serde_json::to_vec(action)?;
        bytes.push(b'\n');
        self.send
            .try_send(bytes)
            .map_err(|_| anyhow::anyhow!("预览控制器没有响应。"))?;
        let output = self
            .frames
            .recv_timeout(Duration::from_secs(if start { 14 } else { 5 }))?;
        let frame: Frame = serde_json::from_slice(&output)?;
        ensure!(frame.valid(), "未能获取页面画面。");
        Ok(frame)
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.send.try_send(b"{\"action\":\"end\"}\n".to_vec());
        let until = Instant::now() + Duration::from_millis(2000);
        while Instant::now() < until {
            if !matches!(self.child.0.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(30))
        }
        #[cfg(target_os = "linux")]
        {
            // SAFETY: the child leads a fresh process group and is unreaped.
            // A timeout must also close its browser descendants.
            let pid = self.child.0.id() as i32;
            if pid > 1 {
                unsafe {
                    libc::killpg(pid, libc::SIGKILL);
                }
            }
        }
    }
}
pub fn probe() -> Result<()> {
    Browser::new()?.run(&Action::Start {
        html: "<!doctype html><title>Preview</title>".into(),
    })?;
    Ok(())
}
