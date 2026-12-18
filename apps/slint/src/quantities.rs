//! Conservative prose fallback. Explicit math is handled by the Markdown parser.
const NAMES: &[(&str, &str)] = &[
    ("厘米", "cm"),
    ("毫米", "mm"),
    ("纳米", "nm"),
    ("微米", "μm"),
    ("千米", "km"),
    ("米", "m"),
    ("屈光度", "D"),
    ("千克", "kg"),
    ("毫秒", "ms"),
    ("秒", "s"),
    ("赫兹", "Hz"),
    ("安培", "A"),
    ("伏特", "V"),
    ("瓦特", "W"),
    ("焦耳", "J"),
    ("牛顿", "N"),
    ("开尔文", "K"),
    ("帕斯卡", "Pa"),
];
fn symbol(s: &str) -> bool {
    NAMES.iter().any(|&(_, u)| u == s)
        || matches!(
            s,
            "g" | "mg"
                | "mV"
                | "mA"
                | "kW"
                | "mW"
                | "MHz"
                | "GHz"
                | "kHz"
                | "ns"
                | "mol"
                | "rad"
                | "sr"
                | "cd"
                | "C"
                | "F"
                | "T"
                | "H"
                | "Wb"
                | "Ω"
                | "eV"
                | "kJ"
                | "mmol"
                | "kPa"
                | "MPa"
        )
}
fn power(c: char) -> Option<char> {
    "⁰¹²³⁴⁵⁶⁷⁸⁹⁻⁺"
        .chars()
        .position(|v| v == c)
        .map(|i| b"0123456789-+"[i] as char)
}
fn valid_exponent(s: &str) -> bool {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

// Normalize only an explicit thin space between recognized upright unit factors.
// Retain the unmodified TeX for selection and copy.
pub(crate) fn products(src: &str) -> std::borrow::Cow<'_, str> {
    if !src.contains(r"\mathrm{") || !src.contains(r"\,") {
        return src.into();
    }
    let mut out = String::new();
    let mut tail = src;
    while let Some((before, body)) = tail.split_once(r"\mathrm{") {
        out.push_str(before);
        out.push_str(r"\mathrm{");
        let mut depth = 0;
        let Some(end) = body.char_indices().find_map(|(i, c)| {
            match c {
                '{' => depth += 1,
                '}' if depth == 0 => return Some(i),
                '}' => depth -= 1,
                _ => (),
            }
            None
        }) else {
            return src.into();
        };
        let inside = &body[..end];
        if inside.contains(r"\,")
            && inside.split(r"\,").all(|v| {
                let (name, exp) = v.split_once('^').unwrap_or((v, "1"));
                symbol(name)
                    && valid_exponent(
                        exp.strip_prefix('{')
                            .and_then(|e| e.strip_suffix('}'))
                            .unwrap_or(exp),
                    )
            })
        {
            out.push_str(&inside.replace(r"\,", r"\cdot "));
        } else {
            out.push_str(inside);
        }
        tail = &body[end..];
    }
    out.push_str(tail);
    out.into()
}
fn unit(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut factor = true;
    let mut group = false;
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if !factor {
            match c {
                '·' | '⋅' => out.push_str(r"\cdot "),
                '/' => out.push('/'),
                ')' if group => {
                    out.push(')');
                    group = false;
                    rest = &rest[1..];
                    continue;
                }
                _ => return None,
            }
            rest = &rest[c.len_utf8()..];
            factor = true;
            continue;
        }
        if c == '(' && !group {
            group = true;
            out.push('(');
            rest = &rest[1..];
            continue;
        }
        let end =
            rest.trim_start_matches(|v: char| v.is_ascii_alphabetic() || matches!(v, 'μ' | 'Ω'));
        let name = &rest[..rest.len() - end.len()];
        if !symbol(name) {
            return None;
        }
        out.push_str(&match name {
            "μm" => r"\mu m",
            "Ω" => r"\Omega",
            _ => name,
        });
        rest = end;
        factor = false;
        let exp = if let Some(after) = rest.strip_prefix('^') {
            let end = after
                .trim_start_matches(['-', '+'])
                .trim_start_matches(|c: char| c.is_ascii_digit());
            rest = end;
            Some(after[..after.len() - end.len()].to_string())
        } else {
            let end = rest.trim_start_matches(|c| power(c).is_some());
            let val = &rest[..rest.len() - end.len()];
            rest = end;
            (!val.is_empty()).then(|| val.chars().filter_map(power).collect())
        };
        if let Some(e) = exp {
            if !valid_exponent(&e) {
                return None;
            }
            out.push_str(&format!("^{{{e}}}"))
        }
    }
    (!factor && !group).then_some(out)
}

