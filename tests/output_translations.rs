//! Translation artifacts in runtime metadata, outputs and diagnostics.
mod output_support;

use axum::http::StatusCode;
use lopdf::Document;
use output_support::*;
use serde_json::{Map, Value, json};

const REPORT: &str = "/api/report/ERP_OrderReport/pdf";

fn translation(name: &str, locale: &str, resources: Value) -> Value {
    base(
        "translation",
        name,
        json!({"locale": locale, "resources": resources}),
    )
}

/// One key per kind of label, with `T:<key>` as its text.
const KEYS: &[&str] = &[
    "app.erp.label",
    "menu.ERP_Menu.label",
    "menu.ERP_Menu.item.group.label",
    "menu.ERP_Menu.item.orders.label",
    "table.ERP_SalesTable.label",
    "table.ERP_SalesTable.field.salesId.label",
    "table.ERP_SalesTable.field.totalAmount.label",
    "table.ERP_CustTable.field.name.label",
    "enum.ERP_Status.label",
    "enum.ERP_Status.value.Open.label",
    "form.ERP_SalesForm.label",
    "form.ERP_SalesForm.group.main.label",
    "form.ERP_SalesForm.action.post.label",
    "form.ERP_CustForm.label",
    "form.ERP_CustForm.line.orders.label",
    "form.ERP_CustForm.line.orders.action.check.label",
    "report.ERP_OrderReport.label",
    "report.ERP_OrderReport.element.title.text",
    "report.ERP_OrderReport.column.accountNum.label",
    "report.ERP_OrderReport.line.ERP_SalesTable.column.totalAmount.label",
    "report.ERP_OrderReport.parameter.id.label",
    "report.ERP_OrderReport.parameter.accountNum.from.label",
    "report.ERP_OrderReport.parameter.accountNum.label",
    "view.ERP_CustomerSalesView.label",
    "view.ERP_CustomerSalesView.column.total.label",
    "chart.ERP_CustomerSalesChart.label",
    "chart.ERP_CustomerSalesChart.measure.total.label",
    "privilege.ERP_Print.label",
    "duty.ERP_PrintDuty.label",
    "role.ERP_Printer.label",
];

fn expected(key: &str) -> String {
    // The title element carries a total, which is filled in after translating.
    match key.ends_with(".element.title.text") {
        true => "Grand {sum:ERP_SalesTable.totalAmount:#,##0.00}".into(),
        false => format!("T:{key}"),
    }
}

async fn app() -> Harness {
    let h = erp().await;
    h.artifact(base("function", "ERP_Post", json!({"code":"return 1;"})))
        .await;
    h.artifact(base(
        "form",
        "ERP_SalesForm",
        json!({"label":"Sales order","table":"ERP_SalesTable",
            "groups":[{"id":"main","label":"Main","fields":["salesId","status"]}],
            "actions":[{"id":"post","label":"Post","type":"function","target":"ERP_Post"}]}),
    ))
    .await;
    h.artifact(base(
        "form",
        "ERP_CustForm",
        json!({"label":"Customer","table":"ERP_CustTable",
            "lines":[{"id":"orders","label":"Orders","table":"ERP_SalesTable","refField":"custId","fields":["salesId"],
                "actions":[{"id":"check","label":"Check","type":"function","target":"ERP_Post"}]}]}),
    ))
    .await;
    h.artifact(base(
        "menu",
        "ERP_Menu",
        json!({"label":"Main menu","items":[{"id":"group","label":"Sales","items":[
            {"id":"orders","label":"Orders","target":{"type":"form","name":"ERP_SalesForm"}}
        ]}]}),
    ))
    .await;
    h.artifact(base(
        "report",
        "ERP_OrderReport",
        json!({"label":"Orders","dataSource":"ERP_CustTable",
            "parameters":[
                {"field":"accountNum","operator":"from"},
                {"field":"accountNum","operator":"to"},
                {"field":"id","operator":"eq"},
                {"field":"name","operator":"eq","required":false}
            ],
            "bands":[
                {"kind":"header","height":20,"elements":[
                    {"id":"title","type":"text","x":0,"y":0,"width":300,"height":16,"text":"Total {sum:ERP_SalesTable.totalAmount}"}]},
                {"kind":"detail","layout":"tablix","height":18,"elements":[],"tablix":{"columns":[
                    {"field":"accountNum","label":"Acct"},{"field":"name"}]}}
            ],
            "lineSources":[{"table":"ERP_SalesTable","refField":"custId","bands":[
                {"kind":"detail","layout":"tablix","height":18,"elements":[],"tablix":{"columns":[
                    {"field":"salesId"},{"field":"totalAmount","label":"Amt"}]}}
            ]}]}),
    ))
    .await;
    h.artifact(base(
        "privilege",
        "ERP_Print",
        json!({"label":"Print","tablePermissions":[{"table":"ERP_CustTable","read":true},{"table":"ERP_SalesTable","read":true}],
            "reports":["ERP_OrderReport"],"views":["ERP_CustomerSalesView"]}),
    ))
    .await;
    h.artifact(base(
        "duty",
        "ERP_PrintDuty",
        json!({"label":"Printing","privileges":["ERP_Print"]}),
    ))
    .await;
    h.artifact(base(
        "role",
        "ERP_Printer",
        json!({"label":"Printer","duties":["ERP_PrintDuty"]}),
    ))
    .await;
    h
}

