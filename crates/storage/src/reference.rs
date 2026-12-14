//! Resolve a follow-up against a real file in this conversation. A remembered
//! citation is a pointer, never a new grant or a substitute for the original.
mod followup;
pub(crate) mod library;
mod ordinal;
use crate::{decode, documents};
use agent_protocol::{Citation, Document};
use anyhow::Result;
use rusqlite::Connection;

fn any(q: &str, options: &[&str]) -> bool {
    options.iter().any(|key| q.contains(key))
}

pub(crate) fn mentions_material(q: &str) -> bool {
    let q = q.to_lowercase();
    any(
        &q,
        &[
            "文件",
            "附件",
            "原件",
            "这份",
            "资料",
            "原文",
            "我发的",
            "上传",
            "看不到",
            "上次发",
            "我传",
            "发给你",
            "发过的",
            "上面发",
            "那份",
            "attachment",
            "the file",
            "uploaded",
        ],
    ) || agent_domain::wants_passage(&q)
        || matches_type(&q).is_some()
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Picture,
    Page,
    Sheet,
    Slides,
    Text,
    Code,
    Archive,
    Sound,
    Video,
}

fn kind(name: &str, mime: &str) -> Option<Kind> {
    use Kind::*;
    if mime.starts_with("image/") {
        return Some(Picture);
    }
    if mime.starts_with("video/") {
        return Some(Video);
    }
    if mime.starts_with("audio/") {
        return Some(Sound);
    }
    if mime == "application/pdf" {
        return Some(Page);
    }
    match name.rsplit('.').next()?.to_ascii_lowercase().as_str() {
        "csv" | "tsv" | "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" | "numbers" | "dbf" => Some(Sheet),
        "key" | "odp" | "ppt" | "pptx" | "ppsx" | "pptm" => Some(Slides),
        "md" | "txt" | "rtf" | "doc" | "docx" | "docm" | "pages" | "odt" | "epub" | "tex" => {
            Some(Text)
        }
        "zip" | "tar" | "tgz" | "gz" | "bz2" | "rar" | "xz" | "7z" => Some(Archive),
        "mp4" | "mkv" | "webm" | "mov" | "avi" => Some(Video),
        "wav" | "mp3" | "flac" | "m4a" | "aac" | "opus" | "ogg" => Some(Sound),
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "tif" | "tiff" | "svg" | "heic" | "bmp"
        | "avif" => Some(Picture),
        "pdf" => Some(Page),
        _ if mime.starts_with("text/") => Some(Code),
        _ => None,
    }
}
fn matches_type(q: &str) -> Option<Kind> {
    use Kind::*;
    if ordinal::photos(q)
        || any(
            q,
            &[
                "照片",
                "相片",
                "拍的",
                "拍了",
                "这张",
                "那张",
                "上一张",
                "两张",
                "张图",
                "截图",
                "图片",
                "图里",
                "图中",
                "图上",
                "这幅图",
                "相机拍",
                "画面里",
                "photo",
                "picture",
                "image",
                "screenshot",
            ],
        )
    {
        return Some(Picture);
    }
    if any(
        q,
        &[
            "表格",
            "工作表",
            "excel",
            "csv",
            "第几行",
            "第三列",
            "spreadsheet",
            "worksheet",
        ],
    ) {
        return Some(Sheet);
    }
    if any(q, &["幻灯片", "ppt", "演示稿", "slides", "presentation"]) {
        return Some(Slides);
    }
    if any(
        q,
        &[
            "word",
            "docx",
            "文稿",
            "文章",
            "电子书",
            "笔记文件",
            "tex 源",
        ],
    ) {
        return Some(Text);
    }
    if any(q, &["压缩包", "归档文件", "zip", "archive"]) {
        return Some(Archive);
    }
    if any(
        q,
        &[
            "程序文件",
            "脚本",
            "源码",
            "源代码",
            "上传的代码",
            "source code",
        ],
    ) {
        return Some(Code);
    }
    if any(q, &["录音", "音频", "音乐", "audio"]) {
        return Some(Sound);
    }
    if any(q, &["视频", "录像", "video"]) {
        return Some(Video);
    }
    if any(
        q,
        &[
            "pdf",
            "教材",
            "这本书",
            "书中",
            "书里",
            "扫描件",
            "讲义",
            "这一页",
            "这页",
            "下一页",
            "上一页",
            "前一页",
            "后一页",
            "插图",
            "this page",
            "previous page",
            "next page",
        ],
    ) || !agent_domain::page_requests(q).is_empty()
    {
        return Some(Page);
    }
    None
}

