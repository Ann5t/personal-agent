use super::*;
use sources::Source;
use std::fmt::Write;

pub(super) struct Edition {
    pub html: String,
    pub links: usize,
    pub visible: String,
    pub count: usize,
    pub pages: HashMap<Anchor, (i64, i64)>,
    guides: HashMap<Anchor, Guide>,
}

struct Guide {
    page: usize,
    formula: String,
    condition: String,
}

impl Edition {
    pub fn guide_page(&self, anchor: Anchor, question: &Value) -> Option<usize> {
        let guide = self.guides.get(&anchor)?;
        // Case and signs can change a formula. Never grade on a topic,
        // keyword or an explanation that happens to be next to the answer.
        let matches = |field: &str, printed: &str| {
            question[field][0]
                .as_str()
                .is_some_and(|v| v.trim() == printed.trim())
        };
        (matches("formula", &guide.formula) && matches("condition", &guide.condition))
            .then_some(guide.page)
    }
}

#[derive(Default)]
struct Sheet {
    title: String,
    source: String,
    topic: Option<String>,
    lines: Vec<String>,
    index: String,
    anchors: Vec<Anchor>,
}
const ROWS: usize = 31;
pub(super) const INDEX: usize = 22;

use crate::print::{clip, escape, wrap_at};

struct Layout {
    guided: bool,
    visible: String,
    sheets: Vec<Sheet>,
    current: Sheet,
    serial: usize,
    guides: HashMap<Anchor, Guide>,
}

impl Layout {
    fn finish(&mut self) {
        if !self.current.lines.is_empty() {
            self.sheets.push(std::mem::take(&mut self.current));
        }
    }
    fn page(&mut self, title: &str, source: &str, index: &str) {
        self.finish();
        self.serial = 1;
        self.current.title = clip(title, 28);
        self.current.source = clip(source, 38);
        self.current.index = clip(index, 36);
        for label in [
            &self.current.title,
            &self.current.source,
            &self.current.index,
        ] {
            self.visible.push_str(&normalized(label));
            self.visible.push('\n');
        }
    }
    fn row(&mut self, mode: &str, body: &str) -> Result<()> {
        if self.current.lines.len() >= ROWS {
            self.serial += 1;
            let next = Sheet {
                title: format!(
                    "{} · 续{}",
                    clip(
                        self.current.title.split(" · 续").next().unwrap_or_default(),
                        21
                    ),
                    self.serial
                ),
                source: self.current.source.clone(),
                index: format!(
                    "{} · 续{}",
                    clip(
                        self.current.index.split(" · 续").next().unwrap_or_default(),
                        29
                    ),
                    self.serial
                ),
                ..Default::default()
            };
            self.sheets.push(std::mem::replace(&mut self.current, next));
            ensure!(self.sheets.len() < 1600, "use smaller print volumes");
        }
        self.current
            .lines
            .push(format!("<div class=\"{mode}\">{}</div>", escape(body)));
        Ok(())
    }
    // Reserve enough vertical space for the widest fallback CJK fonts. Never
    // clip a passage, including long identifiers and text without word breaks.
    fn paragraph(&mut self, mode: &str, body: &str, anchor: Option<Anchor>) -> Result<()> {
        // Match held questions before wrapping and escaping change the printed text.
        if anchor.is_none() {
            self.visible.push_str(&normalized(body));
            self.visible.push('\n');
        }
        let mut empty = false;
        for line in body.trim_matches(['\r', '\n']).lines() {
            let clean = line
                .chars()
                .filter(|c| !c.is_control() || *c == '\t')
                .map(|c| match c {
                    '\t' | '\u{2028}' | '\u{2029}' => ' ',
                    _ => c,
                })
                .collect::<Vec<_>>();
            if clean.is_empty() {
                if !empty {
                    self.row(mode, "")?;
                }
                empty = true;
                continue;
            }
            empty = false;
            let mut remaining = &clean[..];
            while !remaining.is_empty() {
                let take = wrap_at(remaining);
                self.row(mode, &remaining[..take].iter().collect::<String>())?;
                if let Some(key) = anchor
                    && self.current.anchors.last() != Some(&key)
                {
                    self.current.anchors.push(key);
                }
                remaining = &remaining[take..];
            }
        }
        Ok(())
    }

