//! Chat access: who may see and change connections, conversations and runs, the secret,
//! consent, limits, retention and what happens when an app is removed.
#[path = "common/chat.rs"]
mod chat;

use axum::http::StatusCode;
use chat::*;
use serde_json::{Value, json};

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
            json!({"dailyTokensPerson":1000}),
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
    assert!(h.audit_count("/api/ai/conversations", "denied") >= 1);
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
