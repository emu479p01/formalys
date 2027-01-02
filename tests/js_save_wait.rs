//! A save does not wait for a script worker that another request is loading, and
//! a save no script listens to needs none.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use js::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Tests share the script workers of one process, so they run one at a time.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const MARK: &str = "kernel.events.on('SALES_Customer', 'onInserting', (e) => { e.record.set('name', e.record.get('name') + '!'); });";

fn table(name: &str, fields: Value) -> Value {
    json!({"kind":"table","name":name,"app":"sales","model":"Base","layer":"DEV","fields":fields})
}

fn script(code: &str) -> Value {
    json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base","layer":"DEV","code":code})
}

/// Enough code that loaded workers are kept ready.
fn large(code: &str) -> String {
    format!("{code}\n/*{}*/", "x".repeat(3 << 19))
}

async fn publish_large(app: &axum::Router, owner: &str, code: &str) {
    let made = send_large(app, owner, script(&large(code))).await;
    assert_eq!(made, StatusCode::CREATED);
}

async fn site(label: &str) -> (Dir, axum::Router, String) {
    let (dir, app, owner) = owner_site(label).await;
    publish(
        &app,
        &owner,
        table("SALES_Note", json!([{"name":"text","type":"string"}])),
    )
    .await;
    (dir, app, owner)
}

/// Holds the first worker loaded ahead of a write, and counts all of them.
struct Ahead {
    loaded: Arc<AtomicUsize>,
    held: Receiver<()>,
    release: Sender<()>,
}

impl Ahead {
    fn watch(dir: &Dir, hold: bool) -> Self {
        let loaded = Arc::new(AtomicUsize::new(0));
        let (held_in, held) = channel();
        let (release, release_in) = channel::<()>();
        let first = Mutex::new(hold.then_some((held_in, release_in)));
        let count = loaded.clone();
        formalys::js::test_seam::on_ready(dir.path(), move || {
            count.fetch_add(1, Ordering::SeqCst);
            let first = first.lock().unwrap().take();
            if let Some((held, release)) = first {
                held.send(()).unwrap();
                let _ = release.recv_timeout(Duration::from_secs(20));
            }
        });
        Self {
            loaded,
            held,
            release,
        }
    }

