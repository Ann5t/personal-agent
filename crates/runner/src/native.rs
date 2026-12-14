//! A deliberately separate boundary for user-registered programs.
//! Only fixed, locally registered entry points. Never accept a command line,
//! environment, path or executable bytes from the model or another device.
use super::{Outcome, Report, drain, laboratory, remote};
use agent_protocol::runs::Artifact;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use process_wrap::std::{CommandWrap, KillOnDrop};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};

pub struct Entry {
    file: File,
    program: PathBuf,
    script: bool,
    digest: String,
}

impl Entry {
    pub fn inspect(source: &Path) -> Result<Self> {
        ensure!(source.is_absolute(), "请填写这台设备上的完整路径。");
        #[cfg(windows)]
        {
            use std::path::{Component, Prefix};
            ensure!(
                matches!(source.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))),
                "请选择本机磁盘的工具。"
            );
        }
        let program = source
            .canonicalize()
            .context("找不到这个程序。请检查路径。")?;
        let original = fs::metadata(&program)?;
        ensure!(
            original.is_file() && original.len() > 0,
            "请选择一个现有的程序文件。"
        );
        let script = program
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("py"));
        let mut opts = File::options();
        opts.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.share_mode(1); // No concurrent replacement while starting up.
            ensure!(
                script
                    || program
                        .extension()
                        .is_some_and(|v| v.eq_ignore_ascii_case("exe")),
                "请选择本机的 .exe 程序或 .py 脚本。"
            );
        }
        if script {
            let _ = python()?;
        }
        let mut file = opts.open(&program)?;
        let mut prefix = [0; 4];
        #[cfg(target_os = "linux")]
        if !script {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                original.permissions().mode() & 0o111 != 0
                    && original.permissions().mode() & 0o6000 == 0,
                "请选择普通用户可运行且未设置提权位的程序。"
            );
            file.read_exact(&mut prefix)?;
            ensure!(
                &prefix == b"\x7fELF",
                "请选择 Linux 可执行程序或 .py 脚本。"
            );
            file.rewind()?;
        }
        #[cfg(windows)]
        if !script {
            file.read_exact(&mut prefix)?;
            ensure!(&prefix[..2] == b"MZ", "找不到可用的可执行程序。");
            file.rewind()?;
        }
        let mut hash = Sha256::new();
        let mut buf = vec![0; 65536];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
        file.rewind()?;
        let digest = agent_domain::digest_hex(&hash.finalize());
        Ok(Self {
            file,
            program,
            script,
            digest,
        })
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn path(&self) -> &Path {
        &self.program
    }

    fn command(&self, dir: &Path) -> Result<Command> {
        if self.script {
            let mut dest = File::create_new(dir.join("tool.py"))?;
            let mut file = &self.file;
            std::io::copy(&mut file, &mut dest)?;
            drop(dest);
            ensure!(
                Entry::inspect(&dir.join("tool.py"))?.digest == self.digest,
                "工具文件变化，请重新登记。"
            );
            let mut cmd = Command::new(python()?);
            cmd.args(["-I", "-B", "-u", "-X", "utf8", "tool.py"]);
            return Ok(cmd);
        }
        // Keep the verified executable open through launch. On Linux use the
        // exact file descriptor so replacing its pathname cannot redirect it.
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            Ok(Command::new(format!(
                "/proc/self/fd/{}",
                self.file.as_raw_fd()
            )))
        }
        #[cfg(not(target_os = "linux"))]
        Ok(Command::new(&self.program))
    }

    /// The caller owns the private working directory and keeps the verified
    /// entry alive until the program has started. Never inherit app secrets.
    pub fn trusted_command(&self, dir: &Path) -> Result<Command> {
        let mut cmd = self.command(dir)?;
        cmd.current_dir(dir)
            .env_clear()
            .env("HOME", dir)
            .env("TMPDIR", dir)
            .env("TEMP", dir)
            .env("TMP", dir);
        #[cfg(windows)]
        {
            let system = PathBuf::from(std::env::var_os("SystemRoot").context("缺少系统目录")?);
            cmd.env("SystemRoot", &system)
                .env("WINDIR", &system)
                .env("PATH", system.join("System32"));
        }
        #[cfg(unix)]
        cmd.env("LANG", "C.UTF-8").env("PATH", "/usr/bin:/bin");
        Ok(cmd)
    }

    pub fn run(
        self,
        data: Option<remote::Copy>,
        timeout: Duration,
        mut live: impl FnMut(&str) -> bool,
    ) -> Result<(Report, Vec<Artifact>)> {
        let work = match data {
            Some(file) => file.seal(),
            None => tempfile::Builder::new().prefix("pa-action-").tempdir()?,
        };
        let dir = work.path();
        let mut cmd = self.trusted_command(dir)?;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut wrapped = CommandWrap::from(cmd);
        #[cfg(windows)]
        {
            use process_wrap::std::{CreationFlags, JobObject};
            wrapped
                .wrap(CreationFlags(
                    windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
                ))
                .wrap(JobObject);
        }
        #[cfg(unix)]
        wrapped.wrap(process_wrap::std::ProcessSession);
        wrapped.wrap(KillOnDrop);
        ensure!(live(""), "启动前已撤销授权。");
        let mut child = wrapped.spawn().context("工具无法启动。")?;
        let (tx, rx) = mpsc::sync_channel(4);
        drain(
            child.stdout().take().context("读取工具输出失败")?,
            tx.clone(),
        );
        drain(child.stderr().take().context("读取工具诊断失败")?, tx);
        let start = Instant::now();
        let mut tick = start;
        let mut buffer = Vec::new();
        let outcome = loop {
            if start.elapsed() >= timeout {
                break Outcome::TimedOut;
            }
            if tick.elapsed() >= Duration::from_millis(180) {
                let text = String::from_utf8_lossy(&buffer[..buffer.len().min(super::MAX_OUTPUT)]);
                if !live(
                    text.split("!pa.output:")
                        .next()
                        .unwrap_or_default()
                        .trim_end(),
                ) {
                    break Outcome::Stopped;
                }
                tick = Instant::now();
            }
            match rx.recv_timeout(Duration::from_millis(45)) {
                Ok(chunk) => {
                    if buffer.len() + chunk.len() > laboratory::BUFFER {
                        break Outcome::TooMuchOutput;
                    }
                    buffer.extend_from_slice(&chunk)
                }
                Err(RecvTimeoutError::Disconnected) => {
                    if let Some(status) = child.try_wait()? {
                        break if status.success() {
                            Outcome::Complete
                        } else {
                            Outcome::Failed
                        };
                    }
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        if matches!(
            outcome,
            Outcome::Stopped | Outcome::TooMuchOutput | Outcome::TimedOut
        ) && child.kill().is_err()
            && child.try_wait()?.is_none()
        {
            bail!("没有获得程序退出确认。");
        }
        let (text, results) = laboratory::parse(
            &String::from_utf8_lossy(&buffer),
            outcome == Outcome::Complete,
        )?;
        let output = text
            .replace(dir.to_string_lossy().as_ref(), "<temporary>")
            .replace(self.program.to_string_lossy().as_ref(), "<tool>");
        let files = results
            .into_iter()
            .map(|(name, bytes)| Artifact {
                name,
                data: STANDARD.encode(bytes),
            })
            .collect();
        Ok((Report { output, outcome }, files))
    }
}

fn python() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(super::windows::runtime()?.join("python.exe"))
    }
    #[cfg(not(windows))]
    {
        let p = PathBuf::from("/usr/bin/python3");
        ensure!(p.is_file(), "请先安装系统 Python 3。");
        Ok(p)
    }
}
