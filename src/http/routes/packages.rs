//! Metadata package export/import and vendor licence administration.
use crate::access::{AppGrant, Decision, DesignChange, Policy};
use crate::auth::Caller;
use crate::http::error::{ApiError, ApiResult};
use crate::http::limits::METADATA_PACKAGE;
use crate::http::state::AppState;
use crate::meta::{
    self, ArtifactId, MetaStore, Registry, is_security_kind, metadata_revision, owner_only_diff,
    preview_change_set,
};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

const PACKAGE_BODY: usize = METADATA_PACKAGE + 64 * 1024;
const FRAMEWORK_VERSION: &str = "1.0.0";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/designer/packages/app/{app}/export", get(export_app))
        .route(
            "/api/designer/packages/model/{app}/{model}/export",
            get(export_model),
        )
        .route(
            "/api/designer/packages/models/{app}/export",
            post(export_models),
        )
        .route(
            "/api/designer/packages/import/preview",
            post(import_preview),
        )
        .route("/api/system/apps-models", get(apps_models))
        .route("/api/system/licenses/customer", put(set_customer))
        .route("/api/system/licenses/vendors", post(trust_vendor))
        .route("/api/system/licenses/import", post(import_license))
        .layer(DefaultBodyLimit::max(PACKAGE_BODY))
}

fn store(state: &AppState) -> Arc<MetaStore> {
    state.meta.clone()
}

fn load_registry(state: &AppState, db: &Connection) -> ApiResult<Arc<Registry>> {
    store(state)
        .ensure_loaded(db)
        .map_err(|errors| ApiError::invalid("metadata", errors[0].error.clone()))
}

fn grant_for(db: &Connection, account_id: i64, app: &str, owner: bool) -> AppGrant {
    if owner {
        return AppGrant {
            open: true,
            customize: true,
        };
    }
    db.query_row(
        "SELECT can_open, can_customize FROM FW_AppAccess WHERE account_id = ?1 AND app = ?2",
        rusqlite::params![account_id, app],
        |row| {
            Ok(AppGrant {
                open: row.get::<_, i64>(0)? == 1,
                customize: row.get::<_, i64>(1)? == 1,
            })
        },
    )
    .unwrap_or_default()
}

fn require_design(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    app: &str,
    executable: bool,
) -> ApiResult<()> {
    if app.is_empty() || app == "system" {
        return Err(ApiError::forbidden());
    }
    let policy = Policy {
        environment: state.instance.environment,
        owner: caller.is_owner,
        app,
        grant: grant_for(db, caller.account_id, app, caller.is_owner),
    };
    match policy.design(app, DesignChange::ConfirmedPackage, executable) {
        Decision::Deny => {
            let _ = db.execute(
                "INSERT INTO FW_Audit(account_id, app, operation, revision, outcome) VALUES(?1, ?2, 'metadata.package', (SELECT revision FROM FW_Revision WHERE id=1), 'denied')",
                rusqlite::params![caller.account_id, app],
            );
            Err(ApiError::forbidden())
        }
        Decision::Permit | Decision::AuditOwner => Ok(()),
    }
}

