//! One function call or save sees its own writes: event handlers may update a
//! record the script holds, the answer carries the stored version, and one
//! `ctx` serves the whole call.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use formalys::js::test_seam;
use js::*;
use serde_json::{Value, json};
use std::{net::TcpListener, thread, time::Duration};

async fn site(
    label: &str,
    rules: &str,
    functions: &[(&str, &str, &str)],
) -> (Dir, axum::Router, String) {
    let (dir, app, owner) = owner_site(label).await;
    publish(
        &app,
        &owner,
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Base","layer":"DEV",
            "fields":[{"name":"title","type":"string"},{"name":"note","type":"string"},
                      {"name":"total","type":"int","default":0}]}),
    )
    .await;
    publish(
        &app,
        &owner,
        json!({"kind":"table","name":"SALES_Line","app":"sales","model":"Base","layer":"DEV",
            "fields":[{"name":"orderId","type":"reference","reference":{"table":"SALES_Order"}},
                      {"name":"amount","type":"int","default":0}]}),
    )
    .await;
    if !rules.is_empty() {
        publish(
            &app,
            &owner,
            json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Base","layer":"DEV","code":rules}),
        )
        .await;
    }
    for (name, mode, code) in functions {
        publish(
            &app,
            &owner,
            json!({"kind":"function","name":name,"app":"sales","model":"Base","layer":"DEV",
                "label":name,"code":code,"executionMode":mode}),
        )
        .await;
    }
    (dir, app, owner)
}

const LINE_TOTALS: &str = "kernel.events.on('SALES_Line', 'onInserted', (e) => {
  const order = e.ctx.find('SALES_Order', e.record.get('orderId'));
  order.set('total', order.get('total') + e.record.get('amount')).update();
});";

fn ok(reply: &Reply) -> Value {
    assert!(
        reply.status.is_success(),
        "{} {}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    reply.json()
}

async fn read(app: &axum::Router, owner: &str, table: &str, id: i64) -> Value {
    ok(&send(
        app,
        "GET",
        &format!("/api/data/{table}/{id}"),
        None,
        Some(owner),
        None,
    )
    .await)
}

async fn patch(app: &axum::Router, owner: &str, table: &str, id: i64, body: Value) -> Reply {
    send(
        app,
        "PATCH",
        &format!("/api/data/{table}/{id}"),
        Some(body),
        Some(owner),
        None,
    )
    .await
}

#[tokio::test]
async fn a_function_saves_a_record_that_its_line_handler_updated() {
    let code = "const order = ctx.newRecord('SALES_Order', { title: 'New' }).insert();
ctx.newRecord('SALES_Line', { orderId: order.id, amount: 10 }).insert();
order.set('title', 'Ready').update();
return { id: order.id, total: order.get('total') };";
    let (_dir, app, owner) = site(
        "same-call-line",
        LINE_TOTALS,
        &[("SALES_Make", "transactional", code)],
    )
    .await;
    let made = ok(&call(&app, &owner, "SALES_Make", json!({})).await);
    let order = read(&app, &owner, "SALES_Order", made["id"].as_i64().unwrap()).await;
    assert_eq!(order["title"], "Ready");
    assert_eq!(order["total"], 10);
    assert_eq!(made["total"], 10);
}

#[tokio::test]
async fn an_inserted_handler_may_update_its_own_record_before_the_function_does() {
    for rules in [
        "kernel.events.on('SALES_Order', 'onInserted', (e) => { e.record.set('note', 'seen').update(); });",
        "kernel.events.on('SALES_Order', 'onInserted', (e) => { e.ctx.find('SALES_Order', e.record.id).set('note', 'seen').update(); });",
    ] {
        let code = "const order = ctx.newRecord('SALES_Order', { title: 'New' }).insert();
order.set('title', 'Ready').update();
return { id: order.id };";
        let (_dir, app, owner) = site(
            "same-call-own",
            rules,
            &[("SALES_Make", "transactional", code)],
        )
        .await;
        let made = ok(&call(&app, &owner, "SALES_Make", json!({})).await);
        let order = read(&app, &owner, "SALES_Order", made["id"].as_i64().unwrap()).await;
        assert_eq!(order["title"], "Ready", "{rules}");
        assert_eq!(order["note"], "seen", "{rules}");
    }
}

#[tokio::test]
async fn two_objects_of_one_row_both_save_what_they_set() {
    let code = "const order = ctx.newRecord('SALES_Order', { title: 'New' }).insert();
const a = ctx.find('SALES_Order', order.id);
const b = ctx.find('SALES_Order', order.id);
a.set('title', 'A').update();
b.set('note', 'B').update();
a.set('total', 3).update();
return { id: order.id };";
    let (_dir, app, owner) = site(
        "same-call-two",
        "",
        &[("SALES_Make", "transactional", code)],
    )
    .await;
    let made = ok(&call(&app, &owner, "SALES_Make", json!({})).await);
    let order = read(&app, &owner, "SALES_Order", made["id"].as_i64().unwrap()).await;
    assert_eq!(
        (&order["title"], &order["note"], &order["total"]),
        (&json!("A"), &json!("B"), &json!(3))
    );
}

#[tokio::test]
async fn an_async_call_still_conflicts_with_a_change_from_outside() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        if let Ok((socket, _)) = listener.accept() {
            thread::sleep(Duration::from_secs(3));
            drop(socket);
        }
    });
    test_seam::map_host("samecall.example.test", &[address]);
    test_seam::allow(address);
    let code = "const order = ctx.find('SALES_Order', args.id);
