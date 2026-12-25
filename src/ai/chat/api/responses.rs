//! The Responses API: `POST /v1/responses`, stored off, with streamed events.
use super::{Dialect, Flow, code_failure, parse_arguments};
use crate::ai::chat::connector::{Failure, Message, Reply, Seen, ToolCall, Turn, Usage};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Responses {
    text: String,
    calls: BTreeMap<u64, Call>,
    reasoning: Vec<Value>,
    usage: Usage,
    counted: (bool, bool),
    refused: bool,
    outcome: Option<Outcome>,
}

#[derive(Default)]
struct Call {
    call_id: String,
    name: String,
    args: String,
    /// Set by the provider's `output_item.done` with a completed status.
    done: bool,
}

enum Outcome {
    Completed,
    Incomplete(String),
}

impl Dialect for Responses {
    fn path(&self) -> &'static str {
        "/v1/responses"
    }

    fn headers(&self, secret: Option<&str>) -> Result<Vec<(&'static str, String)>, Failure> {
        let key = secret.ok_or(Failure::Auth)?;
        Ok(vec![("authorization", format!("Bearer {key}"))])
    }

    fn body(&self, turn: &Turn) -> Value {
        let mut body = json!({
            "model": turn.model,
            "input": input(turn),
            "max_output_tokens": turn.max_output_tokens,
            "store": false,
            "include": ["reasoning.encrypted_content"],
            "stream": true,
        });
        if !turn.system.is_empty() {
            body["instructions"] = json!(turn.system);
        }
        let tools = tools(turn);
        if !tools.is_empty() {
            body["tools"] = json!(tools);
        }
        body
    }

    fn event(&mut self, data: &Value, on_text: &mut dyn FnMut(&str)) -> Result<Flow, Failure> {
        let kind = data["type"].as_str().unwrap_or("");
        let index = data["output_index"].as_u64().unwrap_or(0);
        match kind {
            "response.output_item.added" => {
                let item = &data["item"];
                if item["type"] == "function_call" {
                    self.calls.insert(index, call(item));
                }
            }
            "response.output_text.delta" => {
                let part = data["delta"].as_str().unwrap_or("");
                self.text.push_str(part);
                on_text(part);
            }
            "response.function_call_arguments.delta" => {
                let call = self.calls.entry(index).or_default();
                call.args.push_str(data["delta"].as_str().unwrap_or(""));
            }
            "response.function_call_arguments.done" => {
                let call = self.calls.entry(index).or_default();
                call.args = data["arguments"].as_str().unwrap_or("").to_owned();
            }
            "response.output_item.done" => self.item_done(index, &data["item"], on_text),
            "response.completed" => {
                self.count(&data["response"]["usage"]);
                self.outcome = Some(Outcome::Completed);
                return Ok(Flow::Done);
            }
            "response.incomplete" => {
                self.count(&data["response"]["usage"]);
                let reason = data["response"]["incomplete_details"]["reason"].as_str();
                self.outcome = Some(Outcome::Incomplete(reason.unwrap_or("").to_owned()));
                return Ok(Flow::Done);
            }
            "response.failed" => {
                self.count(&data["response"]["usage"]);
                return Err(code_failure(
                    data["response"]["error"]["code"].as_str().unwrap_or(""),
                ));
            }
            "error" => return Err(code_failure(data["code"].as_str().unwrap_or(""))),
            _ if kind.starts_with("response.refusal") => self.refused = true,
            _ => {}
        }
        Ok(Flow::Continue)
    }

    fn seen(&self) -> Seen {
        Seen {
            input: self.counted.0.then_some(self.usage.input_tokens),
            output: self.counted.1.then_some(self.usage.output_tokens),
            written: self.text.len()
                + self
                    .calls
                    .values()
                    .map(|call| call.args.len())
                    .sum::<usize>(),
        }
    }

    fn finish(&mut self, _sent: usize) -> Result<Reply, Failure> {
        let outcome = self.outcome.take().ok_or(Failure::Unavailable)?;
        if self.refused {
            return Err(Failure::Refused);
        }
        let cut = match outcome {
            Outcome::Completed => false,
            Outcome::Incomplete(reason) => match reason.as_str() {
                "max_output_tokens" => true,
                "content_filter" => return Err(Failure::Refused),
                _ => return Err(Failure::Other),
            },
        };
        let mut calls = Vec::new();
        for call in std::mem::take(&mut self.calls).into_values() {
            let parsed = parse_arguments(&call.args);
            if !call.done && !cut {
                return Err(Failure::Other);
            }
            if cut && (!call.done || parsed.is_none()) {
                continue;
            }
            calls.push(ToolCall {
                id: call.call_id,
                name: call.name,
                arguments: parsed.unwrap_or_else(|| json!({})),
            });
        }
        Ok(Reply {
            text: std::mem::take(&mut self.text),
            calls,
            usage: self.usage,
            opaque: (!self.reasoning.is_empty())
                .then(|| Value::Array(std::mem::take(&mut self.reasoning))),
        })
    }
}

