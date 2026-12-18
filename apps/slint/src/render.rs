use super::{Message, message};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

#[path = "formula_font.rs"]
mod formula_font;

pub fn formula(src: &str) -> Option<Image> {
    let data = crate::shared_fonts::data();
    formula_using(src, data.and_then(formula_font::face))
}

fn formula_using(src: &str, font: Option<&ab_glyph::FontRef<'_>>) -> Option<Image> {
    let src = crate::flow::quantities::products(src);
    let tree = ratex_parser::parse(&src).ok()?;
    let (display, glyphs) = formula_font::layout(&tree, &src, font)?;
    let mut opt = ratex_render::RenderOptions {
        font_size: 20.,
        padding: 6.,
        device_pixel_ratio: 2.,
        ..Default::default()
    };
    opt.background_color.a = 0.;
    let bytes = ratex_render::render_to_png(&display, &opt).ok()?;
    let mut reader = png::Decoder::new(bytes.as_slice()).read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    if let Some(face) = font {
        formula_font::draw(&mut buf, info.width, info.height, &opt, face, glyphs)?;
    }
    Some(Image::from_rgba8(
        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&buf, info.width, info.height),
    ))
}
fn flush(out: &mut Vec<Message>, body: &mut String, kind: &str, level: i32) {
    if !body.trim().is_empty() {
        let mut row = message(false, body.trim_end());
        if kind == "heading" {
            row.level = level;
        }
        row.kind = if kind == "strong-end" { "strong" } else { kind }.into();
        out.push(row);
    }
    body.clear();
}
// Map parser offsets back to source, recording only shortened delimiters.
pub fn normalized(src: &str) -> (String, Vec<usize>) {
    let mut result = String::new();
    let mut removed = Vec::new();
    let mut start = 0;
    let mut append = |out: &mut String, mut text: &str| {
        while let Some(i) = text.find('\\') {
            out.push_str(&text[..i]);
            text = &text[i + 1..];
            match text.as_bytes().first() {
                Some(b'[' | b']') => out.push_str("$$"),
                Some(b'(' | b')') => {
                    out.push('$');
                    removed.push(out.len());
                }
                _ => {
                    out.push('\\');
                    continue;
                }
            }
            text = &text[1..];
        }
        out.push_str(text);
    };
    for (event, range) in Parser::new(src).into_offset_iter() {
        if matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_))) && range.start >= start
        {
            append(&mut result, &src[start..range.start]);
            result.push_str(&src[range.clone()]);
            start = range.end;
        }
    }
    append(&mut result, &src[start..]);
    (result, removed)
}

