//! One change pipeline: snapshot, baseRevision, validate, diff, confirm, apply.
use super::schema::{explain_change_set, validate_artifact, validate_change_set};
use super::types::*;
use super::validate::{INVALID_VERSION, forgive_stored_versions, preview_registry};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSet {
    pub version: i64,
    pub base_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub operations: Vec<ChangeOp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum ChangeOp {
    Upsert {
        kind: String,
        name: String,
        artifact: Value,
    },
    /// `app` and `model` pick one of several layers that share a name.
    Delete {
        kind: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactDiff {
    pub op: String,
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_risk: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaEffect {
    #[serde(rename = "type")]
    pub effect_type: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSetPreview {
    pub valid: bool,
    pub base_revision: String,
    pub next_revision: String,
    pub diagnostics: Vec<SchemaDiagnostic>,
    pub registry_errors: Vec<RegistryError>,
    pub warnings: Vec<SchemaDiagnostic>,
    pub diff: Vec<ArtifactDiff>,
    pub schema_effects: Vec<SchemaEffect>,
    pub destructive: bool,
    /// Revision of the whole workspace when the preview was made. The apply
    /// step checks it, so a change made elsewhere cannot be overwritten.
    #[serde(skip)]
    pub workspace_revision: String,
    #[serde(skip)]
    pub candidate_artifacts: Vec<Value>,
    /// Encrypted fields, as `table.field`, that each changed or removed function
    /// held when the preview was made. Never part of an answer.
    #[serde(skip)]
    pub function_fields: std::collections::BTreeMap<String, Vec<String>>,
}

fn canonical(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().cloned().collect();
            keys.sort();
            let mut out = serde_json::Map::new();
            for key in keys {
                out.insert(key.clone(), canonical(&map[&key]));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn canonical_json(value: &Value) -> String {
    serde_json::to_string(&canonical(value)).unwrap_or_default()
}

/// Revision of the artifacts a caller may see. Callers see only their own
/// revision, so a change to another app does not show up for them.
pub fn scoped_revision(artifacts: &[Value], visible: &dyn Fn(&Value) -> bool) -> String {
    let visible: Vec<Value> = artifacts
        .iter()
        .filter(|artifact| visible(artifact))
        .cloned()
        .collect();
    metadata_revision(&visible)
}

/// SHA-256 of artifacts ordered by kind:name, with object keys sorted.
pub fn metadata_revision(artifacts: &[Value]) -> String {
    let mut ordered: Vec<&Value> = artifacts.iter().collect();
    ordered.sort_by_cached_key(|artifact| {
        ArtifactId::of(artifact)
            .map(|id| id.key())
            .unwrap_or_default()
    });
    revision_of(&ordered)
}

/// Hashes the canonical JSON as it is written, so that a large workspace is not
/// copied first.
fn revision_of(ordered: &[&Value]) -> String {
    let mut out = std::io::BufWriter::with_capacity(1 << 16, HashWriter(Sha256::new()));
    let sorted: Vec<Sorted> = ordered.iter().map(|value| Sorted(value)).collect();
    // Writing into a hash cannot fail, and every `Value` serializes.
    let _ = serde_json::to_writer(&mut out, &sorted);
    let _ = std::io::Write::flush(&mut out);
    let hash = out.into_parts().0.0;
    format!("{:x}", hash.finalize())
}

struct HashWriter(Sha256);

impl std::io::Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A value that serializes with its object keys sorted.
struct Sorted<'a>(&'a Value);

impl Serialize for Sorted<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Array(items) => serializer.collect_seq(items.iter().map(Sorted)),
            Value::Object(map) => {
                let mut entries: Vec<_> = map.iter().collect();
                entries.sort_by_key(|(key, _)| *key);
                serializer.collect_map(entries.into_iter().map(|(key, value)| (key, Sorted(value))))
            }
            other => other.serialize(serializer),
        }
    }
}

fn placement(artifact: &Value) -> Value {
    if artifact.get("kind").and_then(Value::as_str) == Some("app") {
        serde_json::json!({ "app": artifact.get("name") })
    } else {
        serde_json::json!({
            "app": artifact.get("app"),
            "model": artifact.get("model")
        })
    }
}

fn find_identity<'a>(artifacts: &'a [Value], identity: &ArtifactId) -> Option<&'a Value> {
    artifacts
        .iter()
        .find(|artifact| ArtifactId::of(artifact).as_ref() == Some(identity))
}

fn named_matches<'a>(artifacts: &'a [Value], kind: &str, name: &str) -> Vec<&'a Value> {
    artifacts
        .iter()
        .filter(|artifact| {
            artifact.get("kind").and_then(Value::as_str) == Some(kind)
                && artifact.get("name").and_then(Value::as_str) == Some(name)
        })
        .collect()
}

