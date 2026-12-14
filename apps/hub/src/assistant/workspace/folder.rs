//! Working trees reuse the exact, authorized source snapshot. Only the edits,
//! removed paths and source version are journaled during a long-running goal.
use super::super::Outcome;
use super::{Catalog, Copy, Edit, Workspace, definition};
use agent_protocol::Citation;
use agent_storage::Delivery;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Write},
    sync::Arc,
};

const MISSING: &str = "这份工作副本已移除或没有授权。";
const LARGE: &str = "不能完整展开此副本。请用 read_archive 逐项读取，或选择未加密、不含链接及路径冲突的代码目录（隔离展开预算 64 MiB、4096 项）。";

pub(in crate::assistant) fn definitions(archives: bool) -> Vec<Value> {
    let mut tools = vec![
        definition(
            "find_work_files",
            "在当前工作区检索路径或源码。每次最多返回 40 处，带相对路径、行号。",
            json!({
                "query":{"type":"string","description":"准确关键词，空串只列文件"},
                "offset":{"type":"integer","minimum":0,"description":"跳过多少处，首次为 0"}
            }),
        ),
        definition(
            "remove_work_file",
            "从隔离副本删除一份文件，例如不再需要的代码。仅当用户的要求涉及删除该文件时使用。原始资料不变。",
            json!({
                "path":{"type":"string","description":"工作文件的相对路径"},
                "reason":{"type":"string","description":"简要原因"}
            }),
        ),
    ];
    if archives && !cfg!(target_os = "android") {
        tools.push(definition("open_folder",
        "从已授权的 ZIP（文件夹、以前交付的程序等）建立本轮工作副本。需要继续修改或运行已有项目时先调用。保留未改文件。用 read_work_file、find_work_files、edit_file、write_file 操作相对路径，run_python 可用时可验证。最终提供完整副本供用户采用。不改原始目录。",
        json!({"file":{"type":"string","description":"已授权的 ZIP 编号或名称。每轮使用一个目录。"}})));
    }
    tools
}

#[derive(Clone)]
pub(super) struct File {
    pub data: Arc<[u8]>,
    executable: bool,
    pub directory: bool,
}
#[derive(Serialize, Deserialize)]
pub(super) struct Tree {
    pub source: Citation,
    pub removed: BTreeMap<String, String>,
    #[serde(skip)]
    pub files: BTreeMap<String, File>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    file: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    query: String,
    offset: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    path: String,
    reason: String,
}

