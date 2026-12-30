//! Function tokens: a named set of functions run as one account, for programs.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use js::*;
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKENS: &str = "/api/system/function-tokens";

fn function(name: &str, code: &str) -> Value {
    json!({"kind":"function","name":name,"app":"sales","model":"Base","layer":"DEV",
        "label":format!("{name} label"),"code":code,"executionMode":"transactional"})
}

/// A site with two functions, a member who may run `SALES_Add`, and one who may not.
struct Site {
    dir: Dir,
    app: axum::Router,
    owner: String,
    runner: i64,
    plain: i64,
}

async fn site(label: &str) -> Site {
    let (dir, app, owner) = owner_site(label).await;
    for name in ["SALES_Add", "SALES_Other"] {
        publish(
            &app,
            &owner,
            function(
                name,
                "const r = ctx.newRecord('SALES_Customer', { name: args.name }).insert(); return { id: r.id };",
            ),
        )
        .await;
    }
    publish(
        &app,
        &owner,
        json!({"kind":"privilege","name":"SALES_Run","app":"sales","model":"Base","layer":"DEV",
            "functions":["SALES_Add","SALES_Other"]}),
    )
    .await;
    publish(
        &app,
        &owner,
        json!({"kind":"role","name":"SALES_Runner","app":"sales","model":"Base","layer":"DEV",
            "privileges":["SALES_Run","SALES_All"]}),
    )
    .await;
    let (runner, _) = member(
        &app,
        &owner,
        "runner@example.test",
        &["SALES_Runner"],
        open_access(),
    )
    .await;
    let (plain, _) = member(
        &app,
        &owner,
        "plain@example.test",
        &["SALES_Role"],
        open_access(),
    )
    .await;
    Site {
        dir,
        app,
        owner,
        runner,
        plain,
    }
}

impl Site {
    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.dir.path().join("web.db")).unwrap()
    }
    fn count(&self, sql: &str) -> i64 {
        self.db().query_row(sql, [], |row| row.get(0)).unwrap()
    }
    fn sql(&self, sql: &str) {
        self.db().execute_batch(sql).unwrap();
    }
    async fn owner_send(&self, method: &str, path: &str, body: Option<Value>) -> Reply {
        send(&self.app, method, path, body, Some(&self.owner), None).await
    }
    async fn create(&self, functions: &[&str], run_as: i64) -> Reply {
        self.owner_send(
            "POST",
            TOKENS,
            Some(json!({"name":"Nightly","functions":functions,"runAs":run_as})),
        )
        .await
    }
    async fn token(&self, functions: &[&str], run_as: i64) -> (i64, String) {
        let reply = self.create(functions, run_as).await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.json());
        let body = reply.json();
        (
            body["id"].as_i64().unwrap(),
            body["token"].as_str().unwrap().to_string(),
        )
    }
    /// A program's request: no cookie, no origin.
    async fn bearer(&self, method: &str, path: &str, secret: &str, body: Option<Value>) -> Reply {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", HOST)
            .header("authorization", format!("Bearer {secret}"));
        if body.is_some() {
            builder = builder.header("content-type", "application/json");
        }
        let mut request = builder
            .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
            .unwrap();
        let addr: std::net::SocketAddr = "10.9.0.1:4000".parse().unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(addr));
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec();
        Reply {
            status,
            headers,
            body,
        }
    }
    async fn run(&self, secret: &str, name: &str) -> Reply {
        self.bearer(
            "POST",
            &format!("/api/v1/functions/{name}"),
            secret,
            Some(json!({"name":"Acme"})),
        )
        .await
    }
    async fn list(&self, secret: &str) -> Reply {
        self.bearer("GET", "/api/v1/functions", secret, None).await
    }
}

