//! One invocation of the assistant. Transport-specific continuations live
//! only here, in memory. They never enter messages, indexes, logs or backups.
use crate::{Fault, Output, Result};
use agent_protocol::Api;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

#[derive(Default)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Default)]
pub struct ToolResult {
    pub text: String,
    pub images: Vec<(String, Vec<u8>)>,
}

#[derive(Default)]
pub(crate) struct Continuation {
    reasoning: String,
    items: Vec<Value>,
    server: Vec<Value>,
}
impl Continuation {
    pub fn deepseek(&mut self, message: &Value) -> Result<()> {
        if let Some(delta) = message["reasoning_content"].as_str() {
            self.reasoning.push_str(delta);
            if self.reasoning.len() > 4 * 1024 * 1024 {
                return Err(Fault::Size);
            }
        }
        if let Some(calls) = message["server_tool_calls"].as_array() {
            self.server.clone_from(calls)
        }
        Ok(())
    }
    pub fn responses(&mut self, response: &Value, persistent: bool) {
        for item in response["output"].as_array().into_iter().flatten() {
            if persistent {
                // Stateless Responses requests must replay timing items,
                // assistant phases, provider tools and encrypted state in
                // order. Never replay a provider-injected instruction.
                match item["type"].as_str() {
                    Some(
                        "clock_call"
                        | "clock_call_output"
                        | "current_time_reminder"
                        | "reasoning_deadline"
                        | "web_search_call"
                        | "function_call"
                        | "compaction",
                    ) => self.items.push(item.clone()),
                    Some("message") if item["role"] == "assistant" => self.items.push(item.clone()),
                    Some("reasoning") if item["encrypted_content"].is_string() => {
                        let mut opaque = item.clone();
                        if let Some(row) = opaque.as_object_mut() {
                            row.remove("content");
                        }
                        self.items.push(opaque);
                    }
                    _ => (),
                }
                continue;
            }
            match item["type"].as_str() {
                Some("reasoning") if item["encrypted_content"].is_string() => {
                    // An encrypted provider artifact, opaque to this application.
                    self.items.push(json!({"type":"reasoning","summary":[],
                        "encrypted_content":item["encrypted_content"]}));
                }
                Some("function_call") => {
                    let mut call = json!({"type":"function_call","call_id":item["call_id"],
                        "name":item["name"],"arguments":item["arguments"]});
                    if item["namespace"].is_string() {
                        call["namespace"] = item["namespace"].clone()
                    }
                    self.items.push(call);
                }
                _ => {}
            }
        }
    }
}

/// Definitions come from the host, never from a tool reply.
#[derive(Default)]
pub struct Session {
    definitions: Vec<Value>,
    context: Vec<Value>,
    guide: String,
}

impl Session {
    pub fn new(definitions: Vec<Value>, guide: String) -> Self {
        Self {
            definitions,
            guide,
            context: vec![],
        }
    }

    pub fn names(&self) -> Vec<String> {
        self.definitions
            .iter()
            .filter_map(|d| d["name"].as_str().map(str::to_owned))
            .collect()
    }
    pub fn final_answer(&mut self) {
        self.guide.push_str(
            "\n工具可用轮次已用完。请直接交付已取得的结果，如实说明还缺什么，不再发起操作。",
        );
        self.definitions.clear();
    }
    pub(crate) fn apply(&self, api: Api, body: &mut Value) {
        if self.definitions.is_empty() && self.context.is_empty() && self.guide.is_empty() {
            return;
        }
        let responses = api.responses();
        let key = if responses { "input" } else { "messages" };
        if api == Api::Chatgpt {
            let instructions = body["instructions"].as_str().unwrap_or("");
            body["instructions"] = json!(format!("{instructions}\n{}", self.guide));
        }
        if let Some(messages) = body[key].as_array_mut() {
            if api != Api::Chatgpt && !self.guide.is_empty() {
                if messages.first().is_some_and(|m| m["role"] == "system") {
                    let prior = messages[0]["content"].as_str().unwrap_or_default();
                    messages[0]["content"] = json!(format!("{prior}\n{}", self.guide));
                } else {
                    let mut instruction = json!({"role":"system","content":self.guide});
                    if responses {
                        instruction["type"] = json!("message")
                    }
                    messages.insert(0, instruction);
                }
            }
            messages.extend_from_slice(&self.context);
        }
        if self.definitions.is_empty() {
            return;
        }
        let mut tools = body["tools"].take().as_array().cloned().unwrap_or_default();
        let local = self.definitions.iter().map(|d| {
            if responses {
                let mut tool = d.clone();
                tool["type"] = json!("function");
                tool["strict"] = json!(true);
                tool
            } else {
                json!({"type":"function","function":d})
            }
        });
        if api == Api::Chatgpt {
            if let Some(list) = tools
                .iter_mut()
                .find(|t| t["name"] == "workspace")
                .and_then(|t| t["tools"].as_array_mut())
            {
                list.extend(local);
            } else {
                tools.push(json!({"type":"namespace","name":"workspace",
                  "description":"在当前对话的授权范围内查看资料、制作副本和交付结果。",
                  "tools":local.collect::<Vec<_>>()}))
            }
        } else {
            tools.extend(local)
        }
        body["tools"] = json!(tools);
        if responses && body.get("reasoning").is_some() {
            body["include"] = json!(["reasoning.encrypted_content"]);
        }
    }

    pub fn resume(&mut self, api: Api, output: Output, results: Vec<ToolResult>) -> Result<()> {
        if output.calls.len() != results.len() || results.is_empty() {
            return Err(Fault::Tool);
        }
        let responses = api.responses();
        if responses {
            self.context.extend(output.continuation.items);
        } else {
            let requests = output
                .calls
                .iter()
                .map(|c| {
                    json!({"id":c.id,"type":"function",
                "function":{"name":c.name,"arguments":c.arguments}})
                })
                .collect::<Vec<_>>();
            let mut m = json!({"role":"assistant","content":output.text,"tool_calls":requests});
            if api == Api::Deepseek {
                if !output.continuation.reasoning.is_empty() {
                    m["reasoning_content"] = Value::String(output.continuation.reasoning)
                }
                if !output.continuation.server.is_empty() {
                    m["server_tool_calls"] = Value::Array(output.continuation.server)
                }
            }
            self.context.push(m);
        }
        let mut visuals = vec![];
        for (call, result) in output.calls.into_iter().zip(results) {
            if responses {
                self.context.push(
                    json!({"type":"function_call_output","call_id":call.id,"output":result.text}),
                );
            } else {
                self.context
                    .push(json!({"role":"tool","tool_call_id":call.id,"content":result.text}));
            }
            if !result.images.is_empty() {
                visuals.push(json!({"type":if responses{"input_text"}else{"text"},
                    "text":format!("这是刚才读取的图像。{}。继续回答原来的问题。",result.text.chars().take(250).collect::<String>())}));
                for (mime, data) in result.images {
                    let url = format!("data:{mime};base64,{}", STANDARD.encode(data));
                    visuals.push(if responses {
                        json!({"type":"input_image","image_url":url})
                    } else {
                        json!({"type":"image_url","image_url":{"url":url}})
                    });
                }
            }
        }
        if !visuals.is_empty() {
            let mut message = json!({"role":"user","content":visuals});
            if responses {
                message["type"] = json!("message")
            }
            self.context.push(message);
        }
        Ok(())
    }
}
