//! Each provider against a local fake server, with recorded-style streams.
//! No real key and no real provider call.
use super::*;
use crate::ai::chat::connector::{
    ApiConfig, ApiKind, Cancel, Failure, Message, Model, Reply, ToolCall, Turn,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

const KEY: &str = "synthetic-key";

/// Answers one request. `None` holds the connection open and says nothing.
fn serve(response: Option<Vec<u8>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        let Ok((mut socket, _)) = listener.accept() else {
            return;
        };
        read_request(&mut socket);
        match response {
            Some(bytes) => {
                let _ = socket.write_all(&bytes);
            }
            None => thread::sleep(Duration::from_secs(3)),
        }
    });
    format!("http://{address}")
}

fn read_request(socket: &mut TcpStream) {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8];
    while !head.ends_with(b"\r\n\r\n") {
        if socket.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
    let length = text
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    let _ = socket.read_exact(&mut body);
}

fn http(status: &str, extra: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nConnection: close\r\n{extra}\r\n{body}"
    )
    .into_bytes()
}

fn stream(body: &str) -> Option<Vec<u8>> {
    Some(http("200 OK", "", body))
}

/// Data-only events, as Chat Completions and garbage tests use.
fn data(events: &[&str]) -> String {
    events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect()
}

/// Named events, as the Messages and Responses APIs send them.
fn named(events: &[(&str, &str)]) -> String {
    events
        .iter()
        .map(|(name, event)| format!("event: {name}\ndata: {event}\n\n"))
        .collect()
}

fn turn(messages: Vec<Message>) -> Turn {
    Turn {
        system: "Be brief.".into(),
        messages,
        tools: json!([{
            "name": "inspect",
            "description": "Look at the app.",
            "inputSchema": {"type": "object", "properties": {"app": {"type": "string"}}},
        }]),
        model: "synthetic-model".into(),
        max_output_tokens: 256,
        deadline: std::time::Instant::now() + Duration::from_secs(10),
    }
}

fn user() -> Vec<Message> {
    vec![Message::User("Add a field.".into())]
}

fn model_for(kind: ApiKind, base: String) -> Box<dyn Model> {
    model(ApiConfig {
        kind,
        base_url: Some(base),
        secret: Some(KEY.into()),
    })
    .unwrap()
}

/// Returns the result and the text that was streamed to the browser.
fn run(kind: ApiKind, base: String, messages: Vec<Message>) -> (Result<Reply, Failure>, String) {
    let model = model_for(kind, base);
    let mut streamed = String::new();
    let result = model.call(
        &turn(messages),
        &Cancel::default(),
        &mut |text| streamed.push_str(text),
        &mut Default::default(),
    );
    (result, streamed)
}

fn anthropic_stream(events: &[(&str, &str)]) -> Option<Vec<u8>> {
    stream(&named(events))
}

const ANTHROPIC_START: (&str, &str) = (
    "message_start",
    r#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"model":"synthetic-model","stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":25,"output_tokens":1}}}"#,
);