// A trailing prose note is independent of the equation. Leave nested TeX intact.
fn display_parts(tex: &str) -> (&str, &str) {
    let Some((math, note)) = tex.trim().rsplit_once(r"\text{") else {
        return (tex.trim(), "");
    };
    let Some(note) = note.strip_suffix('}') else {
        return (tex.trim(), "");
    };
    if note.is_ascii()
        || note.contains(['{', '}', '\\'])
        || math.trim().is_empty()
        || math.chars().filter(|c| *c == '{').count() != math.chars().filter(|c| *c == '}').count()
    {
        return (tex.trim(), "");
    }
    let core = math
        .trim_end()
        .trim_end_matches(r"\qquad")
        .trim_end_matches(r"\quad")
        .trim_end();
    if core == math.trim_end() && !note.starts_with(['（', '(']) {
        return (tex.trim(), "");
    }
    (core, note)
}
pub fn blocks(src: &str) -> Vec<Message> {
    blocks_with_sources(src, Default::default())
}
pub fn blocks_with_sources(
    src: &str,
    sources: std::collections::VecDeque<&str>,
) -> Vec<Message> {
    blocks_with_links(src,sources,false)
}
pub fn blocks_with_links(
    src:&str,
    mut sources:std::collections::VecDeque<&str>,
    external:bool,
) -> Vec<Message> {
    let mut website:Option<(String,usize)>=None;
    let mut out = vec![];
    let (normalized, _) = normalized(src);
    let mut body = String::new();
    let mut kind = "";
    let mut heading_level = 0;
    let mut lang = String::new();
    let mut lists = vec![];
    let mut header = Vec::<String>::new();
    let mut cells = Vec::<String>::new();
    let mut table = false;
    let mut table_start=0;
    let mut citation: Option<(i32, i32, String)> = None;
    let mut references = vec![];
    for e in Parser::new_ext(&normalized, Options::ENABLE_MATH | Options::ENABLE_TABLES) {
        let original = if matches!(e, Event::DisplayMath(_) | Event::InlineMath(_)) {
            sources.pop_front()
        } else {
            None
        };
        if let Some((asset, loc, label)) = &mut citation {
            match e {
                Event::End(TagEnd::Link) => {
                    let mut row = message(false, label.trim());
                    row.asset = *asset;
                    row.location = loc.to_string().into();
                    row.kind = "citation".into();
                    references.push(row);
                    citation = None;
                }
                Event::Text(t) | Event::Code(t) | Event::InlineMath(t) => label.push_str(&t),
                _ => {}
            }
            continue;
        }
        // Keep the sentence and table cell intact. The link target travels as
        // a separate action so a wrapped URL never pushes the label off-screen.
        if external {
            match &e {
                Event::Start(Tag::Link {dest_url,..}) if dest_url.starts_with("https://")=>{
                    website=Some((dest_url.to_string(),body.len()));
                    continue;
                }
                Event::End(TagEnd::Link) if website.is_some()=>{
                    let (url,start)=website.take().unwrap();
                    let label=body.get(start..).unwrap_or_default().trim();
                    let mut row=message(false,label);
                    row.location=url.into();
                    row.kind="website".into();
                    references.push(row);
                    continue;
                }
                _=>{}
            }
        }
        if table {
            match e {
                Event::End(TagEnd::Table) => {table = false;measure_table(&mut out[table_start..]);out.append(&mut references);},
                Event::End(TagEnd::TableCell) => cells.push(std::mem::take(&mut body)),
                Event::End(end @ (TagEnd::TableHead | TagEnd::TableRow)) => {
                    let head = end == TagEnd::TableHead;
                    if head {
                        header.clone_from(&cells);
                    }
                    let compact = if head {
                        String::new()
                    } else {
                        cells
                            .iter()
                            .zip(&header)
                            .map(|(v, k)| format!("{k}  ·  {v}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    let mut row = message(false, &compact);
                    row.kind = if head { "thead" } else { "tr" }.into();
                    let values = cells
                        .drain(..)
                        .map(slint::SharedString::from)
                        .collect::<Vec<_>>();
                    row.cells = std::rc::Rc::new(slint::VecModel::from(values)).into();
                    out.push(row);
                }
                Event::Text(t) | Event::Code(t) | Event::InlineHtml(t) => body.push_str(&t),
                Event::InlineMath(t) | Event::DisplayMath(t) => {
                    body.push_str(crate::inline::notation(&t).as_deref().unwrap_or(&t))
                }
                Event::SoftBreak | Event::HardBreak => body.push('\n'),
                _ => {}
            }
            continue;
        }
        match e {
            Event::Start(Tag::Table(_)) => {
                flush(&mut out, &mut body, kind, heading_level);
                table_start=out.len();
                table = true;
                kind = "";
            }
            Event::Start(Tag::Strong) if body.is_empty() && kind.is_empty() => kind = "strong",
            Event::End(TagEnd::Strong) if kind == "strong" => kind = "strong-end",
            Event::Start(Tag::Heading { level, .. }) => {
                heading_level = level as i32;
                kind = "heading";
            }
            Event::Start(Tag::List(n)) => lists.push(n),
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                body.push_str(&"  ".repeat(lists.len().saturating_sub(1)));
                if let Some(Some(n)) = lists.last_mut() {
                    body.push_str(&format!("{n}. "));
                    *n = n.saturating_add(1);
                } else {
                    body.push_str("• ");
                }
            }
            Event::Start(Tag::BlockQuote(_)) => body.push_str("│ "),
            Event::Start(Tag::CodeBlock(tag)) => {
                flush(&mut out, &mut body, kind, heading_level);
                lang = match tag {
                    CodeBlockKind::Fenced(s) => s.to_string(),
                    _ => String::new(),
                };
            }
            Event::End(TagEnd::CodeBlock) => {
                let mut row = message(false, &body);
                row.kind = "code".into();
                if matches!(
                    lang.trim().to_ascii_lowercase().as_str(),
                    "text" | "plaintext"
                ) {
                    lang.clear();
                }
                row.label = lang.as_str().into();
                out.push(row);
                body.clear();
            }
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item) => {
                let mut remaining=body.clone();
                for link in references.iter().filter(|x| x.kind=="website" && !x.body.is_empty()){
                    remaining=remaining.replacen(link.body.as_str(),"",1);
                }
                if !references.is_empty() && remaining.trim_matches(|c:char|c.is_whitespace() || "·|、，。•".contains(c)).is_empty(){
                    body.clear();
                }
                flush(&mut out, &mut body, kind, heading_level);
                out.append(&mut references);
                kind = "";
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                if let Some((id, pos)) =
                    dest_url.strip_prefix("pa:").and_then(|v| v.split_once(':'))
                    && let (Ok(asset), Ok(loc)) = (id.parse::<i32>(), pos.parse::<i32>())
                    && asset > 0
                    && loc > 0
                {
                    citation = Some((asset, loc, String::new()));
                    continue;
                }
                body.push_str(&dest_url);
                body.push_str(" · ");
            }
            Event::Text(t) | Event::Code(t) | Event::Html(t) | Event::InlineHtml(t) => {
                if kind == "strong-end" {
                    kind = "";
                }
                body.push_str(&t)
            }
            Event::InlineMath(ref t) if let Some(s) = crate::inline::notation(t) => {
                body.push_str(&s)
            }
            Event::InlineMath(t) | Event::DisplayMath(t) => {
                flush(&mut out, &mut body, kind, heading_level);
                let mut row = message(false, &t);
                let (math, note) = display_parts(&t);
                if let Some(img) = formula(math) {
                    row.kind = "math".into();
                    if let Some(raw) = original {
                        row.body = raw.into();
                    }
                    row.picture = img;
                    row.label = note.into();
                }
                out.push(row);
            }
            Event::SoftBreak | Event::HardBreak => body.push('\n'),
            Event::Rule => flush(&mut out, &mut body, kind, heading_level),
            _ => {}
        }
    }
    flush(&mut out, &mut body, kind, heading_level);
    out.append(&mut references);
    out
}
// Column proportions belong to the whole table. Measure in reading-size ems,
// so rotation and accessibility zoom can share the same decision. Compact
// measures let the text wrap, they never remove the original cell or units.
fn measure_table(rows: &mut [Message]) {
    use slint::{Model, VecModel};
    let Some(first)=rows.first() else {return};
    let headers=first.cells.clone();
    let mut widths=vec![3.65_f32;headers.row_count()];
    let mut natural=vec![0.0;headers.row_count()];
    let mut soft_heads=Vec::<slint::SharedString>::new();
    for (j,head) in headers.iter().enumerate(){
        natural[j]=head.chars().map(|c|if c.is_ascii(){0.58_f32}else{1.0}).sum::<f32>()+0.4;
        // Break before an explanatory suffix, never midway through its unit.
        let split=head.find(['（','(']).filter(|&p|p>0 && head.ends_with(['）',')']));
        if let Some(p)=split{
            let after=head[p..].chars().map(|c|if c.is_ascii(){0.58_f32}else{1.0}).sum::<f32>();
            widths[j]=widths[j].max((after+0.45).min(8.5));
            soft_heads.push(format!("{}\n{}",head[..p].trim_end(),&head[p..]).into());
        }else{soft_heads.push(head);}
    }
    for (index,row) in rows.iter().enumerate() {
        for (w,cell) in widths.iter_mut().zip(row.cells.iter()){
            let em=cell.chars().map(|c|if c.is_ascii(){0.58_f32}else{1.0}).sum::<f32>();
            let min=if index==0 {em*0.55+0.4} else if cell.chars().all(|c|c.is_ascii_digit()||",+-.%".contains(c)) {
                em+0.35
            } else {em*0.65+0.3};
            *w=w.max(min.min(8.5));
        }
    }
    let sum=widths.iter().sum::<f32>();
    if sum==0. {return}
    rows[0].soft_heads=std::rc::Rc::new(VecModel::from(soft_heads)).into();
    rows[0].heading_em=widths.iter().zip(&natural).map(|(w,n)|n*sum/w).fold(0.,f32::max);
    let weights=std::rc::Rc::new(VecModel::from(widths.into_iter().map(|w|w/sum).collect::<Vec<_>>()));
    for row in rows {
        row.table_em=sum;
        row.weights=weights.clone().into();
        row.column_names=headers.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn headings_keep_hierarchy() {
        let rows = blocks("# 一\n\n## 二\n\n### 三");
        assert_eq!(rows.iter().map(|m| m.level).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(blocks("# 标题\n\n##")[0].level, 1);
    }
    #[test]
    fn table_keeps_column_labels_in_compact_view() {
        let rows = blocks("|城市|代码|\n|---|---|\n|甲地|`A`|");
        assert_eq!(rows[0].kind, "thead");
        assert!(rows[0].table_em>0. && rows[0].table_em==rows[1].table_em);
        let wide=blocks("|出发日|目标地点|总人数|预计用时（小时）|\n|---|---|---|---|\n|周一|车站|42|1.5|");
        assert!(wide[0].table_em*14.+38.<334.);
        assert!(wide[0].heading_em>wide[0].table_em);
        assert_eq!(slint::Model::row_data(&wide[0].soft_heads,3).unwrap(),"预计用时\n（小时）");
        assert_eq!(wide[0].table_em,wide[1].table_em);
        assert_eq!(rows[1].body, "城市  ·  甲地\n代码  ·  A");
    }
    #[test]
    fn inline_and_literals() {
        let line = blocks(r"测得 $d_{\text{max}}=0.9\,\text{mm}$，继续。");
        assert_eq!(line.len(), 1);
        assert!(line[0].body.contains("mm"));
        let rows = blocks(r"时间 \(3.0\times10^{-14}\,\mathrm{s}\)，波长 \(\lambda\)。");
        assert_eq!(rows.len(), 1);
        assert!(rows[0].body.contains("3.0×10⁻¹⁴"));
        assert!(rows[0].body.contains("波长 λ。"));
        let table = blocks("|物理量|值|\n|---|---|\n|$\\lambda$|$10^{-9}$|");
        assert_eq!(table[1].body, "物理量  ·  λ\n值  ·  10⁻⁹");
        assert_eq!(blocks(r"\(\frac{1}{2}\)")[0].kind, "math");
        assert_eq!(blocks(r"设 $u$、\(v\) 为正")[0].body, "设 u、v 为正");
        assert_eq!(blocks("**要点**")[0].kind, "strong");
        assert_eq!(blocks(r"`\[x\]`")[0].body, r"\[x\]");
    }
    #[test]
    fn citations() {
        let rows = blocks("结论 [教材 第7页](pa:12:7) 补充");
        assert_eq!(rows.len(), 2);
        assert!(rows[0].body.ends_with("补充"));
        assert_eq!(blocks("```text\n说明\n```")[0].kind, "code");
        assert_eq!(rows[1].asset, 12);
        assert_eq!(rows[1].location, "7");
        assert_eq!(rows[1].body, "教材 第7页");
        assert!(
            blocks("[链接](pa:0:7) `[代码](pa:2:1)`")
                .iter()
                .all(|r| r.asset == 0)
        );
    }
    #[test]
    fn mixed() {
        let rows = blocks(
            "# 中文\n\n1. 第一\n2. 第二\n\n$$\\frac{1}{2}$$\n\n~~~rust\nlet x = \"$a$\";\n~~~",
        );
        assert_eq!(rows[0].kind, "heading");
        assert_eq!(rows[2].body, "2. 第二");
        assert_eq!(rows[3].kind, "math");
        assert_eq!(rows[4].body, "let x = \"$a$\";\n");
        assert_eq!(blocks(r"\[x^2\]")[0].kind, "math");
        assert_eq!(blocks(r"$$\unknowncommand$$")[0].body, r"\unknowncommand");
    }
}

#[cfg(test)]
#[test]
fn mixed_math_and_source() {
    use slint::Model;
    let rows = crate::transcript::styled_blocks(
        "**结果：长 20 cm，宽 0.5 mm。**\n\n`10 cm` [30 cm](a) 5 m/s\n\n```python\nprint('像距')  # 10 cm\n```\n\n```text\n像距 15 cm\n```",
        false,
    );
    assert_eq!(rows[0].equations.row_count(), 3);
    assert_eq!(rows[0].equations.row_data(0).unwrap().src, "20 cm");
    assert_eq!(rows[1].equations.row_data(2).unwrap().src, "5 m/s");
    assert_eq!(
        rows[1]
            .body
            .chars()
            .filter(|c| crate::flow::is_slot(*c))
            .count(),
        1
    );
    assert_eq!(rows[2].body, "print('像距')  # 10 cm\n");
    assert_eq!(rows[3].kind, "code");
    assert_eq!(rows[3].body, "像距 15 cm\n");
    let tex = r"$$
v=\frac{f u}{u-f}=\frac{10\times20}{20-10}=20\,\text{cm}\quad\text{（倒立、等大的实像）}
$$";
    let rows = crate::transcript::styled_blocks(tex, false);
    assert_eq!(rows[0].kind, "math");
    assert_eq!(rows[0].label, "（倒立、等大的实像）");
    assert!(rows[0].body.contains(r"\quad\text{（倒立"));
}

#[test]
fn copy_delimiters_and_breaks() {
    use slint::Model;
    let src = "看 \\(v\\) 和 $f$。\n\n\\[\nV=\\frac{a}{b}\n=80\\%.\n\\]\n\n$$\nx=1\n$$";
    let rows = crate::transcript::styled_blocks(src, false);
    assert_eq!(rows[0].equations.row_data(0).unwrap().src, r"\(v\)");
    assert_eq!(rows[0].equations.row_data(1).unwrap().src, "$f$");
    assert_eq!(rows[1].body, src.split("\n\n").nth(1).unwrap());
    assert_eq!(rows[2].body, "$$\nx=1\n$$");
}
