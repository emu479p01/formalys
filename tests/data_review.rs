//! P4 review corrections: authorization, keys, drafts, filters and API parity.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::data::{
    DataOp, DataPolicy, Engine, FieldEncryption, Grants, OwnerOnlyGrants, nested,
};
use formalys::http::{app, state::*};
use formalys::meta::store_for;
use formalys::schema;
use rusqlite::Connection;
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

fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-review-{:032x}",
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
    let mut request = builder
        .body(
            body.map(|value| Body::from(value.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap();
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

async fn seed(h: &Harness, artifacts: &[Value]) {
    for artifact in artifacts {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/designer/artifacts",
            Some(owner()),
            Some(artifact.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

struct TableGrant {
    table: &'static str,
    delete: bool,
    update: bool,
}

impl Grants for TableGrant {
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
        table: &str,
        op: DataOp,
    ) -> bool {
        if table != self.table {
            return false;
        }
        match op {
            DataOp::Delete => self.delete,
            DataOp::Update => self.update,
            DataOp::Read | DataOp::Create => true,
        }
    }
}

#[tokio::test]
async fn finding1_cascade_and_set_null_require_child_permission() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Parent","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
            json!({"kind":"table","name":"SALES_Child","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"parent","type":"reference","reference":{"table":"SALES_Parent","onDelete":"cascade"}}]}),
        ],
    )
    .await;
    let (_, parent) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Parent",
        Some(owner()),
        Some(json!({"name":"P"})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/data/SALES_Child",
        Some(owner()),
        Some(json!({"parent": parent["id"]})),
    )
    .await;
    formalys::data::ensure_installed(&h.dir);
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    let registry = store_for(&h.dir).rebuild(&db).unwrap();
    let crypto = FieldEncryption::open(&h.dir, Some(&db)).unwrap();
    let grants = TableGrant {
        table: "SALES_Parent",
        delete: true,
        update: false,
    };
    let policy = DataPolicy {
        environment: Environment::Dev,
        owner: false,
        account_id: 2,
        email: "member@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &grants,
    };
    nested(&db, |conn| {
        Engine::new(conn, &registry, &policy, &crypto)
            .delete("SALES_Parent", parent["id"].as_i64().unwrap())
    })
    .expect_err("cascade must check child delete");
    let remaining: i64 = db
        .query_row("SELECT count(*) FROM SALES_Child", [], |row| row.get(0))
        .unwrap();
    assert_eq!(remaining, 1);
}

#[tokio::test]
async fn finding1_set_null_requires_child_update() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Parent","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
            json!({"kind":"table","name":"SALES_Child","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"parent","type":"reference","reference":{"table":"SALES_Parent","onDelete":"setNull"}}]}),
        ],
    )
    .await;
    let (_, parent) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Parent",
        Some(owner()),
        Some(json!({"name":"P"})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/data/SALES_Child",
        Some(owner()),
        Some(json!({"parent": parent["id"]})),
    )
    .await;
    formalys::data::ensure_installed(&h.dir);
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    let registry = store_for(&h.dir).rebuild(&db).unwrap();
    let crypto = FieldEncryption::open(&h.dir, Some(&db)).unwrap();
    let grants = TableGrant {
        table: "SALES_Parent",
        delete: true,
        update: false,
    };
    let policy = DataPolicy {
        environment: Environment::Dev,
        owner: false,
        account_id: 2,
        email: "member@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &grants,
    };
    nested(&db, |conn| {
        Engine::new(conn, &registry, &policy, &crypto)
            .delete("SALES_Parent", parent["id"].as_i64().unwrap())
    })
    .expect_err("setNull must check child update");
    let kept: Option<i64> = db
        .query_row("SELECT parent FROM SALES_Child", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, parent["id"].as_i64());
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Child",
        Some(owner()),
        Some(json!({"parent": parent["id"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &h.app,
        "DELETE",
        &format!("/api/data/SALES_Parent/{}", parent["id"]),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let audits: i64 = db.query_row(
        "SELECT count(*) FROM FW_Audit WHERE account_id=1 AND operation='data.update:SALES_Child' AND outcome='success'",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(audits, 2);
}

#[tokio::test]
async fn finding2_missing_key_does_not_create_a_replacement() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"secret","type":"string","encrypted":true}]}),
        ],
    )
    .await;
    let key = h.dir.join("field-encryption.key");
    assert!(key.exists());
    std::fs::remove_file(&key).unwrap();
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Flag",
        Some(owner()),
        Some(json!({"secret":"x"})),
    )
    .await;
    assert_ne!(status, StatusCode::CREATED, "{body}");
    assert!(!key.exists());
    assert!(body.to_string().contains("field-encryption.key"));
    assert!(!body.to_string().contains("secret-bytes"));
}

