//! Generated matrix of AI data access, and what must stay unlearnable. Expected results come
//! from the table below, not from the implementation.
#[path = "common/ai_data.rs"]
mod common;

use axum::http::StatusCode;
use common::*;
use formalys::http::error::ApiError;
use serde_json::{Value, json};

/// Who, and whether their own rights let them use the sales data.
const PERSONAS: &[(&str, i64, bool)] = &[
    ("owner", OWNER, true),
    ("open_and_privilege", MEMBER, true),
    ("open_only", OPEN_ONLY, false),
    ("privilege_only", PRIVILEGE_ONLY, false),
    ("customize_only", CUSTOMIZE_ONLY, false),
    ("disabled", DISABLED, false),
    ("no_session", 0, false),
];

/// The policy of the table, and what it lets the AI do: read, create, edit.
const POLICIES: &[(&str, [bool; 3])] = &[
    ("off", [false, false, false]),
    ("read", [true, false, false]),
    ("create", [true, true, false]),
    ("edit", [true, false, true]),
];

/// A field and whether it can be used when the table can. `city` is opened, `note` is not,
/// `token` is encrypted and stays closed even with a policy row.
const FIELDS: &[(&str, bool)] = &[("city", true), ("note", false), ("token", false)];

/// The table asked for from the sales app, and whether it belongs to it.
const TABLES: &[(&str, bool)] = &[("SALES_Customer", true), ("STOCK_Item", false)];

fn unavailable(error: &ApiError) {
    assert_eq!(
        (error.status, error.code, error.message.as_str()),
        (StatusCode::NOT_FOUND, "not_found", "Not available")
    );
}

async fn apply_policy(site: &Site, policy: &str) {
    let allows = POLICIES.iter().find(|(name, _)| *name == policy).unwrap().1;
    let tables = if policy == "off" {
        json!([])
    } else {
        json!([table(
            "SALES_Customer",
            allows[1],
            allows[2],
            &["name", "city"]
        )])
    };
    site.set_policy("sales", policy != "off", tables).await;
    // The other app is open to AI as well; rights there are what stop people.
    let name = if policy == "off" {
        json!([])
    } else {
        json!([table("STOCK_Item", allows[1], allows[2], &["name"])])
    };
    site.set_policy("stock", policy != "off", name).await;
    site.db()
        .execute(
            "INSERT OR IGNORE INTO FW_AiDataField VALUES('sales','SALES_Customer','token')",
            [],
        )
        .unwrap();
}

#[tokio::test]
async fn rights_times_policy_times_field_times_app() {
    let site = Site::new().await;
    let row = site
        .record(
            "SALES_Customer",
            json!({"name":"Acme","city":"Bangkok","note":"n","token":"s"}),
        )
        .await;
    for (policy, [read, create, edit]) in POLICIES {
        apply_policy(&site, policy).await;
        for (persona, person, rights) in PERSONAS {
            let person = *person;
            let conversation = if person > 0 {
                site.conversation(person)
            } else {
                0
            };
            for (table, same_app) in TABLES {
                let usable = *rights && *same_app;
                let described = site.tool(person, "describe_data", json!({"table":table}));
                let cell = format!("{persona} {policy} {table}");
                assert_eq!(described.is_ok(), usable && *read, "{cell}");
                for (field, openable) in FIELDS {
                    let cell = format!("{cell} {field}");
                    let visible = usable && *read && *openable;
                    if let Ok((_, body)) = &described {
                        assert_eq!(
                            body.to_string().contains(&format!("\"name\":\"{field}\"")),
                            visible,
                            "{cell}"
                        );
                    }
                    let found = site.tool(
                        person,
                        "search_records",
                        json!({"table":table,"filters":[{"field":field,"op":"eq","value":"Bangkok"}]}),
                    );
                    assert_eq!(found.is_ok(), visible, "search {cell}");
                    if let Err(error) = &found {
                        unavailable(error);
                    }
                    for (tool, args, allowed) in [
                        (
                            "propose_record_create",
                            json!({"table":table,"values":{(*field):"x"}}),
                            *create,
                        ),
                        (
                            "propose_record_update",
                            json!({"table":table,"id":row,"sysVersion":1,"values":{(*field):"x"}}),
                            *edit,
                        ),
                    ] {
                        let result = site.tool_in(person, "sales", conversation, tool, args);
                        assert_eq!(result.is_ok(), visible && allowed, "{tool} {cell}");
                        if let Err(error) = &result {
                            unavailable(error);
                        }
                    }
                }
            }
            if person > 0 {
                site.db()
                    .execute("DELETE FROM FW_AiRecordProposal", [])
                    .unwrap();
            }
        }
    }
}

