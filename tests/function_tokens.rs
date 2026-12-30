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
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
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
    let (one, two, refused) = tokio::join!(
        s.run(&first, "SALES_Slow"),
        s.run(&second, "SALES_Slow"),
        async {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            s.run(&third, "SALES_Add").await
        }
    );
    assert_eq!(one.status, StatusCode::OK, "{}", one.json());
    assert_eq!(two.status, StatusCode::OK, "{}", two.json());
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(refused.json()["code"], "busy");
    assert_eq!(refused.headers[header::RETRY_AFTER], "5");
    assert_eq!(s.run(&third, "SALES_Add").await.status, StatusCode::OK);
}