fn anthropic_end(stop: &str, output: u32) -> Vec<(&'static str, String)> {
    vec![
        (
            "message_delta",
            format!(
                r#"{{"type":"message_delta","delta":{{"stop_reason":"{stop}","stop_sequence":null}},"usage":{{"output_tokens":{output}}}}}"#
            ),
        ),
        ("message_stop", r#"{"type":"message_stop"}"#.into()),
    ]
}

fn anthropic_body(events: Vec<(&str, String)>) -> Option<Vec<u8>> {
    let mut all: Vec<(&str, String)> = vec![(ANTHROPIC_START.0, ANTHROPIC_START.1.into())];
    all.extend(events);
    let refs: Vec<(&str, &str)> = all
        .iter()
        .map(|(name, text)| (*name, text.as_str()))
        .collect();
    anthropic_stream(&refs)
}

#[test]
fn anthropic_text_streams_and_counts_usage() {
    let mut events: Vec<(&str, String)> = vec![
        ("content_block_start", r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#.into()),
        ("ping", r#"{"type":"ping"}"#.into()),
        ("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello"}}"#.into()),
        ("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"!"}}"#.into()),
        ("content_block_stop", r#"{"type":"content_block_stop","index":0}"#.into()),
    ];
    events.extend(anthropic_end("end_turn", 15));
    let (result, streamed) = run(ApiKind::Anthropic, serve(anthropic_body(events)), user());
    let reply = result.unwrap();
    assert_eq!(reply.text, "Hello!");
    assert_eq!(streamed, "Hello!");
    assert_eq!(reply.usage.input_tokens, 25);
    assert_eq!(reply.usage.output_tokens, 15);
    assert!(reply.calls.is_empty());
    assert_eq!(reply.opaque, None);
}

fn anthropic_tool(
    index: u32,
    id: &str,
    name: &str,
    fragments: &[&str],
) -> Vec<(&'static str, String)> {
    let mut events = vec![(
        "content_block_start",
        format!(
            r#"{{"type":"content_block_start","index":{index},"content_block":{{"type":"tool_use","id":"{id}","name":"{name}","input":{{}}}}}}"#
        ),
    )];
    for fragment in fragments {
        events.push(("content_block_delta", format!(r#"{{"type":"content_block_delta","index":{index},"delta":{{"type":"input_json_delta","partial_json":{}}}}}"#, json!(fragment))));
    }
    events.push((
        "content_block_stop",
        format!(r#"{{"type":"content_block_stop","index":{index}}}"#),
    ));
    events
}

#[test]
fn anthropic_tool_call_arguments_are_assembled() {
    let mut events = anthropic_tool(1, "toolu_a", "inspect", &["{\"app\":", " \"hr\"}"]);
    events.extend(anthropic_end("tool_use", 40));
    let (result, _) = run(ApiKind::Anthropic, serve(anthropic_body(events)), user());
    let reply = result.unwrap();
    assert_eq!(reply.calls.len(), 1);
    assert_eq!(reply.calls[0].id, "toolu_a");
    assert_eq!(reply.calls[0].name, "inspect");
    assert_eq!(reply.calls[0].arguments, json!({"app": "hr"}));
}

#[test]
fn anthropic_two_parallel_tool_calls() {
    let mut events = anthropic_tool(0, "toolu_a", "inspect", &["{\"app\":\"hr\"}"]);
    events.extend(anthropic_tool(1, "toolu_b", "validate", &["{}"]));
    events.extend(anthropic_end("tool_use", 60));
    let (result, _) = run(ApiKind::Anthropic, serve(anthropic_body(events)), user());
    let calls = result.unwrap().calls;
    assert_eq!(
        calls
            .iter()
            .map(|call| call.name.as_str())
            .collect::<Vec<_>>(),
        ["inspect", "validate"]
    );
    assert_eq!(calls[1].arguments, json!({}));
}

#[test]
fn anthropic_invalid_tool_json_becomes_empty_arguments() {
    let mut events = anthropic_tool(0, "toolu_a", "inspect", &["{\"app\":"]);
    events.extend(anthropic_end("tool_use", 9));
    let (result, _) = run(ApiKind::Anthropic, serve(anthropic_body(events)), user());
    let calls = result.unwrap().calls;
    assert_eq!(calls[0].arguments, json!({}));
}

#[test]
fn anthropic_token_limit_keeps_text_and_drops_the_cut_call() {
    let mut events: Vec<(&str, String)> = vec![
        ("content_block_start", r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#.into()),
        ("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Partial"}}"#.into()),
        ("content_block_stop", r#"{"type":"content_block_stop","index":0}"#.into()),
    ];
    events.extend(anthropic_tool(1, "toolu_a", "inspect", &["{\"app\":"]));
    events.extend(anthropic_end("max_tokens", 256));
    let (result, _) = run(ApiKind::Anthropic, serve(anthropic_body(events)), user());
    let reply = result.unwrap();
    assert_eq!(reply.text, "Partial");
    assert!(reply.calls.is_empty());
}

#[test]
fn anthropic_keeps_signed_thinking_as_opaque() {
    let events: Vec<(&str, String)> = vec![
        ("content_block_start", r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#.into()),
        ("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Check the app."}}"#.into()),
        ("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-1"}}"#.into()),
        ("content_block_stop", r#"{"type":"content_block_stop","index":0}"#.into()),
        ("content_block_start", r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#.into()),
        ("content_block_delta", r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Done"}}"#.into()),
        ("content_block_stop", r#"{"type":"content_block_stop","index":1}"#.into()),
    ]
    .into_iter()
    .chain(anthropic_end("end_turn", 30))
    .collect();
    let (result, _) = run(ApiKind::Anthropic, serve(anthropic_body(events)), user());
    let reply = result.unwrap();
    assert_eq!(reply.text, "Done");
    assert_eq!(
        reply.opaque,
        Some(json!([{"type": "thinking", "thinking": "Check the app.", "signature": "sig-1"}]))
    );
}

#[test]
fn anthropic_refusal_is_refused() {
    let events = anthropic_end("refusal", 4);
    let (result, _) = run(ApiKind::Anthropic, serve(anthropic_body(events)), user());
    assert_eq!(result.unwrap_err(), Failure::Refused);
}

#[test]
fn anthropic_mid_stream_overload_is_unavailable() {
    let body = named(&[
        ANTHROPIC_START,
        (
            "error",
            r#"{"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}"#,
        ),
    ]);
    let (result, _) = run(ApiKind::Anthropic, serve(stream(&body)), user());
    assert_eq!(result.unwrap_err(), Failure::Unavailable);
}

#[test]
fn status_codes_map_to_failures() {
    for (status, expected) in [
        ("401 Unauthorized", Failure::Auth),
        ("403 Forbidden", Failure::Auth),
        ("429 Too Many Requests", Failure::RateLimited),
        ("503 Service Unavailable", Failure::Unavailable),
        ("529 Overloaded", Failure::Unavailable),
        ("400 Bad Request", Failure::Other),
    ] {
        let response = http(
            status,
            "",
            r#"{"type":"error","error":{"type":"x","message":"secret text"}}"#,
        );
        let (result, streamed) = run(ApiKind::Anthropic, serve(Some(response)), user());
        assert_eq!(result.unwrap_err(), expected, "{status}");
        assert!(streamed.is_empty());
    }
}

#[test]
fn redirect_is_refused() {
    let response = http(
        "302 Found",
        "Location: http://127.0.0.1:9/elsewhere\r\n",
        "",
    );
    let (result, _) = run(ApiKind::OpenAi, serve(Some(response)), user());
    assert_eq!(result.unwrap_err(), Failure::Other);
}

#[test]
fn missing_key_fails_before_any_call() {
    let model = model(ApiConfig {
        kind: ApiKind::OpenAi,
        base_url: Some("http://127.0.0.1:9".into()),
        secret: None,
    })
    .unwrap();
    let result = model.call(
        &turn(user()),
        &Cancel::default(),
        &mut |_| {},
        &mut Default::default(),
    );
    assert_eq!(result.unwrap_err(), Failure::Auth);
}

#[test]
fn cancel_while_the_provider_is_silent_stops_within_two_seconds() {
    let cancel = Cancel::default();
    let trigger = cancel.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        trigger.cancel();
    });
    let model = model_for(ApiKind::Anthropic, serve(None));
    let started = std::time::Instant::now();
    let result = model.call(&turn(user()), &cancel, &mut |_| {}, &mut Default::default());
    assert_eq!(result.unwrap_err(), Failure::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_silent_provider_hits_the_deadline() {
    let mut short = turn(user());
    short.deadline = std::time::Instant::now() + Duration::from_millis(300);
    let model = model_for(ApiKind::OpenAiCompatible, serve(None));
    let started = std::time::Instant::now();
    let result = model.call(
        &short,
        &Cancel::default(),
        &mut |_| {},
        &mut Default::default(),
    );
    assert_eq!(result.unwrap_err(), Failure::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn an_oversized_body_is_cut_off() {
    let body = format!("data: {}\n\n", "x".repeat(5 * 1024 * 1024));
    let (result, _) = run(ApiKind::OpenAiCompatible, serve(stream(&body)), user());
    assert_eq!(result.unwrap_err(), Failure::Other);
}

#[test]
fn garbage_is_an_error_not_a_panic() {
    let (result, _) = run(
        ApiKind::Anthropic,
        serve(stream("\u{0}\u{ff} not events at all")),
        user(),
    );
    assert_eq!(result.unwrap_err(), Failure::Unavailable);
    let (result, _) = run(
        ApiKind::OpenAiCompatible,
        serve(stream("data: {oops\n\n")),
        user(),
    );
    assert_eq!(result.unwrap_err(), Failure::Other);
}

#[test]
fn responses_text_and_usage() {
    let body = named(&[
        (
            "response.created",
            r#"{"type":"response.created","response":{"id":"resp_1","status":"in_progress"}}"#,
        ),
        (
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","output_index":0,"delta":"Hi"}"#,
        ),
        (
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","output_index":0,"delta":" there"}"#,
        ),
        (
            "response.completed",
            r#"{"type":"response.completed","response":{"id":"resp_1","status":"completed","usage":{"input_tokens":40,"output_tokens":6}}}"#,
        ),
    ]);
    let (result, streamed) = run(ApiKind::OpenAi, serve(stream(&body)), user());
    let reply = result.unwrap();
    assert_eq!(reply.text, "Hi there");
    assert_eq!(streamed, "Hi there");
    assert_eq!(
        (reply.usage.input_tokens, reply.usage.output_tokens),
        (40, 6)
    );
}

#[test]
fn responses_parallel_calls_and_reasoning_items() {
    let body = named(&[
        (
            "response.output_item.added",
            r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"rs_1","encrypted_content":"enc-1","summary":[]}}"#,
        ),
        (
            "response.output_item.done",
            r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","id":"rs_1","encrypted_content":"enc-1","summary":[]}}"#,
        ),
        (
            "response.output_item.added",
            r#"{"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","id":"fc_1","call_id":"call_a","name":"inspect","arguments":""}}"#,
        ),
        (
            "response.function_call_arguments.delta",
            r#"{"type":"response.function_call_arguments.delta","item_id":"fc_1","output_index":1,"delta":"{\"app\":"}"#,
        ),
        (
            "response.function_call_arguments.delta",
            r#"{"type":"response.function_call_arguments.delta","item_id":"fc_1","output_index":1,"delta":"\"hr\"}"}"#,
        ),
        (
            "response.function_call_arguments.done",
            r#"{"type":"response.function_call_arguments.done","item_id":"fc_1","output_index":1,"arguments":"{\"app\":\"hr\"}"}"#,
        ),
        (
            "response.output_item.done",
            r#"{"type":"response.output_item.done","output_index":1,"item":{"type":"function_call","id":"fc_1","call_id":"call_a","name":"inspect","arguments":"{\"app\":\"hr\"}","status":"completed"}}"#,
        ),
        (
            "response.output_item.added",
            r#"{"type":"response.output_item.added","output_index":2,"item":{"type":"function_call","id":"fc_2","call_id":"call_b","name":"validate","arguments":""}}"#,
        ),
        (
            "response.output_item.done",
            r#"{"type":"response.output_item.done","output_index":2,"item":{"type":"function_call","id":"fc_2","call_id":"call_b","name":"validate","arguments":"{}","status":"completed"}}"#,
        ),
        (
            "response.completed",
            r#"{"type":"response.completed","response":{"id":"resp_1","status":"completed","usage":{"input_tokens":50,"output_tokens":20}}}"#,
        ),
    ]);
    let (result, _) = run(ApiKind::OpenAi, serve(stream(&body)), user());
    let reply = result.unwrap();
    let calls: Vec<(&str, &str, Value)> = reply
        .calls
        .iter()
        .map(|call| (call.id.as_str(), call.name.as_str(), call.arguments.clone()))
        .collect();
    assert_eq!(
        calls,
        [
            ("call_a", "inspect", json!({"app": "hr"})),
            ("call_b", "validate", json!({}))
        ]
    );
    assert_eq!(
        reply.opaque,
        Some(
            json!([{"type": "reasoning", "id": "rs_1", "encrypted_content": "enc-1", "summary": []}])
        )
    );
}

#[test]
fn responses_incomplete_keeps_text_and_drops_the_cut_call() {
    let body = named(&[
        (
            "response.output_text.delta",
            r#"{"type":"response.output_text.delta","output_index":0,"delta":"Half"}"#,
        ),
        (
            "response.output_item.added",
            r#"{"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","id":"fc_1","call_id":"call_a","name":"inspect","arguments":""}}"#,
        ),
        (
            "response.function_call_arguments.delta",
            r#"{"type":"response.function_call_arguments.delta","item_id":"fc_1","output_index":1,"delta":"{\"app\":"}"#,
        ),
        (
            "response.incomplete",
            r#"{"type":"response.incomplete","response":{"id":"resp_1","status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"usage":{"input_tokens":5,"output_tokens":256}}}"#,
        ),
    ]);
    let (result, _) = run(ApiKind::OpenAi, serve(stream(&body)), user());
    let reply = result.unwrap();
    assert_eq!(reply.text, "Half");
    assert!(reply.calls.is_empty());
}

#[test]
fn responses_error_codes_map() {
    let body = named(&[(
        "error",
        r#"{"type":"error","code":"rate_limit_exceeded","message":"text"}"#,
    )]);
    let (result, _) = run(ApiKind::OpenAi, serve(stream(&body)), user());
    assert_eq!(result.unwrap_err(), Failure::RateLimited);
    let body = named(&[(
        "response.failed",
        r#"{"type":"response.failed","response":{"id":"resp_1","status":"failed","error":{"code":"server_error","message":"text"}}}"#,
    )]);
    let (result, _) = run(ApiKind::OpenAi, serve(stream(&body)), user());
    assert_eq!(result.unwrap_err(), Failure::Unavailable);
}

#[test]
fn chat_completions_text_and_usage() {
    let body = data(&[
        r#"{"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}]}"#,
        r#"{"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"Hi"},"finish_reason":null}]}"#,
        r#"{"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":" there"},"finish_reason":null}]}"#,
        r#"{"id":"c1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
        r#"{"id":"c1","object":"chat.completion.chunk","choices":[],"usage":{"prompt_tokens":30,"completion_tokens":9,"total_tokens":39}}"#,
        "[DONE]",
    ]);
    let (result, streamed) = run(ApiKind::OpenAiCompatible, serve(stream(&body)), user());
    let reply = result.unwrap();
    assert_eq!(reply.text, "Hi there");
    assert_eq!(streamed, "Hi there");
    assert_eq!(
        (reply.usage.input_tokens, reply.usage.output_tokens),
        (30, 9)
    );
}

#[test]
fn chat_completions_two_parallel_tool_calls() {
    let body = data(&[
        r#"{"choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"inspect","arguments":""}}]},"finish_reason":null}]}"#,
        r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"app\":"}}]},"finish_reason":null}]}"#,
        r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"hr\"}"}}]},"finish_reason":null}]}"#,
        r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":1,"id":"call_b","type":"function","function":{"name":"validate","arguments":"{}"}}]},"finish_reason":null}]}"#,
        r#"{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#,
        r#"{"choices":[],"usage":{"prompt_tokens":44,"completion_tokens":18}}"#,
        "[DONE]",
    ]);
    let (result, _) = run(ApiKind::OpenAiCompatible, serve(stream(&body)), user());
    let reply = result.unwrap();
    let calls: Vec<(&str, &str, Value)> = reply
        .calls
        .iter()
        .map(|call| (call.id.as_str(), call.name.as_str(), call.arguments.clone()))
        .collect();
    assert_eq!(
        calls,
        [
            ("call_a", "inspect", json!({"app": "hr"})),
            ("call_b", "validate", json!({}))
        ]
    );
}

