//! The Messages API: `POST /v1/messages` with `stream: true`.
use super::{Dialect, Flow, code_failure, parse_arguments};
use crate::ai::chat::connector::{Failure, Message, Reply, Seen, ToolCall, Turn, Usage};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const VERSION: &str = "2023-06-01";

#[derive(Default)]
pub(super) struct Messages {
    blocks: BTreeMap<u64, Block>,
    input: u64,
    output: u64,
    counted_input: bool,
    /// Set by `message_delta`; the figure in `message_start` is only a placeholder.
    counted_output: bool,
    stop: Option<String>,
    done: bool,
}

enum Block {
    Text(String),
    Call {
        id: String,
        name: String,
        args: String,
        /// Set by the provider's `content_block_stop`.
        done: bool,
    },
    /// A thinking block as the API sent it, signature included, for the next call.
    Thinking(Value),
}

impl Dialect for Messages {
    fn path(&self) -> &'static str {
        "/v1/messages"
    }

    fn headers(&self, secret: Option<&str>) -> Result<Vec<(&'static str, String)>, Failure> {
        let key = secret.ok_or(Failure::Auth)?;
        Ok(vec![
            ("x-api-key", key.to_owned()),
            ("anthropic-version", VERSION.to_owned()),
        ])
    }

    fn body(&self, turn: &Turn) -> Value {
        let mut body = json!({
            "model": turn.model,
            "max_tokens": turn.max_output_tokens,
            "messages": messages(turn),
            "stream": true,
        });
        if !turn.system.is_empty() {
            body["system"] = json!(turn.system);
        }
        let tools = tools(turn);
        if !tools.is_empty() {
            body["tools"] = json!(tools);
        }
        body
    }

    fn event(&mut self, data: &Value, on_text: &mut dyn FnMut(&str)) -> Result<Flow, Failure> {
        match data["type"].as_str().unwrap_or("") {
            "message_start" => self.count(&data["message"]["usage"]),
            "content_block_start" => self.start(data, on_text),
            "content_block_delta" => self.delta(data, on_text),
            "content_block_stop" => self.stop_block(data),
            "message_delta" => {
                self.stop = data["delta"]["stop_reason"].as_str().map(str::to_owned);
                self.count(&data["usage"]);
                self.counted_output |= data["usage"]["output_tokens"].is_u64();
            }
            "message_stop" => {
                self.done = true;
                return Ok(Flow::Done);
            }
            "error" => {
                return Err(code_failure(data["error"]["type"].as_str().unwrap_or("")));
            }
            _ => {}
        }
        Ok(Flow::Continue)
    }

    fn seen(&self) -> Seen {
        Seen {
            input: self.counted_input.then_some(self.input),
            output: self.counted_output.then_some(self.output),
            written: self
                .blocks
                .values()
                .map(|block| match block {
                    Block::Text(text) => text.len(),
                    Block::Call { args, .. } => args.len(),
                    Block::Thinking(_) => 0,
                })
                .sum(),
        }
    }

    fn finish(&mut self, _sent: usize) -> Result<Reply, Failure> {
        if !self.done {
            return Err(Failure::Unavailable);
        }
        let cut = match self.stop.as_deref() {
            Some("end_turn" | "stop_sequence" | "tool_use") => false,
            Some("max_tokens") => true,
            Some("refusal") => return Err(Failure::Refused),
            _ => return Err(Failure::Other),
        };
        let mut text = String::new();
        let mut calls = Vec::new();
        let mut opaque = Vec::new();
        for block in std::mem::take(&mut self.blocks).into_values() {
            match block {
                Block::Text(part) => text.push_str(&part),
                Block::Call {
                    id,
                    name,
                    args,
                    done,
                } => {
                    let parsed = parse_arguments(&args);
                    if !done && !cut {
                        return Err(Failure::Other);
                    }
                    // At a token cut-off only a finished call with whole arguments is kept.
                    if cut && (!done || parsed.is_none()) {
                        continue;
                    }
                    let arguments = parsed.unwrap_or_else(|| json!({}));
                    calls.push(ToolCall {
                        id,
                        name,
                        arguments,
                    });
                }
                Block::Thinking(block) => opaque.push(block),
            }
        }
        Ok(Reply {
            text,
            calls,
            usage: Usage {
                input_tokens: self.input,
                output_tokens: self.output,
            },
            opaque: (!opaque.is_empty()).then_some(Value::Array(opaque)),
        })
    }
}

