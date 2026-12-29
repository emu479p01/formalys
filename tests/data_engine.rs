//! P4 coverage: copyFields, lookup filters, savepoints, existsBeyond, booleans,
//! indexes, aliases, encryption migration, limits and instance isolation.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::data::{
    Engine, FieldEncryption, ListQuery, OwnerOnlyGrants, ensure_installed, nested, parse_list_query,
};
use formalys::http::{app, state::*};
use formalys::meta::store_for;
use formalys::schema;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::HashMap;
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

fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-engine-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let db = schema::initialize(
        &dir.join("web.db"),
        schema::Instance {
            name: "test",
            environment: "DEV",
            origin: ORIGIN,
        },
        |tx| {
            tx.execute_batch(
                "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner');
                 INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);
                 INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');",
            )
        },
    )
    .unwrap();
    Harness {
        app: app::build(AppState::new(
            InstanceInfo {
                name: "test".into(),
                environment: Environment::Dev,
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
    let mut request = builder
        .body(
            body.map(|value| Body::from(value.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap();
    request.extensions_mut().insert(owner());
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

async fn seed_base(h: &Harness) {
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","titleField":"name","fields":[{"name":"name","type":"string","mandatory":true},{"name":"price","type":"real"},{"name":"category","type":"string"},{"name":"active","type":"boolean"}]}),
        json!({"kind":"table","name":"SALES_Line","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"item","type":"reference","reference":{"table":"SALES_Item","copyFields":[{"from":"price","to":"price"}],"filters":[{"field":"active","operator":"eq","value":true},{"field":"category","operator":"eq","value":{"source":"record","field":"category"}}]}},{"name":"category","type":"string"},{"name":"price","type":"real"},{"name":"qty","type":"int"}]}),
        json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"label","type":"string"},{"name":"paid","type":"boolean"},{"name":"secret","type":"string","encrypted":true}],"indexes":[{"name":"SALES_FlagLabel","fields":["label"]}]}),
    ] {
        let (status, body) = send(&h.app, "POST", "/api/designer/artifacts", Some(artifact)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

fn open_engine(dir: &std::path::Path) -> (Connection, formalys::meta::Registry, FieldEncryption) {
    ensure_installed(dir);
    let db = Connection::open(dir.join("web.db")).unwrap();
    let registry = store_for(dir).rebuild(&db).unwrap();
    let crypto = FieldEncryption::open(dir, None).unwrap();
    (db, (*registry).clone(), crypto)
}

#[tokio::test]
async fn copy_fields_and_lookup_filters_are_enforced_on_write() {
    let h = harness();
    seed_base(&h).await;
    let (_, item) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"name":"Bolt","price":4.5,"category":"Hardware","active":true})),
    )
    .await;
    let (status, line) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Line",
        Some(json!({"item": item["id"], "category":"Hardware", "qty": 2})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{line}");
    assert_eq!(line["price"], 4.5);

    let (_, other) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"name":"Idle","price":1.0,"category":"Hardware","active":false})),
    )
    .await;
    let (status, rejected) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Line",
        Some(json!({"item": other["id"], "category":"Hardware", "qty": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{rejected}");

    let (status, mismatch) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Line",
        Some(json!({"item": item["id"], "category":"Office", "qty": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{mismatch}");
}

#[tokio::test]
async fn unknown_and_mandatory_fields_are_rejected() {
    let h = harness();
    seed_base(&h).await;
    let (status, unknown) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"name":"X","nope":1})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{unknown}");
    let (status, missing) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"price":1})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{missing}");
}

#[tokio::test]
async fn unset_booleans_store_false_and_aliases_are_protected() {
    let h = harness();
    seed_base(&h).await;
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Flag",
        Some(json!({"label":"unset","sys_createdBy":"forged"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["paid"], false);
    assert_eq!(created["createdBy"], "owner@example.test");
    assert_eq!(created["sys_createdBy"], "owner@example.test");
    let raw = Connection::open(h.dir.join("web.db")).unwrap();
    let stored: i64 = raw
        .query_row(
            "SELECT paid FROM SALES_Flag WHERE id=?1",
            [created["id"].as_i64().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, 0);
    let columns: Vec<String> = raw
        .prepare("PRAGMA table_info(SALES_Flag)")
        .unwrap()
        .query_map([], |row| row.get(1))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(!columns.iter().any(|name| name.starts_with("sys_")));
    let (status, list) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Flag?filter.sys_createdBy.eq=owner@example.test",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 1);
}

#[tokio::test]
async fn negative_limit_returns_no_rows() {
    let h = harness();
    seed_base(&h).await;
    send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"name":"A","active":true})),
    )
    .await;
    let (status, list) = send(&h.app, "GET", "/api/data/SALES_Item?limit=-1", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["data"].as_array().unwrap().len(), 0);
    assert_eq!(list["total"], 1);
}

#[tokio::test]
async fn nested_savepoints_roll_back_only_the_inner_unit() {
    let h = harness();
    seed_base(&h).await;
    let (db, registry, crypto) = open_engine(&h.dir);
    let grants = OwnerOnlyGrants;
    let policy = formalys::data::DataPolicy {
        environment: Environment::Dev,
        owner: true,
        account_id: 1,
        email: "owner@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &grants,
    };
    nested(&db, |conn| {
        let engine = Engine::new(conn, &registry, &policy, &crypto);
        engine.create("SALES_Item", &json!({"name":"Outer","active":true}))?;
        let inner: Result<(), formalys::data::DataError> = nested(conn, |inner| {
            let engine = Engine::new(inner, &registry, &policy, &crypto);
            engine.create("SALES_Item", &json!({"name":"Inner","active":true}))?;
            Err(formalys::data::DataError::Invalid("inner boom".into()))
        });
        assert!(inner.is_err());
        Ok(())
    })
    .unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM SALES_Item", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn denied_data_request_rolls_back_writes_and_keeps_the_audit() {
    let h = harness();
    seed_base(&h).await;
    let (db, _, _) = open_engine(&h.dir);
    let result: Result<(), formalys::data::DataError> = nested(&db, |conn| {
        conn.execute("INSERT INTO SALES_Item(name) VALUES ('Partial')", [])
            .unwrap();
        formalys::access::record_audit(
            conn,
            Some(1),
            formalys::access::ActorVia::Session,
            "",
            "data.update:SALES_Item",
            "denied",
        )
        .unwrap();
        Err(formalys::data::DataError::Forbidden)
    });
    assert!(matches!(result, Err(formalys::data::DataError::Forbidden)));
    assert_eq!(
        db.query_row("SELECT count(*) FROM SALES_Item", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(db.query_row("SELECT count(*) FROM FW_Audit WHERE operation='data.update:SALES_Item' AND outcome='denied'", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
}

#[tokio::test]
async fn exists_beyond_honours_filters_limits_and_row_scope() {
    let h = harness();
    seed_base(&h).await;
    for name in ["a1", "a2", "a3", "b1", "b2"] {
        send(
            &h.app,
            "POST",
            "/api/data/SALES_Item",
            Some(json!({"name": name, "category": if name.starts_with('a') { "A" } else { "B" }, "active": true})),
        )
        .await;
    }
    let (db, registry, crypto) = open_engine(&h.dir);
    let grants = OwnerOnlyGrants;
    let policy = formalys::data::DataPolicy {
        environment: Environment::Dev,
        owner: true,
        account_id: 1,
        email: "owner@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &grants,
    };
    let engine = Engine::new(&db, &registry, &policy, &crypto);
    let query = ListQuery {
        limit: 2,
        offset: 1,
        sort: Some("name:desc".into()),
        ..ListQuery::default()
    };
    assert!(engine.exists_beyond("SALES_Item", &query, 0.0).unwrap());
    assert!(engine.exists_beyond("SALES_Item", &query, 4.0).unwrap());
    assert!(!engine.exists_beyond("SALES_Item", &query, 5.0).unwrap());
    assert!(engine.exists_beyond("SALES_Item", &query, -3.0).unwrap());
    assert!(
        engine
            .exists_beyond("SALES_Item", &query, f64::NAN)
            .unwrap()
    );
    let mut filtered = ListQuery::default();
    filtered
        .filters
        .push(("category".into(), "eq".into(), "B".into()));
    assert!(engine.exists_beyond("SALES_Item", &filtered, 1.0).unwrap());
    assert!(!engine.exists_beyond("SALES_Item", &filtered, 2.0).unwrap());
    let (rows, _) = engine.list("SALES_Item", &query).unwrap();
    assert_eq!(rows.len(), 2);

    struct Scoped;
    impl formalys::data::Grants for Scoped {
        fn app_grant(
            &self,
            _db: &Connection,
            _account_id: i64,
            _app: &str,
        ) -> formalys::access::AppGrant {
            formalys::access::AppGrant {
                open: true,
                customize: false,
            }
        }
        fn object_privilege(
            &self,
            _db: &Connection,
            _account_id: i64,
            _table: &str,
            _op: formalys::data::DataOp,
        ) -> bool {
            true
        }
        fn row_scope(
            &self,
            _db: &Connection,
            _account_id: i64,
            table: &str,
        ) -> Option<(String, String)> {
            (table == "SALES_Item").then(|| ("category".into(), "A".into()))
        }
    }
    let scoped = Scoped;
    let member = formalys::data::DataPolicy {
        environment: Environment::Dev,
        owner: false,
        account_id: 2,
        email: "member@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &scoped,
    };
    let engine = Engine::new(&db, &registry, &member, &crypto);
    assert!(
        engine
            .exists_beyond("SALES_Item", &ListQuery::default(), 2.0)
            .unwrap()
    );
    assert!(
        !engine
            .exists_beyond("SALES_Item", &ListQuery::default(), 3.0)
            .unwrap()
    );
}

#[tokio::test]
async fn encryption_migrates_both_ways_and_rolls_back_on_failure() {
    let h = harness();
    seed_base(&h).await;
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Flag",
        Some(json!({"label":"vault","secret":"legacy-value"})),
    )
    .await;
    let (status, _) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Flag",
        Some(json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"label","type":"string"},{"name":"paid","type":"boolean"},{"name":"secret","type":"string"}],"indexes":[{"name":"SALES_FlagLabel","fields":["label"]}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let raw = Connection::open(h.dir.join("web.db")).unwrap();
    let plain: String = raw
        .query_row("SELECT secret FROM SALES_Flag", [], |row| row.get(0))
        .unwrap();
    assert_eq!(plain, "legacy-value");
    let (status, _) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Flag",
        Some(json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"label","type":"string"},{"name":"paid","type":"boolean"},{"name":"secret","type":"string","encrypted":true}],"indexes":[{"name":"SALES_FlagLabel","fields":["label"]}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let encrypted: String = raw
        .query_row("SELECT secret FROM SALES_Flag", [], |row| row.get(0))
        .unwrap();
    assert!(encrypted.starts_with("v1:"));
    let corrupted = "v1:AAAAAAAAAAAAAAAA:AAAAAAAAAAAAAAAAAAAAAA==:YnJva2Vu";
    raw.execute("UPDATE SALES_Flag SET secret=?1", [corrupted])
        .unwrap();
    let (status, failed) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Flag",
        Some(json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"label","type":"string"},{"name":"paid","type":"boolean"},{"name":"secret","type":"string"}],"indexes":[{"name":"SALES_FlagLabel","fields":["label"]}]})),
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{failed}");
    let kept: String = raw
        .query_row("SELECT secret FROM SALES_Flag", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, corrupted);
    let _ = created;
}

