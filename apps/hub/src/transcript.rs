//! Portable, human-readable export. Scope comes from the selected conversation,
//! never from a model-provided link, a parent, or an arbitrary file id.
use crate::App;
use agent_protocol::{Citation, Document, Phase, Role, Thread};
use anyhow::{Result, ensure};
use axum::{
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs::File,
    io::{Seek, Write},
    sync::Arc,
};
use zip::{ZipWriter, write::SimpleFileOptions};

pub(super) async fn export(
    State(app): State<Arc<App>>,
    Path((id, format)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    static CAPACITY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let Ok(_permit) = CAPACITY.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let zipped = match format.as_str() {
        "zip" | "materials" => true,
        "md" => false,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let result = if format == "materials" {
        materials(&app, &headers, &id).await
    } else {
        build(&app, &headers, &id, zipped).await
    };
    let Ok(file) = result else {
        return StatusCode::CONFLICT.into_response();
    };
    let Ok(stat) = file.metadata() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    Response::builder()
        .header(
            header::CONTENT_TYPE,
            if zipped {
                "application/zip"
            } else {
                "text/markdown; charset=utf-8"
            },
        )
        .header(header::CONTENT_DISPOSITION, "attachment")
        .header(header::CONTENT_LENGTH, stat.len())
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(
            tokio::fs::File::from_std(file),
        )))
        .expect("fixed headers")
}

