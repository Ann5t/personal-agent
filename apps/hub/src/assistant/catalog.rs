//! The model sees short, turn-local handles. Every read starts from this
//! immutable set and rechecks that the owner has not removed the original.
use super::{Outcome, definition};
use agent_domain::summary;
use agent_protocol::{Citation, Details, Document, Prompt};
use agent_providers::interaction::{Call, ToolResult};
use agent_storage::Store;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt::Write;

pub(super) fn definitions() -> Vec<Value> {
    vec![
        definition(
            "list_files",
            "列出本次对话和所在项目中可用的文件，包括早先发送的所有类型的附件。可按文件名筛选。按返回的编号读取。按文件名打开当前版，旧版请按编号选择。",
            json!({"pattern":{"type":"string","description":"名称包含的文字，空串表示全部"},"offset":{"type":"integer","minimum":0}}),
        ),
        definition(
            "read_file",
            "按需读取文件的原始字节、可读正文、图片或 PDF 原页。正文按 UTF-8 字节定位。继续时使用上次返回的下一位置。需要图片时使用 image，需要原页时使用 page，按页取文字用 page_text，首次索引之外的页也能读。仅当查找命中 preview_text 时用该模式读取预览文字。没有读取到的部分不能推测。",
            json!({"file":{"type":"string","description":"list_files 返回的编号或完整文件名"},
                "mode":{"type":"string","enum":["text","image","page","page_text","preview_text","hex"]},
                "start":{"type":"integer","minimum":0,"description":"字节位置从 0 开始，原件页码从 1 开始"},
                "length":{"type":"integer","minimum":1,"description":"本次读取的字节数，或连续页数"}}),
        ),
        #[cfg(not(target_os = "android"))]
        definition(
            "read_archive",
            "查看 ZIP、TAR、TAR.GZ 内文件，以及 Word、Excel、PowerPoint、EPUB、ODF 的嵌入图片和内部文件。先 list，再用编号读取文字、原图或字节。不得执行其中的内容。",
            json!({"file":{"type":"string","description":"外层文件的编号或完整文件名"},
                "mode":{"type":"string","enum":["list","text","image","hex"]},
                "entry":{"type":"integer","minimum":0,"description":"条目编号，列目录时用 0"},
                "start":{"type":"integer","minimum":0,"description":"目录起始编号或条目中的字节位置，首次用 0"},
                "length":{"type":"integer","minimum":1,"description":"列出的条目数或字节数"}}),
        ),
        definition(
            "find_in_files",
            "搜索文件正文。范围包含当前对话的附件和当前项目资料。ZIP、TAR 内按文件逐项查找正文。结果附条目编号供 read_archive 使用。按片段和位置继续读取原件。",
            json!({"file":{"type":"string","description":"文件编号或完整文件名，空串表示在所有可见文件中查找"},
                "query":{"type":"string","description":"需要匹配的原文，纯文字"},
                "offset":{"type":"integer","minimum":0,"description":"从指定字节位置开始"}}),
        ),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    pattern: String,
    offset: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    file: String,
    mode: String,
    start: usize,
    length: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    file: String,
    query: String,
    offset: usize,
}

#[cfg(not(target_os = "android"))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    file: String,
    entry: usize,
    mode: String,
    start: usize,
    length: usize,
}

#[cfg(not(target_os = "android"))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Media {
    file: String,
    mode: String,
    second: u32,
    duration: u32,
}

#[derive(Clone)]
pub(super) struct Catalog {
    scope: Option<(String, String, String)>,
    db: Store,
    files: Vec<Document>,
    images: bool,
}
fn index(i: usize) -> String {
    format!("file_{}", i + 1)
}

