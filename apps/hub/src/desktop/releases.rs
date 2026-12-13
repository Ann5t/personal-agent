//! Only reached from the local desktop or terminal after the user's action.
//! Let GitHub CLI handle its own login; the app never requests a GitHub token.
use agent_domain::Invalid;
use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const PROJECT: &str = "github.com/Ann5t/personal-agent";
const UNAVAILABLE: Invalid =
    Invalid("无法读取私有发布页。请在 GitHub CLI 登录有访问权限的账号，或在浏览器中下载。");
pub(super) const LIMIT: usize = 160 * 1024 * 1024;

pub(super) fn numeric(version: &str) -> Option<[u32; 3]> {
    let mut nums = [0; 3];
    let mut parts = version.split('.');
    for dest in &mut nums {
        let part = parts.next()?;
        if part.len() > 9
            || part.len() > 1 && part.starts_with('0')
            || !part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        *dest = part.parse().ok()?;
    }
    parts.next().is_none().then_some(nums)
}
fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    }
}

fn cli() -> Result<PathBuf> {
    #[cfg(windows)]
    let candidates: Vec<_> = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|p| PathBuf::from(p).join("GitHub CLI").join("gh.exe"))
        .collect();
    #[cfg(not(windows))]
    let candidates = [
        PathBuf::from("/usr/bin/gh"),
        PathBuf::from("/usr/local/bin/gh"),
        PathBuf::from("/snap/bin/gh"),
    ];
    candidates
        .into_iter()
        .find(|p| p.is_absolute() && p.is_file())
        .context(Invalid(
            "本机没有找到 GitHub CLI，可从浏览器下载，或安装并登录 gh 后再试。",
        ))
}

fn output(args: &[&str], limit: usize, seconds: u64) -> Result<Vec<u8>> {
    let binary = cli()?;
    let mut cmd = Command::new(&binary);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .current_dir(binary.parent().context(UNAVAILABLE)?)
        .env("GH_HOST", "github.com")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .env_remove("GH_DEBUG")
        .args(["release"])
        .args(args)
        .args(["--repo", PROJECT])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context(UNAVAILABLE)?;
    let input = child.stdout.take().context(UNAVAILABLE)?;
    let reader = thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut data = vec![];
        input.take(limit as u64 + 1).read_to_end(&mut data)?;
        Ok(data)
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().context(UNAVAILABLE)? {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(seconds) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!(Invalid("连接发布页超时，未安装。请检查网络或手动下载。"));
        }
        thread::sleep(Duration::from_millis(60));
    };
    let data = reader
        .join()
        .ok()
        .context(UNAVAILABLE)?
        .context(UNAVAILABLE)?;
    ensure!(data.len() <= limit, Invalid("更新文件超出大小限制。"));
    ensure!(status.success(), UNAVAILABLE);
    Ok(data)
}

fn select_version(bytes: &[u8]) -> Result<String> {
    let items: Vec<serde_json::Value> = serde_json::from_slice(bytes).context(UNAVAILABLE)?;
    items
        .iter()
        .filter(|it| it["isDraft"] == false)
        .filter_map(|it| it["tagName"].as_str()?.strip_prefix('v'))
        .filter_map(|v| Some((numeric(v)?, v)))
        .max_by_key(|x| x.0)
        .map(|x| x.1.to_owned())
        .context(UNAVAILABLE)
}
pub(crate) fn latest() -> Result<String> {
    select_version(&output(
        &["list", "--json", "tagName,isDraft", "--limit", "50"],
        128 * 1024,
        18,
    )?)
}

fn asset(version: &str, file: &str, limit: usize) -> Result<Vec<u8>> {
    let tag = format!("v{version}");
    output(
        &["download", &tag, "--pattern", file, "--output", "-"],
        limit,
        if limit > 1024 * 1024 { 160 } else { 24 },
    )
}

