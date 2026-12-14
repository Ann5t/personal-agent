//! Never unpack user-controlled paths. Callers request a numbered entry from
//! an immutable snapshot (ZIP also covers Open XML, EPUB and ODF media).
use anyhow::{Context, Result, bail, ensure};
use std::fmt::Write as _;
use std::io::{Cursor, Read, Write};
use std::path::Path;

mod scan;
const PAGE: usize = 60;
const SCAN: u64 = 512 * 1024 * 1024;
const DECODE: u64 = 64 * 1024 * 1024;

pub(super) fn safe(name: &str) -> bool {
    let name = name.trim_start_matches("./");
    !name.is_empty()
        && !Path::new(name).is_absolute()
        && !name.contains(['\\', ':'])
        && !name
            .split('/')
            .any(|s| s == ".." || s.is_empty() || s == ".")
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn label(name: &str) -> String {
    name.chars().take(350).collect()
}
struct Request<'a> {
    mode: &'a str,
    entry: usize,
    start: usize,
    size: usize,
}

impl Request<'_> {
    fn handle(
        &self,
        name: &str,
        length: u64,
        mut r: impl Read,
        out: &mut impl Write,
    ) -> Result<()> {
        let start = self.start;
        let limit = self.size.clamp(
            1,
            if self.mode == "view" {
                1024 * 1024
            } else {
                32000
            },
        );
        let mut buf = Vec::new();
        match self.mode {
            "hex" => {
                ensure!((start as u64) < length && (start as u64) < SCAN);
                let n = limit.min(4096);
                ensure!(
                    std::io::copy(&mut r.by_ref().take(start as u64), &mut std::io::sink())?
                        == start as u64
                );
                r.take(n as u64).read_to_end(&mut buf)?;
                writeln!(
                    out,
                    "{} · 原始字节 {} 到 {}，共 {} 字节",
                    label(name),
                    start,
                    start + buf.len(),
                    length
                )?;
                for b in buf {
                    write!(out, "{b:02x} ")?;
                }
            }
            "image" => {
                ensure!(length <= DECODE);
                r.take(DECODE + 1).read_to_end(&mut buf)?;
                ensure!(buf.len() as u64 == length);
                crate::paper::photo(Cursor::new(buf), out)?;
            }
            "text" | "view" => {
                // Large UTF-8 members are read as a window. For office
                // containers and other encodings use the bounded parser.
                if length > DECODE {
                    ensure!((start as u64) < SCAN);
                    ensure!(
                        std::io::copy(&mut r.by_ref().take(start as u64), &mut std::io::sink())?
                            == start as u64
                    );
                    r.take(limit as u64 + 4).read_to_end(&mut buf)?;
                    let n = buf
                        .iter()
                        .take(3)
                        .take_while(|b| **b & 0xc0 == 0x80)
                        .count();
                    let s = &buf[n..];
                    let valid = match std::str::from_utf8(s) {
                        Ok(v) => v,
                        Err(e) if e.error_len().is_none() => {
                            std::str::from_utf8(&s[..e.valid_up_to()])?
                        }
                        Err(e) => return Err(e.into()),
                    };
                    ensure!(!(valid.is_empty() || valid.contains('\0')));
                    let end = valid.ceil_char_boundary(limit.min(valid.len()));
                    if self.mode == "view" {
                        let next = start + n + end;
                        serde_json::to_writer(
                            out,
                            &serde_json::json!({"offset":start+n,"next":next,"more":(next as u64)<length,"text":&valid[..end]}),
                        )?;
                        return Ok(());
                    }
                    writeln!(
                        out,
                        "{} · 位置 {}，下一位置 {}，共 {} 字节\n{}",
                        label(name),
                        start + n,
                        start + n + end,
                        length,
                        &valid[..end]
                    )?;
                } else {
                    r.take(DECODE + 1).read_to_end(&mut buf)?;
                    ensure!(buf.len() as u64 == length);
                    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                    let plain = if let Some(s) = agent_domain::formats::text_bytes(name, &buf) {
                        s.into_owned()
                    } else {
                        crate::extract::parse(&buf, &ext)?
                    };
                    ensure!(!plain.is_empty() && start <= plain.len());
                    let a = plain.ceil_char_boundary(start);
                    let b = plain.ceil_char_boundary((a + limit).min(plain.len()));
                    if self.mode == "view" {
                        serde_json::to_writer(
                            out,
                            &serde_json::json!({"offset":a,"next":b,"more":b<plain.len(),"text":&plain[a..b]}),
                        )?;
                        return Ok(());
                    }
                    writeln!(
                        out,
                        "{} · 位置 {}，下一位置 {}，可读正文共 {} 字节\n{}",
                        label(name),
                        a,
                        b,
                        plain.len(),
                        &plain[a..b]
                    )?;
                }
            }
            _ => bail!("unknown mode"),
        }
        Ok(())
    }
    fn visit(&self, data: &[u8], mut out: impl Write) -> Result<()> {
        let screen = self.mode == "entries";
        let mut scan = scan::Batch::new(self.entry, self.start, self.size);
        let searching = self.mode == "scan";
        let list = self.mode == "list" || screen || searching;
        let mut entries = vec![];
        let mut next = None;
        let mut text = String::new();
        let mut listed = 0;
        let mut consume =
            |id: usize, name: &str, size: u64, bytes: &mut dyn Read| -> Result<bool> {
                if !safe(name) {
                    return Ok(false);
                }
                if searching {
                    return scan.consume(id, name, size, bytes);
                }
                if list {
                    if id < self.start {
                        return Ok(false);
                    }
                    if listed >= self.size.clamp(1, if screen { 1000 } else { PAGE })
                        || (!screen && text.len() > 20000)
                    {
                        next = Some(id);
                        writeln!(text, "下一批从 start={id} 继续。")?;
                        return Ok(true);
                    }
                    if screen {
                        entries.push(serde_json::json!({"id":id,"name":label(name),"size":size}))
                    }
                    listed += 1;
                    writeln!(text, "{id} · {} · {size} 字节", label(name))?;
                } else if id == self.entry {
                    self.handle(name, size, bytes, &mut out)?;
                    return Ok(true);
                }
                Ok(false)
            };
        let mut found = false;
        if data.starts_with(b"PK") {
            let mut zip = zip::ZipArchive::new(Cursor::new(data))?;
            let begin = if list && !searching {
                self.start.max(1)
            } else {
                self.entry.max(1)
            };
            for id in begin..=zip.len() {
                if !list && id != self.entry {
                    break;
                }
                let Ok(mut f) = zip.by_index(id - 1) else {
                    continue;
                };
                if !f.is_file() || f.enclosed_name().is_none() || f.is_symlink() {
                    continue;
                }
                let name = f.name().to_owned();
                if consume(id, &name, f.size(), &mut f)? {
                    found = true;
                    break;
                }
            }
        } else {
            let source: Box<dyn Read> = if data.starts_with(b"\x1f\x8b") {
                Box::new(flate2::read::GzDecoder::new(data))
            } else {
                Box::new(data)
            };
            let mut tar = tar::Archive::new(source.take(SCAN));
            for (i, entry) in tar.entries()?.enumerate() {
                let mut f = entry?;
                if !f.header().entry_type().is_file() {
                    continue;
                }
                let name = f.path()?.to_string_lossy().into_owned();
                if consume(i + 1, &name, f.size(), &mut f)? {
                    found = true;
                    break;
                }
            }
        }
        if searching {
            scan.write(out)?;
        } else if screen {
            serde_json::to_writer(out, &serde_json::json!({"entries":entries,"next":next}))?;
        } else if list {
            if text.is_empty() {
                text = "没有更多可安全读取的条目。".into()
            }
            out.write_all(text.as_bytes())?;
        } else {
            ensure!(found, "entry")
        }
        Ok(())
    }
}

pub(super) fn run(
    data: &[u8],
    mut args: impl Iterator<Item = String>,
    out: impl Write,
) -> Result<()> {
    let mode = args.next().context("mode")?;
    let mut num = || {
        args.next()
            .context("argument")?
            .parse::<usize>()
            .context("number")
    };
    let req = Request {
        mode: &mode,
        entry: num()?,
        start: num()?,
        size: num()?,
    };
    req.visit(data, out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn paths_are_not_commands() {
        for name in [
            "..",
            "/a/b",
            "../x",
            "a//b",
            "a/../../b",
            "C:/x",
            "a\\b",
            "x\rinput",
        ] {
            assert!(!super::safe(name), "{name}");
        }
        for name in ["./source/main.rs", "word/media/image1.png", "数据 二.csv"] {
            assert!(super::safe(name));
        }
    }
}
