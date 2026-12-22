use super::*;
use crate::print::{clip, escape, wrap_at};
use std::fmt::Write;

const LINES: usize = 32;
const MAX: usize = 500;

pub(super) struct Edition {
    pub html: String,
    pub hashes: Vec<String>,
    outline: Vec<Value>,
}

impl Edition {
    pub fn summary(&self, pages: i64) -> Value {
        let n = self.hashes.len();
        json!({"pages":n,"sheets":n.div_ceil(2),"max_pages":pages,
           "fits":pages==0 || n<=pages as usize,"outline":self.outline.iter().take(100).collect::<Vec<_>>(),
           "more_headings":self.outline.len().saturating_sub(100)})
    }
}
struct Heading<'a> {
    part: i64,
    title: &'a str,
    count: usize,
    line: usize,
}
fn split(text: &str) -> Vec<String> {
    let mut out = vec![];
    for paragraph in text.lines() {
        let line: Vec<_> = paragraph.chars().collect();
        if line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut remaining = line.as_slice();
        while !remaining.is_empty() {
            let end = wrap_at(remaining);
            out.push(remaining[..end].iter().collect());
            remaining = &remaining[end..];
        }
    }
    out
}
pub(super) fn render(parts: &[Part], version: i64) -> Result<Edition> {
    let title = &parts.first().context("empty draft")?.body;
    let mut headings = vec![];
    for p in parts {
        if p.body.is_empty() {
            continue;
        }
        if matches!(p.kind.as_str(), "heading" | "title") {
            headings.push(Heading {
                part: p.id,
                title: &p.body,
                count: 0,
                line: 0,
            });
        } else if p.kind == "formula" {
            headings.last_mut().context("missing heading")?.count += 1;
        }
    }
    ensure!(
        parts
            .iter()
            .any(|p| !p.body.is_empty() && matches!(p.kind.as_str(), "text" | "formula")),
        "empty draft"
    );
    if headings.len() > 1
        && headings[0].count == 0
        && parts[1..]
            .iter()
            .find(|p| !p.body.is_empty())
            .is_some_and(|p| p.kind == "heading")
    {
        headings.remove(0);
    }
    let index = headings.len() > 1 || headings[0].count > 0;
    let mut lines = vec![String::new(); if index { headings.len() + 1 } else { 0 }];
    let mut cursor = 0;
    for p in parts.iter().filter(|p| !p.body.is_empty()) {
        let is_heading = matches!(p.kind.as_str(), "title" | "heading");
        let body = split(&p.body);
        // Leave room for the next line with a heading. Keep short equations
        // together. Long paragraphs are explicitly split across sheets.
        let need = match p.kind.as_str() {
            "title" | "heading" => body.len() + 1,
            "formula" => body.len(),
            _ => 1,
        };
        let left = LINES - lines.len() % LINES;
        if need <= LINES && left < need {
            lines.resize(lines.len() + left, "<div></div>".into());
        }
        if cursor < headings.len() && p.id == headings[cursor].part {
            headings[cursor].line = lines.len();
            cursor += 1;
        }
        let style = if is_heading {
            "key"
        } else if p.kind == "formula" {
            "formula"
        } else {
            "body"
        };
        for s in body {
            lines.push(format!(
                "<div class=\"{style}\" data-part=\"{}\">{}</div>",
                p.id,
                escape(&s)
            ));
        }
        ensure!(lines.len() <= MAX * LINES, "split into smaller volumes");
    }
    let mut outline = Vec::new();
    if index {
        lines[0] = "<div class=\"key\">目录</div>".into();
    }
    for (i, h) in headings.iter().enumerate() {
        let page = 1 + h.line / LINES;
        let caption = if h.count > 0 {
            format!("{}（{} 条）", clip(h.title, 23), h.count)
        } else {
            clip(h.title, 28)
        };
        if index {
            lines[i + 1] = format!(
                "<div><a class=\"toc\" href=\"#p{page}\"><span>{}</span><b>{page}</b></a></div>",
                escape(&caption)
            );
        }
        outline.push(json!({"part":h.part,"title":h.title,"page":page,"formulas":h.count}));
    }
    let mut out = String::from(
        "<!doctype html><html lang=\"zh-CN\"><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\"><title>",
    );
    out += &escape(title);
    out += "</title><style>";
    out += include_str!("../routes/study/print.css");
    out += r#".toc{display:flex;justify-content:space-between;border-bottom:.2mm solid #d6e0db}
        .formula{background:#edf5f1;color:#163f33;font-weight:550}
        main div{font-size:10.4pt;font-variant-ligatures:none}
        section{grid-template-rows:29mm minmax(0,1fr) 11mm}
        </style><body>"#;
    let count = lines.len().div_ceil(LINES);
    let mut hashes = Vec::with_capacity(count);
    for (i, chunk) in lines.chunks(LINES).enumerate() {
        let page = i + 1;
        let side = if page % 2 == 1 { "正面" } else { "反面" };
        let body = chunk.concat();
        // Deliberately omit edition number, so printed sheets can be reused.
        hashes.push(sha256_text(&format!("{title}\n{page}\n{count}\n{body}")));
        write!(out,"<section id=\"p{page}\"><header><span>第 {version} 版</span><h1>{}</h1><p>第 {} 张 · {side}</p></header><main>{body}</main><footer><a href=\"#p1\">回到首页</a><span>{page} / {count}</span></footer></section>",
          escape(&clip(title,23)),i/2+1).unwrap();
    }
    out += "</body></html>";
    ensure!(out.len() <= 8 * 1024 * 1024, "large output");
    Ok(Edition {
        html: out,
        hashes,
        outline,
    })
}

pub(super) fn publish(db: &Connection, a: &Access, version: i64) -> Result<Value> {
    ensure!(a.edit && a.version == version, "refresh");
    let (_, limit) = current(db, a.doc, version)?;
    let draft = render(&parts(db, a.doc, version)?, version)?;
    let mut out = draft.summary(limit);
    let sha = sha256_text(&draft.html);
    if out["fits"] == true {
        ensure!(
            db.execute(
                "INSERT INTO document_prints(doc,version,sha,pages,bytes)
         SELECT id,version,?,?,? FROM documents WHERE id=? AND version=?
         ON CONFLICT(doc,version) DO UPDATE SET sha=excluded.sha WHERE sha=excluded.sha",
                params![
                    sha,
                    draft.hashes.len() as i64,
                    draft.html.len() as i64,
                    a.doc,
                    version
                ]
            )? == 1,
            "edition changed"
        );
    }
    out["version"] = json!(version);
    out["doc"] = json!(a.doc);
    out["published"] = out["fits"].clone();
    Ok(out)
}