pub fn measurements(text: &str) -> impl Iterator<Item = (std::ops::Range<usize>, String)> + '_ {
    text.char_indices().filter_map(move |(start, c)| {
        let prefix = &text[..start];
        let tail = &text[start..];
        if matches!(c, '（' | '(') {
            let (_, sym) = NAMES
                .iter()
                .find(|(name, _)| prefix.trim_end().ends_with(name))?;
            let body = &tail[c.len_utf8()..];
            let close = if c == '（' { '）' } else { ')' };
            if body.strip_prefix(sym)?.starts_with(close) {
                let off = start + c.len_utf8();
                return Some((off..off + sym.len(), format!(r"\mathrm{{{sym}}}")));
            }
            return None;
        }
        if !(c.is_ascii_digit() || "+-−".contains(c))
            || prefix.ends_with(|c: char| c.is_ascii_alphanumeric() || "._/^+-−".contains(c))
        {
            return None;
        }
        let digits = |c: char| c.is_ascii_digit();
        let unsigned = tail.strip_prefix(['+', '-', '−']).unwrap_or(tail);
        if !unsigned.starts_with(digits) {
            return None;
        }
        let mut rest = unsigned.trim_start_matches(digits);
        if let Some(frac) = rest.strip_prefix('.') {
            if !frac.starts_with(digits) {
                return None;
            }
            rest = frac.trim_start_matches(digits);
        }
        let end = text.len() - rest.len();
        let mut num = text[start..end].replace('−', "-");
        // Match the exponent as part of the same box, never as another quantity.
        if let Some(scale) = rest
            .trim_start()
            .strip_prefix('×')
            .and_then(|v| v.trim_start().strip_prefix("10"))
        {
            let next = scale.trim_start_matches(|c| power(c).is_some());
            let exp: String = scale[..scale.len() - next.len()]
                .chars()
                .filter_map(power)
                .collect();
            if !valid_exponent(&exp) {
                return None;
            }
            num.push_str(&format!(r"\times 10^{{{exp}}}"));
            rest = next;
        }
        let end = text.len() - rest.len();
        let units = rest.trim_start_matches([' ', '\u{a0}', '\u{202f}']);
        if NAMES.iter().any(|(name, _)| units.starts_with(name)) {
            return Some((start..end, num));
        }
        if units.len() == rest.len() {
            return None;
        }
        let after = units.trim_start_matches(|v: char| {
            v.is_ascii_alphanumeric()
                || "μΩ·⋅/^_+-⁻⁺".contains(v)
                || power(v).is_some()
                || v == '('
                || v == ')'
        });
        let mut raw = &units[..units.len() - after.len()];
        if raw.ends_with(')') && !raw.contains('(') {
            raw = &raw[..raw.len() - 1]
        }
        let tex = unit(raw)?;
        Some((
            start..text.len() - units.len() + raw.len(),
            format!(r"{num}\,\mathrm{{{tex}}}"),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scientific_notation_and_products() {
        let s = "约 3.00 × 10⁸ m/s，另有 6 × 10⁻³ W/m²";
        let parts: Vec<_> = measurements(s).collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(&s[parts[0].0.clone()], "3.00 × 10⁸ m/s");
        assert!(parts[1].1.contains("10^{-3}"));
        assert_eq!(
            products(r"2\,\mathrm{m\,s^{-1}}"),
            r"2\,\mathrm{m\cdot s^{-1}}"
        );
        assert_eq!(products(r"\mathrm{a\,b}"), r"\mathrm{a\,b}");
    }
    #[test]
    fn complete_units_or_no_guess() {
        let s = "光强 4 W/m²，加速度 −9.81 m/s²，比热 4200 J/(kg·K)，长 20 厘米，+5 屈光度（D），2 kg·m/s^2";
        let values: Vec<_> = measurements(s)
            .map(|(r, t)| {
                assert!(crate::render::formula(&t).is_some(), "{t}");
                &s[r]
            })
            .collect();
        assert_eq!(
            values,
            [
                "4 W/m²",
                "−9.81 m/s²",
                "4200 J/(kg·K)",
                "20",
                "+5",
                "D",
                "2 kg·m/s^2"
            ]
        );
        for s in [
            "20 章 2026 年",
            "A12 m",
            "1 m/abc",
            "2 m^",
            "3 kg/(s",
            "4 m/s²/unknown",
            "5 m/s^-",
            "6 m^2s",
            "7 m/",
        ] {
            assert!(measurements(s).next().is_none(), "{s}");
        }
    }
}
