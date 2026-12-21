//! One change pipeline: snapshot, baseRevision, validate, diff, confirm, apply.
use super::schema::{validate_artifact, validate_change_set};
use super::types::*;
use super::validate::preview_registry;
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
    Delete {
        kind: String,
        name: String,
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
    #[serde(skip)]
    pub candidate_artifacts: Vec<Value>,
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

/// SHA-256 of artifacts ordered by kind:name, with object keys sorted.
pub fn metadata_revision(artifacts: &[Value]) -> String {
    let mut ordered = artifacts.to_vec();
    ordered.sort_by(|a, b| {
        let left = format!(
            "{}:{}",
            a.get("kind").and_then(Value::as_str).unwrap_or(""),
            a.get("name").and_then(Value::as_str).unwrap_or("")
        );
        let right = format!(
            "{}:{}",
            b.get("kind").and_then(Value::as_str).unwrap_or(""),
            b.get("name").and_then(Value::as_str).unwrap_or("")
        );
        left.cmp(&right)
    });
    let payload = canonical_json(&Value::Array(ordered));
    format!("{:x}", Sha256::digest(payload.as_bytes()))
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

fn find_named<'a>(artifacts: &'a [Value], name: &str) -> Option<&'a Value> {
    artifacts
        .iter()
        .find(|artifact| artifact.get("name").and_then(Value::as_str) == Some(name))
}

/// Preview a change set against the current stored artifacts. Does not mutate inputs.
pub fn preview_change_set(
    current: &[Value],
    change_set: &Value,
    allow_scripts: bool,
) -> ChangeSetPreview {
    let current: Vec<Value> = current.to_vec();
    let base_revision = metadata_revision(&current);
    let mut diagnostics = validate_change_set(change_set);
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
            candidate_artifacts: current,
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
            ChangeOp::Delete { kind, name } => {
                let Some(existing) = find_named(&working, name).cloned() else {
                    diagnostics.push(SchemaDiagnostic {
                        path: format!("/operations/{name}"),
                        code: "not_found".into(),
                        message: format!("Artifact '{name}' does not exist"),
                    });
                    continue;
                };
                working
                    .retain(|artifact| artifact.get("name").and_then(Value::as_str) != Some(name));
                let high_risk = kind == "table" || kind == "app" || is_executable_kind(kind);
                diff.push(ArtifactDiff {
                    op: "delete".into(),
                    kind: kind.clone(),
                    name: name.clone(),
                    high_risk: Some(high_risk),
                    before: Some(placement(&existing)),
                    after: None,
                });
                schema_effects.push(SchemaEffect {
                    effect_type: if kind == "table" || kind == "app" {
                        "orphan-table".into()
                    } else {
                        "metadata-only".into()
                    },
                    target: name.clone(),
                });
                if kind == "app" {
                    let children: Vec<Value> = working
                        .iter()
                        .filter(|artifact| {
                            artifact.get("kind").and_then(Value::as_str) != Some("app")
                                && artifact.get("app").and_then(Value::as_str) == Some(name)
                        })
                        .cloned()
                        .collect();
                    for child in children {
                        let child_name = child
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let child_kind = child
                            .get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        working.retain(|artifact| {
                            artifact.get("name").and_then(Value::as_str)
                                != Some(child_name.as_str())
                        });
                        diff.push(ArtifactDiff {
                            op: "delete".into(),
                            kind: child_kind.clone(),
                            name: child_name.clone(),
                            high_risk: Some(
                                child_kind == "table" || is_executable_kind(&child_kind),
                            ),
                            before: Some(placement(&child)),
                            after: None,
                        });
                        schema_effects.push(SchemaEffect {
                            effect_type: if child_kind == "table" {
                                "orphan-table".into()
                            } else {
                                "metadata-only".into()
                            },
                            target: child_name,
                        });
                    }
                }
            }
            ChangeOp::Upsert {
                kind,
                name,
                artifact,
            } => {
                let before_len = diagnostics.len();
                diagnostics.extend(validate_artifact(artifact));
                if artifact.get("kind").and_then(Value::as_str) != Some(kind)
                    || artifact.get("name").and_then(Value::as_str) != Some(name)
                {
                    diagnostics.push(SchemaDiagnostic {
                        path: format!("/operations/{name}"),
                        code: "identity_mismatch".into(),
                        message: "Operation kind/name must match the artifact".into(),
                    });
                }
                if !allow_scripts && is_executable_kind(kind) {
                    diagnostics.push(SchemaDiagnostic {
                        path: format!("/operations/{name}"),
                        code: "high_risk_script".into(),
                        message: "AI and automated change sets cannot create executable scripts"
                            .into(),
                    });
                }
                let existing = find_named(&working, name).cloned();
                if existing.as_ref().is_some_and(|item| {
                    diagnostics.len() == before_len
                        && canonical_json(item) == canonical_json(artifact)
                }) {
                    continue;
                }
                working.retain(|item| item.get("name").and_then(Value::as_str) != Some(name));
                working.push(artifact.clone());
                diff.push(ArtifactDiff {
                    op: if existing.is_some() {
                        "update".into()
                    } else {
                        "create".into()
                    },
                    kind: kind.clone(),
                    name: name.clone(),
                    high_risk: Some(is_executable_kind(kind)),
                    before: existing.as_ref().map(placement),
                    after: Some(placement(artifact)),
                });
                if kind == "table" {
                    schema_effects.push(SchemaEffect {
                        effect_type: if existing.is_some() {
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
    let next_revision = metadata_revision(&working);
    ChangeSetPreview {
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
    }
}
