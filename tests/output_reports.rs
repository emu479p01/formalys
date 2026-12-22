//! Report PDFs: rights, parameters, caps, and what is printed.
mod output_support;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use formalys::access::{ActorVia, AppGrant, Environment};
use formalys::data::view::{RowFilter, read_rows, rows_beyond};
use formalys::data::{DataOp, DataPolicy, Grants};
use lopdf::{Document, Object};
use output_support::*;
use rusqlite::Connection;
use serde_json::{Value, json};
use tower::ServiceExt;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAADwAAAAYCAIAAAApowkFAAAAQElEQVR42u3OQQ0AIAwAsTlBIrpwgxYUIGF7EZY0ufelMeZOOyvSXn4CGhoaGhoaui36N1DlAw0NDQ0NDd0WfQGO5lzJzxYQPwAAAABJRU5ErkJggg==";
const PHOTO: &str = "iVBORw0KGgoAAAANSUhEUgAAADwAAAAYCAIAAAApowkFAAAANklEQVR42u3OMQ0AMAgAMJwgACtThiqkIWEXX5MKaGS/I1N1JKSlpaWlpaWlpaWlpaWlpaX/Frulvzz+TZB1AAAAAElFTkSuQmCC";

const LIST: &str = "/api/report/ERP_CustListReport/pdf";
const ORDERS: &str = "/api/report/ERP_OrderReport/pdf";

fn png() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(PHOTO)
        .unwrap()
}

fn text(id: &str, x: f32, width: f32, text: &str) -> Value {
    json!({"id":id,"type":"text","x":x,"y":0,"width":width,"height":16,"text":text})
}

fn value(id: &str, x: f32, width: f32, field: &str) -> Value {
    json!({"id":id,"type":"field","x":x,"y":0,"width":width,"height":16,"field":field})
}

/// The customer list and the order report, and the role that may print them.
async fn reports() -> Harness {
    let h = erp().await;
    h.artifact(base(
        "report",
        "ERP_CustListReport",
        json!({"label":"Customer list","dataSource":"ERP_CustTable",
            "parameters":[{"field":"accountNum","operator":"eq","label":"Account"}],
            "bands":[
                {"kind":"header","height":30,"elements":[text("title", 0.0, 300.0, "Customer list")]},
                {"kind":"detail","height":16,"elements":[value("account", 0.0, 100.0, "accountNum"), value("name", 100.0, 200.0, "name")]}
            ]}),
    ))
    .await;
    h.artifact(base(
        "report",
        "ERP_OrderReport",
        json!({"label":"Orders","dataSource":"ERP_CustTable",
            "assets":[{"id":"mark","name":"mark.png","mimeType":"image/png","dataBase64":PNG}],
            "bands":[
                {"kind":"header","displayOn":"everyPage","height":48,"elements":[
                    text("title", 0.0, 200.0, "ใบสรุปยอดขาย ลูกค้า {count} ราย"),
                    {"id":"mark","type":"image","x":380,"y":0,"width":60,"height":24,"image":{"source":"asset","assetId":"mark"}},
                    {"id":"rule","type":"line","x":0,"y":40,"width":500,"height":1}
                ]},
                {"kind":"detail","height":44,"elements":[
                    value("name", 0.0, 260.0, "name"),
                    {"id":"sum","type":"text","x":260,"y":0,"width":200,"height":16,"text":"ยอดรวม {sum:ERP_SalesTable.totalAmount:#,##0.00}"},
                    {"id":"photo","type":"image","x":0,"y":18,"width":60,"height":24,"image":{"source":"attachment","attachmentName":"photo.png"}}
                ]},
                {"kind":"footer","displayOn":"everyPage","height":20,"elements":[text("pages", 0.0, 200.0, "หน้า {page} / {pages}")]},
                {"kind":"footer","displayOn":"lastPage","height":20,"elements":[text("grand", 0.0, 400.0, "ยอดสุทธิทั้งสิ้น {sum:ERP_SalesTable.totalAmount:#,##0.00} บาท")]}
            ],
            "lineSources":[{"table":"ERP_SalesTable","refField":"custId","bands":[
                {"kind":"detail","layout":"tablix","height":18,"elements":[],"tablix":{
                    "columns":[
                        {"field":"salesId","label":"เลขที่"},
                        {"field":"orderDate","label":"วันที่"},
                        {"field":"status","label":"สถานะ"},
                        {"field":"paid","label":"ชำระแล้ว"},
                        {"field":"custId","label":"ลูกค้า"},
                        {"field":"totalAmount","label":"จำนวนเงิน","format":"#,##0.00"}
                    ]}}
            ]}]}),
    ))
    .await;
    for (privilege, read) in [
        (
            "ERP_PrintPrivilege",
            vec!["ERP_CustTable", "ERP_SalesTable"],
        ),
        ("ERP_PrintCustomerPrivilege", vec!["ERP_CustTable"]),
    ] {
        let permissions: Vec<Value> = read
            .iter()
            .map(|table| json!({"table":table,"read":true}))
            .collect();
        h.artifact(base(
            "privilege",
            privilege,
            json!({"tablePermissions":permissions,"reports":["ERP_CustListReport","ERP_OrderReport"]}),
        ))
        .await;
    }
    for (role, privilege) in [
        ("ERP_Printer", "ERP_PrintPrivilege"),
        ("ERP_CustomerPrinter", "ERP_PrintCustomerPrivilege"),
    ] {
        h.artifact(base("role", role, json!({"privileges":[privilege]})))
            .await;
    }
    h
}

