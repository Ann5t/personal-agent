//! Local execution of one reviewed Python script in a disposable environment.
//! No user-provided executable, command-line arguments, environment or working path.
#[cfg(target_os = "linux")]
mod linux;
pub mod preview;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::helper;

use agent_protocol::runs::INPUT_LIMIT;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{Read, Write},
    process::{Child, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};

pub const MAX_SCRIPT: usize = agent_protocol::runs::SCRIPT_LIMIT;
pub const MAX_OUTPUT: usize = agent_protocol::runs::OUTPUT_LIMIT;
#[cfg(windows)]
const MAX_ENVELOPE: usize = (INPUT_LIMIT + MAX_SCRIPT).div_ceil(3) * 4 + 512;
const LIMIT: Duration = Duration::from_secs(20);
const HEADER: &str = "# coding: utf-8\n";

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
    run_with_data(script, None, update)
}

/// Immutable data travels as a byte literal over the existing input pipe.
/// No filename, host path or shell interpolation crosses the boundary.
pub fn run_with_data(
    script: &str,
    data: Option<&[u8]>,
    mut update: impl FnMut(&str) -> bool,
) -> Result<Report> {
    ensure!(
        !script.trim().is_empty() && script.len() <= MAX_SCRIPT,
        "代码为空或超过 32 KB。"
    );
    let input = if let Some(bytes) = data {
        ensure!(
            !bytes.is_empty() && bytes.len() <= INPUT_LIMIT,
            "数据文件需要在 1 MB 内。"
        );
        format!(
            "{HEADER}from base64 import b64decode\ninput_data = b64decode('{}')\nexec(compile(b64decode('{}').decode('utf-8'), '<task>', 'exec'), {{'__name__': '__main__', 'input_data': input_data}})\n",
            STANDARD.encode(bytes),
            STANDARD.encode(script)
        )
    } else {
        format!("{HEADER}{script}\n")
    };
    #[cfg(windows)]
    let work = tempfile::tempdir().context("无法创建隔离工作目录。")?;
    #[cfg(windows)]
    let mut cmd = windows::command(work.path())?;
    #[cfg(target_os = "linux")]
    let mut cmd = linux::command()?;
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
            if !update(&String::from_utf8_lossy(&output)) {
                break Outcome::Stopped;
            }
            check = Instant::now();
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(bytes) => {
                let free = MAX_OUTPUT - output.len();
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
