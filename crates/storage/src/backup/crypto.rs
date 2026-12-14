//! AES-256-GCM with RustCrypto STREAM. The random salt derives a per-archive key.
//! Position and the final-block bit are authenticated, including at an exact block
//! boundary. Plaintext and passwords are never written to the transfer file.
use super::{BROKEN, FORMAT};
use aead_stream::{DecryptorBE32, EncryptorBE32};
use aes_gcm::Aes256Gcm;
use agent_domain::Invalid;
use anyhow::{Result, ensure};
use ring::{
    pbkdf2::{self, PBKDF2_HMAC_SHA256},
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::File,
    io::{self, BufRead, Read, Seek, Write},
    num::NonZeroU32,
};
use zeroize::{Zeroize, Zeroizing};

const MAGIC: &[u8; 8] = b"PABK\r\n\x1a\x02";
const HEADER: usize = 8 + 16 + 7;
const TAG: usize = 16;
const BLOCK: usize = 1024 * 1024;
const LOCKED: Invalid = Invalid("密码不正确，或备份已损坏。请核对密码和文件。");
const BAD_PASSWORD: Invalid = Invalid("密码需要 10 到 128 个字符，不能全是空格。");
const UNAVAILABLE: Invalid = Invalid("本机无法完成加密，请稍后重试。");

type Secret = Zeroizing<[u8; 32]>;
fn key(password: &[u8], salt: &[u8]) -> Result<Secret> {
    let pass = std::str::from_utf8(password).map_err(|_| BAD_PASSWORD)?;
    ensure!(
        (10..=128).contains(&pass.chars().count()) && !pass.trim().is_empty(),
        BAD_PASSWORD
    );
    let mut material = Zeroizing::new([0u8; 32]);
    let rounds = NonZeroU32::new(600_000).expect("fixed work factor");
    pbkdf2::derive(
        PBKDF2_HMAC_SHA256,
        rounds,
        salt,
        password,
        material.as_mut(),
    );
    Ok(material)
}

pub(super) struct Writer {
    file: File,
    stream: EncryptorBE32<Aes256Gcm>,
    header: [u8; HEADER],
    buf: Zeroizing<Vec<u8>>,
}
impl Writer {
    pub(super) fn new(mut file: File, password: &[u8]) -> Result<Self> {
        let mut header = [0u8; HEADER];
        header[..8].copy_from_slice(MAGIC);
        SystemRandom::new()
            .fill(&mut header[8..])
            .map_err(|_| UNAVAILABLE)?;
        let material = key(password, &header[8..24])?;
        let nonce: [u8; 7] = header[24..].try_into()?;
        let stream = EncryptorBE32::new((&*material).into(), &nonce.into());
        file.write_all(&header)?;
        Ok(Self {
            file,
            stream,
            header,
            buf: Zeroizing::new(Vec::with_capacity(BLOCK + TAG)),
        })
    }
    pub(super) fn finish(mut self) -> Result<File> {
        self.stream
            .encrypt_last_in_place(&self.header, &mut *self.buf)
            .map_err(|_| UNAVAILABLE)?;
        self.file.write_all(&self.buf)?;
        self.file.flush()?;
        self.file.rewind()?;
        Ok(self.file)
    }
}
impl Write for Writer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len().min(BLOCK - self.buf.len());
        self.buf.extend_from_slice(&data[..n]);
        if self.buf.len() == BLOCK {
            self.stream
                .encrypt_next_in_place(&self.header, &mut *self.buf)
                .map_err(|_| io::Error::other(UNAVAILABLE))?;
            self.file.write_all(&self.buf)?;
            self.buf.clear();
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

pub(super) struct Archive {
    pub(super) file: File,
    header: [u8; HEADER],
    key: Secret,
}
impl Archive {
    pub(super) fn new(mut file: File, password: &[u8]) -> Result<Self> {
        file.rewind()?;
        let mut header = [0; HEADER];
        file.read_exact(&mut header).map_err(|_| FORMAT)?;
        ensure!(header.starts_with(MAGIC), FORMAT);
        let key = key(password, &header[8..24])?;
        Ok(Self { file, header, key })
    }
    pub(super) fn records(&mut self) -> Result<impl BufRead + '_> {
        let mut header = [0; HEADER];
        self.file.rewind()?;
        self.file.read_exact(&mut header)?;
        ensure!(self.header == header, BROKEN);
        let remaining = self
            .file
            .metadata()?
            .len()
            .checked_sub(HEADER as u64)
            .ok_or(BROKEN)?;
        let nonce: [u8; 7] = header[24..].try_into()?;
        let stream = DecryptorBE32::new((&*self.key).into(), &nonce.into());
        let mut reader = Reader {
            file: &mut self.file,
            header,
            stream: Some(stream),
            remaining,
            buf: Zeroizing::new(Vec::with_capacity(BLOCK + TAG)),
            offset: 0,
        };
        reader.fill_buf().map_err(|_| LOCKED)?;
        Ok(reader)
    }
}
struct Reader<'a> {
    file: &'a mut File,
    header: [u8; HEADER],
    stream: Option<DecryptorBE32<Aes256Gcm>>,
    remaining: u64,
    buf: Zeroizing<Vec<u8>>,
    offset: usize,
}
impl BufRead for Reader<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.offset == self.buf.len() && self.stream.is_some() {
            let count = self.remaining.min((BLOCK + TAG) as u64) as usize;
            if count < TAG {
                return Err(io::Error::other(BROKEN));
            }
            self.offset = 0;
            self.buf.zeroize();
            self.buf.resize(count, 0);
            self.file.read_exact(&mut self.buf)?;
            self.remaining -= count as u64;
            if count == BLOCK + TAG {
                self.stream
                    .as_mut()
                    .unwrap()
                    .decrypt_next_in_place(&self.header, &mut *self.buf)
            } else {
                self.stream
                    .take()
                    .unwrap()
                    .decrypt_last_in_place(&self.header, &mut *self.buf)
            }
            .map_err(|_| io::Error::other(LOCKED))?;
        }
        Ok(&self.buf[self.offset..])
    }
    fn consume(&mut self, n: usize) {
        self.offset += n;
    }
}
impl Read for Reader<'_> {
    fn read(&mut self, mut dest: &mut [u8]) -> io::Result<usize> {
        if dest.is_empty() {
            return Ok(0);
        }
        let n = dest.write(self.fill_buf()?)?;
        self.consume(n);
        Ok(n)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_empty_phrases_bad_lengths_and_unknown_formats() -> Result<()> {
        for pass in ["短密码", "          ", "abc", "あ".repeat(129).as_str()] {
            assert!(Writer::new(tempfile::tempfile()?, pass.as_bytes()).is_err())
        }
        for n in [0, 7, HEADER - 1, HEADER, HEADER + TAG] {
            let mut f = tempfile::tempfile()?;
            f.write_all(&vec![0; n])?;
            assert!(Archive::new(f, b"example-secret").is_err());
        }
        Ok(())
    }
    #[test]
    fn exact_block_requires_authenticated_ending() -> Result<()> {
        let pass = b"example-secret";
        let mut writer = Writer::new(tempfile::tempfile()?, pass)?;
        let data = vec![11; BLOCK];
        writer.write_all(&data)?;
        let mut a = Archive::new(writer.finish()?, pass)?;
        let mut bytes = Vec::new();
        a.records()?.read_to_end(&mut bytes)?;
        assert_eq!(bytes, data);
        a.file.set_len((HEADER + BLOCK + TAG) as u64)?;
        assert!(a.records()?.read_to_end(&mut Vec::new()).is_err());
        Ok(())
    }
}