#[test]
fn chat_completions_errors_and_missing_finish_fail() {
    let body = data(&[r#"{"error":{"code":"rate_limit_exceeded","message":"text"}}"#]);
    let (result, _) = run(ApiKind::OpenAiCompatible, serve(stream(&body)), user());
    assert_eq!(result.unwrap_err(), Failure::RateLimited);
    let body = data(&[
        r#"{"choices":[{"index":0,"delta":{"content":"cut"},"finish_reason":null}]}"#,
        "[DONE]",
    ]);
    let (result, _) = run(ApiKind::OpenAiCompatible, serve(stream(&body)), user());
    assert_eq!(result.unwrap_err(), Failure::Unavailable);
}

#[test]
fn chat_completions_length_keeps_text_and_drops_the_cut_call() {
    let body = data(&[
        r#"{"choices":[{"index":0,"delta":{"content":"Half"},"finish_reason":null}]}"#,
        r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"inspect","arguments":"{\"app\":"}}]},"finish_reason":null}]}"#,
        r#"{"choices":[{"index":0,"delta":{},"finish_reason":"length"}]}"#,
        "[DONE]",
    ]);
    let (result, _) = run(ApiKind::OpenAiCompatible, serve(stream(&body)), user());
    let reply = result.unwrap();
    assert_eq!(reply.text, "Half");
    assert!(reply.calls.is_empty());
}

