//! Executable metadata comparison matching Emu's executableGuard.
//!
//! Script, function and their extensions run with server privileges. Only the
//! instance owner may add, change or delete them. Comparison uses the effective
//! model layer from the app manifest and defaults omitted executionMode to
//! transactional, so label-only edits are not treated as code changes.
use super::types::{ArtifactId, is_executable_kind, is_security_kind};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExecutableState {
    kind: String,
    name: String,
    app: Option<String>,
    model: Option<String>,
    privileges: Option<Vec<String>>,
    image_input: Option<Value>,
    inputs: Option<Value>,
    code: String,
    execution_mode: Option<String>,
    target: Option<String>,
    layer: String,
}

fn manifests(artifacts: &[Value]) -> HashMap<String, Value> {
    artifacts
        .iter()
        .filter(|artifact| artifact.get("kind").and_then(Value::as_str) == Some("app"))
        .filter_map(|artifact| {
            artifact
                .get("name")
                .and_then(Value::as_str)
                .map(|name| (name.to_string(), artifact.clone()))
        })
        .collect()
}

fn resolved_layer(artifact: &Value, manifests: &HashMap<String, Value>) -> String {
    let app = artifact.get("app").and_then(Value::as_str).unwrap_or("");
    let model = artifact.get("model").and_then(Value::as_str);
    let models = manifests
        .get(app)
        .and_then(|manifest| manifest.get("models"))
        .and_then(Value::as_array);
    if let Some(models) = models {
        if let Some(model) = model.filter(|value| !value.is_empty())
            && let Some(found) = models
                .iter()
                .find(|item| item.get("name").and_then(Value::as_str) == Some(model))
            && let Some(layer) = found.get("layer").and_then(Value::as_str)
        {
            return layer.to_string();
        }
        if model.is_none_or(|value| value.is_empty())
            && let Some(first) = models.first()
            && let Some(layer) = first.get("layer").and_then(Value::as_str)
        {
            return layer.to_string();
        }
    }
    artifact
        .get("layer")
        .and_then(Value::as_str)
        .unwrap_or("SYS")
        .to_string()
}

fn executable_key(artifact: &Value) -> String {
    ArtifactId::of(artifact)
        .map(|id| id.key())
        .unwrap_or_else(|| {
            format!(
                "{}:{}:{}:{}",
                artifact.get("kind").and_then(Value::as_str).unwrap_or(""),
                artifact.get("name").and_then(Value::as_str).unwrap_or(""),
                artifact.get("app").and_then(Value::as_str).unwrap_or(""),
                artifact.get("model").and_then(Value::as_str).unwrap_or("")
            )
        })
}

fn executable_states(artifacts: &[Value]) -> HashMap<String, ExecutableState> {
    let manifests = manifests(artifacts);
    let mut states = HashMap::new();
    for artifact in artifacts {
        let kind = artifact.get("kind").and_then(Value::as_str).unwrap_or("");
        if !is_executable_kind(kind) {
            continue;
        }
        let privileges = if kind == "function" {
            artifact
                .get("privileges")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
        } else {
            None
        };
        let image_input = if kind == "function" {
            artifact.get("imageInput").cloned()
        } else {
            None
        };
        // What the server checks before the code runs belongs to the code;
        // the texts a person reads do not.
        let inputs = (kind == "function").then(|| {
            let mut parameters = artifact.get("parameters").cloned().unwrap_or_default();
            for parameter in parameters.as_array_mut().into_iter().flatten() {
                if let Some(parameter) = parameter.as_object_mut() {
                    parameter.remove("label");
                    parameter.remove("help");
                }
            }
            serde_json::json!([
                parameters,
                artifact.get("recordTable"),
                artifact.get("query")
            ])
        });
        states.insert(
            executable_key(artifact),
            ExecutableState {
                kind: kind.to_string(),
                name: artifact["name"].as_str().unwrap_or_default().to_string(),
                app: artifact
                    .get("app")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                model: artifact
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                privileges,
                image_input,
                inputs,
                code: artifact
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                execution_mode: if kind == "function" {
                    Some(
                        artifact
                            .get("executionMode")
                            .and_then(Value::as_str)
                            .unwrap_or("transactional")
                            .to_string(),
                    )
                } else {
                    None
                },
                target: if kind == "scriptExtension" {
                    artifact
                        .get("script")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                } else if kind == "functionExtension" {
                    artifact
                        .get("function")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                } else {
                    None
                },
                layer: resolved_layer(artifact, &manifests),
            },
        );
    }
    states
}