order.set('note', 'first').update();
try { await services.http.request({ url: args.url }); } catch (e) {}
order.set('title', 'mine').update();
return { ok: true };";
    let (_dir, app, owner) = site("same-call-outside", "", &[("SALES_Wait", "async", code)]).await;
    let order = ok(&record(&app, &owner, "SALES_Order", json!({"title": "start"})).await);
    let id = order["id"].as_i64().unwrap();
    let url = format!("http://samecall.example.test:{}/", address.port());
    let running = tokio::spawn({
        let (app, owner) = (app.clone(), owner.clone());
        async move { call(&app, &owner, "SALES_Wait", json!({"id": id, "url": url})).await }
    });
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(!running.is_finished(), "the call should still be waiting");
    let current = read(&app, &owner, "SALES_Order", id).await;
    ok(&patch(
        &app,
        &owner,
        "SALES_Order",
        id,
        json!({"sys_version": current["sys_version"], "title": "theirs"}),
    )
    .await);
    let finished = running.await.unwrap();
    assert_eq!(
        finished.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        String::from_utf8_lossy(&finished.body)
    );
    assert_eq!(
        read(&app, &owner, "SALES_Order", id).await["title"],
        "theirs"
    );
}

#[tokio::test]
async fn the_answer_to_a_save_carries_the_stored_version() {
    let rules = "kernel.events.on('SALES_Order', 'onUpdated', (e) => { if (e.record.get('title') === 'two' && e.record.get('note') !== 'u') e.record.set('note', 'u').update(); });
kernel.events.on('SALES_Order', 'onInserted', (e) => { e.record.set('note', 'i').update(); });
kernel.events.on('SALES_Line', 'onInserted', (e) => {
  const order = e.ctx.find('SALES_Order', e.record.get('orderId'));
  order.set('total', order.get('total') + e.record.get('amount')).update();
});";
    let (_dir, app, owner) = site("same-call-version", rules, &[]).await;
    let created = ok(&record(&app, &owner, "SALES_Order", json!({"title": "one"})).await);
    let id = created["id"].as_i64().unwrap();
    assert_eq!(created["note"], "i");
    let updated = ok(&patch(
        &app,
        &owner,
        "SALES_Order",
        id,
        json!({"sys_version": created["sys_version"], "title": "two"}),
    )
    .await);
    assert_eq!(updated["note"], "u");
    let lines = ok(&patch(
        &app,
        &owner,
        "SALES_Order",
        id,
        json!({"sys_version": updated["sys_version"],
        "_fw_lines": {"SALES_Line": [{"amount": 4}]}}),
    )
    .await);
    assert_eq!(lines["total"], 4);
    ok(&patch(
        &app,
        &owner,
        "SALES_Order",
        id,
        json!({"sys_version": lines["sys_version"], "title": "three"}),
    )
    .await);
    let with_lines = ok(&record(
        &app,
        &owner,
        "SALES_Order",
        json!({"title": "l",
        "_fw_lines": {"SALES_Line": [{"amount": 2}]}}),
    )
    .await);
    assert_eq!(with_lines["total"], 2);
    ok(&patch(
        &app,
        &owner,
        "SALES_Order",
        with_lines["id"].as_i64().unwrap(),
        json!({"sys_version": with_lines["sys_version"], "title": "m"}),
    )
    .await);
}

#[tokio::test]
async fn one_ctx_serves_a_call_and_its_handlers_and_not_the_next_call() {
    let rules = "kernel.events.on('SALES_Line', 'onInserting', (e) => {
  e.record.set('amount', e.ctx.mark ?? 0);
  e.ctx.newRecord('SALES_Order', { title: 'from handler' }).insert();
});
kernel.events.on('SALES_Order', 'onInserting', (e) => { e.record.set('total', e.ctx.mark ?? 0); });";
    let code = "if (args.mark) ctx.mark = args.mark;
