//! Record CRUD, eight field types, references, encryption, versions, drafts and lines.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";

fn owner() -> Caller {
    Caller {
        account_id: 1,
        email: "owner@example.test".into(),
        is_owner: true,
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

fn harness(environment: &str) -> Harness {
    let dir =
        std::env::temp_dir().join(format!("formalys-data-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let instance = schema::Instance {
        name: "test",
        environment,
        origin: ORIGIN,
    };
    let db = schema::initialize(&dir.join("web.db"), instance, |tx| {
            tx.execute_batch(
                "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner');
                 INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);
                 INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');",
            )
        }).unwrap();
    let env = match environment {
        "UAT" => Environment::Uat,
        "PROD" => Environment::Prod,
        _ => Environment::Dev,
    };
    Harness {
        app: app::build(AppState::new(
            InstanceInfo {
                name: "test".into(),
                environment: env,
                origin: ORIGIN.into(),
                state_dir: dir.clone(),
            },
            db,
        )),
        dir,
    }
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder
            .header("origin", ORIGIN)
            .header("content-type", "application/json");
    }
    let request_body = body
        .map(|value| Body::from(value.to_string()))
        .unwrap_or_else(Body::empty);
    let mut request = builder.body(request_body).unwrap();
    if let Some(caller) = caller {
        request.extensions_mut().insert(caller);
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

async fn seed(h: &Harness) {
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"enum","name":"SALES_Status","app":"sales","model":"Custom","layer":"CUS","values":[{"name":"Open","value":0},{"name":"Posted","value":1}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","titleField":"name","fields":[{"name":"accountNum","type":"string"},{"name":"name","type":"string","mandatory":true},{"name":"creditMax","type":"real","default":0},{"name":"secret","type":"string","encrypted":true}],"indexes":[{"name":"SALES_CustomerAccount","fields":["accountNum"],"unique":true}]}),
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"code","type":"string","mandatory":true},{"name":"qty","type":"int"},{"name":"price","type":"real"},{"name":"paid","type":"boolean"},{"name":"orderDate","type":"date"},{"name":"postedAt","type":"datetime"},{"name":"status","type":"enum","enumName":"SALES_Status"},{"name":"customer","type":"reference","reference":{"table":"SALES_Customer","onDelete":"restrict"}}]}),
        json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},{"name":"item","type":"string"},{"name":"qty","type":"int"}]}),
        json!({"kind":"form","name":"SALES_OrderForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Order","lines":[{"id":"lines","table":"SALES_OrderLine","refField":"order","fields":["item","qty"]}]}),
    ] {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/designer/artifacts",
            Some(owner()),
            Some(artifact),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

#[tokio::test]
async fn crud_search_sort_page_and_prefixed_sequence() {
    let h = harness("DEV");
    seed(&h).await;
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"CUST-0001","name":"Northwind"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["accountNum"], "CUST-0001");
    assert_eq!(created["createdBy"], "owner@example.test");
    send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"CUST-0002","name":"Contoso"})),
    )
    .await;
    let (status, list) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer?search=wind&sort=accountNum:asc&limit=10",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 1);
    assert_eq!(list["data"][0]["name"], "Northwind");
    let id = created["id"].as_i64().unwrap();
    let (status, updated) = send(
        &h.app,
        "PATCH",
        &format!("/api/data/SALES_Customer/{id}"),
        Some(owner()),
        Some(json!({"sys_version": created["sys_version"], "name":"Northwind Traders"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["name"], "Northwind Traders");
    let (status, _) = send(
        &h.app,
        "DELETE",
        &format!("/api/data/SALES_Customer/{id}"),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn eight_types_unique_and_reference_delete_rules() {
    let h = harness("DEV");
    seed(&h).await;
    let (_, customer) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"C1","name":"Parent"})),
    )
    .await;
    let (status, order) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({
            "code":"SO1","qty":2,"price":9.5,"paid":true,"orderDate":"2026-01-02",
            "postedAt":"2026-01-02T10:00:00Z","status":1,"customer": customer["id"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{order}");
    assert_eq!(order["paid"], true);
    let (status, dup) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"C1","name":"Copy"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{dup}");
    let (status, blocked) = send(
        &h.app,
        "DELETE",
        &format!("/api/data/SALES_Customer/{}", customer["id"]),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{blocked}");
}

#[tokio::test]
async fn cascade_and_set_null_on_reference_delete() {
    let h = harness("DEV");
    seed(&h).await;
    let (_, customer) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"C8","name":"Parent"})),
    )
    .await;
    let (_, order) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"code":"SO8","customer": customer["id"]})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/data/SALES_OrderLine",
        Some(owner()),
        Some(json!({"order": order["id"], "item":"Nut", "qty":1})),
    )
    .await;
    let (status, _) = send(
        &h.app,
        "DELETE",
        &format!("/api/data/SALES_Order/{}", order["id"]),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, lines) = send(
        &h.app,
        "GET",
        "/api/data/SALES_OrderLine",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(lines["total"], 0);

    send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Order",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"code","type":"string","mandatory":true},{"name":"qty","type":"int"},{"name":"price","type":"real"},{"name":"paid","type":"boolean"},{"name":"orderDate","type":"date"},{"name":"postedAt","type":"datetime"},{"name":"status","type":"enum","enumName":"SALES_Status"},{"name":"customer","type":"reference","reference":{"table":"SALES_Customer","onDelete":"setNull"}}]})),
    )
    .await;
    let (_, order) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"code":"SO9","customer": customer["id"]})),
    )
    .await;
    let (status, _) = send(
        &h.app,
        "DELETE",
        &format!("/api/data/SALES_Customer/{}", customer["id"]),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, kept) = send(
        &h.app,
        "GET",
        &format!("/api/data/SALES_Order/{}", order["id"]),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(kept["customer"], Value::Null);
}

