//! Emu metadata envelope integrity. This is not a signature, authorization,
//! schema validation, or permission to execute any imported artifact.
use indexmap::IndexMap;
use serde_json::{Value, value::RawValue};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;

const FORMAT: &str = "emuframework-metadata";

// ECMAScript enumerates array index property names first, then all other
// keys in insertion order. The maximum u32 value is not an array index.
fn index(key: &str) -> u32 {
    match key.parse::<u32>() {
        Ok(i) if i.to_string() == key => i,
        _ => u32::MAX,
    }
}

type Fields<'a> = IndexMap<String, &'a RawValue>;

// Keep property order local to the wire format. Other Formalys records
// depend on serde_json's default sorted maps for stable snapshots.
fn object(map: Fields<'_>, out: &mut String) -> Result<(), &'static str> {
    let mut entries: Vec<_> = map.into_iter().collect();
    entries.sort_by_key(|(key, _)| index(key));
    out.push('{');
    for (i, (key, child)) in entries.into_iter().enumerate() {
        if i != 0 {
            out.push(',');
        }
        out.push_str(&serde_json::to_string(&key).unwrap());
        out.push(':');
        stringify(child, out)?;
    }
    out.push('}');
    Ok(())
}

fn stringify(raw: &RawValue, out: &mut String) -> Result<(), &'static str> {
    let text = raw.get();
    match text.as_bytes()[0] {
        b'{' => object(
            serde_json::from_str(text).map_err(|_| "invalid object")?,
            out,
        )?,
        b'[' => {
            let items: Vec<&RawValue> = serde_json::from_str(text).map_err(|_| "invalid array")?;
            out.push('[');
            for (i, child) in items.into_iter().enumerate() {
                if i != 0 {
                    out.push(',');
                }
                stringify(child, out)?;
            }
            out.push(']');
        }
        b'"' => out.push_str(
            &serde_json::to_string(
                &serde_json::from_str::<String>(text).map_err(|_| "invalid string")?,
            )
            .unwrap(),
        ),
        b't' | b'f' | b'n' => out.push_str(text),
        _ => {
            let n = serde_json::from_str::<f64>(text).map_err(|_| "invalid number")?;
            out.push_str(ryu_js::Buffer::new().format_finite(n));
        }
    }
    Ok(())
}

/// A value as JavaScript's `JSON.stringify` writes it.
pub(crate) fn js_json(value: &Value) -> Result<String, &'static str> {
    let raw = serde_json::value::to_raw_value(value).map_err(|_| "invalid value")?;
    let mut out = String::new();
    stringify(&raw, &mut out)?;
    Ok(out)
}

fn digest(bytes: &str) -> String {
    format!("{:x}", Sha256::digest(bytes.as_bytes()))
}

fn validate_envelope(payload: &Value) -> Result<(), &'static str> {
    let scope = &payload["scope"];
    let named = |v: &Value| v.as_str().is_some_and(|s| !s.trim().is_empty());
    if payload["format"] != FORMAT
        || !named(&scope["app"])
        || !payload["artifacts"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    {
        return Err("invalid metadata envelope");
    }
    match (scope["type"].as_str(), payload["schemaVersion"].as_u64()) {
        (Some("app"), Some(1)) => Ok(()),
        (Some("model"), Some(1)) if named(&scope["model"]) => Ok(()),
        (Some("models"), Some(2))
            if matches!(scope["mode"].as_str(), Some("vendor" | "promotion"))
                && scope["models"].as_array().is_some_and(|a| !a.is_empty()) =>
        {
            Ok(())
        }
        _ => Err("invalid scope or schema version"),
    }
}

/// Check transport integrity and return the unsigned payload for semantic validation.
pub fn unpack(input: &[u8]) -> Result<Value, &'static str> {
    if input.len() > crate::http::limits::METADATA_PACKAGE {
        return Err("metadata package too large");
    }
    let mut payload: Value = serde_json::from_slice(input).map_err(|_| "invalid JSON")?;
    // Parse to Value first to enforce the standard nesting limit.
    let expected = payload
        .as_object_mut()
        .and_then(|o| o.remove("checksum"))
        .ok_or("missing checksum")?;
    validate_envelope(&payload)?;
    let mut fields: Fields<'_> = serde_json::from_slice(input).map_err(|_| "invalid fields")?;
    fields.shift_remove("checksum");
    let mut canonical = String::new();
    object(fields, &mut canonical)?;
    if expected != digest(&canonical) {
        return Err("metadata checksum mismatch");
    }
    Ok(payload)
}

