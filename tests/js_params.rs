//! Function parameters and the function query: the server checks every call
//! against what the function declares.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/js.rs"]
mod js;

use auth::*;
use axum::http::StatusCode;
use js::*;
use serde_json::{Value, json};

fn artifact(kind: &str, name: &str, rest: Value) -> Value {
    let mut base = json!({"kind":kind,"name":name,"app":"sales","model":"Base","layer":"DEV"});
    base.as_object_mut()
        .unwrap()
        .extend(rest.as_object().unwrap().clone());
    base
}

fn decide() -> Value {
    artifact(
        "function",
        "SALES_Decide",
        json!({"label":"Decide","code":"return args;","recordTable":"SALES_Order",
            "parameters":[
                {"name":"reason","label":"Reason","type":"text","required":true},
                {"name":"count","type":"int","default":2},
                {"name":"rate","type":"real"},
                {"name":"urgent","type":"boolean"},
                {"name":"due","type":"date"},
                {"name":"at","type":"datetime"},
                {"name":"state","type":"enum","enumName":"SALES_State"},
                {"name":"customer","label":"Customer","type":"reference","table":"SALES_Customer"}]}),
    )
}

fn find() -> Value {
    artifact(
        "function",
        "SALES_Find",
        json!({"label":"Find",
            "code":"return { got: args.query, titles: ctx.selectQuery(args.query).orderBy('id').toArray().map(r => r.get('title')) };",
            "query":{"table":"SALES_Order","filters":[
                {"field":"closed","op":"=","value":false,"locked":true},
                {"field":"total","op":">=","value":10},
                {"field":"title","op":"LIKE"}]}}),
    )
}

fn plain() -> Value {
    artifact(
        "function",
        "SALES_Plain",
        json!({"label":"Plain","code":"return args;"}),
    )
}

async fn site(label: &str) -> (Dir, axum::Router, String) {
    let (dir, app, owner) = owner_site(label).await;
    for item in [
        artifact(
            "enum",
            "SALES_State",
            json!({"values":[{"name":"Open","value":1},{"name":"Done","value":2}]}),
        ),
        artifact(
            "table",
            "SALES_Order",
            json!({"fields":[
            {"name":"title","type":"string"},{"name":"total","type":"int","default":0},
            {"name":"closed","type":"boolean","default":false},
            {"name":"pin","type":"string","encrypted":true}]}),
        ),
        decide(),
        find(),
        plain(),
        artifact(
            "privilege",
            "SALES_Run",
            json!({"functions":["SALES_Decide","SALES_Find"]}),
        ),
        artifact(
            "privilege",
            "SALES_Orders",
            json!({"tablePermissions":[{"table":"SALES_Order","read":true}]}),
        ),
        artifact(
            "role",
            "SALES_Both",
            json!({"privileges":["SALES_Run","SALES_Orders","SALES_All"]}),
        ),
        artifact("role", "SALES_Blind", json!({"privileges":["SALES_Run"]})),
    ] {
        publish(&app, &owner, item).await;
    }
    for (title, total, closed) in [
        ("alpha", 5, false),
        ("beta", 20, false),
        ("gamma", 30, true),
    ] {
        let made = record(
            &app,
            &owner,
            "SALES_Order",
            json!({"title":title,"total":total,"closed":closed}),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED);
    }
    record(&app, &owner, "SALES_Customer", json!({"name":"Acme"})).await;
    (dir, app, owner)
}

async fn refused(app: &axum::Router, cookie: &str, name: &str, args: Value, message: &str) {
    let reply = call(app, cookie, name, args.clone()).await;
    assert_eq!(
        reply.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{args} {}",
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(reply.json()["error"], message, "{args}");
}

async fn run(app: &axum::Router, cookie: &str, name: &str, args: Value) -> Value {
    let reply = call(app, cookie, name, args.clone()).await;
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "{args} {}",
        String::from_utf8_lossy(&reply.body)
    );
    reply.json()
}

