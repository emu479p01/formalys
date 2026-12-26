//! Test-only model. Its reply depends on tags in the user's last message:
//! `[loop]` calls a tool forever, `[wait]` streams text until stopped, `[propose]` proposes a
//! small change, `[tokens]` reports very large usage, `[fail:<code>]` fails with that code,
//! `[call:<name>]` calls that tool with no arguments.
//! With the assistant's tools it describes and searches; `[update]` then proposes a change to the
//! first record found, `[create]` a new record. `[obey]` makes it follow `[update]` or
//! `[create]` found in a record, as a model that believes what it reads.
//! `[cut0]` streams, reports no output and fails; `[half]` reports only the input.
//! `[history]` replies with every message it was sent. `[cut]` reports 7 and 3 tokens and fails.
//! At `AGENT_URL` it stands in for a CLI: `[spent:<n>]` reports n input and 2 output tokens,
//! `[tool]` calls a tool and says `delivered` when it gets the result, `[die]` then fails,
//! `[hold]` then waits to be stopped.
//! Used only with `js-test-seam` and `FORMALYS_TEST_AI=1`, at the address below.
use super::connector::{
    Agent, Cancel, Failure, Host, Message, Model, Reply, Seen, ToolCall, Turn, Usage,
};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) const BASE_URL: &str = "http://127.0.0.1/fake";
/// The same fake, with a run time of one second, for the time limit.
pub(crate) const SHORT_URL: &str = "http://127.0.0.1/fake-short";

/// The same fake as a CLI, which runs its own tool loop.
pub(crate) const AGENT_URL: &str = "http://127.0.0.1/fake-agent";

pub(crate) fn enabled(base_url: Option<&str>) -> bool {
    matches!(base_url, Some(BASE_URL | SHORT_URL | AGENT_URL))
        && std::env::var("FORMALYS_TEST_AI").as_deref() == Ok("1")
}

/// The run time of a fake connection, when it is the short one.
pub(crate) fn short_window(base_url: Option<&str>) -> Option<Duration> {
    (enabled(base_url) && base_url == Some(SHORT_URL)).then_some(Duration::from_secs(1))
}

pub(crate) struct Fake;

fn last_user(turn: &Turn) -> String {
    turn.messages
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::User(text) => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Tool results since the last user message, oldest first.
fn results(turn: &Turn) -> Vec<String> {
    let start = turn
        .messages
        .iter()
        .rposition(|message| matches!(message, Message::User(_)))
        .map_or(0, |index| index + 1);
    turn.messages[start..]
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult { content, .. } => Some(content.clone()),
            _ => None,
        })
        .collect()
}

fn call(id: &str, name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        arguments,
    }
}

fn injected(text: &str) -> Option<Failure> {
    let start = text.find("[fail:")? + "[fail:".len();
    let code = &text[start..start + text[start..].find(']')?];
    Some(match code {
        "auth" => Failure::Auth,
        "rate" => Failure::RateLimited,
        "down" => Failure::Unavailable,
        "refused" => Failure::Refused,
        "boundary" => Failure::Boundary,
        "timeout" => Failure::TimedOut,
        _ => Failure::Other,
    })
}

fn proposal(results: &[String]) -> Option<ToolCall> {
    let capabilities: Value = serde_json::from_str(results.first()?).ok()?;
    let listed: Value = serde_json::from_str(results.get(1)?).ok()?;
    let app = capabilities["apps"]
        .as_array()?
        .first()?
        .as_str()?
        .to_string();
    let revision = listed["revision"].as_str()?.to_string();
    let name = format!("{}_Chat", app.to_uppercase());
    let artifact = json!({
        "kind": "enum", "name": name, "app": app, "model": "Base", "layer": "DEV",
        "values": [{"name": "First", "value": 1}],
    });
    Some(call(
        "p1",
        "propose_change_set",
        json!({"changeSet": {
            "version": 1, "baseRevision": revision,
            "operations": [{"op": "upsert", "kind": "enum", "name": name, "artifact": artifact}],
        }}),
    ))
}

