//! Generated permission matrix. Expected results come from EXPECTED, not from the engine.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";

#[derive(Clone, Copy)]
enum Expect {
    Allow,
    Deny,
    Pending,
}

struct Row {
    persona: &'static str,
    action: &'static str,
    app: &'static str,
    expect: Expect,
}

/// Source of truth for the matrix. Pending rows are unbuilt routes and never count as passing.
const EXPECTED: &[Row] = &[
    Row {
        persona: "owner",
        action: "read",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "owner",
        action: "create",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "owner",
        action: "update",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "owner",
        action: "delete",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "owner",
        action: "lookup",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "owner",
        action: "design",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "owner",
        action: "read",
        app: "other",
        expect: Expect::Allow,
    },
    Row {
        persona: "owner",
        action: "design",
        app: "other",
        expect: Expect::Allow,
    },
    Row {
        persona: "member_access",
        action: "read",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "member_access",
        action: "create",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "member_access",
        action: "update",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "member_access",
        action: "delete",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "member_access",
        action: "lookup",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "member_access",
        action: "design",
        app: "same",
        expect: Expect::Deny,
    },
    Row {
        persona: "member_access",
        action: "read",
        app: "other",
        expect: Expect::Deny,
    },
    Row {
        persona: "open_only",
        action: "read",
        app: "same",
        expect: Expect::Deny,
    },
    Row {
        persona: "open_only",
        action: "create",
        app: "same",
        expect: Expect::Deny,
    },
    Row {
        persona: "privilege_only",
        action: "read",
        app: "same",
        expect: Expect::Deny,
    },
    Row {
        persona: "customize_only",
        action: "read",
        app: "same",
        expect: Expect::Deny,
    },
    Row {
        persona: "customize_only",
        action: "design",
        app: "same",
        expect: Expect::Allow,
    },
    Row {
        persona: "customize_only",
        action: "design",
        app: "other",
        expect: Expect::Deny,
    },
    Row {
        persona: "disabled",
        action: "read",
        app: "same",
        expect: Expect::Deny,
    },
    Row {
        persona: "anonymous",
        action: "read",
        app: "same",
        expect: Expect::Deny,
    },
    Row {
        persona: "anonymous",
        action: "create",
        app: "same",
        expect: Expect::Deny,
    },
    Row {
        persona: "owner",
        action: "export",
        app: "same",
        expect: Expect::Pending,
    },
    Row {
        persona: "owner",
        action: "report",
        app: "same",
        expect: Expect::Pending,
    },
    Row {
        persona: "owner",
        action: "view",
        app: "same",
        expect: Expect::Pending,
    },
    Row {
        persona: "owner",
        action: "function",
        app: "same",
        expect: Expect::Pending,
    },
    Row {
        persona: "member_access",
        action: "export",
        app: "same",
        expect: Expect::Pending,
    },
    Row {
        persona: "member_access",
        action: "report",
        app: "same",
        expect: Expect::Pending,
    },
    Row {
        persona: "member_access",
        action: "view",
        app: "same",
        expect: Expect::Pending,
    },
    Row {
        persona: "member_access",
        action: "function",
        app: "same",
        expect: Expect::Pending,
    },
];

fn owner() -> Caller {
    Caller {
        account_id: 1,
        email: "owner@example.test".into(),
        is_owner: true,
        signed_in_at: 1,
    }
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
) -> StatusCode {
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
    app.clone().oneshot(request).await.unwrap().status()
}