async fn translated() -> Harness {
    let h = app().await;
    let resources: Map<String, Value> = KEYS
        .iter()
        .map(|key| (key.to_string(), json!(expected(key))))
        .collect();
    h.artifact(translation("ERP_Th", "th", Value::Object(resources)))
        .await;
    h.sql("UPDATE FW_Account SET locale='th-TH'");
    h
}

fn named<'a>(list: &'a Value, key: &str, name: &str) -> &'a Value {
    list.as_array()
        .and_then(|list| list.iter().find(|item| item[key] == name))
        .unwrap_or_else(|| panic!("no {name} in {list}"))
}

fn artifact<'a>(body: &'a Value, list: &str, name: &str) -> &'a Value {
    named(&body[list], "name", name)
}

async fn metadata(h: &Harness, caller: formalys::auth::Caller) -> Value {
    let reply = h.get("/api/metadata", caller).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    reply.json()
}

#[tokio::test]
async fn metadata_labels_follow_the_account_language() {
    let h = translated().await;
    let body = metadata(&h, owner()).await;
    let erp = artifact(&body, "apps", "erp");
    let menu = named(&erp["menus"], "name", "ERP_Menu");
    let group = named(&menu["items"], "id", "group");
    let sales = artifact(&body, "tables", "ERP_SalesTable");
    let customer = artifact(&body, "tables", "ERP_CustTable");
    let status = artifact(&body, "enums", "ERP_Status");
    let form = artifact(&body, "forms", "ERP_SalesForm");
    let parent = artifact(&body, "forms", "ERP_CustForm");
    let line = named(&parent["lines"], "id", "orders");
    let report = artifact(&body, "reports", "ERP_OrderReport");
    let view = artifact(&body, "views", "ERP_CustomerSalesView");
    let chart = artifact(&body, "charts", "ERP_CustomerSalesChart");
    let t = |key: &str| json!(expected(key));
    for (found, key) in [
        (&erp["label"], "app.erp.label"),
        (&menu["label"], "menu.ERP_Menu.label"),
        (&group["label"], "menu.ERP_Menu.item.group.label"),
        (
            &named(&group["items"], "id", "orders")["label"],
            "menu.ERP_Menu.item.orders.label",
        ),
        (&sales["label"], "table.ERP_SalesTable.label"),
        (
            &named(&sales["fields"], "name", "salesId")["label"],
            "table.ERP_SalesTable.field.salesId.label",
        ),
        (&status["label"], "enum.ERP_Status.label"),
        (
            &named(&status["values"], "name", "Open")["label"],
            "enum.ERP_Status.value.Open.label",
        ),
        (&form["label"], "form.ERP_SalesForm.label"),
        (
            &named(&form["groups"], "id", "main")["label"],
            "form.ERP_SalesForm.group.main.label",
        ),
        (
            &named(&form["actions"], "id", "post")["label"],
            "form.ERP_SalesForm.action.post.label",
        ),
        (&line["label"], "form.ERP_CustForm.line.orders.label"),
        (
            &named(&line["actions"], "id", "check")["label"],
            "form.ERP_CustForm.line.orders.action.check.label",
        ),
        (&report["label"], "report.ERP_OrderReport.label"),
        (
            &report["bands"][0]["elements"][0]["text"],
            "report.ERP_OrderReport.element.title.text",
        ),
        (
            &report["bands"][1]["tablix"]["columns"][0]["label"],
            "report.ERP_OrderReport.column.accountNum.label",
        ),
        (
            &report["bands"][1]["tablix"]["columns"][1]["label"],
            "table.ERP_CustTable.field.name.label",
        ),
        (
            &report["lineSources"][0]["bands"][0]["tablix"]["columns"][0]["label"],
            "table.ERP_SalesTable.field.salesId.label",
        ),
        (
            &report["lineSources"][0]["bands"][0]["tablix"]["columns"][1]["label"],
            "report.ERP_OrderReport.line.ERP_SalesTable.column.totalAmount.label",
        ),
        (
            &report["parameters"][0]["label"],
            "report.ERP_OrderReport.parameter.accountNum.from.label",
        ),
        (
            &report["parameters"][1]["label"],
            "report.ERP_OrderReport.parameter.accountNum.label",
        ),
        (
            &report["parameters"][2]["label"],
            "report.ERP_OrderReport.parameter.id.label",
        ),
        (&view["label"], "view.ERP_CustomerSalesView.label"),
        (
            &named(&view["columns"], "name", "total")["label"],
            "view.ERP_CustomerSalesView.column.total.label",
        ),
        (&chart["label"], "chart.ERP_CustomerSalesChart.label"),
        (
            &chart["measures"][0]["label"],
            "chart.ERP_CustomerSalesChart.measure.total.label",
        ),
        (
            &artifact(&body, "privileges", "ERP_Print")["label"],
            "privilege.ERP_Print.label",
        ),
        (
            &artifact(&body, "duties", "ERP_PrintDuty")["label"],
            "duty.ERP_PrintDuty.label",
        ),
        (
            &artifact(&body, "roles", "ERP_Printer")["label"],
            "role.ERP_Printer.label",
        ),
    ] {
        assert_eq!(*found, t(key), "{key}");
    }
    // Without a translation the stored label stays, or none at all.
    assert_eq!(report["parameters"][3]["label"], Value::Null);
    assert_eq!(
        named(&customer["fields"], "name", "accountNum")["label"],
        "Account"
    );
    assert_eq!(
        named(&view["columns"], "name", "customerId")["label"],
        Value::Null
    );
}

