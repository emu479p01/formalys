//! Reads the `stream-json` output of `claude -p`: text as it arrives, then one final result.
use crate::ai::chat::connector::{Failure, Usage};
use serde_json::Value;

#[derive(Debug, PartialEq)]
pub(crate) enum Event {
    Text(String),
    /// The tokens of the run so far, for a run that ends without a result.
    Spent(Usage),
    Finished(Result<Usage, Failure>),
}

/// Keeps the state that tells streamed text from the same text repeated in a full message.
#[derive(Default)]
pub(crate) struct Parser {
    streamed: bool,
    /// Tokens of the finished model calls, and of the call that is streaming.
    done: Usage,
    current: Usage,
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
        match event["type"].as_str() {
            Some("message_start") => {
                self.done.input_tokens += self.current.input_tokens;
                self.done.output_tokens += self.current.output_tokens;
                self.current = usage(&event["message"]["usage"]);
                return self.spent();
            }
            Some("message_delta") => {
                let delta = usage(&event["usage"]);
                self.current.input_tokens = self.current.input_tokens.max(delta.input_tokens);
                self.current.output_tokens = self.current.output_tokens.max(delta.output_tokens);
                return self.spent();
            }
            _ => {}
        }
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

impl Parser {
    fn spent(&self) -> Vec<Event> {
        vec![Event::Spent(Usage {
            input_tokens: self.done.input_tokens + self.current.input_tokens,
            output_tokens: self.done.output_tokens + self.current.output_tokens,
        })]
    }
}

/// Input includes the tokens written to and read from the cache.
fn usage(value: &Value) -> Usage {
    Usage {
        input_tokens: [
            "input_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ]
        .iter()
        .filter_map(|key| value[*key].as_u64())
        .sum(),
        output_tokens: value["output_tokens"].as_u64().unwrap_or(0),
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
    Ok(usage(&value["usage"]))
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
    fn input_counts_the_cache() {
        let done = r#"{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":7,"cache_creation_input_tokens":100,"cache_read_input_tokens":2000,"output_tokens":3}}"#;
        assert_eq!(
            Parser::default().line(done),
            vec![Event::Finished(Ok(Usage {
                input_tokens: 2107,
                output_tokens: 3
            }))]
        );
    }

    #[test]
    fn adds_up_the_calls_of_a_run_that_has_no_result_yet() {
        let mut parser = Parser::default();
        let start = r#"{"type":"stream_event","event":{"type":"message_start","message":{"usage":{"input_tokens":5,"cache_read_input_tokens":20,"output_tokens":1}}}}"#;
        let delta = r#"{"type":"stream_event","event":{"type":"message_delta","delta":{},"usage":{"output_tokens":9}}}"#;
        let spent = |input_tokens, output_tokens| {
            vec![Event::Spent(Usage {
                input_tokens,
                output_tokens,
            })]
        };
        assert_eq!(parser.line(start), spent(25, 1));
        assert_eq!(parser.line(delta), spent(25, 9));
        assert_eq!(parser.line(start), spent(50, 10));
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
    fn a_failed_result_still_reports_its_usage() {
        let line = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"usage":{"input_tokens":7,"cache_read_input_tokens":20,"output_tokens":3}}"#;
        assert_eq!(
            Parser::default().line(line),
            vec![
                Event::Spent(Usage {
                    input_tokens: 27,
                    output_tokens: 3
                }),
                Event::Finished(Err(Failure::Other)),
            ]
        );
    }

    #[test]
    fn what_was_streamed_or_sent_whole_fills_in_for_a_missing_total() {
        let done = r#"{"type":"result","subtype":"success","is_error":false}"#;
        for line in [
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1","usage":{"input_tokens":5,"output_tokens":2}}}}"#,
            r#"{"type":"assistant","message":{"id":"m1","content":[],"usage":{"input_tokens":5,"output_tokens":2}}}"#,
        ] {
            let mut parser = Parser::default();
            parser.line(line);
            let total = Usage {
                input_tokens: 5,
                output_tokens: 2,
            };
            assert_eq!(
                parser.line(done).last(),
                Some(&Event::Finished(Ok(total))),
                "{line}"
            );
        }
        // The same message both ways is one call.
        let mut parser = Parser::default();
        parser.line(r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1","usage":{"input_tokens":5}}}}"#);
        parser.line(r#"{"type":"assistant","message":{"id":"m1","content":[],"usage":{"input_tokens":5}}}"#);
        assert_eq!(
            parser.line(done).last(),
            Some(&Event::Finished(Ok(Usage {
                input_tokens: 5,
                output_tokens: 0
            })))
        );
    }

    #[test]
    fn ignores_garbage() {
        assert!(Parser::default().line("not json at all").is_empty());
    }
}
