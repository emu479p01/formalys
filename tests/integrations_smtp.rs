//! SMTP settings and sending: owner only, the password stays encrypted and
//! hidden, STARTTLS is required, headers cannot be injected, and sends are
//! limited per account and audited without their content.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use js::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

const SMTP_PASSWORD: &str = "synthetic-smtp-secret";

/// A local SMTP server that greets and then offers no STARTTLS. It records
/// every command it receives, so a test can see whether mail was attempted.
struct FakeSmtp {
    port: u16,
    transcript: Arc<Mutex<Vec<String>>>,
}

fn fake_smtp() -> FakeSmtp {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let transcript = Arc::new(Mutex::new(Vec::new()));
    let log = transcript.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut writer = stream.try_clone().unwrap();
            let _ = writer.set_write_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = writer.write_all(b"220 fake.example.test ESMTP\r\n");
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                log.lock().unwrap().push(line.clone());
                let reply: &[u8] = if line.starts_with("EHLO") || line.starts_with("HELO") {
                    b"250 fake.example.test\r\n"
                } else if line.starts_with("QUIT") {
                    b"221 bye\r\n"
                } else {
                    b"250 OK\r\n"
                };
                if writer.write_all(reply).is_err() || line.starts_with("QUIT") {
                    break;
                }
            }
        }
    });
    FakeSmtp { port, transcript }
}

impl FakeSmtp {
    fn sent_mail(&self) -> bool {
        self.transcript.lock().unwrap().iter().any(|line| {
            line.starts_with("MAIL FROM") || line.starts_with("RCPT TO") || line == "DATA"
        })
    }
}

fn settings(port: u16) -> Value {
    json!({
        "host": "127.0.0.1",
        "port": port,
        "secure": false,
        "username": "",
        "fromAddress": "sender@example.test",
        "fromName": "Formalys"
    })
}

async fn put_settings(app: &axum::Router, cookie: &str, body: Value) -> Reply {
    send(
        app,
        "PUT",
        "/api/system/integrations/smtp",
        Some(body),
        Some(cookie),
        None,
    )
    .await
}

async fn test_send(app: &axum::Router, cookie: &str, to: &str) -> Reply {
    send(
        app,
        "POST",
        "/api/system/integrations/smtp/test",
        Some(json!({"to": to})),
        Some(cookie),
        None,
    )
    .await
}