#[tokio::test]
async fn a_closed_field_answers_like_a_missing_one_and_changes_nothing() {
    let site = Site::new().await;
    for (name, note, salary) in [("a", "zulu", 9), ("b", "alpha", 1), ("c", "mike", 5)] {
        site.record(
            "SALES_Customer",
            json!({"name":name,"city":"x","note":note,"salary":salary}),
        )
        .await;
    }
    site.open_sales().await;
    for closed in ["note", "salary", "token", "createdBy", "nothing"] {
        let table = "SALES_Customer";
        for (tool, args) in [
            (
                "search_records",
                json!({"table":table,"filters":[{"field":closed,"op":"contains","value":"a"}]}),
            ),
            (
                "search_records",
                json!({"table":table,"sort":{"field":closed}}),
            ),
            (
                "summarize_records",
                json!({"table":table,"measures":[{"fn":"count"}],"groupBy":closed}),
            ),
            (
                "summarize_records",
                json!({"table":table,"measures":[{"fn":"count","field":closed}]}),
            ),
            (
                "summarize_records",
                json!({"table":table,"measures":[{"fn":"max","field":closed}]}),
            ),
            (
                "summarize_records",
                json!({"table":table,"measures":[{"fn":"count"}],
                       "filters":[{"field":closed,"op":"gt","value":1}]}),
            ),
        ] {
            unavailable(&site.tool(MEMBER, tool, args).unwrap_err());
        }
    }
    // Text that only closed fields hold finds nothing, and the total does not count it.
    for text in ["zulu", "9"] {
        let found = site.ok(
            MEMBER,
            "search_records",
            json!({"table":"SALES_Customer","search":text}),
        );
        assert_eq!(
            (&found["total"], &found["records"]),
            (&json!(0), &json!([]))
        );
    }
    // Closed and hidden tables answer like missing ones.
    for table in ["SALES_Hidden", "STOCK_Item", "SALES_Missing", "FW_Account"] {
        for tool in ["describe_data", "search_records", "get_record"] {
            let mut args = json!({"table":table});
            if tool == "get_record" {
                args["id"] = json!(1);
            }
            unavailable(&site.tool(MEMBER, tool, args).unwrap_err());
        }
    }
    unavailable(
        &site
            .tool_in(MEMBER, "nothing", 0, "describe_data", json!({}))
            .unwrap_err(),
    );
    assert_eq!(
        site.count("SELECT count(*) FROM FW_Audit WHERE operation LIKE '%SALES_Hidden%' OR operation LIKE '%SALES_Missing%'"),
        0
    );
    assert!(site.count("SELECT count(*) FROM FW_Audit WHERE operation='ai.tool.describe_data' AND outcome='denied'") > 0);
}

#[tokio::test]
async fn references_reveal_a_target_only_when_it_is_open() {
    let site = Site::new().await;
    let customer = site.record("SALES_Customer", json!({"name":"Acme"})).await;
    let hidden = site.record("SALES_Hidden", json!({"name":"Vault"})).await;
    site.record(
        "SALES_Order",
        json!({"number":"1","customer":customer,"secret":hidden}),
    )
    .await;
    // The order alone is open, then the customer without its title field.
    let order = table(
        "SALES_Order",
        false,
        false,
        &["number", "customer", "secret"],
    );
    for tables in [
        json!([order.clone()]),
        json!([order, table("SALES_Customer", false, false, &["city"])]),
    ] {
        site.set_policy("sales", true, tables).await;
        for body in [
            site.ok(MEMBER, "get_record", json!({"table":"SALES_Order","id":1})),
            site.ok(
                MEMBER,
                "summarize_records",
                json!({"table":"SALES_Order","measures":[{"fn":"count"}],"groupBy":"customer"}),
            ),
            site.ok(MEMBER, "describe_data", json!({"table":"SALES_Order"})),
        ] {
            let text = body.to_string();
            assert!(!text.contains("Acme") && !text.contains("Vault"), "{text}");
            assert!(!text.contains("SALES_Hidden"), "{text}");
        }
    }
}

#[tokio::test]
async fn only_the_master_admin_sets_the_policy_and_only_openable_names() {
    let site = Site::new().await;
    let path = "/api/ai/data-access/sales";
    for person in [MEMBER, CUSTOMIZE_ONLY] {
        for (method, path) in [("GET", "/api/ai/data-access"), ("GET", path), ("PUT", path)] {
            let (status, _) = site
                .call_http(person, method, path, json!({"enabled":true,"tables":[]}))
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{person} {method} {path}");
        }
    }
    assert_eq!(
        site.call_http(0, "PUT", path, json!({})).await.0,
        StatusCode::UNAUTHORIZED
    );
    for tables in [
        json!([table("SALES_Customer", false, false, &["token"])]),
        json!([table("SALES_Customer", false, false, &["nothing"])]),
        json!([table("STOCK_Item", false, false, &[])]),
        json!([table("FW_Account", false, false, &[])]),
        json!([{"name":"SALES_Customer","read":false,"create":true,"edit":false,"fields":[]}]),
        json!([
            table("SALES_Order", false, false, &[]),
            table("SALES_Order", false, false, &[])
        ]),
    ] {
        let (status, body) = site
            .call_http(OWNER, "PUT", path, json!({"enabled":true,"tables":tables}))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["code"], "invalid_policy");
    }
    assert_eq!(site.count("SELECT count(*) FROM FW_AiDataTable"), 0);

    let (status, body) = site.call_http(OWNER, "GET", path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false);
    let token = &body["tables"][0]["fields"][4];
    assert_eq!(
        (&token["name"], &token["open"], &token["blocked"]),
        (&json!("token"), &json!(false), &json!("encrypted"))
    );
    site.open_sales().await;
    let (_, body) = site
        .call_http(OWNER, "GET", "/api/ai/data-access", Value::Null)
        .await;
    assert_eq!(
        body["apps"][0],
        json!({"app":"sales","label":"sales","enabled":true,"tableCount":3,"openTables":2})
    );

    site.db()
        .execute(
            "UPDATE FW_Session SET signed_in_at=1 WHERE account_id=1",
            [],
        )
        .unwrap();
    let (status, body) = site
        .call_http(OWNER, "PUT", path, json!({"enabled":false,"tables":[]}))
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::FORBIDDEN, &json!("reauth_required"))
    );
    assert_eq!(
        site.count("SELECT count(*) FROM FW_AiDataApp WHERE enabled=1"),
        1
    );
    assert_eq!(site.count("SELECT count(*) FROM FW_Audit WHERE operation='ai.data_access.update' AND outcome='success'"), 1);
    assert!(site.count("SELECT count(*) FROM FW_Audit WHERE operation='ai.data_access.update' AND outcome='denied'") > 0);
}
