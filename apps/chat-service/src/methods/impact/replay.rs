//! A model can point to evidence. It cannot supply a verdict, permission,
//! an unrecorded input, a new price, an executable program or the new value.
use super::*;
use std::collections::HashSet;

pub(super) struct Fault {
    pub issue: String,
    pub reason: String,
    pub witness: Option<i64>,
    old: String,
    new: String,
}

pub(super) struct Case {
    pub turn: i64,
    pub kind: &'static str,
    pub detail: String,
    pub linked: Option<i64>,
}

fn numeric(c: char) -> bool {
    c.is_ascii_digit() || c == '.'
}

fn exact(haystack: &str, needle: &str) -> bool {
    !needle.is_empty()
        && !needle.contains('…')
        && haystack.match_indices(needle).any(|(i, _)| {
            let before = haystack[..i].chars().next_back();
            let after = haystack[i + needle.len()..].chars().next();
            !(needle.starts_with(numeric)
                && before.is_some_and(|c| numeric(c) || matches!(c, '-' | '−' | '+' | 'e' | 'E'))
                || needle.ends_with(numeric)
                    && after.is_some_and(|c| numeric(c) || matches!(c, '%' | '％' | 'e' | 'E')))
        })
}

fn sentence<'a>(row: &'a Value, cited: &str) -> Option<&'a str> {
    ["input", "answer"]
        .iter()
        .filter_map(|k| row[*k].as_str())
        .flat_map(|s| s.split(['。', '！', '？', '；', '\n', '!', '?', ';']))
        .map(str::trim)
        .find(|s| {
            s.chars().count() <= 280
                && exact(s, cited.trim_end_matches(['。', '！', '；', ';']))
                && ![
                    "没有采用",
                    "不采用",
                    "未采用",
                    "否决",
                    "不用",
                    "假如",
                    "如果",
                    "举例",
                    "假设",
                    "放弃",
                    "取消",
                    "不选",
                    "淘汰",
                    "未选择",
                    "〔节选〕",
                ]
                .iter()
                .any(|term| s.contains(term))
        })
}
fn decimal(s: &str) -> Option<f64> {
    if s.len() > 15
        || !s.starts_with(|c: char| c.is_ascii_digit())
        || !s.ends_with(|c: char| c.is_ascii_digit())
        || !s.chars().all(numeric)
    {
        return None;
    }
    s.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n <= 1e12)
}
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-10 * a.abs().max(b.abs()).max(1.)
}
fn value(n: f64) -> Option<String> {
    let s = format!("{n:.10}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if !same(s.parse::<f64>().ok()?, n) {
        return None;
    }
    Some(s.to_owned())
}

// Only a single explicit operation on two non-negative decimal literals.
// An excerpt of a longer operation (including a sign or exponent) is invalid.
struct Formula<'a> {
    left: &'a str,
    right: &'a str,
    op: char,
    answer: &'a str,
}
impl<'a> Formula<'a> {
    fn parse(raw: &'a str, source: &str) -> Option<Self> {
        let adjacent = |c| numeric(c) || "+-−*/×÷=＝^%％()（）".contains(c);
        if raw.len() > 96
            || !source.match_indices(raw).any(|(pos, _)| {
                !source[..pos].trim_end().ends_with(adjacent)
                    && !source[pos + raw.len()..].trim_start().starts_with(adjacent)
            })
        {
            return None;
        }
        let (lhs, ans) = raw.split_once(['=', '＝'])?;
        let op = lhs.chars().find(|c| "+-*/×÷−".contains(*c))?;
        let (a, b) = lhs.split_once(op)?;
        let f = Self {
            left: a.trim(),
            right: b.trim(),
            answer: ans.trim(),
            op,
        };
        for x in [f.left, f.right, f.answer] {
            decimal(x)?;
        }
        Some(f)
    }
    fn eval(&self, a: &str, b: &str) -> Option<f64> {
        let (a, b) = (decimal(a)?, decimal(b)?);
        let v = match self.op {
            '+' => a + b,
            '-' | '−' => a - b,
            '×' | '*' => a * b,
            '÷' | '/' if b > 0. => a / b,
            _ => return None,
        };
        (v.is_finite() && v.abs() <= 1e12).then_some(v)
    }
}

