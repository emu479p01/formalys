//! Table hooks and data events on every record write: create, update, delete,
//! nested saves, encrypted fields, and what the person sees when a script refuses.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use js::*;
use serde_json::{Value, json};

/// Publishes the hook script for the sales customer table and returns the site.
async fn site_with_rules(label: &str, code: &str) -> (Dir, axum::Router, String) {
    let (dir, app, owner) = owner_site(label).await;
    publish(&app, &owner, rules(code)).await;
    (dir, app, owner)
}

fn rules(code: &str) -> Value {
    json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base","layer":"DEV","code":code})
}

async fn customers(app: &axum::Router, owner: &str) -> Vec<Value> {
    let list = send(
        app,
        "GET",
        "/api/data/SALES_Customer",
        None,
        Some(owner),
        None,
    )
    .await;
    assert_eq!(
        list.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&list.body)
    );
    assert!(list.json()["total"].is_number());
    list.json()["data"].as_array().cloned().unwrap_or_default()
}

async fn create(app: &axum::Router, owner: &str, body: Value) -> auth::Reply {
    record(app, owner, "SALES_Customer", body).await
}

#[tokio::test]
async fn a_cancelled_insert_writes_nothing_and_the_reason_is_shown() {
    let (_dir, app, owner) = site_with_rules(
        "hooks-cancel-insert",
        "kernel.events.on('SALES_Customer', 'onInserting', (e) => { if (e.record.get('name') === 'blocked') e.cancel('Customer name is reserved'); });",
    )
    .await;
    let refused = create(&app, &owner, json!({"name": "blocked"})).await;
    assert!(
        refused.status.is_client_error(),
        "{}",
        String::from_utf8_lossy(&refused.body)
    );
    assert!(
        refused.json()["error"]
            .as_str()
            .unwrap_or_default()
            .contains("Customer name is reserved")
    );
    assert!(customers(&app, &owner).await.is_empty());
    let allowed = create(&app, &owner, json!({"name": "fine"})).await;
    assert_eq!(
        allowed.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&allowed.body)
    );
}

#[tokio::test]
async fn a_validate_write_hook_that_returns_false_refuses_the_save() {
    let (_dir, app, owner) = site_with_rules(
        "hooks-validate",
        "kernel.hooks.register('SALES_Customer', { validateWrite(record) { return record.get('creditMax') >= 0; } });",
    )
    .await;
    let refused = create(&app, &owner, json!({"name": "neg", "creditMax": -1})).await;
    assert!(
        refused.status.is_client_error(),
        "{}",
        String::from_utf8_lossy(&refused.body)
    );
    assert_eq!(
        refused.json()["error"],
        "SALES_Customer: validateWrite failed"
    );
    assert!(customers(&app, &owner).await.is_empty());
}

#[tokio::test]
async fn init_value_fills_a_new_record_created_over_http() {
    let (_dir, app, owner) = site_with_rules(
        "hooks-init",
        "kernel.hooks.register('SALES_Customer', { initValue(record) { record.set('creditMax', 7); } });",
    )
    .await;
    let created = create(&app, &owner, json!({"name": "defaults"})).await;
    assert_eq!(
        created.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&created.body)
    );
    assert_eq!(
        customers(&app, &owner).await[0]["creditMax"].as_f64(),
        Some(7.0)
    );
}

#[tokio::test]
async fn a_failing_post_event_rolls_back_the_whole_save() {
    let (_dir, app, owner) = site_with_rules(
        "hooks-rollback",
        "kernel.events.on('SALES_Customer', 'onInserted', () => { throw new Error('boom'); });",
    )
    .await;
    let failed = create(&app, &owner, json!({"name": "after"})).await;
    assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
    let text = String::from_utf8_lossy(&failed.body);
    assert!(!text.contains("boom") && !text.contains("at "), "{text}");
    assert!(customers(&app, &owner).await.is_empty());
}

#[tokio::test]
async fn update_and_delete_events_can_cancel_and_the_row_stays() {
    let (_dir, app, owner) = site_with_rules(
        "hooks-update-delete",
        "kernel.events.on('SALES_Customer', 'onUpdating', (e) => { if (e.record.get('name') === 'locked') e.cancel('Locked customer'); });
         kernel.events.on('SALES_Customer', 'onDeleting', (e) => { if (e.record.get('name') === 'keep') e.cancel('Keep this one'); });",
    )
    .await;
    let locked = create(&app, &owner, json!({"name": "locked"})).await;
    let keep = create(&app, &owner, json!({"name": "keep"})).await;
    let locked_id = locked.json()["id"].as_i64().unwrap();
    let keep_id = keep.json()["id"].as_i64().unwrap();
    let locked_row = send(
        &app,
        "GET",
        &format!("/api/data/SALES_Customer/{locked_id}"),
        None,
        Some(&owner),
        None,
    )
    .await;
    let version = locked_row.json()["sys_version"].clone();
    let update = send(
        &app,
        "PATCH",
        &format!("/api/data/SALES_Customer/{locked_id}"),
        Some(json!({"sys_version": version, "creditMax": 99})),
        Some(&owner),
        None,
    )
    .await;
    assert!(
        update.status.is_client_error(),
        "{}",
        String::from_utf8_lossy(&update.body)
    );
    let delete = send(
        &app,
        "DELETE",
        &format!("/api/data/SALES_Customer/{keep_id}"),
        None,
        Some(&owner),
        None,
    )
    .await;
    assert!(
        delete.status.is_client_error(),
        "{}",
        String::from_utf8_lossy(&delete.body)
    );
    let rows = customers(&app, &owner).await;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row["name"] == "locked" || row["name"] == "keep")
    );
}

#[tokio::test]
async fn a_nested_save_that_never_ends_stops_at_the_depth_limit() {
    let (_dir, app, owner) = site_with_rules(
        "hooks-depth",
        "kernel.events.on('SALES_Customer', 'onInserted', (e) => { e.ctx.newRecord('SALES_Customer', { name: 'child' }).insert(); });",
    )
    .await;
    let failed = create(&app, &owner, json!({"name": "root"})).await;
    assert!(
        failed.status.is_server_error() || failed.status.is_client_error(),
        "{}",
        String::from_utf8_lossy(&failed.body)
    );
    assert!(customers(&app, &owner).await.is_empty());
}

#[tokio::test]
async fn an_encrypted_field_is_hidden_from_a_hook_and_cannot_be_written_by_it() {
    let (_dir, app, owner) = site_with_rules(
        "hooks-encrypted",
        "kernel.events.on('SALES_Customer', 'onInserting', (e) => { if (e.record.get('secret') !== null) e.cancel('secret visible to script'); });",
    )
    .await;
    let saved = create(
        &app,
        &owner,
        json!({"name": "hidden", "secret": "classified"}),
    )
    .await;
    assert_eq!(
        saved.status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&saved.body)
    );
    let (_dir2, app2, owner2) = site_with_rules(
        "hooks-encrypted-write",
        "kernel.events.on('SALES_Customer', 'onInserting', (e) => { e.record.set('secret', 'x'); });",
    )
    .await;
    let refused = create(&app2, &owner2, json!({"name": "writer"})).await;
    assert!(
        refused.status.is_client_error(),
        "{}",
        String::from_utf8_lossy(&refused.body)
    );
    assert!(customers(&app2, &owner2).await.is_empty());
}
