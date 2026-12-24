//! Test-only model. Its reply depends on tags in the user's last message:
//! `[loop]` calls a tool forever, `[wait]` streams text until stopped, `[propose]` proposes a
//! small change, `[tokens]` reports very large usage, `[fail:<code>]` fails with that code.
//! Used only with `js-test-seam` and `FORMALYS_TEST_AI=1`, at the address below.
use super::connector::{Cancel, Failure, Message, Model, Reply, ToolCall, Turn, Usage};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(crate) const BASE_URL: &str = "http://127.0.0.1/fake";
/// The same fake, with a run time of one second, for the time limit.
pub(crate) const SHORT_URL: &str = "http://127.0.0.1/fake-short";

pub(crate) fn enabled(base_url: Option<&str>) -> bool {
    matches!(base_url, Some(BASE_URL | SHORT_URL))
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

impl Model for Fake {
    fn call(
        &self,
        turn: &Turn,
        cancel: &Cancel,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Reply, Failure> {
        let text = last_user(turn);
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
        let (reply, calls) = if text.contains("[loop]") {
            (
                "Still looking. ".to_string(),
                vec![call(
                    &format!("l{}", done.len()),
                    "list_artifacts",
                    json!({}),
                )],
            )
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
