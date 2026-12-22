//! Favourites and recent items: per account, app and object, with revocation.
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

fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!("formalys-nav-{:032x}", getrandom::u64().unwrap()));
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
            tx.execute("INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1)", [])?;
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

fn member(id: i64) -> Caller {
    Caller {
        account_id: id,
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    }
}

/// Sales app with eleven open items, one hidden item, and a role that can read the form.
async fn seed_sales(h: &Harness) {
    let mut items: Vec<Value> = (0..11)
        .map(|n| json!({"id": format!("c{n}"), "label": format!("Item {n}"), "target": {"type":"form","name":"SALES_CustomerForm"}}))
        .collect();
    items.push(json!({"id": "h", "label": "Hidden", "hidden": true, "target": {"type":"form","name":"SALES_CustomerForm"}}));
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer"}),
        json!({"kind":"privilege","name":"SALES_Read","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[{"table":"SALES_Customer","read":true,"create":true,"update":true,"delete":true}],"forms":["SALES_CustomerForm"]}),
        json!({"kind":"duty","name":"SALES_Duty","app":"sales","model":"Custom","layer":"CUS","privileges":["SALES_Read"]}),
        json!({"kind":"role","name":"SALES_Role","app":"sales","model":"Custom","layer":"DEV","duties":["SALES_Duty"]}),
        json!({"kind":"menu","name":"SALES_Menu","app":"sales","model":"Custom","layer":"CUS","items":items}),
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

/// Create a member, then give or take away the sales role and app access.
async fn member_with(h: &Harness, can_open: bool) -> Caller {
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({"username":"member@example.test","password":"member-password-12"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let caller = member(created["id"].as_i64().unwrap());
    if can_open {
        let (status, body) = send(
            &h.app,
            "PATCH",
            &format!("/api/system/security/users/{}", caller.account_id),
            Some(owner()),
            Some(json!({
                "roles": ["SALES_Role"],
                "appAccess": [{"appName":"sales","canOpen":true,"canCustomize":false}]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    caller
}

fn key(item: &str) -> Value {
    json!({"menuName": "SALES_Menu", "itemId": item})
}

fn row_count(h: &Harness) -> i64 {
    rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM FW_NavigationItem", [], |row| {
            row.get(0)
        })
        .unwrap()
}

fn item_ids(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|row| row["itemId"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_person_without_access_sees_nothing_and_changes_nothing() {
    let h = harness();
    seed_sales(&h).await;
    let who = member_with(&h, false).await;
    let (status, prefs) = send(
        &h.app,
        "GET",
        "/api/navigation/preferences",
        Some(who.clone()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{prefs}");
    assert_eq!(prefs, json!({"favorites": [], "recent": []}));
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/navigation/recent",
        Some(who.clone()),
        Some(key("c0")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = send(
        &h.app,
        "PUT",
        "/api/navigation/favorites/SALES_Menu/c0",
        Some(who.clone()),
        Some(json!({"favorite": true})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A hidden item and a missing item get the same answer, so nothing about the menu leaks.
    let (hidden_status, hidden) = send(
        &h.app,
        "POST",
        "/api/navigation/recent",
        Some(who.clone()),
        Some(key("h")),
    )
    .await;
    let (missing_status, missing) = send(
        &h.app,
        "POST",
        "/api/navigation/recent",
        Some(who),
        Some(key("nope")),
    )
    .await;
    assert_eq!((hidden_status, hidden), (missing_status, missing));
    assert_eq!(row_count(&h), 0);
}

#[tokio::test]
async fn a_person_with_access_gets_recent_items_newest_first_and_favourites() {
    let h = harness();
    seed_sales(&h).await;
    let who = member_with(&h, true).await;
    for item in ["c0", "c1", "c2"] {
        let (status, body) = send(
            &h.app,
            "POST",
            "/api/navigation/recent",
            Some(who.clone()),
            Some(key(item)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    send(
        &h.app,
        "POST",
        "/api/navigation/recent",
        Some(who.clone()),
        Some(key("c0")),
    )
    .await;
    let (status, _) = send(
        &h.app,
        "PUT",
        "/api/navigation/favorites/SALES_Menu/c2",
        Some(who.clone()),
        Some(json!({"favorite": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, prefs) = send(
        &h.app,
        "GET",
        "/api/navigation/preferences",
        Some(who.clone()),
        None,
    )
    .await;
    assert_eq!(item_ids(&prefs["recent"]), ["c0", "c2", "c1"]);
    assert_eq!(item_ids(&prefs["favorites"]), ["c2"]);
    assert_eq!(prefs["favorites"][0]["app"], "sales");
    assert!(
        prefs["recent"][0]["lastOpenedAt"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    // Another person has a separate list.
    let other = member_with_second(&h).await;
    let (_, other_prefs) = send(
        &h.app,
        "GET",
        "/api/navigation/preferences",
        Some(other),
        None,
    )
    .await;
    assert_eq!(other_prefs, json!({"favorites": [], "recent": []}));
}

async fn member_with_second(h: &Harness) -> Caller {
    let (status, created) = send(
        &h.app,
        "POST",
        "/api/system/security/users",
        Some(owner()),
        Some(json!({"username":"second@example.test","password":"second-password-12"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_i64().unwrap();
    send(
        &h.app,
        "PATCH",
        &format!("/api/system/security/users/{id}"),
        Some(owner()),
        Some(json!({"roles": ["SALES_Role"], "appAccess": [{"appName":"sales","canOpen":true,"canCustomize":false}]})),
    )
    .await;
    Caller {
        account_id: id,
        email: "second@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    }
}

#[tokio::test]
async fn recent_keeps_ten_per_app_and_a_favourite_outside_the_window_stays() {
    let h = harness();
    seed_sales(&h).await;
    let who = member_with(&h, true).await;
    send(
        &h.app,
        "PUT",
        "/api/navigation/favorites/SALES_Menu/c0",
        Some(who.clone()),
        Some(json!({"favorite": true})),
    )
    .await;
    for n in 0..11 {
        let (status, _) = send(
            &h.app,
            "POST",
            "/api/navigation/recent",
            Some(who.clone()),
            Some(key(&format!("c{n}"))),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
    let (_, prefs) = send(
        &h.app,
        "GET",
        "/api/navigation/preferences",
        Some(who),
        None,
    )
    .await;
    let recent = item_ids(&prefs["recent"]);
    assert_eq!(recent.len(), 10);
    assert!(!recent.contains(&"c0".to_string()));
    assert_eq!(item_ids(&prefs["favorites"]), ["c0"]);
    assert_eq!(prefs["favorites"][0]["lastOpenedAt"], Value::Null);
}

#[tokio::test]
async fn a_forged_app_or_an_anonymous_caller_is_refused() {
    let h = harness();
    seed_sales(&h).await;
    let who = member_with(&h, true).await;
    let (status, _) = send(
        &h.app,
        "POST",
        "/api/navigation/recent",
        Some(who.clone()),
        Some(json!({"menuName":"SALES_Menu","itemId":"c0","app":"hr"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for (method, path, body) in [
        ("GET", "/api/navigation/preferences", None),
        ("POST", "/api/navigation/recent", Some(key("c0"))),
        (
            "PUT",
            "/api/navigation/favorites/SALES_Menu/c0",
            Some(json!({"favorite": true})),
        ),
    ] {
        let (status, _) = send(&h.app, method, path, None, body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
}

#[tokio::test]
async fn revoked_access_removes_rows_on_the_next_request() {
    let h = harness();
    seed_sales(&h).await;
    let who = member_with(&h, true).await;
    send(
        &h.app,
        "POST",
        "/api/navigation/recent",
        Some(who.clone()),
        Some(key("c1")),
    )
    .await;
    send(
        &h.app,
        "PUT",
        "/api/navigation/favorites/SALES_Menu/c2",
        Some(who.clone()),
        Some(json!({"favorite": true})),
    )
    .await;
    assert_eq!(row_count(&h), 2);
    send(
        &h.app,
        "PATCH",
        &format!("/api/system/security/users/{}", who.account_id),
        Some(owner()),
        Some(json!({"roles": [], "appAccess": []})),
    )
    .await;
    let (_, prefs) = send(
        &h.app,
        "GET",
        "/api/navigation/preferences",
        Some(who),
        None,
    )
    .await;
    assert_eq!(prefs, json!({"favorites": [], "recent": []}));
    assert_eq!(row_count(&h), 0);
}

#[tokio::test]
async fn deleting_a_person_removes_their_favourites() {
    let h = harness();
    seed_sales(&h).await;
    let who = member_with(&h, true).await;
    send(
        &h.app,
        "PUT",
        "/api/navigation/favorites/SALES_Menu/c3",
        Some(who.clone()),
        Some(json!({"favorite": true})),
    )
    .await;
    let (status, body) = send(
        &h.app,
        "DELETE",
        &format!("/api/system/security/users/{}", who.account_id),
        Some(owner()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(row_count(&h), 0);
}
