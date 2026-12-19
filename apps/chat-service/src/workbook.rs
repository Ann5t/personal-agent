//! Local extraction only. Never run macros, recalculate formulas or resolve links.
use anyhow::{Result, ensure};
use calamine::{Data, Reader, Sheet, SheetType, SheetVisible, Xls, Xlsx};
use std::io::Cursor;

pub const OLE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";

fn address((row, col): (u32, u32)) -> String {
    let mut col = u64::from(col) + 1;
    let mut label = String::new();
    while col > 0 {
        col -= 1;
        label.insert(0, char::from(b'A' + (col % 26) as u8));
        col /= 26;
    }
    format!("{label}{}", u64::from(row) + 1)
}

fn display(value: &Data) -> String {
    if let Data::DateTime(dt) = value {
        if dt.is_datetime() {
            let (y, m, d, h, min, s, ms) = dt.to_ymd_hms_milli();
            let mut date = format!("{y:04}-{m:02}-{d:02}");
            if (h, min, s, ms) != (0, 0, 0, 0) {
                date.push_str(&format!(" {h:02}:{min:02}:{s:02}"));
                if ms > 0 {
                    date.push_str(&format!(".{ms:03}"));
                }
            }
            return date;
        }
        return format!("{} 天", dt.as_f64());
    }
    value.to_string()
}

struct Rows<F> {
    emit: F,
    batch: String,
    row: String,
    at: Option<u32>,
    any: bool,
    skipped: bool,
}

impl<F: FnMut(&str) -> Result<()>> Rows<F> {
    fn start_sheet(&mut self, sheet: &Sheet) -> Result<bool> {
        self.finish_row()?;
        self.at = None;
        let read = sheet.typ == SheetType::WorkSheet && sheet.visible == SheetVisible::Visible;
        self.skipped |= !read;
        Ok(read)
    }
    fn finish_row(&mut self) -> Result<()> {
        if !self.row.is_empty() {
            if !self.batch.is_empty() && self.batch.len() + self.row.len() + 1 > 1550 {
                (self.emit)(&self.batch)?;
                self.batch.clear();
            }
            self.batch.push_str(&self.row);
            self.batch.push('\n');
            self.row.clear();
        }
        Ok(())
    }
    fn cell(
        &mut self,
        sheet: &str,
        pos: (u32, u32),
        value: &Data,
        formula: Option<&str>,
    ) -> Result<()> {
        let v = display(value);
        let body = match formula {
            Some(expr) => {
                let result = if v.is_empty() {
                    "未缓存结果".into()
                } else {
                    format!("缓存值 {v}")
                };
                if expr.is_empty() {
                    format!("公式（{result}）")
                } else {
                    format!("公式 ={expr}（{result}）")
                }
            }
            None if v.trim().is_empty() => return Ok(()),
            None => v,
        };
        self.any = true;
        let addr = address(pos);
        let sheet = sheet.replace(['\n', '\r', '\0'], " ");
        let body = body.replace(['\n', '\r', '\0'], " ");
        // Keep sheet and cell coordinates in every excerpt, including a very long cell.
        let mut rest = body.as_str();
        while !rest.is_empty() {
            let n = rest.char_indices().nth(420).map_or(rest.len(), |(i, _)| i);
            let (chunk, next) = rest.split_at(n);
            let cell = format!("{addr}={chunk}");
            if self.at != Some(pos.0) || self.row.len() + cell.len() > 900 {
                self.finish_row()?;
                self.at = Some(pos.0);
            }
            if self.row.is_empty() {
                self.row = format!("【{sheet}】 ");
            } else {
                self.row.push_str("  ");
            }
            self.row.push_str(&cell);
            rest = next;
        }
        Ok(())
    }
    fn finish(mut self) -> Result<()> {
        ensure!(self.any, "no visible spreadsheet cells");
        self.finish_row()?;
        if !self.batch.is_empty() {
            (self.emit)(&self.batch)?;
        }
        if self.skipped {
            (self.emit)("未读取隐藏的工作表或非数据工作表。\n")?;
        }
        Ok(())
    }
}

pub fn read(data: &[u8], emit: impl FnMut(&str) -> Result<()>) -> Result<()> {
    let mut out = Rows {
        emit,
        batch: String::new(),
        row: String::new(),
        at: None,
        any: false,
        skipped: false,
    };
    let source = Cursor::new(data);
    if data.starts_with(OLE) {
        let mut book = Xls::new(source)?;
        for sheet in book.sheets_metadata().to_vec() {
            if !out.start_sheet(&sheet)? {
                continue;
            }
            let values = book.worksheet_range(&sheet.name)?;
            let formulas = book.worksheet_formula(&sheet.name)?;
            // BIFF ranges may start at different coordinates. Merge without shifting formulas.
            let (vr, vc) = values.start().unwrap_or_default();
            let (fr, fc) = formulas.start().unwrap_or_default();
            let mut v = values
                .used_cells()
                .map(|(r, c, d)| ((r as u32 + vr, c as u32 + vc), d))
                .peekable();
            let mut f = formulas
                .used_cells()
                .map(|(r, c, _)| (r as u32 + fr, c as u32 + fc))
                .peekable();
            while let Some(pos) = v
                .peek()
                .map(|p| p.0)
                .into_iter()
                .chain(f.peek().copied())
                .min()
            {
                let value = v.next_if(|p| p.0 == pos).map_or(&Data::Empty, |p| p.1);
                // BIFF formula decompilation can misreport relative columns. Only trust
                // the coordinate of the formula cell and its saved result.
                let expr = f.next_if(|p| *p == pos).map(|_| "");
                out.cell(&sheet.name, pos, value, expr)?;
            }
        }
    } else {
        let mut book = Xlsx::new(source)?;
        for sheet in book.sheets_metadata().to_vec() {
            if !out.start_sheet(&sheet)? {
                continue;
            }
            // A distant non-empty cell must not allocate the entire rectangle in between.
            let mut cells = book.worksheet_cells_reader(&sheet.name)?;
            while let Some(c) = cells.next_cell_with_formula()? {
                out.cell(
                    &sheet.name,
                    c.pos,
                    &Data::from(c.value),
                    c.formula.as_deref(),
                )?;
            }
        }
    }
    out.finish()
}
