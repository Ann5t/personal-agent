//! One child per window. Only a completed frame is an input receipt.
//! A blocked page must never block the owner loop or a stop request.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};

pub(super) fn installed() -> bool {
    cfg!(target_os = "linux")
        && std::env::var_os("PA_WINDOW_WORKER").is_some_and(|v| std::path::Path::new(&v).is_file())
}

pub(super) struct Pipe {
    child: Child,
    requests: SyncSender<Value>,
    results: Receiver<Value>,
    since: Instant,
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // bubblewrap's --die-with-parent tears down the whole PID namespace.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Pipe {
    pub fn new() -> Result<Self> {
        ensure!(installed(), "missing window worker");
        let mut command = Command::new("/usr/bin/python3");
        command
            .args(["-IB", "-u"])
            .arg(std::env::var_os("PA_WINDOW_WORKER").context("worker")?)
            .env_clear()
            .env("LANG", "C.UTF-8")
            .env("PATH", "/usr/bin:/bin")
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in ["PA_WINDOW_TOOLS", "PA_CHROMIUM"] {
            if let Some(path) = std::env::var_os(key) {
                command.env(key, path);
            }
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            let parent = std::process::id() as libc::pid_t;
            // Only async-signal-safe operations after fork.
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                        || libc::getppid() != parent
                    {
                        return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
                    }
                    Ok(())
                });
            }
        }
        let mut child = command.spawn()?;
        let mut input = child.stdin.take().context("input")?;
        let mut output = BufReader::new(child.stdout.take().context("output")?);
        let (requests, work) = mpsc::sync_channel::<Value>(1);
        let (tx, results) = mpsc::sync_channel(1);
        let pipe = Self {
            child,
            requests,
            results,
            since: Instant::now(),
        };
        std::thread::Builder::new()
            .name("pa-window".into())
            .spawn(move || {
                for request in work {
                    if writeln!(input, "{request}")
                        .and_then(|_| input.flush())
                        .is_err()
                    {
                        break;
                    }
                    let mut line = Vec::new();
                    if output
                        .by_ref()
                        .take(2_600_000)
                        .read_until(b'\n', &mut line)
                        .is_err()
                        || line.last() != Some(&b'\n')
                    {
                        break;
                    }
                    let Ok(frame) = serde_json::from_slice::<Value>(&line) else {
                        break;
                    };
                    if tx.send(frame).is_err() {
                        break;
                    }
                }
            })?;
        Ok(pipe)
    }

    pub fn write(&mut self, op: Value) -> Result<()> {
        self.since = Instant::now();
        self.requests
            .try_send(op)
            .map_err(|_| anyhow::anyhow!("stopped"))
    }

    pub fn read(&self) -> Result<Option<Value>> {
        match self.results.try_recv() {
            Ok(v) => Ok(Some(v)),
            Err(mpsc::TryRecvError::Empty) if self.since.elapsed() < Duration::from_secs(27) => {
                Ok(None)
            }
            _ => anyhow::bail!("unconfirmed"),
        }
    }
}
