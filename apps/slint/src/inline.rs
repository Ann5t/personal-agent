//! Selectable inline notation. Leave unfamiliar structures to the display renderer.
use ratex_parser::ParseNode as N;

pub fn notation(src: &str) -> Option<String> {
    if !src.contains(['\\', '^', '_', '{', '}']) {
        return Some(src.to_owned());
    }
    let tree = ratex_parser::parse(src).ok()?;
    sequence(&tree)
}
fn sequence(nodes: &[N]) -> Option<String> {
    let mut out = String::new();
    for n in nodes {
        out.push_str(&symbol(n)?);
    }
    Some(out)
}
fn script(node: &N, upper: bool) -> Option<String> {
    let s = symbol(node)?;
    let (from, to) = if upper {
        ("0123456789+-−=()ni", "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁻⁼⁽⁾ⁿⁱ")
    } else {
        (
            "0123456789+-−=()aehijklmnoprstuvx",
            "₀₁₂₃₄₅₆₇₈₉₊₋₋₌₍₎ₐₑₕᵢⱼₖₗₘₙₒₚᵣₛₜᵤᵥₓ",
        )
    };
    let converted: Option<String> = s
        .chars()
        .map(|ch| to.chars().nth(from.chars().position(|x| x == ch)?))
        .collect();
    converted.or_else(|| {
        let op = if upper { '^' } else { '_' };
        if s.chars().count() == 1 {
            Some(format!("{op}{s}"))
        } else {
            Some(format!("{op}({s})"))
        }
    })
}
fn symbol(n: &N) -> Option<String> {
    match n {
        N::Kern { dimension, .. } => Some(if dimension.number > 0. { " " } else { "" }.into()),
        N::Accent { label, base, .. } if label == "\\bar" => {
            let value = symbol(base)?;
            (value.chars().count() == 1).then(|| format!("{value}\u{0305}"))
        }
        N::OrdGroup { body, .. } | N::Text { body, .. } => sequence(body),
        N::Font { font, body, .. } if font == "mathrm" => symbol(body),
        N::SupSub {
            base: Some(base),
            sup,
            sub,
            ..
        } => {
            let mut s = symbol(base)?;
            if s.chars().count() > 1 && matches!(base.as_ref(), N::OrdGroup { .. }) {
                return None;
            }
            if let Some(b) = sub {
                s.push_str(&script(b, false)?);
            }
            if let Some(b) = sup {
                s.push_str(&script(b, true)?);
            }
            Some(s)
        }
        N::Atom { text, .. }
        | N::MathOrd { text, .. }
        | N::TextOrd { text, .. }
        | N::SpacingNode { text, .. } => Some(
            match text.as_str() {
                "\\%" => "%",
                "\\degree" => "°",
                "\\rho" => "ρ",
                "\\epsilon" => "ϵ",
                "\\eta" => "η",
                "\\Delta" => "Δ",
                "\\delta" => "δ",
                "\\lambda" => "λ",
                "\\pi" => "π",
                "\\ell" => "ℓ",
                "\\tau" => "τ",
                "\\omega" => "ω",
                "\\nu" => "ν",
                "\\theta" => "θ",
                "\\phi" => "ϕ",
                "\\alpha" => "α",
                "\\beta" => "β",
                "\\gamma" => "γ",
                "\\mu" => "μ",
                "\\sigma" => "σ",
                "\\times" => "×",
                "\\cdot" => "·",
                "\\pm" => "±",
                "\\approx" => "≈",
                "\\sim" => "∼",
                "\\le" | "\\leq" => "≤",
                "\\ge" | "\\geq" => "≥",
                "\\ne" | "\\neq" => "≠",
                "\\infty" => "∞",
                "\\to" => "→",
                "\\," | "\\;" | "\\:" | "\\ " => " ",
                "\\!" => "",
                s if !s.contains('\\') => s,
                command => {
                    let ch = ratex_font::get_math_symbol(command)
                        .or_else(|| ratex_font::get_text_symbol(command))?
                        .codepoint?;
                    if ch.is_control()
                        || matches!(ch, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10fffd}')
                    {
                        return None;
                    }
                    return Some(ch.to_string());
                }
            }
            .into(),
        ),
        _ => None,
    }
}
