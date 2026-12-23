//! Change-set preview: schema, stale revision, identical upserts, destructive deletes.
use formalys::meta::{metadata_revision, preview_change_set};
use serde_json::json;

fn app() -> serde_json::Value {
    json!({"kind":"app","name":"sales","models":[{"name":"Customizations","layer":"CUS"}]})
}
fn table() -> serde_json::Value {
    json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Customizations","layer":"CUS","fields":[{"name":"name","type":"string","mandatory":true}]})
}

#[test]
fn preview_does_not_require_live_state() {
    let current = vec![app(), table()];
    let mut updated = table();
    updated["fields"] = json!([
        {"name":"name","type":"string","mandatory":true},
        {"name":"email","type":"string"}
    ]);
    let preview = preview_change_set(
        &current,
        &json!({
            "version": 1,
            "baseRevision": metadata_revision(&current),
            "operations": [{"op":"upsert","kind":"table","name":"SALES_Customer","artifact": updated}]
        }),
        true,
    );
    assert!(preview.valid, "{:?}", preview.diagnostics);
    assert!(
        preview
            .schema_effects
            .iter()
            .any(|effect| effect.target == "SALES_Customer.email")
    );
}

#[test]
fn stale_revision_and_ai_scripts_are_rejected() {
    let preview = preview_change_set(
        &[app()],
        &json!({
            "version": 1,
            "baseRevision": "old",
            "source": "ai",
            "operations": [{"op":"upsert","kind":"script","name":"SALES_Unsafe","artifact":{"kind":"script","name":"SALES_Unsafe","app":"sales","model":"Customizations","code":"throw 1"}}]
        }),
        false,
    );
    assert!(!preview.valid);
    let codes: Vec<_> = preview
        .diagnostics
        .iter()
        .map(|item| item.code.as_str())
        .collect();
    assert!(codes.contains(&"stale_revision"));
    assert!(codes.contains(&"high_risk_script"));
}

#[test]
fn table_deletion_is_destructive() {
    let current = vec![app(), table()];
    let preview = preview_change_set(
        &current,
        &json!({
            "version": 1,
            "baseRevision": metadata_revision(&current),
            "operations": [{"op":"delete","kind":"table","name":"SALES_Customer"}]
        }),
        true,
    );
    assert!(
        preview.valid,
        "{:?} {:?}",
        preview.diagnostics, preview.registry_errors
    );
    assert!(preview.destructive);
    assert!(
        preview
            .schema_effects
            .iter()
            .any(|effect| effect.effect_type == "orphan-table")
    );
}

#[test]
fn identical_upserts_are_skipped() {
    let current = vec![app(), table()];
    let preview = preview_change_set(
        &current,
        &json!({
            "version": 1,
            "baseRevision": metadata_revision(&current),
            "operations": [{"op":"upsert","kind":"table","name":"SALES_Customer","artifact": table()}]
        }),
        true,
    );
    assert!(preview.valid, "{:?}", preview.diagnostics);
    assert!(preview.diff.is_empty());
    assert_eq!(preview.next_revision, preview.base_revision);
}

#[test]
fn reordered_keys_are_identical_but_reordered_arrays_are_not() {
    let current = vec![app(), table()];
    let reordered = json!({
        "fields":[{"mandatory":true,"type":"string","name":"name"}],
        "layer":"CUS","model":"Customizations","app":"sales","name":"SALES_Customer","kind":"table"
    });
    let same = preview_change_set(
        &current,
        &json!({"version":1,"baseRevision": metadata_revision(&current),"operations":[{"op":"upsert","kind":"table","name":"SALES_Customer","artifact": reordered}]}),
        true,
    );
    assert!(same.diff.is_empty());

    let two = json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Customizations","layer":"CUS","fields":[{"name":"a","type":"string"},{"name":"b","type":"string"}]});
    let swapped = json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Customizations","layer":"CUS","fields":[{"name":"b","type":"string"},{"name":"a","type":"string"}]});
    let changed = preview_change_set(
        &[app(), two],
        &json!({"version":1,"baseRevision": metadata_revision(&[app(), json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Customizations","layer":"CUS","fields":[{"name":"a","type":"string"},{"name":"b","type":"string"}]})]),"operations":[{"op":"upsert","kind":"table","name":"SALES_Customer","artifact": swapped}]}),
        true,
    );
    assert_eq!(changed.diff[0].op, "update");
}

#[test]
fn preview_change_set_rejects_semantic_registry_errors() {
    let current = vec![app(), table()];
    let preview = preview_change_set(
        &current,
        &json!({
            "version": 1,
            "baseRevision": metadata_revision(&current),
            "operations": [{"op":"upsert","kind":"table","name":"SALES_Order","artifact":{"kind":"table","name":"SALES_Order","app":"sales","model":"Customizations","layer":"CUS","fields":[{"name":"status","type":"enum","enumName":"SALES_Missing"}]}}]
        }),
        true,
    );
    assert!(!preview.valid, "semantic errors must fail the preview");
    assert!(
        preview
            .registry_errors
            .iter()
            .any(|error| error.error.contains("unknown enum")),
        "{:?}",
        preview.registry_errors
    );
}

#[test]
fn identity_mismatch_is_reported() {
    let current = vec![app(), table()];
    let preview = preview_change_set(
        &current,
        &json!({"version":1,"baseRevision": metadata_revision(&current),"operations":[{"op":"upsert","kind":"table","name":"Other","artifact": table()}]}),
        true,
    );
    assert!(!preview.valid);
    assert!(
        preview
            .diagnostics
            .iter()
            .any(|item| item.code == "identity_mismatch")
    );
}

#[test]
fn a_manifest_update_can_explicitly_delete_a_model_artifact_in_the_same_change_set() {
    let mut manifest = app();
    manifest["models"] =
        json!([{"name":"Customizations","layer":"CUS"}, {"name":"Base","layer":"DEV"}]);
    let current = vec![manifest.clone(), table()];
    manifest["models"] = json!([{"name":"Base","layer":"DEV"}]);
    let preview = preview_change_set(
        &current,
        &json!({
            "version":1, "baseRevision":metadata_revision(&current),
            "operations":[
                {"op":"upsert","kind":"app","name":"sales","artifact":manifest},
                {"op":"delete","kind":"table","name":"SALES_Customer"}
            ]
        }),
        true,
    );
    assert!(preview.valid, "{preview:?}");
    assert_eq!(preview.candidate_artifacts, vec![manifest]);
}
