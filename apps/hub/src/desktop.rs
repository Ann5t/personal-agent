#[cfg(target_os = "linux")]
mod linux;
pub(crate) mod releases;
#[cfg(target_os = "linux")]
mod terminal;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::show_error;

use crate::{App, runtime};
use anyhow::{Context, Result, bail};
use std::{
    env,
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

fn write_ready(path: &Path, url: &str) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .context("无法创建启动文件。请指定一个未使用的文件名。")?;
    file.write_all(url.as_bytes())?;
    Ok(())
}

pub fn run() -> Result<()> {
    #[cfg(target_os = "linux")]
    if terminal::manage()? || terminal::handle()? {
        return Ok(());
    }
    let mut data: Option<PathBuf> = None;
    let mut headless = false;
    #[cfg(target_os = "linux")]
    let mut stop = false;
    let mut port = 0;
    let mut ready_file = None;
    let mut args = env::args_os().skip(1);
    #[cfg(windows)]
    let mut check = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => {
                data = Some(PathBuf::from(args.next().context("请指定数据目录")?))
            }
            Some("--headless") => headless = true,
            #[cfg(target_os = "linux")]
            Some("--desktop") => {
                if env::var_os("DISPLAY").is_none() && env::var_os("WAYLAND_DISPLAY").is_none() {
                    bail!("没有图形桌面。请用安装包选择主服务或加入已有网络。")
                }
            }
            #[cfg(target_os = "linux")]
            Some("--stop") => stop = true,
            #[cfg(windows)]
            Some("--check-ui") => check = true,
            Some("--port") => {
                port = args
                    .next()
                    .context("请指定本机端口")?
                    .to_string_lossy()
                    .parse::<u16>()?
            }
            Some("--ready-file") => {
                ready_file = Some(PathBuf::from(args.next().context("请指定启动文件路径")?))
            }
            Some("--version" | "-V") => {
                println!(
                    "Personal Agent {} ({} {})",
                    agent_protocol::VERSION,
                    env::consts::OS,
                    env::consts::ARCH
                );
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!(
                    "personal-agent [--data-dir PATH] [--port PORT] [--headless] [--ready-file PATH]\n默认在本机打开窗口。启动文件包含本次会话的私密本机地址，请妥善保管。"
                );
                #[cfg(target_os = "linux")]
                println!(
                    "再次打开会在浏览器恢复界面。加 --stop 退出桌面服务。\n{}",
                    terminal::HELP
                );
                return Ok(());
            }
            _ => bail!("未知启动参数。请用 --help 查看。"),
        }
    }
    let data = data
        .or_else(|| dirs::data_local_dir().map(|d| d.join("PersonalAgent")))
        .context("请用 --data-dir 指定数据目录")?;
    #[cfg(target_os = "linux")]
    {
        if stop {
            if !linux::request(&data, true)? {
                bail!("这个数据目录没有正在运行的桌面服务。");
            }
            return Ok(());
        }
        headless |= env::var_os("DISPLAY").is_none() && env::var_os("WAYLAND_DISPLAY").is_none();
        if !headless && ready_file.is_none() && linux::request(&data, false)? {
            return Ok(());
        }
    }
    let runtime = runtime()?;
    let running = runtime.block_on(App::open(&data, None)?.start(port))?;
    if let Some(file) = &ready_file {
        write_ready(file, &running.url)?;
    }
    #[cfg(windows)]
    if !headless {
        return windows::window(&data, &running.url, check);
    }
    if headless && ready_file.is_none() {
        use std::io::IsTerminal;
        if std::io::stdout().is_terminal() {
            println!(
                "在本机浏览器打开以下私密地址，按 Ctrl+C 结束。\n{}",
                running.url
            );
        } else {
            bail!("无交互终端，请用 --ready-file 指定一个仅本人可读的新文件。");
        }
    }
    runtime.block_on(async {
        let desktop = async {
            #[cfg(target_os = "linux")]
            if !headless {
                return linux::serve(&data, &running.url).await;
            }
            std::future::pending::<Result<()>>().await
        };
        tokio::select! {
            result=running.server=>result??,
            outcome=desktop=>outcome?,
            stop=tokio::signal::ctrl_c()=>stop?,
        }
        Ok(())
    })
}
