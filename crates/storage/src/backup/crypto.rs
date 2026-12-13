//! One authenticated envelope per export. The version fixes the cost, KDF
//! and AEAD. A file cannot ask for unbounded KDF work or weaken these values.
use super::{FORMAT, LARGE, MAX_BYTES};
use agent_domain::Invalid;
use anyhow::{Result, ensure};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    pbkdf2::{self, PBKDF2_HMAC_SHA256},
    rand::{SecureRandom, SystemRandom},
};
use std::num::NonZeroU32;
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"PABK\r\n\x1a\x01";
const HEADER: usize = 8 + 16 + 12;
const TAG: usize = 16;
const LOCKED: Invalid = Invalid("密码不正确，或备份已损坏。请核对密码和文件。");
const BAD_PASSWORD: Invalid = Invalid("密码需要 10 到 128 个字符，不能全是空格。");
const UNAVAILABLE: Invalid = Invalid("本机无法完成加密，请稍后重试。");

fn key(password: &[u8], salt: &[u8]) -> Result<LessSafeKey> {
    let pass = std::str::from_utf8(password).map_err(|_| BAD_PASSWORD)?;
    ensure!(
        (10..=128).contains(&pass.chars().count()) && !pass.trim().is_empty(),
        BAD_PASSWORD
    );
    let mut material = Zeroizing::new([0u8; 32]);
    let rounds = NonZeroU32::new(600_000).expect("fixed nonzero work factor");
    pbkdf2::derive(
        PBKDF2_HMAC_SHA256,
        rounds,
        salt,
        password,
        material.as_mut(),
    );
    Ok(LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, material.as_ref()).map_err(|_| UNAVAILABLE)?,
    ))
}

pub(super) fn start() -> Zeroizing<Vec<u8>> {
    Zeroizing::new(vec![0; HEADER])
}

pub(super) fn seal(mut file: Zeroizing<Vec<u8>>, password: &[u8]) -> Result<Vec<u8>> {
    ensure!(file.len() <= MAX_BYTES - TAG, LARGE);
    let (header, payload) = file.split_at_mut(HEADER);
    header[..8].copy_from_slice(MAGIC);
    SystemRandom::new()
        .fill(&mut header[8..])
        .map_err(|_| UNAVAILABLE)?;
    let key = key(password, &header[8..24])?;
    let nonce = Nonce::try_assume_unique_for_key(&header[24..]).map_err(|_| UNAVAILABLE)?;
    let tag = key
        .seal_in_place_separate_tag(nonce, Aad::from(header), payload)
        .map_err(|_| UNAVAILABLE)?;
    file.extend_from_slice(tag.as_ref());
    Ok(std::mem::take(&mut file))
}

pub(super) fn open(file: &mut [u8], password: &[u8]) -> Result<()> {
    ensure!(file.len() <= MAX_BYTES, LARGE);
    ensure!(file.len() > HEADER + TAG && file.starts_with(MAGIC), FORMAT);
    let (header, payload) = file.split_at_mut(HEADER);
    let key = key(password, &header[8..24])?;
    let nonce = Nonce::try_assume_unique_for_key(&header[24..]).map_err(|_| LOCKED)?;
    key.open_in_place(nonce, Aad::from(header), payload)
        .map_err(|_| LOCKED)?;
    Ok(())
}

// Called only after open() has verified both the envelope and its length.
pub(super) fn records(file: &[u8]) -> &[u8] {
    &file[HEADER..file.len() - TAG]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_empty_phrases_bad_lengths_and_unknown_formats() {
        let mut f = start();
        f.push(1);
        for password in ["短密码", "          ", "abc", "あ".repeat(129).as_str()] {
            assert!(seal(f.clone(), password.as_bytes()).is_err());
        }
        for n in 0..HEADER + TAG + 3 {
            assert!(open(&mut vec![0; n], b"example-secret").is_err());
        }
    }
}
