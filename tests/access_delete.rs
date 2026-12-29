//! Deleting, disabling and resetting an account leaves nothing pending behind.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::{Caller, crypto, store::SessionVia};
use formalys::http::{app, state::*};
use formalys::schema;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";

struct Harness {
    dir: std::path::PathBuf,
    app: axum::Router,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Harness {
    fn db(&self) -> Connection {
        Connection::open(self.dir.join("web.db")).unwrap()
    }

    fn count(&self, sql: &str) -> i64 {
        self.db().query_row(sql, [], |row| row.get(0)).unwrap()
    }

    async fn owner(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "forms.example.test")
            .header("origin", ORIGIN)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        request.extensions_mut().insert(Caller {
            account_id: 1,
            email: "owner@example.test".into(),
            is_owner: true,
            signed_in_at: crypto::now(),
        });
        request.extensions_mut().insert(SessionVia::Password);
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

/// Owner 1 and person 2.
fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-delete-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let instance = schema::Instance {
        name: "test",
        environment: "DEV",
        origin: ORIGIN,
    };
    let db = schema::initialize(&dir.join("web.db"), instance, |tx| {
        tx.execute_batch(
            "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner');
             INSERT INTO FW_Account(id, email, display_name) VALUES(2,'two@example.test','Two');
             INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);
             INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');",
        )
    })
    .unwrap();
    let info = InstanceInfo {
        name: "test".into(),
        environment: Environment::Dev,
        origin: ORIGIN.into(),
        state_dir: dir.clone(),
    };
    Harness {
        app: app::build(AppState::new(info, db)),
        dir,
    }
}

