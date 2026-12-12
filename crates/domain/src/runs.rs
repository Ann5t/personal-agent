use crate::{Invalid, digest};
use agent_protocol::runs::{Event, OUTPUT_LIMIT, Proposal, SCRIPT_LIMIT, Stage, Target, Ticket};

fn visible(value: &str) -> bool {
    !value.trim().is_empty()
        && !value.chars().any(|ch| {
            matches!(ch,
        '\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{2069}'|'\u{feff}')
                || ch.is_control() && !matches!(ch, '\n' | '\t')
        })
}

pub fn valid_target(t: &Target) -> bool {
    t.id.len() <= 70
        && !t.id.is_empty()
        && t.id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
        && visible(&t.name)
        && t.name.chars().count() <= 40
        && !t.name.contains(['\n', '\t'])
        && matches!(t.platform.as_str(), "windows" | "linux")
        && matches!(t.architecture.as_str(), "aarch64" | "x86_64")
        && t.runtime.starts_with("Python 3.")
        && t.runtime.len() <= 32
        && t.runtime
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b' '))
}

pub fn validate_proposal(input: &Proposal) -> Result<(), Invalid> {
    if !valid_target(&input.target) {
        return Err(Invalid("执行设备或运行环境已变化，请重新选择。"));
    }
    if input.title.chars().count() > 100
        || !visible(&input.title)
        || input.title.contains(['\n', '\t'])
    {
        return Err(Invalid("请说明这次计算的用途。"));
    }
    if input.code.len() > SCRIPT_LIMIT || !visible(&input.code) {
        return Err(Invalid("代码需要在 32 KB 内，且不能含有隐藏的控制字符。"));
    }
    Ok(())
}

pub fn fingerprint(ticket: &Ticket) -> Result<String, Invalid> {
    validate_proposal(&ticket.proposal)?;
    let encoded = serde_json::to_vec(ticket).map_err(|_| Invalid("无法确认本次运行的内容。"))?;
    Ok(digest(&encoded))
}

pub fn valid_event(event: &Event) -> bool {
    event.sequence > 0
        && event.sequence <= 1000
        && event.stage.reportable()
        && event.output.len() <= OUTPUT_LIMIT
        && event.note.len() <= 512
        && (event.stage != Stage::Running || event.note.is_empty())
}
