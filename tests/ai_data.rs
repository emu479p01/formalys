//! The data tools, record proposals and confirmation.
#[path = "common/ai_data.rs"]
mod common;

use axum::http::StatusCode;
use common::*;
use formalys::access::{AppGrant, Environment};
use formalys::ai_data::{store, tools};
use formalys::data::view::{self, Projection};
use formalys::data::{DataOp, DataPolicy, Grants, open_crypto};
use rusqlite::Connection;
use serde_json::{Value, json};

async fn seeded() -> (Site, i64) {
    let site = Site::new().await;
    let acme = site
        .record(
            "SALES_Customer",
            json!({"name":"Acme","city":"Bangkok","note":"owes money","salary":900,"level":1,"token":"s3cret"}),
        )
        .await;
    let beta = site
        .record(
            "SALES_Customer",
            json!({"name":"Beta","city":"Chiang Mai","salary":100,"level":0}),
        )
        .await;
    for (number, customer, amount) in [("A1", acme, 0.1), ("A2", acme, 0.2), ("B1", beta, 5.0)] {
        site.record(
            "SALES_Order",
            json!({"number":number,"customer":customer,"amount":amount,"due":"2026-01-31"}),
        )
        .await;
    }
    site.open_sales().await;
    (site, acme)
}

fn propose(site: &Site, person: i64, name: &str, args: Value) -> (i64, i64) {
    let conversation = site.conversation(person);
    let (status, body) = site
        .tool_in(person, "sales", conversation, name, args)
        .unwrap_or_else(|error| panic!("{name}: {error:?}"));
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["status"], "pending");
    (body["proposalId"].as_i64().unwrap(), conversation)
}

async fn card(site: &Site, person: i64, id: i64) -> (StatusCode, Value) {
    let path = format!("/api/ai/record-proposals/{id}");
    site.call_http(person, "GET", &path, Value::Null).await
}

async fn act(site: &Site, person: i64, id: i64, action: &str) -> (StatusCode, Value) {
    let path = format!("/api/ai/record-proposals/{id}/{action}");
    site.call_http(person, "POST", &path, json!({})).await
}

fn status_of(site: &Site, id: i64) -> String {
    site.db()
        .query_row(
            "SELECT status FROM FW_AiRecordProposal WHERE id=?",
            [id],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn the_six_tools_are_listed() {
    let names: Vec<String> = tools::definitions()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "describe_data",
            "search_records",
            "get_record",
            "summarize_records",
            "propose_record_create",
            "propose_record_update"
        ]
    );
    let site = Site::new().await;
    for name in ["validate_change_set", "list_artifacts", "nope"] {
        assert_eq!(
            site.tool(MEMBER, name, json!({})).unwrap_err().code,
            "unknown_tool"
        );
    }
}

#[tokio::test]
async fn reading_tools_answer_with_open_fields_only() {
    let (site, acme) = seeded().await;
    let described = site.ok(MEMBER, "describe_data", json!({}));
    let text = described.to_string();
    for hidden in ["note", "salary", "token", "SALES_Hidden"] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
    assert!(text.contains("\"reference\":\"SALES_Customer\""), "{text}");
    assert!(text.contains("\"high\""), "{text}");

    let found = site.ok(
        MEMBER,
        "search_records",
        json!({"table":"SALES_Customer","search":"bang"}),
    );
    assert_eq!(found["total"], 1, "{found}");
    assert_eq!(
        found["records"][0],
        json!({"id":acme,"sys_version":1,"name":"Acme","city":"Bangkok","level":1,"active":false})
    );

    let order = site.ok(MEMBER, "get_record", json!({"table":"SALES_Order","id":1}));
    assert_eq!(order["customer"], json!({"id":acme,"display":"Acme"}));

    let summary = site.ok(
        MEMBER,
        "summarize_records",
        json!({"table":"SALES_Order","groupBy":"customer","measures":[
            {"fn":"count"},{"fn":"sum","field":"amount"},{"fn":"max","field":"due"}]}),
    );
    assert_eq!(summary["rows"].as_array().unwrap().len(), 2, "{summary}");
    assert_eq!(summary["rows"][0]["group"]["display"], "Acme");
    assert_eq!(summary["rows"][0]["count"], 2);
    assert_eq!(summary["rows"][0]["sum_amount"], json!(0.3));
    assert_eq!(summary["rows"][0]["max_due"], "2026-01-31");

    let filtered = site.ok(
        MEMBER,
        "search_records",
        json!({"table":"SALES_Order","filters":[{"field":"amount","op":"gt","value":"0.15"}],
               "sort":{"field":"amount","dir":"desc"},"limit":1}),
    );
    assert_eq!(filtered["total"], 2, "{filtered}");
    assert_eq!(filtered["records"][0]["number"], "B1");

    assert_eq!(site.count("SELECT count(*) FROM FW_Audit WHERE operation='ai.tool.get_record:SALES_Order' AND outcome='success' AND via='ai' AND app='sales'"), 1);
}

