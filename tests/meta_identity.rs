//! Artifact identity is kind + name + app + model. Higher layers may replace a
//! base of the same name. Ambiguous kind/name lookups are rejected.
use formalys::meta::{build_registry, validate_report_layout};
use serde_json::json;

fn sales_models() -> serde_json::Value {
    json!({
        "kind":"app","name":"sales",
        "models":[{"name":"Vendor","layer":"DEV"},{"name":"Custom","layer":"CUS"}]
    })
}

#[test]
fn higher_layer_replaces_same_table_name() {
    let registry = build_registry(&[
        sales_models(),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Vendor","layer":"DEV","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"},{"name":"note","type":"string"}]}),
    ])
    .unwrap();
    let table = registry.table("SALES_Customer").unwrap();
    assert!(table.fields.iter().any(|field| field.name == "note"));
    assert_eq!(table.model.as_deref(), Some("Custom"));
    assert!(
        registry
            .lookup("table", "SALES_Customer", Some("sales"), Some("Vendor"))
            .is_some()
    );
    assert!(
        registry
            .resolve_lookup("table", "SALES_Customer", None, None)
            .is_err()
    );
}

#[test]
fn higher_layer_replaces_same_report_name() {
    let registry = build_registry(&[
        sales_models(),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Vendor","layer":"DEV","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"report","name":"SALES_CustomerReport","app":"sales","model":"Vendor","layer":"DEV","dataSource":"SALES_Customer","bands":[{"kind":"detail","height":20,"elements":[]}]}),
        json!({"kind":"report","name":"SALES_CustomerReport","app":"sales","model":"Custom","layer":"CUS","dataSource":"SALES_Customer","label":"Custom report","bands":[{"kind":"detail","height":20,"elements":[]}]}),
    ]);
    let registry = registry.expect("higher layer report should replace the lower layer");
    assert_eq!(
        registry
            .report("SALES_CustomerReport")
            .unwrap()
            .label
            .as_deref(),
        Some("Custom report")
    );
}

#[test]
fn cross_kind_and_duplicate_extension_names_are_rejected() {
    let layered = build_registry(&[
        sales_models(),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Vendor","layer":"DEV","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"},{"name":"note","type":"string"}]}),
    ]);
    assert!(
        layered.is_ok(),
        "same kind and name in several layers stays valid"
    );

    let cross_kind = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Vendor","layer":"DEV"},{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"function","name":"SALES_Run","app":"sales","model":"Vendor","layer":"DEV","code":"return 1;"}),
        json!({"kind":"table","name":"SALES_Secret","app":"sales","model":"Vendor","layer":"DEV","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"app","name":"sales.v2","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"enum","name":"SALES_Run","app":"sales.v2","model":"Custom","layer":"CUS","values":[{"name":"Open","value":0}]}),
        json!({"kind":"enum","name":"SALES_Secret","app":"sales.v2","model":"Custom","layer":"CUS","values":[{"name":"Open","value":0}]}),
    ]);
    assert!(
        cross_kind
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("already used")),
        "a name used by two base kinds must be rejected"
    );

    let duplicate_extension = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Vendor","layer":"DEV"},{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Vendor","layer":"DEV","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"tableExtension","name":"SALES_Shared_Extension","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer","fields":[{"name":"note","type":"string"}]}),
        json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Vendor","layer":"DEV","table":"SALES_Customer"}),
        json!({"kind":"formExtension","name":"SALES_Shared_Extension","app":"sales","model":"Custom","layer":"CUS","form":"SALES_CustomerForm"}),
    ]);
    assert!(
        duplicate_extension
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("Duplicate extension")),
        "extension names must be unique"
    );
}

#[test]
fn unrelated_apps_cannot_share_a_physical_table_name() {
    let result = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"app","name":"sales.ext","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales.ext","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
    ]);
    assert!(
        result
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("collides"))
    );
}

