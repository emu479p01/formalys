//! Views and charts: Emu `views.test.ts` and `viewFilterTypes.test.ts`, plus the
//! permission rules Formalys adds.
mod output_support;

use axum::http::StatusCode;
use formalys::access::{ActorVia, AppGrant, Environment};
use formalys::data::view::compile;
use formalys::data::{DataError, DataOp, DataPolicy, Grants};
use formalys::output::{self, Who, view as output_view};
use output_support::*;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::HashMap;

const DATA: &str = "/api/views/ERP_CustomerSalesView/data";

#[tokio::test]
async fn joins_aggregates_typed_parameters_and_paging_use_bound_values() {
    let h = erp().await;
    seed(&h).await;
    h.grant(Some("ERP_Analyst"), true);
    let reply = h
        .get(&format!("{DATA}?param.minimum=0.1&limit=1"), member())
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let body = reply.json();
    assert_eq!(body["data"][0]["customer"], "=Formula Co");
    assert_eq!(body["data"][0]["orders"], 1);
    assert_eq!(body["data"][0]["total"], 125);
    assert_eq!(body["limit"], 1);
    assert_eq!(body["hasMore"], true);
    assert_eq!(body["schema"][3]["type"], "real");
    let next = h.get(&format!("{DATA}?limit=1&offset=1"), member()).await;
    // 0.1 + 0.2 is added in decimal: the response holds 0.3, not 0.30000000000000004.
    assert!(next.text().contains("\"total\":0.3,"), "{}", next.text());
    assert!(next.text().contains("\"average\":0.15}"), "{}", next.text());
    let injection = h
        .get(&format!("{DATA}?param.minimum=0%20OR%201=1"), member())
        .await;
    assert_eq!(injection.status, StatusCode::UNPROCESSABLE_ENTITY);
    let twice = h
        .get(&format!("{DATA}?param.minimum=1&param.minimum=2"), member())
        .await;
    assert_eq!(twice.status, StatusCode::UNPROCESSABLE_ENTITY);
    let schema = h
        .get("/api/views/ERP_CustomerSalesView/schema", member())
        .await;
    assert_eq!(schema.status, StatusCode::OK);
    assert_eq!(schema.json()["label"], "Customer sales");
    assert_eq!(schema.json()["parameters"][0]["name"], "minimum");
    let chart = h.get("/api/charts/ERP_CustomerSalesChart", member()).await;
    assert_eq!(chart.status, StatusCode::OK, "{}", chart.text());
    assert_eq!(chart.json()["type"], "bar");
}

#[tokio::test]
async fn every_view_and_chart_route_refuses_and_hides() {
    let h = erp().await;
    seed(&h).await;
    let paths = [
        "/api/views/ERP_CustomerSalesView/schema",
        "/api/views/ERP_CustomerSalesView/data",
        "/api/views/ERP_CustomerSalesView/export",
        "/api/views/ERP_CustomerSalesView/export?preflight=1",
        "/api/charts/ERP_CustomerSalesChart",
    ];
    let missing = h.get("/api/views/ERP_NoSuchView/data", member()).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    // Role only, app only, and a join to a table the role may not read.
    for (role, open) in [
        (Some("ERP_Analyst"), false),
        (None, true),
        (Some("ERP_CustomerOnly"), true),
    ] {
        h.grant(role, open);
        for path in paths {
            let reply = h.get(path, member()).await;
            assert_eq!(
                reply.status,
                StatusCode::NOT_FOUND,
                "{role:?} {open} {path}"
            );
            assert_eq!(reply.bytes, missing.bytes, "same answer as a missing view");
        }
    }
    // A refused caller learns nothing from a bad parameter.
    let bad = h.get(&format!("{DATA}?param.minimum=x"), member()).await;
    assert_eq!(bad.status, StatusCode::NOT_FOUND);
    for path in paths {
        let anonymous = h.request("GET", path, None, None, None).await;
        assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED, "{path}");
    }
    assert!(h.count("SELECT count(*) FROM FW_Audit WHERE account_id=2 AND outcome='denied'") > 0);
    // Owner access is audited.
    let before = h
        .count("SELECT count(*) FROM FW_Audit WHERE account_id=1 AND operation LIKE 'data.read:%'");
    assert_eq!(h.get(DATA, owner()).await.status, StatusCode::OK);
    let after = h
        .count("SELECT count(*) FROM FW_Audit WHERE account_id=1 AND operation LIKE 'data.read:%'");
    assert_eq!(after, before + 2);
    // Revocation works on the next request.
    h.grant(Some("ERP_Analyst"), true);
    assert_eq!(h.get(DATA, member()).await.status, StatusCode::OK);
    h.sql("UPDATE FW_Account SET enabled=0 WHERE id=2");
    assert_eq!(h.get(DATA, member()).await.status, StatusCode::NOT_FOUND);
}

