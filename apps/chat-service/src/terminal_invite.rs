//! Local owner terminal only. Pair the first phone without an existing client.
use crate::pairing::address;
use crate::{direct, transport};
use anyhow::{Context, Result, ensure};
use qrcode::{QrCode, render::unicode::Dense1x2};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{self, BufRead, BufReader, IsTerminal, Write},
    net::SocketAddr,
    path::Path,
    time::Duration,
};

fn dimensions() -> (u16, u16) {
    #[cfg(target_os = "linux")]
    {
        let mut size = std::mem::MaybeUninit::<libc::winsize>::uninit();
        // SAFETY: a successful TIOCGWINSZ initializes the winsize pointed to by its argument.
        unsafe {
            if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, size.as_mut_ptr()) == 0 {
                let size = size.assume_init();
                return (size.ws_col, size.ws_row);
            }
        }
    }
    (0, 0)
}

pub(super) fn show(dir: &Path, args: impl Iterator<Item = OsString>) -> Result<()> {
    let mut code = false;
    let mut host = None;
    for arg in args {
        if arg == "--code" && !code {
            code = true;
        } else {
            let arg = arg.into_string().ok().context("请检查服务端地址。")?;
            ensure!(
                host.is_none() && !arg.starts_with('-'),
                "用法：pa pair [--code] [地址:端口]"
            );
            host = Some(arg);
        }
    }
    ensure!(
        io::stdout().is_terminal(),
        "请在交互终端运行 pa pair，避免把邀请写入日志。"
    );
    let (cols, rows) = dimensions();
    let mut socket = transport::dial(dir).context("未连接到本机服务，请先启动服务端。")?;
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    writeln!(
        socket,
        "{}",
        json!({"op":"--pair","address":host,"code":code,"cols":cols,"rows":rows})
    )?;
    let mut line = String::new();
    BufReader::new(socket).read_line(&mut line)?;
    ensure!(!line.is_empty(), "服务端未返回邀请，请确认已升级并重启。");
    let reply: Value = serde_json::from_str(&line)?;
    if let Some(problem) = reply["message"].as_str() {
        anyhow::bail!("{problem}");
    }
    let address = reply["address"].as_str().context("未获得服务端地址")?;
    if let Some(list) = reply["addresses"].as_array().filter(|l| l.len() > 1) {
        println!("同一主服务有多个入口，扫码会自动选择。手动输入时任选一个能访问的地址。");
        for addr in list.iter().filter_map(Value::as_str) {
            println!("  {addr}");
        }
    }
    if let Some(qr) = reply["qr"].as_str() {
        println!("在 Personal Agent 中扫码连接 {address}，10 分钟内有效，仅限一次。");
        for row in qr.lines() {
            // Explicit black on white keeps camera contrast on both terminal themes.
            println!("\x1b[30;107m{row}\x1b[0m");
        }
    } else {
        let digits = reply["short"].as_str().context("未获得连接码")?;
        if !code {
            println!("终端放不下完整二维码，改用连接码。放大窗口后可重新运行 pa pair。");
        }
        println!("在新设备输入地址和连接码。10 分钟内有效，仅限一次。");
        println!("地址  {address}\n连接码  {digits}");
    }
    Ok(())
}

pub(super) fn issue(
    db: &rusqlite::Connection,
    listener: Option<SocketAddr>,
    endpoints: &[String],
    req: &Value,
) -> Result<Value> {
    let bound = listener.context("当前服务未开启直连。")?.to_string();
    let host = address::endpoint(
        req["address"]
            .as_str()
            .or_else(|| endpoints.first().map(String::as_str))
            .unwrap_or(&bound),
    )
    .map_err(anyhow::Error::msg)?;
    ensure!(
        !address::local_endpoint(&host),
        "手机不能用此地址直连。请确认监听设置，再运行 pa pair 手机可达的地址:端口。"
    );
    let dir = db
        .path()
        .and_then(|p| Path::new(p).parent())
        .context("无法定位服务端数据目录。")?;
    let addresses = direct::invitation_addresses(&host, endpoints);
    let ticket = direct::issue(dir, &addresses.join(",")).context("无法生成邀请。")?;
    if req["code"] != true && ticket.len() <= 1200 {
        let qr = QrCode::new(ticket.as_bytes())?;
        let side = (qr.width() + 8) as u64;
        let fits =
            |n: &Value, required| n.as_u64().is_none_or(|size| size == 0 || size >= required);
        if fits(&req["cols"], side) && fits(&req["rows"], side.div_ceil(2) + 3) {
            let image = qr.render::<Dense1x2>().quiet_zone(true).build();
            return Ok(json!({"address":host,"addresses":addresses,"qr":image}));
        }
    }
    Ok(
        json!({"address":host,"addresses":addresses,"short":direct::offer(&ticket).context("暂时无法生成连接码。")?}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_phone_needs_no_attached_client() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = rusqlite::Connection::open(dir.path().join("chat.sqlite3"))?;
        std::fs::write(dir.path().join("server.der"), b"test")?;
        let local = Some("127.0.0.1:38126".parse()?);
        assert!(issue(&db, local, &[], &json!({})).is_err());
        for bad in [
            "[::]:80",
            "[::ffff:127.0.0.1]:80",
            "localhost:80",
            "0.0.0.0:9",
            "host:0",
            "user@host:9",
        ] {
            assert!(issue(&db, local, &[], &json!({"address":bad})).is_err());
        }
        assert_eq!(dir.path().read_dir()?.count(), 2);
        let listen = Some("192.0.2.7:38126".parse()?);
        let reply = issue(&db, listen, &[], &json!({"cols":80,"rows":42}))?;
        assert_eq!(reply["address"], "192.0.2.7:38126");
        assert!(reply["qr"].is_string() && reply.get("short").is_none());
        let list = vec!["host.example:8443".to_owned(), "192.0.2.7:38126".to_owned()];
        let multi = issue(&db, listen, &list, &json!({"code":true}))?;
        assert_eq!(multi["addresses"], json!(list));
        assert_eq!(multi["address"], "host.example:8443");
        let other = issue(
            &db,
            listen,
            &list,
            &json!({"address":"another.example:443"}),
        )?;
        assert_eq!(other["addresses"], json!(["another.example:443"]));
        let forwarded = issue(&db, local, &[], &json!({"address":"host.test:1234"}))?;
        assert_eq!(forwarded["address"], "host.test:1234");
        for req in [json!({"code":true}), json!({"cols":30}), json!({"rows":14})] {
            let reply = issue(&db, listen, &[], &req)?;
            assert!(reply.get("qr").is_none());
            assert_eq!(reply["short"].as_str().unwrap().len(), 11);
        }
        Ok(())
    }
}