#[tokio::test]
async fn long_texts_are_cut_and_large_results_truncated() {
    let site = Site::new().await;
    for index in 0..50 {
        site.record(
            "SALES_Customer",
            json!({"name":format!("c{index}"),"city":"x".repeat(3000)}),
        )
        .await;
    }
    site.open_sales().await;
    let found = site.ok(
        MEMBER,
        "search_records",
        json!({"table":"SALES_Customer","limit":500}),
    );
    assert_eq!(found["total"], 50);
    assert_eq!(found["truncated"], true);
    assert!(found.to_string().len() < 40 * 1024);
    let records = found["records"].as_array().unwrap();
    assert!(!records.is_empty() && records.len() < 50);
    assert!(records[0]["city"].as_str().unwrap().ends_with("… [cut]"));
}

#[tokio::test]
async fn the_assistant_works_outside_dev() {
    let (mut site, _) = seeded().await;
    site.restart_as(Environment::Prod);
    let found = site.ok(MEMBER, "search_records", json!({"table":"SALES_Customer"}));
    assert_eq!(found["total"], 2);
    let (id, _) = propose(
        &site,
        MEMBER,
        "propose_record_create",
        json!({"table":"SALES_Customer","values":{"name":"Prod"}}),
    );
    let (status, body) = act(&site, MEMBER, id, "confirm").await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_proposal_saves_only_when_the_person_confirms_it_once() {
    let (site, acme) = seeded().await;
    let (id, _) = propose(
        &site,
        MEMBER,
        "propose_record_update",
        json!({"table":"SALES_Customer","id":acme,"sysVersion":1,"values":{"city":"Phuket"}}),
    );
    assert_eq!(
        site.count("SELECT count(*) FROM SALES_Customer WHERE city='Phuket'"),
        0
    );

    let (status, body) = card(&site, MEMBER, id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["tableLabel"], "Customer");
    assert_eq!(body["op"], "update");
    assert_eq!(body["recordId"], acme);
    assert_eq!(body["status"], "pending");
    assert_eq!(
        body["fields"],
        json!([{"name":"city","label":"city","before":"Bangkok","after":"Phuket"}])
    );

    // Someone else, the Master Admin included, finds nothing.
    for person in [SECOND, OWNER] {
        assert_eq!(card(&site, person, id).await.0, StatusCode::NOT_FOUND);
        for action in ["confirm", "discard"] {
            assert_eq!(
                act(&site, person, id, action).await.0,
                StatusCode::NOT_FOUND
            );
        }
    }
    assert_eq!(
        act(&site, 0, id, "confirm").await.0,
        StatusCode::UNAUTHORIZED
    );

    let (status, body) = act(&site, MEMBER, id, "confirm").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["resultRecordId"], acme);
    assert_eq!(
        site.count("SELECT count(*) FROM SALES_Customer WHERE city='Phuket' AND note='owes money' AND salary=900 AND FW_RowVersion=2"),
        1
    );
    for action in ["confirm", "discard"] {
        let (status, body) = act(&site, MEMBER, id, action).await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::CONFLICT, &json!("reviewed"))
        );
    }
    assert_eq!(
        site.count("SELECT count(*) FROM SALES_Customer WHERE FW_RowVersion=2"),
        1
    );
    assert_eq!(site.count("SELECT count(*) FROM FW_Audit WHERE operation='ai.record.propose:SALES_Customer' AND outcome='success'"), 1);
    assert_eq!(site.count("SELECT count(*) FROM FW_Audit WHERE operation='ai.record.confirm:SALES_Customer' AND outcome='success' AND account_id=2 AND via='ai'"), 1);
    assert_eq!(
        site.count("SELECT count(*) FROM FW_Audit WHERE operation LIKE '%Phuket%'"),
        0
    );
}

