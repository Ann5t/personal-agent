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

pub fn valid_tool(t: &agent_protocol::runs::Tool) -> bool {
    t.key.len() == 64
        && t.mcp.as_ref().is_none_or(|m| !t.input && valid_mcp(m))
        && t.key.bytes().all(|b| b.is_ascii_hexdigit())
        && visible(&t.title)
        && t.title.chars().count() <= 60
        && !t.title.contains(['\n', '\t'])
        && visible(&t.impact)
        && t.impact.chars().count() <= 240
        && !t.impact.contains(['\n', '\t'])
        && (1..=86400).contains(&t.seconds)
}
pub fn valid_mcp(m: &agent_protocol::runs::McpTool) -> bool {
    (1..=128).contains(&m.name.len())
        && m.name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-. ".contains(&c))
        && visible(&m.name)
        && m.origin.len() <= 256
        && visible(&m.origin)
        && !m.origin.contains(['\n', '\t'])
        && m.fingerprint.len() == 64
        && m.fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
        && m.schema.is_object()
        && m.schema["type"] == "object"
        && m.schema.to_string().len() <= 12 * 1024
}
pub fn valid_target(t: &Target) -> bool {
    t.id.len() <= 70
        && !t.id.is_empty()
        && t.id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
        && visible(&t.name)
        && t.name.chars().count() <= 40
        && !t.name.contains(['\n', '\t'])
        && t.tools.len() <= 12
        && t.tools.iter().all(valid_tool)
        && t.tools.iter().all(|tool| {
            t.tools
                .iter()
                .filter(|v| tool.key == v.key || v.title == tool.title)
                .count()
                == 1
        })
        && match t.platform.as_str() {
            "android" => t.tools.is_empty() && t.runtime == agent_protocol::runs::MOBILE_RUNTIME,
            "windows" | "linux" => {
                t.runtime.starts_with("Python 3.")
                    || (!t.tools.is_empty() && t.runtime == agent_protocol::runs::TOOLS_ONLY)
            }
            _ => false,
        }
        && matches!(t.architecture.as_str(), "aarch64" | "x86_64")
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
    if input.tool.is_some() {
        if let Some(t) = input.local_tool()
            && t.mcp.is_some()
        {
            // Only the unambiguous representation displayed at consent is
            // accepted. An action can never switch between Python and MCP.
            if t.title == input.title
                && input.code.len() <= SCRIPT_LIMIT
                && visible(&input.code)
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&input.code)
                && v.is_object()
                && serde_json::to_string(&v).is_ok_and(|canonical| canonical == input.code)
            {
                return Ok(());
            }
            return Err(Invalid("工具的参数无效，请重新发起。"));
        }
        return if input.code.is_empty()
            && input.local_tool().is_some_and(|v| v.title == input.title)
        {
            Ok(())
        } else {
            Err(Invalid("本机工具内容与登记不符。"))
        };
    }
    if input.target.runtime == agent_protocol::runs::TOOLS_ONLY {
        return Err(Invalid("这台设备只提供已登记的工具，不能运行自定义脚本。"));
    }
    if input.target.platform == "android" && (uses_stream(&input.code) || emits_files(&input.code))
    {
        return Err(Invalid("当前手机仅支持按字节读取输入。"));
    }
    if input.code.len() > SCRIPT_LIMIT || !visible(&input.code) {
        return Err(Invalid("代码需要在 32 KB 内，且不能含有隐藏的控制字符。"));
    }
    Ok(())
}

pub fn needs_data(p: &Proposal) -> bool {
    p.local_tool()
        .map_or_else(|| uses_input(&p.code), |t| t.input)
}
pub fn valid_window(input: &agent_protocol::runs::Input) -> bool {
    input.size >= 0
        && input.window.as_ref().is_none_or(|w| {
            (1..=agent_protocol::runs::MOBILE_WINDOW).contains(&w.length)
                && (0..=input.size - w.length as i64).contains(&w.offset)
        })
}
pub fn fingerprint(ticket: &Ticket) -> Result<String, Invalid> {
    validate_proposal(&ticket.proposal)?;
    if let Some(input) = &ticket.input
        && (!needs_data(&ticket.proposal)
            || input.id.len() != 36
            || input.version <= 0
            || input.name.is_empty()
            || input.name.len() > 1024
            || !valid_window(input)
            || (ticket.proposal.target.platform == "android"
                && input.size_to_send() > agent_protocol::runs::MOBILE_WINDOW as i64)
            || input.expected_digest().len() != 64
            || !input
                .expected_digest()
                .bytes()
                .all(|c| c.is_ascii_hexdigit())
            || input.digest.len() != 64
            || !input.digest.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err(Invalid("未能核对这次计算所用的文件。"));
    }
    let encoded = serde_json::to_vec(ticket).map_err(|_| Invalid("无法确认本次运行的内容。"))?;
    Ok(digest(&encoded))
}

pub fn valid_event(event: &Event) -> bool {
    event.sequence > 0
        && event.sequence <= 250000
        && (event.files.is_empty()
            || event.stage == Stage::Completed
                && event.files.len() <= 12
                && event
                    .files
                    .iter()
                    .all(|f| !f.name.contains('/') && crate::workfiles::portable(&f.name))
                && event.files.iter().map(|f| f.data.len()).sum::<usize>()
                    <= agent_protocol::runs::ARTIFACT_BYTES.div_ceil(3) * 4 + 48)
        && event.stage.reportable()
        && event.output.len() <= OUTPUT_LIMIT
        && event.note.len() <= 512
        && (event.stage != Stage::Running || event.note.is_empty())
}

/// A reserved name in the Python tool contract. Mere occurrence may require
/// a conscious choice but can never authorize attaching a file.
fn token(code: &str, name: &str) -> bool {
    code.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|word| word == name)
}
pub fn uses_input(code: &str) -> bool {
    uses_bytes(code) || uses_stream(code)
}
pub fn uses_bytes(code: &str) -> bool {
    token(code, "input_data")
}
pub fn uses_stream(code: &str) -> bool {
    token(code, "input_file")
}
pub fn emits_files(code: &str) -> bool {
    token(code, "emit")
}