    async fn held(&self) {
        for _ in 0..1000 {
            if self.held.try_recv().is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no worker was loaded ahead of a write");
    }
}

fn saving(app: &axum::Router, owner: &str, name: &str) -> tokio::task::JoinHandle<Reply> {
    let (app, owner, body) = (app.clone(), owner.to_string(), json!({"name": name}));
    tokio::spawn(async move { record(&app, &owner, "SALES_Customer", body).await })
}

/// A save of a table without listeners, which must not wait.
async fn note(app: &axum::Router, owner: &str) {
    let saved = tokio::time::timeout(
        Duration::from_secs(5),
        record(app, owner, "SALES_Note", json!({"text": "n"})),
    )
    .await
    .expect("the save waited");
    assert_eq!(saved.status, StatusCode::CREATED, "{}", saved.json());
}

async fn named(app: &axum::Router, owner: &str, expected: &str) {
    let saved = record(app, owner, "SALES_Customer", json!({"name": "a"})).await;
    assert_eq!(saved.json()["name"], expected, "{}", saved.json());
}

async fn put(app: &axum::Router, owner: &str, code: &str) {
    let saved = send(
        app,
        "PUT",
        "/api/designer/artifacts/script/SALES_Rules",
        Some(script(code)),
        Some(owner),
        None,
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.json());
}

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

async fn spares_ready() -> BTreeSet<u32> {
    for _ in 0..2000 {
        if workers().len() == 2 {
            // Both processes exist before both have loaded.
            tokio::time::sleep(Duration::from_millis(700)).await;
            return workers();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no spare workers: {:?}", workers());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_save_nothing_listens_to_takes_no_worker() {
    let _one = ONE.lock().await;
    let (dir, app, owner) = site("save-no-listener").await;
    publish_large(&app, &owner, MARK).await;
    let ready = spares_ready().await;
    let ahead = Ahead::watch(&dir, false);
    for _ in 0..3 {
        note(&app, &owner).await;
    }
    assert_eq!(workers(), ready);
    assert_eq!(ahead.loaded.load(Ordering::SeqCst), 0);
    // A publication that leaves the scripts alone leaves that knowledge too.
    publish(
        &app,
        &owner,
        json!({"kind":"enum","name":"SALES_Kind","app":"sales","model":"Base","layer":"DEV",
            "values":[{"name":"First","value":1}]}),
    )
    .await;
    note(&app, &owner).await;
    assert_eq!(ahead.loaded.load(Ordering::SeqCst), 0);
    named(&app, &owner, "a!").await;
    assert_eq!(ahead.loaded.load(Ordering::SeqCst), 1);
}

/// For an artifact whose answer is too large for [`send`].
async fn send_large(app: &axum::Router, owner: &str, artifact: Value) -> StatusCode {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri("/api/designer/artifacts")
        .header("host", HOST)
        .header("origin", ORIGIN)
        .header("cookie", format!("__Host-formalys={owner}"))
        .header("content-type", "application/json")
        .body(axum::body::Body::from(artifact.to_string()))
        .unwrap();
    let address: std::net::SocketAddr = "127.8.8.9:40000".parse().unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(address));
    app.clone().oneshot(request).await.unwrap().status()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listener_of_a_new_publication_runs_on_the_next_save() {
    let _one = ONE.lock().await;
    let (_dir, app, owner) = site("save-new-listener").await;
    publish_large(
        &app,
        &owner,
        "kernel.events.on('SALES_Note', 'onInserting', (e) => {});",
    )
    .await;
    named(&app, &owner, "a").await;
    named(&app, &owner, "a").await;
    put(&app, &owner, MARK).await;
    named(&app, &owner, "a!").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_loaded_before_a_publication_is_not_used_after_it() {
    let _one = ONE.lock().await;
    let (dir, app, owner) = site("save-stale-worker").await;
    publish(&app, &owner, script(MARK)).await;
    let ahead = Ahead::watch(&dir, true);
    let save = saving(&app, &owner, "a");
    ahead.held().await;
    put(&app, &owner, &MARK.replace("'!'", "'?'")).await;
    ahead.release.send(()).unwrap();
    let saved = save.await.unwrap();
    assert_eq!(saved.json()["name"], "a?", "{}", saved.json());
    assert_eq!(ahead.loaded.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn other_saves_go_through_while_a_worker_loads() {
    let _one = ONE.lock().await;
    let (dir, app, owner) = site("save-while-loading").await;
    publish_large(&app, &owner, MARK).await;
    let ahead = Ahead::watch(&dir, true);
    let save = saving(&app, &owner, "a");
    ahead.held().await;
    note(&app, &owner).await;
    assert!(!save.is_finished());
    ahead.release.send(()).unwrap();
    assert_eq!(save.await.unwrap().json()["name"], "a!");
}

#[tokio::test(flavor = "multi_thread")]
async fn saves_go_through_while_a_function_worker_loads() {
    let _one = ONE.lock().await;
    let (dir, app, owner) = site("save-while-function").await;
    publish(
        &app,
        &owner,
        json!({"kind":"function","name":"SALES_Touch","app":"sales","model":"Base","layer":"DEV",
            "code":"return { message: 'done' };"}),
    )
    .await;
    let ahead = Ahead::watch(&dir, true);
    let (a, o) = (app.clone(), owner.clone());
    let run = tokio::spawn(async move { call(&a, &o, "SALES_Touch", json!({})).await });
    ahead.held().await;
    note(&app, &owner).await;
    ahead.release.send(()).unwrap();
    let ran = run.await.unwrap();
    assert_eq!(ran.status, StatusCode::OK, "{}", ran.json());
    assert_eq!(ran.json()["message"], "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_save_loads_no_worker() {
    let _one = ONE.lock().await;
    let (dir, app, owner) = site("save-refused").await;
    publish(&app, &owner, script(MARK)).await;
    let (_, reader) = member(&app, &owner, "reader@example.test", &[], open_access()).await;
    let ahead = Ahead::watch(&dir, false);
    let refused = record(&app, &reader, "SALES_Customer", json!({"name": "a"})).await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    let unknown = record(&app, &owner, "SALES_Nothing", json!({"name": "a"})).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(ahead.loaded.load(Ordering::SeqCst), 0);
}

/// More saves than one worker slot serves in the time a request waits for one.
#[tokio::test(flavor = "multi_thread")]
async fn saves_made_at_the_same_moment_all_succeed() {
    let _one = ONE.lock().await;
    let (_dir, app, owner) = site("save-together").await;
    publish(
        &app,
        &owner,
        script(&format!(
            "kernel.events.on('SALES_Customer', 'onInserting', () => {{ const t = Date.now(); while (Date.now() - t < 600) {{}} }});\n{MARK}"
        )),
    )
    .await;
    let saves: Vec<_> = (0..20).map(|_| saving(&app, &owner, "a")).collect();
    for save in saves {
        let saved = save.await.unwrap();
        assert_eq!(saved.status, StatusCode::CREATED, "{}", saved.json());
        assert_eq!(saved.json()["name"], "a!");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn lines_and_cascades_run_their_handlers_when_the_header_has_none() {
    let _one = ONE.lock().await;
    let (_dir, app, owner) = site("save-cascade").await;
    for artifact in [
        table("SALES_Order", json!([{"name":"code","type":"string"}])),
        table(
            "SALES_Line",
            json!([{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},
                   {"name":"text","type":"string"}]),
        ),
        script(&large(
            "kernel.events.on('SALES_Line', 'onInserting', (e) => { e.record.set('text', e.record.get('text') + '!'); });
             kernel.events.on('SALES_Line', 'onDeleted', (e) => { e.ctx.newRecord('SALES_Note', { text: 'gone' }).insert(); });
             kernel.events.on('SALES_Note', 'onInserting', (e) => { e.record.set('text', e.record.get('text') + '?'); });",
        )),
    ] {
        if artifact["kind"] == "script" {
            assert_eq!(
                send_large(&app, &owner, artifact).await,
                StatusCode::CREATED
            );
        } else {
            publish(&app, &owner, artifact).await;
        }
    }
    // The second round knows what the scripts listen to.
    for _ in 0..2 {
        let made = record(
            &app,
            &owner,
            "SALES_Order",
            json!({"code": "a", "_fw_lines": {"SALES_Line": [{"text": "line"}]}}),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.json());
        let id = made.json()["id"].as_i64().unwrap();
        let lines = get(&app, &owner, "SALES_Line").await;
        assert_eq!(lines["data"][0]["text"], "line!", "{lines}");
        let gone = send(
            &app,
            "DELETE",
            &format!("/api/data/SALES_Order/{id}"),
            None,
            Some(&owner),
            None,
        )
        .await;
        assert_eq!(gone.status, StatusCode::OK, "{}", gone.json());
    }
    let notes = get(&app, &owner, "SALES_Note").await;
    let texts: Vec<_> = notes["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|note| note["text"].clone())
        .collect();
    assert_eq!(texts, ["gone?", "gone?"], "{notes}");
}

async fn get(app: &axum::Router, owner: &str, table: &str) -> Value {
    send(
        app,
        "GET",
        &format!("/api/data/{table}"),
        None,
        Some(owner),
        None,
    )
    .await
    .json()
}

/// With little code a fresh worker loads for every save, so a script may
/// register a handler depending on when it loads.
#[tokio::test(flavor = "multi_thread")]
async fn a_handler_registered_only_later_still_runs() {
    let _one = ONE.lock().await;
    let (_dir, app, owner) = site("save-registered-later").await;
    let from = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        + 4_000;
    publish(
        &app,
        &owner,
        script(&format!("if (Date.now() > {from}) {{ {MARK} }}")),
    )
    .await;
    named(&app, &owner, "a").await;
    tokio::time::sleep(Duration::from_millis(4_100)).await;
    named(&app, &owner, "a!").await;
}

/// Someone who may change records but not create them imports ahead of the lock too.
#[tokio::test(flavor = "multi_thread")]
async fn an_import_that_only_updates_loads_its_worker_ahead() {
    let _one = ONE.lock().await;
    let (dir, app, owner) = site("save-import-update").await;
    for artifact in [
        json!({"kind":"dataEntity","name":"SALES_CustomerEntity","app":"sales","model":"Base","layer":"DEV",
            "rootTable":"SALES_Customer","businessKey":["name"],"fields":["name","creditMax"],"lines":[]}),
        json!({"kind":"privilege","name":"SALES_Change","app":"sales","model":"Base","layer":"DEV",
            "tablePermissions":[{"table":"SALES_Customer","read":true,"update":true}]}),
        json!({"kind":"role","name":"SALES_Changer","app":"sales","model":"Base","layer":"DEV",
            "privileges":["SALES_Change"]}),
        script("kernel.events.on('SALES_Customer', 'onUpdating', (e) => {});"),
    ] {
        publish(&app, &owner, artifact).await;
    }
    let (_, changer) = member(
        &app,
        &owner,
        "changer@example.test",
        &["SALES_Changer"],
        open_access(),
    )
    .await;
    named(&app, &owner, "a").await;
    let exported = send(
        &app,
        "GET",
        "/api/data-entities/SALES_CustomerEntity/export?format=csv",
        None,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(exported.status, StatusCode::OK);
    let staged = upload(
        &app,
        &changer,
        "/api/data-entities/SALES_CustomerEntity/import/preview",
        &exported.body,
    )
    .await;
    let ahead = Ahead::watch(&dir, false);
    let done = send(
        &app,
        "POST",
        "/api/data-entities/SALES_CustomerEntity/import/commit",
        Some(json!({"previewId": staged["previewId"]})),
        Some(&changer),
        None,
    )
    .await;
    assert_eq!(done.json()["updated"], 1, "{}", done.json());
    assert_eq!(ahead.loaded.load(Ordering::SeqCst), 1);
}

/// Sends a package as the file of a multipart form.
async fn upload(app: &axum::Router, cookie: &str, path: &str, file: &[u8]) -> Value {
    use tower::ServiceExt;
    let mut body =
        b"--XB\r\nContent-Disposition: form-data; name=\"file\"; filename=\"p.zip\"\r\n\r\n"
            .to_vec();
    body.extend_from_slice(file);
    body.extend_from_slice(b"\r\n--XB--\r\n");
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri(path)
        .header("host", HOST)
        .header("origin", ORIGIN)
        .header("cookie", format!("__Host-formalys={cookie}"))
        .header("content-type", "multipart/form-data; boundary=XB")
        .body(axum::body::Body::from(body))
        .unwrap();
    let address: std::net::SocketAddr = "127.8.8.10:40000".parse().unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(address));
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).unwrap()
}
