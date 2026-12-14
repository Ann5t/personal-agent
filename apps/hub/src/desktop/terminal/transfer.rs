//! Terminal and app use the same encrypted archive and restore checks.
use super::{Local, REJECTED, ask, confirm};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::{Command, Stdio},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;
use zeroize::Zeroizing;

// The terminal helper never puts the password in the argument list, the
// environment, or shell history. Restore echo on cancellation too.
fn password(prompt: &str) -> Result<Zeroizing<Vec<u8>>> {
    print!("{prompt}（输入不显示） > ");
    io::stdout().flush()?;
    let out = Command::new("/bin/sh")
        .args([
            "-c",
            r#"
        old=$(stty -g) || exit 1
        trap 'stty "$old" 2>/dev/null || true' EXIT
        trap 'exit 1' HUP INT TERM
        stty -echo || exit 1
        IFS= read -r line || exit 1
        printf '%s' "$line"
    "#,
        ])
        .stdin(Stdio::inherit())
        .stderr(Stdio::null())
        .output()?;
    println!();
    let bytes = Zeroizing::new(out.stdout);
    ensure!(out.status.success(), "已停止读取密码。");
    ensure!(
        !bytes.is_empty() && bytes.len() <= 512,
        "请输入 10 到 128 个字符的密码。"
    );
    Ok(bytes)
}

fn path(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(s)
}

impl Local {
    async fn send_file_request(
        &self,
        action: &str,
        data: impl Into<reqwest::Body>,
        workspace: &str,
    ) -> Result<Value> {
        let response = self
            .client
            .post(format!(
                "http://127.0.0.1:{}/api/backup/{action}",
                self.port
            ))
            .bearer_auth(self.secret.as_str())
            .header("x-workspace", workspace)
            .body(data)
            .send()
            .await
            .context(REJECTED)?;
        let status = response.status();
        let value: Value = response.json().await.context(REJECTED)?;
        if !status.is_success() {
            bail!("{}", value["error"].as_str().unwrap_or(REJECTED))
        }
        Ok(value)
    }

    pub(super) async fn backup(&self, active: &Value) -> Result<()> {
        let workspace = active["id"].as_str().unwrap_or_default();
        if !workspace.is_empty() {
            println!(
                "备份来源为“{}”。密码经加密连接交给主设备，备份文件保存在本机。",
                active["name"].as_str().context(REJECTED)?
            );
        }
        println!("保存一个加密文件，含项目、对话和资料，不含密钥与设备授权。请妥善保管密码。");
        let dest = path(&ask(
            "保存位置",
            &format!("~/personal-agent-{}.pabackup", agent_protocol::now_ms()),
        )?);
        ensure!(!dest.exists(), "文件已存在，请换个名字。");
        let first = password("设置备份密码，10 到 128 个字符")?;
        ensure!(
            first == password("再次输入密码")?,
            "两次密码不一致，未保存。"
        );
        let result = self
            .send_file_request("export", first.to_vec(), workspace)
            .await?;
        let id = result["id"].as_str().context(REJECTED)?;
        let mut response = self
            .client
            .get(format!(
                "http://127.0.0.1:{}/api/backup/{id}/file",
                self.port
            ))
            .bearer_auth(self.secret.as_str())
            .send()
            .await
            .context(REJECTED)?;
        ensure!(response.status().is_success(), "备份已过期，请重试。");
        let size = response
            .content_length()
            .filter(|n| *n > 0)
            .context("备份文件不完整。")?;
        let file = OpenOptions::new()
            .mode(0o600)
            .write(true)
            .create_new(true)
            .open(&dest)
            .context("无法创建文件，请检查位置或更换文件名。")?;
        let mut file = tokio::fs::File::from_std(file);
        let saved = async {
            let mut written = 0;
            while let Some(data) = response.chunk().await.context(REJECTED)? {
                file.write_all(&data).await?;
                written += data.len() as u64;
            }
            ensure!(written == size, "备份文件不完整。");
            file.flush().await?;
            file.sync_all().await?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(e) = saved {
            let _ = std::fs::remove_file(&dest);
            return Err(e).context("备份未保存。");
        }
        println!("备份已保存到 {}", dest.display());
        Ok(())
    }

    pub(super) async fn restore(&self) -> Result<()> {
        let from = path(&ask("备份文件路径", "")?);
        let file = File::open(&from).context("找不到备份文件。")?;
        ensure!(
            file.metadata()?.is_file() && file.metadata()?.len() > 0,
            "请选择非空备份文件。"
        );
        let secret = password("备份密码")?;
        let mut body = Zeroizing::new((secret.len() as u16).to_le_bytes().to_vec());
        body.extend_from_slice(&secret);
        let source = std::io::Cursor::new(axum::body::Bytes::from_owner(body))
            .chain(tokio::fs::File::from_std(file));
        let body = reqwest::Body::wrap_stream(ReaderStream::with_capacity(source, 128 * 1024));
        let review = self.send_file_request("inspect", body, "").await?;
        let summary = &review["summary"];
        let id = review["id"].as_str().context(REJECTED)?;
        println!(
            "将恢复 {} 个项目、{} 个独立对话和 {} 份资料。",
            summary["projects"], summary["chats"], summary["files"]
        );
        if confirm("确认恢复到本机？")? {
            self.send_file_request(&format!("{id}/restore"), vec![], "")
                .await?;
            println!("已恢复。模型密钥和其他设备需重新配置。");
        } else {
            let _ = self
                .send_file_request(&format!("{id}/discard"), vec![], "")
                .await;
            println!("已取消，未写入。");
        }
        Ok(())
    }
}
