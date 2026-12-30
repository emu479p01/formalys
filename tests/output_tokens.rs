//! View tokens: shown once, stored as a hash, bounded by scope, expiry,
//! revocation and the rights of their creator.
mod output_support;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::auth::store::SessionVia;
use output_support::*;
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKENS: &str = "/api/system/view-tokens";
const DATA: &str = "/api/views/ERP_CustomerSalesView/data";

async fn create(h: &Harness, body: Value) -> Reply {
    h.request("POST", TOKENS, Some(owner()), None, Some(body))
        .await
}

async fn token(h: &Harness) -> (i64, String) {
    let reply = create(
        h,
        json!({"name":"Power BI","views":["ERP_CustomerSalesView"]}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
    let body = reply.json();
    (
        body["id"].as_i64().unwrap(),
        body["token"].as_str().unwrap().to_string(),
    )
}

async fn with(h: &Harness, path: &str, secret: &str) -> Reply {
    h.request("GET", path, None, Some(secret), None).await
}

#[tokio::test]
async fn a_token_reads_its_views_only_and_is_stored_as_a_hash() {
    let h = erp().await;
    seed(&h).await;
    h.artifact(view(
        "ERP_CustomerList",
        json!({"source":{"table":"ERP_CustTable","alias":"c"},"columns":[field("name", "c.name")]}),
    ))
    .await;
    let (id, secret) = token(&h).await;
    assert!(secret.starts_with("emu_view_") && secret.len() > 50);

    for path in [
        "/api/views/ERP_CustomerSalesView/schema",
        DATA,
        "/api/views/ERP_CustomerSalesView/export?format=csv",
    ] {
        assert_eq!(
            with(&h, path, &secret).await.status,
            StatusCode::OK,
            "{path}"
        );
    }
    // Another view looks exactly like a missing one.
    let other = with(&h, "/api/views/ERP_CustomerList/data", &secret).await;
    let missing = with(&h, "/api/views/ERP_Missing/data", &secret).await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    assert_eq!(
        (missing.status, &missing.bytes),
        (other.status, &other.bytes)
    );
    // No other route takes it.
    for path in [
        "/api/data/ERP_CustTable",
        "/api/charts/ERP_CustomerSalesChart",
        TOKENS,
        "/api/report/ERP_Any/pdf",
    ] {
        assert_eq!(
            with(&h, path, &secret).await.status,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }

    let listed = h.get(TOKENS, owner()).await;
    let text = listed.text();
    assert!(
        !text.contains(&secret) && !text.contains("tokenHash"),
        "{text}"
    );
    let entry = &listed.json()["data"][0];
    assert_eq!(entry["id"], json!(id));
    assert_eq!(entry["views"], json!(["ERP_CustomerSalesView"]));
    assert_eq!(entry["enabled"], json!(true));
    assert!(entry["lastUsedAt"].is_string());
    assert_eq!(
        h.count("SELECT count(*) FROM FW_ViewToken WHERE length(tokenHash)=32"),
        1
    );
    // The secret is nowhere in the database, the audit log included.
    let stored = std::fs::read(h.dir.join("web.db")).unwrap();
    let wal = std::fs::read(h.dir.join("web.db-wal")).unwrap_or_default();
    for bytes in [stored, wal] {
        assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
    }
    assert!(h.count("SELECT count(*) FROM FW_Audit WHERE via='token' AND outcome='success'") > 0);
    assert!(
        h.count(
            "SELECT count(*) FROM FW_Audit WHERE operation='view-token.scope' AND outcome='denied'"
        ) > 0
    );
}

#[tokio::test]
async fn revoked_expired_unknown_and_disabled_tokens_stop_at_the_next_request() {
    let h = erp().await;
    seed(&h).await;
    let (id, secret) = token(&h).await;
    assert_eq!(with(&h, DATA, &secret).await.status, StatusCode::OK);

    for bad in ["emu_view_unknown", "something-else", ""] {
        assert_eq!(
            with(&h, DATA, bad).await.status,
            StatusCode::UNAUTHORIZED,
            "{bad}"
        );
    }
    // A bad bearer is not replaced by the session beside it.
    let both = h
        .request("GET", DATA, Some(owner()), Some("emu_view_unknown"), None)
        .await;
    assert_eq!(both.status, StatusCode::UNAUTHORIZED);

    h.sql("UPDATE FW_ViewToken SET expiresAt=unixepoch()-1");
    assert_eq!(
        with(&h, DATA, &secret).await.status,
        StatusCode::UNAUTHORIZED
    );
    h.sql("UPDATE FW_ViewToken SET expiresAt=unixepoch()+3600");
    assert_eq!(with(&h, DATA, &secret).await.status, StatusCode::OK);

    h.sql("UPDATE FW_Account SET enabled=0 WHERE id=1");
    assert_eq!(
        with(&h, DATA, &secret).await.status,
        StatusCode::UNAUTHORIZED
    );
    h.sql("UPDATE FW_Account SET enabled=1 WHERE id=1");

    let revoke = format!("{TOKENS}/{id}/revoke");
    let reply = h
        .request("POST", &revoke, Some(owner()), None, Some(json!({})))
        .await;
    assert_eq!(reply.json(), json!({"ok":true}), "{}", reply.text());
    assert_eq!(
        with(&h, DATA, &secret).await.status,
        StatusCode::UNAUTHORIZED
    );
    for path in [revoke, format!("{TOKENS}/999/revoke")] {
        let reply = h
            .request("POST", &path, Some(owner()), None, Some(json!({})))
            .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
    assert!(
        h.count("SELECT count(*) FROM FW_Audit WHERE operation='view-token' AND outcome='denied'")
            > 0
    );
}

#[tokio::test]
async fn a_token_has_only_the_rights_its_creator_has_now() {
    let h = erp().await;
    seed(&h).await;
    let (_, secret) = token(&h).await;
    // Ownership moves on: the creator is now an ordinary member without rights.
    h.sql("UPDATE FW_InstanceOwner SET account_id=2");
    assert_eq!(with(&h, DATA, &secret).await.status, StatusCode::NOT_FOUND);
    h.sql(
        "INSERT INTO FW_UserRole(account_id, role) VALUES(1,'ERP_Analyst');
         INSERT INTO FW_AppAccess(account_id, app, can_open, can_customize) VALUES(1,'erp',1,0)",
    );
    assert_eq!(with(&h, DATA, &secret).await.status, StatusCode::OK);
    h.sql("UPDATE FW_UserRole SET role='ERP_CustomerOnly' WHERE account_id=1");
    assert_eq!(with(&h, DATA, &secret).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn token_routes_are_the_owners_and_check_their_input() {
    let h = erp().await;
    h.grant(Some("ERP_Analyst"), true);
    for (method, path) in [
        ("GET", TOKENS.to_string()),
        ("POST", TOKENS.to_string()),
        ("POST", format!("{TOKENS}/1/revoke")),
    ] {
        let body =
            (method == "POST").then(|| json!({"name":"n","views":["ERP_CustomerSalesView"]}));
        let reply = h
            .request(method, &path, Some(member()), None, body.clone())
            .await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {path}");
        let reply = h.request(method, &path, None, None, body).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    assert_eq!(h.count("SELECT count(*) FROM FW_ViewToken"), 0);
    let view = "ERP_CustomerSalesView";
    for body in [
        json!({"views":[view]}),
        json!({"name":"n","views":[]}),
        json!({"name":"n","views":["ERP_Missing"]}),
        json!({"name":"x".repeat(121),"views":[view]}),
        json!({"name":"n","views":[view],"expiresAt":"2001-01-01T00:00:00Z"}),
        json!({"name":"n","views":[view],"expiresAt":"now"}),
        json!({"name":"n","views":[view],"expiresAt":"soon"}),
    ] {
        let reply = create(&h, body.clone()).await;
        assert_eq!(
            reply.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}: {}",
            reply.text()
        );
    }
    let reply = create(
        &h,
        json!({"name":"n","views":[view, view],"expiresAt":"2999-01-02T03:04:05+07:00"}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
    assert_eq!(reply.json()["expiresAt"], json!("2999-01-01T20:04:05Z"));
    assert_eq!(reply.json()["views"], json!([view]));
}

/// A request with a chosen session kind and sign-in age.
async fn create_as(h: &Harness, via: SessionVia, age: i64) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri(TOKENS)
        .header("host", "forms.example.test")
        .header("origin", ORIGIN)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"name":"n","views":["ERP_CustomerSalesView"]}).to_string(),
        ))
        .unwrap();
    let mut caller = owner();
    caller.signed_in_at -= age;
    request.extensions_mut().insert(caller);
    request.extensions_mut().insert(via);
    let response = h.app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn a_new_token_needs_a_recent_password_sign_in() {
    let h = erp().await;
    let (id, _) = token(&h).await;
    for (via, age) in [
        (SessionVia::Password, 3600),
        (SessionVia::Oidc, 0),
        (SessionVia::Access, 0),
    ] {
        let (status, body) = create_as(&h, via, age).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{via:?} {age}: {body}");
        assert_eq!(body["code"], "reauth_required", "{via:?} {age}");
    }
    assert_eq!(h.count("SELECT count(*) FROM FW_ViewToken"), 1);
    let (status, body) = create_as(&h, SessionVia::Password, 0).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // Listing and revoking do not ask for it.
    let mut stale = owner();
    stale.signed_in_at = 1;
    assert_eq!(h.get(TOKENS, stale.clone()).await.status, StatusCode::OK);
    let revoked = h
        .request(
            "POST",
            &format!("{TOKENS}/{id}/revoke"),
            Some(stale),
            None,
            Some(json!({})),
        )
        .await;
    assert_eq!(revoked.status, StatusCode::OK, "{}", revoked.text());
}

#[tokio::test]
async fn expired_tokens_do_not_count_toward_the_limit() {
    let h = erp().await;
    h.sql(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<500)
         INSERT INTO FW_ViewToken(name, tokenHash, account_id, createdBy, expiresAt)
         SELECT 'old', randomblob(32), 1, 'owner@example.test', 1 FROM n",
    );
    token(&h).await;
    h.sql("UPDATE FW_ViewToken SET expiresAt=NULL");
    let full = create(&h, json!({"name":"n","views":["ERP_CustomerSalesView"]})).await;
    assert_eq!(full.status, StatusCode::UNPROCESSABLE_ENTITY);
}