#[tokio::test]
async fn parameters_are_checked_converted_and_defaulted() {
    let (_dir, app, owner) = site("params-check").await;
    let name = "SALES_Decide";
    let got = run(
        &app,
        &owner,
        name,
        json!({"recordId":"2","reason":"ok","rate":"1.5","urgent":1,
        "due":"2026-12-29","at":"2026-12-29T10:00:00+07:00","state":2,"customer":1}),
    )
    .await;
    assert_eq!(
        got,
        json!({"recordId":2,"id":2,"reason":"ok","count":2,"rate":1.5,"urgent":true,
        "due":"2026-12-29","at":"2026-12-29T03:00:00.000Z","state":2,"customer":1})
    );
    let got = run(
        &app,
        &owner,
        name,
        json!({"id":2,"reason":"ok","count":"7","rate":""}),
    )
    .await;
    assert_eq!(got, json!({"recordId":2,"id":2,"reason":"ok","count":7}));
    for (args, message) in [
        (json!({"id":1}), "Reason is required"),
        (json!({"id":1,"reason":""}), "Reason is required"),
        (json!({"id":1,"reason":5}), "Reason expects text"),
        (
            json!({"id":1,"reason":"a","count":1.5}),
            "count expects a whole number",
        ),
        (
            json!({"id":1,"reason":"a","rate":"x"}),
            "rate expects a number",
        ),
        (
            json!({"id":1,"reason":"a","urgent":"yes"}),
            "urgent expects true or false",
        ),
        (
            json!({"id":1,"reason":"a","due":"2026-02-30"}),
            "due expects a date",
        ),
        (
            json!({"id":1,"reason":"a","at":"noon"}),
            "at expects a date and time",
        ),
        (
            json!({"id":1,"reason":"a","state":9}),
            "state has an unknown choice",
        ),
        (
            json!({"id":1,"reason":"a","customer":0}),
            "Customer expects a record id",
        ),
        (
            json!({"id":1,"reason":"a","customer":99}),
            "Customer: record not found",
        ),
        (json!({"reason":"a"}), "recordId is required"),
        (json!({"reason":"a","id":-1}), "id must be a record id"),
        (json!({"reason":"a","id":99}), "recordId: record not found"),
        (
            json!({"reason":"a","id":1,"recordId":2}),
            "recordId and id name different records",
        ),
        (
            json!({"reason":"a","id":1,"other":2}),
            "Unknown argument 'other'",
        ),
        (
            json!({"reason":"a","id":1,"query":{}}),
            "Unknown argument 'query'",
        ),
    ] {
        refused(&app, &owner, name, args, message).await;
    }
    let free = json!({"anything":[1,{"a":null}],"id":"x"});
    assert_eq!(run(&app, &owner, "SALES_Plain", free.clone()).await, free);
}

#[tokio::test]
async fn rights_apply_to_the_function_the_record_and_the_referenced_row() {
    let (_dir, app, owner) = site("params-rights").await;
    let (_, none) = member(
        &app,
        &owner,
        "none@example.test",
        &["SALES_Role"],
        open_access(),
    )
    .await;
    let (_, blind) = member(
        &app,
        &owner,
        "blind@example.test",
        &["SALES_Blind"],
        open_access(),
    )
    .await;
    let (_, both) = member(
        &app,
        &owner,
        "both@example.test",
        &["SALES_Both"],
        open_access(),
    )
    .await;
    let args = json!({"id":1,"reason":"a","customer":1});
    assert_eq!(
        call(&app, &none, "SALES_Decide", args.clone()).await.status,
        StatusCode::NOT_FOUND
    );
    // No right to read: the answer for a missing row and an existing row is the same.
    refused(
        &app,
        &blind,
        "SALES_Decide",
        json!({"id":1,"reason":"a"}),
        "recordId: record not found",
    )
    .await;
    refused(
        &app,
        &blind,
        "SALES_Decide",
        json!({"id":99,"reason":"a"}),
        "recordId: record not found",
    )
    .await;
    refused(
        &app,
        &blind,
        "SALES_Decide",
        args.clone(),
        "Customer: record not found",
    )
    .await;
    run(&app, &both, "SALES_Decide", args).await;
    assert_ne!(
        call(&app, &blind, "SALES_Find", json!({})).await.status,
        StatusCode::OK
    );

    let described = send(
        &app,
        "GET",
        "/api/action/SALES_Decide",
        None,
        Some(&both),
        None,
    )
    .await;
    assert_eq!(
        described.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&described.body)
    );
    let body = described.json();
    assert_eq!(body["recordTable"], "SALES_Order");
    assert_eq!(body["mode"], "transactional");
    assert_eq!(body["parameters"][0]["name"], "reason");
    assert!(body.get("code").is_none() && !body.to_string().contains("return args"));
    for (who, name) in [
        (&none, "SALES_Decide"),
        (&both, "SALES_Nothing"),
        (&both, "SALES_Plain"),
    ] {
        let reply = send(
            &app,
            "GET",
            &format!("/api/action/{name}"),
            None,
            Some(who),
            None,
        )
        .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{name}");
    }
}

