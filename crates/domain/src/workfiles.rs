//! File names accepted in generated bundles and isolated execution copies.
//! Reject Windows devices on all platforms, including reserved Unicode suffixes.
pub fn portable(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 225
        && path.split('/').all(|segment| {
            let name = segment
                .split('.')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !segment.is_empty()
                && segment == segment.trim()
                && !segment.ends_with('.')
                && !matches!(
                    name.as_str(),
                    "con" | "nul" | "prn" | "aux" | "conin$" | "conout$" | "clock$"
                )
                && !((name.starts_with("com") || name.starts_with("lpt"))
                    && name.chars().count() == 4
                    && name.ends_with(|c: char| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³')))
                && !segment.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                && !segment.chars().any(|c| {
                    c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn portable_on_windows_and_linux() {
        for p in [
            "COM¹.txt",
            "../escape",
            "a/conout$.txt",
            "c:read",
            "x.X:stream",
            "foo/./x",
            "a/LPT²",
        ] {
            assert!(!super::portable(p));
        }
        assert!(super::portable("示例 1/lib/test.py"));
    }
}
