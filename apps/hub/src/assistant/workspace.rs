//! Per-turn editable copies. No file-system path sent by a model is opened.
//! Only completed deliverables enter the history transaction.
pub(super) mod checks;
pub(super) mod folder;
mod patches;
#[cfg(not(target_os = "android"))]
pub(super) mod site;
use super::{Outcome, catalog::Catalog, definition};
use agent_protocol::Citation;
use agent_providers::interaction::Call;
use agent_storage::Delivery;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Cursor, Write},
};

pub(super) fn definitions() -> Vec<Value> {
    vec![
        definition(
            "write_file",
            "在隔离工作区创建或更新一份 UTF-8 文件。用户需要可下载的报告、程序或数据时调用。支持纯文本、Markdown、CSV、HTML、TeX、源代码等，禁止用错误的扩展名伪装格式。不会覆盖用户原件。文件在回复成功后交付。目录中的文件自动打包。",
            json!({"path":{"type":"string","description":"文件名或安全的相对路径，例如 src/main.rs"},
            "content":{"type":"string","description":"真实文件的完整内容，不加额外的围栏"},
            "append":{"type":"boolean","description":"只向本次已创建的草稿末尾追加"},
            "deliver":{"type":"boolean","description":"是否在本轮完成时交付给用户。临时脚本设为 false"}}),
        ),
        definition(
            "edit_file",
            "对原有文本做精确替换，只生成待确认副本。先读原文，保留未修改内容。再次调用会在本轮副本上继续编辑。",
            json!({"file":{"type":"string","description":"目录内相对路径、本轮草稿名或本轮可见的文件编号"},
            "before":{"type":"string","description":"需要替换的唯一原文片段"},
            "after":{"type":"string","description":"替换后的内容，可以为空"},
            "reason":{"type":"string","description":"简明说明本次修改"}}),
        ),
        definition(
            "read_work_file",
            "检查本轮工作区副本。",
            json!({"path":{"type":"string","description":"本次草稿名称或目录内相对路径，空串列出工作文件"},
             "start":{"type":"integer","minimum":0,"description":"起始字符位置，从 0 开始"}}),
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    path: String,
    content: String,
    deliver: bool,
    append: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    file: String,
    before: String,
    after: String,
    reason: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inspect {
    path: String,
    start: usize,
}

#[derive(serde::Serialize, Deserialize)]
struct Copy {
    text: String,
    original: Option<Citation>,
    reason: String,
    deliver: bool,
}
#[derive(Default, serde::Serialize, Deserialize)]
pub(super) struct Workspace {
    copies: BTreeMap<String, Copy>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    patches: BTreeMap<String, patches::Patch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tree: Option<folder::Tree>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    generated: BTreeMap<String, String>,
}

use agent_domain::workfiles::portable as valid;

pub(super) fn publish_tool() -> Value {
    definition(
        "mark_delivery",
        "本次工作经过补充要求或暂停时，核对已有工作副本，决定是否在最终答复时交付。不会替换原件。",
        json!({
            "path":{"type":"string","description":"已有副本的路径"},
            "deliver":{"type":"boolean","description":"需要交付为 true，仅作为工作记录为 false"}
        }),
    )
}

impl Workspace {
    pub fn restore(data: &str, amended: bool) -> Result<Self> {
        let mut work: Self = serde_json::from_str(data)?;
        if amended {
            work.generated.clear();
            if let Some(tree) = &mut work.tree {
                tree.removed.clear()
            }
            for item in work.patches.values_mut() {
                item.deliver = false;
            }
            for file in work.copies.values_mut() {
                file.deliver = false;
            }
        }
        Ok(work)
    }
    pub fn manifest(&self) -> String {
        let listing = self
            .copies
            .iter()
            .map(|(p, c)| json!({"文件":p,"预计交付":c.deliver,"字数":c.text.chars().count()}))
            .chain(
                self.patches
                    .iter()
                    .map(|(p, f)| json!({"文件":p,"预计交付":f.deliver,"字节数":f.len()})),
            )
            .collect::<Vec<_>>();
        serde_json::to_string(
            &json!({"副本":listing,"目录": self.tree.as_ref().map(|t|(&t.source.title,&t.removed)),"已生成":self.generated.keys().collect::<Vec<_>>()}),
        )
        .unwrap_or_default()
    }
    fn mark(&mut self, call: &Call) -> Result<Outcome> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Selection {
            path: String,
            deliver: bool,
        }
        let q: Selection = serde_json::from_str(&call.arguments)?;
        if let Some(f) = self.patches.get_mut(&q.path) {
            f.deliver = q.deliver
        } else {
            self.copies
                .get_mut(&q.path)
                .context("这份工作副本不存在。")?
                .deliver = q.deliver;
        }
        let label = if q.deliver {
            "已加入待交付文件"
        } else {
            "已移出待交付文件"
        };
        Ok(Outcome::text(format!("{label} · {}", q.path), label.into()))
    }
    pub fn run(&mut self, catalog: &Catalog, call: &Call) -> Result<Outcome> {
        match call.name.as_str() {
            "mark_delivery" => self.mark(call),
            "find_work_files" => self.find(catalog, &call.arguments),
            "remove_work_file" => self.remove_work(&call.arguments),
            "write_file" => self.write(serde_json::from_str(&call.arguments)?),
            "edit_file" => self.edit(catalog, serde_json::from_str(&call.arguments)?),
            "read_work_file" => self.inspect(catalog, serde_json::from_str(&call.arguments)?),
            _ => anyhow::bail!("此工作区操作不可用。"),
        }
    }
    fn write(&mut self, q: Create) -> Result<Outcome> {
        ensure!(
            !self
                .generated
                .keys()
                .any(|p| p.eq_ignore_ascii_case(&q.path)),
            "已有同名验证输出，请使用其他文件名。"
        );
        ensure!(valid(&q.path), "请输入安全的相对文件名。");
        self.check_path(&q.path)?;
        ensure!(
            !self.patches.contains_key(&q.path),
            "此文件已有修改，请使用 edit_file。"
        );
        let ext = q
            .path
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        ensure!(
            !matches!(
                ext.as_str(),
                "pdf"
                    | "docx"
                    | "doc"
                    | "pptx"
                    | "xlsx"
                    | "png"
                    | "webp"
                    | "jpg"
                    | "zip"
                    | "gif"
                    | "exe"
                    | "dll"
                    | "apk"
                    | "mp4"
                    | "mp3"
            ) && !q.content.contains('\0'),
            "此操作只接受真实文本文件。"
        );
        if q.append {
            let entry = self
                .copies
                .get_mut(&q.path)
                .context("草稿不存在，请先创建文件。")?;
            ensure!(
                entry.original.is_none() && entry.text.len() + q.content.len() <= 1_048_576,
                "原件副本请用 edit_file，长文档可按章节写入目录。"
            );
            entry.text.push_str(&q.content);
            entry.deliver = q.deliver;
        } else {
            ensure!(
                !self
                    .copies
                    .iter()
                    .any(|(k, c)| k.eq_ignore_ascii_case(&q.path)
                        && (k != &q.path || c.original.is_some())),
                "已存在同名副本。"
            );
            self.copies.insert(
                q.path.clone(),
                Copy {
                    text: q.content,
                    original: None,
                    deliver: q.deliver,
                    reason: "写入工作文件".into(),
                },
            );
        }
        if let Some(tree) = &mut self.tree {
            tree.removed.remove(&q.path);
        }
        Ok(Outcome::text(
            format!("已写入 {}", q.path),
            format!(
                "工作区已写入 {}，共 {} 字节。{}",
                q.path,
                self.copies[&q.path].text.len(),
                if q.deliver {
                    "本轮成功结束时提供文件。"
                } else {
                    "临时文件，未交付。"
                }
            ),
        ))
    }
    fn edit(&mut self, catalog: &Catalog, q: Edit) -> Result<Outcome> {
        ensure!(
            !q.before.is_empty()
                && q.before != q.after
                && !q.after.contains('\0')
                && !q.reason.trim().is_empty(),
            "请提供不同的替换文本以及修改说明。"
        );
        if self.source_bytes(&q.file).is_some()
            && self
                .copies
                .get(&q.file)
                .is_none_or(|c| c.original.is_none())
        {
            return self.edit_work(q);
        }
        let doc = catalog.resolve(&q.file)?;
        ensure!(
            doc.mime.starts_with("text/"),
            "这是非文本原件。请另制一份可读的编辑稿。"
        );
        ensure!(
            !self
                .generated
                .keys()
                .any(|p| p.eq_ignore_ascii_case(&doc.name)),
            "已有同名验证输出。"
        );
        if doc.size >= agent_protocol::FILE_PART_BYTES as i64
            || self.patches.contains_key(&doc.name)
        {
            return self.stream_edit(catalog, doc, q);
        }
        let existing = self.copies.get(&doc.name);
        let mut text = if let Some(c) = existing {
            ensure!(
                c.original
                    .as_ref()
                    .is_some_and(|f| f.id == doc.id && f.version == doc.version),
                "存在同名草稿，需要重新确认原件。"
            );
            c.text.clone()
        } else {
            catalog.working_text(doc)?
        };
        ensure!(
            text.match_indices(&q.before).count() == 1,
            "未找到唯一对应的原文。请先核对文件并补充定位内容。"
        );
        text = text.replacen(&q.before, &q.after, 1);
        self.copies.insert(
            doc.name.clone(),
            Copy {
                text,
                original: Some(doc.citation()),
                reason: agent_domain::summary(&q.reason, 140),
                deliver: true,
            },
        );
        let mut outcome = Outcome::text(
            format!("已修改 {} 的副本", doc.name),
            "已完成精确替换，交付副本。用户核对和采用之前原件保持原样。".into(),
        );
        outcome.sources.push(doc.citation());
        Ok(outcome)
    }
    fn inspect(&self, catalog: &Catalog, q: Inspect) -> Result<Outcome> {
        if q.path.is_empty() {
            return self.search_work(catalog, "", q.start);
        }
        if let Some(patch) = self.patches.get(&q.path) {
            return Ok(Outcome::text(
                format!("核对了 {}", q.path),
                patch.excerpt(catalog, q.start)?,
            ));
        }
        if let Some(data) = self.generated.get(&q.path) {
            let bytes = STANDARD.decode(data)?;
            let value = agent_domain::formats::text_bytes(&q.path, &bytes)
                .map(|text| text.chars().skip(q.start).take(16000).collect())
                .unwrap_or_else(|| {
                    format!(
                        "这是一份 {} 字节的二进制结果，可在 run_python 中打开。",
                        bytes.len()
                    )
                });
            return Ok(Outcome::text(format!("核对了 {}", q.path), value));
        }
        let data = self
            .source_bytes(&q.path)
            .context("没有找到本次工作副本。")?;
        let text = agent_domain::formats::text_bytes(&q.path, data)
            .context("原始文件没有可直接读取的文字，请按原件格式读取。")?;
        let value: String = text.chars().skip(q.start).take(16000).collect();
        Ok(Outcome::text(format!("核对了 {}", q.path), value))
    }
    pub fn finish(self, catalog: &Catalog) -> Result<Vec<Delivery>> {
        let mut result = Vec::new();
        for (name, patch) in self.patches {
            if !patch.deliver {
                continue;
            }
            let prepared =
                catalog
                    .store()
                    .generated_candidate(&name, patch.len(), patch.reader(catalog)?)?;
            ensure!(catalog.can_reuse(&patch.source), "资料已移除或授权已变化。");
            result.push(Delivery {
                prepared,
                original: Some(patch.source),
                reason: patch.reason,
            });
        }
        for (name, data) in self.generated {
            ensure!(valid(&name) && !name.contains('/'), "验证输出名称异常。");
            result.push(Delivery {
                prepared: agent_domain::prepare_bytes(&name, STANDARD.decode(data)?, false, &[])?,
                original: None,
                reason: "由隔离环境实际生成".into(),
            });
        }
        if let Some(tree) = &self.tree
            && let Some(copy) = tree.deliver(&self.copies)?
        {
            result.push(copy);
        }
        let nested = self
            .copies
            .iter()
            .any(|(path, c)| c.deliver && path.contains('/'));
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut index = String::new();
        for (name, copy) in self.copies {
            if !copy.deliver || (self.tree.is_some() && copy.original.is_none()) {
                continue;
            }
            if nested && copy.original.is_none() {
                zip.start_file(
                    &name,
                    zip::write::SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Stored),
                )?;
                zip.write_all(copy.text.as_bytes())?;
                index.push_str(&format!("\n## {name}\n{}\n", copy.text));
            } else {
                let prepared =
                    agent_domain::prepare_bytes(&name, copy.text.into_bytes(), false, &[])?;
                result.push(Delivery {
                    prepared,
                    original: copy.original,
                    reason: copy.reason,
                })
            }
        }
        if !index.is_empty() {
            let data = zip.finish()?.into_inner();
            let mut prepared = agent_domain::prepare_bytes("项目文件.zip", data, false, &[])?;
            prepared.text = index.chars().take(400_000).collect();
            result.push(Delivery {
                prepared,
                original: None,
                reason: "项目文件与目录".into(),
            });
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_paths_are_portable_and_contained() {
        for name in ["a", "src/test.rs", "文稿.md", ".config/check.txt"] {
            assert!(valid(name))
        }
        for name in [
            "/a",
            "a/../outside",
            "./a",
            "a\\b",
            "COM1.js",
            "tmp/NUL",
            "C:/Windows/tasks",
            "a//b",
            "trailing.",
        ] {
            assert!(!valid(name))
        }
    }
}
