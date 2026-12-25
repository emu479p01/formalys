//! Reads the `stream-json` output of `claude -p`: text as it arrives, then one final result.
use crate::ai::chat::connector::{Failure, Usage};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, PartialEq)]
pub(crate) enum Event {
    Text(String),
    /// The tokens of the run so far, for a run that ends without a result.
    Spent(Usage),
    Finished(Result<Usage, Failure>),
}

/// Keeps the state that tells streamed text from the same text repeated in a full message, and
/// what the run's model calls have used.
#[derive(Default)]
pub(crate) struct Parser {
    streamed: bool,
    /// Tokens of the finished model calls, and of the call that is running.
    done: Usage,
    current: Usage,
    current_id: Option<String>,
    /// Model calls seen, by message id, so one that arrives both ways counts once.
    ids: HashSet<String>,
    calls: u32,
}

impl Parser {
    /// One line of output. Lines that are not JSON are ignored; the caller fails when no result comes.
    pub(crate) fn line(&mut self, line: &str) -> Vec<Event> {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        match value["type"].as_str() {
            Some("stream_event") => self.delta(&value["event"]),
            Some("assistant") => self.message(&value["message"]),
            Some("result") => self.result(&value),
            _ => Vec::new(),
        }
    }

    /// The model calls the run has made so far.
    pub(crate) fn calls(&self) -> u32 {
        self.calls
    }

    fn begin(&mut self, message: &Value) {
        self.done = self.total();
        self.current = usage(&message["usage"]);
        self.current_id = message["id"].as_str().map(str::to_string);
        self.ids.extend(self.current_id.clone());
        self.calls += 1;
    }

    /// A full message: the only sign of a call when nothing is streamed.
    fn message(&mut self, message: &Value) -> Vec<Event> {
        let mut events = if self.streamed {
            Vec::new()
        } else {
            blocks(&message["content"])
        };
        match message["id"].as_str() {
            Some(id) if !self.ids.contains(id) => self.begin(message),
            Some(id) if self.current_id.as_deref() == Some(id) => {
                self.current = larger(self.current, usage(&message["usage"]));
            }
            _ => return events,
        }
        events.extend(self.spent());
        events
    }

    fn delta(&mut self, event: &Value) -> Vec<Event> {
        match event["type"].as_str() {
            Some("message_start") => {
                self.begin(&event["message"]);
                return self.spent();
            }
            Some("message_delta") => {
                self.current = larger(self.current, usage(&event["usage"]));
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

    /// The final total where the CLI gives one; what was seen fills in for what is missing.
    fn result(&mut self, value: &Value) -> Vec<Event> {
        let total = larger(usage(&value["usage"]), self.total());
        let failed = value["is_error"].as_bool().unwrap_or(false)
            || value["subtype"] != "success"
            || value["stop_reason"] == "refusal";
        if !failed {
            return vec![Event::Finished(Ok(total))];
        }
        let mut events = Vec::new();
        if total != Usage::default() {
            events.push(Event::Spent(total));
        }
        events.push(Event::Finished(Err(failure(value))));
        events
    }

    fn total(&self) -> Usage {
        Usage {
            input_tokens: self.done.input_tokens + self.current.input_tokens,
            output_tokens: self.done.output_tokens + self.current.output_tokens,
        }
    }

    fn spent(&self) -> Vec<Event> {
        let total = self.total();
        if total == Usage::default() {
            return Vec::new();
        }
        vec![Event::Spent(total)]
    }
}

fn larger(left: Usage, right: Usage) -> Usage {
    Usage {
        input_tokens: left.input_tokens.max(right.input_tokens),
        output_tokens: left.output_tokens.max(right.output_tokens),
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
        parser.line(
            r#"{"type":"assistant","message":{"id":"m1","content":[],"usage":{"input_tokens":5}}}"#,
        );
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
