//! Assistant runs under change: the view a run and its history belong to, the last check before
//! anything leaves, the limits of a CLI run, the usage kept, and an end that cannot be written.
#[path = "common/ai_data.rs"]
mod common;

use axum::http::StatusCode;
use common::*;
use formalys::auth::recheck::seam;
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

const FAKE: &str = "http://127.0.0.1/fake";
const CLI: &str = "http://127.0.0.1/fake-agent";

/// A site with the sales data open, a connection to the fake, and the member's conversation.
async fn setup(address: &str) -> (Site, i64, i64) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe { std::env::set_var("FORMALYS_TEST_AI", "1") });
    let site = Site::new().await;
    site.open_sales().await;
    let (status, body) = site
        .call_http(
            OWNER,
            "POST",
            "/api/ai/connections",
            json!({"scope":"organization","provider":"openai_compatible","name":"Fake",
                   "model":"fake-1","baseUrl":address,"secret":"sk-test-synthetic-0000",
                   "enabled":true}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let connection = body["id"].as_i64().unwrap();
    let conversation = assistant(&site, MEMBER, connection).await;
    (site, connection, conversation)
}

async fn assistant(site: &Site, person: i64, connection: i64) -> i64 {
    let (status, body) = site
        .call_http(
            person,
            "POST",
            &format!("/api/ai/connections/{connection}/consent"),
            json!({"accept":true,"scope":"records"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = site
        .call_http(
            person,
            "POST",
            "/api/ai/conversations",
            json!({"app":"sales","connectionId":connection,"mode":"assistant"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_i64().unwrap()
}

async fn message(site: &Site, person: i64, conversation: i64, text: &str) -> (StatusCode, Value) {
    site.call_http(
        person,
        "POST",
        &format!("/api/ai/conversations/{conversation}/messages"),
        json!({"text":text}),
    )
    .await
}

async fn send(site: &Site, conversation: i64, text: &str) -> i64 {
    let (status, body) = message(site, MEMBER, conversation, text).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    body["runId"].as_i64().unwrap()
}

/// The stored end of a run, without a poll that would check the run itself.
async fn stored(site: &Site, run: i64, within: Duration) -> (String, Option<String>) {
    let started = Instant::now();
    loop {
        let row: (String, Option<String>) = site
            .db()
            .query_row(
                "SELECT status, reason FROM FW_AiAssistantRun WHERE id=?1",
                [run],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        if row.0 != "running" || started.elapsed() >= within {
            return row;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn reason(site: &Site, run: i64) -> String {
    let row = stored(site, run, Duration::from_secs(10)).await;
    row.1.unwrap_or(row.0)
}

fn usage(site: &Site, run: i64) -> (i64, i64) {
    site.db()
        .query_row(
            "SELECT input_tokens, output_tokens FROM FW_AiAssistantRun WHERE id=?1",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

/// Every event of an ended run.
async fn events(site: &Site, run: i64) -> Vec<Value> {
    let (status, body) = site
        .call_http(
            MEMBER,
            "GET",
            &format!("/api/ai/runs/{run}?after=0"),
            Value::Null,
        )
        .await;
    if status != StatusCode::OK {
        return Vec::new();
    }
    body["events"].as_array().unwrap().clone()
}

async fn transcript(site: &Site, conversation: i64) -> String {
    let (status, body) = site
        .call_http(
            MEMBER,
            "GET",
            &format!("/api/ai/conversations/{conversation}"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body.to_string()
}

/// What the run holds in memory: its events, readable even after the person lost the app.
fn said(site: &Site, conversation: i64) -> String {
    site.db()
        .prepare("SELECT content_json FROM FW_AiAssistantMessage WHERE conversation_id=?1 AND role='assistant'")
        .unwrap()
        .query_map([conversation], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .join("\n")
}

/// Runs `change` the `nth` time a run reaches the point.
fn at(site: &Site, point: &'static str, nth: usize, change: &'static str) {
    let seen = AtomicUsize::new(0);
    seam::set(&site.dir, move |reached, db| {
        if reached == point && seen.fetch_add(1, Ordering::SeqCst) + 1 == nth {
            db.execute_batch(change).unwrap();
        }
    });
}

const CLOSE_CITY: &str =
    "DELETE FROM FW_AiDataField WHERE table_name='SALES_Customer' AND field='city'";
const LOSE_OPEN: &str = "DELETE FROM FW_AppAccess WHERE account_id=2 AND app='sales'";

#[tokio::test]
async fn a_field_closed_after_a_result_stops_the_run_before_the_next_call() {
    let (site, _, conversation) = setup(FAKE).await;
    // The third call would carry the result of the search.
    at(&site, "ai.send", 3, CLOSE_CITY);
    let run = send(&site, conversation, "who are our customers?").await;
    assert_eq!(reason(&site, run).await, "access_changed");
    assert!(!said(&site, conversation).contains("Found"));
}

#[tokio::test]
async fn a_cli_run_ends_when_the_view_changes() {
    let (site, _, conversation) = setup(CLI).await;
    let run = send(&site, conversation, "[hold]").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    site.db().execute_batch(CLOSE_CITY).unwrap();
    assert_eq!(reason(&site, run).await, "access_changed");
}

#[tokio::test]
async fn turns_from_another_view_replay_only_what_the_person_wrote() {
    let (site, _, conversation) = setup(FAKE).await;
    let run = send(&site, conversation, "who are our customers?").await;
    assert_eq!(reason(&site, run).await, "completed");
    let run = send(&site, conversation, "[history]").await;
    assert_eq!(reason(&site, run).await, "completed");
    let sent = events(&site, run).await;
    let same = sent.iter().find(|event| event["type"] == "text").unwrap();
    assert!(
        same["text"].as_str().unwrap().contains("Searching"),
        "{same}"
    );

    site.db().execute_batch(CLOSE_CITY).unwrap();
    let run = send(&site, conversation, "[history]").await;
    assert_eq!(reason(&site, run).await, "completed");
    let sent: String = events(&site, run)
        .await
        .iter()
        .filter_map(|event| event["text"].as_str())
        .collect();
    assert!(sent.contains("who are our customers?"), "{sent}");
    for hidden in ["Searching", "search_records", "ToolResult", "Assistant"] {
        assert!(!sent.contains(hidden), "{hidden}: {sent}");
    }
    assert!(transcript(&site, conversation).await.contains("Searching"));
}

#[tokio::test]
async fn a_right_lost_after_admission_stops_the_call_before_it_is_sent() {
    for address in [FAKE, CLI] {
        let (site, _, conversation) = setup(address).await;
        at(&site, "ai.send", 1, LOSE_OPEN);
        let run = send(&site, conversation, "[spent:9] hello").await;
        assert_eq!(reason(&site, run).await, "access_lost");
        assert_eq!(said(&site, conversation), "", "{address}");
        assert_eq!(usage(&site, run), (0, 0), "{address}: nothing was sent");
    }
}

#[tokio::test]
async fn a_right_lost_during_a_tool_keeps_its_result_from_the_cli() {
    let (site, _, conversation) = setup(CLI).await;
    at(&site, "ai.deliver", 1, "UPDATE FW_AiDataApp SET enabled=0");
    let run = send(&site, conversation, "[tool]").await;
    assert_eq!(reason(&site, run).await, "access_lost");
    assert!(!said(&site, conversation).contains("delivered"));
}

/// The watcher looks every two seconds; the save must not wait for it.
#[tokio::test]
async fn saving_the_policy_and_signing_out_end_live_runs_at_once() {
    for case in ["policy", "sign out"] {
        let (site, _, conversation) = setup(FAKE).await;
        let run = send(&site, conversation, "[wait]").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let expected = if case == "policy" {
            site.set_policy(
                "sales",
                true,
                json!([table("SALES_Customer", true, true, &["name"])]),
            )
            .await;
            "access_changed"
        } else {
            let (status, body) = site
                .call_http(MEMBER, "POST", "/api/logout", json!({}))
                .await;
            assert!(status.is_success(), "{status} {body}");
            "signed_out"
        };
        let row = stored(&site, run, Duration::from_secs(1)).await;
        assert_eq!(row.1.as_deref(), Some(expected), "{case}: {row:?}");
    }
}

/// Leaves this much of the person's daily tokens.
fn leave(site: &Site, connection: i64, tokens: i64) {
    site.db()
        .execute(
            "INSERT INTO FW_AiUsageDay(day,account_id,connection_id,runs,input_tokens,output_tokens,seconds)
             SELECT date('now'), 2, id, 0, daily_tokens_person - ?2, 0, 0
             FROM FW_AiConnection WHERE id=?1",
            [connection, tokens],
        )
        .unwrap();
}

#[tokio::test]
async fn a_run_does_not_count_its_own_reservation_against_itself() {
    let (site, connection, conversation) = setup(CLI).await;
    // Less than one full call: the reservation takes all of it.
    leave(&site, connection, 8_000);
    let run = send(&site, conversation, "[tool]").await;
    assert_eq!(reason(&site, run).await, "completed");
    assert!(said(&site, conversation).contains("delivered"));
}

#[tokio::test]
async fn reported_usage_replaces_the_reservation_while_a_run_is_live() {
    let (site, connection, conversation) = setup(CLI).await;
    site.db()
        .execute("UPDATE FW_AiConnection SET daily_tokens_total=52000", [])
        .unwrap();
    let other = assistant(&site, SECOND, connection).await;
    let run = send(&site, conversation, "[spent:50000][hold]").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, body) = message(&site, SECOND, other, "hello").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(stored(&site, run, Duration::ZERO).await.0, "running");

    let (status, body) = site
        .call_http(
            MEMBER,
            "POST",
            &format!("/api/ai/runs/{run}/stop"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(reason(&site, run).await, "stopped_by_user");
    assert_eq!(usage(&site, run), (50000, 2));

    site.db()
        .execute("UPDATE FW_AiConnection SET daily_tokens_total=120000", [])
        .unwrap();
    // A new conversation: the fake reads the first tag of a history's user turns.
    let fresh = assistant(&site, MEMBER, connection).await;
    let run = send(&site, fresh, "[spent:200000][hold]").await;
    assert_eq!(reason(&site, run).await, "limit_tokens");
}

#[tokio::test]
async fn usage_the_provider_reported_is_kept_when_a_run_fails() {
    for (address, text, expected) in [(FAKE, "[cut]", (7, 3)), (CLI, "[spent:100][die]", (100, 2))]
    {
        let (site, _, conversation) = setup(address).await;
        let run = send(&site, conversation, text).await;
        stored(&site, run, Duration::from_secs(10)).await;
        assert_eq!(usage(&site, run), expected, "{text}");
    }
}

#[tokio::test]
async fn an_end_that_cannot_be_written_is_written_later_once() {
    let (site, _, conversation) = setup(FAKE).await;
    site.db()
        .execute_batch(
            "CREATE TRIGGER block_end BEFORE UPDATE OF status ON FW_AiAssistantRun
             BEGIN SELECT RAISE(ABORT, 'blocked'); END",
        )
        .unwrap();
    let run = send(&site, conversation, "hello").await;
    let started = Instant::now();
    loop {
        let (status, body) = site
            .call_http(
                MEMBER,
                "GET",
                &format!("/api/ai/runs/{run}?after=0&wait=1"),
                Value::Null,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["status"] == "done" {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "{body}");
    }
    assert_eq!(stored(&site, run, Duration::ZERO).await.0, "running");
    site.db().execute_batch("DROP TRIGGER block_end").unwrap();
    assert_eq!(stored(&site, run, Duration::from_secs(40)).await.0, "done");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let posted: (i64, i64) = site
        .db()
        .query_row(
            "SELECT sum(input_tokens), sum(output_tokens) FROM FW_AiUsageDay",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(posted, usage(&site, run));
    assert!(posted.0 > 0);
}
