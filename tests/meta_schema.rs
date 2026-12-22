//! Schema validation and one minimal plus one full fixture for each of the 27 kinds.
use formalys::meta::{ARTIFACT_KINDS, validate_artifact, validate_change_set};
use serde_json::{Value, json};

fn min_fixture(kind: &str) -> Value {
    match kind {
        "app" => json!({"kind":"app","name":"sales"}),
        "table" => {
            json!({"kind":"table","name":"SALES_Customer","fields":[{"name":"name","type":"string"}]})
        }
        "enum" => json!({"kind":"enum","name":"SALES_Status","values":[{"name":"Open","value":0}]}),
        "form" => json!({"kind":"form","name":"SALES_CustomerForm","table":"SALES_Customer"}),
        "menu" => json!({"kind":"menu","name":"SALES_Main","items":[]}),
        "privilege" => json!({"kind":"privilege","name":"SALES_Read"}),
        "duty" => json!({"kind":"duty","name":"SALES_Clerk","privileges":["SALES_Read"]}),
        "role" => json!({"kind":"role","name":"SALES_User"}),
        "translation" => {
            json!({"kind":"translation","name":"SALES_En","locale":"en","resources":{"table.SALES_Customer.label":"Customer"}})
        }
        "dataEntity" => {
            json!({"kind":"dataEntity","name":"SALES_CustomerEntity","rootTable":"SALES_Customer","businessKey":["name"],"fields":["name"]})
        }
        "script" => json!({"kind":"script","name":"SALES_Hook","code":"return 1"}),
        "function" => json!({"kind":"function","name":"SALES_Run","code":"return 1"}),
        "view" => {
            json!({"kind":"view","name":"SALES_CustomerView","source":{"table":"SALES_Customer","alias":"c"},"columns":[{"name":"name","expression":{"type":"field","ref":"c.name"}}]})
        }
        "chart" => {
            json!({"kind":"chart","name":"SALES_Count","type":"kpi","view":"SALES_CustomerView","measures":[{"field":"name"}]})
        }
        "report" => {
            json!({"kind":"report","name":"SALES_Print","dataSource":"SALES_Customer","bands":[{"kind":"detail","height":20,"elements":[]}]})
        }
        "tableExtension" => {
            json!({"kind":"tableExtension","name":"SALES_Customer_Extension","table":"SALES_Customer"})
        }
        "enumExtension" => {
            json!({"kind":"enumExtension","name":"SALES_Status_Extension","enum":"SALES_Status","values":[{"name":"Closed","value":1}]})
        }
        "formExtension" => {
            json!({"kind":"formExtension","name":"SALES_CustomerForm_Extension","form":"SALES_CustomerForm"})
        }
        "menuExtension" => {
            json!({"kind":"menuExtension","name":"SALES_Main_Extension","menu":"SALES_Main"})
        }
        "privilegeExtension" => {
            json!({"kind":"privilegeExtension","name":"SALES_Read_Extension","privilege":"SALES_Read"})
        }
        "dutyExtension" => {
            json!({"kind":"dutyExtension","name":"SALES_Clerk_Extension","duty":"SALES_Clerk"})
        }
        "roleExtension" => {
            json!({"kind":"roleExtension","name":"SALES_User_Extension","role":"SALES_User"})
        }
        "dataEntityExtension" => {
            json!({"kind":"dataEntityExtension","name":"SALES_CustomerEntity_Extension","dataEntity":"SALES_CustomerEntity"})
        }
        "scriptExtension" => {
            json!({"kind":"scriptExtension","name":"SALES_Hook_Extension","script":"SALES_Hook","code":"return 2"})
        }
        "functionExtension" => {
            json!({"kind":"functionExtension","name":"SALES_Run_Extension","function":"SALES_Run","code":"return next(args)"})
        }
        "viewExtension" => {
            json!({"kind":"viewExtension","name":"SALES_CustomerView_Extension","view":"SALES_CustomerView"})
        }
        "chartExtension" => {
            json!({"kind":"chartExtension","name":"SALES_Count_Extension","chart":"SALES_Count"})
        }
        other => panic!("unknown kind {other}"),
    }
}

