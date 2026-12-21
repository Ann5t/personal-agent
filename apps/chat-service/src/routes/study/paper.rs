use super::*;
use sources::Source;
use std::fmt::Write;

pub(super) struct Edition {
    pub html: String,
    pub visible: String,
    pub count: usize,
    pub pages: HashMap<Anchor, (i64, i64)>,
}

#[derive(Default)]
struct Sheet {
    title: String,
    source: String,
    lines: Vec<String>,
    index: String,
    anchors: Vec<Anchor>,
}
const ROWS: usize = 31;
const INDEX: usize = 22;

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.into()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

fn wrap_at(chars: &[char]) -> usize {
    let mut cells = 0;
    let mut boundary = 0;
    for (i, &c) in chars.iter().enumerate() {
        cells += match c {
            'i' | 'l' | ' ' | '.' | ',' => 4,
            'm' | 'w' | 'M' | 'W' | '@' => 10,
            'A'..='Z' => 8,
            _ if c.is_ascii() => 6,
            _ => 10,
        };
        if cells > 368 {
            return if c.is_ascii_alphanumeric() && boundary > i / 2 {
                boundary
            } else {
                i
            };
        }
        if c.is_whitespace() || c == '-' || !c.is_ascii() {
            boundary = i + 1;
        }
    }
    chars.len()
}

struct Layout {
    guided: bool,
    visible: String,
    sheets: Vec<Sheet>,
    current: Sheet,
    serial: usize,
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
                self.paragraph("key", "助手导读 · 请核对原式和条件", None)?;
                for (k, tag) in [
                    ("topic", "要点"),
                    ("keys", "查找"),
                    ("formula", "关系"),
                    ("condition", "适用"),
                    ("explain", "理解"),
                ] {
                    self.paragraph(
                        "hint",
                        &format!("{tag}　{}", n[k].as_str().context("note")?),
                        None,
                    )?;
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

pub(super) fn render(
    goal: &str,
    feedback: &str,
    materials: &[Source],
    guided: bool,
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
    let index_len = plan.sheets.len().div_ceil(INDEX);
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
            &format!("目录  {current} / {index_len}"),
            "按右侧页码翻本册  ·  页眉标注原材料位置",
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
    for (i, sheet) in plan.sheets.into_iter().enumerate() {
        let page = index_len + i + 1;
        heading(&mut out, page, &sheet.title, &sheet.source);
        for line in sheet.lines {
            out += &line;
        }
        for a in sheet.anchors {
            pages.entry(a).or_insert((page as i64, page as i64)).1 = page as i64;
        }
        footer(&mut out, page);
    }
    out += "</body></html>";
    Ok(Edition {
        html: out,
        visible: plan.visible,
        count,
        pages,
    })
}
