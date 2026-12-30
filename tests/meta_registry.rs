//! Registry merge, layers, prefixes, cycles, references and encrypted-field bans.
use formalys::meta::{build_registry, canonical_extension_name, preview_registry};
use serde_json::{Value, json};

fn app(name: &str, layer: &str) -> Value {
    json!({"kind":"app","name":name,"models":[{"name":"Base","layer":layer}]})
}

fn table(name: &str, app: &str, model: &str, layer: &str) -> Value {
    json!({
        "kind":"table","name":name,"app":app,"model":model,"layer":layer,
        "fields":[{"name":"name","type":"string"}]
    })
}

#[test]
fn well_formed_app_loads() {
    let registry = build_registry(&[
        app("sales", "CUS"),
        table("SALES_Customer", "sales", "Base", "CUS"),
    ])
    .unwrap();
    assert!(registry.table("SALES_Customer").is_some());
    assert_eq!(registry.loaded_apps()[0].name, "sales");
    assert_eq!(
        registry
            .lookup("table", "SALES_Customer", Some("sales"), Some("Base"))
            .unwrap()["name"],
        "SALES_Customer"
    );
}

#[test]
fn prefix_and_unknown_references_are_rejected() {
    let bad_prefix = build_registry(&[
        app("sales", "CUS"),
        table("Customer", "sales", "Base", "CUS"),
    ]);
    assert!(bad_prefix.is_err());

    let unknown_enum = build_registry(&[
        app("sales", "CUS"),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Base","layer":"CUS","fields":[{"name":"status","type":"enum","enumName":"SALES_Missing"}]}),
    ]);
    assert!(
        unknown_enum
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("unknown enum"))
    );

    let unknown_ref = build_registry(&[
        app("sales", "CUS"),
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Base","layer":"CUS","fields":[{"name":"customer","type":"reference","reference":{"table":"SALES_Missing"}}]}),
    ]);
    assert!(
        unknown_ref
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("unknown reference"))
    );
}

#[test]
fn reserved_system_fields_are_rejected() {
    let result = build_registry(&[
        app("sales", "CUS"),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Base","layer":"CUS","fields":[{"name":"id","type":"int"}]}),
    ]);
    assert!(
        result
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("reserved system field"))
    );
}

#[test]
fn missing_dependency_and_cycles_are_rejected() {
    let missing = build_registry(&[
        json!({"kind":"app","name":"sales","dependsOn":["stock"],"models":[{"name":"Base","layer":"CUS"}]}),
    ]);
    assert!(
        missing
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("depends on"))
    );

    let cycle = build_registry(&[
        json!({"kind":"app","name":"sales","dependsOn":["stock"],"models":[{"name":"Base","layer":"CUS"}]}),
        json!({"kind":"app","name":"stock","dependsOn":["sales"],"models":[{"name":"Base","layer":"CUS"}]}),
    ]);
    assert!(
        cycle
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("cycle"))
    );
}

#[test]
fn layer_order_allows_cus_to_extend_dev_and_rejects_same_or_lower() {
    let artifacts = vec![
        json!({"kind":"app","name":"sales","models":[{"name":"Vendor","layer":"DEV"},{"name":"Custom","layer":"CUS"}]}),
        table("SALES_Customer", "sales", "Vendor", "DEV"),
        json!({
            "kind":"tableExtension",
            "name": canonical_extension_name("sales", "Custom", "SALES_Customer"),
            "app":"sales","model":"Custom","layer":"CUS",
            "table":"SALES_Customer",
            "fields":[{"name":"note","type":"string"}]
        }),
    ];
    let registry = build_registry(&artifacts).unwrap();
    let merged = registry.table("SALES_Customer").unwrap();
    assert!(merged.fields.iter().any(|field| field.name == "note"));

    let same_layer = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        table("SALES_Customer", "sales", "Custom", "CUS"),
        json!({
            "kind":"tableExtension","name":"SALES_Custom_SALES_Customer_Extension",
            "app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer",
            "fields":[{"name":"note","type":"string"}]
        }),
    ]);
    assert!(same_layer.is_err());
}

