//! JSON Schema validation for the 27 artifact kinds and the change-set wire shape.
use super::locale::normalize_locale;
use super::types::SchemaDiagnostic;
use super::validate::version_diagnostics;
use jsonschema::{ValidationError, error::ValidationErrorKind};
use serde_json::Value;
use std::sync::OnceLock;

const SCHEMA_DOC: &str = include_str!("../../tests/parity/reference/inputs/EMU-schema.json");

/// EMU-schema.json itself.
pub(crate) fn document() -> &'static Value {
    static DOCUMENT: OnceLock<Value> = OnceLock::new();
    DOCUMENT.get_or_init(|| serde_json::from_str(SCHEMA_DOC).expect("EMU-schema.json"))
}

struct Validators {
    artifact: jsonschema::Validator,
    change_set: jsonschema::Validator,
}

fn validators() -> &'static Validators {
    static VALIDATORS: OnceLock<Validators> = OnceLock::new();
    VALIDATORS.get_or_init(|| {
        let doc = document();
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

/// The longest message of one explained error.
const MESSAGE_CHARS: usize = 200;

/// Change-set errors for a model to act on: inside an `anyOf` only the errors of the branch the
/// value meant, chosen by its `kind`, `op` or `type`. Messages never repeat the value.
pub(crate) fn explain_change_set(value: &Value) -> Vec<SchemaDiagnostic> {
    let mut out = Vec::new();
    for error in validators().change_set.iter_errors(value) {
        explain(&error, &mut out);
    }
    out
}

fn is_tag(error: &ValidationError<'_>) -> bool {
    let path = error.instance_path().to_string();
    matches!(error.kind(), ValidationErrorKind::Constant { .. })
        && ["/kind", "/op", "/type"]
            .iter()
            .any(|tag| path.ends_with(tag))
}

fn explain(error: &ValidationError<'_>, out: &mut Vec<SchemaDiagnostic>) {
    let branches = match error.kind() {
        ValidationErrorKind::AnyOf { context } | ValidationErrorKind::OneOfNotValid { context } => {
            context
        }
        kind => {
            let message = match kind {
                ValidationErrorKind::Constant { expected_value } => {
                    format!("must be {expected_value}")
                }
                _ => error.masked().to_string(),
            };
            return push(
                out,
                error.instance_path().to_string(),
                kind.keyword(),
                message,
            );
        }
    };
    let score = |branch: &[ValidationError<'_>]| {
        (
            branch.iter().filter(|error| is_tag(error)).count(),
            branch.len(),
        )
    };
    let Some(best) = branches.iter().min_by_key(|branch| score(branch)) else {
        return;
    };
    // No branch fits the tag, or the value is none of a list of constants: name the choices.
    let constants =
        |error: &ValidationError<'_>| matches!(error.kind(), ValidationErrorKind::Constant { .. });
    let listed = branches.iter().all(|branch| {
        branch.len() == 1
            && constants(&branch[0])
            && branch[0].instance_path() == error.instance_path()
    });
    if listed || score(best).0 > 0 {
        let choices: Vec<&ValidationError<'_>> = branches
            .iter()
            .filter_map(|branch| {
                branch.iter().find(|item| {
                    if listed {
                        constants(item)
                    } else {
                        is_tag(item)
                    }
                })
            })
            .collect();
        let values: Vec<String> = choices
            .iter()
            .filter_map(|item| match item.kind() {
                ValidationErrorKind::Constant { expected_value } => {
                    Some(expected_value.to_string())
                }
                _ => None,
            })
            .collect();
        if let Some(first) = choices.first() {
            let message = format!("must be one of {}", values.join(", "));
            return push(out, first.instance_path().to_string(), "const", message);
        }
    }
    for item in best {
        explain(item, out);
    }
}

fn push(out: &mut Vec<SchemaDiagnostic>, path: String, code: &str, message: String) {
    let item = SchemaDiagnostic {
        path: if path.is_empty() { "/".into() } else { path },
        code: code.to_string(),
        message: message.chars().take(MESSAGE_CHARS).collect(),
    };
    if !out.contains(&item) {
        out.push(item);
    }
}

/// Validate one artifact against EMU-schema.json plus Emu field rules.
pub fn validate_artifact(value: &Value) -> Vec<SchemaDiagnostic> {
    let mut issues = diagnostics(&validators().artifact, value);
    if !issues.is_empty() {
        return issues;
    }
    let kind = value.get("kind").and_then(Value::as_str).unwrap_or("");
    if kind == "app" {
        issues.extend(version_diagnostics(value));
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
            if let Some(decimals) = field.get("decimals") {
                // The schema lets 2.0 pass as an integer; the metadata takes whole numbers only.
                let message = if field_type != "real" {
                    Some("decimals is supported only on real fields")
                } else if !decimals.is_u64() {
                    Some("decimals must be a whole number")
                } else {
                    None
                };
                if let Some(message) = message {
                    issues.push(SchemaDiagnostic {
                        path: format!("/fields/{index}/decimals"),
                        code: "field_rules".into(),
                        message: message.into(),
                    });
                }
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
    if kind == "tableExtension"
        && let Some(overrides) = value.get("fieldOverrides").and_then(Value::as_array)
    {
        for (index, item) in overrides.iter().enumerate() {
            if item.get("decimals").is_some_and(|value| !value.is_u64()) {
                issues.push(SchemaDiagnostic {
                    path: format!("/fieldOverrides/{index}/decimals"),
                    code: "field_rules".into(),
                    message: "decimals must be a whole number".into(),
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