impl Catalog {
    pub fn open(
        db: &Store,
        space: &str,
        images: bool,
        details: &Details,
        before: i64,
        prompt: &agent_protocol::Prompt,
        service: &str,
    ) -> Result<Self> {
        let focused_only = prompt.focused_only;
        let mut files = db.files(Some(space))?;
        let scope = if let Some(project) = &prompt.shared_project {
            ensure!(
                db.shares_with(space, project, service)?,
                "项目范围已经变化。"
            );
            if !focused_only {
                files.extend(db.files(Some(project))?.into_iter().filter(|d| d.shared));
            }
            Some((space.to_owned(), project.clone(), service.to_owned()))
        } else {
            None
        };
        files.retain(|d| d.updated <= before && !focused_only);
        // The exact version explicitly cited earlier must remain addressable
        // even after a newer version becomes current.
        for c in details.citations.iter().chain(&prompt.returned_files) {
            if !c.id.is_empty()
                && c.url.is_empty()
                && !files.iter().any(|f| f.id == c.id && f.version == c.version)
                && let Ok(d) = db.document_header(&c.id, c.version)
                && (d.space == space
                    || d.shared && prompt.shared_project.as_ref() == Some(&d.space))
            {
                files.push(d)
            }
        }
        Ok(Self {
            db: db.clone(),
            scope,
            files,
            images,
        })
    }
    // Resolve an actual historical attachment, never a model-supplied id.
    pub fn historical(&mut self, space: &str, id: &str, version: i64) -> Option<String> {
        let d = self.db.document_header(id, version).ok()?;
        if d.space != space {
            return None;
        }
        let i = self
            .files
            .iter()
            .position(|x| x.id == id && x.version == version)
            .unwrap_or_else(|| {
                let i = self.files.len();
                self.files.push(d.clone());
                i
            });
        Some(format!("{} · {} · 第 {} 版", index(i), d.name, d.version))
    }
    #[cfg(not(target_os = "android"))]
    pub fn accepts_images(&self) -> bool {
        self.images
    }
    #[cfg(not(target_os = "android"))]
    pub fn media_tool(&self) -> Option<Value> {
        let available = self
            .files
            .iter()
            .any(|d| d.mime.starts_with("audio/") || d.mime.starts_with("video/"));
        if !available {
            return None;
        }
        let codec = agent_runner::media::Decoder::discover()?;
        let mut modes = vec!["info", "subtitles"];
        if self.images {
            modes.push("frame")
        }
        if codec.speech() {
            modes.push("transcribe")
        }
        Some(definition(
            "read_media",
            "在本地读取音视频。info 查时长和轨道，frame 看指定秒处的一帧，subtitles 读内嵌字幕，transcribe 本机语音转写。只使用枚举中可用的方式。转写可能出错，单帧不能代表整段。",
            json!({
               "file":{"type":"string","description":"文件编号或全名"},
               "mode":{"type":"string","enum":modes},
               "second":{"type":"integer","minimum":0,"description":"从第几秒开始，info 用 0"},
               "duration":{"type":"integer","minimum":1,"maximum":60,"description":"连续秒数，info 和 frame 用 1"}
            }),
        ))
    }
    #[cfg(not(target_os = "android"))]
    async fn media(&self, r: Media) -> Result<Outcome> {
        static PERMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let doc = self.resolve(&r.file)?;
        ensure!(
            doc.mime.starts_with("audio/") || doc.mime.starts_with("video/"),
            "请选择音频或视频。"
        );
        ensure!(
            r.mode != "frame" || self.images && doc.mime.starts_with("video/"),
            "此处不能读视频画面。"
        );
        let (db, id, version) = (self.db.clone(), doc.id.clone(), doc.version);
        let _permit = PERMIT.acquire().await?;
        let codec = agent_runner::media::Decoder::discover().context("本机未配置媒体解码器。")?;
        let mode = r.mode.clone();
        let result = tokio::task::spawn_blocking(move || {
            codec.read(db.original(&id, version)?, &mode, r.second, r.duration)
        })
        .await?
        .context("未读到对应的媒体内容。请核对时长、轨道与本机解码能力。")?;
        ensure!(self.still_visible(doc), "该文件已移除。");
        let mut c = doc.citation();
        let label = match r.mode.as_str() {
            "frame" => "视频画面",
            "transcribe" => "自动转写（可能有误）",
            "subtitles" => "内嵌字幕",
            _ => "媒体信息",
        };
        let range = match r.mode.as_str() {
            "info" => String::new(),
            "frame" => format!(" · 第 {} 秒", r.second),
            _ => format!(" · 从第 {} 秒开始，最多 {} 秒", r.second, r.duration),
        };
        if r.mode != "info" {
            c.second = Some(r.second)
        }
        let mut out = Outcome::text(
            format!("{} · {label}{range}", doc.name),
            format!("{} · {label}{range}\n", doc.name),
        );
        match result {
            agent_runner::media::Readout::Frame(bytes) => {
                out.result.images.push(("image/jpeg".into(), bytes))
            }
            agent_runner::media::Readout::Text(text) => {
                out.result.text.extend(text.chars().take(16000))
            }
        }
        c.excerpt = summary(&out.result.text, 140);
        out.sources.push(c);
        Ok(out)
    }
    pub(in crate::assistant) fn store(&self) -> Store {
        self.db.clone()
    }
    pub fn has_archive(&self) -> bool {
        self.files
            .iter()
            .any(|f| f.mime == "application/zip" && f.name.to_ascii_lowercase().ends_with(".zip"))
    }
    pub fn available(&self) -> bool {
        !self.files.is_empty()
    }
    pub fn scope_active(&self) -> bool {
        self.scope.as_ref().is_none_or(|(chat, project, service)| {
            self.db.shares_with(chat, project, service).unwrap_or(false)
        })
    }
    fn still_visible(&self, d: &Document) -> bool {
        self.db
            .document_header(&d.id, d.version)
            .is_ok_and(|current| {
                current.space == d.space
                    && current.digest == d.digest
                    && self.scope.as_ref().is_none_or(|(_, p, _)| {
                        p != &d.space || current.shared && self.scope_active()
                    })
            })
    }
    pub(super) fn resolve(&self, key: &str) -> Result<&Document> {
        let by_handle = key
            .strip_prefix("file_")
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1))
            .filter(|i| index(*i) == key)
            .and_then(|i| self.files.get(i));
        let doc = if let Some(d) = by_handle {
            d
        } else {
            let mut matches = self
                .files
                .iter()
                .filter(|f| f.name.eq_ignore_ascii_case(key));
            let first = matches
                .next()
                .context("未找到文件。请先使用 list_files 核对文件编号。")?;
            // Current revisions precede pinned historical revisions. A repeated
            // version of the same object is not a second file of the same name.
            ensure!(
                matches.all(|f| f.id == first.id),
                "有同名文件，请按编号选择。"
            );
            first
        };
        ensure!(self.still_visible(doc), "资料已移除或不可用，停止读取。");
        Ok(doc)
    }
    pub(super) fn working_text(&self, d: &Document) -> Result<String> {
        let bytes = self
            .db
            .document_part(&d.id, d.version, 0, d.size as usize)?;
        ensure!(
            bytes.len() as i64 == d.size && !bytes.contains(&0),
            "文件内容不完整或包含二进制数据，不能按文本编辑。"
        );
        String::from_utf8(bytes).context("此文件要保留原编码，请单独制作文本副本。")
    }
    pub fn can_reuse(&self, c: &Citation) -> bool {
        if c.id.is_empty() || !c.url.is_empty() {
            return true;
        }
        self.files
            .iter()
            .any(|d| d.id == c.id && d.version == c.version && self.still_visible(d))
    }
    pub(super) async fn run(&self, c: &Call) -> Result<Outcome> {
        match c.name.as_str() {
            "list_files" => self.list(serde_json::from_str(&c.arguments)?),
            "find_in_files" => {
                let spec: Find = serde_json::from_str(&c.arguments)?;
                let source = self.clone();
                tokio::task::spawn_blocking(move || source.find(spec)).await?
            }
            #[cfg(not(target_os = "android"))]
            "read_media" => self.media(serde_json::from_str(&c.arguments)?).await,
            #[cfg(not(target_os = "android"))]
            "read_archive" => self.member(serde_json::from_str(&c.arguments)?).await,
            "read_file" => self.read(serde_json::from_str(&c.arguments)?).await,
            _ => bail!("工具不可用。"),
        }
    }
    #[cfg(not(target_os = "android"))]
    async fn member(&self, a: Archive) -> Result<Outcome> {
        static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let d = self.resolve(&a.file)?;
        ensure!(a.mode != "image" || self.images, "这个模型没有图像输入。");
        let (id, db, version) = (d.id.clone(), self.db.clone(), d.version);
        let permit = READERS.acquire().await?;
        let (text, image) = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let file = db.original(&id, version)?;
            agent_runner::paper::member(file, &a.mode, a.entry, a.start, a.length)
        })
        .await?
        .context("无法打开该条目。请核对编号和格式，受保护的内容无法读取。")?;
        ensure!(self.still_visible(d), "文件已移除。");
        let mut cite = d.citation();
        cite.excerpt = summary(&text, 120);
        let mut outcome = Outcome::text(
            format!("已查阅 {} 内的文件", d.name),
            format!("{} · 第 {version} 版\n{text}", d.name),
        );
        if let Some(bytes) = image {
            outcome.result.images.push(("image/jpeg".into(), bytes));
        }
        outcome.sources.push(cite);
        Ok(outcome)
    }
    fn list(&self, q: List) -> Result<Outcome> {
        ensure!(q.pattern.chars().count() <= 255, "文件名过长。");
        let pattern = q.pattern.to_lowercase();
        let mut out = String::new();
        let mut count = 0;
        for (i, d) in self.files.iter().enumerate().skip(q.offset) {
            if !d.name.to_lowercase().contains(&pattern) || !self.still_visible(d) {
                continue;
            }
            if count >= 80 || out.len() > 12000 {
                writeln!(out, "更多文件从 offset={i} 继续。")?;
                break;
            }
            writeln!(
                out,
                "{} · {} · 第 {} 版 · {} · {} 字节 · {}",
                index(i),
                d.name,
                d.version,
                d.mime,
                d.size,
                if d.shared {
                    "项目资料"
                } else {
                    "对话文件"
                }
            )?;
            count += 1;
        }
        if out.is_empty() {
            out = "未找到对应文件。".to_owned()
        }
        Ok(Outcome::text(format!("找到 {count} 份文件"), out))
    }
    fn find(&self, q: Find) -> Result<Outcome> {
        let search = crate::inspect::Search::literal(&q.query)?;
        let mut out = String::new();
        let mut sources = vec![];
        let selected = if q.file.is_empty() {
            None
        } else {
            Some(self.resolve(&q.file)?)
        };
        let mut seen = 0;
        for (i, d) in self.files.iter().enumerate() {
            if selected.is_some_and(|f| d.id != f.id || d.version != f.version)
                || !self.still_visible(d)
            {
                continue;
            }
            if !d.mime.starts_with("text/")
                && d.mime != "application/pdf"
                && !crate::inspect::archive_type(d)
                && d.summary.is_empty()
            {
                continue;
            }
            let page = match search.run(
                &self.db,
                d,
                q.offset,
                12 - sources.len(),
                32 * 1024 * 1024 - seen,
            ) {
                Ok(v) => v,
                Err(_) if selected.is_none() => {
                    writeln!(out, "{} 有部分内容未读到。", index(i))?;
                    continue;
                }
                Err(err) => return Err(err),
            };
            ensure!(self.still_visible(d), "文件在查找时已被移除。");
            seen += page.scanned;
            for hit in page.hits {
                let mut source = d.citation();
                source.page = hit.page;
                source.excerpt = hit.sample.clone();
                let label = if let Some(member) = hit.entry {
                    source.excerpt = format!("{} · {}", member.name, source.excerpt);
                    format!(
                        "内部文件 {} · read_archive entry={} ",
                        member.name, member.id
                    )
                } else if page.preview {
                    format!(
                        "预览文字 第{}页，可用 page 核对原图。preview_text ",
                        source.page.unwrap_or(1)
                    )
                } else {
                    source.page.map(|n| format!("第{n}页 ")).unwrap_or_default()
                };
                writeln!(
                    out,
                    "{} {} {label}位置 {} · {}",
                    index(i),
                    d.name,
                    hit.offset,
                    hit.sample
                )?;
                sources.push(source);
            }
            if page.skipped > 0 {
                writeln!(
                    out,
                    "{} 有 {} 项没有可读正文或需单独查看。",
                    index(i),
                    page.skipped
                )?;
            }
            if let Some(cursor) = page.next {
                writeln!(out, "检索未完。在 {} 从 offset={cursor} 继续。", index(i))?;
                break;
            }
            if seen >= 32 * 1024 * 1024 || sources.len() >= 12 {
                if selected.is_none() && i + 1 < self.files.len() {
                    writeln!(
                        out,
                        "已查到 {}。下一份是 {}，从 offset=0 继续。",
                        index(i),
                        index(i + 1)
                    )?;
                }
                break;
            }
        }
        if out.is_empty() {
            out = "在可读取的文字中没找到。扫描页、图片和二进制内容需要单独查看。".into()
        }
        let mut result = Outcome::text(format!("原文检索 · {} 处匹配", sources.len()), out);
        result.sources = sources;
        Ok(result)
    }
    async fn read(&self, q: Read) -> Result<Outcome> {
        let d = self.resolve(&q.file)?;
        ensure!(q.length > 0, "请指定读取长度。");
        let mut source = d.citation();
        let label = format!("{} · 第 {} 版", d.name, d.version);
        let mut result = ToolResult::default();
        match q.mode.as_str() {
            "text" | "preview_text" => {
                let catalog = self.clone();
                let doc = d.clone();
                let preview = q.mode == "preview_text";
                let data = tokio::task::spawn_blocking(move || {
                    let read = if preview {
                        crate::inspect::preview_text
                    } else {
                        crate::inspect::text
                    };
                    read(&catalog.db, &doc, q.start, q.length.min(32000))
                })
                .await??;
                ensure!(
                    !data.text.is_empty(),
                    "此处没有可读正文。可查看原页、原图或原始字节。"
                );
                source.page = data.first_page;
                source.excerpt = summary(&data.text, 120);
                let next = if data.more {
                    format!("下一位置 {}", data.next)
                } else if data.excerpt {
                    "可提取正文结束，不代表原件全部内容。".to_owned()
                } else {
                    "原文结束".to_owned()
                };
                result.text = format!("{label} · 位置 {} · {next}\n{}", data.offset, data.text);
            }
            "hex" => {
                ensure!(q.start < d.size as usize, "超出原始文件范围。");
                let bytes =
                    self.db
                        .document_part(&d.id, d.version, q.start as i64, q.length.min(4096))?;
                result.text = format!("{label} · 原件 {} 字节 · 位置 {}\n", d.size, q.start);
                for b in bytes {
                    write!(result.text, "{b:02x} ")?
                }
            }
            #[cfg(not(target_os = "android"))]
            "page_text" | "page"
                if d.mime == "application/pdf" && (q.mode == "page_text" || !self.images) =>
            {
                let start = q.start.max(1);
                let count = q.length.min(12);
                let db = self.db.clone();
                let doc = d.clone();
                let piece = tokio::task::spawn_blocking(move || {
                    agent_runner::paper::pdf_window(
                        db.original(&doc.id, doc.version)?,
                        start,
                        count,
                        0,
                        32000,
                    )
                })
                .await?
                .context("页码超出范围，或原件损坏或加密。")?;
                ensure!(
                    !piece.text.trim().is_empty(),
                    "原件共 {} 页。指定页面没有可提取文字，需要能看图的模型查看原页。",
                    piece.pages
                );
                source.page = Some(start);
                source.excerpt = summary(&piece.text, 120);
                let mut content = format!(
                    "{label} · 原件共 {} 页，以下是文字层，未读取图像。",
                    piece.pages
                );
                for (i, part) in piece.text.split('\x0c').enumerate() {
                    writeln!(content, "\n第 {} 页\n{}", start + i, part)?;
                }
                if piece.more {
                    content.push_str("\n本段未完，请按单页或更小范围继续读取。");
                }
                result.text = content;
            }
            "image" | "page" if self.images && agent_domain::formats::original_photo(d) => {
                let (db, doc) = (self.db.clone(), d.clone());
                let original =
                    tokio::task::spawn_blocking(move || db.content(&doc.id, Some(doc.version)))
                        .await??;
                ensure!(
                    !original.chunked && !original.data.is_empty(),
                    "未能读取原图。"
                );
                result.text = format!("{label} · 本次读取了原图。");
                result.images.push((d.mime.clone(), original.data));
            }
            "image" | "page" => {
                ensure!(
                    self.images,
                    "本次模型不支持看图。可以读取可提取的文字，不能推断图像。"
                );
                let pdf = d.mime == "application/pdf";
                ensure!(
                    pdf || d.mime.starts_with("image/"),
                    "请用 text 或 hex 读取此文件。"
                );
                let pages = if pdf {
                    let start = q.start.max(1);
                    ensure!(start <= 10_000_000, "页码超出范围。");
                    source.page = Some(start);
                    (start..start + q.length.min(4)).collect()
                } else {
                    vec![0]
                };
                let mut prompt = Prompt {
                    references: vec![(source, String::new())],
                    visuals: vec![(0, pages)],
                    ..Default::default()
                };
                let mut details = Details::default();
                crate::visual::prepare(&self.db, &mut prompt, &mut details).await;
                let (citation, description) =
                    prompt.references.pop().context("读取没有返回结果。")?;
                ensure!(!prompt.images.is_empty(), "{}", description);
                source = citation;
                result.text = format!("{label} · {description}");
                result.images = prompt.images;
            }
            _ => bail!("请选择 text、page_text、image、page 或 hex。"),
        }
        ensure!(self.still_visible(d), "文件在读取时已被移除。");
        Ok(Outcome {
            label: format!("已读 {}", d.name),
            result,
            sources: vec![source],
            recalled: vec![],
        })
    }
}