#[test]
fn messages_body_merges_tool_results_and_sends_no_sampling() {
    let messages = vec![
        Message::User("Check two apps.".into()),
        Message::Assistant {
            text: String::new(),
            calls: vec![
                ToolCall {
                    id: "a".into(),
                    name: "inspect".into(),
                    arguments: json!({"app": "hr"}),
                },
                ToolCall {
                    id: "b".into(),
                    name: "inspect".into(),
                    arguments: json!({"app": "pm"}),
                },
            ],
            opaque: Some(json!([{"type": "thinking", "thinking": "", "signature": "s"}])),
        },
        Message::ToolResult {
            call_id: "a".into(),
            content: "{}".into(),
            is_error: false,
        },
        Message::ToolResult {
            call_id: "b".into(),
            content: "boom".into(),
            is_error: true,
        },
    ];
    let body = anthropic::Messages::default().body(&turn(messages));
    let out = body["messages"].as_array().unwrap();
    assert_eq!(out.len(), 3);
    assert_eq!(out[1]["content"][0]["type"], "thinking");
    assert_eq!(out[1]["content"][1]["type"], "tool_use");
    assert_eq!(out[2]["content"].as_array().unwrap().len(), 2);
    assert_eq!(out[2]["content"][1]["is_error"], true);
    assert_eq!(body["tools"][0]["eager_input_streaming"], true);
    assert!(body.get("temperature").is_none() && body.get("top_p").is_none());
}