pub(super) fn download(version: &str) -> Result<Vec<u8>> {
    let next = numeric(version).context(Invalid("更新版本号无效。"))?;
    ensure!(
        next > numeric(agent_protocol::VERSION).context(UNAVAILABLE)?,
        Invalid("没有更高的版本。")
    );
    let name = if cfg!(windows) {
        format!("personal-agent-{version}-windows-{}-setup.exe", arch())
    } else {
        format!("personal-agent-{version}-linux-{}.run", arch())
    };
    #[cfg(windows)]
    let expected = verify_manifest(
        &name,
        &asset(version, "SHA256SUMS.txt", 64 * 1024)?,
        &asset(version, "SHA256SUMS.sig", 180)?,
    )?;
    let data = asset(version, &name, LIMIT)?;
    #[cfg(windows)]
    ensure!(
        data.starts_with(b"MZ") && agent_domain::digest(&data) == expected,
        Invalid("安装包校验未通过，当前版本没有改变。")
    );
    // The Linux terminal checks the .run's embedded signature before use.
    Ok(data)
}

#[cfg(windows)]
fn verify_manifest(name: &str, body: &[u8], signature: &[u8]) -> Result<String> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use ring::signature::{ED25519, UnparsedPublicKey};
    const KEY: &str = include_str!("../../../../tools/release-key.txt");
    const BAD: Invalid = Invalid("发布签名或文件摘要不匹配，未安装。");
    let signature = B64
        .decode(std::str::from_utf8(signature).context(BAD)?.trim())
        .context(BAD)?;
    let key = UnparsedPublicKey::new(&ED25519, B64.decode(KEY.trim()).context(BAD)?);
    let message = [b"personal-agent-sums-v1\n".as_slice(), body].concat();
    ensure!(key.verify(&message, &signature).is_ok(), BAD);
    let mut lines = std::str::from_utf8(body)
        .context(BAD)?
        .lines()
        .filter_map(|line| line.split_once("  "))
        .filter(|(_, entry)| *entry == name);
    let (hash, _) = lines.next().context(BAD)?;
    ensure!(
        lines.next().is_none() && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        BAD
    );
    Ok(hash.to_owned())
}

#[cfg(windows)]
pub(crate) fn install(version: &str) -> Result<()> {
    use std::{fs::OpenOptions, io::Write};
    static BUSY: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = BUSY.try_lock().map_err(|_| Invalid("正在处理这次下载。"))?;
    const PORTABLE: Invalid = Invalid("当前是便携版，请在发布页下载并运行安装程序。");
    let root = dirs::data_local_dir()
        .context(PORTABLE)?
        .join("Programs")
        .join("PersonalAgent")
        .join("app");
    let binary = std::env::current_exe().context(PORTABLE)?;
    ensure!(
        root.join("install.ini").is_file()
            && root
                .join("personal-agent.exe")
                .canonicalize()
                .context(PORTABLE)?
                == binary.canonicalize().context(PORTABLE)?,
        PORTABLE
    );
    let data = download(version)?;
    let dir = dirs::cache_dir()
        .context(UNAVAILABLE)?
        .join("PersonalAgent")
        .join("Updates");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!(
        "personal-agent-{version}-{}.exe",
        agent_protocol::new_id()
    ));
    let start = || -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&path)?;
        out.write_all(&data)?;
        out.sync_all()?;
        drop(out);
        let mut locked = OpenOptions::new().read(true).share_mode(1).open(&path)?;
        let mut bytes = vec![];
        (&mut locked)
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes == data, Invalid("写入的安装包未通过校验。"));
        Command::new(&path)
            .arg("/FROMAPP")
            .spawn()
            .context(Invalid("未能打开安装程序。请检查系统提示。"))?;
        Ok(())
    };
    let result = start();
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_use_a_draft_or_non_numeric_tag() {
        assert_eq!(
            select_version(
                br#"[{"tagName":"v1.2.11","isDraft":false},{"tagName":"v1.2.9","isDraft":false},
            {"tagName":"v9.0.0","isDraft":true},{"tagName":"v12.0.0/foo","isDraft":false}]"#
            )
            .unwrap(),
            "1.2.11"
        );
        for v in ["", "1.2", "01.2.3", "-1.2.3", "1.2.3.4", "1.2.+3", "1.2.3/"] {
            assert!(numeric(v).is_none());
        }
    }
    #[cfg(windows)]
    #[test]
    fn no_unsigned_windows_file() {
        assert!(verify_manifest("setup.exe", b"fake", b"BAD").is_err());
    }
}