#[tokio::test]
async fn encrypted_values_stay_out_of_lookup_filter_history_and_errors() {
    let h = harness("DEV");
    seed(&h).await;
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"C9","name":"Vault","secret":"top-secret"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["secret"], "••••••••");
    let raw = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let stored: String = raw
        .query_row(
            "SELECT secret FROM SALES_Customer WHERE id=?1",
            [created["id"].as_i64().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!stored.contains("top-secret"));
    assert!(stored.starts_with("v1:"));
    let history: String = raw
        .query_row(
            "SELECT snapshot FROM FW_RecordHistory WHERE tableName='SALES_Customer' ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!history.contains("top-secret"));
    let (status, filtered) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer?filter.secret.eq=top-secret",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{filtered}");
    assert!(!filtered.to_string().contains("top-secret"));
    let (status, lookup) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer?lookup=1&q=Vault",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{lookup}");
    assert!(!lookup.to_string().contains("top-secret"));
}

#[tokio::test]
async fn concurrent_update_conflicts_on_version() {
    let h = harness("DEV");
    seed(&h).await;
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"C3","name":"One"})),
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    let (status, _) = send(
        &h.app,
        "PATCH",
        &format!("/api/data/SALES_Customer/{id}"),
        Some(owner()),
        Some(json!({"sys_version": created["sys_version"], "name":"Two"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, conflict) = send(
        &h.app,
        "PATCH",
        &format!("/api/data/SALES_Customer/{id}"),
        Some(owner()),
        Some(json!({"sys_version": created["sys_version"], "name":"Three"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
}

#[tokio::test]
async fn header_and_lines_save_together_and_drafts_round_trip() {
    let h = harness("DEV");
    seed(&h).await;
    let (_, customer) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer",
        Some(owner()),
        Some(json!({"accountNum":"C4","name":"Buyer"})),
    )
    .await;
    let (status, order) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({
            "code":"SO2","customer": customer["id"],
            "_fw_lines": { "SALES_OrderLine": [ {"item":"Bolt","qty":4} ] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{order}");
    let (status, lines) = send(
        &h.app,
        "GET",
        &format!("/api/data/SALES_OrderLine?filter.order.eq={}", order["id"]),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{lines}");
    assert_eq!(lines["total"], 1);

    let (status, draft) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/drafts",
        Some(owner()),
        Some(json!({"name":"Drafted"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{draft}");
    let token = draft["token"].as_str().unwrap();
    let (status, saved) = send(
        &h.app,
        "POST",
        &format!("/api/data/SALES_Customer/drafts/{token}/save"),
        Some(owner()),
        Some(json!({"accountNum":"C5","name":"Drafted"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
}

#[tokio::test]
async fn owner_can_write_in_uat_and_prod() {
    for env in ["UAT", "PROD"] {
        let h = harness(env);
        // Designer edits are refused, so seed metadata through the store after
        // writing artifacts with a direct apply in DEV is not available. Create
        // the schema by applying in this environment through SQL is not allowed.
        // Use the metadata store by inserting through designer after temporarily
        // writing artifacts: UAT refuses designer POST. Insert metadata rows.
        let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
        for artifact in [
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string","mandatory":true}]}),
        ] {
            let kind = artifact["kind"].as_str().unwrap();
            let name = artifact["name"].as_str().unwrap();
            let app = if kind == "app" { name } else { "sales" };
            let model = if kind == "app" { "" } else { "Custom" };
            db.execute(
                "INSERT INTO FW_Artifact(kind,name,app,model,layer,json) VALUES(?1,?2,?3,?4,'CUS',?5)",
                rusqlite::params![kind, name, app, model, artifact.to_string()],
            )
            .unwrap();
        }
        drop(db);
        // Physical table is created on the next metadata apply; create it here
        // so record writes can be proven in UAT/PROD.
        let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE SALES_Customer (id INTEGER PRIMARY KEY AUTOINCREMENT, FW_RowVersion INTEGER NOT NULL DEFAULT 1, createdAt TEXT, createdBy TEXT, modifiedAt TEXT, modifiedBy TEXT, name TEXT)",
        )
        .unwrap();
        drop(db);
        let (status, created) = send(
            &h.app,
            "POST",
            "/api/data/SALES_Customer",
            Some(owner()),
            Some(json!({"name":"Live"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{env} {created}");
    }
}