#[tokio::test]
async fn finding3_save_lines_cannot_touch_another_header() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"code","type":"string"}]}),
            json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},{"name":"item","type":"string"}]}),
        ],
    )
    .await;
    let (_, first) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"code":"A","_fw_lines":{"SALES_OrderLine":[{"item":"one"}]}})),
    )
    .await;
    let (_, second) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"code":"B","_fw_lines":{"SALES_OrderLine":[{"item":"two"}]}})),
    )
    .await;
    let (_, lines) = send(
        &h.app,
        "GET",
        &format!("/api/data/SALES_OrderLine?filter.order.eq={}", second["id"]),
        Some(owner()),
        None,
    )
    .await;
    let line_id = lines["data"][0]["id"].clone();
    let (status, body) = send(
        &h.app,
        "PATCH",
        &format!("/api/data/SALES_Order/{}", first["id"]),
        Some(owner()),
        Some(json!({"sys_version": first["sys_version"], "_fw_lines":{"SALES_OrderLine":[{"id": line_id, "_delete": true}]}})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (_, kept) = send(
        &h.app,
        "GET",
        &format!("/api/data/SALES_OrderLine?filter.order.eq={}", second["id"]),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(kept["total"], 1);
}

#[tokio::test]
async fn finding4_readonly_and_allow_edit_are_enforced() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Doc","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"code","type":"string","readOnly":true},{"name":"note","type":"string","allowEdit":false},{"name":"title","type":"string","allowEditOnCreate":false}]}),
        ],
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Doc",
        Some(owner()),
        Some(json!({"code":"FORGED"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Doc",
        Some(owner()),
        Some(json!({"title":"Nope"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn finding5_saved_filters_reject_encrypted_fields() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"secret","type":"string","encrypted":true}]}),
        ],
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Flag/filters",
        Some(owner()),
        Some(json!({"name":"leak","query":{"filter.secret.eq":"top-secret"}})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(!body.to_string().contains("top-secret"));
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Flag/filters",
        Some(owner()),
        Some(json!({"name":"bad","query":"filter.secret.eq=top-secret"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn finding6_drafts_are_account_scoped_and_keep_secrets() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"label","type":"string"},{"name":"secret","type":"string","encrypted":true}]}),
            json!({"kind":"privilege","name":"SALES_Create","app":"sales","model":"Custom","tablePermissions":[{"table":"SALES_Flag","create":true}]}),
            json!({"kind":"role","name":"SALES_Writer","app":"sales","model":"Custom","privileges":["SALES_Create"]}),

        ],
    )
    .await;
    let (status, draft) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Flag/drafts",
        Some(owner()),
        Some(json!({"label":"A","secret":"keep-me"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{draft}");
    assert!(draft["expiresAt"].as_str().unwrap().contains('T'));
    let token = draft["token"].as_str().unwrap();
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    db.execute_batch(
        "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member');
         INSERT INTO FW_AppAccess(account_id, app, can_open, can_customize) VALUES(2,'sales',1,0);
         INSERT INTO FW_UserRole(account_id, role) VALUES(2,'SALES_Writer');",
    )
    .unwrap();
    let (status, denied) = send(
        &h.app,
        "POST",
        &format!("/api/data/SALES_Flag/drafts/{token}/save"),
        Some(member()),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{denied}");
    let (status, saved) = send(
        &h.app,
        "POST",
        &format!("/api/data/SALES_Flag/drafts/{token}/save"),
        Some(owner()),
        Some(json!({"secret":"••••••••"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    let raw = Connection::open(h.dir.join("web.db")).unwrap();
    let stored: String = raw
        .query_row("SELECT secret FROM SALES_Flag", [], |row| row.get(0))
        .unwrap();
    let crypto = FieldEncryption::open(&h.dir, Some(&raw)).unwrap();
    assert_eq!(crypto.decrypt(&stored).unwrap(), "keep-me");
}

#[tokio::test]
async fn finding8_like_escape_matches_literal_percent() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        ],
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(owner()),
        Some(json!({"name":"100%"})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(owner()),
        Some(json!({"name":"100x"})),
    )
    .await;
    let (status, list) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Item?filter.name.contains=100%25",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 1);
    assert_eq!(list["data"][0]["name"], "100%");
}

#[tokio::test]
async fn finding9_envelope_plaintext_is_encrypted_and_mask_is_rejected_on_create() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"secret","type":"string","encrypted":true}]}),
        ],
    )
    .await;
    let fake = "v1:AAAAAAAAAAAAAAAA:AAAAAAAAAAAAAAAAAAAAAA==:YnJva2Vu";
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Flag",
        Some(owner()),
        Some(json!({"secret": fake})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, got) = send(
        &h.app,
        "GET",
        &format!("/api/data/SALES_Flag/{}", created["id"]),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (status, masked) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Flag",
        Some(owner()),
        Some(json!({"secret":"••••••••"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{masked}");
}

#[tokio::test]
async fn finding11_rejects_invalid_values_and_counts_characters() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string","maxLength":2},{"name":"qty","type":"real"},{"name":"paid","type":"boolean"},{"name":"day","type":"date"}]}),
        ],
    )
    .await;
    let (status, thai) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(owner()),
        Some(json!({"name":"กข"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{thai}");
    for body in [
        json!({"qty":"NaN"}),
        json!({"paid":"true"}),
        json!({"day":"not-a-date"}),
        json!({"name": 12}),
    ] {
        let (status, err) = send(
            &h.app,
            "POST",
            "/api/data/SALES_Item",
            Some(owner()),
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{err}");
    }
}

#[tokio::test]
async fn finding12_user_fields_named_version_and_lines_are_allowed() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"version","type":"string"},{"name":"lines","type":"string"}]}),
        ],
    )
    .await;
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(owner()),
        Some(json!({"version":"v1","lines":"keep"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["version"], "v1");
    assert_eq!(created["lines"], "keep");
    assert_eq!(created["sys_version"], 1);
}

#[tokio::test]
async fn finding14_non_numeric_id_is_json_not_found() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        ],
    )
    .await;
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Item/abc",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], "not_found");
}