#[tokio::test]
async fn the_fallback_goes_from_locale_to_language_to_app_default_to_stored() {
    let h = app().await;
    let form = "form.ERP_SalesForm.label";
    let group = "form.ERP_SalesForm.group.main.label";
    let action = "form.ERP_SalesForm.action.post.label";
    h.artifact(translation(
        "ERP_En",
        "en",
        json!({form: "Default form", group: "Default group", action: "Default action"}),
    ))
    .await;
    h.artifact(translation(
        "ERP_Th",
        "th",
        json!({form: "Language form", group: "Language group"}),
    ))
    .await;
    h.artifact(translation(
        "ERP_ThTh",
        "th-TH",
        json!({form: "Locale form"}),
    ))
    .await;
    h.sql("UPDATE FW_Account SET locale='th-TH'");
    let body = metadata(&h, owner()).await;
    let found = artifact(&body, "forms", "ERP_SalesForm");
    assert_eq!(found["label"], "Locale form");
    assert_eq!(found["groups"][0]["label"], "Language group");
    assert_eq!(found["actions"][0]["label"], "Default action");
    assert_eq!(
        artifact(&body, "forms", "ERP_CustForm")["label"],
        "Customer"
    );
}

#[tokio::test]
async fn a_dependent_app_translates_its_base_app_and_another_app_does_not() {
    let h = app().await;
    for (name, depends) in [("addon", json!(["erp"])), ("other", json!([]))] {
        h.artifact(json!({"kind":"app","name":name,"dependsOn":depends,"models":[{"name":"Custom","layer":"CUS"}]}))
            .await;
    }
    for (app, name, key) in [
        ("addon", "ADDON_Th", "form.ERP_SalesForm.label"),
        ("other", "OTHER_Th", "form.ERP_CustForm.label"),
    ] {
        let mut artifact = translation(name, "th", json!({key: "From elsewhere"}));
        artifact["app"] = json!(app);
        h.artifact(artifact).await;
    }
    h.sql("UPDATE FW_Account SET locale='th'");
    let body = metadata(&h, owner()).await;
    assert_eq!(
        artifact(&body, "forms", "ERP_SalesForm")["label"],
        "From elsewhere"
    );
    assert_eq!(
        artifact(&body, "forms", "ERP_CustForm")["label"],
        "Customer"
    );
}

