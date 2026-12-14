//! One reader for human previews and agent calls. Decompression and
//! parsing operate on a disposable, version-pinned file, never a project path.
use agent_domain::Invalid;
use agent_protocol::Document;
use agent_storage::Store;
use anyhow::{Result, ensure};
use serde_json::Value;
#[cfg(not(target_os = "android"))]
use serde_json::json;

#[derive(serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Folder,
    MediaStatus,
    Transcribe {
        second: u32,
    },
    Text {
        start: usize,
    },
    Find {
        query: String,
        start: usize,
    },
    Index {
        start: usize,
    },
    Entries {
        start: usize,
    },
    Member {
        entry: usize,
        start: usize,
        format: Format,
    },
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Text,
    Image,
    Hex,
}

pub fn read(db: &Store, id: &str, version: i64, request: Request) -> Result<Value> {
    let doc = db.document_header(id, version)?;
    let res = match request {
        #[cfg(not(target_os = "android"))]
        Request::Folder => {
            ensure!(
                doc.mime == "application/zip",
                Invalid("请选择 ZIP 工作副本。")
            );
            let entries = agent_runner::bundle::open(db.original(id, version)?)
                .map_err(|_| Invalid("此目录较大、加密或有特殊路径。仍可打开原件逐项查看。"))?;
            Value::Array(entries.into_iter().map(|(name,e)|json!({"name":name,"id":e.index,"size":e.data.len(),"digest":agent_domain::digest(&e.data),"directory":e.directory,"executable":e.executable})).collect())
        }
        #[cfg(target_os = "android")]
        Request::Folder => anyhow::bail!(Invalid("请先连接主设备。")),
        #[cfg(not(target_os = "android"))]
        Request::MediaStatus => {
            let codec = agent_runner::media::Decoder::discover();
            json!({"enabled":codec.is_some(),"speech":codec.is_some_and(|s|s.speech())})
        }
        #[cfg(not(target_os = "android"))]
        Request::Transcribe { second } => {
            ensure!(
                doc.mime.starts_with("audio/") || doc.mime.starts_with("video/"),
                Invalid("请选择音频或视频。")
            );
            let decoder = agent_runner::media::Decoder::discover()
                .ok_or(Invalid("主设备没有配置媒体解码器。"))?;
            ensure!(decoder.speech(), Invalid("主设备没有配置语音识别。"));
            match decoder
                .read(db.original(id, version)?, "transcribe", second, 30)
                .map_err(|_| Invalid("这段没有识别出语音，请检查音轨或本机的转写组件。"))?
            {
                agent_runner::media::Readout::Text(text) => Value::String(text),
                _ => anyhow::bail!(Invalid("没有识别到语音。")),
            }
        }
        #[cfg(target_os = "android")]
        Request::MediaStatus | Request::Transcribe { .. } => {
            anyhow::bail!(Invalid("请先连接主设备。"))
        }
        Request::Find { query, start } => {
            let search = Search::literal(&query)?;
            serde_json::to_value(
                search
                    .run(db, &doc, start, 12, 4 * 1024 * 1024)
                    .map_err(|_| Invalid("这部分正文无法读取，可以下载原件查看。"))?,
            )?
        }
        Request::Text { start } => serde_json::to_value(
            text(db, &doc, start, 30000)
                .map_err(|_| Invalid("未能读取这段正文，请确认格式或下载原件。"))?,
        )?,
        Request::Index { start } => member(db, &doc, "entries", 0, start, 1000)?,
        Request::Entries { start } => member(db, &doc, "entries", 0, start, 50)?,
        Request::Member {
            entry,
            start,
            format,
        } => member(
            db,
            &doc,
            match format {
                Format::Text => "view",
                Format::Image => "image",
                Format::Hex => "hex",
            },
            entry,
            start,
            20000,
        )?,
    };
    ensure!(
        db.document_header(id, version)?.digest == doc.digest,
        Invalid("文件已变更。")
    );
    Ok(res)
}
#[cfg(target_os = "android")]
fn member(_: &Store, _: &Document, _: &str, _: usize, _: usize, _: usize) -> Result<Value> {
    anyhow::bail!(Invalid("请先连接主设备。"))
}
#[cfg(not(target_os = "android"))]
fn member(
    db: &Store,
    d: &Document,
    mode: &str,
    entry: usize,
    start: usize,
    size: usize,
) -> Result<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let f = db.original(&d.id, d.version)?;
    let (text, image) = agent_runner::paper::member(f, mode, entry, start, size)
        .map_err(|_| Invalid("未能读取这项内容。请检查格式，或下载原件后打开。"))?;
    if let Some(bytes) = image {
        Ok(json!({"image":STANDARD.encode(bytes)}))
    } else if mode == "hex" {
        Ok(json!({"text":text}))
    } else {
        Ok(serde_json::from_str(&text)?)
    }
}
#[cfg(not(target_os = "android"))]
mod archive;
mod encoded;
mod reader;
use reader::Reader;
pub(crate) use reader::{preview_text, text};