pub(crate) fn wants_project(q: &str) -> bool {
    let q = q.to_lowercase();
    !exclude_project(&q)
        && any(
            &q,
            &[
                "项目资料",
                "项目文件",
                "参考资料",
                "项目笔记",
                "之前的决定",
                "之前定的",
                "上次定的",
                "之前的笔记",
                "我的笔记",
                "教材",
                "课本",
                "参考项目",
                "书中",
                "书里",
                "project files",
            ],
        )
}
pub(crate) fn may_suggest(q: &str) -> bool {
    !followup::creation(&q.to_lowercase())
}

pub(crate) fn exclude_project(q: &str) -> bool {
    let q = q.to_lowercase();
    followup::negative(&q)
        || any(
            &q,
            &[
                "不要参考",
                "别参考",
                "不用参考",
                "不参考",
                "不要看",
                "不用看",
                "只看",
                "只用",
                "只根据",
                "只需看",
                "忽略项目",
                "跳过项目",
                "不要再提",
                "和项目无关",
                "不要用项目",
                "只按",
                "别用项目",
                "仅依据",
                "只分析",
                "别再看",
                "跟项目无关",
                "不是pdf",
                "不是 pdf",
                "忽略 pdf",
                "不看 pdf",
                "不要看 pdf",
                "别再提",
                "不看pdf",
                "不用pdf",
                "不要pdf",
                "忽略pdf",
                "不管pdf",
                "跟pdf无关",
                "ignore the",
                "only use",
                "without the",
            ],
        )
}
pub(crate) fn accepts(q: &str, name: &str, mime: &str) -> bool {
    let lower = q.to_lowercase();
    let category = matches_type(&lower);
    let next = kind(name, mime);
    category.is_none()
        || category == next
        || lower.contains(&name.to_lowercase())
        || (!exclude_project(&lower)
            && next == Some(Kind::Page)
            && any(&lower, &["pdf", "教材", "课本", "原书", "第几页"]))
        || (!exclude_project(&lower)
            && next == Some(Kind::Text)
            && any(&lower, &["教材", "原书", "书里", "书中"]))
}

pub(crate) struct Focus {
    pub files: Vec<(Document, Option<usize>)>,
    pub targeted: bool,
    pub missing: bool,
}