async fn attach(h: &Harness, record: i64, name: &str, data: &[u8]) {
    let boundary = "report-boundary";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: image/png\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let mut request = Request::builder()
        .method("POST")
        .uri(format!("/api/attachments/ERP_CustTable/{record}/file"))
        .header("host", "forms.example.test")
        .header("origin", ORIGIN)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    request.extensions_mut().insert(owner());
    let response = h.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
}

fn pdf(reply: &Reply) -> Document {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.header("content-type"), Some("application/pdf"));
    assert!(reply.bytes.starts_with(b"%PDF-"));
    Document::load_mem(&reply.bytes).unwrap()
}

/// The text of each page. Clusters that carry their own characters are read
/// from `/ActualText`, the rest through the font's character map.
fn page_texts(document: &Document) -> Vec<String> {
    document
        .get_pages()
        .keys()
        .map(|number| document.extract_text(&[*number]).unwrap())
        .collect()
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The characters of every `/ActualText` span: the Thai clusters with marks.
fn marked_clusters(document: &Document) -> Vec<String> {
    let mut clusters = Vec::new();
    for (_, page) in document.get_pages() {
        let content = document.get_page_content(page);
        let content = lopdf::content::Content::decode(&content).unwrap();
        for operation in content.operations {
            let Some(Object::Dictionary(properties)) = operation.operands.get(1) else {
                continue;
            };
            let Ok(Object::String(bytes, _)) = properties.get(b"ActualText") else {
                continue;
            };
            // UTF-16BE with a byte order mark.
            let units: Vec<u16> = bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes(*pair))
                .collect();
            clusters.push(String::from_utf16(&units).unwrap());
        }
    }
    clusters
}

fn image_count(document: &Document) -> usize {
    document
        .objects
        .values()
        .filter_map(|object| match object {
            Object::Stream(stream) => stream.dict.get(b"Subtype").ok()?.as_name().ok(),
            _ => None,
        })
        .filter(|name| *name == b"Image")
        .count()
}