fn rules(data: &Value) -> impl Iterator<Item = &str> {
    let m = &data["method"];
    m["principle"].as_str().into_iter().chain(
        m["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    )
}

impl Fault {
    pub fn check(data: &Value, fault: &Value) -> Option<Self> {
        let rule = text(fault, "rule", 300).ok()?;
        let source = rules(data).find(|s| s.trim() == rule)?;
        if source.contains(['?', '？', '≈', '≠'])
            || [
                "假如",
                "错误示例",
                "反例",
                "不能",
                "不要",
                "避免",
                "并非",
                "近似",
                "约等",
                "举例",
                "假设",
            ]
            .iter()
            .any(|x| source.contains(x))
        {
            return None;
        }
        let (old, new, witness, reason) = if let Some(raw) = fault["equation"].as_str() {
            let eq = Formula::parse(raw, source)?;
            let correct = eq.eval(eq.left, eq.right)?;
            let recorded = decimal(eq.answer)?;
            let tolerance = 0.5_f64
                * 10_f64.powi(-(eq.answer.split_once('.').map_or(0, |(_, z)| z.len()) as i32));
            // A correctly rounded result is not an error.
            if correct <= 0. || same(correct, recorded) || (correct - recorded).abs() <= tolerance {
                return None;
            }
            let new = value(correct)?;
            if !same(decimal(&new)?, correct) {
                return None;
            }
            (
                eq.answer.to_owned(),
                new.clone(),
                None,
                format!(
                    "原方法写的是「{rule}」。按算式复算，{raw} 中的 {} 应为 {new}。",
                    eq.answer
                ),
            )
        } else {
            let seq = fault["correction"].as_i64()?;
            let correction = data["corrections"]
                .as_array()?
                .iter()
                .find(|c| c["turn"] == seq)?["text"]
                .as_str()?;
            let old = text(fault, "old", 80).ok()?;
            let new = text(fault, "new", 80).ok()?;
            if !exact(source, old)
                || old == new
                || !["应改为", "应为", "应该是", "应当是"]
                    .iter()
                    .any(|rel| exact(correction, &format!("{old}{rel}{new}")))
            {
                return None;
            }
            (
                old.to_owned(),
                new.to_owned(),
                Some(seq),
                format!(
                    "原方法写的是「{rule}」。你在消息 {seq} 更正了当时的依据，{old} 应为 {new}。"
                ),
            )
        };
        // Stable across rephrasing, whitespace and duplicate reports.
        let issue = key(&format!("{}|{old}|{new}", data["fingerprint"]));
        Some(Self {
            issue,
            old,
            new,
            witness,
            reason,
        })
    }

    fn recalculate(&self, equation: &str, result: &str, prompt: &str) -> Option<String> {
        let f = Formula::parse(equation, result)?;
        // Exactly one coefficient is replaced. Everything else must be in
        // the original input, including the sign and decimal boundaries.
        let (a, b, input) = match (f.left == self.old, f.right == self.old) {
            (true, false) => (self.new.as_str(), f.right, f.right),
            (false, true) => (f.left, self.new.as_str(), f.left),
            _ => return None,
        };
        if !exact(prompt, input) || !same(f.eval(f.left, f.right)?, decimal(f.answer)?) {
            return None;
        }
        let recomputed = f.eval(a, b)?;
        if same(recomputed, decimal(f.answer)?) {
            return None;
        }
        let unit = result
            .split_once(equation)?
            .1
            .trim_start()
            .split(|c: char| !c.is_alphabetic() && !matches!(c, '²' | '³' | '°' | '/'))
            .next()?;
        let unit = match unit {
            "mm" | "cm" | "m" | "km" | "nm" | "μm" | "µm" | "mm²" | "cm²" | "m²" | "m³" | "kg"
            | "g" | "V" | "mV" | "A" | "mA" | "W" | "°" | "°C" | "K" | "Hz" | "kHz" | "MHz"
            | "ms" | "s" | "m/s" | "m/s²" | "元" => format!(" {unit}"),
            _ => String::new(),
        };
        Some(format!(
            "复算后，{a}{}{b}={}{unit}。",
            f.op,
            value(recomputed)?
        ))
    }

    fn assess(&self, actual: &Value, proposal: &Value) -> Option<Case> {
        let turn = actual["turn"].as_i64()?;
        let input = text(proposal, "input", 220).ok()?;
        let conclusion = text(proposal, "conclusion", 260).ok()?;
        let prompt = actual["input"].as_str()?;
        let answer = actual["answer"].as_str()?;
        if !exact(prompt, input) || !exact(answer, conclusion) {
            return None;
        }
        let mut linked = None;
        let mut kind = "unknown";
        let mut reason = "缺少可独立核对的原始计算或判断条件。".to_owned();
        let quote = format!("当时的输入「{input}」，结论「{conclusion}」。");
        let mut direct = false;
        if let Some(eq) = proposal["equation"].as_str()
            && conclusion.contains(eq)
            && let Some(proof) = self.recalculate(eq, answer, input)
        {
            reason = proof;
            kind = "number";
            direct = true;
        }
        let premise = proposal["premise"].as_str().unwrap_or("");
        let explicit =
            self.witness.is_some() && premise.contains(&self.old) && exact(answer, premise);
        let numeric_dependency = direct
            && proposal["equation"]
                .as_str()
                .and_then(|s| Formula::parse(s, answer))
                .is_some_and(|f| exact(premise, f.answer));
        if (numeric_dependency || explicit)
            && let Some(dest) = proposal["next"].as_i64()
            && let Some(row) = actual["downstream"]
                .as_array()?
                .iter()
                .find(|x| x["turn"] == dest)
            && let Some(cited) = proposal["quote"]
                .as_str()
                .filter(|s| (4..=200).contains(&s.chars().count()))
            && premise.chars().count() >= 3
            && conclusion.contains(premise)
            && cited.contains(premise)
            && [
                "采用", "选择", "选用", "方案", "依据", "所以", "因此", "决定",
            ]
            .iter()
            .any(|w| cited.contains(w))
            && let Some(full) = sentence(row, cited)
        {
            if !direct {
                reason.clear()
            }
            reason += &format!("消息 {dest} 写了「{full}」，其判断前提「{premise}」需要重核。");
            linked = Some(dest);
            kind = "route";
        } else if !direct
            && proposal["kind"] == "unchanged"
            && !answer.contains(&self.old)
            && !input.contains(&self.old)
            && !prompt.contains("〔节选〕")
            && !answer.contains("〔节选〕")
            && let Ok(why) = text(proposal, "why", 180)
        {
            kind = "unchanged";
            reason = format!("助手的判断　{why}");
        }
        Some(Case {
            turn,
            kind,
            linked,
            detail: quote + &reason,
        })
    }

    pub fn cases(&self, data: &Value, advice: &Value) -> Vec<Case> {
        let proposed = advice["cases"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut seen = HashSet::new();
        data["uses"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|actual| {
                let turn = actual["turn"].as_i64()?;
                if !seen.insert(turn) {
                    return None;
                }
                Some(
                    proposed
                        .iter()
                        .find(|v| v["turn"] == turn)
                        .and_then(|p| self.assess(actual, p))
                        .unwrap_or_else(|| Case {
                            turn,
                            kind: "unknown",
                            linked: None,
                            detail: "没有找到足够的原始输入和结论，暂时不能判断影响。".into(),
                        }),
                )
            })
            .collect()
    }
}

impl Case {
    pub fn label(&self) -> &'static str {
        match self.kind {
            "unchanged" => "未见影响",
            "number" => "数值需要修正",
            "route" => "路线可能改变",
            _ => "证据不足",
        }
    }
}
