//! Shared, conservative line breaks for printable A4 material.
pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(crate) fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.into()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

pub(crate) fn wrap_at(chars: &[char]) -> usize {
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