#[tokio::test]
async fn parameters_must_be_declared_and_required_ones_given() {
    let h = reports().await;
    seed(&h).await;
    let document = pdf(&h.get(LIST, owner()).await);
    assert_eq!(document.get_pages().len(), 1);
    let all = page_texts(&document).join("\n");
    assert!(all.contains("C100") && all.contains("C200"), "{all}");

    let reply = h
        .get(&format!("{LIST}?param.accountNum.eq=C100"), owner())
        .await;
    let one = page_texts(&pdf(&reply)).join("\n");
    assert!(one.contains("C100") && !one.contains("C200"), "{one}");
    assert_eq!(reply.header("x-emu-export-truncated"), None);
    assert_eq!(
        reply.header("content-disposition"),
        Some("inline; filename*=UTF-8''ERP_CustListReport.pdf")
    );

    for query in ["param.name.eq=Acme", "param.accountNum.contains=C"] {
        let reply = h.get(&format!("{LIST}?{query}"), owner()).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{query}");
        assert!(reply.text().contains("not declared"), "{}", reply.text());
    }
    assert_eq!(
        h.get("/api/report/ERP_NoSuchReport/pdf", owner())
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.request("GET", LIST, None, None, None).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_report_needs_its_privilege_and_read_on_every_table() {
    let h = reports().await;
    seed(&h).await;
    let missing = h.get("/api/report/ERP_NoSuchReport/pdf", member()).await;
    for (role, open) in [
        (None, true),
        (Some("ERP_Printer"), false),
        (Some("ERP_Analyst"), true),
    ] {
        h.grant(role, open);
        for path in [LIST, ORDERS] {
            for query in ["", "?preflight=1"] {
                let reply = h.get(&format!("{path}{query}"), member()).await;
                assert_eq!(
                    reply.status,
                    StatusCode::NOT_FOUND,
                    "{role:?} {path}{query}"
                );
                assert_eq!(reply.bytes, missing.bytes);
            }
        }
    }
    // The report privilege without Read on the line table.
    h.grant(Some("ERP_CustomerPrinter"), true);
    pdf(&h.get(LIST, member()).await);
    for query in ["", "?preflight=1", "?param.bad.eq=1", "?id=999999"] {
        let reply = h.get(&format!("{ORDERS}{query}"), member()).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{query}");
        assert_eq!(reply.bytes, missing.bytes);
    }
    assert!(
        h.count("SELECT count(*) FROM FW_Audit WHERE operation='data.read' AND outcome='denied'")
            > 0
    );
    assert!(
        h.count("SELECT count(*) FROM FW_Audit WHERE operation='report.read' AND outcome='denied'")
            > 0
    );

    h.grant(Some("ERP_Printer"), true);
    pdf(&h.get(ORDERS, member()).await);
    h.sql("UPDATE FW_Account SET enabled=0 WHERE id=2");
    assert_eq!(h.get(ORDERS, member()).await.status, StatusCode::NOT_FOUND);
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

/// Reports read main rows, line rows, references and the probe through these.
#[tokio::test]
async fn row_scope_limits_what_a_report_reads_and_probes() {
    let h = reports().await;
    let (acme, other) = seed(&h).await;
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
    let lines = RowFilter {
        field: "custId".into(),
        operator: "in",
        values: vec![json!(acme), json!(other)],
    };
    let rows = read_rows(
        &db,
        &registry,
        &policy,
        "ERP_SalesTable",
        &[lines],
        None,
        100,
    )
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row["custId"] == json!(acme)));
    assert!(!rows_beyond(&db, &registry, &policy, "ERP_CustTable", &[], 1).unwrap());
    let outside = RowFilter {
        field: "id".into(),
        operator: "eq",
        values: vec![json!(other)],
    };
    let rows = read_rows(
        &db,
        &registry,
        &policy,
        "ERP_CustTable",
        &[outside],
        None,
        1,
    )
    .unwrap();
    assert!(rows.is_empty());
}

#[tokio::test]
async fn the_row_cap_is_probed_announced_and_labelled() {
    let h = reports().await;
    let fill = |from: i64, to: i64| {
        h.sql(&format!(
            "WITH RECURSIVE n(i) AS (VALUES({from}) UNION ALL SELECT i+1 FROM n WHERE i<{to})
             INSERT INTO ERP_CustTable(accountNum, name, createdBy, modifiedBy)
             SELECT 'PF-'||i, 'Customer '||i, 'seed', 'seed' FROM n"
        ));
    };
    let probe = format!("{LIST}?preflight=1");
    fill(1, 1000);
    let reply = h.get(&probe, owner()).await;
    assert_eq!(reply.json(), json!({"truncated":false,"cap":1000}));
    assert_eq!(reply.header("x-emu-export-truncated"), None);
    fill(1001, 1001);
    assert_eq!(
        h.get(&probe, owner()).await.json(),
        json!({"truncated":true,"cap":1000})
    );
    let narrow = h
        .get(&format!("{probe}&param.accountNum.eq=PF-1"), owner())
        .await;
    assert_eq!(narrow.json(), json!({"truncated":false,"cap":1000}));
    let id = h.count("SELECT min(id) FROM ERP_CustTable");
    assert_eq!(
        h.get(&format!("{probe}&id={id}"), owner()).await.json(),
        json!({"truncated":false,"cap":1000})
    );
    for path in [
        format!("{probe}&id=999999"),
        format!("{LIST}?id=999999"),
        format!("{LIST}?id=x"),
    ] {
        assert_eq!(
            h.get(&path, owner()).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    let reply = h.get(LIST, owner()).await;
    assert_eq!(reply.header("x-emu-export-truncated"), Some("1000"));
    let cut = squash(&page_texts(&pdf(&reply)).join("\n"));
    assert!(cut.contains("Showing the first 1,000 rows"), "no notice");
    let reply = h
        .get(&format!("{LIST}?param.accountNum.eq=PF-1"), owner())
        .await;
    assert_eq!(reply.header("x-emu-export-truncated"), None);
    assert!(
        !page_texts(&pdf(&reply))
            .join("\n")
            .contains("Showing the first")
    );
}

/// Writes the sample PDF where `FORMALYS_REPORT_SAMPLE` says, to look at it.
fn keep_sample(bytes: &[u8]) {
    if let Ok(path) = std::env::var("FORMALYS_REPORT_SAMPLE") {
        std::fs::write(path, bytes).unwrap();
    }
}

#[tokio::test]
async fn a_thai_report_has_groups_totals_pictures_and_page_numbers() {
    let h = reports().await;
    let (acme, other) = seed(&h).await;
    for index in 0..60 {
        h.record(
            "ERP_SalesTable",
            json!({"salesId":format!("SO-{index:03}"),"custId":other,"totalAmount":1000.25,"orderDate":"2026-08-15","status":1,"paid":true}),
        )
        .await;
    }
    attach(&h, acme, "photo.png", &png()).await;
    h.sql("UPDATE FW_Account SET locale='th' WHERE id=2");
    h.grant(Some("ERP_Printer"), true);

    let reply = h.get(ORDERS, member()).await;
    let document = pdf(&reply);
    keep_sample(&reply.bytes);
    let pages = page_texts(&document);
    assert!(pages.len() >= 2, "{}", pages.len());
    let all = pages.join("\n");
    for (number, page) in pages.iter().enumerate() {
        let footer = format!("{} / {}", number + 1, pages.len());
        assert!(squash(page).contains(&footer), "page {number}: {page}");
    }
    // 0.1 + 0.2 and 125 + 60 * 1000.25, exact.
    for expected in [
        "0.30",
        "60,140.00",
        "60,140.30",
        "1,000.25",
        "15/08/2569",
        "Finished",
        "SO-059",
    ] {
        assert!(all.contains(expected), "{expected} in {all}");
    }
    assert!(!all.contains('{'), "unreplaced token in {all}");
    // Words without stacked marks read back whole; clusters with marks carry
    // their characters, so a mark is never separated from its consonant.
    for word in ["ยอดรวม", "ราย", "สถานะ", "บาท"] {
        assert!(all.contains(word), "{word}");
    }
    let clusters = marked_clusters(&document);
    for cluster in ["กค้", "ที่", "น้"] {
        assert!(
            clusters
                .iter()
                .any(|found| found.contains(cluster) || cluster.contains(found.as_str())),
            "{cluster} in {clusters:?}"
        );
    }
    // The design asset and the attachment of one customer.
    assert_eq!(image_count(&document), 2);

    // Without Read on the sales table the same report is not there at all.
    h.grant(Some("ERP_CustomerPrinter"), true);
    assert_eq!(h.get(ORDERS, member()).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_picture_that_cannot_be_read_is_reported_in_its_place() {
    let h = reports().await;
    let (acme, _) = seed(&h).await;
    attach(
        &h,
        acme,
        "photo.png",
        b"\x89PNG\r\n\x1a\nnot really a picture",
    )
    .await;
    let all = page_texts(&pdf(&h.get(ORDERS, owner()).await)).join("\n");
    let all = squash(&all);
    assert!(all.contains("image is corrupt or not PNG/"), "{all}");
    assert!(all.contains("record attachment is missing"), "{all}");
}