async fn send_json(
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
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn permission_matrix_matches_the_expected_table() {
    let dir = std::env::temp_dir().join(format!(
        "formalys-matrix-{:032x}",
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
                "INSERT INTO FW_AuthConfig(id, mode, owner_email) VALUES(1,'local','owner@example.test')",
                [],
            )?;
            tx.execute(
                "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner')",
                [],
            )?;
            tx.execute("INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1)", [])?;
            Ok(())
        },
    )
    .unwrap();
    let app = app::build(AppState::new(
        InstanceInfo {
            name: "test".into(),
            environment: Environment::Dev,
            origin: ORIGIN.into(),
            state_dir: dir.clone(),
        },
        db,
    ));
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"app","name":"stock","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"table","name":"STOCK_Item","app":"stock","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"privilege","name":"SALES_All","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Customer","read":true,"create":true,"update":true,"delete":true}]}),
        json!({"kind":"role","name":"SALES_Role","app":"sales","model":"Custom","layer":"CUS","privileges":["SALES_All"]}),
    ] {
        assert_eq!(
            send(
                &app,
                "POST",
                "/api/designer/artifacts",
                Some(owner()),
                Some(artifact)
            )
            .await,
            StatusCode::CREATED
        );
    }
    let _ = send(
        &app,
        "POST",
        "/api/data/STOCK_Item",
        Some(owner()),
        Some(json!({"name":"B"})),
    )
    .await;

    let mut ids = std::collections::HashMap::new();
    for (persona, roles, access) in [
        (
            "member_access",
            json!(["SALES_Role"]),
            json!([{"appName":"sales","canOpen":true,"canCustomize":false}]),
        ),
        (
            "open_only",
            json!([]),
            json!([{"appName":"sales","canOpen":true,"canCustomize":false}]),
        ),
        ("privilege_only", json!(["SALES_Role"]), json!([])),
        (
            "customize_only",
            json!([]),
            json!([{"appName":"sales","canOpen":false,"canCustomize":true}]),
        ),
        (
            "disabled",
            json!(["SALES_Role"]),
            json!([{"appName":"sales","canOpen":true,"canCustomize":false}]),
        ),
    ] {
        let (status, created) = send_json(
            &app,
            "POST",
            "/api/system/security/users",
            Some(owner()),
            Some(json!({
                "email": format!("{persona}@example.test"),
                "password": "member-password-12",
                "roles": roles,
                "appAccess": access
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        ids.insert(persona, created["id"].as_i64().unwrap());
    }
    send(
        &app,
        "PATCH",
        &format!("/api/system/security/users/{}", ids["disabled"]),
        Some(owner()),
        Some(json!({"enabled": false})),
    )
    .await;

    let mut pending = Vec::new();
    for row in EXPECTED {
        if matches!(row.expect, Expect::Pending) {
            pending.push(format!("{} {} {}", row.persona, row.action, row.app));
            let path = match row.action {
                "export" => "/api/data/SALES_Customer/export",
                "report" => "/api/report/SALES_Report/pdf",
                "view" => "/api/views/SALES_View/data",
                "function" => "/api/action/SALES_Fn",
                _ => unreachable!(),
            };
            let method = if row.action == "function" {
                "POST"
            } else {
                "GET"
            };
            let status = send(&app, method, path, Some(owner()), None).await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "pending route {path} must stay unbuilt"
            );
            continue;
        }
        let table = if row.app == "same" {
            "SALES_Customer"
        } else {
            "STOCK_Item"
        };
        let caller = match row.persona {
            "owner" => Some(owner()),
            "anonymous" => None,
            "disabled" => Some(Caller {
                account_id: ids["disabled"],
                email: "disabled@example.test".into(),
                is_owner: false,
                signed_in_at: 1,
            }),
            other => Some(Caller {
                account_id: ids[other],
                email: format!("{other}@example.test"),
                is_owner: false,
                signed_in_at: 1,
            }),
        };
        // Disabled accounts are refused by identity on a real session. Injected
        // callers skip that gate, so the matrix treats a disabled persona as
        // having no remaining grant after the account is disabled: the next
        // data request still evaluates Open and privilege from the database.
        let status = match row.action {
            "read" => send(&app, "GET", &format!("/api/data/{table}"), caller, None).await,
            "create" => {
                send(
                    &app,
                    "POST",
                    &format!("/api/data/{table}"),
                    caller,
                    Some(json!({"name":"N"})),
                )
                .await
            }
            "update" => {
                let (_, created) = send_json(
                    &app,
                    "POST",
                    &format!("/api/data/{table}"),
                    Some(owner()),
                    Some(json!({"name":"U0"})),
                )
                .await;
                send(
                    &app,
                    "PATCH",
                    &format!("/api/data/{table}/{}", created["id"]),
                    caller,
                    Some(json!({"sys_version":1,"name":"U"})),
                )
                .await
            }
            "delete" => {
                let (_, created) = send_json(
                    &app,
                    "POST",
                    &format!("/api/data/{table}"),
                    Some(owner()),
                    Some(json!({"name":"D0"})),
                )
                .await;
                send(
                    &app,
                    "DELETE",
                    &format!("/api/data/{table}/{}", created["id"]),
                    caller,
                    None,
                )
                .await
            }
            "lookup" => {
                send(
                    &app,
                    "GET",
                    &format!("/api/data/{table}?lookup=1"),
                    caller,
                    None,
                )
                .await
            }
            "design" => {
                let target = if row.app == "same" {
                    "SALES_Customer"
                } else {
                    "STOCK_Item"
                };
                send(
                    &app,
                    "GET",
                    &format!("/api/designer/customization/table/{target}"),
                    caller,
                    None,
                )
                .await
            }
            other => panic!("unknown action {other}"),
        };
        let allowed = status.is_success();
        match row.expect {
            Expect::Allow => assert!(
                allowed,
                "{} {} {} => {status}",
                row.persona, row.action, row.app
            ),
            Expect::Deny => assert!(
                !allowed,
                "{} {} {} => {status}",
                row.persona, row.action, row.app
            ),
            Expect::Pending => unreachable!(),
        }
    }
    assert!(!pending.is_empty(), "pending rows must be listed");
    let _ = std::fs::remove_dir_all(dir);
}
