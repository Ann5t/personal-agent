//! Offline maintenance. The original home owns the setup lock and the
//! selection, while every accepted copy owns its data, login and settings.
use super::*;

fn report(review: &Value) -> Result<String> {
    let changes = review["changes"]
        .as_object()
        .context("无法读取差异，请重试。")?;
    let count = |key: &str| review["changes"][key]["recovered"].as_u64().unwrap_or(0);
    let mut text = format!(
        "副本含 {} 个项目、{} 个会话、{} 份资料和附件、{} 份文稿。\n",
        count("projects"),
        count("rooms"),
        count("assets"),
        count("documents")
    );
    if review["current"] != true {
        text.push_str("这台电脑尚无原库，以下均为副本内容。\n");
    }
    let mut lines = Vec::new();
    for (key, item) in changes {
        let incoming = item["recovered_only"].as_u64().context("缺少副本数量。")?;
        let original = item["current_only"].as_u64().context("缺少当前数量。")?;
        if incoming == 0 && original == 0 {
            continue;
        }
        let name = match key.as_str() {
            "projects" => "项目",
            "rooms" => "会话",
            "turns" => "对话记录",
            "assets" => "资料和附件",
            "version_groups" => "项目采用版本",
            "version_members" => "原件编号",
            "version_history" => "采用历史",
            "material_pins" => "会话锁定",
            "material_choices" => "资料提示偏好",
            "material_spans" => "引用位置",
            "uploads" => "原件内容摘要",
            "personal" => "个人记录",
            "stale_personal" => "失效记录",
            "old_removed" => "已移除的导入内容",
            "old_data" => "已导入内容",
            "history_reviews" => "历史核对",
            "work_steps" => "执行步骤",
            "waiting" => "排队消息",
            "reply_files" => "排队附件",
            "personal_sources" => "记录来源",
            "margin_versions" => "批注版本",
            "margin_posts" => "批注讨论",
            "route_notes" => "讨论记录",
            "method_defs" => "方法",
            "method_reviews" => "方法反馈",
            "method_exams" => "方法测试",
            "method_challenges" => "方法质疑",
            "method_retests" => "方法复测",
            "method_tastes" => "方法选择",
            "method_impact" => "方法影响",
            "method_questions" => "方法提问",
            "research_paths" => "研究路线",
            "research_findings" => "研究结果",
            "research_basis" => "研究依据",
            "work_probes" => "实验问题",
            "documents" => "文稿",
            "document_versions" => "文稿版本",
            "document_edits" => "文稿编辑",
            "document_reviews" => "文稿审阅",
            "document_links" => "文稿关联",
            "document_prints" => "文稿打印记录",
            "printed_copies" => "打印副本",
            "document_withdrawals" => "文稿撤回",
            "document_citations" => "文稿引用",
            "prior_reads" => "以往阅读",
            "cited_requests" => "引用原话的可见范围",
            "project_guides" => "项目内可查的中途补充",
            "document_tasks" => "文稿跟进与改期",
            "request_files" => "考试改期消息与跟进任务的关联",
            "current_corrections" => "有效更正原话",
            "document_runs" => "文稿执行",
            "document_bases" => "文稿依据",
            "build_steps" => "制作步骤",
            "build_offers" => "制作建议",
            "build_archive" => "制作归档",
            "trial_receipts" => "试验回执",
            "experiments" => "实验",
            "trials" => "试验",
            "public_checks" => "公开信息核对",
            _ => key,
        };
        let mut line = format!("{name}　副本独有 {incoming}，当前独有 {original}");
        for (side, title) in [
            ("recovered_references", "副本"),
            ("current_references", "当前"),
        ] {
            if let Some(rows) = item[side].as_array() {
                let owner = if key == "material_pins" {
                    "会话"
                } else {
                    "项目"
                };
                for row in rows {
                    let asset = row[1]
                        .as_u64()
                        .map(|n| format!("原件 {n}"))
                        .unwrap_or_else(|| "未指定".into());
                    line.push_str(&format!("\n　{title} · {owner} {} → {asset}", row[0]));
                }
            }
        }
        lines.push(line);
    }
    if lines.is_empty() {
        text.push_str("\n已核对的记录没有差异。");
    } else {
        text.push_str("\n更改前后各计一条。引用按内部编号列出，每侧每类最多展示 20 条。\n");
        text.push_str(&lines.join("\n"));
    }
    text.push_str("\n\n对照只涵盖列出的记录，旧备份可能带回已删除的内容。副本仅限本机，需重新登录和配对。返回可稍后继续核对。");
    Ok(text)
}