pub(crate) fn focus(
    db: &Connection,
    space: &str,
    question: &str,
    parent: Option<&str>,
    has_current: bool,
    online: bool,
    before: i64,
) -> Result<Focus> {
    let mut focus = Focus {
        files: vec![],
        targeted: false,
        missing: false,
    };
    let q = question.to_lowercase();
    let prompt = q.as_str();
    let previous = any(
        prompt,
        &[
            "上一张",
            "上次发的",
            "上一份",
            "之前上传",
            "之前发",
            "之前传",
            "之前那",
            "原来传",
            "earlier",
            "previous file",
        ],
    );
    let uploads = any(
        prompt,
        &[
            "我传",
            "我上传",
            "我发的",
            "我发过",
            "我发给",
            "我之前传",
            "我之前发",
            "我前面传",
            "上传的",
            "原始附件",
            "i uploaded",
            "i sent",
        ],
    );
    let outputs = !uploads
        && any(
            prompt,
            &[
                "你生成",
                "生成的",
                "你写的",
                "你导出",
                "刚做的",
                "你给我的",
                "输出的",
                "返回的文件",
                "设备传回",
                "运行结果",
                "生成文件",
                "改好的",
                "修改后的",
                "generated file",
                "you created",
                "output file",
            ],
        );
    let material = uploads || outputs || mentions_material(prompt);
    let compare = followup::comparison(prompt, has_current, material);
    if any(
        prompt,
        &[
            "换个话题",
            "另外一件事",
            "新话题",
            "不看附件",
            "忽略附件",
            "无关的问题",
            "new topic",
            "change topic",
        ],
    ) || (has_current && !compare && !previous)
        || (!material && online && !compare)
        || (wants_project(prompt) && !compare && matches_type(prompt).is_none())
    {
        return Ok(focus);
    }
    if !has_current
        && !outputs
        && !wants_project(prompt)
        && let Some(resolved) = ordinal::select(db, space, prompt, parent, before)?
    {
        return Ok(resolved);
    }
    if followup::creation(prompt) || followup::negative(prompt) {
        return Ok(focus);
    }
    let continuation = followup::continues(prompt);
    // A request for the exact words or the adjoining page refers to the
    // evidence just used, even when that evidence came from the project.
    // Explicit uploads, names and comparisons still override this default.
    let source_followup = !has_current
        && !compare
        && !previous
        && !outputs
        && !uploads
        && !exclude_project(prompt)
        && !wants_project(prompt)
        && (agent_domain::wants_passage(prompt)
            || any(
                prompt,
                &[
                    "原文呢",
                    "下一页",
                    "上一页",
                    "前一页",
                    "后一页",
                    "这一页",
                    "这页",
                    "next page",
                    "previous page",
                    "this page",
                ],
            ));
    // Use the file ledger, not a truncated text transcript. User uploads retain
    // their original order and pinned revisions. Removed objects and other
    // conversations cannot be reintroduced by a guessed identifier.
    let mut stmt=db.prepare(
       "WITH ledger AS (
          SELECT seq,origin,ref,batch,ordinal FROM conversation_files
           WHERE space=?1 AND seq<?2 AND available<=coalesce((SELECT created FROM messages WHERE seq=?2),9223372036854775807)
          UNION ALL
          SELECT m.seq,'citation',f.value,-1,f.key FROM model_history m JOIN json_each(m.details,'$.citations') f
          WHERE m.space=?1 AND m.seq<?2 AND m.phase='complete' AND m.role='assistant'
        )
        SELECT l.seq,l.origin,l.ref,d.name,r.mime,
                (SELECT max(seq) FROM model_history WHERE space=?1 AND role='user' AND seq<?2)
         FROM ledger l
         JOIN documents d ON d.id=json_extract(l.ref,'$.id') AND (d.space=?1 OR (d.space=?3 AND d.shared=1)) AND d.removed IS NULL
         JOIN revisions r ON r.document=d.id AND r.version=json_extract(l.ref,'$.version')
         WHERE coalesce(json_extract(l.ref,'$.url'),'')=''
         ORDER BY l.seq DESC, l.batch DESC, l.ordinal ASC")?;
    let mut rows = stmt.query(rusqlite::params![space, before, parent])?;
    let mut picked = Vec::<(i64, Citation)>::new();
    let mut recent = None;
    let mut implicit = std::collections::HashSet::new();
    let mut named = false;
    let mut groups = 0;
    let mut last_group = None;
    let mut first_explicit_group = None;
    let mut preceding_evidence = None;
    while let Some(row) = rows.next()? {
        let seq: i64 = row.get(0)?;
        let origin = row.get_ref(1)?.as_str()?;
        let from_user = origin == "upload";
        let produced = matches!(origin, "output" | "device");
        if !compare && ((uploads && !from_user) || (outputs && !produced)) {
            continue;
        }
        let name = row.get_ref(3)?.as_str()?;
        let mime = row.get_ref(4)?.as_str()?;
        let latest_user = row.get::<_, Option<i64>>(5)?.unwrap_or(0);
        if !material && !compare && !q.contains('.') && seq < latest_user {
            break;
        }
        let by_name = q.contains(&name.to_lowercase());
        if by_name && !named {
            picked.clear();
            implicit.clear();
            named = true;
        }
        if named && !by_name {
            continue;
        }
        if !by_name && !accepts(prompt, name, mime) {
            continue;
        }
        let c: Citation = decode(row.get(2)?)?;
        // Both the upload and the later assistant citation refer to the
        // very same bytes. Neither is an unconditional reason to resend.
        if !by_name
            && !material
            && !compare
            && !continuation
            && !followup::relevant(prompt, name, mime, &c.excerpt)
        {
            continue;
        }
        if source_followup && !named {
            if origin == "citation" && seq > latest_user {
                preceding_evidence.get_or_insert(seq);
                if preceding_evidence == Some(seq)
                    && picked.len() < 12
                    && !picked.iter().any(|(_, other)| other.id == c.id)
                {
                    // Keep the cited version. Another device may have edited
                    // the current copy between the answer and this question.
                    picked.push((seq, c));
                }
                continue;
            }
            // Keep scanning for a file named explicitly in this question.
            if preceding_evidence.is_some() {
                continue;
            }
        }
        if !from_user
            && !(produced
                && (by_name
                    || outputs
                    || compare
                    || (material && !previous && !exclude_project(prompt))))
        {
            if by_name && !picked.iter().any(|(_, item)| item.id == c.id) {
                implicit.insert(c.id.clone());
                picked.push((seq, c));
                continue;
            }
            // Only the most recent assistant turn can carry an implicit focus.
            // It can never override an earlier explicit file by name or type.
            if seq > latest_user && recent.is_none() {
                recent = Some(c.clone())
            }
            if !material
                && !compare
                && seq > latest_user
                && !by_name
                && !exclude_project(prompt)
                && !picked.iter().any(|(_, item)| item.id == c.id)
            {
                implicit.insert(c.id.clone());
                picked.push((seq, c));
            }
            continue;
        }
        if !from_user && !produced {
            continue;
        }
        if seq < latest_user && !by_name && !material && !compare {
            continue;
        }
        if implicit.remove(&c.id) {
            picked.retain(|(_, v)| v.id != c.id);
        }
        if picked.iter().any(|(_, v)| v.id == c.id) {
            continue;
        }
        if let Some(prior) = first_explicit_group
            && prior != seq
            && !named
            && !compare
        {
            continue;
        }
        if last_group != Some(seq) {
            groups += 1;
            last_group = Some(seq);
        }
        if groups > 2 && !named {
            continue;
        }
        first_explicit_group.get_or_insert(seq);
        if picked.len() < 12 {
            picked.push((seq, c));
        }
        if !q.contains('.')
            && !compare
            && !material
            && seq == latest_user
            && !named
            && picked.len() == 12
        {
            break;
        }
    }
    if let Some(c) = recent
        && !named
    {
        if let Some((_, item)) = picked.iter_mut().find(|(_, r)| r.id == c.id) {
            if item.version == c.version {
                item.page = c.page
            }
        } else if picked.is_empty() && material && !previous && !exclude_project(prompt) {
            implicit.insert(c.id.clone());
            picked.push((0, c))
        }
    }
    picked.sort_by_key(|(seq, _)| *seq);
    for (_, c) in picked {
        let version = (!any(prompt, &["最新版本", "最新版", "latest version"])
            && (!implicit.contains(&c.id)
                || any(
                    prompt,
                    &["之前那版", "旧版", "原来那版", "原版", "earlier version"],
                )))
        .then_some(c.version);
        let doc = documents::doc(db, &c.id, version)?;
        let page = if doc.version == c.version {
            relative_page(prompt, &c)
        } else {
            None
        };
        focus.files.push((doc, page));
    }
    focus.targeted = material || named || !focus.files.is_empty();
    Ok(focus)
}

pub(crate) fn relative_page(query: &str, c: &Citation) -> Option<usize> {
    let base = c.page?;
    if query.contains("下一页")
        || query.contains("后面一页")
        || query.to_lowercase().contains("next page")
    {
        Some(base.saturating_add(1))
    } else if query.contains("上一页")
        || query.contains("前一页")
        || query.to_lowercase().contains("previous page")
    {
        Some(base.saturating_sub(1).max(1))
    } else {
        Some(base)
    }
}
