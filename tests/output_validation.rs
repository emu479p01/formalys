//! The data validation report.
mod output_support;

use axum::http::StatusCode;
use output_support::*;
use serde_json::{Value, json};

const REPORT: &str = "/api/system/data-validation-report";

async fn report(h: &Harness, query: &str) -> Value {
    let reply = h.get(&format!("{REPORT}{query}"), owner()).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    reply.json()
}

/// A table, and `bad` rows whose code is over the limit among `rows`.
async fn filled(rows: i64, every: i64) -> Harness {
    let h = erp().await;
    h.artifact(base(
        "table",
        "ERP_Item",
        json!({"fields":[
            {"name":"code","type":"string","maxLength":10},
            {"name":"hidden","type":"string","encrypted":true,"maxLength":1},
            {"name":"title","type":"string","mandatory":true}
        ]}),
    ))
    .await;
    h.sql(&format!(
        "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<{rows})
         INSERT INTO ERP_Item(code, title, createdBy, modifiedBy)
         SELECT CASE WHEN i%{every}=0 THEN 'LONG-CODE-'||i||'-xxxx' ELSE 'A'||i END, 'T', 'seed', 'seed' FROM n"
    ));
    h
}

#[tokio::test]
async fn pages_come_from_one_scan_until_it_is_refreshed_or_gone() {
    let h = filled(5_000, 4).await;
    let first = report(&h, "?refresh=1").await;
    assert_eq!(first["count"], json!(1250));
    assert_eq!(first["violations"].as_array().unwrap().len(), 500);
    assert_eq!(first["nextOffset"], json!(500));
    assert_eq!(first["truncated"], json!(false));
    assert_eq!(
        first["violations"][0],
        json!({"table":"ERP_Item","id":4,"field":"code","issue":"exceeds maxLength 10"})
    );

    let id = first["scanId"].as_str().unwrap();
    let second = report(&h, &format!("?offset=500&refresh=1&scanId={id}")).await;
    assert_eq!(second["scannedAt"], first["scannedAt"]);
    assert_eq!(second["scanId"], first["scanId"]);
    assert_eq!(second["nextOffset"], json!(1000));
    let last = report(&h, "?offset=1000").await;
    assert_eq!(last["violations"].as_array().unwrap().len(), 250);
    assert_eq!(last["nextOffset"], Value::Null);
    assert_eq!(report(&h, "").await["scanId"], first["scanId"]);

    let refreshed = report(&h, "?refresh=1").await;
    assert_ne!(refreshed["scanId"], first["scanId"]);
    let stale = h
        .get(&format!("{REPORT}?offset=500&scanId={id}"), owner())
        .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert!(stale.text().contains("changed"), "{}", stale.text());

    formalys::output::validation::forget(&h.dir);
    let expired = h.get(&format!("{REPORT}?offset=500"), owner()).await;
    assert_eq!(expired.status, StatusCode::CONFLICT);
    assert!(expired.text().contains("expired"), "{}", expired.text());
    assert_eq!(report(&h, "").await["count"], json!(1250));
}

#[tokio::test]
async fn refreshes_that_arrive_together_do_not_reuse_an_older_scan() {
    let h = filled(20_000, 10).await;
    let (a, b, c) = tokio::join!(
        report(&h, "?refresh=1"),
        report(&h, "?refresh=1"),
        report(&h, "?refresh=1")
    );
    let mut ids = [&a["scanId"], &b["scanId"], &c["scanId"]].map(Value::to_string);
    ids.sort();
    let distinct = 1 + ids.windows(2).filter(|pair| pair[0] != pair[1]).count();
    // The first scans alone; the two that arrived during it share the next.
    assert!((2..=3).contains(&distinct), "{ids:?}");
    assert_eq!(a["count"], json!(2000));
}

#[tokio::test]
async fn every_kind_of_problem_is_found_without_reading_encrypted_fields() {
    let h = erp().await;
    seed(&h).await;
    assert_eq!(report(&h, "?refresh=1").await["count"], json!(0));
    h.sql(
        "PRAGMA foreign_keys=OFF;
         UPDATE ERP_SalesTable SET status=9 WHERE salesId='SO1';
         UPDATE ERP_SalesTable SET custId=99999 WHERE salesId='SO2';
         UPDATE ERP_SalesTable SET orderDate='2026-08-15T10:00:00Z', totalAmount='many' WHERE salesId='SO3';",
    );
    let found = report(&h, "?refresh=1").await;
    let issues: Vec<String> = found["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            format!(
                "{} {}",
                item["field"].as_str().unwrap(),
                item["issue"].as_str().unwrap()
            )
        })
        .collect();
    for expected in [
        "status is not a valid enum value",
        "custId references a missing record",
        "orderDate contains a timestamp instead of a date",
        "totalAmount is not a finite number",
    ] {
        assert!(
            issues.iter().any(|item| item == expected),
            "{expected}: {issues:?}"
        );
    }
    assert!(!found.to_string().contains("secret"));
}

#[tokio::test]
async fn only_the_owner_reads_the_report() {
    let h = erp().await;
    h.grant(Some("ERP_Analyst"), true);
    assert_eq!(h.get(REPORT, member()).await.status, StatusCode::FORBIDDEN);
    assert_eq!(
        h.request("GET", REPORT, None, None, None).await.status,
        StatusCode::UNAUTHORIZED
    );
    report(&h, "").await;
    assert_eq!(
        h.count("SELECT count(*) FROM FW_Audit WHERE operation='data.validation-report' AND outcome='success'"),
        1
    );
}