fn require_owner(caller: &Caller) -> ApiResult<()> {
    if caller.is_owner {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

fn secret_field(name: &str) -> bool {
    matches!(name, "passwordHash" | "password" | "tokenHash" | "token")
}

fn safe_artifact(artifact: &Value) -> Value {
    if artifact.get("kind").and_then(Value::as_str) != Some("table") {
        return artifact.clone();
    }
    let mut table = artifact.clone();
    if table
        .get("titleField")
        .and_then(Value::as_str)
        .is_some_and(secret_field)
    {
        table.as_object_mut().unwrap().remove("titleField");
    }
    if let Some(fields) = table.get_mut("fields").and_then(Value::as_array_mut) {
        fields.retain(|field| {
            !field
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(secret_field)
        });
    }
    table
}

fn exported_at() -> String {
    let ms = meta::license::now_ms();
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

fn pack_export(scope: Value, artifacts: Vec<Value>) -> ApiResult<(String, String, Vec<String>)> {
    let warnings = meta::license::duplicate_name_warnings(&artifacts);
    let safe: Vec<Value> = artifacts.iter().map(safe_artifact).collect();
    let unsigned = meta::package::unsigned_package(FRAMEWORK_VERSION, scope, safe, &exported_at());
    let packed = meta::package::pack(unsigned)
        .map_err(|error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "package", error))?;
    let checksum = meta::package::package_checksum(&packed);
    Ok((packed, checksum, warnings))
}

fn download(packed: String, filename: &str, warnings: &[String]) -> Response {
    let mut response = packed.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        "application/json; charset=utf-8".parse().unwrap(),
    );
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        format!("attachment; filename=\"{filename}\"")
            .parse()
            .unwrap(),
    );
    if !warnings.is_empty() {
        response.headers_mut().insert(
            "x-formalys-package-warning",
            warnings.join("; ").parse().unwrap(),
        );
    }
    response
}

async fn export_app(
    State(state): State<AppState>,
    caller: Caller,
    Path(app): Path<String>,
) -> ApiResult<Response> {
    let db_state = state.clone();
    state
        .db(move |db| {
            if app == "system" {
                return Err(ApiError::invalid("system", "System app cannot be exported"));
            }
            require_design(&db_state, db, &caller, &app, false)?;
            let stored = store(&db_state).load(db)?;
            let artifacts =
                meta::package::export_artifacts(&stored, &app, None).map_err(|error| {
                    if error.contains("file-based") {
                        ApiError::conflict("file_based", error)
                    } else {
                        ApiError::not_found()
                    }
                })?;
            if artifacts.is_empty() {
                return Err(ApiError::not_found());
            }
            let models = artifacts
                .iter()
                .find(|item| item.get("kind").and_then(Value::as_str) == Some("app"))
                .and_then(|item| item.get("models"))
                .cloned()
                .unwrap_or(json!([]));
            let (packed, checksum, warnings) =
                pack_export(json!({"type":"app","app": app}), artifacts)?;
            meta::license::record_package_audit(
                db,
                caller.account_id,
                "metadata.export",
                &app,
                &models.to_string(),
                &checksum,
                "success",
            );
            Ok(download(packed, &format!("{app}.emuapp.json"), &warnings))
        })
        .await
}

async fn export_model(
    State(state): State<AppState>,
    caller: Caller,
    Path((app, model)): Path<(String, String)>,
) -> ApiResult<Response> {
    let db_state = state.clone();
    state
        .db(move |db| {
            if app == "system" {
                return Err(ApiError::invalid(
                    "system",
                    "System models cannot be exported",
                ));
            }
            require_design(&db_state, db, &caller, &app, false)?;
            let stored = store(&db_state).load(db)?;
            let artifacts =
                meta::package::export_artifacts(&stored, &app, Some(&model)).map_err(|error| {
                    if error.contains("Unknown model") {
                        ApiError::not_found()
                    } else if error.contains("file-based") {
                        ApiError::conflict("file_based", error)
                    } else {
                        ApiError::invalid("package", error)
                    }
                })?;
            let (packed, checksum, warnings) = pack_export(
                json!({"type":"model","app": app, "model": model}),
                artifacts,
            )?;
            meta::license::record_package_audit(
                db,
                caller.account_id,
                "metadata.export",
                &app,
                &json!([model]).to_string(),
                &checksum,
                "success",
            );
            Ok(download(
                packed,
                &format!("{app}-{model}.emumodel.json"),
                &warnings,
            ))
        })
        .await
}

#[derive(Deserialize)]
struct ModelsExportBody {
    mode: Option<String>,
    models: Option<Vec<String>>,
}

