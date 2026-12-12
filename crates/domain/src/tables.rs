//! Only rectangular, purely numeric results get a CSV filename and chart.
//! Unstructured text is always available in the original form.
use agent_protocol::runs::{OUTPUT_LIMIT, Table};
use std::collections::HashSet;

fn heading(value: &str) -> bool {
    value.chars().next().is_some_and(char::is_alphabetic)
        && value.chars().count() <= 60
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || " _-()（）[]/%°·.²³".contains(c))
}

fn number(value: &str) -> bool {
    if value.len() > 64
        || !value
            .bytes()
            .all(|c| c.is_ascii_digit() || b"+-.eE".contains(&c))
    {
        return false;
    }
    value.parse::<f64>().is_ok_and(|n| {
        n.is_finite()
            && n.abs() <= 1e150
            && (n == 0. || n.abs() >= 1e-150)
            && (n != 0.
                || !value
                    .split(['e', 'E'])
                    .next()
                    .unwrap_or_default()
                    .bytes()
                    .any(|b| matches!(b, b'1'..=b'9')))
    })
}

/// File lists get a short database excerpt, not the whole spreadsheet.
/// Never report an estimated column or row count for a partial record.
pub fn summary(text: &str) -> Option<String> {
    let (header, _) = text.split_once('\n')?;
    let headers = header
        .split(',')
        .map(|s| s.trim().trim_matches('"'))
        .collect::<Vec<_>>();
    if !(2..=12).contains(&headers.len()) || !headers.iter().all(|s| heading(s)) {
        return None;
    }
    Some(crate::summary(&headers.join(" · "), 100))
}

pub fn parse(text: &str) -> Option<Table> {
    if text.len() > OUTPUT_LIMIT || text.contains(['\t', '\0', ';']) {
        return None;
    }
    let mut parser = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .flexible(false)
        .from_reader(text.as_bytes());
    let header = parser.headers().ok()?;
    if !(2..=12).contains(&header.len())
        || !header.iter().all(heading)
        || header.iter().collect::<HashSet<_>>().len() != header.len()
    {
        return None;
    }
    let headers = header.iter().map(str::to_owned).collect();
    let mut rows = Vec::new();
    for row in parser.records() {
        let row = row.ok()?;
        if rows.len() >= 2048 || !row.iter().all(number) {
            return None;
        }
        rows.push(row.iter().map(str::to_owned).collect());
    }
    (!rows.is_empty()).then_some(Table { headers, rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_original_decimals_including_negative_and_non_monotonic() {
        assert_eq!(
            summary("时间 (s),读数 (mV)\n1,2\n").as_deref(),
            Some("时间 (s) · 读数 (mV)")
        );
        assert!(summary("时间 (s),不完整").is_none());
        let table = parse("\u{feff}时间 (s),电流/mA,读数 (%)\r\n2,-0.00100,6.31e2\r\n1,0,0.04\r\n")
            .unwrap();
        assert_eq!(table.headers, ["时间 (s)", "电流/mA", "读数 (%)"]);
        assert_eq!(table.rows[0], ["2", "-0.00100", "6.31e2"]);
        assert_eq!(table.rows.len(), 2);
    }
    #[test]
    fn ambiguous_or_untrusted_spreadsheet_cells_stay_text() {
        for data in [
            "1,2\n3,4",
            "x,y\n3,4,5",
            "x\n1\n2",
            "x,y\n",
            "x,y\n1,=a1",
            "@x,y\n0,1",
            "x,y\n1,+1+1",
            "x,y\n1,1e-400",
            "x,x\n1,2",
            "x,y\n3,NaN",
            "x,y\n4,Inf",
            "x,y\n1,2\nfinished",
            "x,y\n0,\t1",
            "x,y\n1,2\n3,\n",
            "x,y\n1,1\u{200b}",
            "x;=1,y\n1,2",
        ] {
            assert!(parse(data).is_none(), "unexpected {data:?}");
        }
        assert!(parse(&format!("x,y\n{}", "1,2\n".repeat(2049))).is_none());
    }
}
