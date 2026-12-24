//! Reads the `stream-json` output of `claude -p`: text as it arrives, then one final result.
use crate::ai::chat::connector::{Failure, Usage};
use serde_json::Value;

#[derive(Debug, PartialEq)]
pub(crate) enum Event {
    Text(String),
    Finished(Result<Usage, Failure>),
}

/// Keeps the state that tells streamed text from the same text repeated in a full message.
#[derive(Default)]
pub(crate) struct Parser {
    streamed: bool,
}

impl Parser {
    /// One line of output. Lines that are not JSON are ignored; the caller fails when no result comes.
    pub(crate) fn line(&mut self, line: &str) -> Vec<Event> {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        match value["type"].as_str() {
            Some("stream_event") => self.delta(&value["event"]),
            Some("assistant") if !self.streamed => blocks(&value["message"]["content"]),
            Some("result") => vec![Event::Finished(finish(&value))],
            _ => Vec::new(),
        }
    }

    fn delta(&mut self, event: &Value) -> Vec<Event> {
        let delta = &event["delta"];
        match (
            event["type"].as_str(),
            delta["type"].as_str(),
            delta["text"].as_str(),
        ) {
            (Some("content_block_delta"), Some("text_delta"), Some(text)) if !text.is_empty() => {
                self.streamed = true;
                vec![Event::Text(text.to_string())]
            }
            _ => Vec::new(),
        }
    }
}

fn blocks(content: &Value) -> Vec<Event> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .filter(|text| !text.is_empty())
        .map(|text| Event::Text(text.to_string()))
        .collect()
}

fn finish(value: &Value) -> Result<Usage, Failure> {
    let failed = value["is_error"].as_bool().unwrap_or(false)
        || value["subtype"] != "success"
        || value["stop_reason"] == "refusal";
    if failed {
        return Err(failure(value));
    }
    let usage = &value["usage"];
    Ok(Usage {
        input_tokens: usage["input_tokens"].as_u64().unwrap_or(0),
        output_tokens: usage["output_tokens"].as_u64().unwrap_or(0),
    })
}

/// Maps the CLI's own error fields to a code. The message text is never kept.
fn failure(value: &Value) -> Failure {
    match value["api_error_status"].as_u64() {
        Some(401 | 403) => Failure::Auth,
        Some(429) => Failure::RateLimited,
        Some(500..=599) => Failure::Unavailable,
        _ if value["stop_reason"] == "refusal" => Failure::Refused,
        _ => Failure::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_deltas_and_then_the_usage() {
        let mut parser = Parser::default();
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}}"#;
        assert_eq!(parser.line(delta), vec![Event::Text("Hi".into())]);
        let full = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi"}]}}"#;
        assert!(
            parser.line(full).is_empty(),
            "a full message must not repeat streamed text"
        );
        let done = r#"{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":7,"output_tokens":3}}"#;
        assert_eq!(
            parser.line(done),
            vec![Event::Finished(Ok(Usage {
                input_tokens: 7,
                output_tokens: 3
            }))]
        );
    }

    #[test]
    fn uses_full_messages_when_nothing_streamed() {
        let mut parser = Parser::default();
        let full = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Plain"},{"type":"tool_use","name":"x"}]}}"#;
        assert_eq!(parser.line(full), vec![Event::Text("Plain".into())]);
    }

    #[test]
    fn maps_error_results_to_codes() {
        let cases = [
            (
                r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":401}"#,
                Failure::Auth,
            ),
            (
                r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":429}"#,
                Failure::RateLimited,
            ),
            (
                r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":529}"#,
                Failure::Unavailable,
            ),
            (
                r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#,
                Failure::Other,
            ),
            (
                r#"{"type":"result","subtype":"success","is_error":false,"stop_reason":"refusal"}"#,
                Failure::Refused,
            ),
        ];
        for (line, expected) in cases {
            assert_eq!(
                Parser::default().line(line),
                vec![Event::Finished(Err(expected))],
                "{line}"
            );
        }
        let refused = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"stop_reason":"refusal"}"#;
        assert_eq!(
            Parser::default().line(refused),
            vec![Event::Finished(Err(Failure::Refused))]
        );
    }

    #[test]
    fn ignores_garbage() {
        assert!(Parser::default().line("not json at all").is_empty());
    }
}