    fn add(&mut self, s: &Source) -> Result<()> {
        // Index chunks are not question boundaries. Keep each original whole,
        // with headings and generated notes in separate searchable sections.
        for p in &s.passages {
            self.visible.push_str(&normalized(&p.body));
        }
        self.visible.push('\n');
        let mut page = -1;
        for p in &s.passages {
            let at = if p.page > 0 {
                format!("原页 {}", p.page)
            } else {
                format!("第 {} 行起", p.line)
            };
            let label = format!("{at} · {}", s.title);
            let note = p.note.as_ref().filter(|_| self.guided);
            if page != p.page || note.is_some() {
                let title = note.and_then(|x| x["topic"].as_str()).unwrap_or(&s.title);
                let heading = if self.guided {
                    note.and_then(|x| x["keys"].as_str())
                        .map(|v| format!("{title} · {v}"))
                        .unwrap_or_else(|| {
                            format!(
                                "{} · {}",
                                p.body.trim().lines().next().unwrap_or(&s.title),
                                at
                            )
                        })
                } else {
                    label.clone()
                };
                self.page(title, &label, &heading);
                page = p.page;
            }
            if let Some(n) = note {
                // A long derivation may span pages. The index opens the start
                // of the section. Grading still requires both facts on one page.
                self.current.topic = Some(clip(text(n, "topic", 56)?, 34));
                self.paragraph("key", "助手导读 · 请核对原式和条件", None)?;
                let mut start = 0;
                for (k, tag) in [
                    ("topic", "要点"),
                    ("keys", "查找"),
                    ("formula", "关系"),
                    ("condition", "适用"),
                    ("explain", "理解"),
                ] {
                    if k == "formula" {
                        start =
                            self.sheets.len() + 1 + usize::from(self.current.lines.len() >= ROWS);
                    }
                    self.paragraph(
                        "hint",
                        &format!("{tag}　{}", n[k].as_str().context("note")?),
                        None,
                    )?;
                    if k == "condition" && start == self.sheets.len() + 1 {
                        self.guides.insert(
                            (s.asset, p.part),
                            Guide {
                                page: start,
                                formula: n["formula"].as_str().context("formula")?.into(),
                                condition: n[k].as_str().context("condition")?.into(),
                            },
                        );
                    }
                }
                self.paragraph("key", "材料转录", None)?;
            }
            let mark = (s.asset, p.part);
            self.paragraph("body", &p.body, Some(mark))?;
        }
        self.finish();
        Ok(())
    }
}

// Keep section numbers in reading order (2 before 10, 2.3 before 2.11).
// A topic can contain several runs or numbers longer than any integer type.
fn topic_order(label: &str) -> Vec<u8> {
    let mut key = Vec::new();
    for part in label
        .as_bytes()
        .chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit())
    {
        if part[0].is_ascii_digit() {
            let first = part
                .iter()
                .position(|b| *b != b'0')
                .unwrap_or(part.len() - 1);
            key.push(b'0');
            key.extend((part.len() - first).to_be_bytes());
            key.extend(&part[first..]);
        } else {
            key.extend(part);
        }
    }
    key
}

pub(super) fn render(
    goal: &str,
    feedback: &str,
    materials: &[Source],
    guided: bool,
    topic_limit: usize,
) -> Result<Edition> {
    let version = if guided {
        "B  导读版"
    } else {
        "A  原序版"
    };
    let mut plan = Layout {
        guided,
        visible: String::new(),
        sheets: vec![],
        current: Sheet::default(),
        serial: 1,
        guides: HashMap::new(),
    };
    plan.page("本册范围", version, "材料、版本和个人反馈");
    plan.paragraph("key", goal, None)?;
    plan.paragraph("body","按 A4 原尺寸打印，关闭浏览器页眉和页脚。目录标出本册页码，正文页眉保留原始位置。图表、公式和录音转写请另核原件。",None)?;
    if !feedback.is_empty() {
        plan.paragraph("key", "个人反馈 · 原话", None)?;
        plan.paragraph("body", feedback, None)?;
    }
    for s in materials {
        let r = &s.reference;
        plan.paragraph("key", &s.title, None)?;
        plan.paragraph(
            "body",
            &format!(
                "材料 {} · 第 {}–{} 段 / 共 {} 段{}",
                s.asset,
                r["first"],
                r["last"],
                r["total"],
                if s.partial {
                    " · 只取所列范围"
                } else {
                    ""
                }
            ),
            None,
        )?;
        if s.missing > 0 {
            plan.paragraph(
                "hint",
                r["gap"].as_str().context("missing page details")?,
                None,
            )?;
        }
        plan.paragraph("small", &format!("SHA-256  {}", s.sha), None)?;
    }
    plan.finish();
    for s in materials {
        plan.add(s)?;
    }
    let mut pages: HashMap<Anchor, (i64, i64)> = HashMap::new();
    let primary = plan.sheets.len().div_ceil(INDEX);
    let mut topics = vec![];
    if topic_limit > 0 {
        for (i, sheet) in plan.sheets.iter().enumerate() {
            if let Some(title) = &sheet.topic {
                topics.push((title.clone(), i + 1));
            }
        }
        ensure!(
            !topics.is_empty()
                && topics.len() == note_count(materials)
                && topics.len().div_ceil(INDEX) <= topic_limit,
            "fit approved topic index"
        );
    }
    topics.sort_by_cached_key(|(label, _)| topic_order(label));
    let index_len = primary + topics.len().div_ceil(INDEX);
    let count = plan.sheets.len() + index_len;
    let mut out = String::from(
        "<!doctype html><html lang=zh-CN><meta charset=utf-8><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\"><title>",
    );
    out += &escape(goal);
    out += "</title><style>";
    out += include_str!("print.css");
    out += "</style><body>";
    let heading = |out: &mut String, page: usize, title: &str, sub: &str| {
        write!(out,"<section id=\"p{page}\"><header><span>{version}</span><h1>{}</h1><p>{}</p></header><main>",escape(title),escape(sub)).unwrap();
    };
    let footer = |out: &mut String, page: usize| {
        write!(out,"</main><footer><a href=\"#p1\">目录</a><b>{}</b><span>{page} / {count}</span></footer></section>",escape(&clip(goal,23))).unwrap();
    };
    for (i, chunk) in plan.sheets.chunks(INDEX).enumerate() {
        let current = i + 1;
        heading(
            &mut out,
            current,
            &format!("目录  {current} / {primary}"),
            &if topics.is_empty() {
                "按右侧页码翻本册  ·  页眉标注原材料位置".to_owned()
            } else {
                format!("题型索引见第 {} 页  ·  正文保留原顺序", primary + 1)
            },
        );
        for (offset, sheet) in chunk.iter().enumerate() {
            let page = index_len + i * INDEX + offset + 1;
            write!(
                out,
                "<a class=\"entry\" href=\"#p{page}\"><b>{}</b><span>{page}</span></a>",
                escape(&sheet.index)
            )
            .unwrap();
        }
        footer(&mut out, current);
    }
    for (i, chunk) in topics.chunks(INDEX).enumerate() {
        let current = primary + i + 1;
        heading(
            &mut out,
            current,
            &format!("题型索引  {} / {}", i + 1, index_len - primary),
            "从题型查找公式、条件和出处",
        );
        for (label, offset) in chunk {
            let page = index_len + offset;
            write!(
                out,
                "<a class=\"entry\" href=\"#p{page}\"><b>{}</b><span>{page}</span></a>",
                escape(label)
            )
            .unwrap();
        }
        footer(&mut out, current);
    }
    for (i, sheet) in plan.sheets.iter().enumerate() {
        let page = index_len + i + 1;
        heading(&mut out, page, &sheet.title, &sheet.source);
        for line in &sheet.lines {
            out += line;
        }
        for &a in &sheet.anchors {
            pages.entry(a).or_insert((page as i64, page as i64)).1 = page as i64;
        }
        footer(&mut out, page);
    }
    out += "</body></html>";
    let links = verify_links(&out, &plan.sheets, primary, index_len)?;
    for guide in plan.guides.values_mut() {
        guide.page += index_len;
    }
    Ok(Edition {
        html: out,
        links,
        visible: plan.visible,
        count,
        pages,
        guides: plan.guides,
    })
}

