//! Include original page images only for a vision-capable model. Keep the
//! references synchronized with what was actually put into this exact request.
use agent_protocol::{Details, Prompt};

#[cfg(not(target_os = "android"))]
async fn read(
    db: &agent_storage::Store,
    c: &agent_protocol::Citation,
    pages: &[usize],
) -> Option<(usize, Vec<(usize, Vec<u8>)>)> {
    static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = READERS.acquire().await.ok()?;
    let (db, id, version, pages) = (db.clone(), c.id.clone(), c.version, pages.to_vec());
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let original = db.original(&id, version).ok()?;
        let result = agent_runner::paper::render(original, &pages).ok()?;
        db.document_header(&id, version).ok()?;
        Some((result.count, result.images))
    })
    .await
    .ok()?
}
#[cfg(target_os = "android")]
async fn read(
    _: &agent_storage::Store,
    _: &agent_protocol::Citation,
    _: &[usize],
) -> Option<(usize, Vec<(usize, Vec<u8>)>)> {
    None
}

pub(super) async fn prepare(db: &agent_storage::Store, prompt: &mut Prompt, details: &mut Details) {
    for (idx, start, count) in std::mem::take(&mut prompt.text_pages) {
        let Some((c, text)) = prompt.references.get_mut(idx) else {
            continue;
        };
        *text = "没有取得这一页的可读文字。可用支持看图的模型读取原页。不得推断原图。".into();
        c.excerpt.clear();
        c.show_passage = false;
        #[cfg(not(target_os = "android"))]
        {
            let (store, id, version) = (db.clone(), c.id.clone(), c.version);
            let value = tokio::task::spawn_blocking(move || {
                let f = store.original(&id, version)?;
                let found = agent_runner::paper::pdf_window(f, start, count, 0, 16000)?;
                store.document_header(&id, version)?;
                Ok::<_, anyhow::Error>(found)
            })
            .await;
            if let Ok(Ok(piece)) = value {
                if piece.text.trim().is_empty() {
                    *text = format!(
                        "原件共 {} 页，本次读取的页面没有可提取文字。请用支持看图的模型核对，不能推断原图。",
                        piece.pages
                    );
                } else {
                    *text = format!("已从原件读取文字，原件共 {} 页。未提供图像。", piece.pages);
                    for (i, part) in piece.text.split('\x0c').enumerate() {
                        text.push_str(&format!("\n第 {} 页\n{}", start + i, part));
                    }
                    if piece.more {
                        text.push_str("\n本段未完，可用 read_file 接着读。");
                    }
                    let original = piece.text.split('\x0c').next().unwrap_or("");
                    (c.excerpt, c.show_passage) =
                        agent_domain::source_passage(&prompt.question, c.page, original, text);
                }
            }
        }
        #[cfg(target_os = "android")]
        let _ = (start, count);
        if c.excerpt.is_empty() {
            details.note = format!("《{}》本次未取得页面文字。", c.title);
        }
        if let Some(item) = details
            .citations
            .iter_mut()
            .find(|r| r.id == c.id && r.version == c.version)
        {
            *item = c.clone();
        }
    }
    for (idx, pages) in std::mem::take(&mut prompt.visuals) {
        let Some((c, text)) = prompt.references.get_mut(idx) else {
            continue;
        };
        if let Some((count, images)) = read(db, c, &pages).await {
            if pages != [0] {
                text.push_str(&format!("\n原 PDF 共 {count} 页。"));
            }
            if images.is_empty() {
                c.page = None;
                c.show_passage = false;
                c.excerpt.clear();
                text.push_str("所问页超出原件范围。请说明总页数，不要用其他页面冒充。");
                details.note = format!("《{}》共 {count} 页，没有所问的页码。", c.title);
            }
            for (page, data) in images {
                let position = prompt.images.len() + 1;
                if page == 0 {
                    text.push_str(&format!("本次请求的第 {position} 张图是此文件的缩放副本。"))
                } else {
                    text.push_str(&format!(
                        "本次请求的第 {position} 张图是此文件第 {page} 页的原页图，包含版面和插图。"
                    ));
                    c.page_images.push(page)
                }
                prompt.images.push(("image/jpeg".into(), data))
            }
        } else {
            if text.trim().is_empty() {
                text.push_str("未能打开原件，没有可供推断的正文或图片。");
                details.note = format!("未能打开《{}》的原件。", c.title);
            } else {
                text.push_str("\n原页图读取未成功，只能依据上述文字。");
                details.note = format!("《{}》只读取到文字，原页图未成功载入。", c.title);
            }
        }
        if let Some(item) = details
            .citations
            .iter_mut()
            .find(|r| r.id == c.id && r.version == c.version)
        {
            *item = c.clone()
        }
    }
}
