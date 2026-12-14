//! Optional, local-only media processing. Executables and the speech model are
//! installed by the owner. Neither files nor the language model supply paths,
//! protocols, output filenames, filters, flags, text commands or network URLs.
use crate::Guard;
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::File,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct Decoder {
    bin: PathBuf,
    speech: Option<(PathBuf, PathBuf)>,
}
pub enum Readout {
    Frame(Vec<u8>),
    Text(String),
}

fn installed(key: &str, name: &str, system: bool) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(key) {
        let file = PathBuf::from(path);
        return (file.is_absolute() && file.is_file()).then_some(file);
    }
    let file = std::env::current_exe()
        .ok()?
        .parent()?
        .join("runtime")
        .join(name);
    if file.is_file() {
        return Some(file);
    }
    if system && cfg!(target_os = "linux") {
        let file = Path::new("/usr/bin").join(name);
        if file.is_file() {
            return Some(file);
        }
    }
    None
}

const WAVE_LIMIT: u32 = 60 * 32000;
fn wave(raw: &[u8]) -> Result<File> {
    let len = u32::try_from(raw.len())?;
    ensure!(len > 0 && len <= WAVE_LIMIT && len % 2 == 0);
    let mut f = tempfile::tempfile()?;
    f.write_all(b"RIFF")?;
    f.write_all(&(len + 36).to_le_bytes())?;
    f.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x01\0")?;
    f.write_all(&16000u32.to_le_bytes())?;
    f.write_all(&32000u32.to_le_bytes())?;
    f.write_all(b"\x02\0\x10\0data")?;
    f.write_all(&len.to_le_bytes())?;
    f.write_all(raw)?;
    f.rewind()?;
    Ok(f)
}