/// Reads everything, but only rows of one customer.
struct OneCustomer(String);

impl Grants for OneCustomer {
    fn app_grant(&self, _: &Connection, _: i64, _: &str) -> AppGrant {
        AppGrant {
            open: true,
            customize: false,
        }
    }
    fn object_privilege(&self, _: &Connection, _: i64, _: &str, op: DataOp) -> bool {
        op == DataOp::Read
    }
    fn row_scope(&self, _: &Connection, _: i64, table: &str) -> Option<(String, String)> {
        match table {
            "ERP_CustTable" => Some(("id".into(), self.0.clone())),
            "ERP_SalesTable" => Some(("custId".into(), self.0.clone())),
            _ => None,
        }
    }
}

#[tokio::test]
async fn row_scope_applies_through_joins_and_totals() {
    let h = erp().await;
    let (acme, _) = seed(&h).await;
    let db = Connection::open(h.dir.join("web.db")).unwrap();
    let registry = formalys::data::live_registry(&h.dir, &db).unwrap();
    let grants = OneCustomer(acme.to_string());
    let policy = DataPolicy {
        environment: Environment::Dev,
        owner: false,
        account_id: 2,
        email: "member@example.test",
        via: ActorVia::Session,
        grants: &grants,
    };
    let view = registry.view("ERP_CustomerSalesView").unwrap();
    let compiled = compile(&db, &registry, &policy, view, &HashMap::new(), true).unwrap();
    let rows = compiled.rows(&db, 100, 0).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][1].text(), "Acme");
    assert_eq!(rows[0][2].text(), "2");
    assert_eq!(rows[0][3].text(), "0.3");
    assert!(!compiled.exists_beyond(&db, 1).unwrap());

    // A view naming an encrypted field is refused wherever it appears.
    for change in [
        json!({"columns":[{"name":"x","expression":{"type":"field","ref":"c.secret"}}]}),
        json!({"filters":[{"ref":"c.secret","operator":"eq","value":"x"}]}),
        json!({"groupBy":["c.secret"]}),
        json!({"columns":[{"name":"x","expression":{"type":"aggregate","fn":"count","ref":"c.secret"}}]}),
    ] {
        let mut value = serde_json::to_value(view).unwrap();
        for (key, item) in change.as_object().unwrap() {
            value[key] = item.clone();
        }
        let altered = serde_json::from_value(value).unwrap();
        let error = compile(&db, &registry, &policy, &altered, &HashMap::new(), true).unwrap_err();
        assert!(matches!(error, DataError::Invalid(_)), "{change}");
    }
}