#[test]
fn physical_table_names_collide_regardless_of_case() {
    let result = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"app","name":"sales.ext","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"table","name":"SALES_CUSTOMER","app":"sales.ext","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
    ]);
    assert!(
        result
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("collides"))
    );
}

#[test]
fn unrelated_apps_cannot_share_a_base_artifact_name() {
    let result = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"app","name":"sales.ext","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer"}),
        json!({"kind":"form","name":"SALES_CustomerForm","app":"sales.ext","model":"Custom","layer":"CUS","table":"SALES_Customer"}),
    ]);
    assert!(
        result
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("different apps"))
    );
}

#[test]
fn form_chart_parameter_bindings_follow_emu() {
    let base = vec![
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"},{"name":"qty","type":"int"}]}),
        json!({"kind":"view","name":"SALES_CustomerView","app":"sales","model":"Custom","layer":"CUS","source":{"table":"SALES_Customer","alias":"c"},"parameters":[{"name":"minQty","type":"int","required":true}],"columns":[{"name":"name","expression":{"type":"field","ref":"c.name"}}]}),
        json!({"kind":"chart","name":"SALES_Kpi","app":"sales","model":"Custom","layer":"CUS","type":"kpi","view":"SALES_CustomerView","measures":[{"field":"name"}]}),
    ];
    let mut missing = base.clone();
    missing.push(json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer","charts":[{"chart":"SALES_Kpi"}]}));
    assert!(
        build_registry(&missing)
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("must be bound"))
    );

    let mut incompatible = base.clone();
    incompatible.push(json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer","charts":[{"chart":"SALES_Kpi","parameterBindings":[{"parameter":"minQty","source":"record","field":"name"}]}]}));
    assert!(
        build_registry(&incompatible)
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("incompatible"))
    );

    let mut ok = base;
    ok.push(json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer","charts":[{"chart":"SALES_Kpi","parameterBindings":[{"parameter":"minQty","source":"record","field":"qty"}]}]}));
    assert!(build_registry(&ok).is_ok());
}

#[test]
fn view_filter_typing_follows_emu() {
    let bad = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"view","name":"SALES_CustomerView","app":"sales","model":"Custom","layer":"CUS","source":{"table":"SALES_Customer","alias":"c"},"filters":[{"ref":"c.name","operator":"eq","value":12}],"columns":[{"name":"name","expression":{"type":"field","ref":"c.name"}}]}),
    ]);
    assert!(
        bad.unwrap_err()
            .iter()
            .any(|error| error.error.contains("filter value type"))
    );

    let grouping = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"code","type":"string"},{"name":"amount","type":"real"}]}),
        json!({"kind":"view","name":"SALES_OrderView","app":"sales","model":"Custom","layer":"CUS","source":{"table":"SALES_Order","alias":"o"},"columns":[{"name":"code","expression":{"type":"field","ref":"o.code"}},{"name":"total","expression":{"type":"aggregate","fn":"sum","ref":"o.amount"}}]}),
    ]);
    assert!(
        grouping
            .unwrap_err()
            .iter()
            .any(|error| error.error.contains("groupBy"))
    );
}

#[test]
fn report_layout_v2_is_strict() {
    let overflowing = json!({
        "kind":"report","name":"SALES_Print","dataSource":"SALES_Customer","layoutVersion":1,
        "bands":[{"kind":"detail","height":10,"elements":[{"id":"e","type":"text","x":0,"y":8,"width":10,"height":8}]}]
    });
    assert_eq!(validate_report_layout(&overflowing)[0].severity, "warning");
    let mut strict = overflowing.clone();
    strict["layoutVersion"] = json!(2);
    assert_eq!(validate_report_layout(&strict)[0].severity, "error");

    let registry = build_registry(&[
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}),
        json!({"kind":"report","name":"SALES_Print","app":"sales","model":"Custom","layer":"CUS","dataSource":"SALES_Customer","layoutVersion":2,"bands":[{"kind":"detail","height":10,"elements":[{"id":"e","type":"text","x":0,"y":8,"width":10,"height":8}]}]}),
    ]);
    assert!(registry.is_err());
}
