//! The script check of a change runs without the database lock. Others can save
//! meanwhile, and a change made during the check is never overtaken by it.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/held.rs"]
mod held;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use held::Held;
use js::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn rules(code: &str) -> Value {
    json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base","layer":"DEV","code":code})
}

fn kind(name: &str) -> Value {
    json!({"kind":"enum","name":name,"app":"sales","model":"Base","layer":"DEV",
        "values":[{"name":"First","value":1}]})
}

/// A site that already runs a hook on every save.
async fn site(label: &str) -> (Dir, axum::Router, String) {
    let (dir, app, owner) = owner_site(label).await;
    publish(
        &app,
        &owner,
        rules("kernel.events.on('SALES_Customer', 'onInserting', (e) => {});"),
    )
    .await;
    (dir, app, owner)
}

async fn revision(app: &axum::Router, owner: &str) -> Value {
    send(
        app,
        "GET",
        "/api/designer/snapshot",
        None,
        Some(owner),
        None,
    )
    .await
    .json()["revision"]
        .clone()
}

fn post(
    app: &axum::Router,
    session: &str,
    path: &'static str,
    body: Value,
) -> tokio::task::JoinHandle<Reply> {
    let (app, session) = (app.clone(), session.to_string());
    tokio::spawn(async move { send(&app, "POST", path, Some(body), Some(&session), None).await })
}

async fn preview(app: &axum::Router, owner: &str) -> tokio::task::JoinHandle<Reply> {
    let code = "kernel.events.on('SALES_Customer', 'onUpdating', (e) => {});";
    let set = json!({"version":1,"baseRevision":revision(app, owner).await,"source":"designer",
        "operations":[{"op":"upsert","kind":"script","name":"SALES_Rules","artifact":rules(code)}]});
    post(app, owner, "/api/designer/change-sets/validate", set)
}

fn apply(app: &axum::Router, owner: &str, previewed: &Reply) -> tokio::task::JoinHandle<Reply> {
    assert_eq!(previewed.status, StatusCode::OK, "{}", previewed.json());
    post(
        app,
        owner,
        "/api/designer/change-sets/apply",
        json!({"previewId": previewed.json()["previewId"], "confirmation": true, "confirmHighRisk": true}),
    )
}

async fn replace(app: &axum::Router, owner: &str, artifact: Value) {
    let path = "/api/designer/artifacts/script/SALES_Rules?app=sales&model=Base";
    let reply = send(app, "PUT", path, Some(artifact), Some(owner), None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
}

async fn saves(app: &axum::Router, owner: &str) {
    let saved = tokio::time::timeout(
        Duration::from_secs(4),
        record(app, owner, "SALES_Customer", json!({"name": "a"})),
    )
    .await
    .expect("a save waited for the script check");
    assert_eq!(
        saved.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&saved.body)
    );
}