fn maintenance(home: &Home, action: &str, paths: &[&Path], code: Option<&str>) -> Result<String> {
    let cfg = config(home)?;
    let script = home.bundle.join("pa_maintenance.py");
    ensure!(
        script.is_file()
            && fs::read_to_string(home.bundle.join("preview-version"))
                .is_ok_and(|v| v.trim() == VERSION),
        "缺少同版备份工具，请用完整安装包修复。"
    );
    let mut cmd = hidden(cfg.python);
    runtime::clean(&mut cmd);
    let out = cmd
        .args(["-IB", "-X", "utf8"])
        .arg(script)
        .arg(action)
        .arg(&home.base)
        .args(paths)
        .args(code)
        .output()
        .context("无法运行备份工具，请在主服务管理中选择「检查与修复」。")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = match err.trim() {
            "service running; stop it before backup" => "主服务正在运行，请先暂停再试。",
            "maintenance failed; check files and permissions" => {
                "请检查备份文件是否完整、文件夹权限和剩余空间。"
            }
            "missing database" => "没有找到同版数据库，请检查工作区。",
            "database damaged" | "broken database references" => {
                "数据不完整，暂时无法恢复。请换一份备份。"
            }
            s if s.chars().next().is_some_and(|ch| !ch.is_ascii()) => s,
            _ => "未能完成操作。请检查同版备份和工作区，再重试。",
        };
        bail!("{msg}");
    }
    Ok(String::from_utf8(out.stdout)?)
}

fn pause(home: &Home, ui: &mut Ui) -> Result<bool> {
    if home.probe()?.is_some() {
        toggle(home, ui, true)?;
    }
    Ok(home.probe()?.is_none())
}

fn export(home: &Home, ui: &mut Ui) -> Result<()> {
    let Some(parent) = ui.folder("选择保存位置，将自动新建备份文件夹")? else {
        return Ok(());
    };
    ensure!(
        !parent.join("manifest.json").exists() && !parent.join("chat.sqlite3").exists(),
        "请选择其他位置，避免改动现有备份或数据目录。"
    );
    let dest = (1u64..)
        .map(|i| parent.join(format!("PersonalAgent-{VERSION}-{i}")))
        .find(|p| !p.exists())
        .context("请重新选择备份位置。")?;
    let body = format!(
        "将新建\n{}\n\n包含对话和已保存的原件。登录、配对、草稿和未传完的文件不会带走。备份没有加密，请妥善保存。",
        dest.display()
    );
    if ui.choose("导出同版备份", &body, &["继续导出"])? != 1 {
        return Ok(());
    }
    let running = home.probe()?.is_some();
    if !pause(home, ui)? {
        return Ok(());
    }
    ui.note("正在导出并校验备份…")?;
    maintenance(home, "backup", &[&dest], None)?;
    let choice = ui.choose(
        "已导出并通过校验",
        &format!("请保留整个文件夹\n{}\n\n主服务已暂停。", dest.display()),
        if running {
            &["重新启动主服务"]
        } else {
            &["完成"]
        },
    )?;
    if running && choice == 1 {
        toggle(home, ui, false)?;
    }
    Ok(())
}

