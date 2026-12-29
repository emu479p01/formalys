//! An instance with much script code keeps loaded workers ready. Each serves one
//! request, and they go when the metadata changes.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use js::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::Duration;
use tower::ServiceExt;

/// The script workers this test process holds.
fn workers() -> BTreeSet<u32> {
    let own = std::process::id().to_string();
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
            let field = |name: &str| status.lines().find_map(|l| l.strip_prefix(name));
            (field("PPid:")?.trim() == own && !field("State:")?.trim().starts_with('Z'))
                .then_some(pid)
        })
        .collect()
}

async fn until(what: &str, ready: impl Fn(&BTreeSet<u32>) -> bool) -> BTreeSet<u32> {
    for _ in 0..2000 {
        let now = workers();
        if ready(&now) {
            return now;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what}: {:?}", workers());
}

async fn save(app: &axum::Router, owner: &str) {
    let saved = record(app, owner, "SALES_Customer", json!({"name": "a"})).await;
    let body = saved.json();
    assert_eq!(body["name"], "a!", "{body}");
}

/// Publishes an artifact whose answer is too large for [`send`].
async fn publish_large(app: &axum::Router, owner: &str, artifact: Value) {
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri("/api/designer/artifacts")
        .header("host", HOST)
        .header("origin", ORIGIN)
        .header("cookie", format!("__Host-formalys={owner}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(artifact.to_string()))
        .unwrap();
    let address: std::net::SocketAddr = "127.8.8.8:40000".parse().unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(address));
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
}

#[tokio::test(flavor = "multi_thread")]
async fn loaded_workers_wait_for_a_request_and_go_with_the_revision() {
    let (_dir, app, owner) = owner_site("ready-workers").await;
    let code = format!(
        "kernel.events.on('SALES_Customer', 'onInserting', (e) => {{ e.record.set('name', e.record.get('name') + '!'); }});\n/*{}*/",
        "x".repeat(3 << 19)
    );
    publish_large(
        &app,
        &owner,
        json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base","layer":"DEV","code":code}),
    )
    .await;
    let ready = until("two workers wait after the publication", |w| w.len() == 2).await;
    // Both processes exist before both have loaded.
    tokio::time::sleep(Duration::from_millis(500)).await;
    save(&app, &owner).await;
    let after = until("one was used and replaced", |w| w.len() == 2 && *w != ready).await;
    assert_eq!(ready.intersection(&after).count(), 1);

    publish(
        &app,
        &owner,
        json!({"kind":"enum","name":"SALES_Kind","app":"sales","model":"Base","layer":"DEV",
            "values":[{"name":"First","value":1}]}),
    )
    .await;
    until("new workers replace the old revision's", |w| {
        w.len() == 2 && w.is_disjoint(&after)
    })
    .await;
}
