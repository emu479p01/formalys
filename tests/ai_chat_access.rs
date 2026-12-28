//! Chat access: who may see and change connections, conversations and runs, the secret,
//! consent, limits, retention and what happens when an app is removed.
#[path = "common/chat.rs"]
mod chat;

use axum::http::StatusCode;
use chat::*;
use formalys::access::Environment;
use rusqlite::params;
use serde_json::{Value, json};
use std::time::Duration;

fn ids(list: &Value) -> Vec<i64> {
    list["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn people_without_customize_or_a_session_are_refused() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let (status, _) = h
        .call("GET", "/api/ai/connections", None, Value::Null)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = h
        .call(
            "POST",
            "/api/ai/conversations",
            None,
            json!({"app":"sales","connectionId":connection}),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = h
        .call("GET", "/api/ai/connections", Some(VIEWER), Value::Null)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _) = h
        .call("GET", "/api/ai/settings", Some(VIEWER), Value::Null)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h
        .call(
            "POST",
            "/api/ai/conversations",
            Some(VIEWER),
            json!({"app":"sales","connectionId":connection}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn customize_on_another_app_does_not_open_this_one() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "hello").await;
    h.until_ended(AUTHOR, run).await;

    let (status, _) = h
        .call(
            "POST",
            "/api/ai/conversations",
            Some(OTHER),
            json!({"app":"sales","connectionId":connection}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h
        .call(
            "GET",
            "/api/ai/conversations?app=sales",
            Some(OTHER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h
        .call(
            "GET",
            &format!("/api/ai/conversations/{conversation}"),
            Some(OTHER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            "POST",
            &format!("/api/ai/conversations/{conversation}/messages"),
            Some(OTHER),
            json!({"text":"hi"}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            "DELETE",
            &format!("/api/ai/conversations/{conversation}"),
            Some(OTHER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            "GET",
            &format!("/api/ai/runs/{run}?after=0&wait=0"),
            Some(OTHER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            "POST",
            &format!("/api/ai/runs/{run}/stop"),
            Some(OTHER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_owner_sees_connections_but_not_another_persons_conversations() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let (status, body) = h
        .call(
            "GET",
            &format!("/api/ai/conversations/{conversation}"),
            Some(OWNER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = h
        .call("GET", "/api/ai/connections", Some(OWNER), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["canManage"], true);
    assert!(ids(&body).contains(&connection));
    let (status, body) = h
        .call("GET", "/api/ai/connections", Some(AUTHOR), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["canManage"], false);
    assert!(
        ids(&body).contains(&connection),
        "enabled organization connections are shown"
    );
    assert!(
        body["data"][0].get("baseUrl").is_some_and(Value::is_null),
        "{body}"
    );
}

#[tokio::test]
async fn personal_connections_belong_to_one_person() {
    let h = Harness::new();
    let (status, mine) = h
        .call("POST", "/api/ai/connections", Some(AUTHOR), json!({"scope":"personal","provider":"anthropic","name":"Mine","model":"m1","secret":KEY}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{mine}");
    let id = mine["id"].as_i64().unwrap();
    let (status, _) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{id}"),
            Some(OTHER),
            json!({"name":"Stolen"}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            "DELETE",
            &format!("/api/ai/connections/{id}"),
            Some(OWNER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            "POST",
            &format!("/api/ai/connections/{id}/consent"),
            Some(OTHER),
            json!({"accept":true}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = h
        .call("GET", "/api/ai/connections", Some(OTHER), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!ids(&body).contains(&id));

    let (status, body) = h.call("POST", "/api/ai/connections", Some(AUTHOR), json!({"scope":"personal","provider":"openai_compatible","name":"x","model":"m","baseUrl":"https://example.com/v1"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = h
        .call(
            "POST",
            "/api/ai/connections",
            Some(AUTHOR),
            json!({"scope":"personal","provider":"claude_cli","name":"x","model":"m"}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    for n in 0..4 {
        let (status, body) = h
            .call(
                "POST",
                "/api/ai/connections",
                Some(AUTHOR),
                json!({"scope":"personal","provider":"openai","name":format!("p{n}"),"model":"m"}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = h
        .call(
            "POST",
            "/api/ai/connections",
            Some(AUTHOR),
            json!({"scope":"personal","provider":"openai","name":"sixth","model":"m"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "personal_limit");
}

#[tokio::test]
async fn command_line_connections_are_the_owners_and_need_a_warning() {
    let h = Harness::new();
    let (status, body) = h
        .call(
            "POST",
            "/api/ai/connections",
            Some(AUTHOR),
            json!({"scope":"organization","provider":"claude_cli","name":"CLI","model":"m"}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h
        .call("GET", "/api/ai/cli-status", Some(AUTHOR), Value::Null)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = h
        .call(
            "POST",
            "/api/ai/connections",
            Some(OWNER),
            json!({"scope":"organization","provider":"claude_cli","name":"CLI","model":"m"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let cli = body["id"].as_i64().unwrap();
    assert_eq!(body["warningAcknowledged"], false);
    let (status, body) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{cli}"),
            Some(OWNER),
            json!({"enabled":true}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "warning_required");
    let (status, body) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{cli}"),
            Some(OWNER),
            json!({"enabled":true,"acknowledgeWarning":true}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["code"], "cli_not_ready",
        "the boundary is not built yet"
    );
    let (status, body) = h
        .call("GET", "/api/ai/cli-status", Some(OWNER), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["claude"]["ready"], false);
    let (status, body) = h
        .call(
            "POST",
            "/api/ai/connections",
            Some(OWNER),
            json!({"scope":"organization","provider":"codex_cli","name":"Codex","model":"m"}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "unsupported_provider");
}

#[tokio::test]
async fn the_secret_is_never_returned_and_is_encrypted_at_rest() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let (status, body) = h
        .call("GET", "/api/ai/connections", Some(OWNER), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains(KEY), "{body}");
    assert_eq!(body["data"][0]["hasSecret"], true);
    let stored: String = h
        .db()
        .query_row(
            "SELECT secret_enc FROM FW_AiConnection WHERE id=?",
            [connection],
            |row| row.get(0),
        )
        .unwrap();
    assert!(stored.starts_with("v1:"), "{stored}");
    assert!(!stored.contains(KEY));
    let (status, body) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{connection}"),
            Some(OWNER),
            json!({"secret":""}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn changing_the_address_needs_the_secret_again() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let (status, body) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{connection}"),
            Some(OWNER),
            json!({"baseUrl":"http://127.0.0.1:9/fake"}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "secret_required");
    let (status, body) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{connection}"),
            Some(OWNER),
            json!({"baseUrl":"http://127.0.0.1:9/fake","secret":KEY}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let consents: i64 = h
        .db()
        .query_row(
            "SELECT count(*) FROM FW_AiConsent WHERE connection_id=?",
            [connection],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(consents, 0, "a new address needs new consent");
}

#[tokio::test]
async fn bad_addresses_are_refused() {
    let h = Harness::new();
    for bad in [
        "http://8.8.8.8/v1",
        "https://user:pass@example.com/v1",
        "https://example.com/v1?x=1",
        "https://example.com/v1#f",
        "ftp://example.com",
    ] {
        let (status, body) = h.call("POST", "/api/ai/connections", Some(OWNER), json!({"scope":"organization","provider":"openai_compatible","name":"x","model":"m","baseUrl":bad,"secret":KEY})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
    let (status, body) = h.call("POST", "/api/ai/connections", Some(OWNER), json!({"scope":"organization","provider":"openai_compatible","name":"x","model":"m","baseUrl":"https://example.com/v1","secret":KEY})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn consent_is_needed_before_the_first_message() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/ai/conversations/{conversation}/messages"),
            Some(AUTHOR),
            json!({"text":"hi"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "consent_required");
    let (status, body) = h
        .call("GET", "/api/ai/connections", Some(AUTHOR), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"][0]["consented"], false);
    h.consent(AUTHOR, connection).await;
    let (_, body) = h
        .call("GET", "/api/ai/connections", Some(AUTHOR), Value::Null)
        .await;
    assert_eq!(body["data"][0]["consented"], true);
}

#[tokio::test]
async fn daily_run_limit_is_enforced_per_person_and_connection() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let (status, body) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{connection}"),
            Some(OWNER),
            json!({"dailyRuns":1}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "first").await;
    h.until_ended(AUTHOR, run).await;
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/ai/conversations/{conversation}/messages"),
            Some(AUTHOR),
            json!({"text":"second"}),
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["code"], "daily_limit");
    let (_, body) = h
        .call("GET", "/api/ai/connections", Some(AUTHOR), Value::Null)
        .await;
    assert_eq!(body["data"][0]["usageToday"]["runs"], 1);
}

#[tokio::test]
async fn the_daily_token_limit_stops_new_runs() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let (status, body) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{connection}"),
            Some(OWNER),
            // A call may hold its output limit (8192 tokens) before it runs, so the limit
            // must cover one call; the first call then reports its large usage.
            json!({"dailyTokensPerson":20000}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[tokens] big").await;
    let body = h.until_ended(AUTHOR, run).await;
    assert_eq!(body["reason"], "limit_tokens", "{body}");
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/ai/conversations/{conversation}/messages"),
            Some(AUTHOR),
            json!({"text":"again"}),
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
}

#[tokio::test]
async fn retention_is_thirty_days_and_only_the_owner_changes_it() {
    let h = Harness::new();
    let (status, body) = h
        .call("GET", "/api/ai/settings", Some(AUTHOR), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["retentionDays"], 30);
    assert_eq!(body["canManage"], false);
    let (status, _) = h
        .call(
            "PUT",
            "/api/ai/settings",
            Some(AUTHOR),
            json!({"retentionDays":7}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for bad in [0, 3651] {
        let (status, _) = h
            .call(
                "PUT",
                "/api/ai/settings",
                Some(OWNER),
                json!({"retentionDays":bad}),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (status, body) = h
        .call(
            "PUT",
            "/api/ai/settings",
            Some(OWNER),
            json!({"retentionDays":7}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = h
        .call("GET", "/api/ai/settings", Some(AUTHOR), Value::Null)
        .await;
    assert_eq!(body["retentionDays"], 7);
}

#[tokio::test]
async fn conversations_older_than_the_retention_period_are_purged_at_start() {
    let mut h = Harness::new();
    let connection = h.fake_connection().await;
    let old = h.conversation(AUTHOR, "sales", connection).await;
    let recent = h.conversation(AUTHOR, "sales", connection).await;
    let ten_days_ago = chrono_free_now() - 10 * 86_400;
    h.db()
        .execute(
            "UPDATE FW_AiConversation SET updated_at=? WHERE id=?",
            rusqlite::params![ten_days_ago, old],
        )
        .unwrap();
    h.restart();
    let (_, listed) = h
        .call(
            "GET",
            "/api/ai/conversations?app=sales",
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(
        ids(&listed).len(),
        2,
        "ten days old is inside the 30 day default"
    );
    h.call(
        "PUT",
        "/api/ai/settings",
        Some(OWNER),
        json!({"retentionDays":5}),
    )
    .await;
    h.restart();
    let (_, listed) = h
        .call(
            "GET",
            "/api/ai/conversations?app=sales",
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(ids(&listed), vec![recent], "the old one is purged at start");
}

fn chrono_free_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test]
async fn the_author_can_delete_a_conversation_and_its_proposal_survives() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h
        .send(AUTHOR, conversation, "[propose] add a small enum")
        .await;
    h.until_ended(AUTHOR, run).await;
    let proposal: i64 = h
        .db()
        .query_row(
            "SELECT proposal_id FROM FW_AiProposalChat WHERE conversation_id=?",
            [conversation],
            |row| row.get(0),
        )
        .unwrap();
    let (status, body) = h
        .call(
            "DELETE",
            &format!("/api/ai/conversations/{conversation}"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = h
        .call(
            "GET",
            &format!("/api/ai/conversations/{conversation}"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let messages: i64 = h
        .db()
        .query_row(
            "SELECT count(*) FROM FW_AiMessage WHERE conversation_id=?",
            [conversation],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(messages, 0);
    let kept: Option<i64> = h
        .db()
        .query_row(
            "SELECT conversation_id FROM FW_AiProposalChat WHERE proposal_id=?",
            [proposal],
            |row| row.get(0),
        )
        .unwrap_or(Some(-1));
    assert_eq!(kept, None, "the proposal survives with no conversation");
    assert_eq!(h.audit_count("ai.chat.delete", "success"), 1);
}

#[tokio::test]
async fn removing_an_app_removes_its_conversations() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let stock = {
        h.consent(OTHER, connection).await;
        h.conversation(OTHER, "stock", connection).await
    };
    let (status, body) = h
        .call(
            "DELETE",
            "/api/designer/artifacts/app/stock",
            Some(OWNER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let remaining: i64 = h
        .db()
        .query_row(
            "SELECT count(*) FROM FW_AiConversation WHERE id=?",
            [stock],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test]
async fn a_refused_request_is_audited() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let (status, _) = h
        .call(
            "POST",
            "/api/ai/conversations",
            Some(VIEWER),
            json!({"app":"sales","connectionId":connection}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // The route class refuses before the handler; the refusal is audited under the route.
    assert!(h.audit_count("ai.chat.create", "denied") >= 1);
}

#[tokio::test]
async fn an_unavailable_connection_cannot_start_a_conversation() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let (status, body) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{connection}"),
            Some(OWNER),
            json!({"enabled":false}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The author cannot see a disabled organization connection at all.
    let (status, _) = h
        .call(
            "POST",
            "/api/ai/conversations",
            Some(AUTHOR),
            json!({"app":"sales","connectionId":connection}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = h
        .call(
            "POST",
            "/api/ai/conversations",
            Some(OWNER),
            json!({"app":"sales","connectionId":connection}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "connection_unavailable");
}

fn tool_rows(h: &Harness, conversation: i64) -> i64 {
    h.db()
        .query_row(
            "SELECT count(*) FROM FW_AiMessage WHERE conversation_id=?1 AND role='tool'",
            [conversation],
            |row| row.get(0),
        )
        .unwrap()
}

/// A member who loses customize on one app keeps nothing of its runs or conversations, even
/// with customize on another app. Writes to the lost app do not reach the connection either.
#[tokio::test]
async fn losing_an_app_closes_its_runs_and_conversations_to_the_member() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] hold").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    h.db()
        .execute_batch(
            "UPDATE FW_AppAccess SET can_customize=0 WHERE account_id=2 AND app='sales';
             INSERT INTO FW_AppAccess(account_id,app,can_open,can_customize) VALUES(2,'stock',0,1);",
        )
        .unwrap();
    let (status, _) = h
        .call(
            "GET",
            &format!("/api/ai/runs/{run}?after=0"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            "POST",
            &format!("/api/ai/runs/{run}/stop"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            "GET",
            &format!("/api/ai/conversations/{conversation}"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = h
        .call(
            "DELETE",
            &format!("/api/ai/conversations/{conversation}"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let kept: i64 = h
        .db()
        .query_row(
            "SELECT count(*) FROM FW_AiConversation WHERE id=?1",
            [conversation],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 1, "a refused delete removes nothing");
    // The app is checked before the connection: a detached conversation is "not found", not
    // "connection unavailable".
    h.db()
        .execute(
            "UPDATE FW_AiConversation SET connection_id=NULL WHERE id=?1",
            [conversation],
        )
        .unwrap();
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/ai/conversations/{conversation}/messages"),
            Some(AUTHOR),
            json!({"text": "hello"}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        h.wait_row(run).await,
        ("stopped".into(), Some("access_lost".into()))
    );
}

/// A waiting poll returns nothing once its session is signed out, even though the run runs on.
#[tokio::test]
async fn a_waiting_poll_is_refused_after_sign_out() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] hold").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Past the last event, so the poll waits for the whole time.
    let poll_path = format!("/api/ai/runs/{run}?after=1000000&wait=3");
    let (poll, logout) = tokio::join!(
        h.call("GET", &poll_path, Some(AUTHOR), Value::Null),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            h.call("POST", "/api/logout", Some(AUTHOR), Value::Null)
                .await
        }
    );
    assert_eq!(logout.0, StatusCode::OK);
    assert_eq!(poll.0, StatusCode::UNAUTHORIZED, "{}", poll.1);
    assert_eq!(
        h.wait_row(run).await,
        ("stopped".into(), Some("signed_out".into()))
    );
}

/// Outside DEV the Designer chat is refused to everyone, and its conversations too. Only the
/// Master Admin still manages connections and settings, for the AI assistant.
#[tokio::test]
async fn design_chat_is_refused_outside_dev_and_only_the_owner_manages_connections() {
    let h = Harness::new_in(Environment::Uat);
    // A design conversation left from DEV, as after a copy of the data.
    h.db()
        .execute_batch(
            "INSERT INTO FW_AiConversation(id,account_id,app,title,created_at,updated_at)
             VALUES(1,1,'sales','t',0,unixepoch());",
        )
        .unwrap();
    let body = json!({
        "scope": "organization", "provider": "openai_compatible", "name": "x",
        "model": "m", "baseUrl": FAKE, "secret": KEY, "enabled": true,
        "accept": true, "text": "x", "app": "sales", "connectionId": 1, "retentionDays": 30,
    });
    let manage = [
        ("GET", "/api/ai/connections"),
        ("POST", "/api/ai/connections"),
        ("PATCH", "/api/ai/connections/1"),
        ("DELETE", "/api/ai/connections/1"),
        ("POST", "/api/ai/connections/1/test"),
        ("GET", "/api/ai/settings"),
        ("PUT", "/api/ai/settings"),
        ("GET", "/api/ai/cli-status"),
    ];
    let design = [
        ("POST", "/api/ai/connections/1/consent"),
        ("GET", "/api/ai/conversations?app=sales"),
        ("POST", "/api/ai/conversations"),
        ("GET", "/api/ai/conversations/1"),
        ("DELETE", "/api/ai/conversations/1"),
        ("POST", "/api/ai/conversations/1/messages"),
    ];
    for (method, path) in manage.into_iter().chain(design) {
        let (status, answer) = h.call(method, path, Some(AUTHOR), body.clone()).await;
        assert!(
            matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
            "{method} {path}: {status} {answer}"
        );
    }
    let connections: i64 = h
        .db()
        .query_row("SELECT count(*) FROM FW_AiConnection", [], |row| row.get(0))
        .unwrap();
    assert_eq!(connections, 0);
    let connection = h.fake_connection().await;
    let (status, answer) = h
        .call("GET", "/api/ai/connections", Some(OWNER), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(ids(&answer), [connection]);
    let (status, answer) = h
        .call("GET", "/api/ai/settings", Some(OWNER), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    for (method, path) in design {
        // The consent route reads `scope` as the notice; absent is the Designer's.
        let mut body = body.clone();
        if path.ends_with("/consent") {
            body = json!({"accept": true});
        }
        let (status, answer) = h.call(method, path, Some(OWNER), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {answer}");
    }
    let messages: i64 = h
        .db()
        .query_row("SELECT count(*) FROM FW_AiMessage", [], |row| row.get(0))
        .unwrap();
    assert_eq!(messages, 0);
}

/// A new address or provider needs a new key in the same request. Until then nothing changes,
/// and after it the consent is gone and the runs on the connection end.
#[tokio::test]
async fn a_new_address_or_provider_needs_a_new_key_and_ends_its_runs() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] hold").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let path = format!("/api/ai/connections/{connection}");
    let (status, body) = h
        .call(
            "PATCH",
            &path,
            Some(OWNER),
            json!({"provider": "anthropic"}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "secret_required");
    let (status, body) = h
        .call(
            "PATCH",
            &path,
            Some(OWNER),
            json!({"baseUrl": "https://example.test/v1"}),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "secret_required");
    assert_eq!(h.run_row(run).0, "running", "a refused change ends nothing");
    let (status, body) = h
        .call(
            "PATCH",
            &path,
            Some(OWNER),
            json!({"baseUrl": "https://example.test/v1", "secret": "sk-test-new-0000"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let consents: i64 = h
        .db()
        .query_row(
            "SELECT count(*) FROM FW_AiConsent WHERE connection_id=?1",
            [connection],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(consents, 0, "the old consent is withdrawn");
    assert_eq!(
        h.wait_row(run).await,
        ("stopped".into(), Some("connection_disabled".into()))
    );
}

/// After a stop, the run makes no further tool calls. Its tool rows stop growing at its end.
/// The run may finish on its own first; either way its rows stop when it ends.
#[tokio::test]
async fn a_stopped_run_makes_no_further_tool_calls() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[loop] go").await;
    let (status, _) = h
        .call(
            "POST",
            &format!("/api/ai/runs/{run}/stop"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (state, reason) = h.wait_row(run).await;
    assert_eq!(state, "stopped");
    assert!(
        matches!(reason.as_deref(), Some("stopped_by_user" | "limit_calls")),
        "{reason:?}"
    );
    let at_end = tool_rows(&h, conversation);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(tool_rows(&h, conversation), at_end);
}

/// Two members on one connection share its daily tokens. A run holds its tokens from admission
/// until they are written, so a second run is refused while the first one's hold leaves no room.
#[tokio::test]
async fn two_runs_on_one_connection_share_the_daily_token_budget() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let (status, body) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{connection}"),
            Some(OWNER),
            json!({"dailyTokensTotal": 20000}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.consent(AUTHOR, connection).await;
    h.consent(OWNER, connection).await;
    let author_conversation = h.conversation(AUTHOR, "sales", connection).await;
    let owner_conversation = h.conversation(OWNER, "sales", connection).await;
    // Sixty stored messages of a thousand bytes make the first call's input large, so its
    // hold takes the whole daily room.
    {
        let db = h.db();
        for _ in 0..60 {
            db.execute(
                "INSERT INTO FW_AiMessage(conversation_id,run_id,role,content_json,created_at)
                 VALUES(?1,NULL,'user',?2,0)",
                params![
                    author_conversation,
                    json!({"text": "x".repeat(1000)}).to_string()
                ],
            )
            .unwrap();
        }
    }
    let author_run = h.send(AUTHOR, author_conversation, "[wait] a").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/ai/conversations/{owner_conversation}/messages"),
            Some(OWNER),
            json!({"text": "[wait] b"}),
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["code"], "daily_limit");
    h.call(
        "POST",
        &format!("/api/ai/runs/{author_run}/stop"),
        Some(AUTHOR),
        Value::Null,
    )
    .await;
    assert_eq!(h.wait_row(author_run).await.0, "stopped");
}

/// A daily token limit below 20000 is refused as an invalid field, for each of the two limits.
#[tokio::test]
async fn a_daily_token_limit_below_twenty_thousand_is_refused() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let path = format!("/api/ai/connections/{connection}");
    for field in ["dailyTokensPerson", "dailyTokensTotal"] {
        let (status, body) = h
            .call("PATCH", &path, Some(OWNER), json!({ field: 19999 }))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {body}");
        assert_eq!(body["code"], "invalid_token_limit");
        let (status, body) = h
            .call("PATCH", &path, Some(OWNER), json!({ field: 20000 }))
            .await;
        assert_eq!(status, StatusCode::OK, "{field}: {body}");
    }
}

/// Deleting a connection ends its running run as connection_disabled. The run keeps its row,
/// and the row no longer names the deleted connection.
#[tokio::test]
async fn deleting_a_connection_ends_its_run_and_keeps_the_row() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] hold").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, body) = h
        .call(
            "DELETE",
            &format!("/api/ai/connections/{connection}"),
            Some(OWNER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        h.wait_row(run).await,
        ("stopped".into(), Some("connection_disabled".into()))
    );
    let connection_id: Option<i64> = h
        .db()
        .query_row(
            "SELECT connection_id FROM FW_AiRun WHERE id=?",
            [run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(connection_id, None);
}

/// At most 20 pending chat proposals per person. The 1.1.1 rollback still has 30 places of its
/// 50, because it counts chat proposals it cannot show.
#[tokio::test]
async fn chat_proposals_stop_at_twenty_pending() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    {
        let db = h.db();
        for _ in 0..20 {
            db.execute(
                "INSERT INTO FW_AiProposal(token_id,account_id,change_set_json,preview_json,status,created_at)
                 VALUES(NULL,2,'{}','{}','pending',1)",
                [],
            )
            .unwrap();
        }
    }
    let run = h.send(AUTHOR, conversation, "[propose] add a value").await;
    let body = h.until_ended(AUTHOR, run).await;
    let refused = body["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|event| event["type"] == "tool" && event["code"] == "proposal_limit");
    assert!(refused, "{body}");
}

/// The connection test is limited to one every few seconds, and a person cannot test another
/// person's connection.
#[tokio::test]
async fn the_connection_test_is_throttled_and_private() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let path = format!("/api/ai/connections/{connection}/test");
    let (status, body) = h.call("POST", &path, Some(OWNER), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], true);
    let (status, body) = h.call("POST", &path, Some(OWNER), Value::Null).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["code"], "throttled");
    let (status, created) = h
        .call(
            "POST",
            "/api/ai/connections",
            Some(AUTHOR),
            json!({"scope": "personal", "provider": "anthropic", "name": "Mine",
                   "model": "m", "secret": KEY, "enabled": false}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let mine = created["id"].as_i64().unwrap();
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/ai/connections/{mine}/test"),
            Some(OWNER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// Old conversations are purged by any chat request, not only by a send. Read-only traffic is
/// enough.
#[tokio::test]
async fn read_only_chat_traffic_runs_the_retention_purge() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    let old = chrono_free_now() - 90 * 86_400;
    h.db()
        .execute(
            "INSERT INTO FW_AiConversation(account_id,app,connection_id,title,created_at,updated_at)
             VALUES(2,'sales',?1,'old',?2,?2)",
            params![connection, old],
        )
        .unwrap();
    let old_id = h.db().last_insert_rowid();
    let (status, body) = h
        .call(
            "GET",
            "/api/ai/conversations?app=sales",
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let left: i64 = h
        .db()
        .query_row(
            "SELECT count(*) FROM FW_AiConversation WHERE id=?1",
            [old_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn another_master_admin_may_only_switch_the_command_line_connection_off() {
    let h = Harness::new();
    let (status, body) = h
        .call(
            "POST",
            "/api/ai/connections",
            Some(OWNER),
            json!({"scope":"organization","provider":"claude_cli","name":"CLI","model":"m"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let cli = body["id"].as_i64().unwrap();
    h.db()
        .execute_batch("INSERT INTO FW_InstanceAdmin(account_id, granted_by) VALUES(2,1)")
        .unwrap();
    let path = format!("/api/ai/connections/{cli}");
    // Off, it is not listed and cannot be changed or turned on.
    let (_, body) = h
        .call("GET", "/api/ai/connections", Some(AUTHOR), Value::Null)
        .await;
    assert!(!ids(&body).contains(&cli), "{body}");
    let on = json!({"enabled":true,"acknowledgeWarning":true});
    let (status, body) = h.call("PATCH", &path, Some(AUTHOR), on.clone()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // The primary owner turned it on.
    h.db()
        .execute(
            "UPDATE FW_AiConnection SET enabled=1, warning_ack_by=1, warning_ack_at=1 WHERE id=?",
            [cli],
        )
        .unwrap();
    let (_, body) = h
        .call("GET", "/api/ai/connections", Some(AUTHOR), Value::Null)
        .await;
    let row = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == cli)
        .unwrap_or_else(|| panic!("{body}"));
    assert_eq!(row["usable"], false);
    assert_eq!(row["unusableReason"], "primary_only");
    for (method, path, request) in [
        ("GET", "/api/ai/cli-status".to_string(), Value::Null),
        (
            "POST",
            "/api/ai/connections".to_string(),
            json!({"scope":"organization","provider":"claude_cli","name":"Two","model":"m"}),
        ),
        ("PATCH", path.clone(), on),
        (
            "PATCH",
            path.clone(),
            json!({"enabled":false,"name":"Mine"}),
        ),
        ("DELETE", path.clone(), Value::Null),
        ("POST", format!("{path}/test"), json!({})),
    ] {
        let (status, body) = h.call(method, &path, Some(AUTHOR), request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {body}");
    }
    let body = json!({"app":"sales","connectionId":cli});
    let (status, body) = h
        .call("POST", "/api/ai/conversations", Some(AUTHOR), body)
        .await;
    assert_eq!(body["code"], "connection_unavailable", "{status}: {body}");
    // A conversation on it from the time before cannot run.
    h.db()
        .execute(
            "INSERT INTO FW_AiConversation(account_id, app, connection_id, title, created_at, updated_at)
             VALUES(2,'sales',?,'',1,1)",
            [cli],
        )
        .unwrap();
    let conversation: i64 = h
        .db()
        .query_row("SELECT max(id) FROM FW_AiConversation", [], |row| {
            row.get(0)
        })
        .unwrap();
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/ai/conversations/{conversation}/messages"),
            Some(AUTHOR),
            json!({"text":"hello"}),
        )
        .await;
    assert!(!status.is_success(), "{body}");
    let (status, body) = h
        .call("PATCH", &path, Some(AUTHOR), json!({"enabled":false}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false);
}