/// Encode a previously validated, unsigned envelope in Emu's wire format.
pub fn pack(payload: Value) -> Result<String, &'static str> {
    validate_envelope(&payload)?;
    if payload.get("checksum").is_some() {
        return Err("expected unsigned envelope");
    }
    let raw = serde_json::value::to_raw_value(&payload).map_err(|_| "invalid payload")?;
    let mut out = String::new();
    stringify(&raw, &mut out)?;
    let checksum = digest(&out);
    out.pop();
    out.push_str(&format!(r#","checksum":"{checksum}"}}"#));
    Ok(out)
}

/// Parse a checksummed package and apply Emu's selected-model rules.
pub fn parse_package(input: &[u8]) -> Result<Value, String> {
    let mut payload = unpack(input).map_err(|error| match error {
        "metadata package too large" => "Package is too large (maximum 50 MB)".to_string(),
        "invalid JSON" => "Package is not valid JSON".to_string(),
        "missing checksum" => "Package checksum is missing".to_string(),
        "metadata checksum mismatch" => "Package checksum does not match its contents".to_string(),
        "invalid metadata envelope" | "invalid scope or schema version" => {
            "Unsupported metadata package format or schema version".to_string()
        }
        other => other.to_string(),
    })?;
    if payload
        .get("frameworkVersion")
        .and_then(Value::as_str)
        .is_none()
        || payload.get("exportedAt").and_then(Value::as_str).is_none()
    {
        return Err("Invalid metadata package".into());
    }
    if payload.pointer("/scope/type").and_then(Value::as_str) == Some("models") {
        validate_model_package(&payload)?;
    } else if payload.get("schemaVersion").and_then(Value::as_u64) == Some(2) {
        return Err("Package schema version does not match its scope".into());
    }
    if let Some(object) = payload.as_object_mut() {
        object.remove("checksum");
    }
    Ok(payload)
}

fn validate_model_package(pkg: &Value) -> Result<(), String> {
    let scope = &pkg["scope"];
    if !matches!(
        scope.get("mode").and_then(Value::as_str),
        Some("vendor" | "promotion")
    ) || !scope
        .get("models")
        .and_then(Value::as_array)
        .is_some_and(|models| !models.is_empty())
    {
        return Err("Select at least one model and a valid deployment mode".into());
    }
    let models = scope["models"].as_array().unwrap();
    let mut seen = std::collections::HashSet::new();
    for model in models {
        let name = model.get("name").and_then(Value::as_str).unwrap_or("");
        if !seen.insert(name.to_string()) {
            return Err("Duplicate model selection".into());
        }
        let layer = model.get("layer").and_then(Value::as_str).unwrap_or("");
        if name.is_empty() || !matches!(layer, "SYS" | "ISV" | "LOC" | "DEV" | "CUS") {
            return Err("Invalid model definition".into());
        }
        if scope.get("mode").and_then(Value::as_str) == Some("vendor")
            && !matches!(layer, "SYS" | "ISV" | "LOC")
        {
            return Err("Vendor deployments cannot contain DEV/CUS".into());
        }
    }
    let artifacts = pkg["artifacts"].as_array().cloned().unwrap_or_default();
    let manifests: Vec<&Value> = artifacts
        .iter()
        .filter(|artifact| artifact.get("kind").and_then(Value::as_str) == Some("app"))
        .collect();
    if manifests.len() != 1 || manifests[0].get("name") != scope.get("app") {
        return Err("Package requires exactly one matching app manifest".into());
    }
    if manifests[0].get("models") != scope.get("models") {
        return Err("Package models do not match manifest".into());
    }
    let model_map: std::collections::HashMap<&str, &Value> = models
        .iter()
        .filter_map(|model| {
            model
                .get("name")
                .and_then(Value::as_str)
                .map(|name| (name, model))
        })
        .collect();
    let mut names = std::collections::HashSet::new();
    for artifact in &artifacts {
        let name = artifact.get("name").and_then(Value::as_str).unwrap_or("");
        // One name may be stored in several models as layers.
        if !names.insert(artifact_key(artifact)) {
            return Err(format!("Duplicate artifact '{name}'"));
        }
        if artifact.get("kind").and_then(Value::as_str) == Some("app") {
            continue;
        }
        let model_name = artifact.get("model").and_then(Value::as_str).unwrap_or("");
        let Some(model) = model_map.get(model_name) else {
            return Err(format!("Artifact '{name}' is outside the selected models"));
        };
        if artifact.get("app") != scope.get("app")
            || artifact
                .get("layer")
                .and_then(Value::as_str)
                .is_some_and(|layer| Some(layer) != model.get("layer").and_then(Value::as_str))
        {
            return Err(format!("Artifact '{name}' is outside the selected models"));
        }
    }
    Ok(())
}

/// Build an unsigned envelope ready for [`pack`].
pub fn unsigned_package(
    framework_version: &str,
    scope: Value,
    artifacts: Vec<Value>,
    exported_at: &str,
) -> Value {
    let schema_version = if scope.get("type").and_then(Value::as_str) == Some("models") {
        2
    } else {
        1
    };
    json_object(
        framework_version,
        schema_version,
        scope,
        artifacts,
        exported_at,
    )
}

fn json_object(
    framework_version: &str,
    schema_version: i64,
    scope: Value,
    artifacts: Vec<Value>,
    exported_at: &str,
) -> Value {
    serde_json::json!({
        "format": FORMAT,
        "schemaVersion": schema_version,
        "frameworkVersion": framework_version,
        "exportedAt": exported_at,
        "scope": scope,
        "artifacts": artifacts,
    })
}

fn deep_equal(left: &Value, right: &Value) -> bool {
    left == right
}

/// Merge an incoming app manifest with the stored one. A self-export keeps
/// repeated dependencies; otherwise models and dependsOn are unioned.
pub fn merge_app_manifest(existing: Option<&Value>, incoming: &Value) -> Value {
    if incoming.get("kind").and_then(Value::as_str) != Some("app") {
        return incoming.clone();
    }
    let Some(existing) =
        existing.filter(|item| item.get("kind").and_then(Value::as_str) == Some("app"))
    else {
        return incoming.clone();
    };
    if deep_equal(existing, incoming) {
        return incoming.clone();
    }
    let mut merged = existing.clone();
    if let (Some(target), Some(source)) = (merged.as_object_mut(), incoming.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
        if existing.get("dependsOn").is_some() || incoming.get("dependsOn").is_some() {
            let mut depends = Vec::new();
            for item in existing
                .get("dependsOn")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .chain(
                    incoming
                        .get("dependsOn")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                )
            {
                if !depends.iter().any(|seen| seen == item) {
                    depends.push(item.clone());
                }
            }
            target.insert("dependsOn".into(), Value::Array(depends));
        } else {
            target.remove("dependsOn");
        }
        if existing.get("models").is_some() || incoming.get("models").is_some() {
            let mut models = indexmap::IndexMap::new();
            for model in existing
                .get("models")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(name) = model.get("name").and_then(Value::as_str) {
                    models.insert(name.to_string(), model.clone());
                }
            }
            for model in incoming
                .get("models")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(name) = model.get("name").and_then(Value::as_str) {
                    models.insert(name.to_string(), model.clone());
                }
            }
            target.insert(
                "models".into(),
                Value::Array(models.into_values().collect()),
            );
        } else {
            target.remove("models");
        }
    }
    merged
}