#[tokio::test]
async fn finding7_orphan_reattach_refuses_changed_column_types() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"qty","type":"string"}]}),
        ],
    )
    .await;
    let (status, _) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/table/SALES_Item",
        Some(owner()),
        None,
    )
    .await;
    assert!(
        status == StatusCode::OK || status == StatusCode::NO_CONTENT,
        "{status}"
    );
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"qty","type":"int"}]})),
    )
    .await;
    // The orphan still holds rows of another shape: a conflict that names the
    // table, the reason and the fix, not an internal error.
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "orphan", "{body}");
    let message = body["error"].as_str().unwrap_or_default();
    assert!(message.contains("SALES_Item"), "{body}");
    assert!(message.contains("purge the orphan first"), "{body}");
}

#[tokio::test]
async fn finding7_orphan_reattach_refuses_changed_encryption() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"secret","type":"string","encrypted":true}]}),
        ],
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(owner()),
        Some(json!({"secret":"keep"})),
    )
    .await;
    let (status, _) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/table/SALES_Item",
        Some(owner()),
        None,
    )
    .await;
    assert!(
        status == StatusCode::OK || status == StatusCode::NO_CONTENT,
        "{status}"
    );
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"secret","type":"string"}]})),
    )
    .await;
    // The orphan still holds rows of another shape: a conflict that names the
    // table, the reason and the fix, not an internal error.
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "orphan", "{body}");
    let message = body["error"].as_str().unwrap_or_default();
    assert!(message.contains("SALES_Item"), "{body}");
    assert!(message.contains("purge the orphan first"), "{body}");
}

#[tokio::test]
async fn finding10_mutating_engine_requires_a_transaction() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        ],
    )
    .await;
    formalys::data::ensure_installed(&h.dir);
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    let registry = store_for(&h.dir).rebuild(&db).unwrap();
    let crypto = FieldEncryption::open(&h.dir, Some(&db)).unwrap();
    let grants = OwnerOnlyGrants;
    let policy = DataPolicy {
        environment: Environment::Dev,
        owner: true,
        account_id: 1,
        email: "owner@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &grants,
    };
    let err = Engine::new(&db, &registry, &policy, &crypto)
        .create("SALES_Item", &json!({"name":"A"}))
        .unwrap_err();
    assert!(matches!(err, formalys::data::DataError::Internal));
}

#[tokio::test]
async fn finding13_failed_list_is_not_audited_as_success() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"secret","type":"string","encrypted":true}]}),
        ],
    )
    .await;
    let before: i64 = Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation LIKE 'data.read:%' AND outcome='success'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let (status, _) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Flag?filter.secret.eq=x",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let after: i64 = Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation LIKE 'data.read:%' AND outcome='success'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(before, after);
}