#[tokio::test]
async fn the_query_keeps_locked_filters() {
    let (_dir, app, owner) = site("params-query").await;
    let name = "SALES_Find";
    assert_eq!(
        run(&app, &owner, name, json!({})).await["titles"],
        json!(["beta"])
    );
    assert_eq!(
        run(&app, &owner, name, json!({"query":{"filters":[]}})).await["titles"],
        json!(["alpha", "beta"])
    );
    let got = run(
        &app,
        &owner,
        name,
        json!({"query":{"filters":[{"field":"title","op":"LIKE","value":"%a"}]}}),
    )
    .await;
    assert_eq!(got["titles"], json!(["alpha", "beta"]));
    assert_eq!(got["got"]["table"], "SALES_Order");
    assert_eq!(
        got["got"]["filters"][0],
        json!({"field":"closed","op":"=","value":false})
    );
    // A filter on a locked field only narrows the result.
    let got = run(
        &app,
        &owner,
        name,
        json!({"query":{"filters":[{"field":"closed","op":"=","value":true}]}}),
    )
    .await;
    assert_eq!(got["titles"], json!([]));
    let got = run(
        &app,
        &owner,
        name,
        json!({"query":{"filters":[{"field":"id","op":"IN","value":["1",3]}]}}),
    )
    .await;
    assert_eq!(got["titles"], json!(["alpha"]));
    for (query, message) in [
        (
            json!({"table":"SALES_Customer"}),
            "query takes only filters",
        ),
        (
            json!({"filters":[{"field":"pin","op":"=","value":"1"}]}),
            "pin cannot be filtered",
        ),
        (
            json!({"filters":[{"field":"nope","op":"=","value":1}]}),
            "query uses an unknown field",
        ),
        (
            json!({"filters":[{"field":"total","op":"~","value":1}]}),
            "total: unsupported operator",
        ),
        (
            json!({"filters":[{"field":"total","op":"=","value":"x"}]}),
            "total expects a whole number",
        ),
    ] {
        refused(&app, &owner, name, json!({"query":query}), message).await;
    }
}

