//! The database contains authenticated ciphertext. The wrapping secret stays outside SQLite.
use agent_domain::Invalid;
use anyhow::{Context, Result, bail};
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};
use zeroize::Zeroizing;

pub(crate) struct Vault(LessSafeKey);

impl Vault {
    pub fn load(dir: &Path, supplied: Option<[u8; 32]>, existing: bool) -> Result<Self> {
        let key = if let Some(key) = supplied {
            Zeroizing::new(key.to_vec())
        } else {
            let path = dir.join("device.key");
            match fs::read(&path) {
                #[cfg(windows)]
                Ok(raw) => dpapi(&raw, false)?,
                #[cfg(not(windows))]
                Ok(raw) => Zeroizing::new(raw),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && !existing => {
                    let mut key = Zeroizing::new(vec![0; 32]);
                    random(&mut key)?;
                    let mut config = OpenOptions::new();
                    config.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        config.mode(0o600);
                    }
                    #[cfg(windows)]
                    let wrapped = dpapi(&key, true)?;
                    let mut out = config.open(path)?;
                    #[cfg(windows)]
                    out.write_all(&wrapped)?;
                    #[cfg(not(windows))]
                    out.write_all(&key)?;
                    out.sync_all()?;
                    key
                }
                Err(e) => return Err(e).context("找不到本机密钥，请恢复原数据目录。"),
            }
        };
        let k = UnboundKey::new(&aead::AES_256_GCM, &key)
            .map_err(|_| anyhow::anyhow!("本机密钥长度无效"))?;
        Ok(Self(LessSafeKey::new(k)))
    }
    pub fn seal(&self, id: &str, value: &str) -> Result<Vec<u8>> {
        if value.is_empty() {
            return Ok(vec![]);
        }
        let mut nonce = [0; 12];
        random(&mut nonce)?;
        let mut bytes = value.as_bytes().to_owned();
        self.0
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(id.as_bytes()),
                &mut bytes,
            )
            .map_err(|_| anyhow::anyhow!("无法保护本机凭据"))?;
        let mut out = nonce.to_vec();
        out.extend(bytes);
        Ok(out)
    }
    pub fn open(&self, id: &str, mut sealed: Vec<u8>) -> Result<Zeroizing<String>> {
        if sealed.is_empty() {
            return Ok(Zeroizing::new(String::new()));
        }
        if sealed.len() < 28 {
            bail!(Invalid("原凭据无法打开，请重新接入。"));
        }
        let nonce = Nonce::try_assume_unique_for_key(&sealed[..12])
            .map_err(|_| Invalid("原凭据已损坏。"))?;
        let raw = self
            .0
            .open_in_place(nonce, Aad::from(id.as_bytes()), &mut sealed[12..])
            .map_err(|_| Invalid("本机无法打开原凭据，请重新接入。"))?;
        let key = Zeroizing::new(std::str::from_utf8(raw)?.to_owned());
        sealed.fill(0);
        Ok(key)
    }
}

fn random(dest: &mut [u8]) -> Result<()> {
    SystemRandom::new()
        .fill(dest)
        .map_err(|_| anyhow::anyhow!("系统随机数不可用"))
}

#[cfg(windows)]
fn dpapi(input: &[u8], wrap: bool) -> Result<Zeroizing<Vec<u8>>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    use zeroize::Zeroize;
    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into()?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: DPAPI reads source synchronously. Inputs outlive the call and optional pointers
    // are null. On success the returned blob belongs to us until a single LocalFree.
    unsafe {
        let ok = if wrap {
            CryptProtectData(&source, null(), null(), null(), null(), flags, &mut output)
        } else {
            CryptUnprotectData(
                &source,
                null_mut(),
                null(),
                null(),
                null(),
                flags,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            bail!("当前 Windows 账号无法保护或读取设备密钥。")
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let data = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(output.pbData.cast());
        Ok(data)
    }
}