#[test]
fn responses_body_is_stored_off_and_replays_reasoning_first() {
    let messages = vec![
        Message::User("Check.".into()),
        Message::Assistant {
            text: String::new(),
            calls: vec![ToolCall {
                id: "call_a".into(),
                name: "inspect".into(),
                arguments: json!({"app": "hr"}),
            }],
            opaque: Some(json!([{"type": "reasoning", "id": "rs_1", "encrypted_content": "enc"}])),
        },
        Message::ToolResult {
            call_id: "call_a".into(),
            content: "{}".into(),
            is_error: false,
        },
    ];
    let body = responses::Responses::default().body(&turn(messages));
    assert_eq!(body["store"], false);
    assert_eq!(body["instructions"], "Be brief.");
    let input = body["input"].as_array().unwrap();
    assert_eq!(input[1]["type"], "reasoning");
    assert_eq!(input[2]["type"], "function_call");
    assert_eq!(input[2]["arguments"], "{\"app\":\"hr\"}");
    assert_eq!(
        input[3],
        json!({"type": "function_call_output", "call_id": "call_a", "output": "{}"})
    );
}

#[test]
fn completions_body_carries_tool_calls_and_results() {
    let messages = vec![
        Message::Assistant {
            text: String::new(),
            calls: vec![ToolCall {
                id: "call_a".into(),
                name: "inspect".into(),
                arguments: json!({"app": "hr"}),
            }],
            opaque: None,
        },
        Message::ToolResult {
            call_id: "call_a".into(),
            content: "{}".into(),
            is_error: false,
        },
    ];
    let body = completions::Completions::default().body(&turn(messages));
    let out = body["messages"].as_array().unwrap();
    assert_eq!(out[0]["role"], "system");
    assert_eq!(out[1]["content"], Value::Null);
    assert_eq!(
        out[1]["tool_calls"][0]["function"]["arguments"],
        "{\"app\":\"hr\"}"
    );
    assert_eq!(
        out[2],
        json!({"role": "tool", "tool_call_id": "call_a", "content": "{}"})
    );
    assert_eq!(body["stream_options"]["include_usage"], true);
    assert_eq!(body["max_completion_tokens"], 256);
}