#[tokio::test]
async fn finding15_system_tables_stay_hidden() {
    let h = harness();
    for table in ["FW_Account", "FW_Audit", "FW_Revision"] {
        let (status, body) = send(
            &h.app,
            "GET",
            &format!("/api/data/{table}"),
            Some(owner()),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{table} {body}");
    }
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    let grants = OwnerOnlyGrants;
    let policy = DataPolicy {
        environment: Environment::Dev,
        owner: true,
        account_id: 1,
        email: "owner@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &grants,
    };
    assert_eq!(
        policy.decide(
            &db,
            "system",
            "NonPrefixedTable",
            formalys::data::DataOp::Read
        ),
        formalys::access::Decision::Deny,
    );
}

#[test]
fn finding2_key_id_is_derived_from_the_key() {
    let dir = std::env::temp_dir().join(format!("formalys-key-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let first = FieldEncryption::open(&dir, None).unwrap();
    std::fs::write(dir.join("field-encryption.key-id"), "deadbeefdeadbeef").unwrap();
    let second = FieldEncryption::open(&dir, None).unwrap();
    assert_eq!(first.key_id(), second.key_id());
    assert_ne!(second.key_id(), "deadbeefdeadbeef");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn finding2_wrong_key_permissions_and_symlink_are_refused() {
    let dir =
        std::env::temp_dir().join(format!("formalys-key2-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let crypto = FieldEncryption::open(&dir, None).unwrap();
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE FW_EncryptionKey (id INTEGER PRIMARY KEY, key_id TEXT NOT NULL);",
    )
    .unwrap();
    db.execute(
        "INSERT INTO FW_EncryptionKey(id, key_id) VALUES(1, ?1)",
        [crypto.key_id()],
    )
    .unwrap();
    let key = dir.join("field-encryption.key");
    std::fs::write(&key, "00".repeat(32)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mismatch = match FieldEncryption::open(&dir, Some(&db)) {
        Ok(_) => panic!("wrong key must fail closed"),
        Err(error) => error,
    };
    assert!(mismatch.contains("field-encryption.key"), "{mismatch}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&key, "11".repeat(32)).unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mode_err = match FieldEncryption::open(&dir, None) {
            Ok(_) => panic!("world-readable key must fail closed"),
            Err(error) => error,
        };
        assert!(mode_err.contains("field-encryption.key"), "{mode_err}");
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.join("stored.key");
        std::fs::rename(&key, &link).unwrap();
        std::os::unix::fs::symlink(&link, &key).unwrap();
        let link_err = match FieldEncryption::open(&dir, None) {
            Ok(_) => panic!("symlink key must fail closed"),
            Err(error) => error,
        };
        assert!(link_err.contains("field-encryption.key"), "{link_err}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn member() -> Caller {
    Caller {
        account_id: 2,
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    }
}

fn audit_rows(dir: &std::path::Path, operation: &str) -> Vec<(String, String)> {
    let db = Connection::open(dir.join("web.db")).unwrap();
    let mut stmt = db
        .prepare("SELECT operation, outcome FROM FW_Audit WHERE operation=?1 ORDER BY id")
        .unwrap();
    stmt.query_map([operation], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[cfg(unix)]
#[test]
fn finding2_key_creation_preserves_an_existing_dangling_symlink() {
    let h = harness();
    let key_path = h.dir.join(formalys::data::crypto::KEY_FILE_NAME);
    let target = h.dir.join("missing-key");
    std::os::unix::fs::symlink(&target, &key_path).unwrap();
    assert!(FieldEncryption::open(&h.dir, None).is_err());
    assert_eq!(std::fs::read_link(key_path).unwrap(), target);
}

#[tokio::test]
async fn c2_unknown_and_refused_tables_look_the_same() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Secret","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"},{"name":"secret","type":"string","encrypted":true},{"name":"qty","type":"int"}]}),
        ],
    )
    .await;
    Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute(
            "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member')",
            [],
        )
        .unwrap();
    let probes = [
        "/api/data/NO_SUCH_TABLE?filter.__probe.eq=1",
        "/api/data/SALES_Secret?filter.__probe.eq=1",
        "/api/data/SALES_Secret?filter.secret.eq=x",
        "/api/data/SALES_Secret?filter.qty.eq=abc",
        "/api/data/SALES_Secret?sort=secret",
    ];
    let mut seen = Vec::new();
    for path in probes {
        let (status, body) = send(&h.app, "GET", path, Some(member()), None).await;
        seen.push((path, status, body));
    }
    let (first_status, first_body) = (seen[0].1, seen[0].2.clone());
    assert_eq!(first_status, StatusCode::NOT_FOUND, "{}", seen[0].2);
    for (path, status, body) in &seen {
        assert_eq!(*status, first_status, "{path} {body}");
        assert_eq!(body, &first_body, "{path}");
    }
    let denied = audit_rows(&h.dir, "data.read");
    assert_eq!(denied.len(), probes.len());
    assert!(denied.iter().all(|row| row.1 == "denied"));
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    let identifiable_denials: i64 = db.query_row(
        "SELECT count(*) FROM FW_Audit WHERE outcome='denied' AND (app <> '' OR operation LIKE 'data.read:%')",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(
        identifiable_denials, 0,
        "denials must not record a table or owning app"
    );
}

#[tokio::test]
async fn c4_copy_fields_and_restrict_follow_target_policy() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"hr","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}],"dependsOn":["hr"]}),
            json!({"kind":"table","name":"HR_Employee","app":"hr","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"},{"name":"secret","type":"string","encrypted":true},{"name":"dept","type":"string"}]}),
            json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"title","type":"string"},{"name":"employee","type":"reference","reference":{"table":"HR_Employee","copyFields":[{"from":"name","to":"title"}],"filters":[{"field":"dept","operator":"eq","value":"Sales"}]}},{"name":"note","type":"string"}]}),
            json!({"kind":"table","name":"HR_Note","app":"hr","model":"Custom","layer":"CUS","fields":[{"name":"employee","type":"reference","reference":{"table":"HR_Employee","onDelete":"restrict"}}]}),
            json!({"kind":"privilege","name":"SALES_Write","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Order","read":true,"create":true,"update":true,"delete":true}]}),
            json!({"kind":"role","name":"SALES_Writer","app":"sales","model":"Custom","layer":"CUS","privileges":["SALES_Write"]}),
            json!({"kind":"privilege","name":"HR_DeleteEmp","app":"hr","model":"Custom","layer":"CUS","tablePermissions":[{"table":"HR_Employee","read":true,"delete":true}]}),
            json!({"kind":"role","name":"HR_Deleter","app":"hr","model":"Custom","layer":"CUS","privileges":["HR_DeleteEmp"]}),
        ],
    )
    .await;
    let (_, employee) = send(
        &h.app,
        "POST",
        "/api/data/HR_Employee",
        Some(owner()),
        Some(json!({"name":"Pat","secret":"ssn","dept":"Sales"})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/data/HR_Note",
        Some(owner()),
        Some(json!({"employee": employee["id"]})),
    )
    .await;
    // A lookup filter on an encrypted field is refused when the metadata is saved,
    // so no request can filter on the secret value.
    let (status, refused) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"SALES_Filter","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"employee","type":"reference","reference":{"table":"HR_Employee","filters":[{"field":"secret","operator":"eq","value":"ssn"}]}}]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(!refused.to_string().contains("ssn"));
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    db.execute(
        "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO FW_UserRole(account_id, role) VALUES(2,'SALES_Writer')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO FW_AppAccess(account_id, app, can_open, can_customize) VALUES(2,'sales',1,0)",
        [],
    )
    .unwrap();
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(member()),
        Some(json!({"employee": employee["id"]})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{created}");
    assert!(!created.to_string().contains("Pat"));
    assert!(!created.to_string().contains("ssn"));
    let (status, missing) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(member()),
        Some(json!({"employee": 999})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert_eq!(missing, created);
    let (_, order) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"employee": employee["id"]})),
    )
    .await;
    db.execute(
        "INSERT INTO FW_UserRole(account_id, role) VALUES(1,'SALES_Writer')",
        [],
    )
    .ok();
    let hr_writer = {
        db.execute(
            "INSERT INTO FW_Account(id, email, display_name) VALUES(3,'hr@example.test','HR')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO FW_AppAccess(account_id, app, can_open, can_customize) VALUES(3,'hr',1,0)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO FW_UserRole(account_id, role) VALUES(3,'HR_Deleter')",
            [],
        )
        .unwrap();
        Caller {
            account_id: 3,
            email: "hr@example.test".into(),
            is_owner: false,
            signed_in_at: 1,
        }
    };
    let _ = order;
    let (status, restricted) = send(
        &h.app,
        "DELETE",
        &format!("/api/data/HR_Employee/{}", employee["id"]),
        Some(hr_writer),
        None,
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{restricted}");
    assert!(!restricted.to_string().contains("HR_Note"));
    assert!(!restricted.to_string().contains("record(s)"));
    let (_, unreferenced) = send(
        &h.app,
        "POST",
        "/api/data/HR_Employee",
        Some(owner()),
        Some(json!({"name":"Unreferenced"})),
    )
    .await;
    let (unreferenced_status, unreferenced_body) = send(
        &h.app,
        "DELETE",
        &format!("/api/data/HR_Employee/{}", unreferenced["id"]),
        Some(Caller {
            account_id: 3,
            email: "hr@example.test".into(),
            is_owner: false,
            signed_in_at: 1,
        }),
        None,
    )
    .await;
    assert_eq!(
        (unreferenced_status, unreferenced_body),
        (status, restricted)
    );
}