impl Messages {
    fn count(&mut self, usage: &Value) {
        if usage.get("input_tokens").is_some() {
            self.counted_input = true;
            self.input = [
                "input_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
            ]
            .iter()
            .filter_map(|key| usage[*key].as_u64())
            .sum();
        }
        if let Some(output) = usage["output_tokens"].as_u64() {
            self.output = output;
        }
    }

    fn start(&mut self, data: &Value, on_text: &mut dyn FnMut(&str)) {
        let index = data["index"].as_u64().unwrap_or(0);
        let block = &data["content_block"];
        let started = match block["type"].as_str() {
            Some("text") => {
                let text = block["text"].as_str().unwrap_or("").to_owned();
                if !text.is_empty() {
                    on_text(&text);
                }
                Block::Text(text)
            }
            Some("tool_use") => Block::Call {
                id: block["id"].as_str().unwrap_or("").to_owned(),
                name: block["name"].as_str().unwrap_or("").to_owned(),
                args: String::new(),
                done: false,
            },
            Some("thinking") => {
                Block::Thinking(json!({"type": "thinking", "thinking": "", "signature": ""}))
            }
            Some("redacted_thinking") => Block::Thinking(block.clone()),
            _ => return,
        };
        self.blocks.insert(index, started);
    }

    fn stop_block(&mut self, data: &Value) {
        let index = data["index"].as_u64().unwrap_or(0);
        if let Some(Block::Call { done, .. }) = self.blocks.get_mut(&index) {
            *done = true;
        }
    }

    fn delta(&mut self, data: &Value, on_text: &mut dyn FnMut(&str)) {
        let index = data["index"].as_u64().unwrap_or(0);
        let delta = &data["delta"];
        match (self.blocks.get_mut(&index), delta["type"].as_str()) {
            (Some(Block::Text(text)), Some("text_delta")) => {
                let part = delta["text"].as_str().unwrap_or("");
                text.push_str(part);
                on_text(part);
            }
            (Some(Block::Call { args, .. }), Some("input_json_delta")) => {
                args.push_str(delta["partial_json"].as_str().unwrap_or(""));
            }
            (Some(Block::Thinking(block)), Some("thinking_delta")) => {
                append(block, "thinking", delta["thinking"].as_str().unwrap_or(""));
            }
            (Some(Block::Thinking(block)), Some("signature_delta")) => {
                append(
                    block,
                    "signature",
                    delta["signature"].as_str().unwrap_or(""),
                );
            }
            _ => {}
        }
    }
}

fn append(block: &mut Value, key: &str, part: &str) {
    let text = block[key].as_str().unwrap_or("").to_owned() + part;
    block[key] = json!(text);
}

/// Tool results that follow each other share one user turn.
fn messages(turn: &Turn) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut in_results = false;
    for message in &turn.messages {
        match message {
            Message::User(text) => {
                out.push(json!({"role": "user", "content": [{"type": "text", "text": text}]}));
                in_results = false;
            }
            Message::Assistant {
                text,
                calls,
                opaque,
            } => {
                in_results = false;
                let mut blocks: Vec<Value> = match opaque {
                    Some(Value::Array(items)) => items.clone(),
                    _ => Vec::new(),
                };
                if !text.is_empty() {
                    blocks.push(json!({"type": "text", "text": text}));
                }
                for call in calls {
                    blocks.push(json!({"type": "tool_use", "id": call.id, "name": call.name, "input": call.arguments}));
                }
                if !blocks.is_empty() {
                    out.push(json!({"role": "assistant", "content": blocks}));
                }
            }
            Message::ToolResult {
                call_id,
                content,
                is_error,
            } => {
                let block = json!({"type": "tool_result", "tool_use_id": call_id, "content": content, "is_error": is_error});
                if in_results {
                    if let Some(items) = out
                        .last_mut()
                        .and_then(|last| last["content"].as_array_mut())
                    {
                        items.push(block);
                    }
                } else {
                    out.push(json!({"role": "user", "content": [block]}));
                    in_results = true;
                }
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
                "name": tool["name"],
                "description": tool["description"],
                "input_schema": tool["inputSchema"],
                "eager_input_streaming": true,
            })
        })
        .collect()
}