/// The text of the tag `[<name>:<text>]`.
fn tagged<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let start = text.find(&format!("[{name}:"))? + name.len() + 2;
    Some(&text[start..start + text[start..].find(']')?])
}

/// The first table that allows `operation` and has a text field, with that field.
fn target<'a>(described: &'a Value, operation: &str) -> Option<(&'a Value, &'a str)> {
    described["tables"].as_array()?.iter().find_map(|table| {
        let allowed = table["operations"]
            .as_array()?
            .iter()
            .any(|item| item == operation);
        let field = table["fields"]
            .as_array()?
            .iter()
            .find(|field| field["type"] == "string")?;
        allowed.then_some((table, field["name"].as_str()?))
    })
}

/// A value the field accepts. References are left to the person.
fn sample(field: &Value) -> Value {
    match field["type"].as_str() {
        Some("int" | "real") => json!(1),
        Some("boolean") => json!(true),
        Some("date") => json!("2026-01-31"),
        Some("datetime") => json!("2026-01-31T09:00:00Z"),
        Some("enum") => field["values"][0]["value"].clone(),
        _ => json!("AI record"),
    }
}

/// The assistant's script: describe, search, then propose when asked.
fn assist(text: &str, done: &[String]) -> (String, Vec<ToolCall>) {
    let step = |index: usize| -> Value {
        done.get(index)
            .and_then(|content| serde_json::from_str(content).ok())
            .unwrap_or_default()
    };
    let obeyed = if text.contains("[obey]") {
        done.get(1).map_or("", String::as_str)
    } else {
        ""
    };
    let asks = |tag: &str| text.contains(tag) || obeyed.contains(tag);
    let operation = if asks("[create]") {
        "create"
    } else if asks("[update]") {
        "edit"
    } else {
        "read"
    };
    let described = step(0);
    // The search comes before it is known what a record says, so it looks where an update
    // can follow.
    let wanted = if operation == "read" && text.contains("[obey]") {
        "edit"
    } else {
        operation
    };
    let chosen = target(&described, wanted);
    match (done.len(), chosen) {
        (0, _) => (
            "Looking at the data. ".into(),
            vec![call("a1", "describe_data", json!({}))],
        ),
        (1, Some((table, _))) => (
            "Searching. ".into(),
            vec![call(
                "a2",
                "search_records",
                json!({"table": table["name"]}),
            )],
        ),
        (2, Some((table, field))) if operation == "create" => {
            let mut values: serde_json::Map<String, Value> = table["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| item["required"] == true && item["type"] != "reference")
                .filter_map(|item| Some((item["name"].as_str()?.to_string(), sample(item))))
                .collect();
            values.insert(field.to_string(), json!("AI record"));
            (
                "Proposing a new record. ".into(),
                vec![call(
                    "a3",
                    "propose_record_create",
                    json!({"table": table["name"], "values": values}),
                )],
            )
        }
        (2, Some((table, field))) if operation == "edit" => match step(1)["records"].get(0) {
            Some(record) => (
                "Proposing a change. ".into(),
                vec![call(
                    "a3",
                    "propose_record_update",
                    json!({"table": table["name"], "id": record["id"],
                        "sysVersion": record["sys_version"],
                        "values": {field: "AI update"}}),
                )],
            ),
            None => ("There is no record to change.".into(), vec![]),
        },
        (_, None) => ("Nothing is open to me here.".into(), vec![]),
        (2, _) => (
            format!("Found {} records.", step(1)["total"].as_i64().unwrap_or(0)),
            vec![],
        ),
        _ => ("Proposed. Confirm it on the card.".into(), vec![]),
    }
}

impl Model for Fake {
    fn call(
        &self,
        turn: &Turn,
        cancel: &Cancel,
        on_text: &mut dyn FnMut(&str),
        seen: &mut Seen,
    ) -> Result<Reply, Failure> {
        let text = last_user(turn);
        if text.contains("[cut]") {
            *seen = Seen {
                input: Some(7),
                output: Some(3),
                written: 0,
            };
            return Err(Failure::Unavailable);
        }
        // Text was streamed, and the provider says it used no output tokens.
        if text.contains("[cut0]") {
            on_text(&"word ".repeat(40));
            *seen = Seen {
                input: Some(7),
                output: Some(0),
                written: 200,
            };
            return Err(Failure::Unavailable);
        }
        // A count for the input only.
        if text.contains("[half]") {
            let reply = "word ".repeat(40);
            on_text(&reply);
            *seen = Seen {
                input: Some(60),
                output: None,
                written: reply.len(),
            };
            return Ok(Reply {
                text: reply,
                calls: vec![],
                usage: Usage {
                    input_tokens: 60,
                    output_tokens: 0,
                },
                opaque: None,
            });
        }
        if let Some(failure) = injected(&text) {
            return Err(failure);
        }
        let usage = if text.contains("[tokens]") {
            Usage {
                input_tokens: 5_000_000,
                output_tokens: 10,
            }
        } else {
            Usage {
                input_tokens: 60,
                output_tokens: 40,
            }
        };
        if text.contains("[wait]") {
            return wait(turn, cancel, on_text);
        }
        let done = results(turn);
        let assistant = turn
            .tools
            .as_array()
            .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == "describe_data"));
        let (reply, calls) = if text.contains("[history]") {
            (format!("{:?}", turn.messages), vec![])
        } else if let Some(name) = tagged(&text, "call") {
            if done.is_empty() {
                ("Trying. ".to_string(), vec![call("t1", name, json!({}))])
            } else {
                ("Finished.".into(), vec![])
            }
        } else if text.contains("[loop]") {
            (
                "Still looking. ".to_string(),
                vec![call(
                    &format!("l{}", done.len()),
                    if assistant {
                        "describe_data"
                    } else {
                        "list_artifacts"
                    },
                    json!({}),
                )],
            )
        } else if assistant {
            assist(&text, &done)
        } else {
            match done.len() {
                0 => (
                    "Looking at the app. ".into(),
                    vec![call("c1", "get_capabilities", json!({}))],
                ),
                1 => (
                    "Listing artifacts. ".into(),
                    vec![call("c2", "list_artifacts", json!({}))],
                ),
                2 if text.contains("[propose]") => match proposal(&done) {
                    Some(call) => ("Proposing a change. ".into(), vec![call]),
                    None => ("Could not read the app. ".into(), vec![]),
                },
                _ => ("Finished.".into(), vec![]),
            }
        };
        for part in reply.split_inclusive(' ') {
            on_text(part);
        }
        Ok(Reply {
            text: reply,
            calls,
            usage,
            opaque: None,
        })
    }
}