fn audit_rows(dir: &std::path::Path, operation: &str) -> Vec<String> {
    let db = rusqlite::Connection::open(dir.join("web.db")).unwrap();
    let mut stmt = db
        .prepare("SELECT outcome FROM FW_Audit WHERE operation = ?1 ORDER BY id")
        .unwrap();
    stmt.query_map([operation], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[tokio::test]
async fn every_smtp_route_refuses_a_signed_in_member_and_a_guest() {
    let (dir, app, owner) = owner_site("smtp-owner-only").await;
    let (_, member_cookie) = member(&app, &owner, "mail-member@example.test", &[], json!([])).await;
    for (method, path, body) in [
        ("GET", "/api/system/integrations/smtp", None),
        ("PUT", "/api/system/integrations/smtp", Some(settings(25))),
        ("POST", "/api/system/integrations/smtp/verify", None),
        (
            "POST",
            "/api/system/integrations/smtp/test",
            Some(json!({"to": "a@example.test"})),
        ),
    ] {
        let denied = send(&app, method, path, body.clone(), Some(&member_cookie), None).await;
        assert_eq!(denied.status, StatusCode::FORBIDDEN, "{method} {path}");
        let guest = send(&app, method, path, body, None, None).await;
        assert_eq!(guest.status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    assert!(
        audit_rows(dir.path(), "smtp.settings")
            .iter()
            .all(|outcome| outcome == "denied")
    );
}

#[tokio::test]
async fn the_password_is_stored_encrypted_and_never_returned() {
    let (dir, app, owner) = owner_site("smtp-password").await;
    let mut body = settings(2525);
    body["username"] = json!("mailer");
    body["password"] = json!(SMTP_PASSWORD);
    let saved = put_settings(&app, &owner, body).await;
    assert_eq!(
        saved.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&saved.body)
    );
    assert_eq!(saved.json()["passwordConfigured"], true);
    let read = send(
        &app,
        "GET",
        "/api/system/integrations/smtp",
        None,
        Some(&owner),
        None,
    )
    .await;
    assert!(!String::from_utf8_lossy(&read.body).contains(SMTP_PASSWORD));
    let db = rusqlite::Connection::open(dir.path().join("web.db")).unwrap();
    let stored: String = db
        .query_row(
            "SELECT value FROM FW_IntegrationSetting WHERE name = 'smtp'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!stored.contains(SMTP_PASSWORD), "password stored in clear");
}

#[tokio::test]
async fn changing_the_host_requires_the_password_again() {
    let (_dir, app, owner) = owner_site("smtp-host-change").await;
    let mut first = settings(2525);
    first["username"] = json!("mailer");
    first["password"] = json!(SMTP_PASSWORD);
    assert_eq!(
        put_settings(&app, &owner, first).await.status,
        StatusCode::OK
    );
    let mut moved = settings(2526);
    moved["username"] = json!("mailer");
    let refused = put_settings(&app, &owner, moved.clone()).await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        String::from_utf8_lossy(&refused.body)
    );
    moved["password"] = json!("another-secret");
    assert_eq!(
        put_settings(&app, &owner, moved).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn plain_text_is_refused_because_starttls_is_required() {
    let (dir, app, owner) = owner_site("smtp-starttls").await;
    let server = fake_smtp();
    assert_eq!(
        put_settings(&app, &owner, settings(server.port))
            .await
            .status,
        StatusCode::OK
    );
    let sent = test_send(&app, &owner, "recipient@example.test").await;
    assert_eq!(
        sent.status,
        StatusCode::BAD_GATEWAY,
        "{}",
        String::from_utf8_lossy(&sent.body)
    );
    assert_eq!(sent.json()["code"], "smtp_failed");
    assert!(!server.sent_mail(), "a message was sent without TLS");
    assert_eq!(audit_rows(dir.path(), "smtp.send"), ["failed"]);
}

#[tokio::test]
async fn header_characters_in_the_subject_are_refused_before_sending() {
    let (_dir, app, owner) = owner_site("smtp-injection").await;
    let server = fake_smtp();
    assert_eq!(
        put_settings(&app, &owner, settings(server.port))
            .await
            .status,
        StatusCode::OK
    );
    let to = "recipient@example.test\r\nBcc: victim@example.test";
    let refused = test_send(&app, &owner, to).await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        String::from_utf8_lossy(&refused.body)
    );
    assert!(!server.sent_mail());
}

#[tokio::test]
async fn sends_are_limited_per_account_and_each_attempt_is_audited_without_content() {
    let (dir, app, owner) = owner_site("smtp-rate").await;
    let server = fake_smtp();
    assert_eq!(
        put_settings(&app, &owner, settings(server.port))
            .await
            .status,
        StatusCode::OK
    );
    for _ in 0..30 {
        let attempt = test_send(&app, &owner, "recipient@example.test").await;
        assert_eq!(
            attempt.status,
            StatusCode::BAD_GATEWAY,
            "{}",
            String::from_utf8_lossy(&attempt.body)
        );
    }
    let limited = test_send(&app, &owner, "recipient@example.test").await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.json()["code"], "smtp_rate_limit");
    let attempts = audit_rows(dir.path(), "smtp.send.attempt");
    assert_eq!(attempts.len(), 30);
    let db = rusqlite::Connection::open(dir.path().join("web.db")).unwrap();
    let text: String = db
        .query_row(
            "SELECT group_concat(operation || outcome) FROM FW_Audit",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        !text.contains("recipient@example.test") && !text.contains("SMTP test"),
        "{text}"
    );
}

/// An async function that tries one send and reports only whether it went through.
fn mail_function() -> Value {
    json!({"kind":"function","name":"SALES_Mail","app":"sales","model":"Base","layer":"DEV",
        "label":"Mail","executionMode":"async",
        "code":"const big = args.big === true; const message = big ? { to: 'recipient@example.test', subject: 'Notice', text: 'a'.repeat(1048577) } : { to: args.to, subject: 'Notice', text: 'Hello' }; try { await services.email.send(message); return { sent: true }; } catch (e) { return { sent: false }; }"})
}

#[tokio::test]
async fn a_script_send_over_fifty_recipients_or_one_mebibyte_is_refused_before_connecting() {
    let server = fake_smtp();
    let (_dir, app, owner) = owner_site("smtp-script-limits").await;
    assert_eq!(
        put_settings(&app, &owner, settings(server.port))
            .await
            .status,
        StatusCode::OK
    );
    publish(&app, &owner, mail_function()).await;
    let many: Vec<String> = (0..51)
        .map(|index| format!("person{index}@example.test"))
        .collect();
    let crowded = call(&app, &owner, "SALES_Mail", json!({"to": many})).await;
    assert_eq!(
        crowded.json()["sent"],
        false,
        "{}",
        String::from_utf8_lossy(&crowded.body)
    );
    // The request body is capped at 32 KiB, so the script builds the large text itself.
    let large = call(&app, &owner, "SALES_Mail", json!({"big": true})).await;
    assert_eq!(
        large.json()["sent"],
        false,
        "{}",
        String::from_utf8_lossy(&large.body)
    );
    assert!(!server.sent_mail(), "a refused message reached the server");
}

#[tokio::test]
async fn a_script_send_without_settings_reports_failure_and_leaks_nothing() {
    let (_dir, app, owner) = owner_site("smtp-unconfigured").await;
    publish(&app, &owner, mail_function()).await;
    let reply = call(
        &app,
        &owner,
        "SALES_Mail",
        json!({"to": "recipient@example.test"}),
    )
    .await;
    assert_eq!(
        reply.json()["sent"],
        false,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    assert!(!String::from_utf8_lossy(&reply.body).contains("smtp"));
}