#[test]
fn enum_label_override_keeps_numeric_value() {
    let registry = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Vendor","layer":"DEV"},{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"enum","name":"SALES_Status","app":"sales","model":"Vendor","layer":"DEV","values":[{"name":"Open","value":7,"label":"Open"}]}),
        json!({"kind":"enumExtension","name":"SALES_Custom_SALES_Status_Extension","app":"sales","model":"Custom","layer":"CUS","enum":"SALES_Status","values":[],"valueOverrides":[{"name":"Open","label":"Opened"}]}),
    ])
    .unwrap();
    let value = &registry.enum_def("SALES_Status").unwrap().values[0];
    assert_eq!(value.value, 7);
    assert_eq!(value.label.as_deref(), Some("Opened"));
}

#[test]
fn encrypted_fields_cannot_be_title_index_or_filter() {
    let title = build_registry(&[
        app("sales", "CUS"),
        json!({"kind":"table","name":"SALES_Secret","app":"sales","model":"Base","layer":"CUS","titleField":"token","fields":[{"name":"token","type":"string","encrypted":true}]}),
    ]);
    assert!(
        title
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("titleField"))
    );

    let index = build_registry(&[
        app("sales", "CUS"),
        json!({"kind":"table","name":"SALES_Secret","app":"sales","model":"Base","layer":"CUS","fields":[{"name":"token","type":"string","encrypted":true}],"indexes":[{"name":"SALES_SecretToken","fields":["token"]}]}),
    ]);
    assert!(
        index
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("encrypted"))
    );

    let filter = build_registry(&[
        app("sales", "CUS"),
        json!({"kind":"table","name":"SALES_Secret","app":"sales","model":"Base","layer":"CUS","fields":[{"name":"token","type":"string","encrypted":true}]}),
        json!({"kind":"form","name":"SALES_SecretForm","app":"sales","model":"Base","layer":"CUS","table":"SALES_Secret","filterFields":["token"]}),
    ]);
    assert!(
        filter
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("filterFields"))
    );
}

#[test]
fn colliding_enum_values_and_dangling_privilege_refs_are_rejected() {
    let colliding = build_registry(&[
        app("sales", "CUS"),
        json!({"kind":"enum","name":"SALES_Status","app":"sales","model":"Base","layer":"CUS","values":[{"name":"Open","value":0},{"name":"Dup","value":0}]}),
    ]);
    assert!(
        colliding
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("colliding"))
    );

    let dangling = build_registry(&[
        app("sales", "CUS"),
        json!({"kind":"privilege","name":"SALES_Read","app":"sales","model":"Base","layer":"CUS","functions":["SALES_Missing"]}),
    ]);
    assert!(
        dangling
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("unknown function"))
    );
}

#[test]
fn form_line_cannot_edit_its_ref_field() {
    let result = build_registry(&[
        app("sales", "CUS"),
        json!({"kind":"table","name":"SALES_Header","app":"sales","model":"Base","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"table","name":"SALES_Line","app":"sales","model":"Base","layer":"CUS","fields":[{"name":"parent","type":"reference","reference":{"table":"SALES_Header"}},{"name":"qty","type":"int"}]}),
        json!({"kind":"form","name":"SALES_HeaderForm","app":"sales","model":"Base","layer":"CUS","table":"SALES_Header","lines":[{"table":"SALES_Line","refField":"parent","fields":["parent","qty"]}]}),
    ]);
    assert!(
        result
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("refField"))
    );
}

#[test]
fn extensions_without_layer_follow_model_layer_order() {
    let registry = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Vendor","layer":"ISV"},{"name":"Local","layer":"LOC"},{"name":"Custom","layer":"CUS"}]}),
        table("SALES_Customer", "sales", "Vendor", "ISV"),
        json!({
            "kind":"tableExtension",
            "name":"SALES_Local_SALES_Customer_Extension",
            "app":"sales","model":"Local",
            "table":"SALES_Customer",
            "fields":[{"name":"note","type":"string","label":"Local note"}]
        }),
        json!({
            "kind":"tableExtension",
            "name":"SALES_Custom_SALES_Customer_Extension",
            "app":"sales","model":"Custom",
            "table":"SALES_Customer",
            "fieldOverrides":[{"field":"note","label":"Custom note"}]
        }),
    ])
    .unwrap();
    let field = registry
        .table("SALES_Customer")
        .unwrap()
        .fields
        .iter()
        .find(|field| field.name == "note")
        .unwrap();
    assert_eq!(field.label.as_deref(), Some("Custom note"));
}