#[tokio::test]
async fn c3_draft_save_uses_the_create_path() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Doc","app":"sales","model":"Custom","layer":"CUS","fields":[
                {"name":"title","type":"string"},
                {"name":"number","type":"string","readOnly":true},
                {"name":"secret","type":"string","encrypted":true},
                {"name":"flag","type":"boolean"}
            ]}),
        ],
    )
    .await;
    let (status, draft) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Doc/drafts",
        Some(owner()),
        Some(json!({"title":"A","secret":"keep-me"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{draft}");
    let token = draft["token"].as_str().unwrap();
    let before: i64 = Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation='data.create:SALES_Doc' AND outcome='success'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let (status, forged) = send(
        &h.app,
        "POST",
        &format!("/api/data/SALES_Doc/drafts/{token}/save"),
        Some(owner()),
        Some(json!({"number":"FORGED"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{forged}");
    let (status, unknown) = send(
        &h.app,
        "POST",
        &format!("/api/data/SALES_Doc/drafts/{token}/save"),
        Some(owner()),
        Some(json!({"unknown":1})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{unknown}");
    let after: i64 = Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation='data.create:SALES_Doc' AND outcome='success'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(before, after);
    let (status, saved) = send(
        &h.app,
        "POST",
        &format!("/api/data/SALES_Doc/drafts/{token}/save"),
        Some(owner()),
        Some(json!({"secret":"••••••••","title":"B"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(saved["title"], "B");
    let (status, empty_draft) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Doc/drafts",
        Some(owner()),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = send(
        &h.app,
        "POST",
        &format!(
            "/api/data/SALES_Doc/drafts/{}/save",
            empty_draft["token"].as_str().unwrap()
        ),
        Some(owner()),
        Some(json!({"secret":"••••••••"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let raw = Connection::open(h.dir.join("web.db")).unwrap();
    let stored: String = raw
        .query_row("SELECT secret FROM SALES_Doc", [], |row| row.get(0))
        .unwrap();
    let crypto = FieldEncryption::open(&h.dir, Some(&raw)).unwrap();
    assert_eq!(crypto.decrypt(&stored).unwrap(), "keep-me");
    raw.execute(
        "UPDATE FW_RecordDraft SET account_id=2 WHERE token=?1",
        [token],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member')",
        [],
    )
    .unwrap();
    let registry = store_for(&h.dir).snapshot();
    struct CreateOnly;
    impl Grants for CreateOnly {
        fn app_grant(&self, _: &Connection, _: i64, _: &str) -> formalys::access::AppGrant {
            formalys::access::AppGrant {
                open: true,
                customize: false,
            }
        }
        fn object_privilege(
            &self,
            _: &Connection,
            _: i64,
            _: &str,
            op: formalys::data::DataOp,
        ) -> bool {
            op == formalys::data::DataOp::Create
        }
    }
    let policy = DataPolicy {
        environment: Environment::Dev,
        owner: false,
        account_id: 2,
        email: "member@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &CreateOnly,
    };
    let result = nested(&raw, |conn| {
        Engine::new(conn, &registry, &policy, &crypto).save_draft("SALES_Doc", token, &json!({}))
    });
    assert!(matches!(result, Err(formalys::data::DataError::Forbidden)));
}

struct ScopedGrant;
impl Grants for ScopedGrant {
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
        table: &str,
    ) -> Option<(String, String)> {
        match table {
            "SALES_Item" => Some(("qty".into(), "1".into())),
            "SALES_Order" | "SALES_OrderLine" => Some(("region".into(), "A".into())),
            _ => None,
        }
    }
}

#[tokio::test]
async fn h5_row_scope_and_line_updates_are_enforced() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"},{"name":"qty","type":"int"}]}),
            json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"region","type":"string"}]}),
            json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order"}},{"name":"region","type":"string"},{"name":"sku","type":"string"}]}),
        ],
    )
    .await;
    let (_, in_scope) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(owner()),
        Some(json!({"name":"in","qty":1})),
    )
    .await;
    let (_, out_scope) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(owner()),
        Some(json!({"name":"out","qty":2})),
    )
    .await;
    let (_, order_a) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"region":"A"})),
    )
    .await;
    let (_, order_b) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"region":"B"})),
    )
    .await;
    let (_, line) = send(
        &h.app,
        "POST",
        "/api/data/SALES_OrderLine",
        Some(owner()),
        Some(json!({"order": order_a["id"], "region":"A", "sku":"X"})),
    )
    .await;
    formalys::data::ensure_installed(&h.dir);
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    let registry = store_for(&h.dir).rebuild(&db).unwrap();
    let crypto = FieldEncryption::open(&h.dir, Some(&db)).unwrap();
    let grants = ScopedGrant;
    let policy = DataPolicy {
        environment: Environment::Dev,
        owner: false,
        account_id: 2,
        email: "member@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &grants,
    };
    nested(&db, |conn| {
        Engine::new(conn, &registry, &policy, &crypto).update(
            "SALES_Item",
            out_scope["id"].as_i64().unwrap(),
            &json!({"sys_version":1,"name":"stolen"}),
        )
    })
    .expect_err("update outside row scope");
    nested(&db, |conn| {
        Engine::new(conn, &registry, &policy, &crypto)
            .delete("SALES_Item", out_scope["id"].as_i64().unwrap())
    })
    .expect_err("delete outside row scope");
    nested(&db, |conn| {
        Engine::new(conn, &registry, &policy, &crypto)
            .create("SALES_Item", &json!({"name":"nope","qty":9}))
    })
    .expect_err("create outside row scope");
    nested(&db, |conn| {
        Engine::new(conn, &registry, &policy, &crypto).update(
            "SALES_Item",
            in_scope["id"].as_i64().unwrap(),
            &json!({"sys_version":1,"name":"ok"}),
        )
    })
    .expect("in-scope update");
    nested(&db, |conn| {
        Engine::new(conn, &registry, &policy, &crypto).update(
            "SALES_Order",
            order_a["id"].as_i64().unwrap(),
            &json!({
                "sys_version":1,
                "_fw_lines": {"SALES_OrderLine":[{"id": line["id"], "order": order_b["id"], "sku":"Y"}]}
            }),
        )
    })
    .expect_err("line re-parent or missing sys_version");
    nested(&db, |conn| {
        Engine::new(conn, &registry, &policy, &crypto).update(
            "SALES_Order",
            order_a["id"].as_i64().unwrap(),
            &json!({
                "sys_version":1,
                "_fw_lines": {"SALES_OrderLine":[{"id": line["id"], "sys_version":1, "order": order_b["id"], "sku":"Y"}]}
            }),
        )
    })
    .expect("re-parent field is stripped");
    let remaining: i64 = db
        .query_row(
            "SELECT \"order\" FROM SALES_OrderLine WHERE id=?1",
            [line["id"].as_i64().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remaining, order_a["id"].as_i64().unwrap());
}