#[test]
fn an_openai_compatible_address_is_required() {
    assert!(
        model(ApiConfig {
            kind: ApiKind::OpenAiCompatible,
            base_url: None,
            secret: None
        })
        .is_err()
    );
}

/// Like `serve`, but a silent reply reports whether the client closed the connection.
fn serve_observed(response: Option<Vec<u8>>) -> (String, std::sync::mpsc::Receiver<bool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (closed_tx, closed_rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let Ok((mut socket, _)) = listener.accept() else {
            return;
        };
        read_request(&mut socket);
        match response {
            Some(bytes) => {
                let _ = socket.write_all(&bytes);
            }
            None => {
                socket
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let mut buffer = [0u8; 64];
                let closed = loop {
                    match socket.read(&mut buffer) {
                        Ok(0) => break true,
                        Ok(_) => continue,
                        Err(error) => {
                            break !matches!(
                                error.kind(),
                                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                            );
                        }
                    }
                };
                let _ = closed_tx.send(closed);
            }
        }
    });
    (format!("http://{address}"), closed_rx)
}

#[test]
fn cancel_while_silent_returns_fast_and_the_server_sees_the_close() {
    let (base, closed) = serve_observed(None);
    let cancel = Cancel::default();
    let trigger = cancel.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        trigger.cancel();
    });
    let model = model_for(ApiKind::Anthropic, base);
    let started = std::time::Instant::now();
    let result = model.call(&turn(user()), &cancel, &mut |_| {}, &mut Default::default());
    assert_eq!(result.unwrap_err(), Failure::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(closed.recv_timeout(Duration::from_secs(2)), Ok(true));
}