#[tokio::test]
async fn a_create_is_saved_and_can_be_discarded_instead() {
    let (site, acme) = seeded().await;
    let args = json!({"table":"SALES_Order","values":{"number":"N1","customer":acme,"amount":7}});
    let (dropped, _) = propose(&site, MEMBER, "propose_record_create", args.clone());
    let (status, body) = act(&site, MEMBER, dropped, "discard").await;
    assert_eq!(
        (status, &body["status"]),
        (StatusCode::OK, &json!("discarded"))
    );
    assert_eq!(
        act(&site, MEMBER, dropped, "confirm").await.1["code"],
        "reviewed"
    );

    let (id, _) = propose(&site, MEMBER, "propose_record_create", args);
    let (status, body) = card(&site, MEMBER, id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let customer = body["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == "customer")
        .unwrap();
    assert_eq!(customer["after"], json!({"id":acme,"display":"Acme"}));
    assert_eq!(customer["before"], Value::Null);
    let (status, body) = act(&site, MEMBER, id, "confirm").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        site.count("SELECT count(*) FROM SALES_Order WHERE number='N1'"),
        1
    );
}

#[tokio::test]
async fn proposals_are_validated_without_saving() {
    let (site, _) = seeded().await;
    let conversation = site.conversation(MEMBER);
    let propose = |values: Value| {
        site.tool_in(
            MEMBER,
            "sales",
            conversation,
            "propose_record_create",
            json!({"table":"SALES_Order","values":values}),
        )
        .unwrap_err()
    };
    assert!(propose(json!({"amount":1})).message.contains("mandatory"));
    assert!(
        propose(json!({"number":"x","amount":"much"}))
            .message
            .contains("number")
    );
    assert!(
        propose(json!({"number":"x","due":"soon"}))
            .message
            .contains("date")
    );
    assert!(
        propose(json!({"number":"x","customer":999}))
            .message
            .contains("missing record")
    );
    assert_eq!(propose(json!({"number":"x","id":5})).code, "arguments");
    assert_eq!(propose(json!({})).code, "arguments");
    // A reference into a closed table is stored without telling whether the record exists.
    site.tool_in(
        MEMBER,
        "sales",
        conversation,
        "propose_record_create",
        json!({"table":"SALES_Order","values":{"number":"x","secret":999}}),
    )
    .unwrap();
    // Hooks run only at confirm.
    site.tool_in(
        MEMBER,
        "sales",
        conversation,
        "propose_record_create",
        json!({"table":"SALES_Order","values":{"number":"neg","amount":-1}}),
    )
    .unwrap();
}

#[tokio::test]
async fn a_failed_hook_saves_nothing_and_leaves_the_proposal_pending() {
    let (site, _) = seeded().await;
    let (id, _) = propose(
        &site,
        MEMBER,
        "propose_record_create",
        json!({"table":"SALES_Order","values":{"number":"neg","amount":-1}}),
    );
    let history = site.count("SELECT count(*) FROM FW_RecordHistory");
    let (status, body) = act(&site, MEMBER, id, "confirm").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("cannot be negative")
    );
    assert_eq!(
        site.count("SELECT count(*) FROM SALES_Order WHERE number='neg'"),
        0
    );
    assert_eq!(site.count("SELECT count(*) FROM FW_RecordHistory"), history);
    assert_eq!(status_of(&site, id), "pending");
    assert_eq!(card(&site, MEMBER, id).await.1["errorCode"], "invalid");
    assert_eq!(site.count("SELECT count(*) FROM FW_Audit WHERE operation='ai.record.confirm:SALES_Order' AND outcome='failed'"), 1);
}

#[tokio::test]
async fn a_changed_record_makes_the_proposal_stale() {
    let (site, acme) = seeded().await;
    let args =
        json!({"table":"SALES_Customer","id":acme,"sysVersion":1,"values":{"city":"Phuket"}});
    let (id, conversation) = propose(&site, MEMBER, "propose_record_update", args.clone());
    let (status, body) = site
        .call_http(
            OWNER,
            "PATCH",
            &format!("/api/data/SALES_Customer/{acme}"),
            json!({"note":"changed","sys_version":1}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = act(&site, MEMBER, id, "confirm").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("stale"))
    );
    assert_eq!(status_of(&site, id), "failed");
    assert_eq!(
        site.count("SELECT count(*) FROM SALES_Customer WHERE city='Phuket'"),
        0
    );
    let error = site
        .tool_in(MEMBER, "sales", conversation, "propose_record_update", args)
        .unwrap_err();
    assert_eq!(error.code, "stale");
}