#[tokio::test]
async fn additive_resync_index_cleanup_and_unowned_index_protection() {
    let h = harness();
    seed_base(&h).await;
    let raw = Connection::open(h.dir.join("web.db")).unwrap();
    raw.execute_batch("CREATE INDEX SALES_Flag_Custom ON SALES_Flag(paid)")
        .unwrap();
    let (status, _) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Flag",
        Some(json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"label","type":"string"},{"name":"paid","type":"boolean"},{"name":"secret","type":"string","encrypted":true},{"name":"note","type":"string"}],"indexes":[]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let indexes: Vec<String> = raw
        .prepare("SELECT name FROM sqlite_schema WHERE type='index' AND tbl_name='SALES_Flag'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(indexes.iter().any(|name| name == "SALES_Flag_Custom"));
    assert!(
        !indexes
            .iter()
            .any(|name| name == "SALES_Flag_SALES_FlagLabel")
    );
    let columns: Vec<String> = raw
        .prepare("PRAGMA table_info(SALES_Flag)")
        .unwrap()
        .query_map([], |row| row.get(1))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(columns.iter().any(|name| name == "note"));

    raw.execute_batch(
        "CREATE INDEX SALES_Flag_SALES_FlagLabel ON SALES_Flag(label COLLATE NOCASE)",
    )
    .unwrap();
    let (status, refused) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/table/SALES_Flag",
        Some(json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"label","type":"string"},{"name":"paid","type":"boolean"},{"name":"secret","type":"string","encrypted":true},{"name":"note","type":"string"}],"indexes":[{"name":"SALES_FlagLabel","fields":["label"]}]})),
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{refused}");
}

