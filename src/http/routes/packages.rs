//! Metadata package export/import and vendor licence administration.
use super::designer::{
    Drafted, Seen, draft_preview, keep_preview, load_registry, may_change, refusal, saw, settle,
    signed_in_now, store,
};
use crate::access::DesignChange;
use crate::auth::recheck::{Need, write_tx};
use crate::auth::{Caller, SessionBinding};
use crate::http::error::{ApiError, ApiResult};
use crate::http::limits::METADATA_PACKAGE;
use crate::http::state::AppState;
use crate::js::check::ScriptChecks;
use crate::meta::license::LicenseError;
use crate::meta::{self, AppModel, ArtifactId, PackageOrigin, metadata_revision};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};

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

/// Whether the caller may move this app's metadata in packages. A package is
/// read or confirmed by a person, so UAT and PROD allow it. A missing app and
/// one the caller cannot customize get the same refusal.
fn require_package(state: &AppState, db: &Connection, caller: &Caller, app: &str) -> ApiResult<()> {
    let change = DesignChange::ConfirmedPackage;
    if may_change(state, db, caller, app, false, change) {
        Ok(())
    } else {
        Err(refusal(db, caller, Some(app).filter(|app| !app.is_empty())))
    }
}

fn require_owner(caller: &Caller) -> ApiResult<()> {
    if caller.is_owner {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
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
    let unsigned =
        meta::package::unsigned_package(FRAMEWORK_VERSION, scope, artifacts, &exported_at());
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
    if !warnings.is_empty()
        && let Ok(value) = HeaderValue::from_bytes(warnings.join("; ").as_bytes())
    {
        response
            .headers_mut()
            .insert("x-formalys-package-warning", value);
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
            require_package(&db_state, db, &caller, &app)?;
            let stored = store(&db_state).load(db)?;
            let artifacts = meta::package::export_artifacts(&stored, &app, None)
                .map_err(|_| ApiError::not_found())?;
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
            require_package(&db_state, db, &caller, &app)?;
            let stored = store(&db_state).load(db)?;
            let artifacts = meta::package::export_artifacts(&stored, &app, Some(&model))
                .map_err(|_| ApiError::not_found())?;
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
            require_package(&db_state, db, &caller, &app)?;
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
                package_artifacts.clone(),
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
            Ok(download(
                packed,
                &format!("{app}-{mode}.emumodels.json"),
                &warnings,
            ))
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
            "Package is too large (maximum 50 MB)",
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
            "Package is too large (maximum 50 MB)",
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

async fn import_preview(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if body.len() > PACKAGE_BODY {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Package is too large (maximum 50 MB)",
        ));
    }
    let db_state = state.clone();
    let who = caller.clone();
    let keep_state = state.clone();
    state
        .beside(move |db| {
            let caller = who;
            let mut seen = Seen::default();
            let uploaded = (|| {
            if !caller.is_owner
                && !crate::access::has_any_customize(db, caller.account_id, false)
            {
                return Err(refusal(db, &caller, None));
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
            require_package(&db_state, db, &caller, &app)?;
            // A version that a package brings is checked, whatever is stored.
            for artifact in pkg["artifacts"].as_array().into_iter().flatten() {
                if artifact["kind"] == "app" && artifact["name"] == app.as_str() {
                    let diagnostics = meta::version_diagnostics(artifact);
                    if !diagnostics.is_empty() {
                        return Err(invalid_artifact(&app, &diagnostics));
                    }
                }
            }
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
            // One reading of the workspace for the merge and the preview.
            let workspace = meta::read_workspace(db)?;
            seen = saw(&db_state, db, &caller, workspace.stamp)?;
            let stored = &workspace.artifacts;
            let scope_type = pkg
                .pointer("/scope/type")
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut operations = Vec::new();
            if scope_type == "models" {
                operations = meta::package::model_package_operations(&pkg, stored).map_err(
                    |error| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "package", error),
                )?;
                for operation in &operations {
                    if operation.get("op").and_then(Value::as_str) == Some("upsert")
                        && let Some(artifact) = operation.get("artifact")
                    {
                        assert_placement(artifact)?;
                        let mut diagnostics = meta::validate_artifact(artifact);
                        meta::forgive_stored_versions(&mut diagnostics, artifact, stored);
                        if !diagnostics.is_empty() {
                            let name = artifact.get("name").and_then(Value::as_str);
                            return Err(invalid_artifact(name.unwrap_or(""), &diagnostics));
                        }
                    }
                }
            } else {
                let mut incoming_ids = std::collections::HashSet::new();
                for raw in pkg["artifacts"].as_array().into_iter().flatten() {
                    // Before any merge: another app's stored manifest must not
                    // shape the answer.
                    if raw.get("kind").and_then(Value::as_str) == Some("app")
                        && raw.get("name").and_then(Value::as_str) != Some(app.as_str())
                    {
                        return Err(ApiError::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "scope",
                            "App manifest does not match package scope",
                        ));
                    }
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
                    let mut diagnostics = meta::validate_artifact(&artifact);
                    meta::forgive_stored_versions(&mut diagnostics, &artifact, stored);
                    if !diagnostics.is_empty() {
                        return Err(invalid_artifact(&id.name, &diagnostics));
                    }
                    if artifact.get("kind").and_then(Value::as_str) == Some("app") {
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
            let versions = package_versions(&pkg, stored, &operations, &app);
            let change_set = json!({
                "version": 1,
                "baseRevision": "",
                "source": "designer",
                "description": format!(
                    "Import {scope_type} package {app}{}",
                    pkg.pointer("/scope/model")
                        .and_then(Value::as_str)
                        .map(|model| format!("/{model}"))
                        .unwrap_or_default()
                ),
                "operations": operations,
            });
            let models = pkg
                .pointer("/scope/models")
                .or_else(|| pkg.pointer("/scope/model"))
                .cloned()
                .unwrap_or(json!([]))
                .to_string();
            let checksum =
                meta::package::package_checksum(std::str::from_utf8(&bytes).unwrap_or(""));
            let origin = PackageOrigin {
                app: app.clone(),
                models: models.clone(),
                checksum: checksum.clone(),
            };
            let mut checks = ScriptChecks::unlocked(&db_state.instance.state_dir);
            let drafted = draft_preview(
                &db_state,
                db,
                &caller,
                change_set,
                workspace,
                Some(origin.clone()),
                &mut checks,
            )?;
            Ok(Uploaded {
                drafted,
                origin,
                summary: json!({
                    "scope": pkg.get("scope"),
                    "frameworkVersion": pkg.get("frameworkVersion"),
                    "exportedAt": pkg.get("exportedAt"),
                    "artifactCount": pkg.get("artifacts").and_then(Value::as_array).map(Vec::len).unwrap_or(0),
                    "versions": versions,
                }),
                replaced: pkg.pointer("/scope/models").cloned(),
                scope_type: scope_type.to_string(),
            })
            })();
            Ok((seen, uploaded))
        }, move |db, (seen, uploaded)| {
            let db_state = keep_state;
            let session = session.as_ref().map(|value| &value.0);
            let drafted = settle(&db_state, db, &caller, session, seen, uploaded)?;
            let Uploaded {
                drafted,
                origin,
                summary,
                replaced,
                scope_type,
            } = drafted;
            let app = origin.app.as_str();
            signed_in_now(db, &caller, session)?;
            require_package(&db_state, db, &caller, app)?;
            let (status, Json(mut value), stored) =
                keep_preview(&db_state, db, &caller, session, drafted)?;
            meta::license::record_package_audit(
                db,
                caller.account_id,
                "metadata.import.preview",
                app,
                &origin.models,
                &origin.checksum,
                if status == StatusCode::OK {
                    "success"
                } else {
                    "failed"
                },
            );
            if status != StatusCode::OK {
                return Ok((status, Json(value)));
            }
            value["package"] = summary;
            let manifest = stored.iter().find(|item| {
                item.get("kind").and_then(Value::as_str) == Some("app")
                    && item.get("name").and_then(Value::as_str) == Some(app)
            });
            let listed = |from: Option<&Value>| -> Vec<Value> {
                from.and_then(Value::as_array).cloned().unwrap_or_default()
            };
            let local = listed(manifest.and_then(|item| item.get("models")));
            let replaced = listed(replaced.as_ref());
            let preserved: Vec<&Value> = local
                .iter()
                .filter(|model| {
                    scope_type == "models"
                        && !replaced
                            .iter()
                            .any(|item| item.get("name") == model.get("name"))
                })
                .collect();
            value["preservedModels"] = json!(preserved);
            // Licence state of the app's installed models. It blocks writes to
            // data, never the import.
            let license_status: Vec<Value> = local
                .iter()
                .filter_map(|model| serde_json::from_value::<AppModel>(model.clone()).ok())
                .map(|model| {
                    let status = meta::license::status(db, app, &model, meta::license::now_ms());
                    json!({ "model": model.name, "license": status.to_json() })
                })
                .collect();
            value["licenseStatus"] = json!(license_status);
            Ok((status, Json(value)))
        })
        .await
}

fn invalid_artifact(name: &str, diagnostics: &[meta::SchemaDiagnostic]) -> ApiError {
    let mut message = format!("Invalid artifact '{name}'");
    // A version is typed by a person, so the rule is told.
    if let Some(item) = diagnostics
        .iter()
        .find(|item| item.code == "invalid_version")
    {
        message = format!("{message}: {}", item.message);
    }
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "artifact", message)
}

/// The installed and incoming version of each model in the package. Only for a
/// caller who may move this app.
fn package_versions(pkg: &Value, stored: &[Value], operations: &[Value], app: &str) -> Vec<Value> {
    let is_app = |item: &&Value| item["kind"] == "app" && item["name"] == app;
    let Some(brought) = pkg["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(is_app)
    else {
        return Vec::new();
    };
    let Some(next) = operations.iter().map(|op| &op["artifact"]).find(is_app) else {
        return Vec::new();
    };
    let mut versions = meta::package::model_versions(stored.iter().find(is_app), next);
    versions.retain(|item| {
        brought["models"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|model| model["name"] == item["model"])
    });
    versions
}

/// A package that was read and previewed, and not yet remembered.
struct Uploaded {
    drafted: Drafted,
    origin: PackageOrigin,
    summary: Value,
    replaced: Option<Value>,
    scope_type: String,
}

async fn apps_models(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            require_owner(&caller)?;
            db.execute(
                "INSERT INTO FW_Audit(account_id, operation, revision, outcome) VALUES(?1, 'license.read', (SELECT revision FROM FW_Revision WHERE id=1), 'success')",
                [caller.account_id],
            )?;
            let registry = load_registry(&db_state, db, &caller)?;
            let stored = store(&db_state).load(db)?;
            let identity = meta::license::identity(db)
                .map_err(|error| ApiError::invalid("license", error.message))?;
            let vendors = meta::license::vendors(db)
                .map_err(|error| ApiError::invalid("license", error.message))?;
            let audit = meta::license::license_audit(db)
                .map_err(|error| ApiError::invalid("license", error.message))?;
            let blocked = meta::blocked_apps(db, &registry.loaded_apps(), meta::license::now_ms());
            let mut history_stmt = db.prepare(
                "SELECT c.id, datetime(c.recorded_at, 'unixepoch'), coalesce(a.email, ''), c.description, c.change_set_json
                 FROM FW_ChangeSetAudit c LEFT JOIN FW_Account a ON a.id = c.account_id
                 ORDER BY c.id DESC LIMIT 100",
            )?;
            let history_rows = history_stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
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
                    // The app's version is that of its base: the lowest layer, and
                    // the first of the manifest among equals.
                    value["version"] = json!(
                        manifest
                            .models
                            .iter()
                            .flatten()
                            .min_by_key(|model| model.layer.index())
                            .and_then(|model| model.version.as_ref())
                    );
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
                                            op.pointer("/artifact/app")
                                                .or_else(|| op.get("app"))
                                                .and_then(Value::as_str)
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
                                    "version": model.version,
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

/// One licence administration write. The owner is read again inside the
/// transaction, and a refused licence still leaves its audit row.
async fn license_write(
    state: AppState,
    caller: Caller,
    write: impl FnOnce(&AppState, &Connection, &Caller) -> ApiResult<Result<(), LicenseError>>
    + Send
    + 'static,
) -> ApiResult<Json<Value>> {
    require_owner(&caller)?;
    let db_state = state.clone();
    state
        .db(move |db| {
            let need = Need {
                account_id: caller.account_id,
                owner: true,
                session: None,
            };
            let tx = write_tx(&db_state.instance.state_dir, "license", db, need)?;
            let result = write(&db_state, &tx, &caller)?;
            tx.commit()?;
            result.map_err(|error| {
                ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "license", error.message)
            })?;
            Ok(Json(json!({ "ok": true })))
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
    license_write(state, caller, move |_, db, caller| {
        Ok(meta::license::set_customer(
            db,
            body.customer.as_deref().unwrap_or(""),
            &caller.email,
        ))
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
    license_write(state, caller, move |_, db, caller| {
        Ok(meta::license::trust(
            db,
            body.vendor.as_deref().unwrap_or(""),
            body.public_key.as_deref().unwrap_or(""),
            &caller.email,
        ))
    })
    .await
}

async fn import_license(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    license_write(state, caller, move |state, db, caller| {
        let registry = load_registry(state, db, caller)?;
        Ok(meta::license::install(
            db,
            &body,
            &caller.email,
            &registry.loaded_apps(),
            meta::license::now_ms(),
        ))
    })
    .await
}