#[test]
fn no_request_is_sent_after_an_early_cancel() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let cancel = Cancel::default();
    cancel.cancel();
    let model = model_for(ApiKind::OpenAi, base);
    let result = model.call(&turn(user()), &cancel, &mut |_| {}, &mut Default::default());
    assert_eq!(result.unwrap_err(), Failure::Cancelled);
    listener.set_nonblocking(true).unwrap();
    thread::sleep(Duration::from_millis(200));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn an_anthropic_stream_cut_before_message_stop_is_unavailable() {
    let body = named(&[
        ANTHROPIC_START,
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Half"}}"#,
        ),
    ]);
    let (result, streamed) = run(ApiKind::Anthropic, serve(stream(&body)), user());
    assert_eq!(result.unwrap_err(), Failure::Unavailable);
    assert_eq!(streamed, "Half");
}

#[test]
fn a_tool_block_without_its_stop_is_a_broken_stream() {
    let mut events: Vec<(&str, String)> = vec![
        ("content_block_start", r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"inspect","input":{}}}"#.into()),
        ("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#.into()),
    ];
    events.extend(anthropic_end("tool_use", 9));
    let (result, _) = run(ApiKind::Anthropic, serve(anthropic_body(events)), user());
    assert_eq!(result.unwrap_err(), Failure::Other);
}

#[test]
fn an_unfinished_call_at_a_token_cut_is_dropped_even_with_valid_json() {
    let mut events: Vec<(&str, String)> = vec![
        ("content_block_start", r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"inspect","input":{}}}"#.into()),
        ("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#.into()),
    ];
    events.extend(anthropic_end("max_tokens", 256));
    let (result, _) = run(ApiKind::Anthropic, serve(anthropic_body(events)), user());
    assert!(result.unwrap().calls.is_empty());
}

