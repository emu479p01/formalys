//! User administration, /api/me, metadata filtering and revocation.
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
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
fn member() -> Caller {
    Caller {
        account_id: 2,
        email: "member@example.test".into(),
        is_owner: false,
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
        "formalys-access-{:032x}",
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
            tx.execute(
                "INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test')",
                [],
            )?;
            tx.execute(
                "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner')",
                [],
            )?;
            tx.execute(
                "INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1)",
                [],
            )?;
            Ok(())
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
    let mut request = request(method, path, body);
    if let Some(caller) = caller {
        request.extensions_mut().insert(caller);
    }
    response_json(app.clone().oneshot(request).await.unwrap()).await
}

fn request(method: &str, path: &str, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder
            .header("origin", ORIGIN)
            .header("content-type", "application/json");
    }
    builder
        .body(
            body.map(|value| Body::from(value.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap()
}

async fn login(app: &axum::Router, email: &str, password: &str) -> String {
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/api/login",
            Some(json!({ "email": email, "password": password })),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

async fn send_cookie(
    app: &axum::Router,
    method: &str,
    path: &str,
    session: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = request(method, path, body);
    request
        .headers_mut()
        .insert(header::COOKIE, session.parse().unwrap());
    response_json(app.clone().oneshot(request).await.unwrap()).await
}

async fn response_json(response: axum::response::Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

async fn seed_sales(h: &Harness) {
    for artifact in [
        json!({"kind":"app","name":"sales","icon":"chart","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer"}),
        json!({"kind":"privilege","name":"SALES_Read","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Customer","read":true,"create":true,"update":true,"delete":true}],"forms":["SALES_CustomerForm"]}),
        json!({"kind":"duty","name":"SALES_Duty","app":"sales","model":"Custom","layer":"CUS","privileges":["SALES_Read"]}),
        json!({"kind":"role","name":"SALES_Role","app":"sales","model":"Custom","layer":"DEV","duties":["SALES_Duty"]}),
        json!({"kind":"menu","name":"SALES_Menu","app":"sales","model":"Custom","layer":"CUS","items":[{"id":"c","label":"Customers","target":{"type":"form","name":"SALES_CustomerForm"}}]}),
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
async fn owner_creates_deny_by_default_users_and_never_returns_hashes() {
    let h = harness();
    seed_sales(&h).await;
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"member@example.test",
            "password":"member-password-12",
            "displayName":"Member"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["username"], "member@example.test");
    assert!(created.get("password").is_none());
    assert!(created.get("passwordHash").is_none());
    assert_eq!(created["roles"], json!([]));
    assert_eq!(created["appAccess"], json!([]));
    assert_eq!(created["ssoLinked"], false);
    let (status, denied) = send(
        &h.app,
        "GET",
        "/api/system/security/users",
        Some(member()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert!(!denied.to_string().contains("member@example.test"));
}

#[tokio::test]
async fn me_and_metadata_follow_open_and_privileges() {
    let h = harness();
    seed_sales(&h).await;
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({"username":"member@example.test","password":"member-password-12"})),
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    let member = Caller {
        account_id: id,
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    };
    let (status, me) = send(&h.app, "GET", "/api/me", Some(member.clone()), None).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me["roles"], json!([]));
    assert_eq!(me["capabilities"]["changePassword"], true);
    let (status, meta) = send(&h.app, "GET", "/api/metadata", Some(member.clone()), None).await;
    assert_eq!(status, StatusCode::OK, "{meta}");
    assert_eq!(meta["apps"], json!([]));
    send(
        &h.app,
        "PATCH",
        &format!("/api/system/security/users/{id}"),
        Some(owner()),
        Some(json!({
            "roles":["SALES_Role"],
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":false}]
        })),
    )
    .await;
    let (status, meta) = send(&h.app, "GET", "/api/metadata", Some(member.clone()), None).await;
    assert_eq!(status, StatusCode::OK, "{meta}");
    assert_eq!(meta["apps"][0]["icon"], "chart");
    assert_eq!(meta["apps"][0]["name"], "sales");
    let (status, list) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer",
        Some(member),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
}

#[tokio::test]
async fn removing_a_role_extension_changes_the_next_request() {
    let h = harness();
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"DEV"},{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Base","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"role","name":"SALES_Role","app":"sales","model":"Base","duties":[]}),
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
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"privilege","name":"SALES_Extra","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Customer","read":true}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"roleExtension","name":"SALES_Role_Extension","app":"sales","model":"Custom","layer":"CUS","role":"SALES_Role","privileges":["SALES_Extra"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"member@example.test",
            "password":"member-password-12",
            "roles":["SALES_Role"],
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":false}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let session = login(&h.app, "member@example.test", "member-password-12").await;
    let (status, _) = send_cookie(&h.app, "GET", "/api/data/SALES_Customer", &session, None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = send(
        &h.app,
        "DELETE",
        "/api/designer/artifacts/roleExtension/SALES_Role_Extension",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) =
        send_cookie(&h.app, "GET", "/api/data/SALES_Customer", &session, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn customize_without_open_cannot_read_records() {
    let h = harness();
    seed_sales(&h).await;
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"builder@example.test",
            "password":"builder-password",
            "appAccess":[{"appName":"sales","canOpen":false,"canCustomize":true}]
        })),
    )
    .await;
    let builder = Caller {
        account_id: created["id"].as_i64().unwrap(),
        email: "builder@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    };
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer",
        Some(builder.clone()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, caps) = send(
        &h.app,
        "GET",
        "/api/designer/capabilities",
        Some(builder),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{caps}");
}

#[tokio::test]
async fn owner_cannot_be_disabled_and_password_change_always_works() {
    let h = harness();
    let hash = formalys::auth::crypto::hash_password("owner-password-12").unwrap();
    rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute(
            "INSERT INTO FW_Credential(account_id, password_hash) VALUES(1, ?1)",
            [hash],
        )
        .unwrap();
    let (status, body) = send(
        &h.app,
        "PATCH",
        "/api/system/security/users/1",
        Some(owner()),
        Some(json!({"enabled":false})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let session = login(&h.app, "owner@example.test", "owner-password-12").await;
    let (status, changed) = send_cookie(
        &h.app,
        "POST",
        "/api/account/change-password",
        &session,
        Some(json!({"currentPassword":"owner-password-12","newPassword":"owner-password-99"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let audited: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_AuthAudit WHERE operation='password.change' AND outcome='success'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(audited, 1);
}

#[tokio::test]
async fn c1_cross_app_privilege_does_not_grant_without_dependson() {
    let h = harness();
    for artifact in [
        json!({"kind":"app","name":"hr","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"HR_Payroll","app":"hr","model":"Custom","layer":"CUS","fields":[{"name":"amount","type":"int"}]}),
        json!({"kind":"privilege","name":"SALES_External","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[]}),
        json!({"kind":"role","name":"SALES_Basic","app":"sales","model":"Custom","layer":"CUS","privileges":["SALES_External"]}),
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
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"member@example.test",
            "password":"member-password-12",
            "roles":["SALES_Basic"],
            "appAccess":[
                {"appName":"sales","canOpen":true,"canCustomize":true},
                {"appName":"hr","canOpen":true,"canCustomize":false}
            ]
        })),
    )
    .await;
    // Seed inconsistent persisted metadata without asking the designer to accept it.
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    db.execute(
        "UPDATE FW_Artifact SET json=json_set(json,'$.tablePermissions',json(?1)) WHERE kind='privilege' AND name='SALES_External'",
        [json!([{"table":"HR_Payroll","read":true,"create":true,"update":true,"delete":true}]).to_string()],
    ).unwrap();
    db.execute("UPDATE FW_Revision SET revision=revision+1 WHERE id=1", [])
        .unwrap();
    let persisted = formalys::meta::store_for(&h.dir).load(&db).unwrap();
    let denied = match formalys::meta::build_registry(&persisted) {
        Ok(_) => StatusCode::NOT_FOUND,
        Err(errors) => {
            assert!(!errors.is_empty());
            StatusCode::INTERNAL_SERVER_ERROR
        }
    };
    let member = Caller {
        account_id: created["id"].as_i64().unwrap(),
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    };
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/data/HR_Payroll",
        Some(member.clone()),
        None,
    )
    .await;
    assert_eq!(status, denied, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/HR_Payroll",
        Some(member.clone()),
        Some(json!({"amount":1})),
    )
    .await;
    assert_eq!(status, denied, "{body}");
    db.execute(
        "UPDATE FW_Artifact SET json=json_set(json,'$.dependsOn',json(?1)) WHERE kind='app' AND name='sales'",
        [json!(["hr"]).to_string()],
    ).unwrap();
    db.execute("UPDATE FW_Revision SET revision=revision+1 WHERE id=1", [])
        .unwrap();
    let (status, body) = send(&h.app, "GET", "/api/data/HR_Payroll", Some(member), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// The designer refuses such a role, but the evaluation must not honour it
/// either: metadata that was stored some other way grants nothing across apps.
#[test]
fn evaluation_ignores_a_grant_on_an_app_the_role_does_not_depend_on() {
    let artifacts = vec![
        json!({"kind":"app","name":"hr","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"HR_Payroll","app":"hr","model":"Custom","layer":"CUS","fields":[{"name":"amount","type":"int"}]}),
        json!({"kind":"privilege","name":"HR_Admin","app":"hr","model":"Custom","layer":"CUS","tablePermissions":[{"table":"HR_Payroll","read":true}]}),
        json!({"kind":"privilege","name":"SALES_External","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"HR_Payroll","read":true}]}),
        json!({"kind":"role","name":"SALES_Basic","app":"sales","model":"Custom","layer":"CUS","privileges":["SALES_External","HR_Admin"]}),
        json!({"kind":"role","name":"HR_Basic","app":"hr","model":"Custom","layer":"CUS","privileges":["HR_Admin"]}),
    ];
    let registry = formalys::meta::preview_registry(&artifacts).0;
    let can = |role: &str| {
        let effective = formalys::access::eval::effective(&registry, &[role.to_string()]);
        formalys::access::eval::can_table(&effective, "HR_Payroll", formalys::data::DataOp::Read)
    };
    assert!(can("HR_Basic"), "the registry holds the objects under test");
    assert!(!can("SALES_Basic"));
}

#[tokio::test]
async fn h2_disabled_account_loses_roles_metadata_and_designer() {
    let h = harness();
    seed_sales(&h).await;
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"member@example.test",
            "password":"member-password-12",
            "roles":["SALES_Role"],
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":true}]
        })),
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    send(
        &h.app,
        "PATCH",
        &format!("/api/system/security/users/{id}"),
        Some(owner()),
        Some(json!({"enabled": false})),
    )
    .await;
    let disabled = Caller {
        account_id: id,
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    };
    let (status, me) = send(&h.app, "GET", "/api/me", Some(disabled.clone()), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{me}");
    let (status, meta) = send(&h.app, "GET", "/api/metadata", Some(disabled.clone()), None).await;
    assert!(
        status == StatusCode::UNAUTHORIZED || status == StatusCode::OK,
        "{meta}"
    );
    if status == StatusCode::OK {
        assert_eq!(meta["apps"], json!([]), "{meta}");
        assert_eq!(meta["capabilities"]["designer"], false, "{meta}");
        assert_eq!(meta["forms"], json!([]), "{meta}");
    }
    let (status, caps) = send(
        &h.app,
        "GET",
        "/api/designer/capabilities",
        Some(disabled),
        None,
    )
    .await;
    assert!(
        status != StatusCode::OK || caps["designer"] == false,
        "{caps}"
    );
}

#[tokio::test]
async fn h1_metadata_hides_other_app_artifacts_and_system_customize() {
    let h = harness();
    seed_sales(&h).await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"stock","models":[{"name":"Custom","layer":"CUS"}]})),
    )
    .await;
    let (status, created_fn) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"function","name":"SALES_Secret","app":"sales","model":"Custom","layer":"CUS","code":"return 1;"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created_fn}");
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"member@example.test",
            "password":"member-password-12",
            "roles":["SALES_Role"],
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":false}]
        })),
    )
    .await;
    let (status, form_put) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"form","name":"SALES_ActionForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer","actions":[{"id":"secret","label":"Secret","type":"function","target":"SALES_Secret"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{form_put}");
    let (status, priv_put) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/privilege/SALES_Read",
        Some(owner()),
        Some(json!({"kind":"privilege","name":"SALES_Read","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Customer","read":true,"create":true,"update":true,"delete":true}],"forms":["SALES_CustomerForm","SALES_ActionForm"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{priv_put}");
    let member = Caller {
        account_id: created["id"].as_i64().unwrap(),
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    };
    let (status, meta) = send(&h.app, "GET", "/api/metadata", Some(member), None).await;
    assert_eq!(status, StatusCode::OK, "{meta}");
    let names: Vec<_> = meta["forms"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|form| form["name"].as_str())
        .collect();
    assert!(
        names.contains(&"SALES_CustomerForm"),
        "expected sales form missing: {meta}"
    );
    let sales_form = meta["forms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|form| form["name"] == "SALES_ActionForm")
        .cloned()
        .expect("action form");
    let actions = sales_form["actions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        actions.is_empty(),
        "privileged form action leaked: {sales_form}"
    );
    let (status, owner_meta) = send(&h.app, "GET", "/api/metadata", Some(owner()), None).await;
    assert_eq!(status, StatusCode::OK, "{owner_meta}");
    let owner_form = owner_meta["forms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|form| form["name"] == "SALES_ActionForm")
        .cloned()
        .expect("owner action form");
    assert!(
        owner_form["actions"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "owner should still see form actions: {owner_form}"
    );
    let customize = owner_meta["customizeApps"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(!customize.iter().any(|app| app == "system"), "{owner_meta}");
}

#[tokio::test]
async fn h4_delete_invited_user_and_record_full_revocation() {
    let h = harness();
    seed_sales(&h).await;
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"invited@example.test",
            "password":"member-password-12",
            "roles":["SALES_Role"],
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":true}]
        })),
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    db.execute(
        "INSERT INTO FW_Invite(email, token_hash, created_by, expires_at, accepted_at, accepted_account_id) VALUES('invited@example.test', X'00', 1, 9999999999, 1, ?1)",
        [id],
    )
    .unwrap();
    let (status, deleted) = send(
        &h.app,
        "DELETE",
        &format!("/api/system/security/users/{id}"),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    let (_, other) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"builder@example.test",
            "password":"builder-password",
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":true}]
        })),
    )
    .await;
    let builder_id = other["id"].as_i64().unwrap();
    send(
        &h.app,
        "PATCH",
        &format!("/api/system/security/users/{builder_id}"),
        Some(owner()),
        Some(json!({"appAccess":[]})),
    )
    .await;
    let revoked: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_AccessRevocation WHERE account_id=?1 AND app='sales'",
            [builder_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(revoked, 1);
}

#[tokio::test]
async fn m4_session_revocation_t10_and_malformed_assignments() {
    let h = harness();
    seed_sales(&h).await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"stock","models":[{"name":"Custom","layer":"CUS"}]})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"STOCK_Item","app":"stock","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"privilege","name":"STOCK_All","app":"stock","model":"Custom","layer":"CUS","tablePermissions":[{"table":"STOCK_Item","read":true}]})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"role","name":"STOCK_Role","app":"stock","model":"Custom","layer":"CUS","privileges":["STOCK_All"]})),
    )
    .await;
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"member@example.test",
            "password":"member-password-12",
            "roles":["SALES_Role","STOCK_Role"],
            "appAccess":[
                {"appName":"sales","canOpen":true,"canCustomize":false},
                {"appName":"stock","canOpen":true,"canCustomize":false}
            ]
        })),
    )
    .await;
    let session = login(&h.app, "member@example.test", "member-password-12").await;
    let (status, _) = send_cookie(&h.app, "GET", "/api/data/SALES_Customer", &session, None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send_cookie(&h.app, "GET", "/api/data/STOCK_Item", &session, None).await;
    assert_eq!(status, StatusCode::OK);
    send(
        &h.app,
        "PATCH",
        &format!("/api/system/security/users/{}", created["id"]),
        Some(owner()),
        Some(json!({"appAccess":[{"appName":"sales","canOpen":true,"canCustomize":false}]})),
    )
    .await;
    let (status, body) = send_cookie(&h.app, "GET", "/api/data/STOCK_Item", &session, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, draft) = send_cookie(
        &h.app,
        "POST",
        "/api/data/SALES_Customer/drafts",
        &session,
        Some(json!({"name":"A"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{draft}");
    send(
        &h.app,
        "PATCH",
        &format!("/api/system/security/users/{}", created["id"]),
        Some(owner()),
        Some(json!({"appAccess":[]})),
    )
    .await;
    let token = draft["token"].as_str().unwrap();
    let (status, saved) = send_cookie(
        &h.app,
        "POST",
        &format!("/api/data/SALES_Customer/drafts/{token}/save"),
        &session,
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{saved}");
    let (status, bad) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"bad@example.test",
            "password":"member-password-12",
            "roles":"SALES_Role"
        })),
    )
    .await;
    assert!(
        status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY,
        "{bad}"
    );
}

#[tokio::test]
async fn l1_username_conflict_and_non_numeric_user_id() {
    let h = harness();
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"one@example.test",
            "username":"two@example.test",
            "password":"member-password-12"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = send(
        &h.app,
        "PATCH",
        "/api/system/security/users/abc",
        Some(owner()),
        Some(json!({"displayName":"X"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], "not_found");
}

#[tokio::test]
async fn every_security_route_denies_anonymous_and_non_owner() {
    let h = harness();
    let routes = [
        ("GET", "/api/system/security/catalog", None),
        ("GET", "/api/system/security/users", None),
        (
            "POST",
            "/api/system/security/users",
            Some(json!({"email":"a@example.test","password":"member-password-12"})),
        ),
        ("GET", "/api/system/security/access-revocations", None),
        ("GET", "/api/system/security/customize-review", None),
        ("POST", "/api/system/security/users/2/unlock", None),
        (
            "PATCH",
            "/api/system/security/users/2",
            Some(json!({"displayName":"X"})),
        ),
        ("DELETE", "/api/system/security/users/2", None),
        (
            "POST",
            "/api/system/security/users/2/reset-password",
            Some(json!({"newPassword":"member-password-99"})),
        ),
        ("GET", "/api/me", None),
        ("GET", "/api/metadata", None),
        (
            "POST",
            "/api/account/change-password",
            Some(json!({"currentPassword":"x","newPassword":"member-password-99"})),
        ),
        ("GET", "/api/invites", None),
        (
            "GET",
            "/api/system/security/explain?account=1&app=sales",
            None,
        ),
    ];
    for (method, path, body) in routes {
        let (status, _) = send(&h.app, method, path, None, body.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
        if path.starts_with("/api/system/security") || path == "/api/invites" {
            let (status, body) = send(&h.app, method, path, Some(member()), body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path} {body}");
        }
    }
}

#[tokio::test]
async fn principle8_explain_lists_reasons_and_warnings() {
    let h = harness();
    seed_sales(&h).await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"hr","models":[{"name":"Custom","layer":"CUS"}]})),
    )
    .await;
    send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"table","name":"HR_Payroll","app":"hr","model":"Custom","layer":"CUS","fields":[{"name":"amount","type":"int"}]})),
    )
    .await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/app/sales",
        Some(owner()),
        Some(json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}],"dependsOn":["hr"]})),
    ).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"privilege","name":"SALES_Wide","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"HR_Payroll","read":true}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"member@example.test",
            "password":"member-password-12",
            "roles":[],
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":false}]
        })),
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    let (status, body) = send(
        &h.app,
        "GET",
        &format!("/api/system/security/explain?account={id}&app=sales"),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reasons = body["reasons"].as_array().cloned().unwrap_or_default();
    assert!(
        reasons.iter().any(|item| item["text"]
            .as_str()
            .unwrap_or("")
            .contains("can open sales")),
        "{body}"
    );
    let warnings = body["warnings"].as_array().cloned().unwrap_or_default();
    assert!(
        warnings.iter().any(|item| item["kind"] == "unreachable"),
        "{body}"
    );
    assert!(
        warnings.iter().any(|item| item["kind"] == "wide"
            && item["text"].as_str().unwrap_or("").contains("HR_Payroll")),
        "{body}"
    );
    let (status, updated) = send(
        &h.app,
        "PATCH",
        &format!("/api/system/security/users/{id}"),
        Some(owner()),
        Some(json!({"roles":["SALES_Role"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    let (status, explained) = send(
        &h.app,
        "GET",
        &format!("/api/system/security/explain?account={id}&app=sales"),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{explained}");
    assert!(
        explained["reasons"].as_array().unwrap().iter().any(|item| {
            item["text"]
                .as_str()
                .is_some_and(|text| text.contains("SALES_Duty and privilege SALES_Read"))
        }),
        "{explained}"
    );
}

#[tokio::test]
async fn refusals_and_owner_reads_write_audit_rows() {
    let h = harness();
    seed_sales(&h).await;
    let (status, _) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer",
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    let owner_ok: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation='data.read:SALES_Customer' AND outcome='success'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(owner_ok >= 1);
    db.execute(
        "INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member')",
        [],
    )
    .unwrap();
    let (status, _) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Customer",
        Some(member()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let denied: i64 = db
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation='data.read' AND outcome='denied' AND account_id=2",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(denied >= 1);
}

#[tokio::test]
async fn r2_form_charts_use_the_chart_own_view_and_app() {
    let h = harness();
    seed_sales(&h).await;
    for artifact in [
        json!({"kind":"view","name":"SALES_CustomerView","app":"sales","model":"Custom","layer":"CUS","source":{"table":"SALES_Customer","alias":"c"},"columns":[{"name":"name","expression":{"type":"field","ref":"c.name"}}]}),
        json!({"kind":"view","name":"SALES_HiddenView","app":"sales","model":"Custom","layer":"CUS","source":{"table":"SALES_Customer","alias":"c"},"columns":[{"name":"name","expression":{"type":"field","ref":"c.name"}}]}),
        // Allowed chart whose name differs from its view.
        json!({"kind":"chart","name":"SALES_Kpi","app":"sales","model":"Custom","layer":"CUS","type":"kpi","view":"SALES_CustomerView","measures":[{"field":"name"}]}),
        // Refused chart: its view is one the member may not read.
        json!({"kind":"chart","name":"SALES_HiddenKpi","app":"sales","model":"Custom","layer":"CUS","type":"kpi","view":"SALES_HiddenView","measures":[{"field":"name"}]}),
        json!({"kind":"form","name":"SALES_ChartForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer","charts":[{"chart":"SALES_Kpi"},{"chart":"SALES_HiddenKpi"}]}),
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
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"chart","name":"SALES_CustomerView","app":"sales","model":"Custom","layer":"CUS","type":"kpi","view":"SALES_HiddenView","measures":[{"field":"name"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "kind", "{body}");
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"member@example.test",
            "password":"member-password-12",
            "roles":["SALES_Role"],
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":false}]
        })),
    )
    .await;
    let (status, priv_put) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/privilege/SALES_Read",
        Some(owner()),
        Some(json!({"kind":"privilege","name":"SALES_Read","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Customer","read":true,"create":true,"update":true,"delete":true}],"forms":["SALES_CustomerForm","SALES_ChartForm"],"views":["SALES_CustomerView"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{priv_put}");
    let member = Caller {
        account_id: created["id"].as_i64().unwrap(),
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    };
    let (status, meta) = send(&h.app, "GET", "/api/metadata", Some(member), None).await;
    assert_eq!(status, StatusCode::OK, "{meta}");
    let form = meta["forms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|form| form["name"] == "SALES_ChartForm")
        .cloned()
        .expect("chart form");
    let form_charts: Vec<_> = form["charts"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|chart| chart["chart"].as_str().map(str::to_string))
        .collect();
    assert_eq!(form_charts, vec!["SALES_Kpi".to_string()], "{form}");
    let top: Vec<_> = meta["charts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|chart| chart["name"].as_str().map(str::to_string))
        .collect();
    assert_eq!(top, vec!["SALES_Kpi".to_string()], "{meta}");
}
#[tokio::test]
async fn r4f_explain_warns_about_cross_app_forms_views_and_functions() {
    let h = harness();
    seed_sales(&h).await;
    // hr first, then sales declares dependsOn hr, then the cross-app artifacts.
    // The registry refuses a cross-app reference unless the dependency exists.
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"app","name":"hr","models":[{"name":"Custom","layer":"CUS"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/designer/artifacts/app/sales",
        Some(owner()),
        Some(json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}],"dependsOn":["hr"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for artifact in [
        json!({"kind":"table","name":"HR_Payroll","app":"hr","model":"Custom","layer":"CUS","fields":[{"name":"amount","type":"int"}]}),
        json!({"kind":"form","name":"HR_PayrollForm","app":"hr","model":"Custom","layer":"CUS","table":"HR_Payroll"}),
        json!({"kind":"view","name":"HR_PayrollView","app":"hr","model":"Custom","layer":"CUS","source":{"table":"HR_Payroll","alias":"p"},"columns":[{"name":"amount","expression":{"type":"field","ref":"p.amount"}}]}),
        json!({"kind":"function","name":"HR_Calc","app":"hr","model":"Custom","layer":"CUS","code":"return 1;"}),
        json!({"kind":"privilege","name":"SALES_Wide","app":"sales","model":"Custom","layer":"CUS","forms":["HR_PayrollForm"],"views":["HR_PayrollView"],"functions":["HR_Calc"]}),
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
    let (_, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"member@example.test",
            "password":"member-password-12",
            "roles":[],
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":false}]
        })),
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    let (status, body) = send(
        &h.app,
        "GET",
        &format!("/api/system/security/explain?account={id}&app=sales"),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let texts: Vec<String> = body["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|item| item["kind"] == "wide")
        .filter_map(|item| item["text"].as_str().map(str::to_string))
        .collect();
    for needle in [
        "form HR_PayrollForm",
        "view HR_PayrollView",
        "function HR_Calc",
    ] {
        assert!(
            texts.iter().any(|text| text.contains(needle)),
            "missing {needle}: {body}"
        );
    }
}

#[test]
fn r3_effective_grants_cross_app_tables_only_with_depends_on() {
    use formalys::access::eval::effective;
    use formalys::meta::build_registry;
    let build = |depends: Value| {
        build_registry(&[
            json!({"kind":"app","name":"hr","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}],"dependsOn":depends}),
            json!({"kind":"table","name":"HR_Payroll","app":"hr","model":"Custom","layer":"CUS","fields":[{"name":"amount","type":"int"}]}),
            json!({"kind":"privilege","name":"SALES_External","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"HR_Payroll","read":true,"create":true,"update":true,"delete":true}]}),
            json!({"kind":"role","name":"SALES_Basic","app":"sales","model":"Custom","layer":"CUS","privileges":["SALES_External"]}),
        ])
    };
    let roles = ["SALES_Basic".to_string()];
    // Without dependsOn the registry refuses the cross-app privilege, so no grant can exist.
    let refused = build(json!([])).expect_err("cross-app privilege without dependsOn");
    assert!(
        refused
            .iter()
            .any(|error| error.error.contains("must depend on 'hr'")),
        "{refused:?}"
    );
    // Control: the same grant applies once sales declares dependsOn hr.
    let granted = effective(&build(json!(["hr"])).unwrap(), &roles);
    assert!(
        granted
            .tables
            .get("HR_Payroll")
            .is_some_and(|ops| ops.contains("read"))
    );
}

/// A non-owner gets the visibility-aware message from the registry loader, the
/// same as a refused change. A hidden app's name never appears in the answer.
#[tokio::test]
async fn non_owner_registry_errors_never_name_a_hidden_app() {
    let mut h = harness();
    seed_sales(&h).await;
    for artifact in [
        json!({"kind":"app","name":"hr","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"HR_Payroll","app":"hr","model":"Custom","layer":"CUS","fields":[{"name":"amount","type":"string"}]}),
        json!({"kind":"privilege","name":"HR_Admin","app":"hr","model":"Custom","layer":"CUS","tablePermissions":[{"table":"HR_Payroll","read":true,"create":true,"update":true,"delete":true}]}),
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
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({
            "email":"member@example.test",
            "password":"member-password-12",
            "roles":["SALES_Role"],
            "appAccess":[{"appName":"sales","canOpen":true,"canCustomize":true}]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    // Persisted metadata that the registry rejects: a visible privilege names a
    // table that exists only in the hidden app.
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    db.execute(
        "UPDATE FW_Artifact SET json=json_set(json,'$.tablePermissions',json(?1)) WHERE kind='privilege' AND name='SALES_Read'",
        [json!([{"table":"HR_Payroll","read":true,"create":true,"update":true,"delete":true}]).to_string()],
    )
    .unwrap();
    db.execute("UPDATE FW_Revision SET revision=revision+1 WHERE id=1", [])
        .unwrap();
    // Restart on the same database, so the registry is rebuilt from the bad rows.
    drop(db);
    // Release the running server so its metadata snapshot is not reused.
    h.app = axum::Router::new();
    let reopened = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    reopened
        .execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA busy_timeout=5000;",
        )
        .unwrap();
    let restarted = app::build(AppState::new(
        InstanceInfo {
            name: "test".into(),
            environment: Environment::Dev,
            origin: ORIGIN.into(),
            state_dir: h.dir.clone(),
        },
        reopened,
    ));
    let (owner_status, owner_body) = send(
        &restarted,
        "GET",
        "/api/designer/snapshot",
        Some(owner()),
        None,
    )
    .await;
    let (member_status, member_body) = send(
        &restarted,
        "GET",
        "/api/designer/snapshot",
        Some(member()),
        None,
    )
    .await;
    assert_eq!(owner_status, StatusCode::BAD_REQUEST, "{owner_body}");
    assert!(
        owner_body.to_string().contains("HR_Payroll"),
        "{owner_body}"
    );
    assert_eq!(member_status, StatusCode::BAD_REQUEST, "{member_body}");
    assert_eq!(
        member_body["error"],
        "Privilege 'SALES_Read': refers to something that does not exist or that you cannot use",
        "{member_body}"
    );
    assert!(
        !member_body.to_string().contains("HR_Payroll"),
        "{member_body}"
    );
    assert!(!member_body.to_string().contains("'hr'"), "{member_body}");
}

#[tokio::test]
async fn legacy_assignments_can_only_be_saved_for_the_account_that_holds_them() {
    let h = harness();
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    db.execute_batch(
        "INSERT INTO FW_Account(id,email,display_name) VALUES
            (2,'member@example.test','Member'),(3,'other@example.test','Other');
         INSERT INTO FW_UserRole(account_id,role) VALUES(2,'LegacyRole'),(2,'gone:admin');
         INSERT INTO FW_AppAccess(account_id,app,can_open,can_customize) VALUES(2,'gone',1,1);",
    )
    .unwrap();
    let roles = json!(["LegacyRole", "gone:admin"]);
    let access = json!([{"appName":"gone","canOpen":true,"canCustomize":true}]);
    let (status, response) = send(
        &h.app,
        "PATCH",
        "/api/system/security/users/2",
        Some(owner()),
        Some(json!({"displayName":"Updated","roles":roles,"appAccess":access})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["roles"], roles);
    assert_eq!(response["appAccess"], access);
    assert_eq!(response["displayName"], "Updated");
    for body in [json!({"roles":roles}), json!({"appAccess":access})] {
        let (status, response) = send(
            &h.app,
            "PATCH",
            "/api/system/security/users/3",
            Some(owner()),
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
    }
    assert!(!formalys::access::app_grant(&db, 2, "gone", false).open);
    assert!(!formalys::access::has_any_customize(&db, 2, false));
    let (status, response) = send(
        &h.app,
        "PATCH",
        "/api/system/security/users/2",
        Some(owner()),
        Some(json!({"roles":[],"appAccess":[]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["roles"], json!([]));
    assert_eq!(response["appAccess"], json!([]));
}