#[tokio::test]
async fn proposals_expire_and_only_twenty_wait() {
    let (site, _) = seeded().await;
    let conversation = site.conversation(MEMBER);
    let args = json!({"table":"SALES_Customer","values":{"name":"Later"}});
    let next = || {
        site.tool_in(
            MEMBER,
            "sales",
            conversation,
            "propose_record_create",
            args.clone(),
        )
    };
    let first = next().unwrap().1["proposalId"].as_i64().unwrap();
    for _ in 1..20 {
        next().unwrap();
    }
    assert_eq!(next().unwrap_err().code, "proposal_limit");
    assert_eq!(
        site.count("SELECT count(*) FROM FW_AiRecordProposal WHERE expires_at=created_at+86400"),
        20
    );
    site.db()
        .execute("UPDATE FW_AiRecordProposal SET expires_at=1", [])
        .unwrap();
    let (status, body) = act(&site, MEMBER, first, "confirm").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("expired"))
    );
    assert_eq!(status_of(&site, first), "expired");
    assert_eq!(
        act(&site, MEMBER, first, "confirm").await.1["code"],
        "expired"
    );
    assert_eq!(
        site.count("SELECT count(*) FROM SALES_Customer WHERE name='Later'"),
        0
    );
    next().unwrap();
}

#[tokio::test]
async fn rights_and_policy_are_checked_again_at_confirm() {
    let (site, acme) = seeded().await;
    let (id, _) = propose(
        &site,
        MEMBER,
        "propose_record_update",
        json!({"table":"SALES_Customer","id":acme,"sysVersion":1,"values":{"city":"Phuket"}}),
    );
    let refused = async || {
        let (status, body) = act(&site, MEMBER, id, "confirm").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"], "Not available");
    };
    // The app switched off, the table made read only, the field closed.
    site.set_policy("sales", false, json!([])).await;
    refused().await;
    assert_eq!(card(&site, MEMBER, id).await.0, StatusCode::NOT_FOUND);
    site.set_policy(
        "sales",
        true,
        json!([table("SALES_Customer", true, false, &["city"])]),
    )
    .await;
    refused().await;
    site.set_policy(
        "sales",
        true,
        json!([table("SALES_Customer", true, true, &["name"])]),
    )
    .await;
    refused().await;
    let (status, body) = card(&site, MEMBER, id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["fields"], json!([]));
    assert!(!body.to_string().contains("Bangkok"), "{body}");
    // Lost privilege, then lost Open.
    site.open_sales().await;
    site.db()
        .execute("DELETE FROM FW_UserRole WHERE account_id=2", [])
        .unwrap();
    refused().await;
    site.db()
        .execute_batch(
            "INSERT INTO FW_UserRole VALUES(2,'SALES_Role');
             UPDATE FW_AppAccess SET can_open=0 WHERE account_id=2;",
        )
        .unwrap();
    refused().await;
    assert_eq!(status_of(&site, id), "pending");
    assert_eq!(
        site.count("SELECT count(*) FROM SALES_Customer WHERE city='Phuket'"),
        0
    );
}

#[tokio::test]
async fn proposed_values_go_with_the_conversation() {
    let (site, acme) = seeded().await;
    let args =
        json!({"table":"SALES_Customer","id":acme,"sysVersion":1,"values":{"city":"Phuket"}});
    let (id, conversation) = propose(&site, MEMBER, "propose_record_update", args);
    site.db()
        .execute("DELETE FROM FW_AiConversation WHERE id=?", [conversation])
        .unwrap();
    assert_eq!(
        site.count("SELECT count(*) FROM FW_AiRecordProposal WHERE body_json='{}' AND before_json='{}' AND conversation_id IS NULL"),
        1
    );
    assert_eq!(status_of(&site, id), "discarded");
}

