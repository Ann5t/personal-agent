//! Node runs on a verified, private copy. Its permission flags are a second
//! check inside the OS sandbox. The application never runs npm or shell code.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::Path,
};
use tempfile::TempDir;

pub const VERSION: &str = "24.21.0";
pub(super) const FLAGS: &[&str] = &[
    "--permission",
    "--allow-fs-read=.",
    "--no-addons",
    "--disable-wasm-trap-handler",
    "--max-old-space-size=96",
    "--v8-pool-size=1",
    "--input-type=commonjs",
    "-",
];
pub const BROKEN: &str = "Node.js 版本或内容校验失败，请移除后重新准备。";
pub const UNAVAILABLE: &str = "当前系统没有已验证的 Node.js 运行环境。";

pub struct Build {
    pub asset: &'static str,
    pub size: u64,
    pub executable_size: u64,
    checksum: &'static str,
    executable_hash: &'static str,
}

// Upstream SHASUMS256.txt and the digest of bin/node in each validated archive.
pub fn current() -> Result<Build> {
    let build = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Build {
            asset: "win-x64/node.exe",
            size: 93_580_104,
            executable_size: 93_580_104,
            checksum: "ba4e6d110e8c1592a1ecd390f6b05f3da124b13871a5be62b341a07a853c6c32",
            executable_hash: "ba4e6d110e8c1592a1ecd390f6b05f3da124b13871a5be62b341a07a853c6c32",
        },
        ("windows", "aarch64") => Build {
            asset: "win-arm64/node.exe",
            size: 81_881_416,
            executable_size: 81_881_416,
            checksum: "dff59da18b6ffe1bf1ca99e1d2af4906080c481740619f5b5098c0fca28bd9b7",
            executable_hash: "dff59da18b6ffe1bf1ca99e1d2af4906080c481740619f5b5098c0fca28bd9b7",
        },
        ("linux", "x86_64") => Build {
            asset: "node-v24.21.0-linux-x64.tar.gz",
            size: 58_088_022,
            executable_size: 126_595_440,
            checksum: "6e1db87ef58b8819e5d5402eff1536491b18edd8eb7bee5ef7897876e88dc5ff",
            executable_hash: "7fde7b8afa198da66257f42ee2001d874c7355631e6d1579a5fb5ef1f246df4c",
        },
        ("linux", "aarch64") => Build {
            asset: "node-v24.21.0-linux-arm64.tar.gz",
            size: 57_824_078,
            executable_size: 122_893_672,
            checksum: "724282c3b43aec998aa9527380465b45d229e021b58035f5f4f63095eabfe5d5",
            executable_hash: "0f8949d1028f6d61506b2d5bc57e7e6fe893d7b1997509b7847294fc9c616584",
        },
        _ => anyhow::bail!(UNAVAILABLE),
    };
    Ok(build)
}

fn digest(file: &mut File, size: u64, expected: &str) -> Result<()> {
    ensure!(file.metadata()?.len() == size, BROKEN);
    file.rewind()?;
    let mut sha = Sha256::new();
    let mut data = [0_u8; 65536];
    let mut read = 0;
    loop {
        let n = file.read(&mut data)?;
        if n == 0 {
            break;
        }
        read += n as u64;
        ensure!(read <= size, BROKEN);
        sha.update(&data[..n]);
    }
    ensure!(
        read == size && agent_domain::digest_hex(&sha.finalize()) == expected,
        BROKEN
    );
    file.rewind()?;
    Ok(())
}

impl Build {
    pub fn url(&self) -> String {
        format!("https://nodejs.org/dist/v{VERSION}/{}", self.asset)
    }

    pub fn verify(&self, file: &mut File) -> Result<()> {
        digest(file, self.executable_size, self.executable_hash)
    }

    /// Downloaded bytes are never extracted into the file system by name.
    pub fn extract(&self, input: &mut File, output: &mut File) -> Result<()> {
        digest(input, self.size, self.checksum)?;
        if let Some(prefix) = self.asset.strip_suffix(".tar.gz") {
            let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(input));
            let name = format!("{prefix}/bin/node");
            for entry in tar.entries()? {
                let mut entry = entry?;
                if entry.path_bytes().as_ref() == name.as_bytes() {
                    ensure!(
                        entry.header().entry_type().is_file()
                            && entry.size() == self.executable_size,
                        BROKEN
                    );
                    io::copy(&mut entry, output)?;
                    break;
                }
            }
        } else {
            io::copy(&mut input.take(self.executable_size + 1), output)?;
        }
        output.flush()?;
        self.verify(output)
    }
}

pub(super) fn stage(cache: &Path) -> Result<TempDir> {
    let build = current()?;
    let meta = fs::symlink_metadata(cache).context(BROKEN)?;
    ensure!(
        meta.is_file() && meta.len() == build.executable_size,
        BROKEN
    );
    let dir = tempfile::Builder::new().prefix("pa-js-").tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let name = dir.path().join("node.exe");
    let mut copy = File::create_new(&name)?;
    io::copy(
        &mut File::open(cache)?.take(build.executable_size + 1),
        &mut copy,
    )?;
    build.verify(&mut copy)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&name, fs::Permissions::from_mode(0o500))?;
    }
    Ok(dir)
}

pub fn probe(cache: &Path) -> Result<()> {
    let hidden = tempfile::NamedTempFile::new()?;
    let mut lab = super::laboratory::Lab::new()?;
    let check = b"export const delta=(a:number,b:number)=>a-b";
    lab.add("check.mts", &check[..], check.len() as u64)?;
    let report = lab.run_javascript(cache, &format!(r#"
const fs = require('node:fs');
const path = {};
if (!process.permission || process.permission.has('child') || process.permission.has('addons')) throw Error();
try {{ fs.readFileSync(path); throw Error(); }} catch (e) {{ if (!e.code) throw e; }}
if ((await import('./check.mts')).delta(15,9)!==6) throw Error();
console.log(process.versions.node,process.arch);
"#, serde_json::to_string(hidden.path())?), ||true)?;
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    ensure!(
        report.outcome == super::Outcome::Complete && report.output == format!("{VERSION} {arch}"),
        UNAVAILABLE
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_path_or_model_can_substitute_an_executable() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(b"pretend").unwrap();
        assert!(stage(f.path()).is_err());
        let mut output = tempfile::tempfile().unwrap();
        assert!(
            current()
                .unwrap()
                .extract(f.as_file_mut(), &mut output)
                .is_err()
        );
        assert_eq!(output.metadata().unwrap().len(), 0);
    }
}