pub(crate) fn archive_type(d: &Document) -> bool {
    let lower = d.name.to_ascii_lowercase();
    matches!(d.mime.as_str(), "application/zip" | "application/x-tar")
        || [".zip", ".tar", ".tgz", ".tar.gz"]
            .iter()
            .any(|s| lower.ends_with(s))
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub(crate) struct Entry {
    pub id: usize,
    pub name: String,
    pub size: u64,
}

#[derive(serde::Serialize)]
pub(crate) struct Match {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<Entry>,
    pub offset: usize,
    pub window: usize,
    pub next: usize,
    pub sample: String,
    pub matched: String,
    pub page: Option<usize>,
}
#[derive(serde::Serialize)]
pub(crate) struct Matches {
    pub hits: Vec<Match>,
    pub next: Option<usize>,
    pub scanned: usize,
    pub skipped: usize,
    pub preview: bool,
}

pub(crate) struct Search {
    needle: regex::Regex,
    overlap: usize,
}

impl Search {
    pub fn literal(term: &str) -> Result<Self> {
        let term = term.trim();
        let length = term.chars().count();
        ensure!(
            (1..=256).contains(&length),
            Invalid("请输入不超过 256 字的查找内容。")
        );
        let needle = regex::RegexBuilder::new(&regex::escape(term))
            .case_insensitive(true)
            .build()?;
        Ok(Self {
            needle,
            overlap: length * 4,
        })
    }

    /// Never copy the complete document to a browser or model. Page over
    /// decoded bytes, retaining enough overlap for a Unicode match spanning
    /// two reads, including variants of a different length after case folding.
    pub fn run(
        &self,
        db: &Store,
        d: &Document,
        start: usize,
        limit: usize,
        budget: usize,
    ) -> Result<Matches> {
        #[cfg(not(target_os = "android"))]
        if archive_type(d) {
            return self.archive(db, d, start, limit, budget);
        }
        let mut reader = Reader::new(db, d);
        // The index and native text layers can differ in whitespace and fonts.
        // Never use the continuation of one as a location in the other.
        const VIEW: usize = 1 << if usize::BITS == 64 { 51 } else { 30 };
        if d.mime == "application/pdf" && start >= VIEW {
            let mut page = self.scan(
                |at, size| reader.indexed(at, size),
                start - VIEW,
                limit,
                budget,
            )?;
            page.preview = true;
            page.next = page.next.map(|pos| VIEW + pos);
            return Ok(page);
        }
        let mut native = self.scan(
            |cursor, size| reader.chunk(cursor, size),
            start,
            limit,
            budget,
        )?;
        if reader.preview_layer() {
            native.preview = true;
            native.next = native.next.map(|pos| VIEW + pos);
            return Ok(native);
        }
        // Some fonts have a better text layer in the viewer. On a full
        // miss, try that layer too, never instead of the original.
        if d.mime == "application/pdf"
            && native.hits.is_empty()
            && native.next.is_none()
            && start == 0
            && !d.summary.is_empty()
            && native.scanned < budget
        {
            let mut alt = self.scan(
                |cursor, size| reader.indexed(cursor, size),
                start,
                limit,
                budget - native.scanned,
            )?;
            alt.scanned += native.scanned;
            alt.preview = true;
            alt.next = alt.next.map(|pos| VIEW + pos);
            if !alt.hits.is_empty() {
                return Ok(alt);
            }
        }
        Ok(native)
    }

    fn scan(
        &self,
        mut read: impl FnMut(usize, usize) -> Result<reader::Chunk>,
        start: usize,
        limit: usize,
        budget: usize,
    ) -> Result<Matches> {
        let mut result = Matches {
            hits: Vec::new(),
            next: Some(start),
            scanned: 0,
            skipped: 0,
            preview: false,
        };
        while let Some(cursor) = result.next {
            if result.scanned >= budget {
                break;
            }
            let part = read(cursor, 320 * 1024)?;
            let s = part.text.as_str();
            result.scanned += s.len();
            let stop = if part.more {
                s.floor_char_boundary(s.len().saturating_sub(self.overlap))
            } else {
                s.len()
            };
            ensure!(!part.more || stop > 0, "正文读取位置没有前进。");
            let mut next = part.offset + stop;
            for hit in self.needle.find_iter(s) {
                if hit.start() >= stop {
                    break;
                }
                let from = s.ceil_char_boundary(hit.start().saturating_sub(90));
                let to = s.floor_char_boundary((hit.end() + 120).min(s.len()));
                let page = part
                    .first_page
                    .map(|n| n + s[..hit.start()].matches('\x0c').count());
                let end = part.offset + hit.end();
                result.hits.push(Match {
                    entry: None,
                    offset: part.offset + hit.start(),
                    window: part.offset
                        + s[from..hit.start()]
                            .rfind(['\r', '\n'])
                            .map_or(from, |line| from + line + 1),
                    next: end,
                    sample: agent_domain::summary(&s[from..to], 180),
                    matched: hit.as_str().to_owned(),
                    page,
                });
                next = next.max(end);
                if result.hits.len() >= limit {
                    result.next = (part.more || end < part.next).then_some(end);
                    return Ok(result);
                }
            }
            result.next = part.more.then_some(next)
        }
        Ok(result)
    }
}