#[test]
fn a_completed_call_with_no_arguments_gets_an_empty_object() {
    let mut events = anthropic_tool(0, "toolu_a", "inspect", &[]);
    events.extend(anthropic_end("tool_use", 5));
    let (result, _) = run(ApiKind::Anthropic, serve(anthropic_body(events)), user());
    let calls = result.unwrap().calls;
    assert_eq!(calls[0].arguments, json!({}));
}

#[test]
fn a_responses_stream_without_completion_is_unavailable() {
    let body = named(&[(
        "response.output_text.delta",
        r#"{"type":"response.output_text.delta","output_index":0,"delta":"Half"}"#,
    )]);
    let (result, _) = run(ApiKind::OpenAi, serve(stream(&body)), user());
    assert_eq!(result.unwrap_err(), Failure::Unavailable);
}

#[test]
fn a_responses_call_without_its_done_event_is_not_completed() {
    let body = named(&[
        (
            "response.output_item.added",
            r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"fc_1","call_id":"call_a","name":"inspect","arguments":""}}"#,
        ),
        (
            "response.function_call_arguments.delta",
            r#"{"type":"response.function_call_arguments.delta","item_id":"fc_1","output_index":0,"delta":"{}"}"#,
        ),
        (
            "response.completed",
            r#"{"type":"response.completed","response":{"id":"resp_1","status":"completed","usage":{"input_tokens":1,"output_tokens":1}}}"#,
        ),
    ]);
    let (result, _) = run(ApiKind::OpenAi, serve(stream(&body)), user());
    assert_eq!(result.unwrap_err(), Failure::Other);
}

#[test]
fn chat_finish_without_a_usage_trailer_estimates_usage() {
    let body = data(&[
        r#"{"choices":[{"index":0,"delta":{"content":"Hello there friend"},"finish_reason":null}]}"#,
        r#"{"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
    ]);
    let (result, _) = run(ApiKind::OpenAiCompatible, serve(stream(&body)), user());
    let reply = result.unwrap();
    assert_eq!(reply.text, "Hello there friend");
    assert_eq!(reply.usage.output_tokens, 18 / 4);
    assert!(reply.usage.input_tokens > 0);
}

#[test]
fn a_failed_call_still_reports_the_usage_it_saw() {
    let events = anthropic_body(vec![(
        "error",
        r#"{"type":"error","error":{"type":"overloaded_error","message":"synthetic"}}"#.into(),
    )]);
    let model = model_for(ApiKind::Anthropic, serve(events));
    let mut seen = Default::default();
    let result = model.call(&turn(user()), &Cancel::default(), &mut |_| {}, &mut seen);
    assert_eq!(result, Err(Failure::Unavailable));
    // The count in `message_start` is not the call's output.
    assert_eq!((seen.input, seen.output), (Some(25), None));
}

/// What the dialect saw of a call that ended this way.
fn seen_of(kind: ApiKind, body: Option<Vec<u8>>) -> crate::ai::chat::connector::Seen {
    let mut seen = Default::default();
    let _ = model_for(kind, serve(body)).call(
        &turn(user()),
        &Cancel::default(),
        &mut |_| {},
        &mut seen,
    );
    seen
}

#[test]
fn pending_tool_arguments_count_as_written() {
    let mut events = anthropic_tool(0, "toolu_a", "inspect", &["{\"app\":", " \"hr\"}"]);
    events.push((
        "error",
        r#"{"type":"error","error":{"type":"overloaded_error"}}"#.into(),
    ));
    let seen = seen_of(ApiKind::Anthropic, anthropic_body(events));
    assert_eq!(seen.written, "{\"app\": \"hr\"}".len());
}

#[test]
fn a_failed_response_still_reports_its_usage() {
    let body = stream(&named(&[(
        "response.failed",
        r#"{"type":"response.failed","response":{"error":{"code":"server_error"},"usage":{"input_tokens":11,"output_tokens":0}}}"#,
    )]));
    let seen = seen_of(ApiKind::OpenAi, body);
    assert_eq!((seen.input, seen.output), (Some(11), Some(0)));
}