async fn export_models(
    State(state): State<AppState>,
    caller: Caller,
    Path(app): Path<String>,
    Json(body): Json<ModelsExportBody>,
) -> ApiResult<Response> {
    let db_state = state.clone();
    state
        .db(move |db| {
            require_design(&db_state, db, &caller, &app, false)?;
            let stored = store(&db_state).load(db)?;
            let artifacts =
                meta::package::export_artifacts(&stored, &app, None).map_err(|error| {
                    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "package", error)
                })?;
            let Some(manifest) = artifacts
                .iter()
                .find(|item| item.get("kind").and_then(Value::as_str) == Some("app"))
            else {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "models",
                    "Select models to deploy",
                ));
            };
            let Some(selected) = body.models.filter(|models| !models.is_empty()) else {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "models",
                    "Select models to deploy",
                ));
            };
            let mode = body.mode.unwrap_or_default();
            if !matches!(mode.as_str(), "vendor" | "promotion") {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "mode",
                    "Select at least one model and a valid deployment mode",
                ));
            }
            let mut definitions = Vec::new();
            for name in &selected {
                let Some(model) = manifest
                    .get("models")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .find(|item| item.get("name").and_then(Value::as_str) == Some(name))
                else {
                    return Err(ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "models",
                        "Unknown model selection",
                    ));
                };
                definitions.push(model.clone());
            }
            let selected_set: std::collections::HashSet<_> = selected.iter().cloned().collect();
            let mut scoped = manifest.clone();
            scoped["models"] = Value::Array(definitions.clone());
            let mut package_artifacts = vec![scoped];
            package_artifacts.extend(artifacts.into_iter().filter(|artifact| {
                artifact.get("kind").and_then(Value::as_str) != Some("app")
                    && artifact
                        .get("model")
                        .and_then(Value::as_str)
                        .is_some_and(|model| selected_set.contains(model))
            }));
            let scope = json!({
                "type": "models",
                "app": app,
                "mode": mode,
                "models": definitions,
            });
            let unsigned = meta::package::unsigned_package(
                FRAMEWORK_VERSION,
                scope,
                package_artifacts.iter().map(safe_artifact).collect(),
                &exported_at(),
            );
            if let Err(error) = meta::package::model_package_operations(&unsigned, &[]) {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "package",
                    error,
                ));
            }
            let packed = meta::package::pack(unsigned).map_err(|error| {
                ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "package", error)
            })?;
            let checksum = meta::package::package_checksum(&packed);
            meta::license::record_package_audit(
                db,
                caller.account_id,
                "metadata.export",
                &app,
                &json!(selected).to_string(),
                &checksum,
                "success",
            );
            let warnings = meta::license::duplicate_name_warnings(&package_artifacts);
            let mut response = packed.into_response();
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                "application/json; charset=utf-8".parse().unwrap(),
            );
            if !warnings.is_empty() {
                response.headers_mut().insert(
                    "x-formalys-package-warning",
                    warnings.join("; ").parse().unwrap(),
                );
            }
            Ok(response)
        })
        .await
}

fn multipart_file(content_type: &str, body: &[u8]) -> Result<Vec<u8>, ApiError> {
    let Some(boundary) = content_type
        .split(';')
        .map(str::trim)
        .find_map(|part| part.strip_prefix("boundary="))
        .map(|value| value.trim_matches('"'))
    else {
        return Err(ApiError::invalid("package", "No package uploaded"));
    };
    let marker = format!("--{boundary}");
    let text = body;
    let mut start = 0;
    while let Some(rel) = find_from(text, marker.as_bytes(), start) {
        let after = rel + marker.len();
        if text.get(after..after + 2) == Some(b"--") {
            break;
        }
        let headers_start = if text.get(after..after + 2) == Some(b"\r\n") {
            after + 2
        } else {
            after
        };
        let Some(headers_end) = find_from(text, b"\r\n\r\n", headers_start) else {
            break;
        };
        let headers = String::from_utf8_lossy(&text[headers_start..headers_end]);
        let data_start = headers_end + 4;
        let Some(next) = find_from(text, format!("\r\n{marker}").as_bytes(), data_start) else {
            break;
        };
        if headers.contains("name=\"file\"") || headers.contains("name=file") {
            return Ok(text[data_start..next].to_vec());
        }
        start = next + 2;
    }
    Err(ApiError::invalid("package", "No package uploaded"))
}