#[tokio::test]
async fn m1_encrypted_user_field_named_version_cannot_be_queried() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"version","type":"string","encrypted":true}]}),
        ],
    )
    .await;
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Flag?filter.version.eq=x",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn m3_rejects_impossible_dates_and_nonfinite_filters() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_When","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"day","type":"date"},{"name":"at","type":"datetime"},{"name":"qty","type":"real"}]}),
        ],
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_When",
        Some(owner()),
        Some(json!({"day":"2026-02-30"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/data/SALES_When?filter.qty.eq=NaN",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    for at in [
        "2026-03-01T01:02:03.abcZ",
        "2026-03-01T01:02:03+24:00",
        "2026-03-01T1:02:03Z",
    ] {
        let (status, _) = send(
            &h.app,
            "POST",
            "/api/data/SALES_When",
            Some(owner()),
            Some(json!({"at":at})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{at}");
    }
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_When",
        Some(owner()),
        Some(json!({"day":"2024-02-29","at":"2024-03-01T00:30:00.12+02:00"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["at"], "2024-02-29T22:30:00.120Z");
}

#[tokio::test]
async fn finding14_unsupported_operator_is_bad_request_and_unique_bool_ne_keeps_null() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"paid","type":"boolean"}],"indexes":[{"name":"SALES_FlagPaid","fields":["paid"],"unique":true}]}),
        ],
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/data/SALES_Flag",
        Some(owner()),
        Some(json!({"paid":true})),
    )
    .await;
    Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute("INSERT INTO SALES_Flag(paid) VALUES(NULL)", [])
        .unwrap();
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Flag?filter.paid.zz=true",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, list) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Flag?filter.paid.ne=true",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["total"], 1, "{list}");
}

