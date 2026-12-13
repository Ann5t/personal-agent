//! Terminal and app use the same encrypted archive and restore checks.
use super::{Local, REJECTED, ask, confirm};
use agent_storage::backup::MAX_BYTES;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::{Command, Stdio},
};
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
        data: Vec<u8>,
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
                "备份来源为“{}”。密码经加密连接交给主服务，备份文件保存在本机。",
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
        let response = self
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
        let data = response.bytes().await.context(REJECTED)?;
        ensure!(
            !data.is_empty() && data.len() <= MAX_BYTES,
            "备份文件不完整。"
        );
        let mut file = OpenOptions::new()
            .mode(0o600)
            .write(true)
            .create_new(true)
            .open(&dest)
            .context("无法创建文件，请检查位置或更换文件名。")?;
        if let Err(e) = file.write_all(&data).and_then(|_| file.sync_all()) {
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
            file.metadata()?.is_file() && file.metadata()?.len() <= MAX_BYTES as u64,
            "请提供不超过 48 MB 的备份文件。"
        );
        let secret = password("备份密码")?;
        let mut body = Zeroizing::new((secret.len() as u16).to_le_bytes().to_vec());
        body.extend_from_slice(&secret);
        let count = file.take(MAX_BYTES as u64 + 1).read_to_end(&mut body)?;
        ensure!((1..=MAX_BYTES).contains(&count), "备份文件过大或内容为空。");
        let review = self
            .send_file_request("inspect", std::mem::take(&mut body), "")
            .await?;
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
