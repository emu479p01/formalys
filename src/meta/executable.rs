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
    app: Option<String>,
    model: Option<String>,
    privileges: Option<Vec<String>>,
    image_input: Option<String>,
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
            artifact.get("imageInput").map(ToString::to_string)
        } else {
            None
        };
        states.insert(
            executable_key(artifact),
            ExecutableState {
                kind: kind.to_string(),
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