impl Tree {
    async fn load(&mut self, catalog: &Catalog) -> Result<()> {
        ensure!(catalog.can_reuse(&self.source), MISSING);
        #[cfg(not(target_os = "android"))]
        {
            let store = catalog.store();
            let v = self.source.version;
            let id = self.source.id.clone();
            let files = tokio::task::spawn_blocking(move || {
                agent_runner::bundle::open(store.original(&id, v)?)
            })
            .await?
            .context(LARGE)?;
            self.files = files
                .into_iter()
                .map(|(path, e)| {
                    (
                        path,
                        File {
                            data: e.data,
                            executable: e.executable,
                            directory: e.directory,
                        },
                    )
                })
                .collect();
            ensure!(catalog.can_reuse(&self.source), MISSING);
            Ok(())
        }
        #[cfg(target_os = "android")]
        anyhow::bail!(LARGE)
    }
    pub(super) fn item(&self, path: &str) -> Option<&File> {
        self.files
            .get(path)
            .filter(|f| !f.directory && !self.removed.contains_key(path))
    }
    pub(super) fn deliver(&self, copies: &BTreeMap<String, Copy>) -> Result<Option<Delivery>> {
        let updates = copies
            .iter()
            .filter(|(_, c)| c.original.is_none() && c.deliver)
            .filter(|(p, c)| {
                self.files
                    .get(*p)
                    .is_none_or(|f| &*f.data != c.text.as_bytes())
            })
            .collect::<BTreeMap<_, _>>();
        if self.removed.is_empty() && updates.is_empty() {
            return Ok(None);
        }
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::<u8>::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let mut listing = String::new();
        let mut size = 0;
        let mut count = 0;
        for (name, entry) in &self.files {
            if self.removed.contains_key(name) || updates.contains_key(&name) {
                continue;
            }
            if entry.directory {
                zip.add_directory(format!("{name}/"), options)?;
            } else {
                zip.start_file(
                    name,
                    options.unix_permissions(if entry.executable { 0o755 } else { 0o644 }),
                )?;
                zip.write_all(&entry.data)?;
                size += entry.data.len();
                listing += name;
                listing.push('\n');
            }
            count += 1;
        }
        for (name, c) in &updates {
            let executable = self.files.get(*name).is_some_and(|e| e.executable);
            zip.start_file(
                name.as_str(),
                options.unix_permissions(if executable { 0o755 } else { 0o644 }),
            )?;
            zip.write_all(c.text.as_bytes())?;
            size += c.text.len();
            count += 1;
            listing += name;
            listing.push('\n');
        }
        ensure!(
            size <= 64 * 1024 * 1024 && count <= 4096,
            "修改后目录超出可核对的工作区容量，未替换原件。"
        );
        let mut prepared = agent_domain::prepare_bytes(
            &self.source.title,
            zip.finish()?.into_inner(),
            false,
            &[],
        )?;
        ensure!(prepared.mime == "application/zip", "目录打包失败。");
        prepared.text = listing.chars().take(400000).collect();
        let reason = format!(
            "更新或新增 {} 份，移除 {} 份 · {}",
            updates.len(),
            self.removed.len(),
            updates
                .values()
                .map(|c| c.reason.as_str())
                .chain(self.removed.values().map(String::as_str))
                .take(3)
                .collect::<Vec<_>>()
                .join("；")
        );
        Ok(Some(Delivery {
            prepared,
            reason,
            original: Some(self.source.clone()),
        }))
    }
}

