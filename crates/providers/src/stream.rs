use super::{Fault, Result};
use agent_protocol::{Api, Citation};
use serde_json::Value;

#[derive(Default)]
pub struct Output {
    pub deadline_reported: bool,
    pub usage: agent_protocol::usage::Usage,
    pub searched: bool,
    pub search_failed: bool,
    pub proposals: Vec<agent_protocol::runs::Proposal>,
    pub calls: Vec<super::interaction::Call>,
    pub(super) continuation: super::interaction::Continuation,
    pub text: String,
    pub citations: Vec<Citation>,
}
const MAX_RESPONSE: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Decoder {
    pub(super) persistent: bool,
    calls: super::tools::Calls,
    pub(super) enabled: Vec<String>,
    targets: Vec<agent_protocol::runs::Target>,
    pending: Vec<u8>,
    output: Output,
    done: bool,
    stopped: bool,
    total: usize,
}

fn decode(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice(bytes).map_err(|_| Fault::Format)
}

impl Decoder {
    pub(super) fn for_targets(targets: &[agent_protocol::runs::Target]) -> Self {
        Self {
            targets: targets.to_vec(),
            ..Self::default()
        }
    }
    /// Buffer whole SSE lines, not chunks. A TCP split can be in the middle of a code point.
    pub fn push(&mut self, api: Api, bytes: &[u8], mut emit: impl FnMut(&str)) -> Result<bool> {
        self.total += bytes.len();
        if self.total > 32 * 1024 * 1024 {
            return Err(Fault::Size);
        }
        self.pending.extend_from_slice(bytes);
        let mut start = 0;
        let mut events = vec![];
        for (i, &byte) in self.pending.iter().enumerate() {
            if byte != b'\n' {
                continue;
            }
            let line = std::str::from_utf8(&self.pending[start..i])
                .map_err(|_| Fault::Format)?
                .trim();
            start = i + 1;
            if let Some(s) = line.strip_prefix("data:") {
                let s = s.trim();
                if !s.is_empty() {
                    events.push(s.to_string());
                }
            }
        }
        self.pending.drain(..start);
        if self.pending.len() > 8 * 1024 * 1024 {
            return Err(Fault::Size);
        }
        for item in events {
            if item == "[DONE]" {
                if !api.responses() {
                    self.done = true;
                }
                break;
            }
            let prev = self.output.text.len();
            self.event(api, decode(item.as_bytes())?, true)?;
            if self.output.text.len() != prev {
                emit(&self.output.text);
            }
            if self.done {
                break;
            }
        }
        Ok(self.done)
    }

    pub fn finish(mut self) -> Result<Output> {
        if !self.done && !self.stopped {
            return Err(Fault::Incomplete);
        }
        self.output.calls = self.calls.take_local(&self.enabled)?;
        self.output.proposals = self.calls.resolve(&self.targets)?;
        if self.output.text.trim().is_empty()
            && self.output.proposals.is_empty()
            && self.output.calls.is_empty()
        {
            return Err(Fault::Empty);
        }
        Ok(self.output)
    }