fn artifact_key(artifact: &Value) -> String {
    crate::meta::ArtifactId::of(artifact)
        .map(|id| id.key())
        .unwrap_or_default()
}

/// The position of an artifact's model in the layer order.
fn layer_rank(manifest: &Value, artifact: &Value) -> Option<usize> {
    let model = manifest
        .get("models")?
        .as_array()?
        .iter()
        .find(|item| item.get("name") == artifact.get("model"))?;
    ["SYS", "ISV", "LOC", "DEV", "CUS"]
        .iter()
        .position(|layer| model.get("layer").and_then(Value::as_str) == Some(layer))
}

/// The version of each model of `next`, beside the installed one. `older` only
/// when both are set and the next one is lower.
pub(crate) fn model_versions(installed: Option<&Value>, next: &Value) -> Vec<Value> {
    let version = |model: &Value| {
        model["version"]
            .as_str()
            .filter(|text| super::validate::is_version(text))
            .map(str::to_string)
    };
    next["models"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|model| {
            let here = installed
                .and_then(|manifest| manifest["models"].as_array())
                .and_then(|models| models.iter().find(|item| item["name"] == model["name"]))
                .and_then(version);
            let there = version(model);
            let older = here
                .as_deref()
                .zip(there.as_deref())
                .is_some_and(|(here, there)| {
                    super::validate::version_order(there, here) == Some(Ordering::Less)
                });
            serde_json::json!({
                "model": model["name"],
                "layer": model["layer"],
                "installed": here,
                "incoming": there,
                "older": older,
            })
        })
        .collect()
}