#[tokio::test]
async fn a_new_recipient_needs_a_new_data_notice() {
    let site = Site::new().await;
    let db = site.db();
    db.execute(
        "INSERT INTO FW_AiConnection(id,provider,name,model,created_at,updated_at) VALUES(1,'anthropic','c','m',0,0)",
        [],
    )
    .unwrap();
    store::accept(&db, MEMBER, 1).unwrap();
    db.execute(
        "UPDATE FW_AiConnection SET name='other', provider='anthropic'",
        [],
    )
    .unwrap();
    assert!(store::consented(&db, MEMBER, 1).unwrap());
    db.execute(
        "UPDATE FW_AiConnection SET base_url='https://elsewhere.example.test'",
        [],
    )
    .unwrap();
    assert!(!store::consented(&db, MEMBER, 1).unwrap());
    assert_eq!(
        store::split_app(&store::stored_app("sales", store::Mode::Assistant)),
        (store::Mode::Assistant, "sales")
    );
    assert_eq!(store::split_app("sales"), (store::Mode::Design, "sales"));
}

#[tokio::test]
async fn removed_fields_and_apps_start_closed_again() {
    let site = Site::new().await;
    let extra = [json!({"name":"later","type":"string"})];
    let put = async |artifact: Value| {
        let (status, body) = site
            .call_http(
                OWNER,
                "PUT",
                "/api/designer/artifacts/table/SALES_Customer",
                artifact,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    };
    put(customer_table(&extra)).await;
    let open = "SELECT count(*) FROM FW_AiDataField WHERE field='later'";
    site.set_policy(
        "sales",
        true,
        json!([table("SALES_Customer", false, false, &["later"])]),
    )
    .await;
    put(customer_table(&[
        json!({"name":"later","type":"string","encrypted":true}),
    ]))
    .await;
    assert_eq!(site.count(open), 0, "a field made secret is closed");

    let (status, body) = site
        .call_http(
            OWNER,
            "POST",
            "/api/designer/artifacts",
            json!({"kind":"app","name":"temp","models":[{"name":"Custom","layer":"CUS"}]}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    site.set_policy("temp", true, json!([])).await;
    let conversations = "SELECT count(*) FROM FW_AiConversation WHERE app='@temp'";
    site.db()
        .execute(
            "INSERT INTO FW_AiConversation(account_id,app,title,created_at,updated_at) VALUES(2,'@temp','t',0,0)",
            [],
        )
        .unwrap();
    let (status, body) = site
        .call_http(
            OWNER,
            "DELETE",
            "/api/designer/artifacts/app/temp",
            json!({}),
        )
        .await;
    assert!(status.is_success(), "{status} {body}");
    assert_eq!(
        site.count("SELECT count(*) FROM FW_AiDataApp WHERE app='temp'"),
        0
    );
    assert_eq!(site.count(conversations), 0);
}

/// The person sees only Bangkok.
struct Scoped;

impl Grants for Scoped {
    fn app_grant(&self, _: &Connection, _: i64, _: &str) -> AppGrant {
        AppGrant {
            open: true,
            customize: false,
        }
    }
    fn object_privilege(&self, _: &Connection, _: i64, _: &str, _: DataOp) -> bool {
        true
    }
    fn row_scope(&self, _: &Connection, _: i64, table: &str) -> Option<(String, String)> {
        (table == "SALES_Customer").then(|| ("city".into(), "Bangkok".into()))
    }
}

#[tokio::test]
async fn projected_reads_keep_the_row_scope_and_the_named_columns() {
    let (site, _) = seeded().await;
    let db = site.db();
    let registry = formalys::data::live_registry(&site.dir, &db).unwrap();
    let crypto = open_crypto(&site.dir, &db).unwrap();
    let policy = DataPolicy {
        environment: Environment::Dev,
        owner: false,
        account_id: MEMBER,
        email: "member@example.test",
        via: formalys::access::ActorVia::Ai,
        grants: &Scoped,
    };
    let fields = vec!["name".to_string()];
    let query = |search| Projection {
        fields: &fields,
        filters: &[],
        search,
        sort: None,
        limit: 10,
        offset: 0,
    };
    let read = |search| {
        view::project_rows(
            &db,
            &registry,
            &policy,
            &crypto,
            "SALES_Customer",
            &query(search),
        )
        .unwrap()
    };
    let (rows, total) = read(None);
    assert_eq!(total, 1);
    assert_eq!(
        Value::Object(rows[0].clone()),
        json!({"id":1,"sys_version":1,"name":"Acme"})
    );
    // The search cannot widen the scope.
    assert_eq!(read(Some((fields.as_slice(), "Beta"))).1, 0);
}