#[tokio::test]
async fn translation_adds_nothing_the_account_cannot_see() {
    let h = translated().await;
    h.grant(Some("ERP_Printer"), true);
    let reply = h.get("/api/metadata", member()).await;
    let text = reply.text();
    assert!(text.contains("T:report.ERP_OrderReport.label"), "{text}");
    for hidden in [
        "form.ERP_SalesForm",
        "form.ERP_CustForm",
        "menu.ERP_Menu.item",
        "privilege.ERP_Print",
        "role.ERP_Printer",
    ] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
}

#[tokio::test]
async fn a_report_is_listed_only_when_every_line_table_may_be_read() {
    let h = translated().await;
    h.artifact(base(
        "privilege",
        "ERP_HeadOnly",
        json!({"tablePermissions":[{"table":"ERP_CustTable","read":true}],"reports":["ERP_OrderReport"]}),
    ))
    .await;
    h.artifact(base(
        "role",
        "ERP_HeadPrinter",
        json!({"privileges":["ERP_HeadOnly"]}),
    ))
    .await;
    h.grant(Some("ERP_HeadPrinter"), true);
    assert_eq!(h.get(REPORT, member()).await.status, StatusCode::NOT_FOUND);
    let body = metadata(&h, member()).await;
    assert_eq!(body["reports"], json!([]), "{body}");
    let line_key = "report.ERP_OrderReport.line.ERP_SalesTable.column.totalAmount.label";
    assert!(!body.to_string().contains(line_key), "{body}");

    h.grant(Some("ERP_Printer"), true);
    let body = metadata(&h, member()).await;
    artifact(&body, "reports", "ERP_OrderReport");
}

#[tokio::test]
async fn designer_reads_keep_the_stored_labels() {
    let h = translated().await;
    for path in [
        "/api/designer/snapshot",
        "/api/designer/artifacts?limit=5000",
    ] {
        let reply = h.get(path, owner()).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}: {}", reply.text());
        let mut body = reply.json();
        // The translation artifact itself carries the texts.
        strip_translations(&mut body);
        assert!(!body.to_string().contains("T:"), "{path}: {body}");
        assert!(body.to_string().contains("Sales order"), "{path}: {body}");
    }
}

fn strip_translations(value: &mut Value) {
    match value {
        Value::Object(object) => {
            object.remove("resources");
            object.values_mut().for_each(strip_translations);
        }
        Value::Array(list) => list.iter_mut().for_each(strip_translations),
        _ => {}
    }
}

fn pdf_text(reply: &Reply) -> String {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let document = Document::load_mem(&reply.bytes).unwrap();
    document
        .get_pages()
        .keys()
        .map(|number| document.extract_text(&[*number]).unwrap())
        .collect()
}