fn safe_name(name: &str) -> String {
    name.chars()
        .rev()
        .take(65)
        .map(|ch| {
            if ch.is_alphanumeric() || "-_.".contains(ch) {
                ch
            } else {
                '_'
            }
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>()
        .trim_matches('.')
        .to_owned()
}

struct Bundle {
    zipped: bool,
    files: BTreeMap<(String, i64), String>,
    scope: BTreeSet<String>,
}
impl Bundle {
    fn label(&mut self, c: &Citation) -> String {
        let name = c.title.replace(['\r', '\n', '[', ']'], " ");
        let mut label = format!("{name} · 第 {} 版", c.version);
        if let Some(page) = c.page {
            label.push_str(&format!(" · 第 {page} 页"))
        }
        if !self.scope.contains(&c.id) {
            return format!("{label}（已移除）");
        }
        if !self.zipped {
            return label;
        }
        let i = self.files.len() + 1;
        let path = self
            .files
            .entry((c.id.clone(), c.version))
            .or_insert_with(|| format!("files/{i:04}-v{}-{}", c.version, safe_name(&c.title)));
        format!("[{label}](<{path}>)")
    }
}

async fn build(app: &Arc<App>, headers: &HeaderMap, id: &str, zipped: bool) -> Result<File> {
    let mut parts = vec![];
    let mut before = None;
    let mut bundle = Bundle {
        zipped,
        files: BTreeMap::new(),
        scope: BTreeSet::new(),
    };
    let mut title = String::new();
    let mut annex = String::new();
    loop {
        let page: Thread = serde_json::from_value(
            app.client_action(headers, json!({"op":"thread","id":id,"before":before}))
                .await?,
        )?;
        ensure!(page.space.id == id);
        if before.is_none() {
            title = page.space.title;
            bundle.scope = page
                .files
                .iter()
                .filter(|d| d.space == id)
                .map(|d| d.id.clone())
                .collect();
            let projects = page
                .files
                .iter()
                .filter(|d| d.shared && d.space == id)
                .collect::<Vec<&Document>>();
            if !projects.is_empty() {
                annex.push_str("\n## 项目资料\n\n");
                for d in projects {
                    writeln!(annex, "- {}", bundle.label(&d.citation()))?;
                }
            }
        }
        let cursor = page.messages.first().map(|m| m.id.clone());
        let mut page_text = String::new();
        for m in page.messages {
            ensure!(m.space == id);
            let who = if m.role == Role::User {
                "我"
            } else {
                "助手"
            };
            let suffix = match m.phase {
                Phase::Complete => "",
                Phase::Failed => "（失败）",
                Phase::Stopped => "（已停止）",
                Phase::Interrupted => "（已中断）",
                _ => "（进行中）",
            };
            writeln!(page_text, "\n## {who}{suffix}\n")?;
            if !m.details.quote.is_empty() {
                for line in m.details.quote.lines() {
                    writeln!(page_text, "> {line}")?;
                }
                page_text.push('\n');
            }
            if !m.body.is_empty() {
                writeln!(page_text, "{}\n", m.body)?;
            }
            for f in &m.details.files {
                writeln!(page_text, "- 附件　{}", bundle.label(f))?;
            }
            for c in &m.details.citations {
                if !c.url.is_empty() {
                    if let Ok(link) = url::Url::parse(&c.url)
                        && matches!(link.scheme(), "http" | "https")
                        && link.username().is_empty()
                        && link.password().is_none()
                    {
                        writeln!(
                            page_text,
                            "- 来源　{} <{}>",
                            c.title.replace(['\r', '\n'], " "),
                            link
                        )?;
                    }
                } else if !c.id.is_empty() {
                    writeln!(page_text, "- 参考　{}", bundle.label(c))?;
                }
            }
            for r in page.runs.iter().filter(|r| r.ticket.message == m.id) {
                writeln!(
                    page_text,
                    "\n**{} · {}**\n",
                    r.ticket.proposal.title, r.ticket.proposal.target.name
                )?;
                for line in r.output.lines() {
                    writeln!(page_text, "    {line}")?;
                }
                if !r.note.is_empty() {
                    writeln!(page_text, "\n{}", r.note)?;
                }
                for f in &r.files {
                    writeln!(page_text, "- 回传文件　{}", bundle.label(f))?;
                }
                if let Some(readout) = &r.readout
                    && !readout.body.is_empty()
                {
                    writeln!(page_text, "\n**结果解读**\n\n{}", readout.body)?;
                }
            }
        }
        parts.push(page_text);
        if !page.has_earlier {
            break;
        }
        ensure!(cursor.is_some() && cursor != before);
        before = cursor;
    }
    let mut text = format!("# {title}\n");
    for s in parts.into_iter().rev() {
        text.push_str(&s)
    }
    text.push_str(&annex);

    let mut file = if zipped {
        zip_files(app, headers, bundle.files, Some(text)).await?
    } else {
        let mut file = app.db.spool()?;
        file.write_all(text.as_bytes())?;
        file
    };
    app.ensure_workspace(headers).await?;
    file.rewind()?;
    Ok(file)
}

type Paths = BTreeMap<(String, i64), String>;

// Take only currently shared revisions, never raw messages, drafts, removed
// versions, or unrelated chat files. A membership change while copying must
// not leave behind an apparently successful stale archive.
async fn current_files(app: &Arc<App>, headers: &HeaderMap, id: &str) -> Result<Paths> {
    let mut docs: Vec<Document> = serde_json::from_value(
        app.client_action(headers, json!({"op":"files","space":id}))
            .await?,
    )?;
    docs.retain(|d| d.space == id && d.shared);
    docs.sort_by(|a, b| a.id.cmp(&b.id));
    ensure!(!docs.is_empty());
    let mut taken = BTreeSet::new();
    let mut files = Paths::new();
    for (i, d) in docs.into_iter().enumerate() {
        let mut leaf = d.name;
        if leaf.contains('/')
            || !agent_domain::workfiles::portable(&leaf)
            || !taken.insert(leaf.to_lowercase())
        {
            let suffix = safe_name(&leaf);
            let mut n = 1;
            loop {
                leaf = format!("{}-{n}-{suffix}", i + 1);
                if taken.insert(leaf.to_lowercase()) {
                    break;
                }
                n += 1;
            }
        }
        ensure!(agent_domain::workfiles::portable(&leaf) && !leaf.contains('/'));
        files.insert((d.id, d.version), leaf);
    }
    Ok(files)
}

async fn materials(app: &Arc<App>, headers: &HeaderMap, id: &str) -> Result<File> {
    let selection = current_files(app, headers, id).await?;
    let mut file = zip_files(app, headers, selection.clone(), None).await?;
    ensure!(selection == current_files(app, headers, id).await?);
    app.ensure_workspace(headers).await?;
    file.rewind()?;
    Ok(file)
}

async fn zip_files(
    app: &Arc<App>,
    headers: &HeaderMap,
    files: Paths,
    transcript: Option<String>,
) -> Result<File> {
    let mut writer = ZipWriter::new(app.db.spool()?);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    if let Some(text) = transcript {
        writer.start_file(
            "对话.md",
            options.large_file(text.len() >= u32::MAX as usize),
        )?;
        writer.write_all(text.as_bytes())?;
    }
    for ((id, version), path) in files {
        let source = app.download(headers, id, version).await?;
        writer.start_file(path, options.large_file(source.size >= u32::MAX as i64))?;
        let mut at = 0;
        while at < source.size {
            let len = (source.size - at).min(agent_protocol::FILE_PART_BYTES as i64) as usize;
            let chunk = source.read(at, len).await?;
            ensure!(chunk.len() == len);
            writer = tokio::task::spawn_blocking(move || {
                writer.write_all(&chunk)?;
                Ok::<_, anyhow::Error>(writer)
            })
            .await??;
            at += len as i64;
        }
    }

    Ok(writer.finish()?)
}