/// Every `(table, column)` of the schema that refers to `FW_Account`.
fn referring(db: &Connection) -> BTreeSet<(String, String)> {
    let mut statement = db
        .prepare(
            "SELECT t.name, f.\"from\" FROM sqlite_schema t, pragma_foreign_key_list(t.name) f
             WHERE t.type='table' AND f.\"table\"='FW_Account'",
        )
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// One row for account 2 in every referring table. A new referring table has no
/// entry here and fails the test until deletion is known to handle it.
const ROWS: &[(&str, &str, &str)] = &[
    (
        "FW_AiConnection",
        "account_id",
        "INSERT INTO FW_AiConnection(id, account_id, provider, name, model, enabled, created_at, updated_at) VALUES(1,2,'anthropic','mine','m',0,1,1)",
    ),
    (
        "FW_AiConnection",
        "warning_ack_by",
        "INSERT INTO FW_AiConnection(id, account_id, provider, name, model, enabled, warning_ack_by, created_at, updated_at) VALUES(2,NULL,'openai','org','m',0,2,1,1)",
    ),
    (
        "FW_AiConsent",
        "account_id",
        "INSERT INTO FW_AiConsent(account_id, connection_id, accepted_at) VALUES(2,1,1)",
    ),
    (
        "FW_AiConversation",
        "account_id",
        "INSERT INTO FW_AiConversation(id, account_id, app, connection_id, title, created_at, updated_at) VALUES(1,2,'sales',1,'t',1,1)",
    ),
    (
        "FW_AiRun",
        "account_id",
        "INSERT INTO FW_AiRun(id, conversation_id, account_id, connection_id, status, started_at) VALUES(1,1,2,1,'done',1)",
    ),
    (
        "FW_AiAssistantConversation",
        "account_id",
        "INSERT INTO FW_AiAssistantConversation(id, account_id, app, connection_id, title, created_at, updated_at) VALUES(1099511627777,2,'sales',1,'t',1,1)",
    ),
    (
        "FW_AiAssistantRun",
        "account_id",
        "INSERT INTO FW_AiAssistantRun(id, conversation_id, account_id, connection_id, status, started_at) VALUES(1099511627777,1099511627777,2,1,'done',1)",
    ),
    (
        "FW_AiUsageDay",
        "account_id",
        "INSERT INTO FW_AiUsageDay(day, account_id, connection_id, runs, input_tokens, output_tokens, seconds) VALUES('2026-12-24',2,1,1,1,1,1)",
    ),
    (
        "FW_AiDataApp",
        "updated_by",
        "INSERT INTO FW_AiDataApp(app, enabled, updated_by, updated_at) VALUES('sales',1,2,1)",
    ),
    (
        "FW_AiDataConsent",
        "account_id",
        "INSERT INTO FW_AiDataConsent(account_id, connection_id, accepted_at) VALUES(2,1,1)",
    ),
    (
        "FW_AiRecordProposal",
        "account_id",
        "INSERT INTO FW_AiRecordProposal(account_id, app, table_name, op, body_json, before_json, status, created_at, expires_at) VALUES(2,'sales','t','create','{}','{}','pending',1,2)",
    ),
    (
        "FW_AiToken",
        "account_id",
        "INSERT INTO FW_AiToken(id, account_id, name, token_hash, apps_json, scopes_json, expires_at, created_at) VALUES(2,2,'t',randomblob(32),'[]','[]',9999999999,1)",
    ),
    (
        "FW_AiProposal",
        "account_id",
        "INSERT INTO FW_AiProposal(token_id, account_id, change_set_json, preview_json, status, created_at) VALUES(2,2,'{}','{}','pending',1)",
    ),
    // Somebody else's proposal, reviewed by account 2: it stays without the name.
    (
        "FW_AiProposal",
        "reviewed_by",
        "INSERT INTO FW_AiToken(id, account_id, name, token_hash, apps_json, scopes_json, expires_at, created_at) VALUES(1,1,'t',randomblob(32),'[]','[]',9999999999,1);
         INSERT INTO FW_AiProposal(token_id, account_id, change_set_json, preview_json, status, created_at, reviewed_by) VALUES(1,1,'{}','{}','approved',1,2)",
    ),
    (
        "FW_AppAccess",
        "account_id",
        "INSERT INTO FW_AppAccess(account_id, app, can_open, can_customize) VALUES(2,'a',1,0)",
    ),
    (
        "FW_ConfirmLock",
        "account_id",
        "INSERT INTO FW_ConfirmLock VALUES(2,'k',1,1,NULL)",
    ),
    (
        "FW_Credential",
        "account_id",
        "INSERT INTO FW_Credential VALUES(2,'h')",
    ),
    (
        "FW_FunctionSecretField",
        "granted_by",
        "INSERT INTO FW_FunctionSecretField(function_name, table_name, field_name, granted_by) VALUES('f','t','s',2)",
    ),
    (
        "FW_FunctionToken",
        "account_id",
        "INSERT INTO FW_FunctionToken(id, name, tokenHash, account_id, run_as, createdBy) VALUES(1,'made',randomblob(32),2,1,'two@example.test');
         INSERT INTO FW_FunctionTokenScope(tokenId, functionName) VALUES(1,'f')",
    ),
    (
        "FW_FunctionToken",
        "run_as",
        "INSERT INTO FW_FunctionToken(id, name, tokenHash, account_id, run_as, createdBy) VALUES(2,'runs',randomblob(32),1,2,'one@example.test');
         INSERT INTO FW_FunctionTokenScope(tokenId, functionName) VALUES(2,'f')",
    ),
    (
        "FW_NavigationItem",
        "account_id",
        "INSERT INTO FW_NavigationItem(account_id, menu_name, item_id) VALUES(2,'m','i')",
    ),
    (
        "FW_Identity",
        "account_id",
        "INSERT INTO FW_Identity VALUES(1,2,'i','s','two@example.test','oidc')",
    ),
    (
        "FW_Invite",
        "accepted_account_id",
        "INSERT INTO FW_Invite(email, token_hash, created_by, expires_at, accepted_at, accepted_account_id) VALUES('two@example.test',x'01',1,1,1,2)",
    ),
    (
        "FW_Invite",
        "created_by",
        "INSERT INTO FW_Invite(email, token_hash, created_by, expires_at) VALUES('later@example.test',x'02',2,9999999999)",
    ),
    (
        "FW_LinkIntent",
        "account_id",
        "INSERT INTO FW_LinkIntent VALUES(2,'oidc',9999999999)",
    ),
    (
        "FW_OidcLogin",
        "account_id",
        "INSERT INTO FW_OidcLogin VALUES('st','n','v',9999999999,'link',2)",
    ),
    (
        "FW_Session",
        "account_id",
        "INSERT INTO FW_Session(token_hash, account_id, signed_in_at, expires_at, via) VALUES(x'03',2,1,9999999999,'password')",
    ),
    (
        "FW_SsoLinkAllow",
        "account_id",
        "INSERT INTO FW_SsoLinkAllow VALUES(2,'two@example.test',9999999999,NULL)",
    ),
    (
        "FW_UserRole",
        "account_id",
        "INSERT INTO FW_UserRole VALUES(2,'r')",
    ),
    (
        "FW_ViewToken",
        "account_id",
        "INSERT INTO FW_ViewToken(name, tokenHash, account_id, createdBy) VALUES('t',zeroblob(32),2,'two@example.test')",
    ),
];

/// Master Admins' own rows: such an account cannot be deleted.
const KEPT: [&str; 2] = ["FW_InstanceOwner", "FW_InstanceAdmin"];

fn seed_all(db: &Connection) {
    for (_, _, sql) in ROWS {
        db.execute_batch(sql).unwrap();
    }
}

#[tokio::test]
async fn deleting_an_account_clears_every_table_that_refers_to_it() {
    let h = harness();
    let db = h.db();
    let found = referring(&db);
    let seeded: BTreeSet<(String, String)> = ROWS
        .iter()
        .map(|(table, column, _)| (table.to_string(), column.to_string()))
        .collect();
    let expected: BTreeSet<(String, String)> = found
        .iter()
        .filter(|(table, _)| !KEPT.contains(&table.as_str()))
        .cloned()
        .collect();
    assert_eq!(
        seeded, expected,
        "seed every table that refers to FW_Account"
    );
    seed_all(&db);
    db.execute(
        "INSERT INTO FW_AuthAudit(account_id, operation, outcome) VALUES(2,'login','success')",
        [],
    )
    .unwrap();
    let (status, body) = h
        .owner("DELETE", "/api/system/security/users/2", json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for (table, column) in &found {
        let sql = format!("SELECT count(*) FROM {table} WHERE {column}=2");
        assert_eq!(h.count(&sql), 0, "{table}.{column}");
    }
    assert_eq!(h.count("SELECT count(*) FROM FW_FunctionTokenScope"), 0);
    assert_eq!(h.count("SELECT count(*) FROM FW_AiProposal"), 1);
    assert_eq!(
        h.count("SELECT count(*) FROM FW_AuthAudit WHERE account_id=2"),
        1
    );
}

#[tokio::test]
async fn disable_and_password_reset_clear_pending_sign_ins() {
    for (method, path, body) in [
        (
            "PATCH",
            "/api/system/security/users/2",
            json!({"enabled":false}),
        ),
        (
            "POST",
            "/api/system/security/users/2/reset-password",
            json!({"newPassword":"a-new-long-password"}),
        ),
    ] {
        let h = harness();
        seed_all(&h.db());
        let (status, reply) = h.owner(method, path, body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {reply}");
        for table in ["FW_LinkIntent", "FW_OidcLogin", "FW_Session"] {
            let sql = format!("SELECT count(*) FROM {table} WHERE account_id=2");
            assert_eq!(h.count(&sql), 0, "{path} {table}");
        }
        let allows = h.count("SELECT count(*) FROM FW_SsoLinkAllow WHERE account_id=2");
        assert_eq!(allows, i64::from(method == "POST"), "{path}");
    }
}