pub(super) fn note_count(materials: &[Source]) -> usize {
    materials
        .iter()
        .flat_map(|source| &source.passages)
        .filter(|p| p.note.is_some())
        .count()
}

// Inspect the finished HTML, including the printed number, independently of
// the loop that chose each href. Text fields are escaped before insertion.
fn verify_links(html: &str, sheets: &[Sheet], primary: usize, start: usize) -> Result<usize> {
    let total = sheets.len() + start;
    let mut seen = HashSet::new();
    let mut count = 0;
    for (i, section) in html.split("<section id=\"p").skip(1).enumerate() {
        let n = i + 1;
        ensure!(
            section.starts_with(&format!("{n}\">"))
                && section.contains(&format!("<span>{n} / {total}</span></footer>")),
            "incorrect folio"
        );
        count += 1;
        if n > start {
            ensure!(
                section.contains(&format!(
                    "<h1>{}</h1>",
                    escape(&sheets.get(n - start - 1).context("excess page")?.title)
                )),
                "incorrect page heading"
            );
            continue;
        }
        let topic = n > primary;
        for link in section.split("<a class=\"entry\" href=\"#p").skip(1) {
            let (raw, text) = link.split_once("\"><b>").context("index link")?;
            let dst: usize = raw.parse()?;
            ensure!(
                dst > start && dst <= total && seen.insert((topic, dst)),
                "incorrect index target"
            );
            let sheet = &sheets[dst - start - 1];
            let label = if topic {
                sheet.topic.as_ref().context("missing topic")?
            } else {
                &sheet.index
            };
            ensure!(
                text.starts_with(&format!("{}</b><span>{dst}</span></a>", escape(label))),
                "index does not match page"
            );
        }
    }
    let expected = sheets.len()
        + if start > primary {
            sheets.iter().filter(|s| s.topic.is_some()).count()
        } else {
            0
        };
    ensure!(count == total && seen.len() == expected, "incomplete index");
    Ok(expected)
}

#[test]
fn a_broken_link_or_wrong_printed_number_does_not_pass_inspection() {
    let sheets = [Sheet {
        title: "章节".into(),
        index: "原材料".into(),
        ..Default::default()
    }];
    let html = r##"<section id="p1"><a class="entry" href="#p2"><b>原材料</b><span>2</span></a><footer><span>1 / 2</span></footer></section><section id="p2"><h1>章节</h1><footer><span>2 / 2</span></footer></section>"##;
    assert_eq!(verify_links(html, &sheets, 1, 1).unwrap(), 1);
    for (old, new) in [
        ("#p2", "#p1"),
        ("原材料", "别的章节"),
        (">2<", ">3<"),
        ("2 / 2", "1 / 2"),
    ] {
        assert!(verify_links(&html.replace(old, new), &sheets, 1, 1).is_err());
    }
}
