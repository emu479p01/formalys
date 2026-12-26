//! The metadata schemas in the small pieces the design tools hand out. A command-line client
//! replaces a large tool result with a short preview, so no piece may be large.
use crate::meta;
use serde_json::{Value, json};

/// One line for each kind, in the order an app is usually built.
const KINDS: [(&str, &str); 27] = [
    ("app", "The application and its models"),
    ("enum", "A fixed list of named values"),
    ("table", "Fields and indexes of business records"),
    ("form", "The list and edit screen of a table"),
    (
        "menu",
        "Navigation entries that open forms, functions and reports",
    ),
    ("translation", "Texts of one language"),
    (
        "dataEntity",
        "Import and export shape of a table and its lines",
    ),
    (
        "privilege",
        "Rights on tables, forms, functions, reports and views",
    ),
    ("duty", "A group of privileges"),
    (
        "role",
        "A group of duties and privileges that is given to people",
    ),
    (
        "script",
        "Server code that runs on record events; needs the Master Admin to approve",
    ),
    (
        "function",
        "Server code a person runs; needs the Master Admin to approve",
    ),
    ("view", "A read-only query over tables"),
    ("chart", "A chart of a view"),
    ("report", "A printable layout"),
    ("enumExtension", "Adds values to an enum of a lower layer"),
    (
        "tableExtension",
        "Adds fields and indexes to a table of a lower layer",
    ),
    ("formExtension", "Changes a form of a lower layer"),
    ("menuExtension", "Changes a menu of a lower layer"),
    (
        "dataEntityExtension",
        "Adds to a data entity of a lower layer",
    ),
    (
        "privilegeExtension",
        "Adds rights to a privilege of a lower layer",
    ),
    (
        "dutyExtension",
        "Adds privileges to a duty of a lower layer",
    ),
    (
        "roleExtension",
        "Adds duties and privileges to a role of a lower layer",
    ),
    ("scriptExtension", "Adds code to a script of a lower layer"),
    (
        "functionExtension",
        "Adds code to a function of a lower layer",
    ),
    ("viewExtension", "Changes a view of a lower layer"),
    ("chartExtension", "Changes a chart of a lower layer"),
];

const RULES: &str = "Set baseRevision to the revision that list_artifacts returned. Every \
artifact except the app has app, model and layer, matching a model of the app, and a name that \
starts with the app name in capitals and an underscore (app sales: SALES_). An extension is \
named {APP}_{model}_{target}_Extension and lives in a model with a higher layer than its target. \
A menu entry opens a form with target {type: form, name}. Enum fields cannot be mandatory. \
Call get_artifact_schema with a kind for the shape of its artifact.";

pub(crate) fn kinds() -> impl Iterator<Item = &'static str> {
    KINDS.iter().map(|(kind, _)| *kind)
}

fn examples() -> &'static [Value] {
    static EXAMPLES: std::sync::LazyLock<Vec<Value>> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("examples.json")).expect("artifact examples")
    });
    &EXAMPLES
}

fn example(kind: &str) -> Option<&'static Value> {
    examples().iter().find(|example| example["kind"] == kind)
}

fn upsert(artifact: &Value) -> Value {
    json!({"op":"upsert","kind":artifact["kind"],"name":artifact["name"],"artifact":artifact})
}

/// The envelope and operations of a change set. Artifact bodies are named by kind only.
pub(crate) fn change_set() -> Value {
    let mut schema = meta::schema_document()["metadataChangeSetSchema"].clone();
    for operation in schema["properties"]["operations"]["items"]["anyOf"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        operation["properties"]["kind"] =
            json!({"type":"string","enum":kinds().collect::<Vec<_>>()});
        if operation["properties"].get("artifact").is_some() {
            operation["properties"]["artifact"] = json!({
                "type":"object",
                "description":"The whole artifact. Its schema: get_artifact_schema with this kind.",
            });
        }
    }
    let operations: Vec<Value> = ["table", "form", "menu"]
        .into_iter()
        .filter_map(example)
        .map(upsert)
        .collect();
    json!({
        "schema": schema,
        "rules": RULES,
        "example": {
            "about": "A table, its form and a menu entry. It applies to an empty app named \
                      sales with a model Base of layer DEV; use the real names.",
            "changeSet": {"version":1,"baseRevision":"<revision>","source":"ai","operations":operations},
        },
    })
}

/// Without a kind, the list of kinds. With one, its schema and a minimal valid artifact.
pub(crate) fn artifact(kind: Option<&str>) -> Option<Value> {
    let Some(kind) = kind else {
        return Some(json!({
            "kinds": KINDS.iter().map(|(kind, about)| json!({"kind":kind,"about":about})).collect::<Vec<_>>(),
        }));
    };
    // The document has no shared definitions: each branch is complete.
    let schema = meta::schema_document()["metadataArtifactSchema"]["anyOf"]
        .as_array()?
        .iter()
        .find(|branch| branch["properties"]["kind"]["const"] == kind)?;
    Some(json!({"kind":kind, "schema":schema, "example":example(kind)?}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_a_schema_and_an_example_the_validator_accepts() {
        let schema_kinds = meta::schema_document()["metadataArtifactSchema"]["anyOf"]
            .as_array()
            .unwrap()
            .len();
        assert_eq!(schema_kinds, KINDS.len());
        assert_eq!(examples().len(), KINDS.len());
        assert!(
            !meta::schema_document()["metadataArtifactSchema"]
                .to_string()
                .contains("$ref")
        );
        for kind in kinds() {
            let answer = artifact(Some(kind)).unwrap_or_else(|| panic!("{kind}"));
            let issues = meta::validate_artifact(&answer["example"]);
            assert!(issues.is_empty(), "{kind}: {issues:?}");
        }
        assert!(artifact(Some("nothing")).is_none());
    }

    #[test]
    fn the_examples_together_apply_to_an_empty_workspace() {
        let change_set = json!({
            "version":1,
            "baseRevision":meta::metadata_revision(&[]),
            "operations":examples().iter().map(upsert).collect::<Vec<_>>(),
        });
        let preview = meta::preview_change_set(&[], &change_set, true);
        assert!(
            preview.valid,
            "{:?} {:?}",
            preview.diagnostics, preview.registry_errors
        );
    }
}