#[test]
fn h7_initialize_sets_busy_timeout() {
    let dir =
        std::env::temp_dir().join(format!("formalys-busy-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let db = schema::initialize(
        &dir.join("web.db"),
        schema::Instance {
            name: "test",
            environment: "DEV",
            origin: ORIGIN,
        },
        |_| Ok(()),
    )
    .unwrap();
    let timeout: i64 = db
        .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
        .unwrap();
    assert_eq!(timeout, 5000);
    let _ = std::fs::remove_dir_all(dir);
}

#[allow(dead_code)]
#[tokio::test]
async fn r1_save_lines_checks_every_line_key_before_lookup() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"code","type":"string"}]}),
            json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order"}},{"name":"item","type":"string"}]}),
        ],
    )
    .await;
    Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute(
            "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member')",
            [],
        )
        .unwrap();
    formalys::data::ensure_installed(&h.dir);
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    let registry = store_for(&h.dir).rebuild(&db).unwrap();
    let crypto = FieldEncryption::open(&h.dir, Some(&db)).unwrap();
    // The member may create SALES_Order and nothing else.
    let grants = TableGrant {
        table: "SALES_Order",
        delete: false,
        update: false,
    };
    let policy = DataPolicy {
        environment: Environment::Dev,
        owner: false,
        account_id: 2,
        email: "member@example.test",
        via: formalys::access::ActorVia::Session,
        grants: &grants,
    };
    // Unknown table, refused table; empty array and non-array value.
    let probes = [
        ("NO_SUCH_TABLE", json!([])),
        ("NO_SUCH_TABLE", json!(1)),
        ("SALES_OrderLine", json!([])),
        ("SALES_OrderLine", json!(1)),
    ];
    for (table, lines) in &probes {
        let mut body = json!({"code":"A"});
        body["_fw_lines"] = json!({});
        body["_fw_lines"][*table] = lines.clone();
        let result = nested(&db, |conn| {
            Engine::new(conn, &registry, &policy, &crypto).create("SALES_Order", &body)
        });
        assert!(
            matches!(result, Err(formalys::data::DataError::Forbidden)),
            "{table} {lines}: {result:?}"
        );
    }
    let headers: i64 = db
        .query_row("SELECT count(*) FROM SALES_Order", [], |row| row.get(0))
        .unwrap();
    assert_eq!(headers, 0);
    // Line keys without a write op are entered as Read, so their denials are data.read.
    let denied = audit_rows(&h.dir, "data.read");
    assert_eq!(denied.len(), probes.len(), "{denied:?}");
    assert!(denied.iter().all(|row| row.1 == "denied"));
    let identifiable_denials: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE outcome='denied' AND (app <> '' OR operation LIKE 'data.create:%')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(identifiable_denials, 0);
}