#[test]
fn preview_registry_keeps_semantic_errors_when_other_apps_are_valid() {
    let artifacts = vec![
        app("sales", "CUS"),
        table("SALES_Customer", "sales", "Base", "CUS"),
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Base","layer":"CUS","fields":[{"name":"status","type":"enum","enumName":"SALES_Missing"}]}),
    ];
    let (_registry, errors) = preview_registry(&artifacts);
    assert!(
        errors
            .iter()
            .any(|error| error.error.contains("unknown enum")),
        "preview must keep semantic errors when a valid app is present: {errors:?}"
    );
}

#[test]
fn stable_ids_collapse_punctuation_and_keep_fractional_order() {
    let registry = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Vendor","layer":"DEV"},{"name":"Custom","layer":"CUS"}]}),
        table("SALES_Customer", "sales", "Vendor", "DEV"),
        json!({
            "kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Vendor","layer":"DEV",
            "table":"SALES_Customer",
            "groups":[
                {"label":"Customer & Details","fields":["name"],"order":0.5},
                {"label":"First","fields":["name"],"order":0}
            ]
        }),
        json!({
            "kind":"formExtension",
            "name":"SALES_Custom_SALES_CustomerForm_Extension",
            "app":"sales","model":"Custom","layer":"CUS",
            "form":"SALES_CustomerForm",
            "elementOverrides":[{"targetId":"group-customer-details","label":"Renamed"}]
        }),
    ])
    .unwrap();
    let form = registry.form("SALES_CustomerForm").unwrap();
    let groups = form.groups.as_ref().unwrap();
    assert_eq!(groups[0]["label"], "First");
    assert_eq!(groups[1]["id"], "group-customer-details");
    assert_eq!(groups[1]["label"], "Renamed");
}