/// True when executable code, target, order or effective layer changed.
pub fn executable_diff(before: &[Value], after: &[Value]) -> bool {
    let previous = executable_states(before);
    let next = executable_states(after);
    let keys: HashSet<_> = previous.keys().chain(next.keys()).cloned().collect();
    keys.iter().any(|key| previous.get(key) != next.get(key))
}

/// Code changes for the human review inbox, using the same effective executable
/// state as the owner-only check.
pub(crate) fn executable_changes(before: &[Value], after: &[Value]) -> Vec<Value> {
    let before = executable_states(before);
    let after = executable_states(after);
    let keys: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).collect();
    keys.into_iter()
        .filter_map(|key| {
            let old = before.get(key);
            let new = after.get(key);
            if old == new {
                return None;
            }
            let state = new.or(old)?;
            let op = match (old, new) {
                (None, _) => "create",
                (_, None) => "delete",
                _ => "update",
            };
            let mut change = serde_json::json!({"op":op, "kind":state.kind, "name":state.name});
            if let Some(old) = old {
                change["before"] = serde_json::json!(old.code);
            }
            if let Some(new) = new {
                change["after"] = serde_json::json!(new.code);
            }
            Some(change)
        })
        .collect()
}

fn security_states(artifacts: &[Value]) -> HashMap<String, (String, String)> {
    let manifests = manifests(artifacts);
    let mut states = HashMap::new();
    for artifact in artifacts {
        let kind = artifact.get("kind").and_then(Value::as_str).unwrap_or("");
        if !is_security_kind(kind) {
            continue;
        }
        states.insert(
            executable_key(artifact),
            (artifact.to_string(), resolved_layer(artifact, &manifests)),
        );
    }
    states
}

/// True when a role, duty, privilege or one of their extensions changed.
pub fn security_diff(before: &[Value], after: &[Value]) -> bool {
    let previous = security_states(before);
    let next = security_states(after);
    let keys: HashSet<_> = previous.keys().chain(next.keys()).cloned().collect();
    keys.iter().any(|key| previous.get(key) != next.get(key))
}

/// Executable or security metadata may be changed only by the Master Admin.
pub fn owner_only_diff(before: &[Value], after: &[Value]) -> bool {
    executable_diff(before, after)
        || security_diff(before, after)
        || app_identity_diff(before, after)
        || layer_diff(before, after)
}

/// A layer change on an artifact, or on a model it belongs to, decides which
/// same-named artifact wins. Only the Master Admin may make one.
fn layer_diff(before: &[Value], after: &[Value]) -> bool {
    let previous = layer_states(before);
    let next = layer_states(after);
    previous
        .iter()
        .any(|(key, layer)| next.get(key).is_some_and(|other| other != layer))
}

fn layer_states(artifacts: &[Value]) -> HashMap<String, String> {
    let manifests = manifests(artifacts);
    let mut states = HashMap::new();
    for artifact in artifacts {
        if artifact.get("kind").and_then(Value::as_str) == Some("app") {
            let app = artifact.get("name").and_then(Value::as_str).unwrap_or("");
            for model in artifact
                .get("models")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let model_name = model.get("name").and_then(Value::as_str);
                let layer = model.get("layer").and_then(Value::as_str);
                if let (Some(model_name), Some(layer)) = (model_name, layer) {
                    states.insert(format!("model:{app}:{model_name}"), layer.to_string());
                }
            }
        } else if let Some(id) = ArtifactId::of(artifact) {
            // A stored layer is compared as written, so an artifact cannot be
            // re-labelled even where the model decides the effective layer.
            let layer = artifact
                .get("layer")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| resolved_layer(artifact, &manifests));
            states.insert(id.key(), layer);
        }
    }
    states
}

fn app_identity_diff(before: &[Value], after: &[Value]) -> bool {
    fn restricted_apps(artifacts: &[Value]) -> HashMap<String, Value> {
        artifacts
            .iter()
            .filter(|item| item.get("kind").and_then(Value::as_str) == Some("app"))
            .map(|item| {
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let state = serde_json::json!({
                    "name": item.get("name"),
                    "id": item.get("id"),
                    "layer": item.get("layer"),
                    "dependsOn": item.get("dependsOn"),
                });
                (name, state)
            })
            .collect()
    }
    restricted_apps(before) != restricted_apps(after)
}