/// Whether an artifact is at the app and model a delete names, if it names any.
pub fn placed(artifact: &Value, app: Option<&str>, model: Option<&str>) -> bool {
    let at = |key: &str, wanted: Option<&str>| {
        wanted.is_none_or(|wanted| artifact.get(key).and_then(Value::as_str) == Some(wanted))
    };
    at("app", app) && at("model", model)
}

/// The public wire schema knows deletes by kind and name only.
fn without_delete_placement(change_set: &Value) -> Value {
    let mut wire = change_set.clone();
    if let Some(operations) = wire.get_mut("operations").and_then(Value::as_array_mut) {
        for operation in operations {
            if operation.get("op").and_then(Value::as_str) == Some("delete")
                && let Some(operation) = operation.as_object_mut()
            {
                operation.remove("app");
                operation.remove("model");
            }
        }
    }
    wire
}

/// The same checks, with the schema errors narrowed to what a model can correct.
/// Without the stored metadata it cannot judge a version: the preview told that.
pub(crate) fn explain_change_set_operations(change_set: &Value) -> Vec<SchemaDiagnostic> {
    let diagnostics = explain_change_set(&without_delete_placement(change_set));
    if diagnostics.is_empty() {
        let mut diagnostics = validate_change_set_operations(change_set, &[]);
        diagnostics.retain(|item| item.code != INVALID_VERSION);
        diagnostics
    } else {
        diagnostics
    }
}

pub(crate) fn validate_change_set_operations(
    change_set: &Value,
    stored: &[Value],
) -> Vec<SchemaDiagnostic> {
    let mut diagnostics = validate_change_set(&without_delete_placement(change_set));
    if let Ok(parsed) = serde_json::from_value::<ChangeSet>(change_set.clone()) {
        for operation in &parsed.operations {
            if let ChangeOp::Upsert {
                kind,
                name,
                artifact,
            } = operation
            {
                diagnostics.extend(upsert_diagnostics(kind, name, artifact, stored));
            }
        }
    } else if diagnostics.is_empty() {
        diagnostics.push(SchemaDiagnostic {
            path: "/operations".into(),
            code: "invalid_operation".into(),
            message: "Provide valid change-set operations".into(),
        });
    }
    diagnostics
}

fn upsert_diagnostics(
    kind: &str,
    name: &str,
    artifact: &Value,
    stored: &[Value],
) -> Vec<SchemaDiagnostic> {
    let mut diagnostics = validate_artifact(artifact);
    forgive_stored_versions(&mut diagnostics, artifact, stored);
    if artifact.get("kind").and_then(Value::as_str) != Some(kind)
        || artifact.get("name").and_then(Value::as_str) != Some(name)
    {
        diagnostics.push(SchemaDiagnostic {
            path: format!("/operations/{name}"),
            code: "identity_mismatch".into(),
            message: "Operation kind/name must match the artifact".into(),
        });
    }
    diagnostics
}

fn remove_children(
    working: &mut Vec<Value>,
    app: &str,
    remove: impl Fn(&Value) -> bool,
    diff: &mut Vec<ArtifactDiff>,
    effects: &mut Vec<SchemaEffect>,
) {
    let mut children = Vec::new();
    working.retain(|value| {
        let child = value["kind"] != "app" && value["app"] == app && remove(value);
        if child {
            children.push(value.clone());
        }
        !child
    });
    for child in children {
        let kind = child["kind"].as_str().unwrap_or_default();
        let name = child["name"].as_str().unwrap_or_default();
        let orphan = kind == "table"
            && !working
                .iter()
                .any(|value| value["kind"] == "table" && value["name"] == name);
        diff.push(ArtifactDiff {
            op: "delete".into(),
            kind: kind.into(),
            name: name.into(),
            high_risk: Some(kind == "table" || is_executable_kind(kind) || is_security_kind(kind)),
            before: Some(placement(&child)),
            after: None,
        });
        effects.push(SchemaEffect {
            effect_type: if orphan {
                "orphan-table"
            } else {
                "metadata-only"
            }
            .into(),
            target: name.into(),
        });
    }
}

fn has_model(manifest: &Value, name: &str) -> bool {
    manifest["models"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|model| model["name"] == name)
}