#[tokio::test]
async fn publication_checks_the_definition_and_the_form_button() {
    let (_dir, app, owner) = site("params-publish").await;
    let bad = [
        json!({"parameters":[{"name":"recordId","type":"int"}]}),
        json!({"parameters":[{"name":"a","type":"int"},{"name":"a","type":"int"}]}),
        json!({"parameters":[{"name":"a","type":"enum"}]}),
        json!({"parameters":[{"name":"a","type":"reference","table":"SALES_Nope"}]}),
        json!({"parameters":[{"name":"a","type":"int","default":"x"}]}),
        json!({"recordTable":"SALES_Nope"}),
        json!({"query":{"table":"SALES_Order","filters":[{"field":"nope","op":"="}]}}),
        json!({"query":{"table":"SALES_Order","filters":[{"field":"pin","op":"="}]}}),
        json!({"query":{"table":"SALES_Order","filters":[{"field":"total","op":"=","locked":true}]}}),
        json!({"query":{"table":"SALES_Order","filters":[{"field":"pin","op":"IN"}]}}),
        json!({"query":{"table":"SALES_Order","filters":[{"field":"nope","op":"IN"}]}}),
        json!({"query":{"table":"SALES_Order","filters":[{"field":"total","op":"=","value":9007199254740993u64}]}}),
        json!({"query":{"table":"SALES_Order","filters":[{"field":"total","op":"IN","value":[1,-9007199254740993i64]}]}}),
        json!({"parameters":[{"name":"a","type":"int","default":9007199254740992u64}]}),
    ];
    for (index, mut body) in bad.into_iter().enumerate() {
        body["code"] = json!("return 1;");
        let reply = send(
            &app,
            "POST",
            "/api/designer/artifacts",
            Some(artifact(
                "function",
                &format!("SALES_Bad{index}"),
                body.clone(),
            )),
            Some(&owner),
            None,
        )
        .await;
        assert!(
            reply.status.is_client_error(),
            "{body} {}",
            String::from_utf8_lossy(&reply.body)
        );
    }
    let form = artifact(
        "form",
        "SALES_CustomerForm",
        json!({"table":"SALES_Customer",
        "listFields":["name"],
        "actions":[{"id":"act1","label":"Decide","type":"function","action":"SALES_Decide"}]}),
    );
    let reply = send(
        &app,
        "POST",
        "/api/designer/artifacts",
        Some(form),
        Some(&owner),
        None,
    )
    .await;
    assert!(reply.status.is_client_error());
    assert!(
        String::from_utf8_lossy(&reply.body).contains("works on a record of"),
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
}

#[tokio::test]
async fn a_package_carries_the_definition_and_its_tables_and_enums_stay() {
    let (_dir, app, owner) = site("params-package").await;
    let exported = send(
        &app,
        "GET",
        "/api/designer/packages/app/sales/export",
        None,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(exported.status, StatusCode::OK);

    let other = Dir::new("params-package-in");
    init_local_password(other.path());
    let second = auth::app(other.path());
    let admin = login_owner(&second).await;
    let preview = send(
        &second,
        "POST",
        "/api/designer/packages/import/preview",
        Some(exported.json()),
        Some(&admin),
        None,
    )
    .await;
    assert_eq!(
        preview.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&preview.body)
    );
    let applied = send(&second, "POST", "/api/designer/change-sets/apply",
        Some(json!({"previewId":preview.json()["previewId"],"confirmation":true,"confirmHighRisk":true})),
        Some(&admin), None).await;
    assert!(
        applied.status.is_success(),
        "{}",
        String::from_utf8_lossy(&applied.body)
    );
    for name in ["SALES_Decide", "SALES_Find"] {
        let path = format!("/api/action/{name}");
        let before = send(&app, "GET", &path, None, Some(&owner), None).await;
        let after = send(&second, "GET", &path, None, Some(&admin), None).await;
        assert_eq!(before.status, StatusCode::OK);
        assert_eq!(after.json(), before.json(), "{name}");
    }

    for target in [
        "table/SALES_Order",
        "enum/SALES_State",
        "table/SALES_Customer",
    ] {
        let reply = send(
            &app,
            "DELETE",
            &format!("/api/designer/artifacts/{target}"),
            None,
            Some(&owner),
            None,
        )
        .await;
        assert!(reply.status.is_client_error(), "{target}");
    }
}

#[tokio::test]
async fn the_script_query_applies_the_caller_rights_and_takes_more_conditions() {
    let (_dir, app, owner) = site("params-select").await;
    publish(
        &app,
        &owner,
        artifact(
            "function",
            "SALES_More",
            json!({"label":"More",
        "code":"return { n: ctx.selectQuery(args.query).where('total', '>', 10).count() };",
        "query":{"table":"SALES_Order"}}),
        ),
    )
    .await;
    assert_eq!(run(&app, &owner, "SALES_More", json!({})).await["n"], 2);
    publish(
        &app,
        &owner,
        artifact(
            "privilege",
            "SALES_RunMore",
            json!({"functions":["SALES_More"]}),
        ),
    )
    .await;
    publish(
        &app,
        &owner,
        artifact(
            "role",
            "SALES_More_Role",
            json!({"privileges":["SALES_RunMore"]}),
        ),
    )
    .await;
    let (_, blind) = member(
        &app,
        &owner,
        "more@example.test",
        &["SALES_More_Role"],
        open_access(),
    )
    .await;
    let refused = call(&app, &blind, "SALES_More", json!({})).await;
    assert_eq!(
        refused.status,
        StatusCode::NOT_FOUND,
        "{}",
        String::from_utf8_lossy(&refused.body)
    );
}

#[tokio::test]
async fn a_whole_number_outside_the_safe_range_is_refused() {
    let (_dir, app, owner) = site("params-range").await;
    let big = 9_007_199_254_740_992_u64;
    let range = "is outside the supported number range";
    for (args, label) in [
        (json!({"id":1,"reason":"a","count":big}), "count"),
        (
            json!({"id":1,"reason":"a","count":"-9007199254740992"}),
            "count",
        ),
        (json!({"id":1,"reason":"a","state":big}), "state"),
        (json!({"id":1,"reason":"a","customer":big}), "Customer"),
    ] {
        refused(
            &app,
            &owner,
            "SALES_Decide",
            args,
            &format!("{label} {range}"),
        )
        .await;
    }
    let query = json!({"query":{"filters":[{"field":"total","op":"IN","value":[1,big]}]}});
    refused(&app, &owner, "SALES_Find", query, &format!("total {range}")).await;
    let got = run(
        &app,
        &owner,
        "SALES_Decide",
        json!({"id":1,"reason":"a","count":big - 1}),
    )
    .await;
    assert_eq!(got["count"], json!(big - 1));
}

#[tokio::test]
async fn labels_follow_the_language_of_the_person() {
    let (_dir, app, owner) = site("params-words").await;
    publish(&app, &owner, artifact("function", "SALES_Words", json!({"label":"Words","code":"return 1;",
        "parameters":[{"name":"state","label":"State","help":"Pick","type":"enum","enumName":"SALES_State"}]}))).await;
    publish(
        &app,
        &owner,
        artifact(
            "translation",
            "SALES_Thai",
            json!({"locale":"th","resources":{
        "function.SALES_Words.label":"คำ",
        "function.SALES_Words.parameter.state.label":"สถานะ",
        "function.SALES_Words.parameter.state.help":"เลือก",
        "enum.SALES_State.value.Open.label":"เปิด"}}),
        ),
    )
    .await;
    let words = || async {
        send(
            &app,
            "GET",
            "/api/action/SALES_Words",
            None,
            Some(&owner),
            None,
        )
        .await
        .json()
    };
    let english = words().await;
    assert_eq!(
        (&english["label"], &english["parameters"][0]["help"]),
        (&json!("Words"), &json!("Pick"))
    );
    let changed = send(
        &app,
        "PATCH",
        "/api/me/locale",
        Some(json!({"locale":"th"})),
        Some(&owner),
        None,
    )
    .await;
    assert!(
        changed.status.is_success(),
        "{}",
        String::from_utf8_lossy(&changed.body)
    );
    let thai = words().await;
    assert_eq!(thai["label"], "คำ");
    let parameter = &thai["parameters"][0];
    assert_eq!(
        (&parameter["label"], &parameter["help"]),
        (&json!("สถานะ"), &json!("เลือก"))
    );
    assert_eq!(parameter["values"][0]["label"], "เปิด");
    assert_eq!(parameter["values"][1]["name"], "Done");
}