fn disable_accounts(dir: &Dir) {
    let db = rusqlite::Connection::open(dir.path().join("web.db")).unwrap();
    db.execute("UPDATE FW_Account SET enabled=0", []).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_is_saved_while_a_preview_is_checked() {
    let (dir, app, owner) = site("check-preview-save").await;
    let held = Held::next_check(dir.path());
    let previewed = preview(&app, &owner).await;
    held.wait().await;
    saves(&app, &owner).await;
    assert!(!previewed.is_finished());
    held.release.send(()).unwrap();
    let reply = previewed.await.unwrap();
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    assert!(reply.json()["previewId"].is_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_change_during_the_check_makes_the_preview_stale() {
    let (dir, app, owner) = site("check-preview-stale").await;
    let held = Held::next_check(dir.path());
    let previewed = preview(&app, &owner).await;
    held.wait().await;
    publish(&app, &owner, kind("SALES_Kind")).await;
    held.release.send(()).unwrap();
    let reply = previewed.await.unwrap();
    assert_ne!(reply.status, StatusCode::OK, "{}", reply.json());
    assert!(reply.json()["previewId"].is_null(), "{}", reply.json());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_right_lost_during_the_check_refuses_the_preview() {
    let (dir, app, owner) = site("check-preview-right").await;
    let held = Held::next_check(dir.path());
    let previewed = preview(&app, &owner).await;
    held.wait().await;
    disable_accounts(&dir);
    held.release.send(()).unwrap();
    let reply = previewed.await.unwrap();
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{}", reply.json());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_change_during_the_check_of_a_confirmation_applies_nothing() {
    let (dir, app, owner) = site("check-apply-stale").await;
    let previewed = preview(&app, &owner).await.await.unwrap();
    let held = Held::next_check(dir.path());
    let applied = apply(&app, &owner, &previewed);
    held.wait().await;
    saves(&app, &owner).await;
    publish(&app, &owner, kind("SALES_Kind")).await;
    let before = revision(&app, &owner).await;
    held.release.send(()).unwrap();
    let reply = applied.await.unwrap();
    assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.json());
    assert_eq!(reply.json()["code"], "stale_revision");
    assert_eq!(revision(&app, &owner).await, before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_right_lost_during_the_check_of_a_confirmation_applies_nothing() {
    let (dir, app, owner) = site("check-apply-right").await;
    let previewed = preview(&app, &owner).await.await.unwrap();
    let held = Held::next_check(dir.path());
    let applied = apply(&app, &owner, &previewed);
    held.wait().await;
    disable_accounts(&dir);
    held.release.send(()).unwrap();
    let reply = applied.await.unwrap();
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{}", reply.json());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_during_the_check_of_a_confirmation_applies_nothing() {
    let (dir, app, owner) = site("check-apply-sign-out").await;
    let previewed = preview(&app, &owner).await.await.unwrap();
    let held = Held::next_check(dir.path());
    let applied = apply(&app, &owner, &previewed);
    held.wait().await;
    let out = post(&app, &owner, "/api/logout", json!({})).await.unwrap();
    assert!(out.status.is_success(), "{}", out.status);
    held.release.send(()).unwrap();
    let reply = applied.await.unwrap();
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{}", reply.json());
    let db = rusqlite::Connection::open(dir.path().join("web.db")).unwrap();
    let changed: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM FW_Artifact WHERE json LIKE '%onUpdating%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(changed, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_package_preview_is_stale_when_its_code_is_published_during_the_check() {
    let (dir, app, owner) = site("check-package-stale").await;
    let old = rules("kernel.events.on('SALES_Customer', 'onInserting', (e) => {});");
    let new = rules("kernel.events.on('SALES_Customer', 'onUpdating', (e) => {});");
    replace(&app, &owner, new.clone()).await;
    let package = send(
        &app,
        "GET",
        "/api/designer/packages/app/sales/export",
        None,
        Some(&owner),
        None,
    )
    .await
    .json();
    replace(&app, &owner, old).await;
    let held = Held::next_check(dir.path());
    let previewed = post(
        &app,
        &owner,
        "/api/designer/packages/import/preview",
        package,
    );
    held.wait().await;
    replace(&app, &owner, new).await;
    held.release.send(()).unwrap();
    let reply = previewed.await.unwrap();
    assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.json());
    assert_eq!(reply.json()["code"], "stale_revision");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_is_saved_while_code_published_directly_is_checked() {
    let (dir, app, owner) = site("check-create-save").await;
    let held = Held::next_check(dir.path());
    let made = post(&app, &owner, "/api/designer/artifacts", kind("SALES_Kind"));
    held.wait().await;
    saves(&app, &owner).await;
    held.release.send(()).unwrap();
    let reply = made.await.unwrap();
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.json());
}

async fn with_token(
    app: &axum::Router,
    token: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri(path)
        .header("host", HOST)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let address: std::net::SocketAddr = "127.9.9.9:40000".parse().unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(address));
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_is_saved_while_a_staged_change_is_checked() {
    let (dir, app, owner) = site("check-staged-save").await;
    let minted = send(
        &app,
        "POST",
        "/api/system/ai-tokens",
        Some(json!({"name":"tool","apps":["sales"],"scopes":["inspect","propose"]})),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(minted.status, StatusCode::CREATED, "{}", minted.json());
    let token = minted.json()["token"].as_str().unwrap().to_string();
    let workspace = {
        use tower::ServiceExt;
        let mut request = axum::http::Request::builder()
            .uri("/api/v1/ai/workspace")
            .header("host", HOST)
            .header("authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let address: std::net::SocketAddr = "127.9.9.9:40000".parse().unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(address));
        let response = app.clone().oneshot(request).await.unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let artifact = rules("kernel.events.on('SALES_Customer', 'onUpdating', (e) => {});");
    let set = json!({"version":1,"baseRevision":workspace["revision"],
        "operations":[{"op":"upsert","kind":"script","name":"SALES_Rules","artifact":artifact}]});
    let held = Held::next_check(dir.path());
    let staged = {
        let app = app.clone();
        tokio::spawn(async move { with_token(&app, &token, "/api/v1/ai/proposals", set).await })
    };
    held.wait().await;
    saves(&app, &owner).await;
    held.release.send(()).unwrap();
    let (status, body) = staged.await.unwrap();
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// An exported package whose code differs from what the site runs afterwards.
async fn package_of_new_code(app: &axum::Router, owner: &str) -> Value {
    replace(
        app,
        owner,
        rules("kernel.events.on('SALES_Customer', 'onUpdating', (e) => {});"),
    )
    .await;
    let package = send(
        app,
        "GET",
        "/api/designer/packages/app/sales/export",
        None,
        Some(owner),
        None,
    )
    .await
    .json();
    replace(
        app,
        owner,
        rules("kernel.events.on('SALES_Customer', 'onInserting', (e) => {});"),
    )
    .await;
    package
}

const IMPORT: &str = "/api/designer/packages/import/preview";

#[tokio::test(flavor = "multi_thread")]
async fn a_record_is_saved_while_a_package_is_prepared_and_confirmed() {
    let (dir, app, owner) = site("check-package-save").await;
    let package = package_of_new_code(&app, &owner).await;
    let held = Held::next_check(dir.path());
    let previewed = post(&app, &owner, IMPORT, package);
    held.wait().await;
    saves(&app, &owner).await;
    held.release.send(()).unwrap();
    let previewed = previewed.await.unwrap();
    let held = Held::next_check(dir.path());
    let applied = apply(&app, &owner, &previewed);
    held.wait().await;
    saves(&app, &owner).await;
    held.release.send(()).unwrap();
    let reply = applied.await.unwrap();
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_during_the_preparation_of_a_package_keeps_no_preview() {
    let (dir, app, owner) = site("check-package-sign-out").await;
    let package = package_of_new_code(&app, &owner).await;
    let held = Held::next_check(dir.path());
    let previewed = post(&app, &owner, IMPORT, package);
    held.wait().await;
    let out = post(&app, &owner, "/api/logout", json!({})).await.unwrap();
    assert!(out.status.is_success(), "{}", out.status);
    held.release.send(()).unwrap();
    let reply = previewed.await.unwrap();
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{}", reply.json());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_confirmations_of_one_preview_apply_once() {
    let (dir, app, owner) = site("check-apply-twice").await;
    let previewed = preview(&app, &owner).await.await.unwrap();
    let count = || {
        let db = rusqlite::Connection::open(dir.path().join("web.db")).unwrap();
        db.query_row("SELECT COUNT(*) FROM FW_ChangeSetAudit", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
    };
    let before = count();
    let held = Held::next_check(dir.path());
    let first = apply(&app, &owner, &previewed);
    held.wait().await;
    let second = apply(&app, &owner, &previewed);
    tokio::time::sleep(Duration::from_millis(100)).await;
    held.release.send(()).unwrap();
    let first = first.await.unwrap();
    assert_eq!(first.status, StatusCode::OK, "{}", first.json());
    let second = second.await.unwrap();
    assert_eq!(second.status, StatusCode::GONE, "{}", second.json());
    assert_eq!(count(), before + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn large_work_runs_one_at_a_time_and_saves_go_on() {
    let (dir, app, owner) = site("check-one-at-a-time").await;
    let package = package_of_new_code(&app, &owner).await;
    let started = Arc::new(AtomicUsize::new(0));
    let (release, release_in) = channel::<()>();
    let (count, release_in) = (started.clone(), Mutex::new(release_in));
    formalys::js::test_seam::on_check(dir.path(), move || {
        if count.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = release_in
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(30));
        }
    });
    let first = post(&app, &owner, IMPORT, package.clone());
    for _ in 0..3000 {
        if started.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let second = post(&app, &owner, IMPORT, package);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(started.load(Ordering::SeqCst), 1, "the previews overlap");
    saves(&app, &owner).await;
    assert!(!second.is_finished());
    release.send(()).unwrap();
    for preview in [first, second] {
        let reply = preview.await.unwrap();
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_that_cannot_run_is_told_only_for_an_unchanged_workspace() {
    let (dir, app, owner) = site("check-error-stale").await;
    let previewed = preview(&app, &owner).await.await.unwrap();
    formalys::js::test_seam::no_worker(dir.path());
    let held = Held::next_check(dir.path());
    let applied = apply(&app, &owner, &previewed);
    held.wait().await;
    publish(&app, &owner, kind("SALES_Kind")).await;
    held.release.send(()).unwrap();
    let reply = applied.await.unwrap();
    assert_eq!(reply.json()["code"], "stale_revision", "{}", reply.json());

    let held = Held::next_check(dir.path());
    let previewed = preview(&app, &owner).await;
    held.wait().await;
    publish(&app, &owner, kind("SALES_Other")).await;
    held.release.send(()).unwrap();
    let reply = previewed.await.unwrap();
    assert_eq!(reply.json()["code"], "stale_revision", "{}", reply.json());

    let reply = preview(&app, &owner).await.await.unwrap();
    assert_eq!(
        reply.json()["code"],
        "script_check_unavailable",
        "{}",
        reply.json()
    );
}

/// A grant on an encrypted field can be given after a preview. No confirmation
/// can miss it: any change of a function is high risk already.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_a_function_always_needs_the_high_risk_confirmation() {
    let (_dir, app, owner) = site("check-function-risk").await;
    let function = |code: &str| {
        json!({"kind":"function","name":"SALES_Fn","app":"sales","model":"Base","layer":"DEV",
            "code":code})
    };
    publish(&app, &owner, function("return 1;")).await;
    let set = json!({"version":1,"baseRevision":revision(&app, &owner).await,"source":"designer",
        "operations":[{"op":"upsert","kind":"function","name":"SALES_Fn",
            "artifact":function("return 2;")}]});
    let previewed = post(&app, &owner, "/api/designer/change-sets/validate", set)
        .await
        .unwrap();
    assert_eq!(previewed.json()["diff"][0]["highRisk"], true);
    let reply = post(
        &app,
        &owner,
        "/api/designer/change-sets/apply",
        json!({"previewId": previewed.json()["previewId"], "confirmation": true}),
    )
    .await
    .unwrap();
    assert_eq!(reply.json()["code"], "high_risk", "{}", reply.json());
}