#[tokio::test]
async fn a_token_runs_its_functions_as_the_account_and_is_stored_as_a_hash() {
    let s = site("fn-token-run").await;
    let (id, secret) = s.token(&["SALES_Add"], s.runner).await;
    assert!(secret.starts_with("fmly_fn_") && secret.len() == 8 + 43);

    let listed = s.list(&secret).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.json());
    assert_eq!(
        listed.json(),
        json!({"functions":[{"name":"SALES_Add","label":"SALES_Add label"}]})
    );
    let done = s.run(&secret, "SALES_Add").await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.json());
    assert_eq!(done.headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN), None);
    assert_eq!(
        s.count("SELECT count(*) FROM SALES_Customer WHERE createdBy='runner@example.test'"),
        1
    );
    assert_eq!(
        s.count(&format!(
            "SELECT count(*) FROM FW_Audit WHERE operation='function-token.run:{id}:SALES_Add'
             AND via='token' AND outcome='success' AND account_id={}",
            s.runner
        )),
        1
    );
    // Not in scope and unknown answer alike.
    let other = s.run(&secret, "SALES_Other").await;
    let unknown = s.run(&secret, "SALES_Nothing").await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    assert_eq!((unknown.status, &unknown.body), (other.status, &other.body));
    // No other route takes it.
    for path in [
        "/api/data/SALES_Customer",
        TOKENS,
        "/api/views/SALES_Any/data",
        "/api/v1/ai/workspace",
    ] {
        let reply = s.bearer("GET", path, &secret, None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{path}");
    }
    let post = s
        .bearer("POST", "/api/action/SALES_Add", &secret, Some(json!({})))
        .await;
    assert!(
        matches!(
            post.status,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ),
        "{}",
        post.status
    );

    let list = s.owner_send("GET", TOKENS, None).await.json();
    let entry = &list["data"][0];
    assert_eq!(entry["functions"], json!(["SALES_Add"]));
    assert_eq!(entry["runAs"]["email"], json!("runner@example.test"));
    assert!(entry["lastUsedAt"].is_string() && entry["canRevoke"] == json!(true));
    assert!(!list.to_string().contains(&secret));
    let stored = std::fs::read(s.dir.path().join("web.db")).unwrap();
    let wal = std::fs::read(s.dir.path().join("web.db-wal")).unwrap_or_default();
    for bytes in [stored, wal] {
        assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
    }
}