#[test]
fn cross_app_menu_privilege_role_report_and_image_input_need_depends_on() {
    let sales = json!({"kind":"app","name":"sales","models":[{"name":"Base","layer":"CUS"}]});
    let stock = json!({"kind":"app","name":"stock","models":[{"name":"Base","layer":"CUS"}]});
    let stock_fn = json!({"kind":"function","name":"STOCK_Run","app":"stock","model":"Base","layer":"CUS","code":"return 1;"});
    let stock_table = table("STOCK_Item", "stock", "Base", "CUS");
    let sales_table = table("SALES_Customer", "sales", "Base", "CUS");

    let menu = build_registry(&[
        sales.clone(),
        stock.clone(),
        sales_table.clone(),
        stock_fn.clone(),
        json!({"kind":"menu","name":"SALES_Main","app":"sales","model":"Base","layer":"CUS","items":[{"label":"Run","target":{"type":"function","name":"STOCK_Run"}}]}),
    ]);
    assert!(
        menu.unwrap_err()
            .iter()
            .any(|error| error.error.contains("must depend on")),
        "menu must require dependsOn"
    );

    let privilege = build_registry(&[
        sales.clone(),
        stock.clone(),
        stock_table.clone(),
        json!({"kind":"privilege","name":"SALES_Read","app":"sales","model":"Base","layer":"CUS","tablePermissions":[{"table":"STOCK_Item","read":true}]}),
    ]);
    assert!(
        privilege
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("must depend on")),
        "privilege must require dependsOn"
    );

    let duty = build_registry(&[
        sales.clone(),
        stock.clone(),
        json!({"kind":"privilege","name":"STOCK_Read","app":"stock","model":"Base","layer":"CUS"}),
        json!({"kind":"duty","name":"SALES_Clerk","app":"sales","model":"Base","layer":"CUS","privileges":["STOCK_Read"]}),
    ]);
    assert!(
        duty.unwrap_err()
            .iter()
            .any(|error| error.error.contains("must depend on")),
        "duty must require dependsOn"
    );

    let role = build_registry(&[
        sales.clone(),
        stock.clone(),
        json!({"kind":"duty","name":"STOCK_Clerk","app":"stock","model":"Base","layer":"CUS","privileges":[]}),
        json!({"kind":"role","name":"SALES_User","app":"sales","model":"Base","layer":"CUS","duties":["STOCK_Clerk"]}),
    ]);
    assert!(
        role.unwrap_err()
            .iter()
            .any(|error| error.error.contains("must depend on")),
        "role must require dependsOn"
    );

    let report = build_registry(&[
        sales.clone(),
        stock.clone(),
        sales_table.clone(),
        stock_table.clone(),
        json!({"kind":"report","name":"SALES_Print","app":"sales","model":"Base","layer":"CUS","dataSource":"SALES_Customer","bands":[{"kind":"detail","height":20,"elements":[]}],"lineSources":[{"table":"STOCK_Item","refField":"name","bands":[]}]}),
    ]);
    assert!(
        report
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("must depend on")),
        "report lineSources must require dependsOn"
    );

    let image = build_registry(&[
        sales,
        stock,
        stock_table,
        json!({"kind":"function","name":"SALES_Photo","app":"sales","model":"Base","layer":"CUS","code":"return 1;","imageInput":{"table":"STOCK_Item","recordIdArgument":"id"}}),
    ]);
    assert!(
        image
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("must depend on")),
        "function imageInput must require dependsOn"
    );
}

#[test]
fn caller_artifacts_are_not_mutated_by_merge() {
    let artifacts = vec![
        json!({"kind":"app","name":"sales","models":[{"name":"Vendor","layer":"DEV"},{"name":"Custom","layer":"CUS"}]}),
        table("SALES_Customer", "sales", "Vendor", "DEV"),
        json!({"kind":"tableExtension","name":"SALES_Custom_SALES_Customer_Extension","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer","fields":[{"name":"note","type":"string"}]}),
    ];
    let snapshot = artifacts.clone();
    let _ = build_registry(&artifacts).unwrap();
    assert_eq!(artifacts, snapshot);
}

#[test]
fn form_action_result_display_is_one_of_three_words() {
    let form = |display: Value| {
        build_registry(&[
            app("sales", "CUS"),
            table("SALES_Customer", "sales", "Base", "CUS"),
            json!({"kind":"function","name":"SALES_Run","app":"sales","model":"Base","layer":"CUS","code":"return 1;"}),
            json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Base","layer":"CUS","table":"SALES_Customer",
                "actions":[{"label":"Run","type":"function","action":"SALES_Run","resultDisplay":display}]}),
        ])
    };
    for display in ["hidden", "expandable", "expanded"] {
        assert_eq!(
            form(json!(display))
                .err()
                .map(|e| e.into_iter().map(|e| e.error).collect::<Vec<_>>()),
            None,
            "{display}"
        );
    }
    for display in [json!("open"), json!(true), Value::Null] {
        assert!(
            form(display.clone())
                .err()
                .is_some_and(|errors| errors.iter().any(|e| e.error.contains("resultDisplay"))),
            "{display}"
        );
    }
}