/// Preview a change set against the current stored artifacts. Does not mutate inputs.
pub fn preview_change_set(
    current: &[Value],
    change_set: &Value,
    allow_scripts: bool,
) -> ChangeSetPreview {
    preview_change_set_scoped(current, change_set, allow_scripts, &|_| true)
}

/// As [`preview_change_set`], with revisions covering only the artifacts that
/// `visible` accepts. The base revision check and the returned revisions use
/// that scope; the workspace revision still covers everything.
pub fn preview_change_set_scoped(
    current: &[Value],
    change_set: &Value,
    allow_scripts: bool,
    visible: &dyn Fn(&Value) -> bool,
) -> ChangeSetPreview {
    let current: Vec<Value> = current.to_vec();
    let workspace_revision = metadata_revision(&current);
    let base_revision = scoped_revision(&current, visible);
    let mut diagnostics = validate_change_set(&without_delete_placement(change_set));
    let parsed: Result<ChangeSet, _> = serde_json::from_value(change_set.clone());
    let Ok(change_set) = parsed else {
        return ChangeSetPreview {
            valid: false,
            next_revision: base_revision.clone(),
            base_revision,
            diagnostics,
            registry_errors: Vec::new(),
            warnings: Vec::new(),
            diff: Vec::new(),
            schema_effects: Vec::new(),
            destructive: false,
            workspace_revision,
            candidate_artifacts: current,
            function_fields: Default::default(),
        };
    };
    if change_set.base_revision != base_revision {
        diagnostics.push(SchemaDiagnostic {
            path: "/baseRevision".into(),
            code: "stale_revision".into(),
            message: format!("Workspace changed; expected '{base_revision}'"),
        });
    }
    let mut working = current.clone();
    let mut diff = Vec::new();
    let mut schema_effects = Vec::new();
    for operation in &change_set.operations {
        match operation {
            ChangeOp::Delete {
                kind,
                name,
                app,
                model,
            } => {
                let mut matches = named_matches(&working, kind, name);
                matches.retain(|item| placed(item, app.as_deref(), model.as_deref()));
                if matches.len() > 1 {
                    diagnostics.push(SchemaDiagnostic {
                        path: format!("/operations/{name}"),
                        code: "ambiguous".into(),
                        message: format!(
                            "Delete of {kind} '{name}' is ambiguous; name the app and model"
                        ),
                    });
                    continue;
                }
                let Some(existing) = matches.first().map(|item| (*item).clone()) else {
                    diagnostics.push(SchemaDiagnostic {
                        path: format!("/operations/{name}"),
                        code: "not_found".into(),
                        message: format!("Artifact '{name}' does not exist"),
                    });
                    continue;
                };
                let identity = ArtifactId::of(&existing);
                working.retain(|artifact| ArtifactId::of(artifact) != identity);
                let high_risk = kind == "table"
                    || kind == "app"
                    || is_executable_kind(kind)
                    || is_security_kind(kind);
                diff.push(ArtifactDiff {
                    op: "delete".into(),
                    kind: kind.clone(),
                    name: name.clone(),
                    high_risk: Some(high_risk),
                    before: Some(placement(&existing)),
                    after: None,
                });
                let table_still_present = working.iter().any(|artifact| {
                    artifact.get("kind").and_then(Value::as_str) == Some("table")
                        && artifact.get("name").and_then(Value::as_str) == Some(name)
                });
                schema_effects.push(SchemaEffect {
                    effect_type: if kind == "table" && !table_still_present {
                        "orphan-table".into()
                    } else {
                        "metadata-only".into()
                    },
                    target: name.clone(),
                });
                if kind == "app" {
                    remove_children(&mut working, name, |_| true, &mut diff, &mut schema_effects);
                }
            }
            ChangeOp::Upsert {
                kind,
                name,
                artifact,
            } => {
                let before_len = diagnostics.len();
                diagnostics.extend(upsert_diagnostics(kind, name, artifact, &current));
                if !allow_scripts && is_executable_kind(kind) {
                    diagnostics.push(SchemaDiagnostic {
                        path: format!("/operations/{name}"),
                        code: "high_risk_script".into(),
                        message: "AI and automated change sets cannot create executable scripts"
                            .into(),
                    });
                }
                let identity = ArtifactId::of(artifact);
                let existing = identity
                    .as_ref()
                    .and_then(|id| find_identity(&working, id).cloned());
                if existing.as_ref().is_some_and(|item| {
                    diagnostics.len() == before_len
                        && canonical_json(item) == canonical_json(artifact)
                }) {
                    continue;
                }
                working.retain(|item| ArtifactId::of(item) != identity);
                working.push(artifact.clone());
                diff.push(ArtifactDiff {
                    op: if existing.is_some() {
                        "update".into()
                    } else {
                        "create".into()
                    },
                    kind: kind.clone(),
                    name: name.clone(),
                    high_risk: Some(is_executable_kind(kind) || is_security_kind(kind)),
                    before: existing.as_ref().map(placement),
                    after: Some(placement(artifact)),
                });
                if kind == "table" {
                    let physical_exists = current.iter().any(|item| {
                        item.get("kind").and_then(Value::as_str) == Some("table")
                            && item.get("name").and_then(Value::as_str) == Some(name)
                    });
                    schema_effects.push(SchemaEffect {
                        effect_type: if physical_exists {
                            "metadata-only".into()
                        } else {
                            "create-table".into()
                        },
                        target: name.clone(),
                    });
                    let old_fields: Vec<String> = existing
                        .as_ref()
                        .and_then(|item| item.get("fields"))
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|field| {
                            field
                                .get("name")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .collect();
                    for field in artifact
                        .get("fields")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(field_name) = field.get("name").and_then(Value::as_str)
                            && !old_fields.iter().any(|item| item == field_name)
                        {
                            schema_effects.push(SchemaEffect {
                                effect_type: "add-field".into(),
                                target: format!("{name}.{field_name}"),
                            });
                        }
                    }
                } else {
                    schema_effects.push(SchemaEffect {
                        effect_type: "metadata-only".into(),
                        target: name.clone(),
                    });
                }
            }
        }
    }

    // Resolve model removals after the explicit operations so each child can
    // also be deleted directly, in either order. Newly written artifacts still
    // go through registry validation if they target a removed model.
    for manifest in current.iter().filter(|value| value["kind"] == "app") {
        let Some(app) = manifest["name"].as_str() else {
            continue;
        };
        let Some(next) = named_matches(&working, "app", app)
            .first()
            .map(|item| (*item).clone())
        else {
            continue;
        };
        if manifest["models"] != next["models"] {
            remove_children(
                &mut working,
                app,
                |child| {
                    let model = child["model"].as_str().unwrap_or_default();
                    has_model(manifest, model)
                        && !has_model(&next, model)
                        && current.contains(child)
                },
                &mut diff,
                &mut schema_effects,
            );
        }
    }

    let mut warnings = Vec::new();
    for artifact in &working {
        let kind = artifact.get("kind").and_then(Value::as_str).unwrap_or("");
        if !is_extension_kind(kind) {
            continue;
        }
        let Some(app) = artifact.get("app").and_then(Value::as_str) else {
            continue;
        };
        let Some(model) = artifact.get("model").and_then(Value::as_str) else {
            continue;
        };
        let Some(field) = extension_target_field(kind) else {
            continue;
        };
        let Some(target) = artifact.get(field).and_then(Value::as_str) else {
            continue;
        };
        let expected = canonical_extension_name(app, model, target);
        let name = artifact.get("name").and_then(Value::as_str).unwrap_or("");
        if name != expected {
            warnings.push(SchemaDiagnostic {
                path: format!("/artifacts/{name}/name"),
                code: "legacy_extension_name".into(),
                message: format!("Canonical extension name is '{expected}'"),
            });
        }
    }

    let registry_errors = if diagnostics.is_empty() {
        preview_registry(&working).1
    } else {
        Vec::new()
    };
    let next_revision = scoped_revision(&working, visible);
    ChangeSetPreview {
        workspace_revision,
        valid: diagnostics.is_empty() && registry_errors.is_empty(),
        base_revision,
        next_revision,
        diagnostics,
        registry_errors,
        warnings,
        destructive: diff
            .iter()
            .any(|item| item.op == "delete" && item.high_risk == Some(true)),
        diff,
        schema_effects,
        candidate_artifacts: working,
        function_fields: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The revision is stored in previews and compared by clients: the streamed
    /// form must be the bytes of the sorted JSON text.
    #[test]
    fn revision_is_the_hash_of_the_sorted_json_text() {
        let long = "x\u{e01}\"\n\u{1}".repeat(30_000);
        let artifacts = vec![
            serde_json::json!({"name":"b","kind":"script","code":long,"n":[1.5,-2,true,null,1e300]}),
            serde_json::json!({"name":"a","kind":"enum","z":{"b":{},"a":[]}}),
        ];
        let ordered = Value::Array(vec![artifacts[1].clone(), artifacts[0].clone()]);
        let text = canonical_json(&ordered);
        assert_eq!(
            metadata_revision(&artifacts),
            format!("{:x}", Sha256::digest(text.as_bytes()))
        );
    }
}