fn full_fixture(kind: &str) -> Value {
    let mut value = min_fixture(kind);
    if kind != "app" {
        value["app"] = json!("sales");
        value["model"] = json!("Custom");
        value["layer"] = json!("CUS");
        value["label"] = json!("Label");
    } else {
        value["label"] = json!("Sales");
        value["defaultLocale"] = json!("en");
        value["icon"] = json!("app");
        value["dependsOn"] = json!([]);
        value["models"] = json!([{"name":"Custom","label":"Custom","layer":"CUS"}]);
    }
    match kind {
        "table" => {
            value["titleField"] = json!("name");
            value["fields"] = json!([
                {"name":"name","type":"string","mandatory":true,"maxLength":40},
                {"name":"amount","type":"real"},
                {"name":"active","type":"boolean"},
                {"name":"born","type":"date"},
                {"name":"seen","type":"datetime"},
                {"name":"qty","type":"int"},
                {"name":"status","type":"enum","enumName":"SALES_Status"},
                {"name":"parent","type":"reference","reference":{"table":"SALES_Customer","onDelete":"restrict"}}
            ]);
            value["indexes"] =
                json!([{"name":"SALES_CustomerName","fields":["name"],"unique":true}]);
        }
        "enum" => {
            value["values"] = json!([
                {"name":"Open","value":0,"label":"Open"},
                {"name":"Closed","value":1,"label":"Closed"}
            ]);
        }
        "form" => {
            value["listFields"] = json!(["name"]);
            value["filterFields"] = json!(["name"]);
            value["groups"] = json!([{"id":"main","label":"Main","fields":["name"]}]);
            value["actions"] =
                json!([{"id":"run","label":"Run","type":"function","target":"SALES_Run"}]);
            value["lines"] = json!([{"id":"lines","table":"SALES_Line","refField":"parent","fields":["qty"],"aggregates":[{"fn":"count"}]}]);
        }
        "menu" => {
            value["items"] = json!([{"id":"customers","label":"Customers","icon":"table","target":{"type":"form","name":"SALES_CustomerForm"}}]);
        }
        "privilege" => {
            value["tablePermissions"] = json!([{"table":"SALES_Customer","read":true}]);
            value["forms"] = json!(["SALES_CustomerForm"]);
            value["functions"] = json!(["SALES_Run"]);
            value["reports"] = json!(["SALES_Print"]);
            value["views"] = json!(["SALES_CustomerView"]);
        }
        "role" => {
            value["duties"] = json!(["SALES_Clerk"]);
            value["privileges"] = json!(["SALES_Read"]);
        }
        "function" => {
            value["executionMode"] = json!("transactional");
            value["privileges"] = json!(["SALES_Read"]);
        }
        "view" => {
            value["joins"] = json!([]);
            value["parameters"] = json!([]);
            value["filters"] = json!([]);
            value["groupBy"] = json!([]);
            value["orderBy"] = json!([]);
        }
        "chart" => {
            value["type"] = json!("bar");
            value["dimension"] = json!("name");
            value["legend"] = json!(true);
            value["stacked"] = json!(false);
        }
        "report" => {
            value["defaultFont"] = json!("Roboto");
            value["layoutVersion"] = json!(1);
            value["designUnit"] = json!("cm");
            value["page"] = json!({"size":"A4","orientation":"portrait"});
            value["parameters"] = json!([{"field":"name","operator":"eq"}]);
        }
        "tableExtension" => {
            value["fields"] = json!([{"name":"note","type":"string"}]);
            value["fieldOverrides"] = json!([{"field":"name","label":"Customer name"}]);
        }
        "formExtension" => {
            value["listFields"] = json!(["amount"]);
            value["elementOverrides"] = json!([{"targetId":"main","hidden":true}]);
        }
        "menuExtension" => {
            value["items"] =
                json!([{"id":"extra","label":"Extra","target":{"type":"group"},"items":[]}]);
        }
        "enumExtension" => {
            value["valueOverrides"] = json!([{"name":"Open","label":"Opened"}]);
        }
        "viewExtension" => {
            value["columns"] =
                json!([{"name":"amount","expression":{"type":"field","ref":"c.amount"}}]);
        }
        "chartExtension" => {
            value["measures"] = json!([{"field":"amount","label":"Amount"}]);
            value["legend"] = json!(false);
        }
        "dataEntity" => {
            value["archiveEligible"] = json!(false);
        }
        "dataEntityExtension" => {
            value["fields"] = json!(["amount"]);
        }
        _ => {}
    }
    value
}

#[test]
fn twenty_seven_kinds_have_minimal_and_full_fixtures() {
    assert_eq!(ARTIFACT_KINDS.len(), 27);
    for kind in ARTIFACT_KINDS {
        let minimal = min_fixture(kind);
        let full = full_fixture(kind);
        assert_eq!(
            validate_artifact(&minimal),
            vec![],
            "minimal {kind} should match the schema: {minimal}"
        );
        assert_eq!(
            validate_artifact(&full),
            vec![],
            "full {kind} should match the schema: {full}"
        );
    }
}

#[test]
fn schema_reports_paths_for_invalid_table() {
    let errors = validate_artifact(
        &json!({"kind":"table","name":"","fields":[{"name":"x","type":"unknown"}]}),
    );
    assert!(!errors.is_empty());
    assert!(errors.iter().any(|error| error.path.contains("name")
        || error.path.contains("type")
        || error.message.contains("name")
        || error.message.contains("type")));
}

#[test]
fn change_set_wire_shape_is_validated() {
    let change_set = json!({
        "version": 1,
        "baseRevision": "abc",
        "operations": [{"op":"delete","kind":"table","name":"SALES_Customer"}]
    });
    assert_eq!(validate_change_set(&change_set), vec![]);
    let bad = json!({"version": 2, "operations": []});
    assert!(!validate_change_set(&bad).is_empty());
}

#[test]
fn encrypted_and_enum_field_rules() {
    let encrypted = json!({
        "kind":"table","name":"SALES_Secret",
        "fields":[{"name":"token","type":"int","encrypted":true}]
    });
    assert!(
        validate_artifact(&encrypted)
            .iter()
            .any(|error| error.code == "field_rules")
    );
    let enum_required = json!({
        "kind":"table","name":"SALES_StatusRow",
        "fields":[{"name":"status","type":"enum","enumName":"SALES_Status","mandatory":true}]
    });
    assert!(
        validate_artifact(&enum_required)
            .iter()
            .any(|error| error.code == "enum_optional")
    );
}