#[tokio::test]
async fn csv_export_is_labelled_formula_safe_and_reports_a_cut() {
    let h = erp().await;
    seed(&h).await;
    let reply = h
        .get(
            "/api/views/ERP_CustomerSalesView/export?format=csv",
            owner(),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(
        reply.header("content-type"),
        Some("text/csv; charset=utf-8")
    );
    assert_eq!(reply.header("x-emu-export-truncated"), None);
    let text = reply.text();
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(lines[0], "customerId,customer,orders,total,average");
    assert!(lines[1].contains("'=Formula Co"), "{text}");
    assert!(lines[2].ends_with("Acme,2,0.3,0.15"), "{text}");
    let xlsx = h
        .get(
            "/api/views/ERP_CustomerSalesView/export?format=xlsx",
            owner(),
        )
        .await;
    assert_eq!(xlsx.status, StatusCode::UNPROCESSABLE_ENTITY);
    let preflight = h
        .get(
            "/api/views/ERP_CustomerSalesView/export?preflight=1",
            owner(),
        )
        .await;
    assert_eq!(preflight.json(), json!({"truncated":false,"cap":100_000}));

    // The cap boundary, with a small cap.
    for (cap, truncated, lines) in [(1, true, 2), (2, false, 3)] {
        for preflight in [false, true] {
            let mut request = HashMap::new();
            if preflight {
                request.insert("preflight".to_string(), "1".to_string());
            }
            let export = output::read(h.state.clone(), Who::Session(owner()), move |ctx, audit| {
                output_view::export(ctx, audit, "ERP_CustomerSalesView", &request, cap)
            })
            .await
            .unwrap();
            match export {
                output_view::Export::Preflight { truncated: cut, .. } => assert_eq!(cut, truncated),
                output_view::Export::Csv {
                    bytes,
                    truncated: cut,
                    ..
                } => {
                    assert_eq!(cut, truncated.then_some(cap));
                    assert_eq!(String::from_utf8(bytes).unwrap().lines().count(), lines);
                }
            }
        }
    }
}

#[tokio::test]
async fn every_chart_type_is_served_and_empty_data_is_an_empty_list() {
    let h = erp().await;
    for kind in ["line", "pie", "donut"] {
        h.artifact(base(
            "chart",
            &format!("ERP_Chart_{kind}"),
            json!({"type":kind,"view":"ERP_CustomerSalesView","dimension":"customer","measures":[{"field":"total"}]}),
        ))
        .await;
        let reply = h
            .get(&format!("/api/charts/ERP_Chart_{kind}"), owner())
            .await;
        assert_eq!(reply.json()["type"], kind, "{}", reply.text());
    }
    h.artifact(base(
        "chart",
        "ERP_Chart_kpi",
        json!({"type":"kpi","view":"ERP_CustomerSalesView","measures":[{"field":"total"}]}),
    ))
    .await;
    let reply = h.get("/api/charts/ERP_Chart_kpi", owner()).await;
    assert_eq!(reply.json()["type"], "kpi");
    let empty = h.get(DATA, owner()).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(empty.json()["data"], json!([]));
    assert_eq!(empty.json()["hasMore"], false);
    h.grant(None, true);
    let refused = h.get("/api/charts/ERP_Chart_kpi", member()).await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
}

/// Emu `viewFilterTypes.test.ts`: every field type, literal and parameter.
#[tokio::test]
async fn view_filters_bind_every_field_type() {
    let h = erp().await;
    h.artifact(base(
        "table",
        "ERP_Types",
        json!({"fields":[
            {"name":"code","type":"string"},{"name":"qty","type":"int"},{"name":"price","type":"real"},
            {"name":"flag","type":"boolean"},{"name":"day","type":"date"},{"name":"at","type":"datetime"},
            {"name":"status","type":"enum","enumName":"ERP_Status"},
            {"name":"customer","type":"reference","reference":{"table":"ERP_CustTable"}}
        ]}),
    ))
    .await;
    let one = |reference: &str, operator: &str, value: Value| json!({"ref":reference,"operator":operator,"value":value});
    let param = |name: &str| json!({"parameter":name});
    let declare = |name: &str, kind: &str| json!([{"name":name,"type":kind}]);
    #[allow(clippy::type_complexity)]
    #[rustfmt::skip]
    let cases: Vec<(&str, Vec<Value>, Value, &str, &[&str])> = vec![
        ("StringEq", vec![one("t.code","eq",json!("A"))], json!([]), "", &["A"]),
        ("StringContains", vec![one("t.code","contains",json!("B"))], json!([]), "", &["B"]),
        ("IntGt", vec![one("t.qty","gt",json!(1))], json!([]), "", &["B"]),
        ("RealLte", vec![one("t.price","lte",json!(1.5))], json!([]), "", &["A","C"]),
        ("BoolFalse", vec![one("t.flag","eq",json!(false))], json!([]), "", &["B","C"]),
        ("BoolTrue", vec![one("t.flag","eq",json!(true))], json!([]), "", &["A"]),
        ("BoolNeTrue", vec![one("t.flag","ne",json!(true))], json!([]), "", &["B","C"]),
        ("BoolIn", vec![one("t.flag","in",json!([false]))], json!([]), "", &["B","C"]),
        ("DateGte", vec![one("t.day","gte",json!("2027-02-01"))], json!([]), "", &["B"]),
        ("DateTimeLt", vec![one("t.at","lt",json!("2027-01-02T00:00:00.000Z"))], json!([]), "", &["A"]),
        ("EnumEq", vec![one("t.status","eq",json!(1))], json!([]), "", &["B"]),
        ("ReferenceIn", vec![one("t.customer","in",json!([1]))], json!([]), "", &["A","B"]),
        ("NullEq", vec![one("t.qty","eq",Value::Null)], json!([]), "", &["C"]),
        ("ParamBoolFalse", vec![one("t.flag","eq",param("paid"))], declare("paid","boolean"), "param.paid=false", &["B","C"]),
        ("ParamBoolTrue", vec![one("t.flag","eq",param("paid"))], declare("paid","boolean"), "param.paid=1", &["A"]),
        ("ParamInt", vec![one("t.qty","eq",param("q"))], declare("q","int"), "param.q=1", &["A"]),
        ("ParamReal", vec![one("t.price","gt",param("p"))], declare("p","real"), "param.p=1.5", &["B"]),
        ("ParamDate", vec![one("t.day","lt",param("d"))], declare("d","date"), "param.d=2027-02-01", &["A","C"]),
        ("ParamDateTime", vec![one("t.at","gte",param("a"))], declare("a","datetime"), "param.a=2027-01-02T00:00:00Z", &["B","C"]),
        ("ParamEnumIn", vec![one("t.status","in",param("s"))], declare("s","int"), "param.s=0,1", &["A","B","C"]),
        ("ParamSharedInAndEq", vec![one("t.flag","eq",param("f")), one("t.flag","in",param("f"))], declare("f","boolean"), "param.f=true", &["A"]),
        ("ParamDateTimeSharedIn", vec![one("t.at","gte",param("a")), one("t.at","in",param("a"))], declare("a","datetime"), "param.a=2027-01-02T00:00:00Z", &["B"]),
        ("BoolEqNull", vec![one("t.flag","eq",Value::Null)], json!([]), "", &["B","C"]),
        ("BoolNeNull", vec![one("t.flag","ne",Value::Null)], json!([]), "", &["A"]),
        ("ParamString", vec![one("t.code","eq",param("c"))], declare("c","string"), "param.c=C", &["C"]),
    ];
    for (name, filters, parameters, _, _) in &cases {
        h.artifact(view(
            &format!("ERP_Types{name}"),
            json!({
                "source":{"table":"ERP_Types","alias":"t"},
                "columns":[field("code","t.code")],
                "parameters":parameters,
                "filters":filters,
                "orderBy":[{"column":"code","direction":"asc"}]
            }),
        ))
        .await;
    }
    h.artifact(view(
        "ERP_TypesByCustomerUnpaid",
        json!({
            "source":{"table":"ERP_CustTable","alias":"c"},
            "joins":[{"type":"left","table":"ERP_Types","alias":"t","on":[{"left":"c.id","right":"t.customer"}]}],
            "columns":[field("customer","c.name"), field("code","t.code")],
            "filters":[one("t.flag","eq",json!(false))],
            "orderBy":[{"column":"customer","direction":"asc"},{"column":"code","direction":"asc"}]
        }),
    ))
    .await;
    let first = h
        .record("ERP_CustTable", json!({"accountNum":"C1","name":"One"}))
        .await;
    let second = h
        .record("ERP_CustTable", json!({"accountNum":"C2","name":"Two"}))
        .await;
    h.record(
        "ERP_CustTable",
        json!({"accountNum":"C3","name":"Three (no rows)"}),
    )
    .await;
    assert_eq!(first, 1);
    h.record("ERP_Types", json!({"code":"A","qty":1,"price":1.5,"flag":true,"day":"2027-01-15","at":"2027-01-01T08:00:00.000Z","status":0,"customer":first})).await;
    h.record("ERP_Types", json!({"code":"B","qty":5,"price":9.25,"flag":false,"day":"2027-02-01","at":"2027-01-02T00:00:00.000Z","status":1,"customer":first})).await;
    h.record("ERP_Types", json!({"code":"C","price":0,"day":"2027-01-31","at":"2027-03-01T00:00:00.000Z","status":0,"customer":second})).await;
    // An unset boolean is stored as 0.
    assert_eq!(h.count("SELECT flag FROM ERP_Types WHERE code='C'"), 0);
    for (name, _, _, query, expected) in &cases {
        let reply = h
            .get(&format!("/api/views/ERP_Types{name}/data?{query}"), owner())
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{name}: {}", reply.text());
        let body = reply.json();
        let codes: Vec<&str> = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["code"].as_str().unwrap())
            .collect();
        assert_eq!(&codes, expected, "{name}");
    }
    let unpaid = h
        .get("/api/views/ERP_TypesByCustomerUnpaid/data", owner())
        .await;
    assert_eq!(
        unpaid.json()["data"],
        json!([{"customer":"One","code":"B"},{"customer":"Two","code":"C"}])
    );
    let bad = h
        .get(
            "/api/views/ERP_TypesParamSharedInAndEq/data?param.f=maybe",
            owner(),
        )
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    let generic = h
        .get(
            "/api/data/ERP_Types?filter.flag.eq=false&sort=code",
            owner(),
        )
        .await;
    let body = generic.json();
    let codes: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["B", "C"]);
}