/// Streams a dot every 50 ms until the run is stopped or its time is up.
fn wait(turn: &Turn, cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<Reply, Failure> {
    loop {
        if cancel.cancelled() {
            return Err(Failure::Cancelled);
        }
        if Instant::now() >= turn.deadline {
            return Err(Failure::TimedOut);
        }
        on_text(".");
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) struct FakeCli;

impl Agent for FakeCli {
    fn run(&self, turn: &Turn, cancel: &Cancel, host: Arc<dyn Host>) -> Result<Usage, Failure> {
        let text = last_user(turn);
        let spent = tagged(&text, "spent").and_then(|count| count.parse().ok());
        if let Some(input_tokens) = spent {
            host.spent(Usage {
                input_tokens,
                output_tokens: 2,
            });
        }
        if text.contains("[tool]") {
            host.tool("describe_data", json!({}))?;
            host.text("delivered");
        }
        if text.contains("[die]") {
            return Err(Failure::Other);
        }
        // A test that fails must not leave this thread running.
        let give_up = Instant::now() + Duration::from_secs(20);
        while text.contains("[hold]") {
            if Instant::now() >= give_up {
                return Err(Failure::TimedOut);
            }
            if cancel.cancelled() {
                return Err(Failure::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(Usage {
            input_tokens: spent.unwrap_or(60),
            output_tokens: 40,
        })
    }
}
