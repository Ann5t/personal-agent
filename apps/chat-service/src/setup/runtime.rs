//! Resolve an installed program before requesting any download. The manifest
//! in the signed program fixes both the archive bytes and the extracted entry.
use super::*;
use flate2::read::GzDecoder;
use reqwest::header::{CONTENT_RANGE, RANGE};
use sha2::{Digest, Sha256};
use std::fs::File;

pub struct Package {
    pub label: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub digest: &'static str,
    pub folder: &'static str,
    pub program: &'static str,
}
// Download only the OpenAI app-server. An existing standalone installation
// or CLI can also speak the app-server protocol without a second download.
pub const CODEX: Package = if cfg!(windows) {
    Package {
        label: "Codex App Server 0.179.0",
        folder: "codex-app-server-0.179.0",
        program: "codex-app-server.exe",
        url: "https://github.com/openai/codex/releases/download/rust-v0.179.0/codex-app-server-x86_64-pc-windows-msvc.exe.zst",
        size: 77254827,
        digest: "899aee261bab474be554e654b8ba1d991aba5f618437d69c426a40ad9588a572",
    }
} else {
    Package {
        label: "Codex App Server 0.179.0",
        folder: "codex-app-server-0.179.0",
        program: "codex-app-server",
        url: "https://github.com/openai/codex/releases/download/rust-v0.179.0/codex-app-server-x86_64-unknown-linux-musl.zst",
        size: 69056963,
        digest: "70e95cfce9d0a6807bfb30b165a84e4c710de6ef50f3d40f512f490ca95408e2",
    }
};
pub const PYTHON: Package = if cfg!(windows) {
    Package {
        label: "Python 3.13.18",
        folder: "python-3.13.18",
        program: "python/python.exe",
        url: "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.13.18%2B20261215-x86_64-pc-windows-msvc-install_only_stripped.tar.gz",
        size: 22419587,
        digest: "8eeb270d51cc9cd544cb6c314719f170b251859b61016ec7915494d016ef5932",
    }
} else {
    Package {
        label: "Python 3.13.18",
        folder: "python-3.13.18",
        program: "python/bin/python3.13",
        url: "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.13.18%2B20261215-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz",
        size: 31647691,
        digest: "ff74eb4cbfedf13968cb04545b4626bbcd1c05bf976f7dbaa625cb5143ef44b7",
    }
};
pub fn file_name(pkg: &Package) -> String {
    pkg.url.rsplit('/').next().unwrap().replace("%2B", "+")
}
pub fn clean(cmd: &mut Command) {
    for name in [
        "OPENAI_API_KEY",
        "CODEX_API_KEY",
        "CODEX_ACCESS_TOKEN",
        "MINERU_TOKEN",
        "CODEX_THREAD_ID",
        "CODEX_SHELL",
        "CODEX_CI",
        "CODEX_MANAGED_BY_NPM",
        "CODEX_MANAGED_BY_BUN",
        "CODEX_INTERNAL_ORIGINATOR_OVERRIDE",
        "CODEX_HOME",
        "RUST_LOG",
        "CODEX_LOG",
        "PYTHONPATH",
        "PYTHONHOME",
        "PA_SETUP_ARCHIVES",
        "NODE_OPTIONS",
    ] {
        cmd.env_remove(name);
    }
}
fn standalone(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(std::ffi::OsStr::new(CODEX.program)))
}

pub(crate) fn model_args(path: &Path) -> [&'static str; 2] {
    if standalone(path) {
        ["--listen", "stdio://"]
    } else {
        ["app-server", "--stdio"]
    }
}

