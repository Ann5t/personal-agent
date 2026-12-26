//! Shared by Windows setup and the desktop. A copy gets its own complete
//! service home. Only a number and an installation identity select it.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const MARKER: &str = "active-copy.json";

pub fn copies(root: &Path) -> Result<PathBuf> {
    let leaf = root.file_name().context("主服务目录无效。")?;
    let parent = root.with_file_name(format!("{}-恢复", leaf.to_string_lossy()));
    ensure!(!parent.is_symlink(), "请检查恢复目录的位置。");
    Ok(parent)
}

pub fn selected(root: &Path) -> Result<PathBuf> {
    let path = root.join(MARKER);
    let problem = "请检查本机恢复目录与安装记录。不会改用空工作区。";
    ensure!(!path.is_symlink(), problem);
    if !path.try_exists()? {
        return Ok(root.to_owned());
    }
    let v: serde_json::Value = serde_json::from_slice(&fs::read(path)?).context(problem)?;
    let id = v["copy"].as_u64().context(problem)?;
    let base = if id == 0 {
        root.to_owned()
    } else {
        copies(root)?.join(id.to_string())
    };
    ensure!(
        !base.is_symlink()
            && base.join("host.json").is_file()
            && (id == 0 || base.join("data/chat.sqlite3").is_file())
            && v["owner"] == fs::read_to_string(base.join("bin/instance")).context(problem)?,
        problem
    );
    Ok(base)
}