fn find_from(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    haystack
        .get(start..)
        .and_then(|slice| {
            slice
                .windows(needle.len())
                .position(|window| window == needle)
        })
        .map(|index| start + index)
}

fn package_bytes(headers: &HeaderMap, body: &[u8]) -> Result<Vec<u8>, ApiError> {
    if body.len() > PACKAGE_BODY {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Package is too large (maximum 20 MB)",
        ));
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let bytes = if content_type.starts_with("multipart/form-data") {
        multipart_file(content_type, body)?
    } else if content_type.starts_with("application/json") || content_type.is_empty() {
        body.to_vec()
    } else {
        return Err(ApiError::invalid("package", "No package uploaded"));
    };
    if bytes.len() > METADATA_PACKAGE {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Package is too large (maximum 20 MB)",
        ));
    }
    if bytes.is_empty() {
        return Err(ApiError::invalid("package", "No package uploaded"));
    }
    Ok(bytes)
}

fn artifact_app(artifact: &Value) -> String {
    if artifact.get("kind").and_then(Value::as_str) == Some("app") {
        artifact
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    } else {
        artifact
            .get("app")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }
}

fn assert_placement(artifact: &Value) -> ApiResult<()> {
    if artifact.get("kind").and_then(Value::as_str) == Some("app") {
        return Ok(());
    }
    if artifact
        .get("app")
        .and_then(Value::as_str)
        .unwrap_or("")
        .is_empty()
        || artifact
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "placement",
            format!(
                "Artifact '{}' requires explicit app and model",
                artifact.get("name").and_then(Value::as_str).unwrap_or("")
            ),
        ));
    }
    Ok(())
}

fn mark_high_risk(preview: &mut meta::ChangeSetPreview) {
    for item in &mut preview.diff {
        if meta::is_executable_kind(&item.kind) || is_security_kind(&item.kind) {
            item.high_risk = Some(true);
        }
    }
}