/// Complete snapshots replace only selected model metadata.
pub fn model_package_operations(pkg: &Value, current: &[Value]) -> Result<Vec<Value>, String> {
    validate_model_package(pkg)?;
    let scope = &pkg["scope"];
    let app = scope.get("app").and_then(Value::as_str).unwrap_or("");
    if app == "system" {
        return Err("System metadata cannot be deployed".into());
    }
    let selected: std::collections::HashSet<String> = scope["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            model
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    let existing = current.iter().find(|artifact| {
        artifact.get("kind").and_then(Value::as_str) == Some("app")
            && artifact.get("name").and_then(Value::as_str) == Some(app)
    });
    let incoming = pkg["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|artifact| artifact.get("kind").and_then(Value::as_str) == Some("app"))
        .ok_or_else(|| "Package requires exactly one matching app manifest".to_string())?;
    if let Some(existing) = existing {
        for model in scope["models"].as_array().into_iter().flatten() {
            let name = model.get("name").and_then(Value::as_str).unwrap_or("");
            let old = existing
                .get("models")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|item| item.get("name").and_then(Value::as_str) == Some(name));
            if let Some(old) = old {
                if old.get("layer") != model.get("layer") {
                    return Err(format!(
                        "Model '{name}' cannot change layer during deployment"
                    ));
                }
                if old.get("license").is_some()
                    && old.pointer("/license/vendor") != model.pointer("/license/vendor")
                {
                    return Err(format!(
                        "Cannot remove or change license requirement for '{name}'"
                    ));
                }
            }
        }
    }
    let merged = merge_app_manifest(existing, incoming);
    let manifest = if let Some(existing) =
        existing.filter(|item| item.get("kind").and_then(Value::as_str) == Some("app"))
        && merged.get("kind").and_then(Value::as_str) == Some("app")
    {
        let mut kept = existing.clone();
        kept["models"] = merged.get("models").cloned().unwrap_or(Value::Null);
        if let Some(depends) = merged.get("dependsOn") {
            kept["dependsOn"] = depends.clone();
        }
        kept
    } else {
        merged
    };
    let mut operations = vec![serde_json::json!({
        "op": "upsert",
        "kind": "app",
        "name": app,
        "artifact": manifest,
    })];
    let incoming_keys: std::collections::HashSet<String> = pkg["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(artifact_key)
        .collect();
    for artifact in pkg["artifacts"].as_array().into_iter().flatten() {
        if artifact.get("kind").and_then(Value::as_str) == Some("app") {
            continue;
        }
        let name = artifact.get("name").and_then(Value::as_str).unwrap_or("");
        let stored = current
            .iter()
            .any(|item| artifact_key(item) == artifact_key(artifact));
        // A new artifact may override a stored one of a lower layer, and
        // nothing else of the same name. Other apps are checked with the
        // caller's rights by the change-set preview.
        if !stored
            && current.iter().any(|item| {
                item.get("name").and_then(Value::as_str) == Some(name)
                    && item.get("app") == artifact.get("app")
                    && !incoming_keys.contains(&artifact_key(item))
                    && (item.get("kind") != artifact.get("kind")
                        || layer_rank(&manifest, item) >= layer_rank(&manifest, artifact))
            })
        {
            return Err(format!("Ownership conflict for '{name}'"));
        }
        operations.push(serde_json::json!({
            "op": "upsert",
            "kind": artifact.get("kind"),
            "name": name,
            "artifact": artifact,
        }));
    }
    for artifact in current {
        if artifact.get("kind").and_then(Value::as_str) == Some("app") {
            continue;
        }
        if artifact.get("app").and_then(Value::as_str) != Some(app) {
            continue;
        }
        let model = artifact.get("model").and_then(Value::as_str).unwrap_or("");
        if !selected.contains(model) {
            continue;
        }
        if !incoming_keys.contains(&artifact_key(artifact)) {
            operations.push(serde_json::json!({
                "op": "delete",
                "kind": artifact.get("kind"),
                "name": artifact.get("name"),
                "app": app,
                "model": model,
            }));
        }
    }
    Ok(operations)
}

pub fn export_artifacts(
    stored: &[Value],
    app: &str,
    model: Option<&str>,
) -> Result<Vec<Value>, String> {
    let Some(manifest) = stored.iter().find(|artifact| {
        artifact.get("kind").and_then(Value::as_str) == Some("app")
            && artifact.get("name").and_then(Value::as_str) == Some(app)
    }) else {
        return Err(format!(
            "App '{app}' is file-based and must be moved using its apps/ folder"
        ));
    };
    // A stored value that is not a version would be refused where it arrives.
    let mut manifest = manifest.clone();
    for model in manifest["models"].as_array_mut().into_iter().flatten() {
        if let Some(model) = model.as_object_mut()
            && model
                .get("version")
                .is_some_and(|version| !version.as_str().is_some_and(super::validate::is_version))
        {
            model.remove("version");
        }
    }
    if let Some(model) = model {
        let definition = manifest
            .get("models")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|item| item.get("name").and_then(Value::as_str) == Some(model))
            .cloned()
            .ok_or_else(|| format!("Unknown model '{model}' in app '{app}'"))?;
        let mut scoped = manifest.clone();
        scoped["models"] = Value::Array(vec![definition]);
        let mut artifacts = vec![scoped];
        artifacts.extend(
            stored
                .iter()
                .filter(|artifact| {
                    artifact.get("kind").and_then(Value::as_str) != Some("app")
                        && artifact.get("app").and_then(Value::as_str) == Some(app)
                        && artifact.get("model").and_then(Value::as_str) == Some(model)
                })
                .cloned(),
        );
        return Ok(artifacts);
    }
    Ok(stored
        .iter()
        .filter_map(|artifact| {
            if artifact.get("kind").and_then(Value::as_str) == Some("app")
                && artifact.get("name").and_then(Value::as_str) == Some(app)
            {
                Some(manifest.clone())
            } else {
                (artifact.get("app").and_then(Value::as_str) == Some(app)).then(|| artifact.clone())
            }
        })
        .collect())
}

pub fn package_checksum(packed: &str) -> String {
    serde_json::from_str::<Value>(packed)
        .ok()
        .and_then(|value| {
            value
                .get("checksum")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ecmascript_keys_and_numbers() {
        let v: &RawValue = serde_json::from_str(r#"{"z":-0.0,"10":1e21,"2":0.000001,"01":1e-7,"4294967295":1.0,"0":9007199254740993,"a":"ก"}"#).unwrap();
        let mut s = String::new();
        stringify(v, &mut s).unwrap();
        assert_eq!(
            s,
            r#"{"0":9007199254740992,"2":0.000001,"10":1e+21,"z":0,"01":1e-7,"4294967295":1,"a":"ก"}"#
        );
    }
    #[test]
    fn reference_packages() {
        for bytes in [
            include_bytes!("../../tests/fixtures/emu/app.json").as_slice(),
            include_bytes!("../../tests/fixtures/emu/model.json").as_slice(),
            include_bytes!("../../tests/fixtures/emu/models.json").as_slice(),
            include_bytes!("../../tests/fixtures/emu/unicode.json").as_slice(),
        ] {
            let v = unpack(bytes).unwrap();
            assert_eq!(unpack(pack(v.clone()).unwrap().as_bytes()).unwrap(), v);
            let mut bad: Value = serde_json::from_slice(bytes).unwrap();
            bad["scope"]["app"] = "changed".into();
            assert_eq!(
                unpack(bad.to_string().as_bytes()),
                Err("metadata checksum mismatch")
            );
            let mut wrong = v;
            wrong["schemaVersion"] = 3.into();
            assert!(pack(wrong).is_err());
        }
    }
    #[test]
    fn merge_keeps_local_models_and_repeated_dependencies() {
        let manifest = serde_json::json!({
            "kind": "app",
            "name": "sales",
            "dependsOn": ["base", "base"],
            "models": []
        });
        assert_eq!(merge_app_manifest(Some(&manifest), &manifest), manifest);
        let existing = serde_json::json!({
            "kind": "app",
            "name": "sales",
            "dependsOn": ["base"],
            "models": [{"name": "Local", "layer": "CUS"}]
        });
        let incoming = serde_json::json!({
            "kind": "app",
            "name": "sales",
            "dependsOn": ["shared"],
            "models": [{"name": "Core", "layer": "ISV"}]
        });
        let merged = merge_app_manifest(Some(&existing), &incoming);
        let names: Vec<_> = merged["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|model| model["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, ["Local", "Core"]);
        assert_eq!(merged["dependsOn"], serde_json::json!(["base", "shared"]));
    }
}