#[tokio::test]
async fn two_instances_do_not_share_records() {
    let a = harness();
    let b = harness();
    seed_base(&a).await;
    seed_base(&b).await;
    send(
        &a.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"name":"OnlyA","active":true})),
    )
    .await;
    let (_, list_a) = send(&a.app, "GET", "/api/data/SALES_Item", None).await;
    let (_, list_b) = send(&b.app, "GET", "/api/data/SALES_Item", None).await;
    assert_eq!(list_a["total"], 1);
    assert_eq!(list_b["total"], 0);
}

#[tokio::test]
async fn saved_filters_stay_on_the_formalys_route() {
    let h = harness();
    seed_base(&h).await;
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item/filters",
        Some(json!({"name":"mine","query":{"search":"A"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, list) = send(&h.app, "GET", "/api/data/SALES_Item/filters", None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["filters"][0]["name"], "mine");
}

#[test]
fn parse_list_query_clamps_negative_limits() {
    let mut params = HashMap::new();
    params.insert("limit".into(), "-4".into());
    params.insert("offset".into(), "-2".into());
    let query = parse_list_query(&params).unwrap();
    assert_eq!(query.limit, 0);
    assert_eq!(query.offset, 0);
}

#[tokio::test]
async fn lookup_ids_batches_labels_and_validates_input() {
    let h = harness();
    seed_base(&h).await;
    let (_, a) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"name":"Alpha","active":true})),
    )
    .await;
    let (_, b) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"name":"Beta","active":true})),
    )
    .await;
    let (_, _c) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"name":"Gamma","active":true})),
    )
    .await;
    let id_a = a["id"].as_i64().unwrap();
    let id_b = b["id"].as_i64().unwrap();

    // Batch lookup returns requested existing IDs, omits missing ones
    let (status, resp) = send(
        &h.app,
        "GET",
        &format!("/api/data/SALES_Item?lookup=1&ids={id_a},{id_b},99999"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp}");
    let rows = resp["data"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{resp}");
    assert_eq!(rows[0]["id"], id_a);
    assert_eq!(rows[0]["display"], "Alpha");
    assert_eq!(rows[1]["id"], id_b);
    assert_eq!(rows[1]["display"], "Beta");

    // Empty ids returns empty array
    let (status, empty) = send(&h.app, "GET", "/api/data/SALES_Item?lookup=1&ids=", None).await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["data"].as_array().unwrap().len(), 0);

    // Non-whole / negative / non-numeric ids return 422
    for bad in ["abc", "1,abc", "1.5", "-1", "0", "1,,2"] {
        let (status, err) = send(
            &h.app,
            "GET",
            &format!("/api/data/SALES_Item?lookup=1&ids={bad}"),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "ids={bad} got {status}: {err}"
        );
    }

    // Over 200 ids returns 422
    let too_many = (1..=201)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let (status, err) = send(
        &h.app,
        "GET",
        &format!("/api/data/SALES_Item?lookup=1&ids={too_many}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{err}");

    // Exactly 200 ids is accepted
    let exactly_200 = (1..=200)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let (status, ok200) = send(
        &h.app,
        "GET",
        &format!("/api/data/SALES_Item?lookup=1&ids={exactly_200}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ok200}");
    assert_eq!(ok200["data"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn lookup_ids_never_leaks_encrypted_fields() {
    let h = harness();
    seed_base(&h).await;
    let (status, created_tbl) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(json!({
            "kind": "table",
            "name": "SALES_SecretOnly",
            "app": "sales",
            "model": "Custom",
            "layer": "CUS",
            "fields": [
                {"name": "secret", "type": "string", "encrypted": true}
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created_tbl}");
    let (status, row) = send(
        &h.app,
        "POST",
        "/api/data/SALES_SecretOnly",
        Some(json!({"secret": "top-secret-value"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    let id = row["id"].as_i64().unwrap();
    let (status, resp) = send(
        &h.app,
        "GET",
        &format!("/api/data/SALES_SecretOnly?lookup=1&ids={id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resp}");
    let text = resp.to_string();
    assert!(!text.contains("top-secret-value"), "leaked secret: {text}");
    assert_eq!(resp["data"][0]["id"], id);
    assert_eq!(resp["data"][0]["display"], "");
}

#[tokio::test]
async fn lookup_ids_enforces_row_scope() {
    use formalys::data::{DataOp, DataPolicy, open_crypto};
    struct ScopedGrants;
    impl formalys::data::Grants for ScopedGrants {
        fn app_grant(
            &self,
            _db: &Connection,
            _account_id: i64,
            _app: &str,
        ) -> formalys::access::AppGrant {
            formalys::access::AppGrant {
                open: true,
                customize: false,
            }
        }
        fn object_privilege(
            &self,
            _db: &Connection,
            _account_id: i64,
            _table: &str,
            _op: DataOp,
        ) -> bool {
            true
        }
        fn row_scope(
            &self,
            _db: &Connection,
            _account_id: i64,
            _table: &str,
        ) -> Option<(String, String)> {
            Some(("category".into(), "A".into()))
        }
    }

    let h = harness();
    seed_base(&h).await;
    let (_, r1) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"name":"Allowed","category":"A","active":true})),
    )
    .await;
    let (_, r2) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(json!({"name":"Hidden","category":"B","active":true})),
    )
    .await;
    let id1 = r1["id"].as_i64().unwrap();
    let id2 = r2["id"].as_i64().unwrap();

    let mut db = Connection::open(h.dir.join("web.db")).unwrap();
    let tx = db.transaction().unwrap();
    let registry = formalys::data::live_registry(&h.dir, &tx).unwrap();
    let crypto = open_crypto(&h.dir, &tx).unwrap();
    let scoped_grants = ScopedGrants;
    let scoped_policy = DataPolicy {
        environment: Environment::Dev,
        owner: false,
        account_id: 2,
        email: "member@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &scoped_grants,
    };
    let scoped_engine = Engine::new(&tx, &registry, &scoped_policy, &crypto);
    let mut params = HashMap::new();
    params.insert("lookup".into(), "1".into());
    params.insert("ids".into(), format!("{id1},{id2}"));
    let resp = scoped_engine.list_response("SALES_Item", &params).unwrap();
    let rows = resp["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{resp}");
    assert_eq!(rows[0]["id"], id1);
    assert_eq!(rows[0]["display"], "Allowed");
}

/// A script that sets a read-only field stays inside the caller's row scope.
#[tokio::test]
async fn a_script_insert_outside_the_row_scope_is_refused() {
    use formalys::data::{DataOp, DataPolicy, open_crypto};
    struct LogScope;
    impl formalys::data::Grants for LogScope {
        fn app_grant(&self, _: &Connection, _: i64, _: &str) -> formalys::access::AppGrant {
            formalys::access::AppGrant {
                open: true,
                customize: false,
            }
        }
        fn object_privilege(&self, _: &Connection, _: i64, _: &str, _: DataOp) -> bool {
            true
        }
        fn row_scope(&self, _: &Connection, _: i64, table: &str) -> Option<(String, String)> {
            (table == "SALES_Log").then(|| ("area".into(), "A".into()))
        }
    }

    let h = harness();
    seed_base(&h).await;
    for artifact in [
        json!({"kind":"table","name":"SALES_Log","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"area","type":"string","readOnly":true}]}),
        json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Custom","layer":"CUS","code":"kernel.events.on('SALES_Item', 'onInserted', (e) => { e.ctx.newRecord('SALES_Log', { area: e.record.get('category') }).insert(); });"}),
    ] {
        let (status, body) = send(&h.app, "POST", "/api/designer/artifacts", Some(artifact)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    let mut db = Connection::open(h.dir.join("web.db")).unwrap();
    let tx = db.transaction().unwrap();
    let registry = formalys::data::live_registry(&h.dir, &tx).unwrap();
    let crypto = open_crypto(&h.dir, &tx).unwrap();
    let grants = LogScope;
    let policy = DataPolicy {
        environment: Environment::Dev,
        owner: false,
        account_id: 2,
        email: "member@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &grants,
    };
    let engine = Engine::new(&tx, &registry, &policy, &crypto);
    engine
        .create("SALES_Item", &json!({"name":"in","category":"A"}))
        .unwrap();
    let refused = engine.create("SALES_Item", &json!({"name":"out","category":"B"}));
    assert!(refused.is_err(), "{refused:?}");
}