fn verify(home: &Home, ui: &mut Ui) -> Result<()> {
    if let Some(source) = ui.folder("选择包含 manifest.json 的备份文件夹")? {
        ui.note("正在核对版本、文件内容和数据库…")?;
        maintenance(home, "verify", &[&source], None)?;
        ui.choose(
            "备份通过校验",
            &format!(
                "{}\n可恢复到本版 {VERSION} 的独立工作区。",
                source.display()
            ),
            &["完成"],
        )?;
    }
    Ok(())
}

fn copies(root: &Path) -> Result<Vec<u64>> {
    let dir = active::copies(root)?;
    let mut ids = Vec::new();
    if dir.try_exists()? {
        for entry in dir.read_dir()? {
            let entry = entry?;
            if let Ok(id) = entry.file_name().to_string_lossy().parse::<u64>()
                && id > 0
                && entry.file_type()?.is_dir()
                && entry.path().join("data/chat.sqlite3").is_file()
            {
                ids.push(id);
            }
        }
        ids.sort_unstable();
    }
    Ok(ids)
}

fn label(id: u64) -> String {
    if id == 0 {
        "原工作区".into()
    } else {
        format!("恢复副本 {id}")
    }
}

fn pick(ui: &mut Ui, root: &Path, current: u64, ids: &[u64]) -> Result<Option<u64>> {
    let mut options = vec![];
    for id in std::iter::once(0)
        .chain(ids.iter().copied())
        .filter(|&id| id != current)
    {
        let path = if id == 0 {
            root.to_owned()
        } else {
            active::copies(root)?.join(id.to_string())
        };
        if path.join("data/chat.sqlite3").is_file() {
            let suffix = if path.join("host.json").is_file() {
                ""
            } else {
                " · 继续核对"
            };
            options.push((id, format!("{}{suffix}", label(id))));
        }
    }
    let n = ui.choose(
        "切换工作区",
        "各工作区独立保存，切换不会合并内容。",
        &options.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
    )?;
    Ok(n.checked_sub(1).map(|i| options[i].0))
}

fn prepare(home: &Home, ui: &mut Ui, target: &Home) -> Result<bool> {
    if !target.base.join("bin/instance").is_file() {
        ui.note("正在逐项核对副本与当前工作区…")?;
        let review: Value = serde_json::from_str(&maintenance(
            home,
            "inspect-restore",
            &[&target.base],
            None,
        )?)?;
        if review["accepted"] != true {
            if ui.choose(
                "核对恢复差异",
                &report(&review)?,
                &["已核对，启用并启动副本"],
            )? != 1
            {
                return Ok(false);
            }
            let code = review["code"].as_str().context("请重新核对。")?;
            maintenance(home, "accept-restore", &[&target.base], Some(code))?;
        } else if !confirm_switch(ui, target)? {
            return Ok(false);
        }
        // Write the local identity atomically, only after the user reviewed
        // this exact database. No login files or listeners cross over.
        let bin = tempfile::tempdir_in(target.base.parent().context("缺少恢复目录。")?)?;
        host::atomic(
            &bin.path().join("instance"),
            format!("{VERSION}:{}", uuid::Uuid::new_v4().simple()).as_bytes(),
        )?;
        fs::rename(bin.path(), target.base.join("bin"))?;
    } else if !confirm_switch(ui, target)? {
        return Ok(false);
    }
    if target.read()?.is_none() {
        let mut cfg = config(home)?;
        cfg.automatic = false;
        cfg.access = Access::single(std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?)?;
        target.model_dir()?;
        target.save(&cfg)?;
    }
    Ok(true)
}

fn confirm_switch(ui: &mut Ui, target: &Home) -> Result<bool> {
    Ok(ui.choose(
        "启动这个工作区？",
        &format!(
            "{}\n\n将使用这里单独保存的登录和连接设置。",
            target.base.display()
        ),
        &["切换并启动"],
    )? == 1)
}

