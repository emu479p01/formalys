//! Chat Completions at the address the Master Admin entered: `POST {base}/chat/completions`.
use super::{Dialect, Flow, code_failure, parse_arguments};
use crate::ai::chat::connector::{Failure, Message, Reply, ToolCall, Turn, Usage};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Completions {
    text: String,
    calls: BTreeMap<u64, Call>,
    finish: Option<String>,
    usage: Usage,
}

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    args: String,
}

impl Dialect for Completions {
    fn path(&self) -> &'static str {
        "/chat/completions"
    }

    fn headers(&self, secret: Option<&str>) -> Result<Vec<(&'static str, String)>, Failure> {
        // Local servers often need no key.
        Ok(secret
            .map(|key| vec![("authorization", format!("Bearer {key}"))])
            .unwrap_or_default())
    }

    fn body(&self, turn: &Turn) -> Value {
        let mut body = json!({
            "model": turn.model,
            "messages": messages(turn),
            "max_completion_tokens": turn.max_output_tokens,
            "stream": true,
            "stream_options": {"include_usage": true},
        });
        let tools = tools(turn);
        if !tools.is_empty() {
            body["tools"] = json!(tools);
        }
        body
    }

    fn event(&mut self, data: &Value, on_text: &mut dyn FnMut(&str)) -> Result<Flow, Failure> {
        if data.get("error").is_some() {
            let error = &data["error"];
            let code = error["code"]
                .as_str()
                .or(error["type"].as_str())
                .unwrap_or("");
            return Err(code_failure(code));
        }
        let choice = &data["choices"][0];
        if let Some(part) = choice["delta"]["content"].as_str() {
            self.text.push_str(part);
            on_text(part);
        }
        for part in choice["delta"]["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let call = self
                .calls
                .entry(part["index"].as_u64().unwrap_or(0))
                .or_default();
            if let Some(id) = part["id"].as_str().filter(|id| !id.is_empty()) {
                call.id = id.to_owned();
            }
            if let Some(name) = part["function"]["name"]
                .as_str()
                .filter(|name| !name.is_empty())
            {
                call.name = name.to_owned();
            }
            call.args
                .push_str(part["function"]["arguments"].as_str().unwrap_or(""));
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            self.finish = Some(reason.to_owned());
        }
        if data["usage"].is_object() {
            self.usage = usage(&data["usage"]);
        }
        Ok(Flow::Continue)
    }

    fn finish(&mut self) -> Result<Reply, Failure> {
        let cut = match self.finish.take().ok_or(Failure::Other)?.as_str() {
            "stop" | "tool_calls" | "function_call" => false,
            "length" => true,
            "content_filter" => return Err(Failure::Refused),
            _ => return Err(Failure::Other),
        };
        let mut calls = Vec::new();
        for (index, call) in std::mem::take(&mut self.calls) {
            let id = if call.id.is_empty() {
                format!("call_{index}")
            } else {
                call.id
            };
            match parse_arguments(&call.args) {
                Some(arguments) => calls.push(ToolCall {
                    id,
                    name: call.name,
                    arguments,
                }),
                None if cut => {}
                None => calls.push(ToolCall {
                    id,
                    name: call.name,
                    arguments: json!({}),
                }),
            }
        }
        Ok(Reply {
            text: std::mem::take(&mut self.text),
            calls,
            usage: self.usage,
            opaque: None,
        })
    }
}

fn usage(usage: &Value) -> Usage {
    Usage {
        input_tokens: usage["prompt_tokens"].as_u64().unwrap_or(0),
        output_tokens: usage["completion_tokens"].as_u64().unwrap_or(0),
    }
}

fn messages(turn: &Turn) -> Vec<Value> {
    let mut out = Vec::new();
    if !turn.system.is_empty() {
        out.push(json!({"role": "system", "content": turn.system}));
    }
    for message in &turn.messages {
        match message {
            Message::User(text) => out.push(json!({"role": "user", "content": text})),
            Message::Assistant { text, calls, .. } => {
                if text.is_empty() && calls.is_empty() {
                    continue;
                }
                let content = if text.is_empty() {
                    Value::Null
                } else {
                    json!(text)
                };
                let mut item = json!({"role": "assistant", "content": content});
                if !calls.is_empty() {
                    item["tool_calls"] = calls
                        .iter()
                        .map(|call| {
                            json!({
                                "id": call.id,
                                "type": "function",
                                "function": {"name": call.name, "arguments": call.arguments.to_string()},
                            })
                        })
                        .collect();
                }
                out.push(item);
            }
            Message::ToolResult {
                call_id, content, ..
            } => {
                out.push(json!({"role": "tool", "tool_call_id": call_id, "content": content}));
            }
        }
    }
    out
}

fn tools(turn: &Turn) -> Vec<Value> {
    turn.tools
        .as_array()
        .into_iter()
        .flatten()
        .map(|tool| {
            json!({
                "type": "function",
                "function": {
                    "name": tool["name"],
                    "description": tool["description"],
                    "parameters": tool["inputSchema"],
                },
            })
        })
        .collect()
}
