use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use formalys::{
    access::Environment,
    auth::{
        cookie::SESSION_COOKIE,
        crypto,
        store::{self, SessionVia},
    },
    http::{
        app,
        state::{AppState, InstanceInfo},
    },
    schema,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::PathBuf;
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";
const TOKENS: &str = "/api/system/ai-tokens";
const CAPABILITIES: &str = "/api/v1/ai/capabilities";
const WORKSPACE: &str = "/api/v1/ai/workspace";
const VALIDATE: &str = "/api/v1/ai/change-sets/validate";
const PROPOSE: &str = "/api/v1/ai/proposals";
const INBOX: &str = "/api/designer/ai-proposals";

struct Harness {
    app: Router,
    dir: PathBuf,
    sessions: Vec<String>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Harness {
    fn new(env: Environment) -> Self {
        let dir =
            std::env::temp_dir().join(format!("formalys-ai-routes-{}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = schema::initialize(
            &dir.join("web.db"),
            schema::Instance {name:"test", environment:env.as_str(), origin:ORIGIN},
            |tx| {
                tx.execute_batch(
                    "INSERT INTO FW_Account(id,email,display_name) VALUES
                        (1,'owner@example.test','Owner'),(2,'author@example.test','Author'),
                        (3,'reviewer@example.test','Reviewer');
                     INSERT INTO FW_InstanceOwner VALUES(1,1);
                     INSERT INTO FW_AuthConfig(id,owner_email) VALUES(1,'owner@example.test');
                     INSERT INTO FW_AppAccess(account_id,app,can_open,can_customize) VALUES
                        (2,'sales',0,1),(2,'stock',0,1),(3,'sales',0,1);",
                )?;
                for app in ["sales", "stock", "hidden"] {
                    let manifest = json!({"kind":"app","name":app,"models":[{"name":"Base","layer":"DEV"}]});
                    tx.execute(
                        "INSERT INTO FW_Artifact(kind,name,app,model,json) VALUES('app',?1,'','',?2)",
                        params![app, manifest.to_string()],
                    )?;
                }
                Ok(())
            },
        ).unwrap();
        let sessions = (1..=3)
            .map(|id| {
                store::create_session(&db, id, SessionVia::Password, None, None, None).unwrap()
            })
            .collect();
        let state = AppState::new(
            InstanceInfo {
                name: "test".into(),
                environment: env,
                origin: ORIGIN.into(),
                state_dir: dir.clone(),
            },
            db,
        );
        Self {
            app: app::build(state),
            dir,
            sessions,
        }
    }

    fn db(&self) -> Connection {
        Connection::open(self.dir.join("web.db")).unwrap()
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        browser: Option<usize>,
        token: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "forms.example.test")
            .header("content-type", "application/json");
        if let Some(user) = browser {
            request = request.header("origin", ORIGIN).header(
                "cookie",
                format!("{SESSION_COOKIE}={}", self.sessions[user - 1]),
            );
        }
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 2_000_000).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes))),
        )
    }

    async fn mint(&self, user: usize, apps: &[&str], scopes: &[&str]) -> (i64, String) {
        let (status, body) = self
            .call(
                "POST",
                TOKENS,
                Some(user),
                None,
                json!({"name":"test token","apps":apps,"scopes":scopes}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        (
            body["id"].as_i64().unwrap(),
            body["token"].as_str().unwrap().into(),
        )
    }

    async fn change_set(&self, token: &str, artifacts: Vec<Value>) -> Value {
        let (status, workspace) = self
            .call("GET", WORKSPACE, None, Some(token), Value::Null)
            .await;
        assert_eq!(status, StatusCode::OK, "{workspace}");
        let ops: Vec<_> = artifacts.into_iter().map(|artifact|
            json!({"op":"upsert","kind":artifact["kind"],"name":artifact["name"],"artifact":artifact})
        ).collect();
        json!({"version":1,"baseRevision":workspace["revision"],"operations":ops})
    }

    async fn submit(&self, token: &str, artifacts: Vec<Value>) -> i64 {
        let set = self.change_set(token, artifacts).await;
        let (status, response) = self.call("POST", PROPOSE, None, Some(token), set).await;
        assert_eq!(status, StatusCode::CREATED, "{response}");
        assert_eq!(response["status"], "pending");
        response["id"].as_i64().unwrap()
    }

    async fn approve(&self, user: usize, id: i64) -> (StatusCode, Value) {
        self.call(
            "POST",
            &format!("{INBOX}/{id}/approve"),
            Some(user),
            None,
            json!({"confirmation":true,"confirmHighRisk":true}),
        )
        .await
    }

    async fn rpc(&self, token: &str, id: u32, method: &str, input: Value) -> (StatusCode, Value) {
        self.call(
            "POST",
            "/mcp",
            None,
            Some(token),
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":input}),
        )
        .await
    }
}

fn enumeration(app: &str, name: &str) -> Value {
    json!({"kind":"enum","name":name,"app":app,"model":"Base","layer":"DEV",
        "values":[{"name":"First","value":1}]})
}

fn code() -> Value {
    json!({"kind":"function","name":"SALES_Fn","app":"sales","model":"Base","layer":"DEV","code":"return 1;"})
}

#[tokio::test]
async fn credentials_are_separated_and_each_bearer_route_denies_a_session() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h
        .mint(1, &["sales"], &["inspect", "validate", "propose"])
        .await;
    for (method, path) in [
        ("GET", CAPABILITIES),
        ("GET", WORKSPACE),
        ("GET", "/api/v1/ai/schemas/artifact"),
        ("GET", "/api/v1/ai/schemas/change-set"),
        ("POST", VALIDATE),
        ("POST", PROPOSE),
        ("POST", "/mcp"),
    ] {
        assert_eq!(
            h.call(method, path, Some(1), None, json!({})).await.0,
            StatusCode::UNAUTHORIZED,
            "{method} {path}",
        );
    }
    assert_eq!(
        h.call("GET", "/api/me", None, Some(&token), Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        h.call("GET", CAPABILITIES, None, Some(&token), Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    for (host, origin, expected) in [
        ("bad.example.test", ORIGIN, 403),
        ("forms.example.test", "https://bad.example.test", 403),
        ("forms.example.test", ORIGIN, 200),
    ] {
        let request = Request::post("/mcp")
            .header("host", host)
            .header("origin", origin)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(r#"{"jsonrpc":"2.0","method":"ping","id":1}"#))
            .unwrap();
        let response = h.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status().as_u16(), expected);
        assert!(
            !response
                .headers()
                .contains_key("access-control-allow-origin")
        );
    }
}

#[tokio::test]
async fn live_token_limits_grants_expiration_revocation_and_scope() {
    let h = Harness::new(Environment::Dev);
    let (id, token) = h.mint(2, &["sales"], &["inspect"]).await;
    let (_, list) = h.call("GET", TOKENS, Some(2), None, Value::Null).await;
    let item = &list["data"][0];
    assert_eq!(item["owner"], json!({"id":2,"displayName":"Author"}));
    assert_eq!(item["mine"], true);
    assert_eq!(
        item["expiresAt"].as_i64().unwrap() - item["createdAt"].as_i64().unwrap(),
        30 * 86400
    );
    assert!(item.get("token").is_none());
    let digest: Vec<u8> = h
        .db()
        .query_row(
            "SELECT token_hash FROM FW_AiToken WHERE id=?",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(digest, crypto::digest_token(&token));
    assert_eq!(
        h.call(
            "GET",
            &format!("{WORKSPACE}?app=stock"),
            None,
            Some(&token),
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        h.call("POST", VALIDATE, None, Some(&token), json!({}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    h.db()
        .execute("UPDATE FW_Account SET enabled=0 WHERE id=2", [])
        .unwrap();
    assert_eq!(
        h.call("GET", CAPABILITIES, None, Some(&token), Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    h.db()
        .execute_batch(
            "UPDATE FW_Account SET enabled=1 WHERE id=2;
        DELETE FROM FW_AppAccess WHERE account_id=2 AND app='sales';",
        )
        .unwrap();
    assert_eq!(
        h.call("GET", CAPABILITIES, None, Some(&token), Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    h.db()
        .execute_batch(
            "INSERT INTO FW_AppAccess(account_id,app,can_open,can_customize) VALUES(2,'sales',0,1);
        UPDATE FW_AiToken SET expires_at=unixepoch()-1;",
        )
        .unwrap();
    assert_eq!(
        h.call("GET", CAPABILITIES, None, Some(&token), Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let (id, active) = h.mint(2, &["sales"], &["inspect"]).await;
    let path = format!("{TOKENS}/{id}/revoke");
    assert_eq!(
        h.call("POST", &path, Some(3), None, json!({})).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.call("POST", &path, Some(1), None, json!({})).await.0,
        StatusCode::OK
    );
    assert_eq!(
        h.call("GET", CAPABILITIES, None, Some(&active), Value::Null)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    h.db()
        .execute(
            "UPDATE FW_Session SET signed_in_at=0 WHERE account_id=2",
            [],
        )
        .unwrap();
    assert_eq!(
        h.call(
            "POST",
            TOKENS,
            Some(2),
            None,
            json!({"name":"old session","apps":["sales"],"scopes":["inspect"]})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn proposal_requires_every_affected_app_and_cannot_apply_twice() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h
        .mint(2, &["sales", "stock"], &["inspect", "propose"])
        .await;
    let id = h
        .submit(
            &token,
            vec![
                enumeration("sales", "SALES_One"),
                enumeration("stock", "STOCK_One"),
            ],
        )
        .await;
    let (status, rows) = h.call("GET", INBOX, Some(3), None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rows["data"], json!([]));
    assert_eq!(h.approve(3, id).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        h.call(
            "POST",
            &format!("{INBOX}/{id}/reject"),
            Some(3),
            None,
            json!({})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.call(
            "DELETE",
            &format!("{INBOX}/{id}"),
            Some(2),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (a, b) = tokio::join!(h.approve(2, id), h.approve(2, id));
    let mut statuses = [a.0, b.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::CONFLICT],
        "{a:?} {b:?}"
    );
    let db = h.db();
    let (account, via, count): (i64, String, i64) = db.query_row(
        "SELECT account_id,via,count(*) FROM FW_Audit WHERE operation='ai.proposal.approve' AND outcome='success'",
        [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!((account, via.as_str(), count), (2, "ai", 1));
    assert_eq!(
        h.call(
            "DELETE",
            &format!("{INBOX}/{id}"),
            Some(2),
            None,
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn executable_proposal_requires_owner_and_stale_proposals_cannot_apply() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h
        .mint(2, &["sales"], &["inspect", "validate", "propose"])
        .await;
    let code_id = h.submit(&token, vec![code()]).await;
    let (_, rows) = h.call("GET", INBOX, Some(2), None, Value::Null).await;
    assert_eq!(rows["data"][0]["canApprove"], false);
    assert_eq!(
        rows["data"][0]["executableChanges"][0]["after"],
        "return 1;"
    );
    assert_eq!(h.approve(2, code_id).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        h.call(
            "POST",
            &format!("{INBOX}/{code_id}/approve"),
            Some(1),
            None,
            json!({"confirmation":true})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    let stale_id = h
        .submit(&token, vec![enumeration("sales", "SALES_Stale")])
        .await;
    let (status, result) = h.approve(1, code_id).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let (_, rows) = h.call("GET", INBOX, Some(1), None, Value::Null).await;
    assert_eq!(rows["data"][0]["stale"], true);
    let (status, error) = h.approve(1, stale_id).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error["code"], "stale_revision");
    assert_eq!(
        h.call(
            "POST",
            &format!("{INBOX}/{stale_id}/reject"),
            Some(1),
            None,
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn approval_reads_rights_inside_the_metadata_write() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h.mint(2, &["sales"], &["inspect", "propose"]).await;
    let id = h
        .submit(&token, vec![enumeration("sales", "SALES_One")])
        .await;
    formalys::auth::recheck::seam::set(&h.dir, |point, db| {
        if point == "ai_proposal" {
            db.execute(
                "DELETE FROM FW_AppAccess WHERE account_id=2 AND app='sales'",
                [],
            )
            .unwrap();
        }
    });
    assert_eq!(h.approve(2, id).await.0, StatusCode::CONFLICT);
    let status: String = h
        .db()
        .query_row("SELECT status FROM FW_AiProposal WHERE id=?", [id], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(status, "pending");
}

#[tokio::test]
async fn mcp_protocol_tools_and_foreign_proposal_ids() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h
        .mint(2, &["sales"], &["inspect", "validate", "propose"])
        .await;
    let (_, foreign) = h.mint(2, &["sales"], &["inspect", "propose"]).await;
    assert_eq!(
        h.call("GET", "/mcp", None, None, Value::Null).await.0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    let (status, init) = h.rpc(&token, 1, "initialize",
        json!({"protocolVersion":"2025-11-25","clientInfo":{"name":"test","version":"0"},"capabilities":{}})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(
        h.call(
            "POST",
            "/mcp",
            None,
            Some(&token),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let (_, tools) = h.rpc(&token, 2, "tools/list", json!({})).await;
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 7);
    let (_, bad) = h.rpc(&token, 3, "unknown", json!({})).await;
    assert_eq!(bad["error"]["code"], -32601);

    let set = h
        .change_set(&token, vec![enumeration("sales", "SALES_One")])
        .await;
    let (_, validated) = h
        .rpc(
            &token,
            4,
            "tools/call",
            json!({"name":"validate_change_set","arguments":{"changeSet":set}}),
        )
        .await;
    assert_eq!(validated["result"]["isError"], false, "{validated}");
    let (_, proposed) = h
        .rpc(
            &token,
            5,
            "tools/call",
            json!({"name":"propose_change_set","arguments":{"changeSet":set}}),
        )
        .await;
    let id = proposed["result"]["structuredContent"]["id"]
        .as_i64()
        .unwrap();
    let args = json!({"name":"get_proposal_status","arguments":{"id":id}});
    let (_, own) = h.rpc(&token, 6, "tools/call", args.clone()).await;
    assert_eq!(own["result"]["structuredContent"]["status"], "pending");
    let (_, unknown) = h.rpc(&foreign, 7, "tools/call", args).await;
    assert_eq!(unknown["result"]["isError"], true);
    assert_eq!(unknown["result"]["structuredContent"]["code"], "not_found");
}

/// The text of one tool result, and the value in it.
async fn tool(h: &Harness, token: &str, name: &str, arguments: Value) -> (usize, Value) {
    let (status, reply) = h
        .rpc(
            token,
            1,
            "tools/call",
            json!({"name":name,"arguments":arguments}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{name}: {reply}");
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    (text.len(), reply["result"]["structuredContent"].clone())
}

#[tokio::test]
async fn the_example_change_set_of_the_schema_tool_applies_to_an_empty_app() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h
        .mint(2, &["sales"], &["inspect", "validate", "propose"])
        .await;
    let (_, schema) = tool(&h, &token, "get_change_set_schema", json!({})).await;
    let (_, listed) = tool(&h, &token, "list_artifacts", json!({})).await;
    let mut set = schema["example"]["changeSet"].clone();
    set["baseRevision"] = listed["revision"].clone();
    let (_, proposed) = tool(
        &h,
        &token,
        "propose_change_set",
        json!({"changeSet":set.clone()}),
    )
    .await;
    assert_eq!(proposed["status"], "pending", "{proposed}");
    let id = proposed["id"].as_i64().unwrap();
    let (status, applied) = h.approve(2, id).await;
    assert_eq!(status, StatusCode::OK, "{applied}");
}

#[tokio::test]
async fn a_refused_change_set_names_the_wrong_value_by_path() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h.mint(2, &["sales"], &["inspect", "validate"]).await;
    let table = json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Base","layer":"DEV",
        "fields":[{"name":"code","type":"text"},{"name":"note","type":"string","size":3}]});
    let set = h.change_set(&token, vec![table]).await;
    let (_, refused) = tool(&h, &token, "validate_change_set", json!({"changeSet":set})).await;
    assert_eq!(refused["code"], "invalid_change_set", "{refused}");
    let errors = refused["errors"].as_array().unwrap();
    assert!(errors.len() <= 10);
    let at = |path: &str| {
        errors
            .iter()
            .find(|item| item["path"] == path)
            .unwrap_or_else(|| panic!("{path}: {refused}"))["message"]
            .as_str()
            .unwrap()
    };
    assert!(at("/operations/0/artifact/fields/0/type").contains("\"string\""));
    assert!(at("/operations/0/artifact/fields/1").contains("size"));
    assert!(!refused.to_string().contains("anyOf"), "{refused}");
    let (_, unknown) = tool(
        &h,
        &token,
        "validate_change_set",
        json!({"changeSet":{"version":1,"baseRevision":"x","operations":[
            {"op":"upsert","kind":"sheet","name":"SALES_X","artifact":{"kind":"sheet","name":"SALES_X"}}]}}),
    )
    .await;
    assert_eq!(
        unknown["errors"][0]["path"], "/operations/0/artifact/kind",
        "{unknown}"
    );
}

#[tokio::test]
async fn no_design_tool_result_on_a_large_app_exceeds_40_kb() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h
        .mint(2, &["sales"], &["inspect", "validate", "propose"])
        .await;
    let fields: Vec<Value> = (0..40)
        .map(|index| json!({"name":format!("field{index}"),"type":"string","label":"A long label for this field"}))
        .collect();
    let tables: Vec<Value> = (0..60)
        .map(|index| {
            json!({"kind":"table","name":format!("SALES_T{index}"),"app":"sales",
                "model":"Base","layer":"DEV","fields":fields})
        })
        .collect();
    let set = h.change_set(&token, tables.clone()).await;
    let mut results = Vec::new();
    for name in ["validate_change_set", "propose_change_set"] {
        results.push((name, tool(&h, &token, name, json!({"changeSet":set})).await));
    }
    let id = results[1].1.1["id"].as_i64().expect("a proposal id");
    assert_eq!(h.approve(2, id).await.0, StatusCode::OK);
    for name in [
        "get_capabilities",
        "list_artifacts",
        "get_change_set_schema",
        "get_artifact_schema",
    ] {
        results.push((name, tool(&h, &token, name, json!({})).await));
    }
    let (_, tools) = h.rpc(&token, 2, "tools/list", json!({})).await;
    let definitions = tools["result"]["tools"].as_array().unwrap();
    let kinds = definitions
        .iter()
        .find(|item| item["name"] == "get_artifact_schema")
        .unwrap()["inputSchema"]["properties"]["kind"]["enum"]
        .as_array()
        .unwrap()
        .clone();
    for kind in kinds {
        let got = tool(&h, &token, "get_artifact_schema", json!({"kind":kind})).await;
        assert!(got.1.get("example").is_some(), "{}", got.1);
        results.push(("get_artifact_schema", got));
    }
    results.push((
        "get_proposal_status",
        tool(&h, &token, "get_proposal_status", json!({"id":id})).await,
    ));
    for (name, (bytes, value)) in &results {
        assert!(*bytes <= 40_000, "{name}: {bytes} bytes: {value}");
    }
    // A shortened list is paged, not lost.
    let mut seen = 0;
    let mut cursor = Value::Null;
    loop {
        let args = if cursor.is_null() {
            json!({})
        } else {
            json!({"cursor":cursor})
        };
        let (bytes, page) = tool(&h, &token, "list_artifacts", args).await;
        assert!(bytes <= 40_000);
        seen += page["artifacts"].as_array().unwrap().len();
        cursor = page["nextCursor"].clone();
        if cursor.is_null() {
            assert_eq!(seen as u64, page["total"].as_u64().unwrap());
            break;
        }
    }
}

#[tokio::test]
async fn uat_and_prod_deny_proposal_routes() {
    for env in [Environment::Uat, Environment::Prod] {
        let h = Harness::new(env);
        let (_, token) = h
            .mint(1, &["sales"], &["inspect", "validate", "propose"])
            .await;
        for path in [VALIDATE, PROPOSE] {
            assert_eq!(
                h.call("POST", path, None, Some(&token), json!({})).await.0,
                StatusCode::FORBIDDEN
            );
        }
        assert_eq!(
            h.call("GET", INBOX, Some(1), None, Value::Null).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(h.approve(1, 1).await.0, StatusCode::FORBIDDEN);
        assert_eq!(
            h.call(
                "POST",
                &format!("{INBOX}/1/reject"),
                Some(1),
                None,
                json!({})
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            h.call("DELETE", &format!("{INBOX}/1"), Some(1), None, Value::Null)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
}

#[tokio::test]
async fn bearer_management_and_proposal_limits_are_enforced() {
    let h = Harness::new(Environment::Dev);
    let (id, token) = h
        .mint(1, &["sales"], &["inspect", "validate", "propose"])
        .await;
    assert_eq!(
        h.call(
            "GET",
            &format!("{WORKSPACE}?app=stock"),
            None,
            Some(&token),
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let set = h
        .change_set(&token, vec![enumeration("sales", "SALES_One")])
        .await;
    for _ in 0..28 {
        assert_eq!(
            h.call("POST", VALIDATE, None, Some(&token), set.clone())
                .await
                .0,
            StatusCode::OK
        );
    }
    let proposal_id = h
        .submit(&token, vec![enumeration("sales", "SALES_One")])
        .await;
    // The first pause is one second, so a slow machine can miss it once.
    let mut limited = false;
    for _ in 0..5 {
        limited |= h
            .call("POST", VALIDATE, None, Some(&token), set.clone())
            .await
            .0
            == StatusCode::TOO_MANY_REQUESTS;
    }
    assert!(limited);
    let db = h.db();
    db.execute(
        "DELETE FROM FW_SourceBackoff WHERE source=?",
        [format!("ai:token:{id}")],
    )
    .unwrap();
    for _ in 1..50 {
        db.execute(
            "INSERT INTO FW_AiProposal(token_id,account_id,change_set_json,preview_json,status,created_at)
             SELECT token_id,account_id,change_set_json,preview_json,status,created_at
             FROM FW_AiProposal WHERE id=?",
            [proposal_id],
        ).unwrap();
    }
    assert_eq!(
        h.call("POST", PROPOSE, None, Some(&token), set).await.0,
        StatusCode::CONFLICT
    );
    for _ in 1..20 {
        h.mint(1, &["sales"], &["inspect"]).await;
    }
    let request = json!({"name":"one too many","apps":["sales"],"scopes":["inspect"]});
    assert_eq!(
        h.call("POST", TOKENS, Some(1), None, request.clone())
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        h.call(
            "POST",
            &format!("{TOKENS}/{id}/revoke"),
            Some(1),
            None,
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        h.call("POST", TOKENS, Some(1), None, request).await.0,
        StatusCode::CREATED
    );
}

#[tokio::test]
async fn deleting_and_recreating_an_app_retires_previous_ai_access() {
    let h = Harness::new(Environment::Dev);
    let (owner_id, owner) = h.mint(1, &["sales"], &["inspect", "propose"]).await;
    let (designer_id, designer) = h
        .mint(2, &["sales", "stock"], &["inspect", "propose"])
        .await;
    let pending = h
        .submit(&designer, vec![enumeration("sales", "SALES_Pending")])
        .await;
    let mut set = h.change_set(&owner, vec![]).await;
    set["operations"] = json!([{"op":"delete","kind":"app","name":"sales"}]);
    let (status, proposed) = h.call("POST", PROPOSE, None, Some(&owner), set).await;
    assert_eq!(status, StatusCode::CREATED, "{proposed}");
    let deletion = proposed["id"].as_i64().unwrap();
    let (status, response) = h.approve(1, deletion).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let db = h.db();
    let proposal_status = |id: i64| {
        db.query_row("SELECT status FROM FW_AiProposal WHERE id=?", [id], |row| {
            row.get::<_, String>(0)
        })
        .unwrap()
    };
    assert_eq!(proposal_status(deletion), "approved");
    assert_eq!(proposal_status(pending), "rejected");
    let token_state = |id: i64| {
        db.query_row(
            "SELECT apps_json, revoked_at IS NOT NULL FROM FW_AiToken WHERE id=?",
            [id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        )
        .unwrap()
    };
    assert_eq!(token_state(owner_id), ("[]".into(), true));
    assert_eq!(token_state(designer_id), (r#"["stock"]"#.into(), false));

    let (status, response) = h
        .call(
            "POST",
            "/api/designer/artifacts",
            Some(1),
            None,
            json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"DEV"}]}),
        )
        .await;
    assert!(status.is_success(), "{status} {response}");
    db.execute(
        "INSERT INTO FW_AppAccess(account_id,app,can_open,can_customize) VALUES(2,'sales',0,1)",
        [],
    )
    .unwrap();
    assert!(
        !h.call("GET", WORKSPACE, None, Some(&owner), Value::Null)
            .await
            .0
            .is_success()
    );
    let (status, workspace) = h
        .call("GET", WORKSPACE, None, Some(&designer), Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK, "{workspace}");
    assert!(!workspace.to_string().contains("sales"), "{workspace}");
}

#[tokio::test]
async fn draft_validation_has_uniform_replies_for_unavailable_metadata() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h.mint(2, &["sales"], &["inspect", "validate"]).await;
    let base = h.change_set(&token, vec![]).await;
    let replies = |operations: Value| {
        let h = &h;
        let token = &token;
        let mut set = base.clone();
        set["operations"] = operations;
        async move {
            let rest = h
                .call("POST", VALIDATE, None, Some(token), set.clone())
                .await;
            let mcp = h
                .rpc(
                    token,
                    1,
                    "tools/call",
                    json!({"name":"validate_change_set","arguments":{"changeSet":set}}),
                )
                .await;
            (rest, mcp)
        }
    };
    let expected = replies(json!([{"op":"delete","kind":"app","name":"absent"}])).await;
    assert_eq!(expected.0.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(expected.0.1["code"], "metadata_conflict");
    for (kind, name) in [
        ("app", "hidden"),
        ("app", "system"),
        ("table", "FW_Account"),
    ] {
        assert_eq!(
            replies(json!([{"op":"delete","kind":kind,"name":name}])).await,
            expected
        );
    }
    let valid = enumeration("sales", "hidden");
    assert_eq!(
        replies(json!([{"op":"upsert","kind":"enum","name":"hidden","artifact":valid}])).await,
        expected
    );
    let invalid = |name| {
        json!([{"op":"upsert","kind":"enum","name":name,
        "artifact":{"kind":"enum","name":name,"app":"sales","model":"Base","layer":"DEV"}}])
    };
    let invalid_reply = replies(invalid("hidden")).await;
    h.db()
        .execute(
            "DELETE FROM FW_Artifact WHERE kind='app' AND name='hidden'",
            [],
        )
        .unwrap();
    assert_eq!(invalid_reply, replies(invalid("hidden")).await);
    assert_eq!(invalid_reply.0.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(invalid_reply.0.1["valid"], false);
}

#[tokio::test]
async fn only_the_owner_sees_live_encrypted_field_warnings_for_pending_proposals() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h.mint(2, &["sales"], &["inspect", "propose"]).await;
    let initial = h.submit(&token, vec![code()]).await;
    assert_eq!(h.approve(1, initial).await.0, StatusCode::OK);
    let mut changed = code();
    changed["code"] = json!("return 2;");
    let pending = h.submit(&token, vec![changed]).await;
    h.db()
        .execute(
            "INSERT INTO FW_FunctionSecretField(function_name,table_name,field_name,granted_by)
         VALUES('SALES_Fn','SALES_Customer','PrivateNote',1)",
            [],
        )
        .unwrap();
    for (user, expected) in [(1, true), (3, false)] {
        let (status, body) = h.call("GET", INBOX, Some(user), None, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let item = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == pending)
            .unwrap();
        assert_eq!(
            item["preview"]
                .to_string()
                .contains("secret_field_function"),
            expected
        );
        assert_eq!(
            item["preview"]
                .to_string()
                .contains("SALES_Customer.PrivateNote"),
            expected
        );
    }
}

#[tokio::test]
async fn a_proposal_approval_asks_again_when_the_named_fields_changed() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h.mint(2, &["sales"], &["inspect", "propose"]).await;
    let initial = h.submit(&token, vec![code()]).await;
    assert_eq!(h.approve(1, initial).await.0, StatusCode::OK);
    let mut changed = code();
    changed["code"] = json!("return 2;");
    let grant = "INSERT INTO FW_FunctionSecretField(function_name,table_name,field_name,granted_by)
        VALUES('SALES_Fn','SALES_Customer','PrivateNote',1)";
    let pending = h.submit(&token, vec![changed.clone()]).await;
    // Someone who is not Master Admin learns nothing of grants from the list.
    let seen = async |user| {
        let (_, inbox) = h.call("GET", INBOX, Some(user), None, Value::Null).await;
        let item = inbox["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == pending)
            .unwrap();
        (item["stale"].clone(), item["canApprove"].clone())
    };
    let before = seen(3).await;
    h.db().execute(grant, []).unwrap();
    assert_eq!(seen(3).await, before);
    assert_eq!(before.0, false);
    let (status, body) = h.approve(1, pending).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "stale_revision", "{body}");
    assert!(!body.to_string().contains("PrivateNote"), "{body}");
    let (_, inbox) = h.call("GET", INBOX, Some(1), None, Value::Null).await;
    let item = inbox["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == pending)
        .unwrap();
    assert_eq!(item["stale"], true, "{item}");
    assert_eq!(item["canApprove"], false, "{item}");
    // A proposal made now names the field, and stops when it is taken away.
    let named = h.submit(&token, vec![changed.clone()]).await;
    h.db()
        .execute("DELETE FROM FW_FunctionSecretField", [])
        .unwrap();
    assert_eq!(h.approve(1, named).await.1["code"], "stale_revision");
    // One stored without the list, as 1.12.0 did, is refused only while fields are held.
    let old = h.submit(&token, vec![changed]).await;
    h.db()
        .execute(
            "UPDATE FW_AiProposal SET preview_json=json_remove(preview_json,'$.function_fields') WHERE id=?1",
            [old],
        )
        .unwrap();
    h.db().execute(grant, []).unwrap();
    assert_eq!(h.approve(1, old).await.1["code"], "stale_revision");
    h.db()
        .execute("DELETE FROM FW_FunctionSecretField", [])
        .unwrap();
    let (status, body) = h.approve(1, old).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn pending_proposals_show_redacted_values_and_indirect_deletions() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h.mint(1, &["sales"], &["inspect", "propose"]).await;
    let table = json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Base","layer":"DEV",
        "fields":[{"name":"Name","type":"string"},{"name":"token","type":"string","encrypted":true}]});
    let setup = h.submit(&token, vec![code(), table]).await;
    let (status, response) = h.approve(1, setup).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let mut changed = code();
    changed["executionMode"] = json!("async");
    let update = h.submit(&token, vec![changed]).await;
    let mut set = h.change_set(&token, vec![]).await;
    set["operations"] = json!([{"op":"delete","kind":"app","name":"sales"}]);
    let (status, response) = h.call("POST", PROPOSE, None, Some(&token), set).await;
    assert_eq!(status, StatusCode::CREATED, "{response}");
    let deletion = response["id"].as_i64().unwrap();
    let (status, response) = h.call("GET", INBOX, Some(1), None, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let artifacts = |id| {
        &response["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap()["artifacts"]
    };
    assert!(artifacts(setup).is_null());
    let change = &artifacts(update)[0];
    assert_eq!(change["op"], "update");
    assert_eq!(change["before"]["code"], change["after"]["code"]);
    assert_eq!(change["after"]["executionMode"], "async");
    let deleted = artifacts(deletion).as_array().unwrap();
    assert_eq!(deleted.len(), 3, "{deleted:?}");
    let table = deleted.iter().find(|item| item["kind"] == "table").unwrap();
    assert_eq!(table["op"], "delete");
    assert_eq!(table["app"], "sales");
    assert_eq!(table["model"], "Base");
    assert!(table["after"].is_null());
    assert!(
        table["before"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field["name"] == "Name")
    );
    assert!(!table["before"].to_string().contains("token"));
}

#[tokio::test]
async fn removing_a_model_shows_its_artifacts_as_pending_deletions() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h.mint(1, &["sales"], &["inspect", "propose"]).await;
    let manifest = |models| json!({"kind":"app","name":"sales","models":models});
    let base = json!({"name":"Base","layer":"DEV"});
    let extra = json!({"name":"Extra","layer":"DEV"});
    let mut child = enumeration("sales", "SALES_Extra");
    child["model"] = json!("Extra");
    let setup = h
        .submit(&token, vec![manifest(json!([base, extra])), child])
        .await;
    let (status, response) = h.approve(1, setup).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let id = h.submit(&token, vec![manifest(json!([base]))]).await;
    let (status, response) = h.call("GET", INBOX, Some(1), None, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let changes = response["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap()["artifacts"]
        .as_array()
        .unwrap();
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert!(changes.iter().any(|item| item["op"] == "delete"
        && item["name"] == "SALES_Extra"
        && item["model"] == "Extra"));
}

#[tokio::test]
async fn inbox_keeps_all_pending_and_only_the_latest_hundred_reviews() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h.mint(1, &["sales"], &["inspect", "propose"]).await;
    let pending = h
        .submit(&token, vec![enumeration("sales", "SALES_Pending")])
        .await;
    let db = h.db();
    db.execute(
        "WITH RECURSIVE series(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM series WHERE x<101)
         INSERT INTO FW_AiProposal(token_id,account_id,change_set_json,preview_json,status,created_at,reviewed_at)
         SELECT token_id,account_id,change_set_json,preview_json,'rejected',created_at,102-x
         FROM FW_AiProposal,series WHERE id=?",
        [pending],
    ).unwrap();
    let (status, response) = h.call("GET", INBOX, Some(1), None, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let data = response["data"].as_array().unwrap();
    assert_eq!(data.len(), 101);
    assert!(
        data.iter()
            .any(|row| row["id"] == pending && row["status"] == "pending")
    );
    assert!(data.iter().any(|row| row["reviewedAt"] == 101));
    assert!(!data.iter().any(|row| row["reviewedAt"] == 1));
}

/// A token is told which of its own artifacts and fields are wrong, and nothing about the
/// apps outside its own.
#[tokio::test]
async fn a_refused_draft_names_the_tokens_own_artifact_and_field() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h.mint(2, &["sales"], &["inspect", "validate"]).await;
    // A table that exists, in an app the token was not given.
    h.db()
        .execute(
            "INSERT INTO FW_Artifact(kind,name,app,model,json) VALUES('table','HIDDEN_Secret','hidden','Base',?1)",
            params![
                json!({"kind":"table","name":"HIDDEN_Secret","app":"hidden","model":"Base",
                       "layer":"DEV","fields":[{"name":"hiddenColumn","type":"string"}]})
                .to_string()
            ],
        )
        .unwrap();
    let table = json!({"kind":"table","name":"SALES_Thing","app":"sales","model":"Base","layer":"DEV",
        "fields":[{"name":"number","type":"string"}]});
    let form = |source: &str, field: &str| {
        json!({"kind":"form","name":"SALES_ThingForm","app":"sales","model":"Base","layer":"DEV",
            "table":source,"listFields":["number",field]})
    };
    let validate = |form: Value| {
        let h = &h;
        let token = &token;
        let table = table.clone();
        async move {
            let set = h.change_set(token, vec![table, form]).await;
            let (status, body) = h
                .call("POST", VALIDATE, None, Some(token), set.clone())
                .await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
            let (_, tool) = h
                .rpc(
                    token,
                    1,
                    "tools/call",
                    json!({"name":"validate_change_set","arguments":{"changeSet":set}}),
                )
                .await;
            (body.to_string(), tool.to_string())
        }
    };
    for text in <[String; 2]>::from(validate(form("SALES_Thing", "colour")).await) {
        assert!(text.contains("SALES_ThingForm"), "{text}");
        // The place in their own artifact; the missing name itself is never repeated.
        assert!(text.contains("property 'listFields'"), "{text}");
        assert!(!text.contains("HIDDEN_Secret"), "{text}");
        assert!(!text.contains("hiddenColumn"), "{text}");
    }
    // A field of a table is named.
    let set = h
        .change_set(
            &token,
            vec![json!({"kind":"table","name":"SALES_Line","app":"sales","model":"Base","layer":"DEV",
                "fields":[{"name":"owner","type":"reference","reference":{"table":"SALES_Nothing"}}]})],
        )
        .await;
    let (_, body) = h.call("POST", VALIDATE, None, Some(&token), set).await;
    let message = body["diagnostics"][0]["message"].as_str().unwrap();
    assert!(
        message.starts_with("Table 'SALES_Line', field 'owner':"),
        "{body}"
    );
    // A reference outside the token's apps answers like one to nothing at all.
    let outside = validate(form("HIDDEN_Secret", "number")).await;
    let missing = validate(form("SALES_Nothing", "number")).await;
    for text in [&outside.0, &outside.1] {
        assert!(!text.contains("hiddenColumn"), "{text}");
    }
    assert_eq!(
        outside.0.replace("HIDDEN_Secret", "X"),
        missing.0.replace("SALES_Nothing", "X")
    );
}

/// A token hears why its own script is refused, and nothing about code outside its apps.
#[tokio::test]
async fn a_refused_script_draft_names_only_the_tokens_own_code() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h
        .mint(1, &["sales"], &["inspect", "validate", "propose"])
        .await;
    let script = |name: &str, app: &str, code: &str| json!({"kind":"script","name":name,"app":app,"model":"Base","layer":"DEV","code":code});
    let validate = |artifact: Value| {
        let h = &h;
        let token = &token;
        async move {
            let set = h.change_set(token, vec![artifact]).await;
            h.call("POST", VALIDATE, None, Some(token), set).await
        }
    };
    let (status, body) = validate(script("SALES_Rules", "sales", "const a = 1;\nprocess.x;")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["valid"], false, "{body}");
    assert!(body.to_string().contains("SALES_Rules"), "{body}");
    assert!(body.to_string().contains("line 2"), "{body}");

    // Stored code of another app that does not load.
    let hidden = script(
        "HIDDEN_Rules",
        "hidden",
        "const hiddenName = 1;\nprocess.x;",
    );
    h.db()
        .execute(
            "INSERT INTO FW_Artifact(kind,name,app,model,json) VALUES('script','HIDDEN_Rules','hidden','Base',?1)",
            params![hidden.to_string()],
        )
        .unwrap();
    let (status, body) = validate(script("SALES_Rules", "sales", "const a = 1;")).await;
    assert_ne!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("HIDDEN"), "{body}");
    assert!(!body.to_string().contains("hidden"), "{body}");

    let (_, body) = validate(script("SALES_Rules", "sales", "const a = 1;\nprocess.x;")).await;
    assert!(body.to_string().contains("SALES_Rules"), "{body}");
    assert!(!body.to_string().contains("HIDDEN"), "{body}");
}

/// Stored code that no longer loads stops an approval. Only the Master Admin is told
/// which script and line that is.
#[tokio::test]
async fn a_refused_script_at_approval_is_explained_to_the_master_admin_only() {
    let h = Harness::new(Environment::Dev);
    let (_, token) = h.mint(2, &["sales"], &["inspect", "propose"]).await;
    let id = h
        .submit(&token, vec![enumeration("sales", "SALES_One")])
        .await;
    let broken = json!({"kind":"script","name":"HIDDEN_Rules","app":"hidden","model":"Base",
        "layer":"DEV","code":"const a = 1;\nprocess.x;"});
    h.db()
        .execute(
            "INSERT INTO FW_Artifact(kind,name,app,model,json) VALUES('script','HIDDEN_Rules','hidden','Base',?1)",
            params![broken.to_string()],
        )
        .unwrap();
    let (status, body) = h.approve(2, id).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "script", "{body}");
    assert_eq!(body["error"], "Executable metadata failed validation");

    let (status, body) = h.approve(1, id).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "script", "{body}");
    let message = body["error"].as_str().unwrap();
    assert!(
        message.contains("HIDDEN_Rules") && message.contains("line 2"),
        "{message}"
    );
}