fn activate(root: &Path, id: u64, target: &Home, ui: &mut Ui) -> Result<()> {
    let mut cfg = config(target)?;
    let owner = fs::read_to_string(target.base.join("bin/instance"))?;
    let marker = root.join(active::MARKER);
    let selected = json!({"copy":id,"owner":owner});
    let old = fs::read(&marker).or_else(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            Ok(serde_json::to_vec(
                &json!({"copy":0,"owner":fs::read_to_string(root.join("bin/instance"))?}),
            )?)
        } else {
            Err(e)
        }
    })?;
    ui.note("正在启动所选工作区…")?;
    host::atomic(&marker, &serde_json::to_vec(&selected)?)?;
    if let Err(e) = target.start(&cfg) {
        host::atomic(&marker, &old)?;
        return Err(e.context(
            "未能启动，已保留之前的选择。请检查运行组件和端口，再从「切换工作区」重试。",
        ));
    }
    cfg.automatic = true;
    target.save(&cfg)?;
    let body = format!(
        "{}\n{}\n\n回到首页选「打开本机工作区」。已有连接时，请在设置中选「更换」，再打开本机工作区或选回对应的已保存连接。恢复副本首次使用需重新登录并配对其他设备。",
        label(id),
        target.base.display()
    );
    ui.choose("工作区已启动", &body, &["完成"])?;
    Ok(())
}

pub(super) fn menu(home: &Home, ui: &mut Ui) -> Result<bool> {
    let root = host::user_base()?;
    let parent = active::copies(&root)?;
    let current = if root == home.base {
        0
    } else {
        home.base
            .file_name()
            .context("请检查恢复目录。")?
            .to_string_lossy()
            .parse()?
    };
    loop {
        let ids = copies(&root)?;
        let mut actions = vec![];
        if home.data().join("chat.sqlite3").exists() {
            actions.push("导出备份");
        }
        actions.extend(["校验备份", "从备份恢复"]);
        if ids.iter().any(|&id| id != current)
            || current != 0 && root.join("data/chat.sqlite3").is_file()
        {
            actions.push("切换工作区");
        }
        let body = format!(
            "当前为{}\n{}\n\n仅支持同版 {VERSION}。恢复到独立新目录，不覆盖当前内容。校验无需暂停。",
            label(current),
            home.base.display()
        );
        let choice = ui.choose("备份与恢复", &body, &actions)?;
        let Some(i) = choice.checked_sub(1) else {
            return Ok(false);
        };
        let id = match actions[i] {
            "导出备份" => {
                export(home, ui)?;
                continue;
            }
            "校验备份" => {
                verify(home, ui)?;
                continue;
            }
            "从备份恢复" => {
                let Some(source) = ui.folder("选择要恢复的同版备份文件夹")? else {
                    continue;
                };
                let id = (1u64..)
                    .find(|id| !parent.join(id.to_string()).exists())
                    .context("无法创建更多副本。")?;
                let dest = parent.join(id.to_string());
                let body = format!(
                    "备份\n{}\n\n{}\n{}\n\n只使用可信的本机备份。先校验，再核对差异。旧备份可能带回已删除的内容。",
                    source.display(),
                    label(id),
                    dest.display()
                );
                if ui.choose("恢复到独立新目录", &body, &["创建副本"])? != 1 {
                    continue;
                }
                host::private(&parent)?;
                ui.note("正在校验备份并创建独立副本…")?;
                maintenance(home, "restore", &[&source, &dest], None)?;
                id
            }
            _ => {
                let Some(id) = pick(ui, &root, current, &ids)? else {
                    continue;
                };
                id
            }
        };
        let target = Home {
            base: if id == 0 {
                root.clone()
            } else {
                parent.join(id.to_string())
            },
            bundle: home.bundle.clone(),
            cache: home.cache.clone(),
        };
        if pause(home, ui)? && prepare(home, ui, &target)? {
            activate(&root, id, &target, ui)?;
            return Ok(true);
        }
        ui.choose(
            "未切换工作区",
            "已保留当前选择。可从「切换工作区」继续核对。若刚才暂停了主服务，请返回管理菜单启动。",
            &["知道了"],
        )?;
    }
}
