//! Local execution of one granted check in a disposable environment.
//! No user-provided executable, command-line arguments, environment or working path.
#[cfg(not(target_os = "android"))]
pub mod bundle;
#[cfg(not(target_os = "android"))]
mod extract;
#[cfg(not(target_os = "android"))]
pub mod guest;
#[cfg(not(target_os = "android"))]
pub mod javascript;
#[cfg(not(target_os = "android"))]
pub mod laboratory;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "android"))]
pub mod media;
#[cfg(not(target_os = "android"))]
mod members;
#[cfg(not(target_os = "android"))]
pub mod native;
#[cfg(not(target_os = "android"))]
pub mod paper;
pub mod preview;
#[cfg(not(target_os = "android"))]
pub mod remote;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::helper;

use anyhow::{Context, Result, ensure};
use std::{
    io::{Read, Write},
    process::{Child, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};

pub const MAX_SCRIPT: usize = agent_protocol::runs::SCRIPT_LIMIT;
pub const MAX_OUTPUT: usize = agent_protocol::runs::OUTPUT_LIMIT;
const MAX_ENVELOPE: usize = 64 * 1024;
const LIMIT: Duration = Duration::from_secs(20);
const HEADER: &str = "# coding: utf-8\n";
const JS_HEADER: &str = "// personal-agent: javascript\n";

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Complete,
    Failed,
    TimedOut,
    Stopped,
    TooMuchOutput,
}

#[derive(Debug)]
pub struct Report {
    pub outcome: Outcome,
    pub output: String,
}

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn drain(mut input: impl Read + Send + 'static, queue: mpsc::SyncSender<Vec<u8>>) {
    std::thread::spawn(move || {
        let mut buf = [0; 4096];
        while let Ok(n) = input.read(&mut buf) {
            if n == 0 || queue.send(buf[..n].to_owned()).is_err() {
                return;
            }
        }
    });
}

/// The caller must check a live, single-use grant before entering. Returning
/// false from update asks for cancellation and waits for the process to exit.
pub fn run(script: &str, update: impl FnMut(&str) -> bool) -> Result<Report> {
    ensure!(
        !script.trim().is_empty() && script.len() <= MAX_SCRIPT,
        "代码为空或超过 32 KB。"
    );
    execute(script, None, None, MAX_OUTPUT, update)
}
fn execute(
    script: &str,
    directory: Option<&std::path::Path>,
    node: Option<&std::path::Path>,
    output_limit: usize,
    mut update: impl FnMut(&str) -> bool,
) -> Result<Report> {
    let header = if node.is_some() { JS_HEADER } else { HEADER };
    let input = format!("{header}{script}\n");
    ensure!(input.len() <= MAX_ENVELOPE, "内部运行请求过长。");
    #[cfg(windows)]
    let work = tempfile::tempdir().context("无法创建隔离工作目录。")?;
    #[cfg(windows)]
    let mut cmd = windows::command(directory.unwrap_or(work.path()), node)?;
    #[cfg(target_os = "linux")]
    let mut cmd = linux::command(directory, node)?;
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = directory;
    #[cfg(not(any(windows, target_os = "linux")))]
    let mut cmd = std::process::Command::new("");
    let mut child = Guard(
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("无法启动隔离环境。")?,
    );
    #[cfg(windows)]
    let _limits = windows::limit(&child.0).context("无法限制隔离进程的资源。")?;
    let mut stdin = child.0.stdin.take().context("缺少输入通道。")?;
    std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let (tx, rx) = mpsc::sync_channel(4);
    drain(child.0.stdout.take().context("缺少输出通道。")?, tx.clone());
    drain(child.0.stderr.take().context("缺少诊断通道。")?, tx);
    let started = Instant::now();
    let mut check = started;
    let mut output = Vec::new();
    let outcome = loop {
        if started.elapsed() >= LIMIT {
            break Outcome::TimedOut;
        }
        if check.elapsed() >= Duration::from_millis(220) {
            if !update(&String::from_utf8_lossy(
                &output[..output.len().min(MAX_OUTPUT)],
            )) {
                break Outcome::Stopped;
            }
            check = Instant::now();
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(bytes) => {
                let free = output_limit - output.len();
                output.extend_from_slice(&bytes[..bytes.len().min(free)]);
                if bytes.len() > free {
                    break Outcome::TooMuchOutput;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(status) = child.0.try_wait()? {
                    break if status.success() {
                        Outcome::Complete
                    } else if status.code() == Some(124) {
                        Outcome::TimedOut
                    } else {
                        Outcome::Failed
                    };
                }
                std::thread::sleep(Duration::from_millis(15))
            }
        }
    };
    drop(child);
    Ok(Report {
        outcome,
        output: String::from_utf8_lossy(&output).trim_end().to_owned(),
    })
}

pub fn probe() -> Result<String> {
    // Check the interpreter itself, not just the OS reported by the outer program.
    // In particular an ARM executable under emulation must not advertise an x64 interpreter as ARM.
    let canary = tempfile::NamedTempFile::new()?;
    let path = canary.path().to_str().context("无法验证临时目录。")?;
    let report = run(
        &format!(
            r#"import os, sys, sysconfig, statistics
assert sys.flags.isolated and sys.flags.no_site and statistics.mean([1, 3]) == 2
if sys.platform == 'linux':
    import resource
    assert resource.getrlimit(resource.RLIMIT_NPROC) == (5, 5)
assert not set(os.environ) - {{'PATH','HOME','LOCALAPPDATA','SYSTEMROOT','TEMP','TMP','WINDIR','LC_CTYPE','PWD'}}
try:
    open({path:?}, 'rb')
except OSError:
    pass
else:
    raise RuntimeError('Unexpected access')
print(sysconfig.get_platform(), sys.version.split()[0])"#
        ),
        |_| true,
    )?;
    ensure!(
        report.outcome == Outcome::Complete,
        if cfg!(windows) {
            "Windows 隔离检查未通过。请更新 Windows 11 或重新安装完整版。"
        } else {
            "隔离检查未通过。请检查系统 Python 3、bubblewrap 和用户命名空间。"
        }
    );
    let (platform, version) = report
        .output
        .split_once(' ')
        .context("无法确认运行环境。")?;
    let arch = std::env::consts::ARCH;
    ensure!(
        matches!(
            (platform, arch),
            ("win-amd64" | "linux-x86_64", "x86_64") | ("win-arm64" | "linux-aarch64", "aarch64")
        ),
        "解释器与本机架构不一致，不能接收代码。"
    );
    ensure!(
        version.starts_with("3.") && version.len() < 24,
        "需要 Python 3。"
    );
    Ok(format!("Python {version}"))
}