fn parse_codex(path: &Path, out: &str) -> bool {
    out.strip_prefix(if standalone(path) {
        "codex-app-server "
    } else {
        "codex-cli "
    })
    .and_then(|s| semver::Version::parse(s.trim()).ok())
    .is_some_and(|v| v >= semver::Version::new(0, 179, 0) && v.pre.is_empty())
}
fn probe(cmd: &mut Command) -> Option<String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        if let Ok(Some(done)) = child.try_wait() {
            if !done.success() {
                return None;
            }
            let mut text = String::new();
            child
                .stdout
                .take()?
                .take(4096)
                .read_to_string(&mut text)
                .ok()?;
            return Some(text);
        }
        if started.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        thread::sleep(Duration::from_millis(30));
    }
}
pub fn usable(pkg: &Package, path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    let Ok(temp) = tempfile::tempdir() else {
        return false;
    };
    let mut cmd = hidden(path);
    clean(&mut cmd);
    cmd.current_dir(temp.path()).env("CODEX_HOME", temp.path());
    if pkg.program.starts_with("codex") {
        probe(cmd.arg("--version")).is_some_and(|s| parse_codex(path, &s))
    } else {
        probe(cmd.args(["-IBc","import sqlite3,sys,hashlib,ssl;print(int((3,11)<=sys.version_info<(4,) and hasattr(hashlib,'file_digest')))"])).is_some_and(|s|s.trim()=="1")
    }
}
// Explorer does not inherit the PATH of a terminal opened from Codex.
// Ask Windows for the registered application, without searching user folders.
#[cfg(windows)]
fn installed_desktop_cli() -> Option<PathBuf> {
    let profile = PathBuf::from(env::var_os("LOCALAPPDATA")?);
    if !profile.join("Microsoft/WindowsApps").is_dir() {
        return None;
    }
    let exe = PathBuf::from(env::var_os("SystemRoot")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut cmd = hidden(exe);
    clean(&mut cmd);
    let reply=probe(cmd.args(["-NoProfile","-NonInteractive","-Command",
        r#"[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$p=Get-AppxPackage -Name OpenAI.Codex -ErrorAction SilentlyContinue | Where-Object {$_.PackageFamilyName -eq 'OpenAI.Codex_2p2nqsd0c76g0'} | Select-Object -First 1
if($p.InstallLocation){$p.InstallLocation}"#]))?;
    let folder = PathBuf::from(reply.trim());
    folder
        .is_absolute()
        .then(|| folder.join("app/resources/codex.exe"))
}
#[cfg(not(windows))]
fn installed_desktop_cli() -> Option<PathBuf> {
    None
}

// Store packages change their versioned directory after a Windows update.
pub fn registered_cli(previous: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if !previous.is_file()
        && previous
            .components()
            .any(|v| v.as_os_str().to_string_lossy().starts_with("OpenAI.Codex_"))
        && let Some(replacement) = installed_desktop_cli().filter(|p| usable(&CODEX, p))
    {
        return replacement;
    }
    previous
}
pub fn locate(pkg: &Package, cache: &Path, prior: Option<&str>) -> Option<PathBuf> {
    let paths = env::var_os("PATH").unwrap_or_default();
    let names: &[&str] = match (pkg.program.starts_with("codex"), cfg!(windows)) {
        (true, true) => &["codex-app-server.exe", "codex.exe"],
        (true, false) => &["codex-app-server", "codex"],
        (false, true) => &["python.exe", "python3.exe"],
        (false, false) => &["python3", "python3.13", "python3.12", "python3.11"],
    };
    let mut seen = std::collections::HashSet::new();
    prior
        .map(PathBuf::from)
        .into_iter()
        .chain(
            std::iter::once_with(|| cache.join(pkg.folder))
                .filter(|p| {
                    !p.is_symlink()
                        && fs::read_to_string(p.join(".managed")).is_ok_and(|m| m == pkg.digest)
                })
                .map(|p| p.join(pkg.program)),
        )
        .chain(
            env::split_paths(&paths)
                .filter(|d| {
                    d.is_absolute()
                        && (!cfg!(windows)
                            || !d
                                .to_string_lossy()
                                .to_ascii_lowercase()
                                .ends_with("microsoft\\windowsapps"))
                })
                .flat_map(|d| names.iter().map(move |n| d.join(n))),
        )
        .chain(
            std::iter::once_with(|| {
                pkg.program
                    .starts_with("codex")
                    .then(installed_desktop_cli)
                    .flatten()
            })
            .flatten(),
        )
        .find(|p| seen.insert(p.clone()) && usable(pkg, p))
}

fn validate(path: &Path, pkg: &Package) -> Result<()> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    ensure!(
        file.metadata()?.len() == pkg.size,
        "{} 文件大小不符，没有安装。",
        pkg.label
    );
    let mut buf = [0_u8; 65536];
    loop {
        let size = file.read(&mut buf)?;
        if size == 0 {
            break;
        }
        hasher.update(&buf[..size]);
    }
    let hash = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    ensure!(hash == pkg.digest, "{} 文件校验失败，没有安装。", pkg.label);
    Ok(())
}
async fn get(pkg: &Package, path: &Path, net: &network::Network, ui: &mut Ui) -> Result<()> {
    let client = net.client()?;
    let mut last = 0;
    ui.note(&format!("正在下载 {}　准备连接…", pkg.label))?;
    for retry in 0..3 {
        let mut amount = path.metadata().map_or(0, |m| m.len());
        if amount == pkg.size {
            return Ok(());
        }
        if amount > pkg.size {
            amount = 0;
        }
        if retry != 0 {
            ui.note(&format!("网络中断，正在继续下载 {}…", pkg.label))?;
            tokio::time::sleep(Duration::from_millis(600 * retry)).await;
        }
        let mut request = client.get(pkg.url);
        if amount != 0 {
            request = request.header(RANGE, format!("bytes={amount}-"));
        }
        let Ok(mut response) = request.send().await else {
            continue;
        };
        match response.status() {
            reqwest::StatusCode::PARTIAL_CONTENT => {
                let expected = format!("bytes {amount}-{}/{}", pkg.size - 1, pkg.size);
                ensure!(
                    response
                        .headers()
                        .get(CONTENT_RANGE)
                        .is_some_and(|s| s == expected.as_str()),
                    "服务器的续传范围不一致，已停止。"
                );
            }
            reqwest::StatusCode::OK => amount = 0,
            _ => continue,
        }
        if let Some(n) = response.content_length() {
            ensure!(n == pkg.size - amount, "下载大小与清单不符，已停止。");
        }
        let mut file = File::options()
            .create(true)
            .write(true)
            .truncate(amount == 0)
            .append(amount != 0)
            .open(path)?;
        while let Ok(Some(buf)) = response.chunk().await {
            amount += buf.len() as u64;
            ensure!(amount <= pkg.size, "下载超过清单大小，已停止。");
            file.write_all(&buf)?;
            let percent = 100 * amount / pkg.size;
            if percent > last {
                last = percent;
                ui.note(&format!(
                    "正在下载 {}　{percent}% · 共 {:.1} MB",
                    pkg.label,
                    pkg.size as f64 / 1e6
                ))?;
            }
        }
        file.sync_all()?;
        if amount == pkg.size {
            return Ok(());
        }
    }
    bail!(
        "未能下载 {}。已保留下载进度，可以换网络再试，或按离线说明准备 {}。",
        pkg.label,
        file_name(pkg)
    )
}

pub fn local(pkg: &Package, cache: &Path, bundle: &Path) -> Option<PathBuf> {
    let name = file_name(pkg);
    [
        Some(cache.join(&name)),
        Some(bundle.join(&name)),
        bundle.parent().map(|p| p.join(&name)),
        env::var_os("PA_SETUP_ARCHIVES")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(&name)),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_file() && !p.is_symlink())
}

// These .zst files contain a single executable, not a tar archive. Verify
// both the compressed asset and the decoded file before executing a probe.
fn unpack_server(file: &Path, destination: &Path) -> Result<()> {
    let (size, digest) = if cfg!(windows) {
        (
            309374768u64,
            "0b2fff4f7251cd133b451c667fe49f8e60d3d3f5f5b0b7493f128fa4869f68a1",
        )
    } else {
        (
            239324608u64,
            "fc4a57381c4b2b43cc8abb406bddd29e3498d2e4f9d8b5346b0e0bd8ad6dbbf3",
        )
    };
    let input = io::BufReader::new(File::open(file)?);
    let mut decoder = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(input, size)
        .context("无法解压 Codex App Server。")?
        .take(size + 1);
    let mut out = File::create_new(destination)?;
    let mut sha = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = decoder.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        sha.update(&buf[..n]);
    }
    let actual = sha
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    ensure!(
        out.metadata()?.len() == size && actual == digest,
        "Codex App Server 解压后校验失败。"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        out.set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn prepare(
    pkg: &Package,
    cache: &Path,
    offline: Option<&Path>,
    net: &network::Network,
    ui: &mut Ui,
) -> Result<PathBuf> {
    ensure!(
        cfg!(target_arch = "x86_64") && cfg!(any(target_os = "linux", windows)),
        "请为这台电脑准备可用的 {}。",
        pkg.label
    );
    let folder = cache.join(pkg.folder);
    let partial = cache.join(format!("{}.part", pkg.folder));
    ensure!(
        !partial.is_symlink() && (!partial.exists() || partial.is_file()),
        "临时文件位置已被占用。"
    );
    let file = if let Some(p) = offline {
        ensure!(
            p.is_file() && !p.is_symlink(),
            "离线文件已移动，请重新检查组件。"
        );
        p
    } else {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(get(pkg, &partial, net, ui))?;
        &partial
    };
    ui.note(&format!("正在校验 {}…", pkg.label))?;
    if let Err(e) = validate(file, pkg) {
        if offline.is_none() {
            fs::remove_file(file)?;
        }
        return Err(e);
    }
    ui.note(&format!("正在安装 {}…", pkg.label))?;
    let staging = tempfile::Builder::new()
        .prefix("unpack-")
        .tempdir_in(cache)?;
    if pkg.program == CODEX.program {
        unpack_server(file, &staging.path().join(pkg.program))?;
    } else {
        tar::Archive::new(GzDecoder::new(File::open(file)?)).unpack(staging.path())?;
    }
    ensure!(
        usable(pkg, &staging.path().join(pkg.program)),
        "{} 无法运行，未替换现有程序。",
        pkg.label
    );
    let replaced = staging.path().with_extension("previous");
    ensure!(
        !folder.is_symlink()
            && (!folder.exists()
                || folder.is_dir()
                    && fs::read_to_string(folder.join(".managed")).is_ok_and(|v| v == pkg.digest)),
        "已有目录不属于安装器，未覆盖。"
    );
    fs::write(staging.path().join(".managed"), pkg.digest)?;
    if folder.exists() {
        fs::rename(&folder, &replaced)?;
    }
    if let Err(e) = fs::rename(staging.path(), &folder) {
        if replaced.exists() {
            let _ = fs::rename(&replaced, &folder);
        }
        return Err(e.into());
    }
    // Old, broken installations may contain files added by the user. Keep
    // them for diagnosis; only the verified temporary archive is ours.
    if offline.is_none() {
        let _ = fs::remove_file(file);
    }
    Ok(folder.join(pkg.program))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn not_a_version_guess() {
        for bad in [
            "codex-cli 0.178.0",
            "codex-cli 0.179.0-alpha",
            "0.179.0",
            "other 1.2.3",
        ] {
            assert!(!parse_codex(Path::new("codex"), bad));
            assert!(!parse_codex(Path::new(CODEX.program), bad));
        }
        let cli = Path::new("codex");
        let slim = Path::new(CODEX.program);
        assert!(parse_codex(cli, "codex-cli 0.179.0\n"));
        assert!(parse_codex(slim, "codex-app-server 0.179.0\n"));
        assert!(!parse_codex(cli, "codex-app-server 0.179.0"));
        assert!(!parse_codex(slim, "codex-cli 0.179.0"));
        assert!(!parse_codex(slim, "codex-app-server 0.179.0-beta"));
        assert_eq!(model_args(slim), ["--listen", "stdio://"]);
        assert_eq!(model_args(cli), ["app-server", "--stdio"]);
    }
    #[test]
    fn bad_install_cannot_publish() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(file_name(&CODEX));
        fs::write(&file, "bad").unwrap();
        assert!(validate(&file, &CODEX).is_err());
        let pkg = Package { size: 3, ..CODEX };
        assert!(validate(&file, &pkg).is_err());
        assert!(!dir.path().join(CODEX.folder).exists());
    }
}
