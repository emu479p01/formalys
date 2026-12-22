//! A designer write reads the caller's rights inside its own transaction.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::auth::recheck::seam;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";
const TRANSFER: &str = "UPDATE FW_InstanceOwner SET account_id=2";
const DISABLE_MEMBER: &str = "UPDATE FW_Account SET enabled=0 WHERE id=2";
const UNGRANT: &str = "DELETE FROM FW_AppAccess WHERE account_id=2";

fn caller(account_id: i64, is_owner: bool) -> Caller {
    Caller {
        account_id,
        email: format!("{account_id}@example.test"),
        is_owner,
        signed_in_at: 1,
    }
}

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
    fn change_before(&self, point: &'static str, sql: &'static str) {
        seam::set(&self.dir, move |at, db| {
            if at == point {
                db.execute_batch(sql).unwrap();
            }
        });
    }

    fn count(&self, sql: &str) -> i64 {
        rusqlite::Connection::open(self.dir.join("web.db"))
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        who: Caller,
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
        request.extensions_mut().insert(who);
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

fn table(name: &str) -> Value {
    json!({"kind":"table","name":name,"app":"sales","model":"Custom","layer":"CUS",
        "fields":[{"name":"n","type":"string"}]})
}

/// Owner 1, and member 2 who customizes the app `sales`.
async fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-recheck-{:032x}",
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
        table("SALES_Kept"),
    ] {
        let (status, body) = h
            .send("POST", "/api/designer/artifacts", caller(1, true), artifact)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = h
        .send(
            "PATCH",
            "/api/system/security/users/2",
            caller(1, true),
            json!({"appAccess":[{"appName":"sales","canOpen":true,"canCustomize":true}]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h
}

const ARTIFACTS: &str = "SELECT count(*) FROM FW_Artifact";

#[tokio::test]
async fn designer_writes_read_the_rights_again_in_their_transaction() {
    for (label, who, sql) in [
        ("owner moved", caller(1, true), TRANSFER),
        ("member disabled", caller(2, false), DISABLE_MEMBER),
        ("grant removed", caller(2, false), UNGRANT),
    ] {
        for (method, path, body) in [
            ("POST", "/api/designer/artifacts", table("SALES_New")),
            (
                "PUT",
                "/api/designer/artifacts/table/SALES_New",
                table("SALES_New"),
            ),
            (
                "DELETE",
                "/api/designer/artifacts/table/SALES_Kept",
                json!({}),
            ),
        ] {
            let h = harness().await;
            let before = h.count(ARTIFACTS);
            h.change_before("designer", sql);
            let (status, reply) = h.send(method, path, who.clone(), body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{label} {method}: {reply}");
            assert_eq!(h.count(ARTIFACTS), before, "{label} {method}");
        }
    }
}

#[tokio::test]
async fn applying_a_preview_reads_the_rights_again() {
    for (label, sql) in [("disabled", DISABLE_MEMBER), ("grant removed", UNGRANT)] {
        let h = harness().await;
        let (_, snapshot) = {
            let mut request = Request::builder()
                .uri("/api/designer/snapshot")
                .header("host", "forms.example.test")
                .body(Body::empty())
                .unwrap();
            request.extensions_mut().insert(caller(2, false));
            let response = h.app.clone().oneshot(request).await.unwrap();
            let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
                .await
                .unwrap();
            ((), serde_json::from_slice::<Value>(&bytes).unwrap())
        };
        let change = json!({"version":1,"baseRevision":snapshot["revision"],"source":"designer",
            "operations":[{"op":"upsert","kind":"table","name":"SALES_New","artifact":table("SALES_New")}]});
        let (status, preview) = h
            .send(
                "POST",
                "/api/designer/change-sets/validate",
                caller(2, false),
                change,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{preview}");
        let before = h.count(ARTIFACTS);
        h.change_before("designer", sql);
        let (status, reply) = h
            .send(
                "POST",
                "/api/designer/change-sets/apply",
                caller(2, false),
                json!({"previewId":preview["previewId"],"confirmation":true}),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{label}: {reply}");
        assert_eq!(h.count(ARTIFACTS), before, "{label}");
    }
}

#[tokio::test]
async fn purge_and_reload_read_the_owner_again() {
    for point in ["purge", "reload"] {
        let h = harness().await;
        let (status, _) = h
            .send(
                "DELETE",
                "/api/designer/artifacts/table/SALES_Kept",
                caller(1, true),
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        h.change_before(point, TRANSFER);
        let path = if point == "purge" {
            "/api/designer/orphans/SALES_Kept/purge"
        } else {
            "/api/designer/reload"
        };
        let (status, reply) = h
            .send(
                "POST",
                path,
                caller(1, true),
                json!({"confirmation":"SALES_Kept"}),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{point}: {reply}");
        assert_eq!(h.count("SELECT count(*) FROM FW_OrphanTable"), 1, "{point}");
    }
}

#[tokio::test]
async fn every_owner_read_leaves_an_audit_row() {
    let h = harness().await;
    let report = json!({"artifact":{"kind":"report","name":"SALES_R","app":"sales","model":"Custom",
        "layer":"CUS","dataSource":"SALES_Kept","bands":[{"kind":"detail","height":10,"elements":[]}]}});
    for (method, path, body, rows) in [
        (
            "GET",
            "/api/designer/orphans",
            json!({}),
            "SELECT count(*) FROM FW_Audit WHERE account_id=1 AND operation='metadata.orphans' AND outcome='success'",
        ),
        (
            "POST",
            "/api/designer/reports/validate",
            report,
            "SELECT count(*) FROM FW_Audit WHERE account_id=1 AND operation='metadata.report.validate' AND outcome='success'",
        ),
        (
            "GET",
            "/api/system/sign-in-policy",
            json!({}),
            "SELECT count(*) FROM FW_AuthAudit WHERE account_id=1 AND operation='signin.read' AND outcome='success'",
        ),
    ] {
        assert_eq!(h.count(rows), 0, "{path}");
        let (status, reply) = h.send(method, path, caller(1, true), body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {reply}");
        assert_eq!(h.count(rows), 1, "{path}");
    }
}