async fn import_preview(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if body.len() > PACKAGE_BODY {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Package is too large (maximum 20 MB)",
        ));
    }
    let db_state = state.clone();
    state
        .db(move |db| {
            if !caller.is_owner {
                let stored = store(&db_state).load(db)?;
                let allowed = stored.iter().any(|artifact| {
                    require_design(&db_state, db, &caller, &artifact_app(artifact), false).is_ok()
                });
                if !allowed {
                    return Err(ApiError::forbidden());
                }
            }
            let bytes = package_bytes(&headers, &body)?;
            let pkg = meta::package::parse_package(&bytes).map_err(|error| {
                let status = if error.contains("too large") {
                    StatusCode::PAYLOAD_TOO_LARGE
                } else if error.contains("not valid JSON") {
                    StatusCode::BAD_REQUEST
                } else {
                    StatusCode::UNPROCESSABLE_ENTITY
                };
                ApiError::new(status, "package", error)
            })?;
            let app = pkg
                .pointer("/scope/app")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if app == "system" {
                return Err(ApiError::invalid(
                    "system",
                    "System metadata cannot be imported",
                ));
            }
            require_design(&db_state, db, &caller, &app, false)?;
            if pkg.get("license").is_some()
                || pkg.get("licenses").is_some()
                || pkg.get("installationId").is_some()
            {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "license",
                    "Packages cannot transfer licences or installation identity",
                ));
            }
            let stored = store(&db_state).load(db)?;
            let registry = load_registry(&db_state, db)?;
            let scope_type = pkg
                .pointer("/scope/type")
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut operations = Vec::new();
            if scope_type == "models" {
                operations = meta::package::model_package_operations(&pkg, &stored).map_err(
                    |error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "package", error),
                )?;
                for operation in &operations {
                    if operation.get("op").and_then(Value::as_str) == Some("upsert")
                        && let Some(artifact) = operation.get("artifact")
                    {
                        assert_placement(artifact)?;
                        let diagnostics = meta::validate_artifact(artifact);
                        if !diagnostics.is_empty() {
                            return Err(ApiError::new(
                                StatusCode::UNPROCESSABLE_ENTITY,
                                "artifact",
                                format!(
                                    "Invalid artifact '{}'",
                                    artifact.get("name").and_then(Value::as_str).unwrap_or("")
                                ),
                            ));
                        }
                    }
                }
            } else {
                let mut incoming_ids = std::collections::HashSet::new();
                for raw in pkg["artifacts"].as_array().into_iter().flatten() {
                    let artifact = if raw.get("kind").and_then(Value::as_str) == Some("app") {
                        let existing = stored.iter().find(|item| {
                            item.get("kind").and_then(Value::as_str) == Some("app")
                                && item.get("name") == raw.get("name")
                        });
                        meta::package::merge_app_manifest(existing, raw)
                    } else {
                        raw.clone()
                    };
                    assert_placement(&artifact)?;
                    let Some(id) = ArtifactId::of(&artifact) else {
                        return Err(ApiError::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "artifact",
                            "Invalid metadata package",
                        ));
                    };
                    if !incoming_ids.insert(id.key()) {
                        return Err(ApiError::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "duplicate",
                            format!("Duplicate artifact '{}' in package", id.name),
                        ));
                    }
                    let diagnostics = meta::validate_artifact(&artifact);
                    if !diagnostics.is_empty() {
                        return Err(ApiError::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "artifact",
                            format!("Invalid artifact '{}'", id.name),
                        ));
                    }
                    if artifact.get("kind").and_then(Value::as_str) == Some("app") {
                        if artifact.get("name").and_then(Value::as_str) != Some(app.as_str()) {
                            return Err(ApiError::new(
                                StatusCode::UNPROCESSABLE_ENTITY,
                                "scope",
                                "App manifest does not match package scope",
                            ));
                        }
                        if stored.iter().all(|item| {
                            item.get("kind").and_then(Value::as_str) != Some("app")
                                || item.get("name").and_then(Value::as_str) != Some(app.as_str())
                        }) && !caller.is_owner
                        {
                            return Err(ApiError::forbidden());
                        }
                    } else if artifact_app(&artifact) != app {
                        return Err(ApiError::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "scope",
                            format!("Artifact '{}' is outside package app scope", id.name),
                        ));
                    } else if scope_type == "model"
                        && artifact.get("model") != pkg.pointer("/scope/model")
                    {
                        return Err(ApiError::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "scope",
                            format!("Artifact '{}' is outside package model scope", id.name),
                        ));
                    }
                    operations.push(json!({
                        "op": "upsert",
                        "kind": artifact.get("kind"),
                        "name": artifact.get("name"),
                        "artifact": artifact,
                    }));
                }
            }
            let change_set = json!({
                "version": 1,
                "baseRevision": metadata_revision(&stored),
                "source": "package",
                "description": format!(
                    "Import {scope_type} package {app}{}",
                    if scope_type == "model" {
                        format!("/{}", pkg.pointer("/scope/model").and_then(Value::as_str).unwrap_or(""))
                    } else {
                        String::new()
                    }
                ),
                "operations": operations,
            });
            let mut preview = preview_change_set(&stored, &change_set, true);
            mark_high_risk(&mut preview);
            if owner_only_diff(&stored, &preview.candidate_artifacts) && !caller.is_owner {
                meta::license::record_package_audit(
                    db,
                    caller.account_id,
                    "metadata.import",
                    &app,
                    "",
                    "",
                    "denied",
                );
                return Err(ApiError::forbidden());
            }
            if !preview.valid {
                return Ok((
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(serde_json::to_value(&preview).unwrap()),
                ));
            }
            let checksum = meta::package::package_checksum(
                std::str::from_utf8(&bytes).unwrap_or(""),
            );
            let models = pkg
                .pointer("/scope/models")
                .cloned()
                .or_else(|| pkg.pointer("/scope/model").cloned())
                .unwrap_or(json!([]));
            meta::license::record_package_audit(
                db,
                caller.account_id,
                "metadata.import.preview",
                &app,
                &models.to_string(),
                &checksum,
                "success",
            );
            let (preview_id, expires_at) = store(&db_state).remember_preview(
                caller.account_id,
                change_set,
                preview.clone(),
            );
            let mut value = serde_json::to_value(&preview).unwrap();
            value["previewId"] = json!(preview_id);
            value["expiresAt"] = json!(expires_at);
            value["package"] = json!({
                "scope": pkg.get("scope"),
                "frameworkVersion": pkg.get("frameworkVersion"),
                "exportedAt": pkg.get("exportedAt"),
                "artifactCount": pkg.get("artifacts").and_then(Value::as_array).map(Vec::len).unwrap_or(0),
            });
            let preserved = if scope_type == "models" {
                stored
                    .iter()
                    .find(|item| {
                        item.get("kind").and_then(Value::as_str) == Some("app")
                            && item.get("name").and_then(Value::as_str) == Some(app.as_str())
                    })
                    .and_then(|item| item.get("models"))
                    .and_then(Value::as_array)
                    .map(|models| {
                        models
                            .iter()
                            .filter(|model| {
                                let name = model.get("name").and_then(Value::as_str);
                                !pkg.pointer("/scope/models")
                                    .and_then(Value::as_array)
                                    .into_iter()
                                    .flatten()
                                    .any(|selected| selected.get("name").and_then(Value::as_str) == name)
                            })
                            .cloned()
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            value["preservedModels"] = json!(preserved);
            let license_risks: Vec<Value> = registry
                .app(&app)
                .map(|manifest| {
                    manifest
                        .models
                        .iter()
                        .flatten()
                        .map(|model| {
                            let status = meta::license::status(
                                db,
                                &app,
                                model,
                                meta::license::now_ms(),
                            );
                            json!({
                                "model": model.name,
                                "license": status.to_json(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            value["licenseStatus"] = json!(license_risks);
            value["warnings"] = json!(preview.warnings);
            Ok((StatusCode::OK, Json(value)))
        })
        .await
}

async fn apps_models(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            require_owner(&caller)?;
            let registry = load_registry(&db_state, db)?;
            let stored = store(&db_state).load(db)?;
            let identity = meta::license::identity(db)
                .map_err(|error| ApiError::invalid("license", error.message))?;
            let vendors = meta::license::vendors(db)
                .map_err(|error| ApiError::invalid("license", error.message))?;
            let audit = meta::license::license_audit(db)
                .map_err(|error| ApiError::invalid("license", error.message))?;
            let blocked = meta::blocked_apps(db, &registry.loaded_apps(), meta::license::now_ms());
            let mut history_stmt = db.prepare(
                "SELECT id, recorded_at, account_id, description, change_set_json FROM FW_ChangeSetAudit ORDER BY id DESC LIMIT 100",
            )?;
            let history_rows = history_stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?;
            let mut history = Vec::new();
            for row in history_rows {
                history.push(row?);
            }
            let apps: Vec<Value> = registry
                .loaded_apps()
                .into_iter()
                .map(|manifest| {
                    let mut value = serde_json::to_value(&manifest).unwrap();
                    value["readOnlyReasons"] =
                        json!(blocked.get(&manifest.name).cloned().unwrap_or_default());
                    value["history"] = json!(
                        history
                            .iter()
                            .filter(|(_, _, _, _, change_set)| {
                                serde_json::from_str::<Value>(change_set)
                                    .ok()
                                    .and_then(|cs| cs.get("operations").cloned())
                                    .and_then(|ops| ops.as_array().cloned())
                                    .is_some_and(|ops| {
                                        ops.iter().any(|op| {
                                            op.pointer("/artifact/app").and_then(Value::as_str)
                                                == Some(manifest.name.as_str())
                                                || (op.get("kind").and_then(Value::as_str)
                                                    == Some("app")
                                                    && op.get("name").and_then(Value::as_str)
                                                        == Some(manifest.name.as_str()))
                                        })
                                    })
                            })
                            .map(|(id, created, actor, description, _)| {
                                json!({
                                    "id": id,
                                    "createdAt": created,
                                    "actor": actor,
                                    "description": description,
                                })
                            })
                            .collect::<Vec<_>>()
                    );
                    let source = if stored.iter().any(|artifact| {
                        artifact.get("kind").and_then(Value::as_str) == Some("app")
                            && artifact.get("name").and_then(Value::as_str)
                                == Some(manifest.name.as_str())
                    }) {
                        "designer"
                    } else {
                        "file"
                    };
                    value["models"] = json!(
                        manifest
                            .models
                            .iter()
                            .flatten()
                            .map(|model| {
                                let artifacts: Vec<Value> = stored
                                    .iter()
                                    .filter(|artifact| {
                                        artifact.get("kind").and_then(Value::as_str) != Some("app")
                                            && artifact.get("app").and_then(Value::as_str)
                                                == Some(manifest.name.as_str())
                                            && artifact.get("model").and_then(Value::as_str)
                                                == Some(model.name.as_str())
                                    })
                                    .cloned()
                                    .collect();
                                let mut revision_input = vec![serde_json::to_value(model).unwrap()];
                                revision_input.extend(artifacts);
                                json!({
                                    "name": model.name,
                                    "label": model.label,
                                    "layer": model.layer,
                                    "license": model.license,
                                    "source": source,
                                    "revision": metadata_revision(&revision_input),
                                    "licenseStatus": meta::license::status(
                                        db,
                                        &manifest.name,
                                        model,
                                        meta::license::now_ms()
                                    )
                                    .to_json(),
                                })
                            })
                            .collect::<Vec<_>>()
                    );
                    value
                })
                .collect();
            Ok(Json(json!({
                "identity": identity,
                "vendors": vendors,
                "audit": audit,
                "apps": apps,
            })))
        })
        .await
}

#[derive(Deserialize)]
struct CustomerBody {
    customer: Option<String>,
}

async fn set_customer(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<CustomerBody>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            require_owner(&caller)?;
            meta::license::set_customer(db, body.customer.as_deref().unwrap_or(""), &caller.email)
                .map_err(|error| {
                    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "license", error.message)
                })?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

#[derive(Deserialize)]
struct VendorBody {
    vendor: Option<String>,
    #[serde(rename = "publicKey")]
    public_key: Option<String>,
}

async fn trust_vendor(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<VendorBody>,
) -> ApiResult<Json<Value>> {
    state
        .db(move |db| {
            require_owner(&caller)?;
            meta::license::trust(
                db,
                body.vendor.as_deref().unwrap_or(""),
                body.public_key.as_deref().unwrap_or(""),
                &caller.email,
            )
            .map_err(|error| {
                ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "license", error.message)
            })?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}

async fn import_license(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            require_owner(&caller)?;
            let registry = load_registry(&db_state, db)?;
            meta::license::install(
                db,
                &body,
                &caller.email,
                &registry.loaded_apps(),
                meta::license::now_ms(),
            )
            .map_err(|error| {
                ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "license", error.message)
            })?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}