fn run(
    mut cmd: Command,
    mut input: File,
    limit: u64,
    seconds: u64,
    memory: usize,
) -> Result<(Vec<u8>, String)> {
    let dir = tempfile::tempdir()?;
    cmd.current_dir(dir.path())
        .env_clear()
        .env("OMP_NUM_THREADS", "2")
        .env("OPENBLAS_NUM_THREADS", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.env(
            "SystemRoot",
            std::env::var_os("SystemRoot").context("system")?,
        )
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let max = (memory as u64) * 1024 * 1024;
        // SAFETY: Immediately before exec, only async-signal-safe syscalls,
        // constants and stack data. No allocation on success.
        unsafe {
            cmd.pre_exec(move || {
                let cap = libc::rlimit {
                    rlim_cur: max,
                    rlim_max: max,
                };
                if libc::setrlimit(libc::RLIMIT_AS, &cap) != 0
                    || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    input.rewind()?;
    let mut child = Guard(
        cmd.stdin(Stdio::from(input))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    #[cfg(windows)]
    let _job = crate::windows::limit_job(&child.0, 1, memory)?;
    let stdout = child.0.stdout.take().context("media")?;
    let stderr = child.0.stderr.take().context("media")?;
    fn drain(
        pipe: impl Read + Send + 'static,
        limit: u64,
    ) -> std::thread::JoinHandle<std::io::Result<Vec<u8>>> {
        std::thread::spawn(move || {
            let mut data = Vec::new();
            pipe.take(limit + 1).read_to_end(&mut data)?;
            Ok(data)
        })
    }
    let bytes = drain(stdout, limit);
    let info = drain(stderr, 131072);
    let at = Instant::now();
    loop {
        if let Some(code) = child.0.try_wait()? {
            ensure!(code.success(), "本机解码器未读到所需内容。");
            break;
        }
        ensure!(
            at.elapsed() < Duration::from_secs(seconds),
            "本机媒体处理超时。"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let bytes = bytes.join().ok().context("media")??;
    ensure!(bytes.len() as u64 <= limit);
    let log = info.join().ok().context("media")??;
    Ok((bytes, String::from_utf8_lossy(&log).into_owned()))
}
impl Decoder {
    pub fn discover() -> Option<Self> {
        let ext = std::env::consts::EXE_SUFFIX;
        let bin = installed("PERSONAL_AGENT_FFMPEG", &format!("ffmpeg{ext}"), true)?;
        let speech = installed("PERSONAL_AGENT_WHISPER", &format!("whisper-cli{ext}"), true).zip(
            installed("PERSONAL_AGENT_WHISPER_MODEL", "ggml-base.bin", false),
        );
        Some(Self { bin, speech })
    }
    pub fn speech(&self) -> bool {
        self.speech.is_some()
    }
    pub fn read(&self, source: File, mode: &str, second: u32, duration: u32) -> Result<Readout> {
        ensure!(duration > 0 && duration <= 60);
        let mut cmd = Command::new(&self.bin);
        // fd: accepts only the inherited regular file. Even a disguised
        // playlist/manifest cannot launch a network fetch or open a path.
        cmd.args(["-nostdin","-hide_banner","-nostats","-max_alloc","134217728","-threads","2","-filter_threads","1",
          "-protocol_whitelist","fd","-format_whitelist","mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,wav,mp3,flac,ogg,opus,aac,flv,mpeg,mpegts,aiff,asf,amr,h264,hevc,ac3"]);
        if mode != "info" {
            cmd.args(["-ss", &second.to_string()]);
        }
        cmd.args(["-i", "fd:", "-threads", "2"]);
        let span = duration.to_string();
        match mode {
            "info" => {
                cmd.args(["-t", "0", "-f", "null", "pipe:1"]);
            }
            "frame" => {
                cmd.args([
                    "-map",
                    "0:v:0",
                    "-an",
                    "-sn",
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=w='min(1600,iw)':h='min(1600,ih)':force_original_aspect_ratio=decrease",
                    "-c:v",
                    "mjpeg",
                    "-q:v",
                    "3",
                    "-f",
                    "image2pipe",
                    "pipe:1",
                ]);
            }
            "subtitles" => {
                cmd.args([
                    "-map", "0:s:0", "-vn", "-an", "-t", &span, "-f", "srt", "pipe:1",
                ]);
            }
            "transcribe" if self.speech.is_some() => {
                cmd.args([
                    "-map", "0:a:0", "-vn", "-sn", "-t", &span, "-ar", "16000", "-ac", "1", "-f",
                    "s16le", "pipe:1",
                ]);
            }
            _ => bail!("没有启用所需的本机解码组件。"),
        };
        let (data, logs) = run(cmd, source, 4194304, 35, 1024)?;
        if mode == "info" {
            let meta = logs
                .lines()
                .map(str::trim)
                .take_while(|s| !s.starts_with("Stream mapping:") && !s.starts_with("Output #"))
                .filter(|s| s.starts_with("Duration: ") || s.starts_with("Stream #0:"))
                .take(12)
                .map(|s| s.chars().take(450).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            ensure!(!meta.is_empty(), "没有取得媒体参数。");
            return Ok(Readout::Text(meta));
        }
        ensure!(!data.is_empty(), "该时间段内没有可读取的内容。");
        if mode == "frame" {
            ensure!(data.starts_with(b"\xff\xd8") && data.ends_with(b"\xff\xd9"));
            return Ok(Readout::Frame(data));
        }
        if mode == "subtitles" {
            return Ok(Readout::Text(String::from_utf8(data)?));
        }
        let (cli, model) = self.speech.as_ref().context("speech")?;
        let mut cmd = Command::new(cli);
        cmd.arg("-m").arg(model).args([
            "-f", "-", "-otxt", "-of", "-", "-l", "auto", "-nt", "-np", "-ng", "-t", "2",
        ]);
        let memory = (model.metadata()?.len() / (1024 * 1024)).min(4096) as usize + 1536;
        let (out, _) = run(cmd, wave(&data)?, 128000, 100, memory)?;
        let text = String::from_utf8(out)?;
        ensure!(!text.trim().is_empty(), "没有可辨认的语音。");
        Ok(Readout::Text(text.trim().to_owned()))
    }
}
