//! Sequential records on the executor-only TLS channel. A timeout means no
//! transport progress. A long-running program may continue answering polls.
use anyhow::{Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Seek, Write},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

const IO: Duration = Duration::from_secs(24);
const CHUNK: usize = 64 * 1024;

pub(super) async fn send(s: &mut (impl AsyncWrite + Unpin), msg: Value) -> Result<()> {
    let bytes = serde_json::to_vec(&msg)?;
    let len = u16::try_from(bytes.len())?;
    timeout(IO, async {
        s.write_u16(len).await?;
        s.write_all(&bytes).await?;
        s.flush().await
    })
    .await??;
    Ok(())
}

pub(super) async fn read(s: &mut (impl AsyncRead + Unpin)) -> Result<Value> {
    let len = timeout(IO, s.read_u16()).await??;
    let mut data = vec![0; len as usize];
    timeout(IO, s.read_exact(&mut data)).await??;
    Ok(serde_json::from_slice(&data)?)
}

pub(super) async fn send_blob(
    s: &mut (impl AsyncWrite + Unpin),
    mut input: impl Read,
    len: u64,
) -> Result<[u8; 32]> {
    timeout(IO, s.write_u64(len)).await??;
    let mut hash = Sha256::new();
    let mut buf = vec![0; CHUNK];
    let mut remaining = len;
    while remaining > 0 {
        let n = remaining.min(CHUNK as u64) as usize;
        input.read_exact(&mut buf[..n])?;
        hash.update(&buf[..n]);
        timeout(IO, s.write_all(&buf[..n])).await??;
        remaining -= n as u64;
    }
    let digest: [u8; 32] = hash.finalize().into();
    timeout(IO, s.write_all(&digest)).await??;
    timeout(IO, s.flush()).await??;
    Ok(digest)
}

pub(super) async fn receive(
    s: &mut (impl AsyncRead + Unpin),
    out: &mut std::fs::File,
) -> Result<[u8; 32]> {
    let mut remaining = timeout(IO, s.read_u64()).await??;
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    ensure!(
        remaining <= super::super::sandbox::free_disk()? / 2,
        "insufficient temporary disk"
    );
    let mut hash = Sha256::new();
    let mut buf = vec![0; CHUNK];
    while remaining > 0 {
        let n = remaining.min(CHUNK as u64) as usize;
        timeout(IO, s.read_exact(&mut buf[..n])).await??;
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        remaining -= n as u64;
    }
    let mut digest = [0; 32];
    timeout(IO, s.read_exact(&mut digest)).await??;
    ensure!(hash.finalize()[..] == digest, "payload changed");
    out.rewind()?;
    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn streamed_blobs_require_a_complete_matching_digest() -> Result<()> {
        let contents = "出发地\n".repeat(30_000);
        let mut bytes = vec![];
        send_blob(&mut bytes, contents.as_bytes(), contents.len() as u64).await?;
        let mut file = tempfile::tempfile()?;
        receive(&mut bytes.as_slice(), &mut file).await?;
        let mut result = String::new();
        file.read_to_string(&mut result)?;
        assert_eq!(contents, result);
        bytes[10] ^= 1;
        assert!(receive(&mut bytes.as_slice(), &mut file).await.is_err());
        assert!(receive(&mut &bytes[..100], &mut file).await.is_err());
        Ok(())
    }
}