#[tokio::test]
async fn outputs_use_the_keys_of_the_report_view_and_chart() {
    let h = translated().await;
    seed(&h).await;
    let text = pdf_text(&h.get(REPORT, owner()).await).replace(char::is_whitespace, "");
    assert!(text.contains("Grand125.30"), "{text}");
    for label in [
        "T:report.ERP_OrderReport.column.accountNum.label",
        "T:table.ERP_CustTable.field.name.label",
        "T:table.ERP_SalesTable.field.salesId.label",
        "T:report.ERP_OrderReport.line.ERP_SalesTable.column.totalAmount.label",
    ] {
        // A narrow header cell may wrap or cut a long text.
        assert!(text.contains(&label[..12]), "{label}: {text}");
    }
    assert!(!text.contains("Acct") && !text.contains("Amt"), "{text}");

    let csv = h
        .get(
            "/api/views/ERP_CustomerSalesView/export?format=csv",
            owner(),
        )
        .await
        .text();
    assert_eq!(
        csv.lines().next().unwrap().trim_start_matches('\u{feff}'),
        "customerId,T:table.ERP_CustTable.field.name.label,orders,T:view.ERP_CustomerSalesView.column.total.label,average"
    );
    let schema = h
        .get("/api/views/ERP_CustomerSalesView/schema", owner())
        .await
        .json();
    assert_eq!(schema["label"], "T:view.ERP_CustomerSalesView.label");
    let chart = h
        .get("/api/charts/ERP_CustomerSalesChart", owner())
        .await
        .json();
    assert_eq!(chart["label"], "T:chart.ERP_CustomerSalesChart.label");
    assert_eq!(
        chart["measures"][0]["label"],
        "T:chart.ERP_CustomerSalesChart.measure.total.label"
    );
}

#[tokio::test]
async fn a_missing_parameter_is_named_as_the_page_shows_it() {
    let h = app().await;
    h.artifact(base(
        "report",
        "ERP_Required",
        json!({"dataSource":"ERP_CustTable","bands":[{"kind":"detail","height":16,"elements":[]}],
            "parameters":[{"field":"name","operator":"from","required":true}]}),
    ))
    .await;
    let path = "/api/report/ERP_Required/pdf";
    let message = |reply: Reply| reply.json()["error"].clone();
    assert_eq!(
        message(h.get(path, owner()).await),
        "Report parameter 'Name (from)' is required"
    );
    h.artifact(translation(
        "ERP_Th",
        "th",
        json!({"table.ERP_CustTable.field.name.label":"Naam"}),
    ))
    .await;
    h.sql("UPDATE FW_Account SET locale='th'");
    assert_eq!(
        message(h.get(path, owner()).await),
        "Report parameter 'Naam (ตั้งแต่)' is required"
    );
    h.artifact(translation(
        "ERP_ThKeys",
        "th",
        json!({"report.ERP_Required.parameter.name.from.label":"First name"}),
    ))
    .await;
    assert_eq!(
        message(h.get(path, owner()).await),
        "Report parameter 'First name' is required"
    );
}

#[tokio::test]
async fn diagnostics_check_the_new_keys() {
    let h = translated().await;
    let missing = [
        "view.ERP_CustomerSalesView.column.nothing.label",
        "chart.ERP_CustomerSalesChart.measure.nothing.label",
        "report.ERP_OrderReport.column.salesId.label",
        "report.ERP_OrderReport.line.ERP_CustTable.column.salesId.label",
        "report.ERP_OrderReport.line.ERP_SalesTable.column.accountNum.label",
        "report.ERP_OrderReport.parameter.nothing.label",
        "report.ERP_OrderReport.parameter.name.from.label",
        "report.ERP_OrderReport.parameter.accountNum.eq.label",
    ];
    let resources: Map<String, Value> = missing
        .iter()
        .map(|key| (key.to_string(), json!("x")))
        .collect();
    h.artifact(translation("ERP_En", "en", Value::Object(resources)))
        .await;
    let reply = h
        .get("/api/designer/translations/diagnostics", owner())
        .await;
    let body = reply.json();
    let list = body.as_array().or_else(|| body["diagnostics"].as_array());
    let mut found: Vec<&str> = list
        .unwrap_or_else(|| panic!("{body}"))
        .iter()
        .filter(|item| item["kind"] == "missing-target")
        .filter_map(|item| item["key"].as_str())
        .collect();
    found.sort_unstable();
    let mut wanted = missing.to_vec();
    wanted.sort_unstable();
    assert_eq!(found, wanted);
}