#[tokio::test]
async fn r4a_reference_filter_record_source_refuses_encrypted_fields() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Item","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"category","type":"string"}]}),
            json!({"kind":"table","name":"SALES_Line","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"item","type":"reference","reference":{"table":"SALES_Item","filters":[{"field":"category","operator":"eq","value":{"source":"record","field":"secret"}}]}},{"name":"secret","type":"string","encrypted":true}]}),
        ],
    )
    .await;
    let (_, item) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Item",
        Some(owner()),
        Some(json!({"category":"same"})),
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Line",
        Some(owner()),
        Some(json!({"item": item["id"], "secret": "same"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("encrypted fields"), "{body}");
}

#[tokio::test]
async fn r4c_malformed_record_id_is_audited_for_refused_callers() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Secret","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        ],
    )
    .await;
    Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute(
            "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member')",
            [],
        )
        .unwrap();
    for method in ["GET", "PATCH", "DELETE"] {
        let (status, body) = send(
            &h.app,
            method,
            "/api/data/SALES_Secret/abc",
            Some(member()),
            Some(json!({"sys_version": 1, "name": "x"})),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {body}");
        assert_eq!(body["code"], "not_found");
    }
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    let denied: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE outcome='denied'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(denied, 3);
}

#[tokio::test]
async fn r4e_draft_retry_after_the_saved_record_is_deleted_is_a_conflict() {
    let h = harness();
    seed(
        &h,
        &[
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"table","name":"SALES_Flag","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"label","type":"string"}]}),
        ],
    )
    .await;
    let (_, draft) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Flag/drafts",
        Some(owner()),
        Some(json!({"label":"A"})),
    )
    .await;
    let token = draft["token"].as_str().unwrap().to_string();
    let (status, saved) = send(
        &h.app,
        "POST",
        &format!("/api/data/SALES_Flag/drafts/{token}/save"),
        Some(owner()),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    let id = saved["id"].as_i64().unwrap();
    let (status, body) = send(
        &h.app,
        "DELETE",
        &format!("/api/data/SALES_Flag/{id}"),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, retry) = send(
        &h.app,
        "POST",
        &format!("/api/data/SALES_Flag/drafts/{token}/save"),
        Some(owner()),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{retry}");
    assert_eq!(
        retry["error"],
        "The saved draft record is no longer available."
    );
}

fn _keep(_: OwnerOnlyGrants) {}
