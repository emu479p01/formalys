//! Chat in Designer: a whole conversation, every reason a run can end, and stop.
#[path = "common/chat.rs"]
mod chat;

use axum::http::StatusCode;
use chat::*;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn event_types(body: &Value) -> Vec<String> {
    body["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| {
            format!(
                "{}:{}",
                event["type"].as_str().unwrap_or(""),
                event["state"].as_str().unwrap_or("")
            )
        })
        .collect()
}

#[tokio::test]
async fn whole_conversation_proposes_a_change_that_the_approval_route_applies() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h
        .send(AUTHOR, conversation, "[propose] add a small enum")
        .await;
    let body = h.until_ended(AUTHOR, run).await;
    assert_eq!(body["status"], "done", "{body}");
    assert_eq!(body["reason"], "completed", "{body}");
    let kinds = event_types(&body);
    assert!(kinds.contains(&"tool:started".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"tool:done".to_string()), "{kinds:?}");
    let failed = body["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["state"] == "failed")
        .cloned();
    assert!(failed.is_none(), "{failed:?}");
    let proposed = body["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["name"] == "propose_change_set" && event["state"] == "done")
        .expect("propose event");
    let proposal = proposed["proposalId"].as_i64().expect("proposal id");

    let (status, view) = h
        .call(
            "GET",
            &format!("/api/ai/conversations/{conversation}"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let roles: Vec<&str> = view["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles.first(), Some(&"user"), "{roles:?}");
    assert!(roles.contains(&"tool"), "{roles:?}");
    let tool = view["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool" && m["content"]["proposalId"].is_number());
    assert_eq!(tool.unwrap()["content"]["proposalId"], proposal);
    assert!(view["messages"].to_string().find("sk-test").is_none());

    let (status, inbox) = h
        .call(
            "GET",
            "/api/designer/ai-proposals",
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{inbox}");
    let item = inbox["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == proposal)
        .expect("in inbox");
    assert_eq!(item["tokenName"], "AI chat");
    assert_eq!(item["conversationId"], conversation);

    // Only the author sees the conversation link; the owner sees the proposal without it.
    let (status, owner_inbox) = h
        .call(
            "GET",
            "/api/designer/ai-proposals",
            Some(OWNER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{owner_inbox}");
    let seen = owner_inbox["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == proposal)
        .expect("owner sees it");
    assert!(seen["conversationId"].is_null(), "{seen}");

    let (status, other_inbox) = h
        .call(
            "GET",
            "/api/designer/ai-proposals",
            Some(OTHER),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{other_inbox}");
    assert!(
        other_inbox["data"]
            .to_string()
            .find(&format!("\"id\":{proposal},"))
            .is_none(),
        "{other_inbox}"
    );

    let (status, approved) = h
        .call(
            "POST",
            &format!("/api/designer/ai-proposals/{proposal}/approve"),
            Some(OWNER),
            json!({"confirmation":true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let count: i64 = h
        .db()
        .query_row(
            "SELECT count(*) FROM FW_Artifact WHERE name='SALES_Chat' AND app='sales'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

/// An instance from 1.1.1 has the AI tables of 1.1.0 and 1.1.1 and nothing of chat.
/// Connections made before there were destination revisions get one when the server starts.
#[tokio::test]
async fn an_upgraded_database_gives_each_connection_a_destination_revision() {
    let dir = new_dir();
    let db = formalys::schema::initialize(
        &dir.join("web.db"),
        formalys::schema::Instance { name: "test", environment: "DEV", origin: ORIGIN },
        |tx| {
            tx.execute_batch("INSERT INTO FW_Account(id,email,display_name) VALUES(1,'owner@example.test','Owner');
                 INSERT INTO FW_InstanceOwner VALUES(1,1);
                 INSERT INTO FW_AuthConfig(id,owner_email) VALUES(1,'owner@example.test');")
        },
    )
    .unwrap();
    db.execute_batch(
        "DROP TRIGGER FW_AiDestination_new; DROP TRIGGER FW_AiDestination_moved;
         DROP TABLE FW_AiDestination;
         INSERT INTO FW_AiConnection(provider,name,model,created_at,updated_at)
         VALUES('openai','Old','m',0,0);",
    )
    .unwrap();
    drop(db);
    std::fs::write(
        dir.join("instance.json"),
        r#"{"schema":11,"instance":"test","env":"DEV","origin":"https://forms.example.test"}"#,
    )
    .unwrap();
    drop(formalys::server::load_app(&dir).unwrap());
    let db = Connection::open(dir.join("web.db")).unwrap();
    let revisions: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_AiDestination JOIN FW_AiConnection ON id=connection_id",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(revisions, 1);
}

#[tokio::test]
async fn an_upgraded_1_1_1_database_gets_the_chat_tables() {
    let dir = new_dir();
    let db = formalys::schema::initialize(
        &dir.join("web.db"),
        formalys::schema::Instance { name: "test", environment: "DEV", origin: ORIGIN },
        |tx| {
            tx.execute_batch("INSERT INTO FW_Account(id,email,display_name) VALUES(1,'owner@example.test','Owner');
                 INSERT INTO FW_InstanceOwner VALUES(1,1);
                 INSERT INTO FW_AuthConfig(id,owner_email) VALUES(1,'owner@example.test');")
        },
    )
    .unwrap();
    db.execute_batch("DROP TABLE FW_AiUsageDay; DROP TABLE FW_AiProposalChat; DROP TABLE FW_AiMessage;
        DROP TABLE FW_AiRun; DROP TABLE FW_AiConversation; DROP TABLE FW_AiConsent; DROP TABLE FW_AiDestination;
        DROP TABLE FW_AiConnection;
        DROP TABLE FW_AiChatSettings;")
        .unwrap();
    drop(db);
    std::fs::write(
        dir.join("instance.json"),
        r#"{"schema":11,"instance":"test","env":"DEV","origin":"https://forms.example.test"}"#,
    )
    .unwrap();
    let loaded = formalys::server::load_app(&dir).unwrap();
    drop(loaded);
    let db = Connection::open(dir.join("web.db")).unwrap();
    let tables: i64 = db
        .query_row("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('FW_AiConnection','FW_AiConversation','FW_AiRun','FW_AiMessage','FW_AiUsageDay')", [], |row| row.get(0))
        .unwrap();
    assert_eq!(tables, 5);
    let version: i64 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 11);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_plain_question_uses_the_inspection_tools_and_completes() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "what is in this app?").await;
    let body = h.until_ended(AUTHOR, run).await;
    assert_eq!(body["reason"], "completed", "{body}");
    assert_eq!(h.run_row(run), ("done".into(), Some("completed".into())));
    assert_eq!(h.audit_count("ai.tool.get_capabilities", "success"), 1);
    assert_eq!(h.audit_count("ai.tool.list_artifacts", "success"), 1);
    assert_eq!(h.audit_count("ai.run.end.completed", "success"), 1);
}

#[tokio::test]
async fn provider_failures_end_with_their_codes_and_no_provider_text() {
    let cases = [
        ("[fail:auth]", "provider_auth", "failed"),
        ("[fail:rate]", "provider_rate_limit", "failed"),
        ("[fail:down]", "provider_unavailable", "failed"),
        ("[fail:refused]", "provider_refused", "failed"),
        ("[fail:other]", "provider_error", "failed"),
        ("[fail:boundary]", "boundary_violation", "failed"),
    ];
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    for (text, reason, status) in cases {
        let conversation = h.conversation(AUTHOR, "sales", connection).await;
        let run = h.send(AUTHOR, conversation, text).await;
        let body = h.until_ended(AUTHOR, run).await;
        assert_eq!(body["reason"], reason, "{body}");
        assert_eq!(body["status"], status, "{body}");
        assert_eq!(h.run_row(run).1.as_deref(), Some(reason));
        assert!(!body.to_string().contains("sk-test"), "{body}");
    }
    assert_eq!(h.audit_count("ai.boundary", "denied"), 1);
}

#[tokio::test]
async fn a_looping_model_stops_at_the_call_limit() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[loop] keep looking").await;
    let body = h.until_ended(AUTHOR, run).await;
    assert_eq!(body["reason"], "limit_calls", "{body}");
    assert_eq!(body["status"], "stopped", "{body}");
}

#[tokio::test]
async fn very_large_usage_ends_the_run_at_the_token_limit() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[tokens] big answer").await;
    let body = h.until_ended(AUTHOR, run).await;
    assert_eq!(body["reason"], "limit_tokens", "{body}");
    assert!(
        body["usage"]["inputTokens"].as_i64().unwrap() >= 5_000_000,
        "{body}"
    );
}

#[tokio::test]
async fn stop_ends_a_waiting_run_within_three_seconds() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] take your time").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let started = Instant::now();
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/ai/runs/{run}/stop"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ended = h.until_ended(AUTHOR, run).await;
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "stop took {:?}",
        started.elapsed()
    );
    assert_eq!(ended["reason"], "stopped_by_user", "{ended}");
    assert_eq!(ended["status"], "stopped", "{ended}");
}

#[tokio::test]
async fn a_second_message_while_a_run_is_active_is_busy() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] hold").await;
    let (status, body) = h
        .call(
            "POST",
            &format!("/api/ai/conversations/{conversation}/messages"),
            Some(AUTHOR),
            json!({"text":"again"}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "busy");
    h.call(
        "POST",
        &format!("/api/ai/runs/{run}/stop"),
        Some(AUTHOR),
        Value::Null,
    )
    .await;
    h.until_ended(AUTHOR, run).await;
}

#[tokio::test]
async fn signing_out_ends_the_run_as_signed_out() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] hold").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, _) = h
        .call("POST", "/api/logout", Some(AUTHOR), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.run_row(run).0 == "running" && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        h.run_row(run),
        ("stopped".into(), Some("signed_out".into()))
    );
}

#[tokio::test]
async fn losing_customize_ends_the_run_as_access_lost() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] hold").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    h.db()
        .execute(
            "UPDATE FW_AppAccess SET can_customize=0 WHERE account_id=2 AND app='sales'",
            [],
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.run_row(run).0 == "running" && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        h.run_row(run),
        ("stopped".into(), Some("access_lost".into()))
    );
}

#[tokio::test]
async fn disabling_the_connection_ends_its_runs() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] hold").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, body) = h
        .call(
            "PATCH",
            &format!("/api/ai/connections/{connection}"),
            Some(OWNER),
            json!({"enabled":false}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        h.wait_row(run).await,
        ("stopped".into(), Some("connection_disabled".into()))
    );
}

#[tokio::test]
async fn a_restart_ends_runs_that_were_left_running() {
    let mut h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    h.db()
        .execute(
            "INSERT INTO FW_AiRun(conversation_id,account_id,connection_id,status,started_at) VALUES(?,2,?,'running',1)",
            [conversation, connection],
        )
        .unwrap();
    let run: i64 = h
        .db()
        .query_row("SELECT max(id) FROM FW_AiRun", [], |row| row.get(0))
        .unwrap();
    h.restart();
    assert_eq!(
        h.run_row(run),
        ("stopped".into(), Some("server_restart".into()))
    );
}

#[tokio::test]
async fn a_run_that_takes_too_long_ends_at_the_time_limit() {
    let h = Harness::new();
    let (status, body) = h
        .call(
            "POST",
            "/api/ai/connections",
            Some(OWNER),
            json!({"scope":"organization","provider":"openai_compatible","name":"Short",
                   "model":"fake-1","baseUrl":"http://127.0.0.1/fake-short","secret":KEY,"enabled":true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let connection = body["id"].as_i64().unwrap();
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] slow").await;
    let ended = h.until_ended(AUTHOR, run).await;
    assert_eq!(ended["reason"], "limit_time", "{ended}");
    assert_eq!(ended["status"], "stopped", "{ended}");
}

#[tokio::test]
async fn a_completed_run_stays_readable_with_its_events_while_remembered() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "hello").await;
    let body = h.until_ended(AUTHOR, run).await;
    let next = body["next"].as_u64().unwrap();
    let (status, again) = h
        .call(
            "GET",
            &format!("/api/ai/runs/{run}?after={next}&wait=0"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["events"].as_array().unwrap().len(), 0);
    assert_eq!(again["status"], "done");
}

/// A long conversation returns its newest 200 messages, and a stored tool result keeps only its
/// summary, not the payload it showed the model.
#[tokio::test]
async fn a_long_conversation_returns_its_newest_messages_and_tools_keep_no_payload() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    {
        let db = h.db();
        for n in 0..250 {
            db.execute(
                "INSERT INTO FW_AiMessage(conversation_id,run_id,role,content_json,created_at)
                 VALUES(?1,NULL,'user',?2,1)",
                params![conversation, json!({"text": format!("m{n}")}).to_string()],
            )
            .unwrap();
        }
    }
    let (status, body) = h
        .call(
            "GET",
            &format!("/api/ai/conversations/{conversation}"),
            Some(AUTHOR),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 200);
    assert_eq!(body["truncated"], true);
    assert_eq!(messages[0]["content"]["text"], "m50");
    assert_eq!(messages[199]["content"]["text"], "m249");
    let run = h.send(AUTHOR, conversation, "[propose] add a value").await;
    h.until_ended(AUTHOR, run).await;
    let raw: String = h
        .db()
        .query_row(
            "SELECT content_json FROM FW_AiMessage
             WHERE conversation_id=?1 AND role='tool' LIMIT 1",
            [conversation],
            |row| row.get(0),
        )
        .unwrap();
    let stored: Value = serde_json::from_str(&raw).unwrap();
    assert!(stored.get("payload").is_none(), "{raw}");
    assert!(stored["summary"].is_string(), "{raw}");
}

/// Streamed text is joined into a few events, not one event per delta.
#[tokio::test]
async fn streamed_text_is_joined_into_few_events() {
    let h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = h.send(AUTHOR, conversation, "[wait] hold").await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    h.call(
        "POST",
        &format!("/api/ai/runs/{run}/stop"),
        Some(AUTHOR),
        Value::Null,
    )
    .await;
    let body = h.until_ended(AUTHOR, run).await;
    let events = body["events"].as_array().unwrap();
    let texts: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == "text")
        .collect();
    assert!(texts.len() <= 3, "{} text events", texts.len());
    let total: usize = texts
        .iter()
        .map(|event| event["text"].as_str().unwrap().len())
        .sum();
    assert!(total >= 10, "{body}");
}

/// Chat refuses, with 503, while startup recovery has failed. It is retried on the next use.
#[tokio::test]
async fn chat_refuses_until_startup_recovery_succeeds() {
    let mut h = Harness::new();
    let connection = h.fake_connection().await;
    h.consent(AUTHOR, connection).await;
    let conversation = h.conversation(AUTHOR, "sales", connection).await;
    let run = {
        let db = h.db();
        db.execute(
            "INSERT INTO FW_AiRun(conversation_id,account_id,connection_id,status,started_at)
             VALUES(?1,2,?2,'running',1)",
            params![conversation, connection],
        )
        .unwrap();
        db.last_insert_rowid()
    };
    h.db()
        .execute_batch(
            "CREATE TRIGGER block_recovery BEFORE UPDATE ON FW_AiRun
             BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
        )
        .unwrap();
    h.restart();
    let (status, body) = h
        .call("GET", "/api/ai/settings", Some(OWNER), Value::Null)
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "chat_unavailable");
    h.db().execute_batch("DROP TRIGGER block_recovery").unwrap();
    let (status, body) = h
        .call("GET", "/api/ai/settings", Some(OWNER), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        h.run_row(run),
        ("stopped".into(), Some("server_restart".into()))
    );
}