impl Workspace {
    pub(in crate::assistant) async fn reopen(&mut self, catalog: &Catalog) -> Result<()> {
        if let Some(tree) = self.tree.as_mut() {
            tree.load(catalog).await?
        }
        Ok(())
    }
    pub(in crate::assistant) async fn open_folder(
        &mut self,
        catalog: &Catalog,
        args: &str,
    ) -> Result<Outcome> {
        let q: Open = serde_json::from_str(args)?;
        let doc = catalog.resolve(&q.file)?;
        ensure!(
            doc.mime == "application/zip" && doc.name.to_ascii_lowercase().ends_with(".zip"),
            "请选择 ZIP 文件。"
        );
        if let Some(tree) = self.tree.as_ref() {
            ensure!(
                tree.source.id == doc.id && tree.source.version == doc.version,
                "本轮已打开其他目录。请先完成当前的工作副本。"
            );
        } else {
            ensure!(
                self.copies.is_empty() && self.generated.is_empty() && self.patches.is_empty(),
                "已有新文件，请先完成本轮工作。"
            );
            let mut tree = Tree {
                source: doc.citation(),
                removed: BTreeMap::new(),
                files: BTreeMap::new(),
            };
            tree.load(catalog).await?;
            self.tree = Some(tree);
        }
        let mut out = self.search_work(catalog, "", 0)?;
        out.label = format!("打开了 {} · 第 {} 版", doc.name, doc.version);
        out.sources.push(doc.citation());
        Ok(out)
    }
    fn names(&self) -> BTreeSet<&str> {
        let mut paths = self
            .copies
            .keys()
            .chain(self.generated.keys())
            .chain(self.patches.keys())
            .map(|k| k.as_str())
            .collect::<BTreeSet<_>>();
        if let Some(tree) = &self.tree {
            paths.extend(
                tree.files
                    .keys()
                    .filter(|p| tree.item(p).is_some())
                    .map(|k| k.as_str()),
            );
        }
        paths
    }
    pub(super) fn check_path(&self, p: &str) -> Result<()> {
        let folded = p.to_lowercase();
        let collides = |other: &str, dir: bool| {
            let k = other.to_lowercase();
            if k == folded {
                return dir || p != other;
            }
            (!dir && folded.strip_prefix(&k).is_some_and(|v| v.starts_with('/')))
                || k.strip_prefix(&folded).is_some_and(|v| v.starts_with('/'))
        };
        ensure!(
            !self
                .copies
                .keys()
                .chain(self.patches.keys())
                .any(|x| collides(x, false))
                && self
                    .tree
                    .as_ref()
                    .is_none_or(|t| !t.files.iter().any(|(n, f)| collides(n, f.directory))),
            "文件或目录名称冲突，请使用其他相对路径。"
        );
        Ok(())
    }
    pub(super) fn source_bytes(&self, p: &str) -> Option<&[u8]> {
        self.copies
            .get(p)
            .map(|c| c.text.as_bytes())
            .or_else(|| self.tree.as_ref()?.item(p).map(|e| &*e.data))
    }
    pub(super) fn search_work(
        &self,
        catalog: &Catalog,
        query: &str,
        offset: usize,
    ) -> Result<Outcome> {
        let mut hits = Vec::new();
        let mut count = 0;
        let paths = self.names();
        let mut accept = |name: &str, line: usize, body: &str| {
            count += 1;
            if count > offset && hits.len() < 40 {
                hits.push(json!({"路径":name,"行":line,"文本":body.chars().take(220).collect::<String>()}));
            }
        };
        for p in &paths {
            if query.is_empty() || p.contains(query) {
                accept(p, 0, "")
            }
            if query.is_empty() {
                continue;
            }
            if let Some(patch) = self.patches.get(*p) {
                patch.find(catalog, query, |line, body| accept(p, line, body))?;
            }
            if let Some(bytes) = self.source_bytes(p)
                && !bytes.contains(&0)
                && let Ok(text) = std::str::from_utf8(bytes)
            {
                for (i, line) in text
                    .lines()
                    .enumerate()
                    .filter(|(_, line)| line.contains(query))
                {
                    accept(p, i + 1, line)
                }
            }
        }
        let label = format!("工作区 · {} 份文件", paths.len());
        Ok(Outcome::text(label,json!({"文件数":paths.len(),"匹配处":count,"结果":hits,"还有":offset.saturating_add(hits.len())<count}).to_string()))
    }
    pub(super) fn find(&self, catalog: &Catalog, args: &str) -> Result<Outcome> {
        let q: Find = serde_json::from_str(args)?;
        self.search_work(catalog, q.query.trim(), q.offset)
    }
    pub(super) fn remove_work(&mut self, args: &str) -> Result<Outcome> {
        let q: Remove = serde_json::from_str(args)?;
        ensure!(!q.reason.trim().is_empty(), "请说明为何移除。");
        let removed = self.generated.remove(&q.path).is_some()
            || self.patches.remove(&q.path).is_some()
            || self.copies.remove(&q.path).is_some();
        if let Some(tree) = self.tree.as_mut()
            && tree.item(&q.path).is_some()
        {
            tree.removed
                .insert(q.path.clone(), agent_domain::summary(&q.reason, 140));
        } else {
            ensure!(removed, "工作区没有这份文件。")
        }
        Ok(Outcome::text(
            format!("从工作副本移除 {}", q.path),
            "仅本轮副本发生变化，原件保留。".into(),
        ))
    }
    pub(super) fn edit_work(&mut self, q: Edit) -> Result<Outcome> {
        let bytes = self.source_bytes(&q.file).context("没有找到工作副本。")?;
        let text = std::str::from_utf8(bytes).context("仅直接修改 UTF-8 文本。")?;
        ensure!(
            !text.contains('\0') && text.match_indices(&q.before).count() == 1,
            "请提供唯一的原文片段。"
        );
        let text = text.replacen(&q.before, &q.after, 1);
        ensure!(text.len() <= 8 * 1024 * 1024, "本次修改较大，请分开处理。");
        let original = self.copies.get(&q.file).and_then(|c| c.original.clone());
        self.copies.insert(
            q.file.clone(),
            Copy {
                text,
                original,
                reason: agent_domain::summary(&q.reason, 140),
                deliver: true,
            },
        );
        Ok(Outcome::text(
            format!("已更新工作副本 {}", q.file),
            "精确替换已写入工作副本。".into(),
        ))
    }
}