impl Responses {
    fn count(&mut self, usage: &Value) {
        if let Some(input) = usage["input_tokens"].as_u64() {
            self.usage.input_tokens = input;
            self.counted.0 = true;
        }
        if let Some(output) = usage["output_tokens"].as_u64() {
            self.usage.output_tokens = output;
            self.counted.1 = true;
        }
    }

    fn item_done(&mut self, index: u64, item: &Value, on_text: &mut dyn FnMut(&str)) {
        match item["type"].as_str() {
            Some("reasoning") => self.reasoning.push(item.clone()),
            Some("function_call") => {
                let finished = call(item);
                let call = self.calls.entry(index).or_default();
                call.call_id = finished.call_id;
                call.name = finished.name;
                if !finished.args.is_empty() {
                    call.args = finished.args;
                }
                call.done = item["status"].as_str().unwrap_or("completed") == "completed";
            }
            Some("message") => self.message_done(item, on_text),
            _ => {}
        }
    }

    /// Text that never streamed as deltas is taken from the finished item.
    fn message_done(&mut self, item: &Value, on_text: &mut dyn FnMut(&str)) {
        for part in item["content"].as_array().into_iter().flatten() {
            match part["type"].as_str() {
                Some("refusal") => self.refused = true,
                Some("output_text") if self.text.is_empty() => {
                    let text = part["text"].as_str().unwrap_or("");
                    self.text.push_str(text);
                    on_text(text);
                }
                _ => {}
            }
        }
    }
}

fn call(item: &Value) -> Call {
    Call {
        call_id: item["call_id"].as_str().unwrap_or("").to_owned(),
        name: item["name"].as_str().unwrap_or("").to_owned(),
        args: item["arguments"].as_str().unwrap_or("").to_owned(),
        done: false,
    }
}

/// Reasoning items from an earlier call go back unchanged, ahead of the call they belong to.
fn input(turn: &Turn) -> Vec<Value> {
    let mut items = Vec::new();
    for message in &turn.messages {
        match message {
            Message::User(text) => items.push(json!({"role": "user", "content": text})),
            Message::Assistant {
                text,
                calls,
                opaque,
            } => {
                if let Some(Value::Array(reasoning)) = opaque {
                    items.extend(reasoning.iter().cloned());
                }
                if !text.is_empty() {
                    items.push(json!({"role": "assistant", "content": text}));
                }
                for item in calls {
                    items.push(json!({
                        "type": "function_call",
                        "call_id": item.id,
                        "name": item.name,
                        "arguments": item.arguments.to_string(),
                    }));
                }
            }
            Message::ToolResult {
                call_id, content, ..
            } => {
                items.push(
                    json!({"type": "function_call_output", "call_id": call_id, "output": content}),
                );
            }
        }
    }
    items
}

fn tools(turn: &Turn) -> Vec<Value> {
    turn.tools
        .as_array()
        .into_iter()
        .flatten()
        .map(|tool| {
            json!({
                "type": "function",
                "name": tool["name"],
                "description": tool["description"],
                "parameters": tool["inputSchema"],
                "strict": false,
            })
        })
        .collect()
}