const line = ctx.newRecord('SALES_Line', {}).insert();
return { amount: line.get('amount'), nested: ctx.select('SALES_Order').orderBy('id', 'desc').firstOnly().get('total') };";
    let (_dir, app, owner) = site(
        "same-call-ctx",
        rules,
        &[("SALES_Mark", "transactional", code)],
    )
    .await;
    let marked = ok(&call(&app, &owner, "SALES_Mark", json!({"mark": 7})).await);
    assert_eq!(
        (&marked["amount"], &marked["nested"]),
        (&json!(7), &json!(7))
    );
    let next = ok(&call(&app, &owner, "SALES_Mark", json!({})).await);
    assert_eq!((&next["amount"], &next["nested"]), (&json!(0), &json!(0)));
}

const GONE: &str = "This record was rolled back. Load it again before changing it.";

/// Runs `code` in a function; `refused(record)` gives the message of an update.
async fn run_code(label: &str, code: &str) -> (axum::Router, String, Dir, Value) {
    let code = format!(
        "const refused = (r) => {{ try {{ r.set('note', 'stale').update(); }} catch (e) {{ return e.message; }} return null; }};
const rows = () => ctx.select('SALES_Order').orderBy('id').toArray().map((r) => [r.get('title'), r.get('note'), r.get('total')]);
const fail = () => {{ throw new Error('no'); }};
{code}"
    );
    let (dir, app, owner) = site(label, "", &[("SALES_Try", "transactional", &code)]).await;
    let value = ok(&call(&app, &owner, "SALES_Try", json!({})).await);
    (app, owner, dir, value)
}

#[tokio::test]
async fn an_object_of_a_rolled_back_insert_never_writes_to_another_row() {
    let code = "let a, seen;
try { ctx.tts(() => { a = ctx.newRecord('SALES_Order', { title: 'a' }).insert(); seen = ctx.find('SALES_Order', a.id); fail(); }); } catch (e) {}
const b = ctx.newRecord('SALES_Order', { title: 'b' }).insert();
const messages = [refused(a), refused(seen)];
return { same: seen.id === b.id, messages, rows: rows() };";
    let (.., got) = run_code("rolled-back-insert", code).await;
    assert_eq!(got["same"], true, "the next insert takes the id again");
    assert_eq!(got["messages"], json!([GONE, GONE]));
    assert_eq!(got["rows"], json!([["b", null, 0]]));
}

#[tokio::test]
async fn a_rolled_back_update_leaves_the_object_at_the_version_of_its_load() {
    let code = "const o = ctx.newRecord('SALES_Order', { title: 'o' }).insert();
let inner;
ctx.tts(() => {
  o.set('total', 1).update();
  try { ctx.tts(() => { o.set('total', 2).update(); inner = ctx.find('SALES_Order', o.id); fail(); }); } catch (e) {}
  ctx.find('SALES_Order', o.id).set('title', 'x').update();
});
const late = refused(inner);
o.set('total', 5).update();
try { ctx.tts(() => { o.set('total', 9).update(); fail(); }); } catch (e) {}
o.set('note', 'kept').update();
const copy = ctx.find('SALES_Order', o.id);
try { ctx.tts(() => { copy.delete(); fail(); }); } catch (e) {}
copy.set('note', 'last').update();
return { late, rows: rows() };";
    let (.., got) = run_code("rolled-back-update", code).await;
    assert_eq!(got["late"], GONE);
    // What the script set stays in its object and is written by its next update.
    assert_eq!(got["rows"], json!([["x", "last", 9]]));
}

#[tokio::test]
async fn an_object_loaded_by_a_handler_of_a_failed_insert_never_removes_another_row() {
    let rules = "kernel.events.on('SALES_Order', 'onInserted', (e) => {
  if (e.record.get('title') !== 'a') return;
  e.ctx.seen = e.ctx.find('SALES_Order', e.record.id);
  throw new Error('no');
});";
    let code = "try { ctx.newRecord('SALES_Order', { title: 'a' }).insert(); } catch (e) {}
const b = ctx.newRecord('SALES_Order', { title: 'b' }).insert();
let message = null;
try { ctx.seen.delete(); } catch (e) { message = e.message; }
return { same: ctx.seen.id === b.id, message, left: ctx.select('SALES_Order').toArray().length };";
    let (_dir, app, owner) = site(
        "failed-insert-handler",
        rules,
        &[("SALES_Try", "transactional", code)],
    )
    .await;
    let got = ok(&call(&app, &owner, "SALES_Try", json!({})).await);
    assert_eq!(got["same"], true, "the next insert takes the id again");
    assert_eq!(got["message"], GONE);
    assert_eq!(got["left"], 1);
}
