//! The existing desktop process opens the browser. Its session URL is never sent over IPC.
use anyhow::{Context, Result, bail};
use std::{
    fs,
    io::{Read, Write},
    os::{
        linux::net::SocketAddrExt,
        unix::{
            fs::MetadataExt,
            net::{SocketAddr, UnixListener, UnixStream},
        },
    },
    path::Path,
    process::Command,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

const REOPEN: u8 = b'O';
const STOP: u8 = b'Q';
const OK: u8 = b'Y';

fn address(dir: &Path) -> std::io::Result<SocketAddr> {
    let meta = fs::metadata(dir)?;
    // Abstract addresses go away automatically on exit and work with long paths.
    SocketAddr::from_abstract_name(format!(
        "io.github.ann5t.personalagent.{}.{}",
        meta.dev(),
        meta.ino()
    ))
}

pub(super) fn request(dir: &Path, stop: bool) -> Result<bool> {
    let Ok(at) = address(dir) else {
        return Ok(false);
    };
    let Ok(mut connection) = UnixStream::connect_addr(&at) else {
        return Ok(false);
    };
    connection.set_read_timeout(Some(Duration::from_secs(3)))?;
    connection.set_write_timeout(Some(Duration::from_secs(3)))?;
    connection.write_all(&[if stop { STOP } else { REOPEN }])?;
    let mut reply = [0];
    connection.read_exact(&mut reply)?;
    if reply[0] != OK {
        bail!("无法打开系统浏览器，请确认已安装 xdg-open。")
    }
    Ok(true)
}

fn open(url: &str) -> Result<()> {
    let mut child = Command::new("xdg-open")
        .arg(url)
        .spawn()
        .context("无法启动浏览器。请安装 xdg-utils，或用 --headless 从终端打开。")?;
    // Some launchers stay open for the entire lifetime of the browser.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub(super) async fn serve(dir: &Path, url: &str) -> Result<()> {
    let user = fs::metadata("/proc/self")?.uid();
    let server = UnixListener::bind_addr(&address(dir)?)?;
    server.set_nonblocking(true)?;
    let server = tokio::net::UnixListener::from_std(server)?;
    open(url)?;
    loop {
        let (mut client, _) = server.accept().await?;
        if client.peer_cred().map(|cred| cred.uid()).ok() != Some(user) {
            continue;
        }
        let Ok(Ok(action)) = timeout(Duration::from_secs(1), client.read_u8()).await else {
            continue;
        };
        let reply = match action {
            REOPEN => {
                if open(url).is_ok() {
                    OK
                } else {
                    b'N'
                }
            }
            STOP => OK,
            _ => continue,
        };
        let _ = client.write_u8(reply).await;
        if action == STOP {
            return Ok(());
        }
    }
}