#[tokio::test]
async fn a_cookie_or_another_kind_of_token_does_not_open_the_function_routes() {
    let s = site("fn-token-other").await;
    let reply = s.owner_send("GET", "/api/v1/functions", None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    for secret in [
        "emu_view_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "fmly_ai_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        assert_eq!(s.list(secret).await.status, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn creation_is_checked() {
    let s = site("fn-token-create").await;
    let mut image = function("SALES_Picture", "return {};");
    image["executionMode"] = json!("async");
    image["imageInput"] = json!({"table":"SALES_Customer","recordIdArgument":"picture"});
    publish(&s.app, &s.owner, image).await;
    let second = s
        .owner_send(
            "POST",
            "/api/system/security/users",
            Some(json!({"email":"second@example.test","password":MEMBER_PASSWORD})),
        )
        .await
        .json()["id"]
        .as_i64()
        .unwrap();
    s.sql(&format!(
        "INSERT INTO FW_InstanceAdmin(account_id, granted_by) VALUES({second}, 1)"
    ));
    for (functions, run_as) in [
        (vec![], s.runner),
        (vec!["SALES_Missing"], s.runner),
        (vec!["SALES_Picture"], s.runner),
        (vec!["SALES_Add"], second),
        (vec!["SALES_Add"], 9999),
    ] {
        let reply = s.create(&functions, run_as).await;
        assert_eq!(
            reply.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{functions:?} {run_as}: {}",
            reply.json()
        );
    }
    assert_eq!(
        s.create(&["SALES_Add"], 1).await.status,
        StatusCode::CREATED
    );
    let listed = s.owner_send("GET", TOKENS, None).await.json();
    let accounts: Vec<i64> = listed["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_i64().unwrap())
        .collect();
    assert_eq!(accounts, [1, s.runner, s.plain]);
    assert!(!listed["functions"].to_string().contains("SALES_Picture"));
    // A sign-in that is no longer recent.
    s.sql("UPDATE FW_Session SET signed_in_at=signed_in_at-3600");
    let stale = s.create(&["SALES_Add"], 1).await;
    assert_eq!(stale.status, StatusCode::FORBIDDEN, "{}", stale.json());
    assert_eq!(stale.json()["code"], "reauth_required");
}

#[tokio::test]
async fn a_token_follows_the_accounts_and_rights_at_each_request() {
    let s = site("fn-token-rights").await;
    let (_, lacking) = s.token(&["SALES_Add"], s.plain).await;
    let refused = s.run(&lacking, "SALES_Add").await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    assert_eq!(s.list(&lacking).await.json(), json!({"functions":[]}));

    let (id, secret) = s.token(&["SALES_Add"], s.runner).await;
    assert_eq!(s.run(&secret, "SALES_Add").await.status, StatusCode::OK);
    let runner = s.runner;
    s.sql(&format!(
        "UPDATE FW_Account SET enabled=0 WHERE id={runner}"
    ));
    assert_eq!(
        s.run(&secret, "SALES_Add").await.status,
        StatusCode::UNAUTHORIZED
    );
    s.sql(&format!(
        "UPDATE FW_Account SET enabled=1 WHERE id={runner}"
    ));
    // The run-as account became a Master Admin after creation.
    s.sql(&format!(
        "INSERT INTO FW_InstanceAdmin(account_id, granted_by) VALUES({runner}, 1)"
    ));
    assert_eq!(
        s.run(&secret, "SALES_Add").await.status,
        StatusCode::UNAUTHORIZED
    );
    s.sql(&format!(
        "DELETE FROM FW_InstanceAdmin WHERE account_id={runner}"
    ));
    assert_eq!(s.run(&secret, "SALES_Add").await.status, StatusCode::OK);

    s.sql(&format!(
        "UPDATE FW_FunctionToken SET expiresAt=1 WHERE id={id}"
    ));
    assert_eq!(
        s.run(&secret, "SALES_Add").await.status,
        StatusCode::UNAUTHORIZED
    );
    s.sql(&format!(
        "UPDATE FW_FunctionToken SET expiresAt=NULL WHERE id={id}"
    ));

    let revoke = format!("{TOKENS}/{id}/revoke");
    assert_eq!(
        s.owner_send("POST", &revoke, None).await.status,
        StatusCode::OK
    );
    assert_eq!(
        s.run(&secret, "SALES_Add").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        s.owner_send("POST", &revoke, None).await.status,
        StatusCode::NOT_FOUND
    );
    // Deleting the run-as account takes its tokens with it.
    let deleted = s
        .owner_send(
            "DELETE",
            &format!("/api/system/security/users/{}", s.plain),
            None,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.json());
    assert_eq!(
        s.count(&format!(
            "SELECT count(*) FROM FW_FunctionToken WHERE run_as={}",
            s.plain
        )),
        0
    );
}

#[tokio::test]
async fn calls_are_limited_per_token_and_unknown_secrets_are_slowed() {
    let s = site("fn-token-limits").await;
    let (_, secret) = s.token(&["SALES_Add"], s.runner).await;
    for _ in 0..120 {
        assert_eq!(s.list(&secret).await.status, StatusCode::OK);
    }
    let over = s.list(&secret).await;
    assert_eq!(over.status, StatusCode::TOO_MANY_REQUESTS);
    let wait: u64 = over.headers[header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=60).contains(&wait));

    let mut slowed = false;
    for _ in 0..40 {
        let reply = s.list("fmly_fn_nothing").await;
        if reply.status == StatusCode::TOO_MANY_REQUESTS {
            assert!(reply.headers.contains_key(header::RETRY_AFTER));
            slowed = true;
            break;
        }
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    }
    assert!(slowed);
}

#[tokio::test]
async fn a_program_reads_what_a_function_takes_and_its_input_is_checked() {
    let site = site("fn-token-contract").await;
    let mut entry = function(
        "SALES_Named",
        "const r = ctx.newRecord('SALES_Customer', { name: args.name }).insert(); return { id: r.id };",
    );
    entry["parameters"] = json!([{"name":"name","label":"Name","type":"string","required":true}]);
    publish(&site.app, &site.owner, entry).await;
    let me = site.count("SELECT account_id FROM FW_InstanceOwner");
    let (_, secret) = site.token(&["SALES_Named"], me).await;
    let path = "/api/v1/functions/SALES_Named";

    let contract = site.bearer("GET", path, &secret, None).await;
    assert_eq!(contract.status, StatusCode::OK, "{}", contract.json());
    let contract = contract.json();
    assert_eq!(contract["name"], "SALES_Named");
    assert_eq!(contract["parameters"][0]["name"], "name");
    assert!(!contract.to_string().contains("newRecord"));

    for body in [json!({}), json!({"name":"A","other":1})] {
        let refused = site.bearer("POST", path, &secret, Some(body)).await;
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let done = site
        .bearer("POST", path, &secret, Some(json!({"name":"A"})))
        .await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.json());

    let other = site
        .bearer("GET", "/api/v1/functions/SALES_Other", &secret, None)
        .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    let unknown = site.bearer("GET", path, "fmly_fn_not-a-token", None).await;
    assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_removed_function_leaves_every_token_for_good() {
    let s = site("fn-token-removed").await;
    let (_, both) = s.token(&["SALES_Add", "SALES_Other"], 1).await;
    let (only, single) = s.token(&["SALES_Other"], 1).await;
    // A changed function stays.
    let changed = function("SALES_Other", "return { changed: true };");
    let path = "/api/designer/artifacts/function/SALES_Other";
    let reply = s.owner_send("PUT", path, Some(changed.clone())).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    assert_eq!(s.run(&single, "SALES_Other").await.status, StatusCode::OK);

    // No role may name it any more.
    let privilege = json!({"kind":"privilege","name":"SALES_Run","app":"sales","model":"Base",
        "layer":"DEV","functions":["SALES_Add"]});
    let reply = s
        .owner_send(
            "PUT",
            "/api/designer/artifacts/privilege/SALES_Run",
            Some(privilege),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    let reply = s.owner_send("DELETE", path, None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    assert_eq!(
        s.count("SELECT count(*) FROM FW_FunctionTokenScope WHERE functionName='SALES_Other'"),
        0
    );
    assert_eq!(
        s.count(&format!(
            "SELECT count(*) FROM FW_FunctionToken WHERE revokedAt IS NOT NULL AND id={only}"
        )),
        1
    );
    publish(&s.app, &s.owner, changed).await;
    assert_eq!(
        s.run(&single, "SALES_Other").await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        s.run(&both, "SALES_Other").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(s.run(&both, "SALES_Add").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_function_that_now_takes_images_is_not_open_to_a_token() {
    let s = site("fn-token-image").await;
    let (_, secret) = s.token(&["SALES_Add"], 1).await;
    let mut changed = function("SALES_Add", "return {};");
    changed["executionMode"] = json!("async");
    changed["imageInput"] = json!({"table":"SALES_Customer","recordIdArgument":"picture"});
    let reply = s
        .owner_send(
            "PUT",
            "/api/designer/artifacts/function/SALES_Add",
            Some(changed),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    assert_eq!(s.list(&secret).await.json(), json!({"functions":[]}));
    for (method, body) in [("GET", None), ("POST", Some(json!({})))] {
        let reply = s
            .bearer(method, "/api/v1/functions/SALES_Add", &secret, body)
            .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method}");
    }
}

#[tokio::test]
async fn expired_tokens_do_not_count_toward_the_limit() {
    let s = site("fn-token-count").await;
    s.sql(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<500)
         INSERT INTO FW_FunctionToken(name, tokenHash, account_id, run_as, createdBy, expiresAt)
         SELECT 'old', randomblob(32), 1, 1, 'owner@example.test', 1 FROM n",
    );
    assert_eq!(
        s.create(&["SALES_Add"], 1).await.status,
        StatusCode::CREATED
    );
    s.sql("UPDATE FW_FunctionToken SET expiresAt=NULL");
    let full = s.create(&["SALES_Add"], 1).await;
    assert_eq!(full.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_is_told_busy_while_two_others_are_running() {
    let s = site("fn-token-busy").await;
    let mut slow = function(
        "SALES_Slow",
        "const end = Date.now() + 1500; while (Date.now() < end) {}",
    );
    slow["executionMode"] = json!("async");
    publish(&s.app, &s.owner, slow).await;
    // The maker's own account, which may run every function.
    let (_, first) = s.token(&["SALES_Slow"], 1).await;
    let (_, second) = s.token(&["SALES_Slow"], 1).await;
    let (_, third) = s.token(&["SALES_Add"], 1).await;
    let (one, two, (refused, bad_key)) = tokio::join!(
        s.run(&first, "SALES_Slow"),
        s.run(&second, "SALES_Slow"),
        async {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            (
                s.run(&third, "SALES_Add").await,
                s.keyed(&third, "SALES_Add", "two words", "{}").await,
            )
        }
    );
    assert_eq!(bad_key.status, StatusCode::BAD_REQUEST);
    assert_eq!(one.status, StatusCode::OK, "{}", one.json());
    assert_eq!(two.status, StatusCode::OK, "{}", two.json());
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(refused.json()["code"], "busy");
    assert_eq!(refused.headers[header::RETRY_AFTER], "5");
    assert_eq!(s.run(&third, "SALES_Add").await.status, StatusCode::OK);
}

impl Site {
    /// A call with an `Idempotency-Key` and the body as written.
    async fn keyed(&self, secret: &str, name: &str, key: &str, body: &str) -> Reply {
        let mut request = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/functions/{name}"))
            .header("host", HOST)
            .header("authorization", format!("Bearer {secret}"))
            .header("content-type", "application/json")
            .header("idempotency-key", key.as_bytes())
            .body(Body::from(body.to_string()))
            .unwrap();
        let addr: std::net::SocketAddr = "10.9.0.1:4000".parse().unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(addr));
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec();
        Reply {
            status,
            headers,
            body,
        }
    }
    fn customers(&self) -> i64 {
        self.count("SELECT count(*) FROM SALES_Customer")
    }
    fn calls(&self) -> i64 {
        self.count("SELECT count(*) FROM FW_FunctionCall")
    }
    /// A token of the owner for one more function.
    async fn with_function(&self, name: &str, mode: &str, code: &str) -> (i64, String) {
        let mut artifact = function(name, code);
        artifact["executionMode"] = json!(mode);
        publish(&self.app, &self.owner, artifact).await;
        let owner = self.count("SELECT account_id FROM FW_InstanceOwner");
        self.token(&[name], owner).await
    }
}

fn replayed(reply: &Reply) -> bool {
    reply
        .headers
        .get("idempotent-replayed")
        .is_some_and(|value| value == "true")
}

const ACME: &str = r#"{"name":"Acme"}"#;

#[tokio::test]
async fn a_repeated_key_gets_the_stored_answer_and_does_not_run_again() {
    let s = site("fn-key-replay").await;
    let (_, secret) = s.token(&["SALES_Add", "SALES_Other"], s.runner).await;
    let body = r#"{"name":"Acme","note":"private-argument"}"#;
    let first = s.keyed(&secret, "SALES_Add", "private-key-1", body).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.json());
    assert!(!replayed(&first));
    // The same JSON with the keys in another order is the same.
    let again = s
        .keyed(
            &secret,
            "SALES_Add",
            "private-key-1",
            r#"{ "note": "private-argument", "name": "Acme" }"#,
        )
        .await;
    assert_eq!((again.status, &again.body), (first.status, &first.body));
    assert!(replayed(&again));
    assert_eq!(s.customers(), 1);
    // Neither the key nor the arguments are stored.
    assert_eq!(
        s.count(
            "SELECT count(*) FROM FW_FunctionCall WHERE
             instr(CAST(keyHash AS TEXT) || CAST(argsHash AS TEXT) || answer, 'private-') > 0"
        ),
        0
    );
    let other = s.keyed(&secret, "SALES_Add", "private-key-1", ACME).await;
    assert_eq!(other.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(other.json()["code"], "key_reused");
    // The key counts for one function of one token.
    let function = s.keyed(&secret, "SALES_Other", "private-key-1", body).await;
    assert_eq!(function.status, StatusCode::OK);
    assert!(!replayed(&function));
    let (_, second) = s.token(&["SALES_Add"], s.runner).await;
    let token = s.keyed(&second, "SALES_Add", "private-key-1", body).await;
    assert!(token.status == StatusCode::OK && !replayed(&token));
    assert_eq!(s.customers(), 3);
    // Without the header every call runs.
    for _ in 0..2 {
        assert_eq!(s.run(&secret, "SALES_Add").await.status, StatusCode::OK);
    }
    assert_eq!((s.customers(), s.calls()), (5, 3));
    assert_eq!(s.count("PRAGMA user_version"), 11);
}

#[tokio::test]
async fn a_key_is_up_to_200_visible_ascii_characters() {
    let s = site("fn-key-form").await;
    let (_, secret) = s.token(&["SALES_Add"], s.runner).await;
    for key in ["", &"k".repeat(201), "two words", "tab\tinside", "clé"] {
        let reply = s.keyed(&secret, "SALES_Add", key, ACME).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{key:?}");
        assert_eq!(reply.json()["code"], "invalid_idempotency_key");
    }
    assert_eq!(s.customers(), 0);
    for key in ["k", &"~".repeat(200)] {
        let reply = s.keyed(&secret, "SALES_Add", key, ACME).await;
        assert_eq!(reply.status, StatusCode::OK, "{key:?}");
    }
}

#[tokio::test]
async fn an_answer_is_replayed_only_while_the_call_is_still_allowed() {
    let s = site("fn-key-rights").await;
    let (id, secret) = s.token(&["SALES_Add"], s.runner).await;
    assert_eq!(
        s.keyed(&secret, "SALES_Add", "k", ACME).await.status,
        StatusCode::OK
    );
    s.sql("CREATE TABLE kept AS SELECT * FROM FW_UserRole; DELETE FROM FW_UserRole");
    let denied = s.keyed(&secret, "SALES_Add", "k", ACME).await;
    assert_eq!(denied.status, StatusCode::NOT_FOUND);
    s.sql("INSERT INTO FW_UserRole SELECT * FROM kept; DROP TABLE kept");
    assert!(replayed(&s.keyed(&secret, "SALES_Add", "k", ACME).await));
    for change in [
        "expiresAt=unixepoch()-1",
        "expiresAt=NULL, revokedAt=unixepoch()",
    ] {
        s.sql(&format!(
            "UPDATE FW_FunctionToken SET {change} WHERE id={id}"
        ));
        let ended = s.keyed(&secret, "SALES_Add", "k", ACME).await;
        assert_eq!(ended.status, StatusCode::UNAUTHORIZED, "{change}");
    }
    assert_eq!(s.customers(), 1);
    s.sql(&format!(
        "PRAGMA foreign_keys=ON; DELETE FROM FW_FunctionToken WHERE id={id}"
    ));
    assert_eq!(s.calls(), 0);
}

#[tokio::test]
async fn a_replayed_call_counts_against_the_limit() {
    let s = site("fn-key-limit").await;
    let (_, secret) = s.token(&["SALES_Add"], s.runner).await;
    for _ in 0..120 {
        let reply = s.keyed(&secret, "SALES_Add", "k", ACME).await;
        assert_eq!(reply.status, StatusCode::OK);
    }
    let over = s.keyed(&secret, "SALES_Add", "k", ACME).await;
    assert_eq!(over.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn a_key_is_forgotten_after_24_hours() {
    let s = site("fn-key-age").await;
    let (_, secret) = s.token(&["SALES_Add"], s.runner).await;
    s.keyed(&secret, "SALES_Add", "k", ACME).await;
    s.sql("UPDATE FW_FunctionCall SET createdAt=unixepoch()-86000");
    assert!(replayed(&s.keyed(&secret, "SALES_Add", "k", ACME).await));
    s.sql("UPDATE FW_FunctionCall SET createdAt=unixepoch()-86401");
    let later = s
        .keyed(&secret, "SALES_Add", "k", r#"{"name":"Other"}"#)
        .await;
    assert!(later.status == StatusCode::OK && !replayed(&later));
    assert_eq!((s.customers(), s.calls()), (2, 1));
    // Any later call takes old rows away.
    s.sql("UPDATE FW_FunctionCall SET createdAt=unixepoch()-86401");
    s.list(&secret).await;
    assert_eq!(s.calls(), 0);
}

#[tokio::test]
async fn a_failed_transactional_call_stores_nothing() {
    let s = site("fn-key-failed").await;
    let (_, secret) = s
        .with_function(
            "SALES_Check",
            "transactional",
            "ctx.newRecord('SALES_Customer', { name: 'first' }).insert();
             ctx.newRecord('SALES_Customer', { name: args.name }).insert();
             return { ok: true };",
        )
        .await;
    let failed = s.keyed(&secret, "SALES_Check", "k", "{}").await;
    assert_eq!(
        failed.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        failed.json()
    );
    assert_eq!((s.customers(), s.calls()), (0, 0));
    let fixed = s.keyed(&secret, "SALES_Check", "k", ACME).await;
    assert_eq!(fixed.status, StatusCode::OK, "{}", fixed.json());
    assert_eq!((s.customers(), s.calls()), (2, 1));
    // The work does not stand without the stored answer.
    s.sql("CREATE TRIGGER no_answer BEFORE INSERT ON FW_FunctionCall BEGIN SELECT RAISE(ABORT, 'full'); END");
    let lost = s.keyed(&secret, "SALES_Check", "other", ACME).await;
    assert_eq!(lost.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(s.customers(), 2);
}

#[tokio::test]
async fn two_equal_calls_at_the_same_time_run_once() {
    let s = site("fn-key-race").await;
    let (_, secret) = s.token(&["SALES_Add"], s.runner).await;
    let (one, two) = tokio::join!(
        s.keyed(&secret, "SALES_Add", "k", ACME),
        s.keyed(&secret, "SALES_Add", "k", ACME)
    );
    assert_eq!(s.customers(), 1);
    let ran = [&one, &two]
        .iter()
        .filter(|reply| reply.status == StatusCode::OK && !replayed(reply))
        .count();
    assert_eq!(ran, 1, "{} {}", one.status, two.status);
}

#[tokio::test]
async fn an_async_call_stores_its_failure_and_is_not_run_again() {
    let s = site("fn-key-async-failed").await;
    let (_, secret) = s
        .with_function(
            "SALES_Parts",
            "async",
            "ctx.newRecord('SALES_Customer', { name: 'part' }).insert();
             ctx.newRecord('SALES_Customer', {}).insert();",
        )
        .await;
    let first = s.keyed(&secret, "SALES_Parts", "k", "{}").await;
    assert_eq!(
        first.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        first.json()
    );
    let again = s.keyed(&secret, "SALES_Parts", "k", "{}").await;
    assert_eq!((again.status, &again.body), (first.status, &first.body));
    assert!(replayed(&again));
    assert_eq!(s.customers(), 1);
    // A marker without an answer: the server stopped during the call.
    s.sql("UPDATE FW_FunctionCall SET status=NULL, answer=NULL");
    let unknown = s.keyed(&secret, "SALES_Parts", "k", "{}").await;
    assert_eq!(unknown.status, StatusCode::CONFLICT);
    assert_eq!(unknown.json()["code"], "key_in_progress");
    assert!(
        unknown.json()["error"]
            .as_str()
            .unwrap()
            .contains("Check the outcome")
    );
    // Nobody knows how that call ended, so the key does not run after a day either.
    s.sql("UPDATE FW_FunctionCall SET createdAt=unixepoch()-86401");
    let later = s.keyed(&secret, "SALES_Parts", "k", "{}").await;
    assert_eq!(later.json()["code"], "key_in_progress");
    assert_eq!(s.customers(), 1);
}

#[tokio::test]
async fn a_second_call_while_an_async_call_runs_is_told_so() {
    let s = site("fn-key-async-running").await;
    let (_, secret) = s
        .with_function(
            "SALES_Slow",
            "async",
            "ctx.newRecord('SALES_Customer', { name: 'slow' }).insert();
             const end = Date.now() + 1500; while (Date.now() < end) {}
             return { done: true };",
        )
        .await;
    let second = async {
        while s.calls() == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        s.keyed(&secret, "SALES_Slow", "k", "{}").await
    };
    let (first, second) = tokio::join!(s.keyed(&secret, "SALES_Slow", "k", "{}"), second);
    assert_eq!(second.status, StatusCode::CONFLICT, "{}", second.json());
    assert_eq!(second.json()["code"], "key_in_progress");
    assert_eq!(first.status, StatusCode::OK, "{}", first.json());
    let third = s.keyed(&secret, "SALES_Slow", "k", "{}").await;
    assert_eq!(third.body, first.body);
    assert!(replayed(&third));
    assert_eq!(s.customers(), 1);
}

#[tokio::test]
async fn an_answer_too_large_to_keep_does_not_run_again() {
    let s = site("fn-key-large").await;
    for (name, mode) in [("SALES_Big", "transactional"), ("SALES_BigAsync", "async")] {
        let (_, secret) = s
            .with_function(
                name,
                mode,
                "ctx.newRecord('SALES_Customer', { name: 'big' }).insert();
                 return { text: 'x'.repeat(300000) };",
            )
            .await;
        let before = s.customers();
        let first = s.keyed(&secret, name, "k", "{}").await;
        assert_eq!(first.status, StatusCode::OK, "{name}");
        assert!(first.body.len() > 300000);
        let again = s.keyed(&secret, name, "k", "{}").await;
        assert_eq!(again.status, StatusCode::CONFLICT, "{name}");
        assert_eq!(again.json()["code"], "answer_not_stored");
        assert_eq!(s.customers(), before + 1);
    }
}

#[tokio::test]
async fn the_answers_of_a_removed_function_are_removed_with_it() {
    let s = site("fn-key-removed").await;
    let (_, secret) = s.token(&["SALES_Add"], s.runner).await;
    s.keyed(&secret, "SALES_Add", "k", ACME).await;
    assert_eq!(s.calls(), 1);
    let privilege = json!({"kind":"privilege","name":"SALES_Run","app":"sales","model":"Base",
        "layer":"DEV","functions":["SALES_Other"]});
    let path = "/api/designer/artifacts/privilege/SALES_Run";
    let reply = s.owner_send("PUT", path, Some(privilege)).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    let path = "/api/designer/artifacts/function/SALES_Add";
    let reply = s.owner_send("DELETE", path, None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    assert_eq!(s.calls(), 0);
}
