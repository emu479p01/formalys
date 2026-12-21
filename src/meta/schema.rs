//! JSON Schema validation for the 27 artifact kinds and the change-set wire shape.
use super::locale::normalize_locale;
use super::types::SchemaDiagnostic;
use serde_json::Value;
use std::sync::OnceLock;

const SCHEMA_DOC: &str = include_str!("../../tests/parity/reference/inputs/EMU-schema.json");

struct Validators {
    artifact: jsonschema::Validator,
    change_set: jsonschema::Validator,
}

fn validators() -> &'static Validators {
    static VALIDATORS: OnceLock<Validators> = OnceLock::new();
    VALIDATORS.get_or_init(|| {
        let doc: Value = serde_json::from_str(SCHEMA_DOC).expect("EMU-schema.json");
        Validators {
            artifact: jsonschema::draft7::new(&doc["metadataArtifactSchema"])
                .expect("artifact schema"),
            change_set: jsonschema::draft7::new(&doc["metadataChangeSetSchema"])
                .expect("change-set schema"),
        }
    })
}

fn diagnostics(validator: &jsonschema::Validator, value: &Value) -> Vec<SchemaDiagnostic> {
    validator
        .iter_errors(value)
        .map(|error| SchemaDiagnostic {
            path: {
                let path = error.instance_path().to_string();
                if path.is_empty() { "/".into() } else { path }
            },
            code: error.kind().keyword().to_string(),
            message: error.to_string(),
        })
        .collect()
}

/// Validate one artifact against EMU-schema.json plus Emu field rules.
pub fn validate_artifact(value: &Value) -> Vec<SchemaDiagnostic> {
    let mut issues = diagnostics(&validators().artifact, value);
    if !issues.is_empty() {
        return issues;
    }
    let kind = value.get("kind").and_then(Value::as_str).unwrap_or("");
    if kind == "app" {
        if let Some(models) = value.get("models").and_then(Value::as_array) {
            for model in models {
                if model.get("license").is_some()
                    && model.get("layer").and_then(Value::as_str) != Some("ISV")
                {
                    issues.push(SchemaDiagnostic {
                        path: "/models".into(),
                        code: "license_layer".into(),
                        message: "Only ISV models may require a license".into(),
                    });
                }
            }
        }
        if let Some(locale) = value.get("defaultLocale").and_then(Value::as_str)
            && let Err(message) = normalize_locale(locale, "defaultLocale")
        {
            issues.push(SchemaDiagnostic {
                path: "/defaultLocale".into(),
                code: "invalid_locale".into(),
                message,
            });
        }
    }
    if kind == "translation" {
        let locale = value.get("locale").and_then(Value::as_str).unwrap_or("");
        if let Err(message) = normalize_locale(locale, "locale") {
            issues.push(SchemaDiagnostic {
                path: "/locale".into(),
                code: "invalid_locale".into(),
                message,
            });
        }
    }
    if (kind == "table" || kind == "tableExtension")
        && let Some(fields) = value.get("fields").and_then(Value::as_array)
    {
        for (index, field) in fields.iter().enumerate() {
            let name = field.get("name").and_then(Value::as_str).unwrap_or("");
            let field_type = field.get("type").and_then(Value::as_str).unwrap_or("");
            if field_type == "enum" && field.get("mandatory") == Some(&Value::Bool(true)) {
                issues.push(SchemaDiagnostic {
                    path: format!("/fields/{index}/mandatory"),
                    code: "enum_optional".into(),
                    message: format!("Enum field '{name}' must be optional"),
                });
            }
            if field.get("readOnly") == Some(&Value::Bool(true))
                && field.get("mandatory") == Some(&Value::Bool(true))
            {
                issues.push(SchemaDiagnostic {
                    path: format!("/fields/{index}/mandatory"),
                    code: "readonly_optional".into(),
                    message: format!("Read-only field '{name}' cannot be required"),
                });
            }
            if field.get("multiline") == Some(&Value::Bool(true)) && field_type != "string" {
                issues.push(SchemaDiagnostic {
                    path: format!("/fields/{index}/multiline"),
                    code: "field_rules".into(),
                    message: "multiline is supported only on string fields".into(),
                });
            }
            if field.get("encrypted") == Some(&Value::Bool(true)) && field_type != "string" {
                issues.push(SchemaDiagnostic {
                    path: format!("/fields/{index}/encrypted"),
                    code: "field_rules".into(),
                    message: "encrypted is supported only on string fields".into(),
                });
            }
            if field.get("encrypted") == Some(&Value::Bool(true)) && field.get("default").is_some()
            {
                issues.push(SchemaDiagnostic {
                    path: format!("/fields/{index}/default"),
                    code: "field_rules".into(),
                    message: "encrypted fields cannot define a default".into(),
                });
            }
        }
    }
    issues
}

/// Validate the public change-set wire shape.
pub fn validate_change_set(value: &Value) -> Vec<SchemaDiagnostic> {
    diagnostics(&validators().change_set, value)
}
