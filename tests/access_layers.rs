//! Each place that checks "is this account enabled" on its own. A real session
//! of a disabled account ends before any of them runs, so the caller is set
//! directly, as if the account was disabled after the request was identified.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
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
    async fn get(&self, path: &str, account_id: i64) -> (StatusCode, Value) {
        self.send("GET", path, account_id, Value::Null).await
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        account_id: i64,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "forms.example.test")
            .header("origin", ORIGIN)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        request.extensions_mut().insert(Caller {
            account_id,
            email: format!("{account_id}@example.test"),
            is_owner: account_id == 1,
            signed_in_at: 1,
        });
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

/// Owner 1, and member 2 who opens and customizes `sales`.
async fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-layers-{:032x}",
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
            "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'1@example.test','Owner');
             INSERT INTO FW_Account(id, email, display_name) VALUES(2,'2@example.test','Member');
             INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);
             INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'1@example.test');",
        )
    })
    .unwrap();
    let info = InstanceInfo {
        name: "test".into(),
        environment: Environment::Dev,
        origin: ORIGIN.into(),
        state_dir: dir.clone(),
    };
    let h = Harness {
        app: app::build(AppState::new(info, db)),
        dir,
    };
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
    ] {
        let (status, body) = h.send("POST", "/api/designer/artifacts", 1, artifact).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = h
        .send(
            "PATCH",
            "/api/system/security/users/2",
            1,
            json!({"appAccess":[{"appName":"sales","canOpen":true,"canCustomize":true}]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h
}

fn disable(h: &Harness, account_id: i64) {
    rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute("UPDATE FW_Account SET enabled=0 WHERE id=?1", [account_id])
        .unwrap();
}

#[tokio::test]
async fn me_and_metadata_check_the_account_themselves() {
    let h = harness().await;
    let (status, before) = h.get("/api/metadata", 2).await;
    assert_eq!(status, StatusCode::OK);
    assert!(before.to_string().contains("sales"), "{before}");
    disable(&h, 2);
    let (status, body) = h.get("/api/me", 2).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let (_, body) = h.get("/api/metadata", 2).await;
    assert!(!body.to_string().contains("sales"), "{body}");
}

#[tokio::test]
async fn the_route_gate_and_the_data_policy_refuse_a_disabled_owner() {
    let h = harness().await;
    for path in ["/api/data/SALES_Customer", "/api/designer/orphans"] {
        assert_eq!(h.get(path, 1).await.0, StatusCode::OK, "{path}");
    }
    disable(&h, 1);
    // Only the route gate checks the account on this one.
    assert_eq!(
        h.get("/api/designer/orphans", 1).await.0,
        StatusCode::FORBIDDEN
    );
    // The owner sees everything, so the metadata reader must refuse by itself.
    let (_, body) = h.get("/api/metadata", 1).await;
    assert!(!body.to_string().contains("SALES_Customer"), "{body}");
    // And only the data policy on this one.
    assert_eq!(
        h.get("/api/data/SALES_Customer", 1).await.0,
        StatusCode::NOT_FOUND
    );
}