    pub fn single(mut self, api: Api, bytes: &[u8]) -> Result<Output> {
        self.event(api, decode(bytes)?, false)?;
        self.done = true;
        self.finish()
    }
    fn cite(&mut self, item: &Value) {
        if self.output.citations.len() >= 40 {
            return;
        }
        let item = if item["url_citation"].is_object() {
            &item["url_citation"]
        } else {
            item
        };
        let Some(mut link) = agent_domain::web::citation(
            item["url"].as_str().unwrap_or_default(),
            item["title"].as_str().unwrap_or_default(),
            item["snippet"].as_str().unwrap_or_default(),
        ) else {
            return;
        };
        link.page_date =
            agent_domain::web::page_date(item["published_at"].as_str().unwrap_or_default());
        if let Some(at) = item["end_index"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= MAX_RESPONSE as u64)
        {
            link.anchors.push(at as usize);
        }
        agent_domain::web::merge(&mut self.output.citations, link);
    }
    fn native_call(&mut self, item: &Value) {
        if !matches!(
            item["type"].as_str(),
            Some("web_search_call" | "deepseek_web_search" | "deepseek_read_url")
        ) {
            return;
        }
        if item["status"] == "failed" {
            self.output.search_failed = true;
            return;
        }
        if item["status"] != "completed" {
            return;
        }
        self.output.searched = true;
        self.cite(&item["page"]);
        for row in item["sources"]
            .as_array()
            .or_else(|| item["action"]["sources"].as_array())
            .into_iter()
            .flatten()
        {
            self.cite(row);
        }
    }
    fn output_items(&mut self, response: &Value) {
        let mut full = String::new();
        self.calls.responses(response);
        self.output
            .continuation
            .responses(response, self.persistent);
        for item in response["output"].as_array().into_iter().flatten() {
            if self.persistent
                && item["type"] == "reasoning_deadline"
                && item["deadline"]
                    .as_str()
                    .is_some_and(|s| s.len() >= 20 && s.contains('T') && s.ends_with('Z'))
            {
                self.output.deadline_reported = true;
            }
            self.native_call(item);
            if item["type"] != "message" || item["phase"] == "commentary" {
                continue;
            }
            for part in item["content"].as_array().into_iter().flatten() {
                if part["type"] == "output_text" || part["type"] == "refusal" {
                    full.push_str(
                        part["text"]
                            .as_str()
                            .or_else(|| part["refusal"].as_str())
                            .unwrap_or_default(),
                    );
                    for cite in part["annotations"].as_array().into_iter().flatten() {
                        self.cite(cite);
                    }
                }
            }
        }
        if !full.is_empty() {
            self.output.text = full;
        }
    }
    fn event(&mut self, api: Api, body: Value, stream: bool) -> Result<()> {
        let data = if body["response"]["usage"].is_object() {
            &body["response"]["usage"]
        } else {
            &body["usage"]
        };
        if let (Some(input), Some(output)) = (
            data["input_tokens"]
                .as_u64()
                .or_else(|| data["prompt_tokens"].as_u64()),
            data["output_tokens"]
                .as_u64()
                .or_else(|| data["completion_tokens"].as_u64()),
        ) {
            // Repeated cumulative snapshots count once. Cache and reasoning are subsets.
            let cached = data["input_tokens_details"]["cached_tokens"]
                .as_u64()
                .or_else(|| data["prompt_tokens_details"]["cached_tokens"].as_u64())
                .or_else(|| data["prompt_cache_hit_tokens"].as_u64())
                .unwrap_or_default()
                .min(input);
            let reasoning = data["output_tokens_details"]["reasoning_tokens"]
                .as_u64()
                .or_else(|| data["completion_tokens_details"]["reasoning_tokens"].as_u64())
                .unwrap_or_default()
                .min(output);
            self.output.usage = agent_protocol::usage::Usage {
                reports: 1,
                input,
                output,
                cached,
                reasoning,
            };
        }
        if !body["error"].is_null() {
            return Err(Fault::Rejected);
        }
        if api.responses() {
            let status = if stream { &body["response"] } else { &body };
            if status["incomplete_details"]["reason"] == "reasoning_deadline_exceeded" {
                return Err(Fault::Deadline);
            }
            if !stream {
                match body["status"].as_str() {
                    Some("failed" | "cancelled") => return Err(Fault::Rejected),
                    Some("incomplete" | "in_progress" | "queued") => return Err(Fault::Incomplete),
                    _ => self.output_items(&body),
                }
            } else {
                match body["type"].as_str() {
                    Some("response.output_text.delta" | "response.refusal.delta") => self
                        .output
                        .text
                        .push_str(body["delta"].as_str().ok_or(Fault::Format)?),
                    Some("response.output_text.annotation.added") => self.cite(&body["annotation"]),
                    Some("response.completed") => {
                        self.output_items(&body["response"]);
                        self.done = true;
                    }
                    Some("response.failed" | "error" | "response.cancelled") => {
                        return Err(Fault::Rejected);
                    }
                    Some("response.incomplete") => return Err(Fault::Incomplete),
                    _ => {}
                }
            }
        } else {
            let choice = &body["choices"][0];
            // DeepSeek streams tool events beside delta. Gateways can forward
            // these without the final server_tool_calls snapshot (or vice versa).
            if api == Api::Deepseek && stream {
                let event = &choice["server_tool_event"];
                if event["type"] == "call_completed" {
                    self.native_call(&event["call"]);
                }
            }
            let message = if stream {
                &choice["delta"]
            } else {
                &choice["message"]
            };
            if api == Api::Deepseek {
                self.output.continuation.deepseek(message)?;
            }
            if let Some(s) = message["content"]
                .as_str()
                .or_else(|| message["refusal"].as_str())
            {
                self.output.text.push_str(s);
            }
            for cite in message["annotations"].as_array().into_iter().flatten() {
                self.cite(cite);
            }
            for step in message["server_tool_calls"]
                .as_array()
                .into_iter()
                .flatten()
            {
                for call in step["calls"].as_array().into_iter().flatten() {
                    self.native_call(call);
                }
            }
            self.calls.chat(message, choice["finish_reason"].as_str())?;
            match choice["finish_reason"].as_str() {
                Some("stop" | "tool_calls") => self.stopped = true,
                Some("length" | "insufficient_system_resource") => return Err(Fault::Incomplete),
                Some("content_filter" | "function_call") => {
                    return Err(Fault::Rejected);
                }
                _ => {}
            }
        }
        if self.output.text.len() > MAX_RESPONSE {
            return Err(Fault::Size);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deepseek_events_are_not_text_and_do_not_duplicate_the_final_snapshot() {
        for (snapshot, failed) in [(false, false), (true, false), (false, true)] {
            let status = if failed { "failed" } else { "completed" };
            let call = serde_json::json!({"type":"deepseek_web_search","status":status,
                "sources":[{"url":"https://example.org/news","title":"日报","published_at":"2026-12-14"}]});
            let mut d = Decoder::default();
            for event in [
                serde_json::json!({"delta":{},"server_tool_event":{"type":"call_started","call":call}}),
                serde_json::json!({"delta":{},"server_tool_event":{"type":"call_completed","call":call}}),
                serde_json::json!({"delta":{"content":"结果"}}),
                serde_json::json!({"delta":{"server_tool_calls": if snapshot {vec![serde_json::json!({"calls":[call]})]} else {vec![]}},"finish_reason":"stop"}),
            ] {
                let bytes = format!("data: {}\n\n", serde_json::json!({"choices":[event]}));
                for byte in bytes.bytes() {
                    d.push(Api::Deepseek, &[byte], |_| {}).unwrap();
                }
            }
            let out = d.finish().unwrap();
            assert_eq!(out.text, "结果");
            assert_eq!(out.searched, !failed);
            assert_eq!(out.search_failed, failed);
            assert_eq!(out.citations.len(), usize::from(!failed));
            if !failed {
                assert_eq!(out.citations[0].page_date, "2026-12-14");
            }
        }
    }
    #[test]
    fn combines_native_annotations_and_reports_only_completed_searches() {
        let row = serde_json::json!({"choices":[{"finish_reason":"stop","message":{
            "content":"请核对",
            "annotations":[{"type":"url_citation","url_citation":{"url":"https://example.org/x","title":"公告","start_index":0,"end_index":3}}],
            "server_tool_calls":[{"calls":[{"type":"deepseek_web_search","status":"completed","sources":[{"url":"https://example.org/x#2","snippet":"早上八点"}]}]}]
        }}]});
        let result = Decoder::default()
            .single(Api::Deepseek, &serde_json::to_vec(&row).unwrap())
            .unwrap();
        assert!(result.searched);
        assert_eq!(result.citations.len(), 1);
        assert_eq!(result.citations[0].anchors, [3]);
        assert_eq!(result.citations[0].excerpt, "早上八点");
    }
    #[test]
    fn response_text_done_does_not_imply_completion() {
        let mut decoder = Decoder::default();
        let data = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"中文🌬\"}\r\n\r\ndata: {\"type\":\"response.output_text.done\"}\n\n";
        let mut out = String::new();
        for byte in data.as_bytes() {
            assert!(
                !decoder
                    .push(Api::Responses, &[*byte], |s| out = s.to_string())
                    .unwrap()
            );
        }
        assert_eq!(out, "中文🌬");
        assert!(matches!(decoder.finish(), Err(Fault::Incomplete)));
    }
    #[test]
    fn private_reasoning_never_becomes_assistant_text() {
        let mut decoder = Decoder::default();
        let data = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"not output\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"42\"}}]}\n\ndata: [DONE]\n\n";
        assert!(
            decoder
                .push(Api::Deepseek, data.as_bytes(), |_| {})
                .unwrap()
        );
        assert_eq!(decoder.finish().unwrap().text, "42");
    }
    #[test]
    fn full_response_handles_citations() {
        let data = r#"{"output":[{"type":"message","content":[{"type":"output_text","text":"42","annotations":[{"url":"https://example.org","title":"原文"},{"url":"javascript:alert(1)"}]}]}]}"#;
        let result = Decoder::default()
            .single(Api::Responses, data.as_bytes())
            .unwrap();
        assert_eq!(result.text, "42");
        assert_eq!(result.citations.len(), 1);
    }
}
