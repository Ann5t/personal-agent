//! Verify exactly the bytes handed to /bin/sh, including the installer logic.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::signature::{ED25519, UnparsedPublicKey};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{Read, Seek, Write},
    os::unix::fs::OpenOptionsExt,
    process::Command,
};

const LIMIT: u64 = 160 * 1024 * 1024;
const KEY: &str = include_str!("../../../../../tools/release-key.txt");
fn numeric(v: &str) -> Option<[u32; 3]> {
    let mut parts = v.split('.');
    let number = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(number)
}
fn verify(package: &[u8]) -> Result<&str> {
    let bad = "请使用从本项目下载的 Linux .run 安装包。";
    let body = package.strip_prefix(b"#!/bin/sh\n# PA1 ").context(bad)?;
    let line = body
        .iter()
        .take(144)
        .position(|b| *b == b'\n')
        .context(bad)?;
    let fields: Vec<_> = std::str::from_utf8(&body[..line])
        .context(bad)?
        .split(' ')
        .collect();
    let [version, arch, signature] = fields.as_slice() else {
        anyhow::bail!(bad)
    };
    let digest = B64.encode(Sha256::digest(&body[line + 1..]));
    let bytes = format!("personal-agent-linux-v1\n{version}\n{arch}\n{digest}");
    let key = UnparsedPublicKey::new(&ED25519, B64.decode(KEY.trim())?);
    ensure!(
        key.verify(bytes.as_bytes(), &B64.decode(signature).context(bad)?)
            .is_ok(),
        "安装包签名未通过，当前服务未改变。"
    );
    let target = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    ensure!(
        *arch == target,
        "此安装包与本机架构不同，请下载 Linux {target} 版本。"
    );
    ensure!(
        numeric(version).context(bad)? >= numeric(agent_protocol::VERSION).context(bad)?,
        "这是旧版，未降级。"
    );
    Ok(version)
}

pub(super) fn install(path: &OsStr) -> Result<()> {
    let file = File::open(path).context("没有找到安装文件。")?;
    ensure!(file.metadata()?.is_file(), "请选择 .run 文件。");
    let mut package = vec![];
    file.take(LIMIT + 1).read_to_end(&mut package)?;
    ensure!(package.len() <= LIMIT as usize, "安装包过大。");
    apply(package, None)
}

pub(super) fn online() -> Result<()> {
    use crate::releases;
    println!("正在检查个人助手的发布版本…");
    let runtime = crate::runtime()?;
    let version = runtime.block_on(releases::latest())?.version;
    if releases::numeric(&version) <= releases::numeric(agent_protocol::VERSION) {
        println!("未发现更新，当前版本 {}。", agent_protocol::VERSION);
        return Ok(());
    }
    println!("发现 {version}。正在下载对应本机架构的安装包…");
    apply(
        runtime.block_on(releases::download(&version))?,
        Some(&version),
    )
}

fn apply(package: Vec<u8>, expected: Option<&str>) -> Result<()> {
    let version = verify(&package)?;
    ensure!(
        expected.is_none_or(|wanted| version == wanted),
        "下载版本不匹配，当前服务未改变。"
    );
    println!(
        "已验证发布签名。当前 {}，安装包 {version}。",
        agent_protocol::VERSION
    );
    if !super::confirm("现在更新或修复并保留数据？")? {
        println!("已取消。");
        return Ok(());
    }
    let temporary = std::env::temp_dir().join(format!("pa-{}.run", agent_protocol::new_id()));
    let mut data = OpenOptions::new()
        .write(true)
        .read(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    std::fs::remove_file(temporary)?;
    data.write_all(&package)?;
    data.rewind()?;
    // The descriptor belongs to this process and stays open until sh exits.
    use std::os::fd::AsRawFd;
    let path = format!("/proc/{}/fd/{}", std::process::id(), data.as_raw_fd());
    let status = Command::new("/bin/sh")
        .arg(path)
        .arg("--upgrade")
        .status()?;
    ensure!(status.success(), "更新未完成，请查看上面的提示。");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuse_malformed_or_modified_installer() {
        assert!(verify(b"#!/bin/sh\nexit 0").is_err());
        assert!(verify(b"#!/bin/sh\n# PA1 1.1.1 x64 ZmFrZQ\nexit 0").is_err());
        assert!(numeric("0.15.10") > numeric("0.15.9"));
        assert!(numeric("1.1").is_none());
    }
}
