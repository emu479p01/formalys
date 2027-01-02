//! Designer metadata routes. Package import/export and AI proposals belong to P9.
use crate::access::{AppGrant, Decision, DesignChange, Policy};
use crate::auth::recheck::{self, Need, seam};
use crate::auth::{Caller, SessionBinding};
use crate::http::error::{ApiError, ApiResult};
use crate::http::state::AppState;
use crate::js::check::{ScriptChecks, checked, pending};
use crate::js::worker::{OUT_OF_MEMORY, PublicationError, TOO_LARGE};
use crate::meta::{
    self, ArtifactId, MetaStore, PreviewError, Registry, is_executable_kind, is_security_kind,
    metadata_revision, owner_only_diff, preview_change_set_scoped, same_identity,
    translation_diagnostics, validate_artifact,
};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

pub(super) const DESIGNER_BODY: usize = 20 * 1024 * 1024;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/designer/artifacts",
            get(list_artifacts).post(create_artifact),
        )
        .route("/api/designer/catalog", get(catalog))
        .route(
            "/api/designer/customization/{kind}/{name}",
            get(customization),
        )
        .route("/api/designer/capabilities", get(capabilities))
        .route(
            "/api/designer/translations/diagnostics",
            get(translation_diag),
        )
        .route("/api/designer/reports/validate", post(validate_report))
        .route("/api/designer/snapshot", get(snapshot))
        .route(
            "/api/designer/change-sets/validate",
            post(validate_change_set),
        )
        .route("/api/designer/change-sets/apply", post(apply_change_set))
        .route("/api/designer/orphans", get(list_orphans))
        .route("/api/designer/orphans/{table}/purge", post(purge_orphan))
        .route(
            "/api/designer/artifacts/{kind}/{name}",
            put(upsert_artifact).delete(delete_artifact),
        )
        .route(
            "/api/designer/artifacts/model/{app}/{model}",
            put(put_model).delete(delete_model),
        )
        .route("/api/designer/reload", post(reload))
        .layer(DefaultBodyLimit::max(DESIGNER_BODY))
}

pub(super) fn store(state: &AppState) -> Arc<MetaStore> {
    crate::data::ensure_installed(&state.instance.state_dir);
    state.meta.clone()
}

/// Loads the registry for this caller. A non-owner never gets the stored
/// reason: it can name an app or artifact they cannot see.
pub(super) fn load_registry(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
) -> ApiResult<Arc<Registry>> {
    store(state).ensure_loaded(db).map_err(|errors| {
        let message = match errors.first() {
            Some(item) if caller.is_owner => item.error.clone(),
            Some(item) => {
                let own: Vec<Value> = store(state)
                    .load(db)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|artifact| may_design(state, db, caller, &artifact_app(artifact)))
                    .collect();
                masked_reason(item, &own)
            }
            None => "Invalid metadata".into(),
        };
        ApiError::invalid("metadata", message)
    })
}

fn grant_for(db: &Connection, account_id: i64, app: &str, owner: bool) -> AppGrant {
    crate::access::app_grant(db, account_id, app, owner)
}

fn require_designer(state: &AppState, db: &Connection, caller: &Caller) -> ApiResult<()> {
    require_designer_with(state, db, caller, DesignChange::Edit)
}

fn require_designer_read(state: &AppState, db: &Connection, caller: &Caller) -> ApiResult<()> {
    require_designer_with(state, db, caller, DesignChange::ConfirmedPackage)
}

fn require_designer_with(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    change: DesignChange,
) -> ApiResult<()> {
    if caller.is_owner {
        return Ok(());
    }
    let stored = store(state).load(db)?;
    let allowed = stored
        .iter()
        .any(|artifact| may_change(state, db, caller, &artifact_app(artifact), false, change));
    if allowed {
        Ok(())
    } else {
        Err(refusal(db, caller, None))
    }
}

fn require_design(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    app: &str,
    executable: bool,
) -> ApiResult<()> {
    require_design_change(state, db, caller, app, executable, DesignChange::Edit)
}

fn require_design_change(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    app: &str,
    executable: bool,
    change: DesignChange,
) -> ApiResult<()> {
    if may_change(state, db, caller, app, executable, change) {
        Ok(())
    } else {
        Err(refusal(db, caller, Some(app).filter(|app| !app.is_empty())))
    }
}

/// The rights a write needs, read again inside its transaction: the account,
/// the owner row, and the grant for every app the write changes.
pub(super) fn still_allowed(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    before: &[Value],
    after: &[Value],
    change: DesignChange,
) -> bool {
    if !crate::access::account_enabled(db, caller.account_id) {
        return false;
    }
    let owner = crate::auth::store::is_owner(db, caller.account_id).unwrap_or(false);
    if caller.is_owner {
        return owner;
    }
    let may = |artifact: &Value| {
        let app = artifact_app(artifact);
        may_change(state, db, caller, &app, false, change)
    };
    let changed = |from: &[Value], to: &[Value]| {
        from.iter()
            .filter(|artifact| !to.contains(artifact))
            .all(&may)
    };
    !owner_only_diff(before, after)
        && before.iter().any(&may)
        && changed(before, after)
        && changed(after, before)
}

/// Policy check without audit. Use it to scope a request; refuse with
/// [`refusal`] once, so a refused request writes one audit row.
pub(super) fn may_change(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    app: &str,
    executable: bool,
    change: DesignChange,
) -> bool {
    if app.is_empty() {
        return false;
    }
    let policy = Policy {
        environment: state.instance.environment,
        owner: caller.is_owner,
        app,
        grant: grant_for(db, caller.account_id, app, caller.is_owner),
    };
    !matches!(policy.design(app, change, executable), Decision::Deny)
}

fn may_design(state: &AppState, db: &Connection, caller: &Caller, app: &str) -> bool {
    may_change(state, db, caller, app, false, DesignChange::Edit)
}

/// The one refusal every designer route returns. It is audited with the app
/// the caller asked for, so "missing", "elsewhere" and "not allowed" log alike.
/// The Master Admin is told which rule refused the change; everyone else gets
/// the neutral text, so a refusal never shows what exists.
pub(super) fn refusal(db: &Connection, caller: &Caller, app: Option<&str>) -> ApiError {
    let _ = audit_designer(db, caller, app, "metadata.design", "denied");
    if caller.is_owner
        && let Some(message) = owner_refusal_message(db, app)
    {
        return ApiError::new(StatusCode::FORBIDDEN, "forbidden", message);
    }
    ApiError::forbidden()
}

/// The rule that refuses the Master Admin: the system app, or an instance that
/// is not DEV. `None` keeps the neutral text.
fn owner_refusal_message(db: &Connection, app: Option<&str>) -> Option<String> {
    if app == Some("system") {
        return Some(
            "The system app belongs to Formalys and cannot be changed in the Designer.".into(),
        );
    }
    let env: String = db
        .query_row("SELECT env FROM web_identity WHERE id = 1", [], |row| {
            row.get(0)
        })
        .ok()?;
    (env != "DEV").then(|| {
        format!(
            "This instance is {env}, and the Designer changes objects only in DEV. Make the change in DEV, then move it with a package."
        )
    })
}

/// Owner access is audited once per request. Reads through [`designer_read`]
/// log their own row; writes call this on entry.
fn owner_access(db: &Connection, caller: &Caller, operation: &str) {
    if caller.is_owner {
        let _ = audit_designer(db, caller, None, operation, "success");
    }
}

/// [`owner_access`] for a request that may run again.
fn audit_once(db: &Connection, caller: &Caller, checks: &ScriptChecks, operation: &str) {
    if checks.first_pass() {
        owner_access(db, caller, operation);
    }
}

/// A request that comes back after a script check reads the account and the
/// session again.
pub(super) fn still_signed_in(
    db: &Connection,
    caller: &mut Caller,
    session: Option<&Extension<SessionBinding>>,
    checks: &ScriptChecks,
) -> ApiResult<()> {
    if checks.first_pass() {
        return Ok(());
    }
    signed_in_now(db, caller, session.map(|value| &value.0))
}

/// The account, its session and the owner row, read again.
pub(super) fn signed_in_now(
    db: &Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
) -> ApiResult<()> {
    if !crate::access::account_enabled(db, caller.account_id) {
        return Err(ApiError::unauthenticated());
    }
    crate::auth::still_signed_in(db, caller, session)?;
    if caller.is_owner && !crate::auth::store::is_owner(db, caller.account_id)? {
        return Err(ApiError::forbidden());
    }
    Ok(())
}

fn audit_designer(
    db: &Connection,
    caller: &Caller,
    app: Option<&str>,
    operation: &str,
    outcome: &str,
) -> rusqlite::Result<usize> {
    db.execute(
        "INSERT INTO FW_Audit(account_id, app, operation, revision, outcome) VALUES(?1, ?2, ?3, (SELECT revision FROM FW_Revision WHERE id=1), ?4)",
        rusqlite::params![caller.account_id, app, operation, outcome],
    )
}

pub(super) struct DesignerRead {
    owner: bool,
    customize: HashSet<String>,
    references: HashSet<String>,
}

impl DesignerRead {
    fn can_customize(&self, app: &str) -> bool {
        self.owner || self.customize.contains(app)
    }

    fn can_reference(&self, app: &str) -> bool {
        self.can_customize(app) || self.references.contains(app)
    }

    /// Whether an artifact belongs to an app the caller may customize.
    fn visible(&self, artifact: &Value) -> bool {
        self.can_customize(&artifact_app(artifact))
    }

    /// The metadata this caller's diagnostics are computed against: their
    /// apps, the apps those depend on, and framework metadata. Nothing else is
    /// in it, so a hidden target and a missing one give the same reason.
    fn world(&self, artifacts: &[Value]) -> Vec<Value> {
        artifacts
            .iter()
            .filter(|artifact| {
                let app = artifact_app(artifact);
                let translation = artifact
                    .get("kind")
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind.starts_with("translation"));
                if translation {
                    self.can_customize(&app)
                } else {
                    app == "system" || self.can_reference(&app)
                }
            })
            .cloned()
            .collect()
    }

    /// Why `candidates` are refused, as this non-owner may hear it: errors on
    /// their own artifacts, computed without anything they cannot see.
    fn own_errors(
        &self,
        errors: &[meta::RegistryError],
        candidates: &[Value],
    ) -> Vec<meta::RegistryError> {
        let mut own = self.registry_errors(errors, candidates).0;
        for error in &mut own {
            if error.error.contains("unknown ") {
                error.error = masked_reason(error, candidates);
            }
        }
        own.dedup_by(|a, b| a.kind == b.kind && a.name == b.name && a.error == b.error);
        own
    }

    /// Revision the caller sees: covers only artifacts they may customize.
    fn revision(&self, artifacts: &[Value]) -> String {
        meta::scoped_revision(artifacts, &|artifact| self.visible(artifact))
    }

    /// Registry errors for artifacts the caller may customize. Returns the
    /// visible errors and whether any error was hidden from the caller.
    fn registry_errors(
        &self,
        errors: &[meta::RegistryError],
        artifacts: &[Value],
    ) -> (Vec<meta::RegistryError>, bool) {
        let visible: Vec<meta::RegistryError> = errors
            .iter()
            .filter(|error| {
                self.owner
                    || artifacts.iter().any(|artifact| {
                        artifact.get("kind").and_then(Value::as_str) == Some(error.kind.as_str())
                            && artifact.get("name").and_then(Value::as_str)
                                == Some(error.name.as_str())
                            && self.can_customize(&artifact_app(artifact))
                    })
            })
            .cloned()
            .collect();
        let hidden = visible.len() < errors.len();
        (visible, hidden)
    }

    fn registry_warnings(&self, registry: &Registry) -> Vec<String> {
        registry
            .warnings()
            .iter()
            .filter(|warning| self.can_customize(&warning.app))
            .map(|warning| warning.message.clone())
            .collect()
    }

    /// Change-set warnings name an artifact by path; keep only the caller's.
    fn change_set_warnings(
        &self,
        warnings: Vec<meta::SchemaDiagnostic>,
        artifacts: &[Value],
    ) -> Vec<meta::SchemaDiagnostic> {
        warnings
            .into_iter()
            .filter(|warning| {
                artifacts.iter().any(|artifact| {
                    let name = artifact.get("name").and_then(Value::as_str).unwrap_or("");
                    warning.path == format!("/artifacts/{name}/name")
                        && self.can_customize(&artifact_app(artifact))
                })
            })
            .collect()
    }
}

fn designer_read(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    registry: &Registry,
) -> ApiResult<DesignerRead> {
    require_designer_read(state, db, caller)?;
    if caller.is_owner {
        let _ = audit_designer(db, caller, None, "metadata.read", "success");
    }
    Ok(caller_scope(state, db, caller, registry))
}

/// [`designer_read`] for a request that may run again: the read is logged once.
fn read_once(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    registry: &Registry,
    checks: &ScriptChecks,
) -> ApiResult<DesignerRead> {
    if checks.first_pass() {
        return designer_read(state, db, caller, registry);
    }
    require_designer_read(state, db, caller)?;
    Ok(caller_scope(state, db, caller, registry))
}

/// The apps a caller may customize and reference. Not audited.
fn caller_scope(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    registry: &Registry,
) -> DesignerRead {
    if caller.is_owner {
        return DesignerRead {
            owner: true,
            customize: HashSet::new(),
            references: HashSet::new(),
        };
    }
    let mut customize = HashSet::new();
    for app in registry.loaded_apps() {
        if may_change(
            state,
            db,
            caller,
            &app.name,
            false,
            DesignChange::ConfirmedPackage,
        ) {
            customize.insert(app.name);
        }
    }
    let mut references = HashSet::new();
    for source in &customize {
        for target in registry.loaded_apps() {
            if !customize.contains(&target.name) && registry.app_depends_on(source, &target.name) {
                references.insert(target.name);
            }
        }
    }
    DesignerRead {
        owner: false,
        customize,
        references,
    }
}

pub(super) const OUTSIDE_CONFLICT: &str = "The change conflicts with metadata outside your apps";

/// The answer for a reference a non-owner cannot resolve. It names their own
/// artifact and field, never the target.
fn masked_reason(error: &meta::RegistryError, own: &[Value]) -> String {
    const REASON: &str = "refers to something that does not exist or that you cannot use";
    let Some(artifact) = own.iter().find(|artifact| {
        artifact.get("kind").and_then(Value::as_str) == Some(error.kind.as_str())
            && artifact.get("name").and_then(Value::as_str) == Some(error.name.as_str())
    }) else {
        return format!("Metadata {REASON}");
    };
    let mut kind = error.kind.clone();
    if let Some(first) = kind.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    let place = error
        .error
        .split_once("unknown ")
        .and_then(|(_, rest)| rest.split('\'').nth(1))
        .and_then(|target| place_of(artifact, target))
        .map(|place| format!(", {place}"))
        .unwrap_or_default();
    format!("{kind} '{}'{place}: {REASON}", error.name)
}

/// Where the artifact holds `target`: its field, else its property.
fn place_of(artifact: &Value, target: &str) -> Option<String> {
    fn walk(value: &Value, key: &str, target: &str) -> Option<String> {
        match value {
            Value::String(text) => (text == target).then(|| format!("property '{key}'")),
            Value::Array(items) => items.iter().find_map(|item| {
                let found = walk(item, key, target)?;
                match item.get("name").and_then(Value::as_str) {
                    Some(name) if key == "fields" => Some(format!("field '{name}'")),
                    _ => Some(found),
                }
            }),
            Value::Object(map) => map.iter().find_map(|(key, value)| walk(value, key, target)),
            _ => None,
        }
    }
    walk(artifact, "", target)
}

/// What a caller may see of an app they only reference: identity, label and
/// field shape. Everything else (code, grants, reports, roles) stays hidden.
fn reference_artifact(artifact: &Value) -> Value {
    fn pick(source: &Value, keys: &[&str]) -> serde_json::Map<String, Value> {
        keys.iter()
            .filter_map(|key| {
                source
                    .get(*key)
                    .map(|value| ((*key).to_string(), value.clone()))
            })
            .collect()
    }
    let mut item = pick(artifact, &["kind", "name", "app", "model", "label"]);
    if let Some(fields) = artifact.get("fields").and_then(Value::as_array) {
        item.insert(
            "fields".into(),
            Value::Array(
                fields
                    .iter()
                    .map(|field| Value::Object(pick(field, &["name", "label", "type"])))
                    .collect(),
            ),
        );
    }
    Value::Object(item)
}

fn scoped_catalog_item(
    read: &DesignerRead,
    kind: &str,
    name: &str,
    registry: &Registry,
) -> Option<bool> {
    let app = registry
        .app_for(kind, name)
        .or_else(|| registry.app_for_artifact(name))
        .unwrap_or("");
    if read.can_customize(app) {
        Some(true)
    } else if read.can_reference(app) {
        Some(false)
    } else {
        None
    }
}

pub(super) fn artifact_app(artifact: &Value) -> String {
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

#[allow(clippy::too_many_arguments)]
fn assert_change_operation(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    operation: &Value,
    stored: &[Value],
    change: DesignChange,
    staging: bool,
) -> ApiResult<()> {
    let kind = operation.get("kind").and_then(Value::as_str).unwrap_or("");
    let name = operation.get("name").and_then(Value::as_str).unwrap_or("");
    let upsert = operation.get("op").and_then(Value::as_str) == Some("upsert");
    let artifact = operation.get("artifact").filter(|_| upsert);
    if let Some(artifact) = artifact {
        assert_placement(artifact)?;
    }
    let target_app = artifact.map(artifact_app);
    assert_name_conflicts(
        state,
        db,
        caller,
        kind,
        name,
        target_app.as_deref(),
        stored,
        change,
    )?;
    if let Some(artifact) = artifact {
        let existing = stored.iter().find(|item| {
            item.get("kind").and_then(Value::as_str) == Some(kind)
                && item.get("name").and_then(Value::as_str) == Some(name)
                && (kind == "app"
                    || artifact.get("model").and_then(Value::as_str)
                        == item.get("model").and_then(Value::as_str)
                    || artifact.get("model").is_none())
        });
        if kind == "app" && existing.is_none() && !caller.is_owner {
            return Err(refusal(db, caller, target_app.as_deref()));
        }
        if let Some(stored_item) = existing {
            require_design_change(state, db, caller, &artifact_app(stored_item), false, change)?;
        }
        require_design_change(state, db, caller, &artifact_app(artifact), false, change)?;
        if kind == "app" {
            assert_licensed_models(existing, artifact)?;
        }
        return Ok(());
    }
    if kind == "app" && !caller.is_owner && !staging {
        return Err(refusal(db, caller, Some(name)));
    }
    let matches: Vec<&Value> = stored
        .iter()
        .filter(|item| {
            item.get("kind").and_then(Value::as_str) == Some(kind)
                && item.get("name").and_then(Value::as_str) == Some(name)
                && meta::placed(
                    item,
                    operation.get("app").and_then(Value::as_str),
                    operation.get("model").and_then(Value::as_str),
                )
        })
        .collect();
    if !caller.is_owner
        && matches
            .iter()
            .any(|item| !may_change(state, db, caller, &artifact_app(item), false, change))
    {
        return Err(refusal(db, caller, None));
    }
    if matches.len() > 1 {
        return Err(ApiError::conflict(
            "ambiguous",
            format!("Lookup of {kind} '{name}' is ambiguous; name the app and model"),
        ));
    }
    let app = matches
        .first()
        .map(|item| artifact_app(item))
        .unwrap_or_default();
    require_design_change(state, db, caller, &app, false, change)
}

#[allow(clippy::too_many_arguments)]
/// Name conflicts for one write. A name used by another kind, or by another app
/// for the same kind, is refused. When the conflicting artifact is in an app the
/// caller may not design, the answer is the same refusal as a missing target,
/// so it does not show that the name exists.
fn assert_name_conflicts(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    kind: &str,
    name: &str,
    target_app: Option<&str>,
    stored: &[Value],
    change: DesignChange,
) -> ApiResult<()> {
    let conflicts: Vec<&Value> = stored
        .iter()
        .filter(|item| {
            item.get("name").and_then(Value::as_str) == Some(name)
                && (item.get("kind").and_then(Value::as_str) != Some(kind)
                    || target_app.is_some_and(|app| artifact_app(item) != app))
        })
        .collect();
    if !caller.is_owner
        && conflicts
            .iter()
            .any(|item| !may_change(state, db, caller, &artifact_app(item), false, change))
    {
        return Err(refusal(db, caller, target_app));
    }
    if conflicts
        .iter()
        .any(|item| item.get("kind").and_then(Value::as_str) != Some(kind))
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "kind",
            format!("Artifact '{name}' cannot change kind"),
        ));
    }
    if target_app.is_some() && !conflicts.is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "app",
            format!("Artifact '{name}' cannot move across apps"),
        ));
    }
    Ok(())
}

fn assert_licensed_models(previous: Option<&Value>, next: &Value) -> ApiResult<()> {
    let Some(previous) = previous else {
        return Ok(());
    };
    for model in previous
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if model.get("license").is_none() {
            continue;
        }
        let name = model.get("name").and_then(Value::as_str).unwrap_or("");
        let next_model = next
            .get("models")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|item| item.get("name").and_then(Value::as_str) == Some(name));
        let same_vendor = next_model.is_some_and(|item| {
            item.get("layer").and_then(Value::as_str) == Some("ISV")
                && item
                    .get("license")
                    .and_then(|license| license.get("vendor"))
                    == model
                        .get("license")
                        .and_then(|license| license.get("vendor"))
        });
        if !same_vendor {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "license",
                format!("Cannot remove or change license requirement for '{name}'"),
            ));
        }
    }
    Ok(())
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

#[derive(Clone, Deserialize)]
struct ArtifactQuery {
    app: Option<String>,
    model: Option<String>,
    kind: Option<String>,
    cursor: Option<String>,
    limit: Option<String>,
    revision: Option<String>,
    #[serde(rename = "includeCatalog")]
    include_catalog: Option<String>,
}

async fn list_artifacts(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<ArtifactQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = load_registry(&db_state, db, &caller)?;
            let read = designer_read(&db_state, db, &caller, &registry)?;
            let stored = store(&db_state).load(db)?;
            let mut rows: Vec<Value> = stored
                .iter()
                .filter(|artifact| {
                    let app = artifact_app(artifact);
                    read.can_customize(&app)
                        && query.app.as_ref().is_none_or(|wanted| {
                            artifact.get("app").and_then(Value::as_str) == Some(wanted)
                                || (artifact.get("kind").and_then(Value::as_str) == Some("app")
                                    && artifact.get("name").and_then(Value::as_str) == Some(wanted))
                        })
                        && query.model.as_ref().is_none_or(|wanted| {
                            artifact.get("model").and_then(Value::as_str) == Some(wanted)
                        })
                        && query.kind.as_ref().is_none_or(|wanted| {
                            artifact.get("kind").and_then(Value::as_str) == Some(wanted)
                        })
                })
                .map(|artifact| {
                    json!({
                        "kind": artifact.get("kind"),
                        "name": artifact.get("name"),
                        "artifact": safe_artifact(artifact),
                    })
                })
                .collect();
            rows.sort_by(|a, b| {
                a.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .cmp(b.get("name").and_then(Value::as_str).unwrap_or(""))
            });
            let revision = read.revision(&stored);
            if let Some(response) = not_modified(&headers, query.revision.as_deref(), &revision) {
                return Ok(response);
            }
            let cursor = query
                .cursor
                .as_deref()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            let limit = query
                .limit
                .as_deref()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(5000)
                .clamp(1, 5000);
            let total = rows.len();
            let page: Vec<Value> = rows.into_iter().skip(cursor).take(limit).collect();
            let mut body = json!({
                "artifacts": page,
                "apps": registry.loaded_apps().into_iter().filter(|app| read.can_customize(&app.name)).collect::<Vec<_>>(),
                "revision": revision,
                "total": total,
            });
            if cursor + limit < total {
                body["nextCursor"] = json!((cursor + limit).to_string());
            }
            if query.include_catalog.as_deref() != Some("false") {
                body["catalog"] = catalog_for_read(&registry, &read, None, None);
            }
            Ok(with_etag(&revision, body))
        })
        .await
}

fn secret_field(name: &str) -> bool {
    matches!(name, "passwordHash" | "password" | "tokenHash" | "token")
}

pub(super) fn safe_artifact(artifact: &Value) -> Value {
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
    if let Some(indexes) = table.get_mut("indexes").and_then(Value::as_array_mut) {
        indexes.retain(|index| {
            index
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .all(|field| !secret_field(field))
        });
    }
    table
}

fn catalog_for_read(
    registry: &Registry,
    read: &DesignerRead,
    app: Option<&str>,
    kind: Option<&str>,
) -> Value {
    let emit = |item_kind: &str, name: &str, value: Value| -> Option<Value> {
        if kind.is_some_and(|wanted| wanted != item_kind) {
            return None;
        }
        if app.is_some_and(|wanted| registry.app_for(item_kind, name) != Some(wanted)) {
            return None;
        }
        match scoped_catalog_item(read, item_kind, name, registry) {
            Some(true) => Some(if item_kind == "table" {
                safe_artifact(&value)
            } else {
                value
            }),
            Some(false) => Some(reference_artifact(&value)),
            None => None,
        }
    };
    json!({
        "tables": registry.all_tables().into_iter().filter_map(|item| emit("table", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "enums": registry.all_enums().into_iter().filter_map(|item| emit("enum", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "forms": registry.all_forms().into_iter().filter_map(|item| emit("form", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "menus": registry.all_menus().into_iter().filter_map(|item| emit("menu", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "privileges": registry.all_privileges().into_iter().filter_map(|item| emit("privilege", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "duties": registry.all_duties().into_iter().filter_map(|item| emit("duty", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "roles": registry.all_roles().into_iter().filter_map(|item| emit("role", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "scripts": registry.all_scripts().into_iter().filter_map(|item| emit("script", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "functions": registry.all_functions().into_iter().filter_map(|item| emit("function", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "reports": registry.all_reports().into_iter().filter_map(|item| emit("report", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "views": registry.all_views().into_iter().filter_map(|item| emit("view", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "charts": registry.all_charts().into_iter().filter_map(|item| emit("chart", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "dataEntities": registry.all_data_entities().into_iter().filter_map(|item| emit("dataEntity", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
        "translations": registry.all_translations().into_iter().filter_map(|item| emit("translation", &item.name, serde_json::to_value(item).unwrap())).collect::<Vec<_>>(),
    })
}

async fn catalog(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<ArtifactQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = load_registry(&db_state, db, &caller)?;
            let read = designer_read(&db_state, db, &caller, &registry)?;
            if let Some(app) = &query.app
                && !read.can_customize(app)
            {
                return Err(refusal(db, &caller, Some(app)));
            }
            let catalog = catalog_for_read(
                &registry,
                &read,
                query.app.as_deref(),
                query.kind.as_deref(),
            );
            let artifacts: Vec<Value> = catalog
                .as_object()
                .into_iter()
                .flat_map(|map| map.values())
                .flat_map(|items| items.as_array().cloned().unwrap_or_default())
                .collect();
            let revision = metadata_revision(&artifacts);
            if let Some(response) = not_modified(&headers, query.revision.as_deref(), &revision) {
                return Ok(response);
            }
            Ok(with_etag(
                &revision,
                json!({
                    "catalog": catalog,
                    "revision": revision,
                }),
            ))
        })
        .await
}

fn etag_value(revision: &str) -> String {
    format!("\"{revision}\"")
}

fn not_modified(
    headers: &HeaderMap,
    query_revision: Option<&str>,
    revision: &str,
) -> Option<Response> {
    let etag = etag_value(revision);
    let matched = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        == Some(etag.as_str())
        || query_revision == Some(revision);
    if matched {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        response
            .headers_mut()
            .insert(header::ETAG, etag.parse().unwrap());
        Some(response)
    } else {
        None
    }
}

fn with_etag(revision: &str, body: Value) -> Response {
    let mut response = Json(body).into_response();
    response
        .headers_mut()
        .insert(header::ETAG, etag_value(revision).parse().unwrap());
    response
}

async fn customization(
    State(state): State<AppState>,
    caller: Caller,
    Path((kind, name)): Path<(String, String)>,
    Query(query): Query<ArtifactQuery>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = load_registry(&db_state, db, &caller)?;
            let read = designer_read(&db_state, db, &caller, &registry)?;
            let mut lookup = registry.resolve_lookup(
                &kind,
                &name,
                query.app.as_deref(),
                query.model.as_deref(),
            );
            if matches!(lookup, Ok(None)) && query.app.is_some() {
                lookup = registry.resolve_lookup(&kind, &name, None, query.model.as_deref());
            }
            let requested = query.app.as_deref();
            let target_app = match lookup {
                Ok(Some(artifact)) => artifact_app(artifact),
                Ok(None) => {
                    return Err(if caller.is_owner {
                        ApiError::not_found()
                    } else {
                        refusal(db, &caller, requested)
                    });
                }
                Err(message) => {
                    // Ambiguity is shown only when every match is visible to the caller.
                    let hidden = registry
                        .lookup_matches(&kind, &name, None, query.model.as_deref())
                        .iter()
                        .any(|item| !read.can_reference(&artifact_app(item)));
                    if !caller.is_owner && hidden {
                        return Err(refusal(db, &caller, requested));
                    }
                    return Err(ApiError::conflict("ambiguous", message));
                }
            };
            if let Some(source) = &query.app {
                if !read.can_customize(source) {
                    return Err(refusal(db, &caller, Some(source)));
                }
                if source != &target_app && !registry.app_depends_on(source, &target_app) {
                    return Err(refusal(db, &caller, Some(source)));
                }
            } else if !read.can_customize(&target_app) {
                return Err(refusal(db, &caller, None));
            }
            let reference_only = !read.can_customize(&target_app);
            let effective = match kind.as_str() {
                "table" => registry.table(&name).map(|item| serde_json::to_value(item).unwrap()),
                "enum" => registry.enum_def(&name).map(|item| serde_json::to_value(item).unwrap()),
                "form" => registry.form(&name).map(|item| serde_json::to_value(item).unwrap()),
                "menu" => registry.menu(&name).map(|item| serde_json::to_value(item).unwrap()),
                "privilege" => registry.privilege(&name).map(|item| serde_json::to_value(item).unwrap()),
                "duty" => registry.duty(&name).map(|item| serde_json::to_value(item).unwrap()),
                "role" => registry.role(&name).map(|item| serde_json::to_value(item).unwrap()),
                "view" => registry.view(&name).map(|item| serde_json::to_value(item).unwrap()),
                "chart" => registry.chart(&name).map(|item| serde_json::to_value(item).unwrap()),
                "report" => registry.report(&name).map(|item| serde_json::to_value(item).unwrap()),
                "dataEntity" => registry.data_entity(&name).map(|item| serde_json::to_value(item).unwrap()),
                "script" => registry.script(&name).map(|item| serde_json::to_value(item).unwrap()),
                "function" => registry.function(&name).map(|item| serde_json::to_value(item).unwrap()),
                _ => None,
            }
            .ok_or_else(ApiError::not_found)?;
            let effective = if reference_only {
                reference_artifact(&effective)
            } else {
                safe_artifact(&effective)
            };
            let layers: Vec<Value> = registry
                .customization_layers(&kind, &name)
                .into_iter()
                .map(|artifact| {
                    let artifact = if reference_only {
                        reference_artifact(&artifact)
                    } else {
                        safe_artifact(&artifact)
                    };
                    json!({
                        "artifact": artifact,
                        "artifactName": artifact.get("name"),
                        "app": artifact.get("app"),
                        "model": artifact.get("model"),
                        "layer": artifact.get("layer").cloned().unwrap_or(json!("SYS")),
                        "editable": !reference_only
                            && artifact.get("app").and_then(Value::as_str) == query.app.as_deref()
                            && query.model.as_ref().is_none_or(|model| artifact.get("model").and_then(Value::as_str) == Some(model)),
                    })
                })
                .collect();
            Ok(Json(json!({
                "target": { "kind": kind, "name": name, "app": target_app },
                "layers": layers,
                "effective": effective,
                "warnings": read.registry_warnings(&registry),
            })))
        })
        .await
}

async fn capabilities(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = load_registry(&db_state, db, &caller)?;
            let read = designer_read(&db_state, db, &caller, &registry)?;
            let stored = store(&db_state).load(db)?;
            let schema: Value = serde_json::from_str(include_str!(
                "../../../tests/parity/reference/inputs/EMU-schema.json"
            ))
            .unwrap();
            Ok(Json(json!({
                "version": "1.0.0",
                "revision": read.revision(&stored),
                "changeSets": { "version": 1, "previewTtlSeconds": 600, "humanConfirmationRequired": true },
                "executableChanges": caller.is_owner,
                "ai": { "inspect": true, "validate": true, "apply": false, "businessData": false, "scripts": false },
                "schemas": {
                    "artifact": schema["metadataArtifactSchema"],
                    "changeSet": schema["metadataChangeSetSchema"],
                },
            })))
        })
        .await
}

async fn translation_diag(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = load_registry(&db_state, db, &caller)?;
            let read = designer_read(&db_state, db, &caller, &registry)?;
            let diagnostics = if caller.is_owner {
                translation_diagnostics(&registry)
            } else {
                let stored = store(&db_state).load(db)?;
                translation_diagnostics(&meta::preview_registry(&read.world(&stored)).0)
            };
            Ok(Json(json!({ "diagnostics": diagnostics })))
        })
        .await
}

async fn validate_report(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            let artifact = body.get("artifact").cloned().unwrap_or(Value::Null);
            if artifact.get("kind").and_then(Value::as_str) != Some("report") {
                return Err(ApiError::invalid("report", "A full report artifact is required"));
            }
            require_design(&db_state, db, &caller, &artifact_app(&artifact), false)?;
            owner_access(db, &caller, "metadata.report.validate");
            let diagnostics = validate_artifact(&artifact);
            if !diagnostics.is_empty() {
                return Ok(Json(json!({ "valid": false, "diagnostics": diagnostics })));
            }
            let layout = meta::validate_report_layout(&artifact);
            let mut candidates = store(&db_state).load(db)?;
            let name = artifact.get("name").and_then(Value::as_str).unwrap_or("");
            candidates.retain(|item| !same_identity(item, &artifact));
            candidates.push(artifact.clone());
            let errors = meta::preview_registry(&candidates).1;
            let error = errors.iter().find(|item| item.name == name);
            let mut reported = serde_json::to_value(&layout).unwrap_or(json!([]));
            if let Some(item) = error
                && let Some(list) = reported.as_array_mut()
            {
                let message = if caller.is_owner {
                    item.error.clone()
                } else {
                    let registry = load_registry(&db_state, db, &caller)?;
                    let read = caller_scope(&db_state, db, &caller, &registry);
                    let errors = meta::preview_registry(&read.world(&candidates)).1;
                    read.own_errors(&errors, &candidates)
                        .into_iter()
                        .find(|item| item.name == name)
                        .map_or_else(|| OUTSIDE_CONFLICT.into(), |item| item.error)
                };
                list.push(json!({ "path": "/", "code": "metadata", "message": message, "severity": "error" }));
            }
            let layout_invalid = layout.iter().any(|item| item.severity == "error");
            Ok(Json(json!({
                "valid": error.is_none() && !layout_invalid,
                "diagnostics": reported,
                "summary": {
                    "bands": artifact.get("bands").and_then(Value::as_array).map(Vec::len).unwrap_or(0),
                    "elements": artifact.get("bands").and_then(Value::as_array).into_iter().flatten().map(|band| band.get("elements").and_then(Value::as_array).map(Vec::len).unwrap_or(0)).sum::<usize>(),
                    "lineSources": artifact.get("lineSources").and_then(Value::as_array).map(Vec::len).unwrap_or(0),
                    "parameters": artifact.get("parameters").and_then(Value::as_array).map(Vec::len).unwrap_or(0),
                }
            })))
        })
        .await
}

async fn snapshot(
    State(state): State<AppState>,
    caller: Caller,
    Query(query): Query<ArtifactQuery>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            let registry = load_registry(&db_state, db, &caller)?;
            let read = designer_read(&db_state, db, &caller, &registry)?;
            let stored = store(&db_state).load(db)?;
            let artifacts: Vec<Value> = stored
                .iter()
                .filter(|artifact| {
                    let app = artifact_app(artifact);
                    if query.app.as_ref().is_some_and(|wanted| &app != wanted) {
                        return false;
                    }
                    read.can_customize(&app)
                })
                .map(safe_artifact)
                .collect();
            Ok(Json(json!({
                "revision": read.revision(&stored),
                "apps": registry.loaded_apps().into_iter().filter(|app| query.app.as_ref().is_none_or(|wanted| &app.name == wanted) && read.can_customize(&app.name)).collect::<Vec<_>>(),
                "artifacts": artifacts,
            })))
        })
        .await
}

async fn validate_change_set(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let db_state = state.clone();
    let who = caller.clone();
    let keep_state = state.clone();
    state
        .beside(
            move |db| {
                let mut seen = Seen::default();
                let drafted = (|| {
                    require_designer_with(&db_state, db, &who, change_of(None))?;
                    let workspace = meta::read_workspace(db)?;
                    seen = saw(&db_state, db, &who, workspace.stamp)?;
                    let mut checks = ScriptChecks::unlocked(&db_state.instance.state_dir);
                    draft_preview(&db_state, db, &who, body, workspace, None, &mut checks)
                })();
                Ok((seen, drafted))
            },
            move |db, (seen, drafted)| {
                let session = session.as_ref().map(|value| &value.0);
                let drafted = settle(&keep_state, db, &caller, session, seen, drafted)?;
                let (status, value, _) = keep_preview(&keep_state, db, &caller, session, drafted)?;
                Ok((status, value))
            },
        )
        .await
}

/// The functions whose grants the code of a diff item runs with: the function
/// itself when it is changed or removed, and for a function extension its
/// target, now and after the change.
fn runs_as<'a>(
    item: &'a meta::ArtifactDiff,
    stored: &'a [Value],
    candidate: &'a [Value],
) -> BTreeSet<&'a str> {
    match item.kind.as_str() {
        "function" if item.op != "create" => BTreeSet::from([item.name.as_str()]),
        "functionExtension" => stored
            .iter()
            .chain(candidate)
            .filter(|artifact| {
                artifact["kind"] == "functionExtension" && artifact["name"] == item.name.as_str()
            })
            .filter_map(|artifact| artifact["function"].as_str())
            .collect(),
        _ => BTreeSet::new(),
    }
}

/// The encrypted fields, as `table.field`, that a function holds now.
fn held_fields(db: &Connection, function: &str) -> rusqlite::Result<Vec<String>> {
    Ok(crate::data::secrets::list_grants(db, function)?
        .iter()
        .map(|(table, field, _)| format!("{table}.{field}"))
        .collect())
}

/// Whether a function the change touches now holds other fields than the preview
/// saw. A preview stored without them passes only while its functions hold none.
pub(super) fn function_fields_changed(
    db: &Connection,
    diff: &[meta::ArtifactDiff],
    stored: &[Value],
    candidate: &[Value],
    seen: &BTreeMap<String, Vec<String>>,
) -> rusqlite::Result<bool> {
    let mut names: BTreeSet<&str> = diff
        .iter()
        .flat_map(|item| runs_as(item, stored, candidate))
        .collect();
    names.extend(seen.keys().map(String::as_str));
    for name in names {
        let now = held_fields(db, name)?;
        if seen.get(name).map_or(&[][..], Vec::as_slice) != now {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A change of code, or a removal, of a function that holds named encrypted
/// fields is high risk, and so is one of an extension of it. The warning names
/// the fields, so the reviewer sees what the code may reach. Package imports go
/// through the same preview.
pub(super) fn mark_secret_functions(
    db: &Connection,
    preview: &mut meta::ChangeSetPreview,
    stored: &[Value],
    owner: bool,
) -> ApiResult<()> {
    let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut warned = BTreeSet::new();
    for diff in preview.diff.iter_mut() {
        let mut marked = Vec::new();
        for function in runs_as(diff, stored, &preview.candidate_artifacts) {
            let names = held_fields(db, function).map_err(|_| ApiError::internal())?;
            if !names.is_empty() {
                marked.push((function.to_string(), names.join(", ")));
            }
            seen.insert(function.to_string(), names);
        }
        for (function, names) in marked {
            diff.high_risk = Some(true);
            // Only the Master Admin may learn which fields were named.
            if !owner || !warned.insert(function.clone()) {
                continue;
            }
            preview.warnings.push(meta::SchemaDiagnostic {
                path: format!("/operations/{}", diff.name),
                code: "secret_field_function".into(),
                message: format!(
                    "Function '{function}' may read and write the encrypted fields {names}. This change is high risk."
                ),
            });
        }
    }
    preview.function_fields = seen;
    Ok(())
}

/// A preview that is made and not yet remembered.
pub(super) struct Drafted {
    stamp: i64,
    stored: Vec<Value>,
    body: Value,
    preview: meta::ChangeSetPreview,
    package: Option<meta::PackageOrigin>,
    read: DesignerRead,
}

fn stale_preview() -> ApiError {
    ApiError::conflict(
        "stale_revision",
        "Workspace changed; validate the change set again",
    )
}

/// Preview a change set against one reading of the workspace, without the
/// database lock. A package import comes with its `package`: its rights and risks
/// follow from that argument, which only the import route sets, never from the
/// change set itself.
pub(super) fn draft_preview(
    db_state: &AppState,
    db: &mut Connection,
    caller: &Caller,
    mut body: Value,
    workspace: meta::Workspace,
    package: Option<meta::PackageOrigin>,
    checks: &mut ScriptChecks,
) -> ApiResult<Drafted> {
    let change = change_of(package.as_ref());
    let meta::Workspace {
        stamp,
        artifacts: stored,
    } = workspace;
    let allow_scripts =
        package.is_some() || body.get("source").and_then(Value::as_str) == Some("designer");
    let registry = load_registry(db_state, db, caller)?;
    let read = read_once(db_state, db, caller, &registry, checks)?;
    if package.is_some() {
        body["baseRevision"] = json!(read.revision(&stored));
    }
    let mut preview = prepare_preview(
        db_state,
        db,
        caller,
        &body,
        &stored,
        &read,
        change,
        allow_scripts,
        false,
    )?;
    check_scripts(caller, &read, &mut preview, checks)?;
    Ok(Drafted {
        stamp,
        stored,
        body,
        preview,
        package,
        read,
    })
}

/// What the unlocked step of a request read, for the short step that ends it.
#[derive(Default)]
pub(super) struct Seen {
    stamp: Option<i64>,
    /// The apps a limited reader could see; the owner sees all.
    read: Option<DesignerRead>,
}

pub(super) fn saw(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    stamp: i64,
) -> ApiResult<Seen> {
    let read = if caller.is_owner {
        None
    } else {
        let registry = load_registry(state, db, caller)?;
        Some(caller_scope(state, db, caller, &registry))
    };
    Ok(Seen {
        stamp: Some(stamp),
        read,
    })
}

/// An error of the unlocked step is told only after the session, the account,
/// the rights and the workspace were read again, under the database lock.
pub(super) fn settle<T>(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
    seen: Seen,
    result: ApiResult<T>,
) -> ApiResult<T> {
    let error = match result {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    signed_in_now(db, caller, session)?;
    let Some(stamp) = seen.stamp else {
        return Err(error);
    };
    if meta::workspace_stamp(db)? != stamp {
        return Err(stale_preview());
    }
    if let Some(read) = seen.read {
        require_designer_read(state, db, caller)?;
        let registry = load_registry(state, db, caller)?;
        let now = caller_scope(state, db, caller, &registry);
        if now.customize != read.customize || now.references != read.references {
            return Err(refusal(db, caller, None));
        }
    }
    Err(error)
}

/// The short end of a preview, under the database lock: the person is still
/// signed in with the same rights and the workspace is the one that was read.
/// Returns that workspace too.
pub(super) fn keep_preview(
    db_state: &AppState,
    db: &Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
    drafted: Drafted,
) -> ApiResult<(StatusCode, Json<Value>, Vec<Value>)> {
    let Drafted {
        stamp,
        stored,
        body,
        preview,
        package,
        read,
    } = drafted;
    signed_in_now(db, caller, session)?;
    let change = change_of(package.as_ref());
    if !caller.is_owner
        && !stored.iter().any(|artifact| {
            may_change(db_state, db, caller, &artifact_app(artifact), false, change)
        })
    {
        return Err(refusal(db, caller, None));
    }
    if meta::workspace_stamp(db)? != stamp {
        return Err(stale_preview());
    }
    if !caller.is_owner {
        let registry = load_registry(db_state, db, caller)?;
        let now = caller_scope(db_state, db, caller, &registry);
        if now.customize != read.customize || now.references != read.references {
            return Err(refusal(db, caller, None));
        }
        for operation in body["operations"].as_array().into_iter().flatten() {
            assert_change_operation(db_state, db, caller, operation, &stored, change, false)?;
        }
    }
    if !preview.valid {
        let value = serde_json::to_value(&preview).unwrap();
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(value), stored));
    }
    let mut value = serde_json::to_value(&preview).unwrap();
    let (preview_id, expires_at) =
        store(db_state).remember_preview(caller.account_id, body, preview, package);
    value["previewId"] = json!(preview_id);
    value["expiresAt"] = json!(expires_at);
    Ok((StatusCode::OK, Json(value), stored))
}

#[allow(clippy::too_many_arguments)]
fn prepare_preview(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    body: &Value,
    stored: &[Value],
    read: &DesignerRead,
    change: DesignChange,
    allow_scripts: bool,
    staging: bool,
) -> ApiResult<meta::ChangeSetPreview> {
    if let Some(operations) = body.get("operations").and_then(Value::as_array) {
        for operation in operations {
            assert_change_operation(state, db, caller, operation, stored, change, staging)
                .map_err(|error| {
                    if staging {
                        ApiError::forbidden()
                    } else {
                        error
                    }
                })?;
        }
    }
    let mut preview = preview_change_set_scoped(stored, body, allow_scripts, &|artifact| {
        read.visible(artifact)
    });
    if owner_only_diff(stored, &preview.candidate_artifacts) && !caller.is_owner && !staging {
        return Err(refusal(db, caller, None));
    }
    if preview.valid || (caller.is_owner && !staging) {
        preview.warnings = read.change_set_warnings(preview.warnings, &preview.candidate_artifacts);
    } else {
        // Everything in a refused preview comes from the caller's world.
        preview =
            preview_change_set_scoped(&read.world(stored), body, allow_scripts, &|artifact| {
                read.visible(artifact)
            });
        preview.registry_errors =
            read.own_errors(&preview.registry_errors, &preview.candidate_artifacts);
        preview.warnings = read.change_set_warnings(preview.warnings, &preview.candidate_artifacts);
        preview.next_revision = preview.base_revision.clone();
        preview.valid = false;
        if preview.registry_errors.is_empty() && preview.diagnostics.is_empty() {
            preview.diagnostics.push(meta::SchemaDiagnostic {
                path: "/".into(),
                code: "metadata_conflict".into(),
                message: OUTSIDE_CONFLICT.into(),
            });
        }
    }
    // A token learns why its own artifacts are refused: the errors are already limited to
    // its apps and masked. When none are its own, the generic answer above stands.
    if staging {
        let own = std::mem::take(&mut preview.registry_errors);
        preview
            .diagnostics
            .extend(own.into_iter().map(|error| meta::SchemaDiagnostic {
                path: "/".into(),
                code: "metadata_conflict".into(),
                message: error.error,
            }));
    }
    mark_secret_functions(db, &mut preview, stored, caller.is_owner && !staging)?;
    Ok(preview)
}

fn ai_read(apps: &std::collections::BTreeSet<String>) -> DesignerRead {
    DesignerRead {
        owner: false,
        customize: apps.iter().cloned().collect(),
        references: HashSet::new(),
    }
}

/// The script check of a token's draft, told within the token's apps.
pub(super) fn ai_check_scripts(
    caller: &Caller,
    apps: &std::collections::BTreeSet<String>,
    preview: &mut meta::ChangeSetPreview,
    checks: &mut ScriptChecks,
) -> ApiResult<()> {
    check_scripts(caller, &ai_read(apps), preview, checks)
}

pub(super) fn ai_preview(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    body: &Value,
    stored: &[Value],
    apps: &std::collections::BTreeSet<String>,
) -> ApiResult<meta::ChangeSetPreview> {
    let read = ai_read(apps);
    prepare_preview(
        state,
        db,
        caller,
        body,
        stored,
        &read,
        DesignChange::Edit,
        true,
        true,
    )
}

/// Only a package import may change UAT and PROD.
fn change_of(package: Option<&meta::PackageOrigin>) -> DesignChange {
    if package.is_some() {
        DesignChange::ConfirmedPackage
    } else {
        DesignChange::Edit
    }
}

#[derive(Deserialize)]
struct ApplyBody {
    #[serde(rename = "previewId")]
    preview_id: Option<String>,
    confirmation: Option<bool>,
    #[serde(rename = "confirmHighRisk")]
    confirm_high_risk: Option<bool>,
    #[serde(rename = "confirmOlderVersion")]
    confirm_older_version: Option<bool>,
}

/// A confirmation that is ready to be written.
struct Confirmed {
    preview_id: String,
    body: Arc<(Value, meta::ChangeSetPreview)>,
    /// The preview derived again, if other apps changed since it was made.
    fresh: Option<meta::ChangeSetPreview>,
    package: Option<meta::PackageOrigin>,
    source: String,
    prepared: meta::Prepared,
}

impl Confirmed {
    fn preview(&self) -> &meta::ChangeSetPreview {
        self.fresh.as_ref().unwrap_or(&self.body.1)
    }
}

fn preview_expired() -> ApiError {
    ApiError::new(
        StatusCode::GONE,
        "preview_expired",
        "Preview expired; validate the change set again",
    )
}

fn apply_refusal(db: &Connection, caller: &Caller, error: meta::ApplyError) -> ApiError {
    match error {
        meta::ApplyError::StaleRevision => stale_preview(),
        meta::ApplyError::Refused => refusal(db, caller, None),
        meta::ApplyError::Script(message) => apply_script_refused(caller, message),
        meta::ApplyError::ScriptUnavailable => script_unavailable(),
        meta::ApplyError::ScriptPending => pending(),
        _ => ApiError::internal(),
    }
}

async fn apply_change_set(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Json(body): Json<ApplyBody>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    let who = caller.clone();
    let commit_state = state.clone();
    state
        .beside(
            move |db| {
                let mut seen = Seen::default();
                let confirmed = confirm_beside(&db_state, db, &who, body, &mut seen);
                Ok((seen, confirmed))
            },
            move |db, (seen, confirmed)| {
                let session = session.as_ref().map(|value| &value.0);
                let confirmed = settle(&commit_state, db, &caller, session, seen, confirmed)?;
                commit_confirmed(&commit_state, db, &caller, session, confirmed)
            },
        )
        .await
}

/// Everything of a confirmation that takes time. Nothing is stored yet.
fn confirm_beside(
    db_state: &AppState,
    db: &mut Connection,
    caller: &Caller,
    body: ApplyBody,
    seen: &mut Seen,
) -> ApiResult<Confirmed> {
    if body.confirmation != Some(true) {
        return Err(ApiError::invalid(
            "confirmation",
            "Human confirmation is required",
        ));
    }
    let preview_id = body.preview_id.unwrap_or_default();
    let shared = match store(db_state).shared_preview(&preview_id, caller.account_id) {
        Ok(value) => value,
        Err(error) => {
            // Another account's preview looks like a missing one.
            if matches!(error, PreviewError::Foreign) {
                let _ = refusal(db, caller, None);
            }
            return Err(preview_expired());
        }
    };
    let (change_set, preview) = &*shared;
    if preview.diff.iter().any(|item| item.high_risk == Some(true))
        && body.confirm_high_risk != Some(true)
    {
        return Err(ApiError::invalid(
            "high_risk",
            "High-risk changes require separate confirmation",
        ));
    }
    let package = store(db_state).package_origin(&preview_id, caller.account_id);
    let change = change_of(package.as_ref());
    let workspace = meta::read_workspace(db)?;
    *seen = saw(db_state, db, caller, workspace.stamp)?;
    let stored = &workspace.artifacts;
    let registry = load_registry(db_state, db, caller)?;
    let mut checks = ScriptChecks::unlocked(&db_state.instance.state_dir);
    let read = read_once(db_state, db, caller, &registry, &checks)?;
    // Any change to the workspace invalidates the preview. A change that only
    // touches apps the caller may not customize does not: the candidate is
    // derived again from what is stored now, and refused only if the caller's
    // own revision moved.
    let fresh = if metadata_revision(stored) == preview.workspace_revision {
        None
    } else {
        let allow_scripts = package.is_some()
            || change_set.get("source").and_then(Value::as_str) == Some("designer");
        let fresh = preview_change_set_scoped(stored, change_set, allow_scripts, &|artifact| {
            read.visible(artifact)
        });
        if !fresh.valid || fresh.base_revision != preview.base_revision {
            return Err(stale_preview());
        }
        Some(fresh)
    };
    let preview = fresh.as_ref().unwrap_or(preview);
    if owner_only_diff(stored, &preview.candidate_artifacts) && !caller.is_owner {
        return Err(refusal(db, caller, None));
    }
    assert_operations(db_state, db, caller, change_set, stored, change)?;
    let after = &preview.candidate_artifacts;
    if !still_allowed(db_state, db, caller, stored, after, change) {
        return Err(refusal(db, caller, None));
    }
    // Compared with the workspace as installed now.
    if let Some(package) = &package
        && body.confirm_older_version != Some(true)
        && goes_back(stored, after, &package.app)
    {
        return Err(ApiError::conflict(
            "older_version_unconfirmed",
            "The package is older than the installed version; confirm this separately",
        ));
    }
    // The audit says "package" only for a preview the server built from one.
    let source = match change_set.get("source").and_then(Value::as_str) {
        _ if package.is_some() => "package",
        None | Some("ai") => "designer",
        Some(other) => other,
    }
    .to_string();
    let applied = meta::Applied {
        account_id: caller.account_id,
        source: &source,
        change_set,
        preview,
    };
    let prepared = store(db_state)
        .prepare_apply(workspace, &applied, &mut checks)
        .map_err(|error| apply_refusal(db, caller, error))?;
    Ok(Confirmed {
        preview_id,
        fresh,
        package,
        source,
        prepared,
        body: shared,
    })
}

/// Whether a model of the app would get a lower version.
fn goes_back(stored: &[Value], after: &[Value], app: &str) -> bool {
    let is_app = |item: &&Value| item["kind"] == "app" && item["name"] == app;
    after.iter().find(is_app).is_some_and(|next| {
        meta::package::model_versions(stored.iter().find(is_app), next)
            .iter()
            .any(|model| model["older"] == true)
    })
}

fn assert_operations(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    change_set: &Value,
    stored: &[Value],
    change: DesignChange,
) -> ApiResult<()> {
    for operation in change_set["operations"].as_array().into_iter().flatten() {
        assert_change_operation(state, db, caller, operation, stored, change, false)?;
    }
    Ok(())
}

/// The short part, under the database lock.
fn commit_confirmed(
    db_state: &AppState,
    db: &mut Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
    confirmed: Confirmed,
) -> ApiResult<Json<Value>> {
    signed_in_now(db, caller, session)?;
    // A preview applies once.
    if store(db_state)
        .shared_preview(&confirmed.preview_id, caller.account_id)
        .is_err()
    {
        return Err(preview_expired());
    }
    if meta::workspace_stamp(db)? != confirmed.prepared.stamp() {
        return Err(stale_preview());
    }
    let change = change_of(confirmed.package.as_ref());
    let change_set = &confirmed.body.0;
    assert_operations(
        db_state,
        db,
        caller,
        change_set,
        &confirmed.prepared.stored,
        change,
    )?;
    seam::run(&db_state.instance.state_dir, "designer", db);
    let diff = json!(confirmed.preview().diff);
    let Confirmed {
        preview_id,
        body,
        fresh,
        package,
        source,
        prepared,
    } = confirmed;
    let preview = fresh.as_ref().unwrap_or(&body.1);
    let applied = meta::Applied {
        account_id: caller.account_id,
        source: &source,
        change_set: &body.0,
        preview,
    };
    let lost = std::cell::RefCell::new(None);
    let revision = store(db_state).commit_prepared(
        db,
        prepared,
        &applied,
        &|tx, stored, _| {
            let after = &preview.candidate_artifacts;
            if !still_allowed(db_state, tx, caller, stored, after, change) {
                return false;
            }
            let seen = &body.1;
            let current = signed_in_now(tx, caller, session).and_then(|()| {
                if function_fields_changed(tx, &seen.diff, stored, after, &seen.function_fields)? {
                    return Err(stale_preview());
                }
                Ok(())
            });
            current
                .map_err(|error| *lost.borrow_mut() = Some(error))
                .is_ok()
        },
        |_| Ok(()),
    );
    let revision = match revision {
        Ok(revision) => revision,
        Err(error) => {
            return Err(match lost.into_inner() {
                Some(lost) => lost,
                None => apply_refusal(db, caller, error),
            });
        }
    };
    store(db_state).drop_preview(&preview_id);
    if let Some(package) = &package {
        meta::license::record_package_audit(
            db,
            caller.account_id,
            "metadata.import",
            &package.app,
            &package.models,
            &package.checksum,
            "success",
        );
    }
    Ok(Json(json!({
        "ok": true,
        "revision": revision,
        "diff": diff,
    })))
}

async fn create_artifact(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Json(artifact): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let db_state = state.clone();
    checked(&state, move |db, checks| {
        let mut caller = caller.clone();
        still_signed_in(db, &mut caller, session.as_ref(), checks)?;
        let mut artifact = artifact.clone();
        if artifact.get("kind").and_then(Value::as_str) == Some("app")
            && artifact.get("models").is_none()
        {
            artifact
                .as_object_mut()
                .unwrap()
                .insert("models".into(), json!([]));
        }
        assert_placement(&artifact)?;
        let kind = artifact.get("kind").and_then(Value::as_str).unwrap_or("");
        let name = artifact.get("name").and_then(Value::as_str).unwrap_or("");
        if kind == "app" && !caller.is_owner {
            return Err(refusal(db, &caller, Some(name)));
        }
        require_design(&db_state, db, &caller, &artifact_app(&artifact), false)?;
        audit_once(db, &caller, checks, "metadata.create");
        if !meta::ARTIFACT_KINDS.contains(&kind) {
            return Err(ApiError::invalid(
                "kind",
                format!("Unsupported kind '{kind}'"),
            ));
        }
        let diagnostics = validate_artifact(&artifact);
        if !diagnostics.is_empty() {
            return Ok((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({
                    "error": "Artifact does not match the metadata schema",
                    "diagnostics": diagnostics,
                })),
            ));
        }
        let stored = store(&db_state).load(db)?;
        assert_name_conflicts(
            &db_state,
            db,
            &caller,
            kind,
            name,
            Some(&artifact_app(&artifact)),
            &stored,
            DesignChange::Edit,
        )?;
        if stored.iter().any(|item| same_identity(item, &artifact)) {
            return Err(ApiError::conflict(
                "exists",
                format!("Artifact '{name}' already exists"),
            ));
        }
        apply_candidate(
            &db_state,
            db,
            &caller,
            stored,
            {
                let mut next = store(&db_state).load(db)?;
                next.push(artifact.clone());
                next
            },
            checks,
        )?;
        Ok((
            StatusCode::CREATED,
            Json(json!({ "ok": true, "artifact": artifact, "errors": [] })),
        ))
    })
    .await
}

async fn upsert_artifact(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path((kind, name)): Path<(String, String)>,
    Query(query): Query<ArtifactQuery>,
    Json(body): Json<Value>,
) -> ApiResult<Response> {
    let db_state = state.clone();
    checked(&state, move |db, checks| {
        let mut caller = caller.clone();
        still_signed_in(db, &mut caller, session.as_ref(), checks)?;
        let (body, kind, name) = (body.clone(), kind.clone(), name.clone());
        let query = query.clone();
        let mut artifact = body;
        if let Some(object) = artifact.as_object_mut() {
            object.insert("kind".into(), json!(kind));
            object.insert("name".into(), json!(name));
            if kind == "app" && object.get("models").is_none() {
                object.insert("models".into(), json!([]));
            }
            if let Some(app) = &query.app
                && object.get("app").is_none()
            {
                object.insert("app".into(), json!(app));
            }
            if let Some(model) = &query.model
                && object.get("model").is_none()
            {
                object.insert("model".into(), json!(model));
            }
        }
        if !meta::ARTIFACT_KINDS.contains(&kind.as_str()) {
            return Err(ApiError::invalid(
                "kind",
                format!("Unsupported kind '{kind}'"),
            ));
        }
        assert_placement(&artifact)?;
        if kind == "app"
            && !caller.is_owner
            && store(&db_state)
                .load(db)?
                .iter()
                .all(|item| item.get("name").and_then(Value::as_str) != Some(name.as_str()))
        {
            return Err(refusal(db, &caller, Some(name.as_str())));
        }
        require_design(&db_state, db, &caller, &artifact_app(&artifact), false)?;
        audit_once(db, &caller, checks, "metadata.upsert");
        let stored = store(&db_state).load(db)?;
        let mut diagnostics = validate_artifact(&artifact);
        meta::forgive_stored_versions(&mut diagnostics, &artifact, &stored);
        if !diagnostics.is_empty() {
            return Ok((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({
                    "error": "Artifact does not match the metadata schema",
                    "diagnostics": diagnostics,
                })),
            )
                .into_response());
        }
        assert_name_conflicts(
            &db_state,
            db,
            &caller,
            &kind,
            &name,
            Some(&artifact_app(&artifact)),
            &stored,
            DesignChange::Edit,
        )?;
        let matches: Vec<&Value> = stored
            .iter()
            .filter(|item| {
                item.get("kind").and_then(Value::as_str) == Some(kind.as_str())
                    && item.get("name").and_then(Value::as_str) == Some(name.as_str())
            })
            .collect();
        if matches.len() > 1 && query.app.is_none() {
            return Err(ApiError::conflict(
                "ambiguous",
                format!("Lookup of {kind} '{name}' is ambiguous; name the app and model"),
            ));
        }
        if let Some(existing) = stored.iter().find(|item| same_identity(item, &artifact))
            && kind == "app"
        {
            assert_licensed_models(Some(existing), &artifact)?;
        }
        let mut next: Vec<Value> = stored
            .iter()
            .filter(|item| !same_identity(item, &artifact))
            .cloned()
            .collect();
        next.push(artifact);
        apply_candidate(&db_state, db, &caller, stored, next, checks)?;
        Ok(Json(json!({ "ok": true, "errors": [] })).into_response())
    })
    .await
}

async fn delete_artifact(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path((kind, name)): Path<(String, String)>,
    Query(query): Query<ArtifactQuery>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    checked(&state, move |db, checks| {
        let mut caller = caller.clone();
        still_signed_in(db, &mut caller, session.as_ref(), checks)?;
        let (kind, name) = (kind.clone(), name.clone());
        if kind == "app" && name == "system" {
            return Err(ApiError::invalid("system", "Cannot delete system app"));
        }
        require_designer(&db_state, db, &caller)?;
        audit_once(db, &caller, checks, "metadata.delete");
        let stored = store(&db_state).load(db)?;
        let matches: Vec<&Value> = stored
            .iter()
            .filter(|item| {
                ArtifactId::of(item).is_some_and(|id| {
                    id.matches_filter(&kind, &name, query.app.as_deref(), query.model.as_deref())
                })
            })
            .collect();
        let requested = query.app.as_deref();
        // A match the caller may not design is refused before any ambiguity is
        // reported, so the answer does not reveal what exists elsewhere.
        if !caller.is_owner
            && matches
                .iter()
                .any(|item| !may_design(&db_state, db, &caller, &artifact_app(item)))
        {
            return Err(refusal(db, &caller, requested));
        }
        if matches.len() > 1 {
            return Err(ApiError::conflict(
                "ambiguous",
                format!("Lookup of {kind} '{name}' is ambiguous; name the app and model"),
            ));
        }
        let Some(existing) = matches.first().copied() else {
            return Err(if caller.is_owner {
                ApiError::not_found()
            } else {
                refusal(db, &caller, requested)
            });
        };
        if kind == "app" && !caller.is_owner {
            return Err(refusal(db, &caller, Some(&name)));
        }
        require_design(&db_state, db, &caller, &artifact_app(existing), false)?;
        let existing_id = ArtifactId::of(existing);
        let next: Vec<Value> = stored
            .iter()
            .filter(|artifact| {
                if ArtifactId::of(artifact) == existing_id {
                    return false;
                }
                !(kind == "app"
                    && artifact.get("app").and_then(Value::as_str) == Some(name.as_str()))
            })
            .cloned()
            .collect();
        let orphaned_tables: Vec<String> = stored
            .iter()
            .filter(|artifact| {
                artifact.get("kind").and_then(Value::as_str) == Some("table")
                    && (ArtifactId::of(artifact) == existing_id
                        || (kind == "app"
                            && artifact.get("app").and_then(Value::as_str) == Some(name.as_str())))
            })
            .filter_map(|artifact| {
                artifact
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        apply_candidate(&db_state, db, &caller, stored, next, checks)?;
        Ok(Json(
            json!({ "ok": true, "errors": [], "orphanedTables": orphaned_tables }),
        ))
    })
    .await
}

#[derive(Clone, Deserialize)]
struct ModelBody {
    label: Option<String>,
    layer: Option<String>,
    license: Option<Value>,
}

async fn put_model(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path((app, model)): Path<(String, String)>,
    Json(body): Json<ModelBody>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    checked(&state, move |db, checks| {
        let mut caller = caller.clone();
        still_signed_in(db, &mut caller, session.as_ref(), checks)?;
        let body = body.clone();
        let (app, model) = (app.clone(), model.clone());
            if app == "system" {
                return Err(ApiError::invalid("system", "Cannot modify system models"));
            }
            require_design(&db_state, db, &caller, &app, false)?;
            audit_once(db, &caller, checks, "metadata.model");
            let layer = body.layer.ok_or_else(|| ApiError::invalid("layer", "layer is required"))?;
            if meta::Layer::parse(&layer).is_none() {
                return Err(ApiError::invalid("layer", format!("Invalid layer '{layer}'")));
            }
            let stored = store(&db_state).load(db)?;
            let Some(manifest) = stored.iter().find(|item| {
                item.get("kind").and_then(Value::as_str) == Some("app")
                    && item.get("name").and_then(Value::as_str) == Some(app.as_str())
            }) else {
                return Err(ApiError::not_found());
            };
            let mut manifest = manifest.clone();
            let models = manifest
                .as_object_mut()
                .unwrap()
                .entry("models")
                .or_insert(json!([]));
            let list = models.as_array_mut().ok_or_else(|| {
                ApiError::invalid("models", "App manifest models must be an array")
            })?;
            let mut changed_layer = true;
            if let Some(existing) = list.iter_mut().find(|item| item.get("name").and_then(Value::as_str) == Some(model.as_str())) {
                changed_layer = existing.get("layer").and_then(Value::as_str) != Some(layer.as_str());
                if existing.get("license").is_some()
                    && (layer != "ISV"
                        || body.license.as_ref().is_some_and(|license| {
                            license.get("vendor") != existing.get("license").and_then(|item| item.get("vendor"))
                        }))
                {
                    return Err(ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "license",
                        "Cannot change an installed license requirement",
                    ));
                }
                if let Some(label) = &body.label {
                    existing["label"] = json!(label);
                }
                existing["layer"] = json!(layer);
                if let Some(license) = &body.license {
                    existing["license"] = license.clone();
                }
            } else {
                let mut entry = json!({ "name": model, "label": body.label.clone().unwrap_or(model.clone()), "layer": layer });
                if let Some(license) = &body.license {
                    entry["license"] = license.clone();
                }
                list.push(entry);
            }
            let next: Vec<Value> = stored
                .iter()
                .map(|artifact| {
                    if artifact.get("kind").and_then(Value::as_str) == Some("app")
                        && artifact.get("name").and_then(Value::as_str) == Some(app.as_str())
                    {
                        manifest.clone()
                    } else if changed_layer
                        && artifact.get("app").and_then(Value::as_str) == Some(app.as_str())
                        && artifact.get("model").and_then(Value::as_str) == Some(model.as_str())
                    {
                        let mut updated = artifact.clone();
                        updated["layer"] = json!(layer);
                        updated
                    } else {
                        artifact.clone()
                    }
                })
                .collect();
            apply_candidate(&db_state, db, &caller, stored, next, checks)?;
            Ok(Json(json!({ "ok": true, "errors": [] })))
    })
    .await
}

async fn delete_model(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path((app, model)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    checked(&state, move |db, checks| {
        let mut caller = caller.clone();
        still_signed_in(db, &mut caller, session.as_ref(), checks)?;
        let (app, model) = (app.clone(), model.clone());
        if app == "system" {
            return Err(ApiError::invalid("system", "Cannot modify system models"));
        }
        require_design(&db_state, db, &caller, &app, false)?;
        audit_once(db, &caller, checks, "metadata.model");
        let stored = store(&db_state).load(db)?;
        if stored.iter().any(|artifact| {
            artifact.get("kind").and_then(Value::as_str) == Some("app")
                && artifact.get("name").and_then(Value::as_str) == Some(app.as_str())
                && artifact
                    .get("models")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .any(|item| {
                        item.get("name").and_then(Value::as_str) == Some(model.as_str())
                            && item.get("license").is_some()
                    })
        }) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "license",
                "Cannot remove a licensed model through ordinary customization",
            ));
        }
        let next: Vec<Value> = stored
            .iter()
            .filter(|artifact| {
                !(artifact.get("app").and_then(Value::as_str) == Some(app.as_str())
                    && artifact.get("model").and_then(Value::as_str) == Some(model.as_str()))
            })
            .map(|artifact| {
                if artifact.get("kind").and_then(Value::as_str) == Some("app")
                    && artifact.get("name").and_then(Value::as_str) == Some(app.as_str())
                {
                    let mut manifest = artifact.clone();
                    if let Some(models) = manifest.get_mut("models").and_then(Value::as_array_mut) {
                        models.retain(|item| {
                            item.get("name").and_then(Value::as_str) != Some(model.as_str())
                        });
                    }
                    manifest
                } else {
                    artifact.clone()
                }
            })
            .collect();
        apply_candidate(&db_state, db, &caller, stored, next, checks)?;
        Ok(Json(json!({ "ok": true, "errors": [] })))
    })
    .await
}

async fn reload(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            if !caller.is_owner {
                return Err(refusal(db, &caller, None));
            }
            let tx = recheck::write_tx(
                &db_state.instance.state_dir,
                "reload",
                db,
                owner_need(&caller),
            )?;
            owner_access(&tx, &caller, "metadata.reload");
            let registry = store(&db_state)
                .rebuild(&tx)
                .map_err(|errors| ApiError::invalid("metadata", errors[0].error.clone()))?;
            tx.commit()?;
            Ok(Json(json!({
                "ok": true,
                "apps": registry.loaded_apps(),
                "errors": [],
            })))
        })
        .await
}

#[derive(Deserialize)]
struct PurgeBody {
    confirmation: Option<String>,
}

async fn list_orphans(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            if !caller.is_owner {
                return Err(refusal(db, &caller, None));
            }
            if db_state.instance.environment != crate::access::Environment::Dev {
                return Err(refusal(db, &caller, None));
            }
            owner_access(db, &caller, "metadata.orphans");
            let orphans: Vec<Value> = crate::data::orphans::list_orphans(db)?
                .into_iter()
                .map(|orphan| {
                    json!({
                        "name": orphan.name,
                        "app": orphan.app,
                        "recordedAt": orphan.recorded_at,
                        "rowCount": orphan.row_count,
                    })
                })
                .collect();
            Ok(Json(json!({ "orphans": orphans })))
        })
        .await
}

async fn purge_orphan(
    State(state): State<AppState>,
    caller: Caller,
    Path(table): Path<String>,
    Json(body): Json<PurgeBody>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            if !caller.is_owner {
                return Err(refusal(db, &caller, None));
            }
            if db_state.instance.environment != crate::access::Environment::Dev {
                return Err(refusal(db, &caller, None));
            }
            if !crate::data::orphans::is_plain_ident(&table) || is_protected_table(&table) {
                return Err(ApiError::invalid(
                    "framework",
                    "Framework tables cannot be purged",
                ));
            }
            if body.confirmation.as_deref() != Some(table.as_str()) {
                return Err(ApiError::invalid(
                    "confirmation",
                    format!("Type '{table}' to confirm permanent data deletion"),
                ));
            }
            let tx = recheck::write_tx(
                &db_state.instance.state_dir,
                "purge",
                db,
                owner_need(&caller),
            )?;
            let stored = store(&db_state).load(&tx)?;
            if stored.iter().any(|artifact| {
                artifact.get("kind").and_then(Value::as_str) == Some("table")
                    && artifact
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| name.eq_ignore_ascii_case(&table))
            }) {
                return Err(ApiError::conflict(
                    "active",
                    "The table is still active metadata and cannot be purged",
                ));
            }
            let orphaned: i64 = tx.query_row(
                "SELECT count(*) FROM FW_OrphanTable WHERE name = ?1 COLLATE NOCASE",
                [&table],
                |row| row.get(0),
            )?;
            if orphaned == 0 {
                return Err(ApiError::invalid(
                    "orphan",
                    "Only recorded orphan tables can be purged",
                ));
            }
            let app: Option<String> = tx.query_row(
                "SELECT app FROM FW_OrphanTable WHERE name = ?1 COLLATE NOCASE",
                [&table],
                |row| row.get(0),
            )?;
            crate::data::orphans::drop_orphan_table(&tx, &table)?;
            tx.execute(
                "DELETE FROM FW_OrphanTable WHERE name = ?1 COLLATE NOCASE",
                [&table],
            )?;
            tx.execute(
                "INSERT INTO FW_Audit(account_id, app, operation, revision, outcome) VALUES(?1, ?2, 'metadata.purge', (SELECT revision FROM FW_Revision WHERE id=1), 'success')",
                rusqlite::params![caller.account_id, app],
            )?;
            tx.commit()?;
            Ok(Json(json!({ "ok": true, "droppedTables": [table] })))
        })
        .await
}

fn owner_need(caller: &Caller) -> Need<'static> {
    Need {
        account_id: caller.account_id,
        owner: true,
        session: None,
    }
}

fn is_protected_table(name: &str) -> bool {
    name.len() >= 3 && name[..3].eq_ignore_ascii_case("fw_")
        || name.eq_ignore_ascii_case("web_identity")
        || name.len() >= 7 && name[..7].eq_ignore_ascii_case("sqlite_")
}

fn apply_candidate(
    state: &AppState,
    db: &mut Connection,
    caller: &Caller,
    before: Vec<Value>,
    after: Vec<Value>,
    checks: &mut ScriptChecks,
) -> ApiResult<()> {
    if owner_only_diff(&before, &after) && !caller.is_owner {
        return Err(refusal(db, caller, None));
    }
    if let Err(errors) = meta::build_registry(&after) {
        let message = if caller.is_owner {
            errors
                .first()
                .map(|item| item.error.clone())
                .unwrap_or_else(|| "Invalid metadata".into())
        } else {
            let registry = load_registry(state, db, caller)?;
            let read = caller_scope(state, db, caller, &registry);
            let errors = meta::preview_registry(&read.world(&after)).1;
            read.own_errors(&errors, &after)
                .into_iter()
                .next()
                .map_or_else(|| OUTSIDE_CONFLICT.into(), |item| item.error)
        };
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "metadata",
            message,
        ));
    }
    let change_set = json!({
        "version": 1,
        "baseRevision": metadata_revision(&before),
        "source": "designer",
        "operations": candidate_operations(&before, &after)
    });
    let preview = meta::ChangeSetPreview {
        valid: true,
        base_revision: metadata_revision(&before),
        workspace_revision: metadata_revision(&before),
        next_revision: metadata_revision(&after),
        diagnostics: vec![],
        registry_errors: vec![],
        warnings: vec![],
        diff: artifact_diff(&before, &after),
        schema_effects: schema_effects(&before, &after),
        destructive: false,
        candidate_artifacts: after,
        function_fields: Default::default(),
    };
    seam::run(&state.instance.state_dir, "designer", db);
    let applied = store(state).apply_checked_with(
        db,
        caller.account_id,
        "designer",
        &change_set,
        &preview,
        &|tx, stored| {
            let after = &preview.candidate_artifacts;
            still_allowed(state, tx, caller, stored, after, DesignChange::Edit)
        },
        Some(checks),
        |_| Ok(()),
    );
    applied.map_err(|error| match error {
        meta::ApplyError::Refused => refusal(db, caller, None),
        meta::ApplyError::StaleRevision => ApiError::conflict(
            "stale_revision",
            "Workspace changed; validate the change set again",
        ),
        // A stored orphan table that no longer fits the artifact: the message
        // names the table, the reason and the fix.
        meta::ApplyError::Hook(refusal) if refusal.conflict => {
            ApiError::conflict("orphan", refusal.message)
        }
        meta::ApplyError::Script(message) => apply_script_refused(caller, message),
        meta::ApplyError::ScriptUnavailable => script_unavailable(),
        meta::ApplyError::ScriptPending => pending(),
        _ => ApiError::internal(),
    })?;
    Ok(())
}

fn artifact_diff(before: &[Value], after: &[Value]) -> Vec<meta::ArtifactDiff> {
    let mut diff = Vec::new();
    for artifact in before {
        let Some(id) = ArtifactId::of(artifact) else {
            continue;
        };
        if !after
            .iter()
            .any(|item| ArtifactId::of(item).as_ref() == Some(&id))
        {
            diff.push(meta::ArtifactDiff {
                op: "delete".into(),
                kind: id.kind.clone(),
                name: id.name.clone(),
                high_risk: Some(
                    id.kind == "table"
                        || id.kind == "app"
                        || is_executable_kind(&id.kind)
                        || is_security_kind(&id.kind),
                ),
                before: Some(json!({ "app": id.app, "model": id.model })),
                after: None,
            });
        }
    }
    for artifact in after {
        let Some(id) = ArtifactId::of(artifact) else {
            continue;
        };
        let existed = before
            .iter()
            .any(|item| ArtifactId::of(item).as_ref() == Some(&id));
        if !existed {
            diff.push(meta::ArtifactDiff {
                op: "create".into(),
                kind: id.kind.clone(),
                name: id.name.clone(),
                high_risk: Some(is_executable_kind(&id.kind) || is_security_kind(&id.kind)),
                before: None,
                after: Some(json!({ "app": id.app, "model": id.model })),
            });
        } else if let Some(previous) = before
            .iter()
            .find(|item| ArtifactId::of(item).as_ref() == Some(&id))
            && previous != artifact
        {
            diff.push(meta::ArtifactDiff {
                op: "update".into(),
                kind: id.kind.clone(),
                name: id.name.clone(),
                high_risk: Some(is_executable_kind(&id.kind) || is_security_kind(&id.kind)),
                before: Some(json!({ "app": id.app, "model": id.model })),
                after: Some(json!({ "app": id.app, "model": id.model })),
            });
        }
    }
    diff
}

fn candidate_operations(before: &[Value], after: &[Value]) -> Vec<Value> {
    let mut operations = Vec::new();
    for artifact in before {
        let Some(id) = ArtifactId::of(artifact) else {
            continue;
        };
        if !after
            .iter()
            .any(|item| ArtifactId::of(item).as_ref() == Some(&id))
        {
            operations.push(json!({
                "op": "delete",
                "kind": id.kind,
                "name": id.name,
                "artifact": artifact,
            }));
        }
    }
    for artifact in after {
        let Some(id) = ArtifactId::of(artifact) else {
            continue;
        };
        let previous = before
            .iter()
            .find(|item| ArtifactId::of(item).as_ref() == Some(&id));
        match previous {
            None => operations.push(json!({
                "op": "upsert",
                "kind": id.kind,
                "name": id.name,
                "artifact": artifact,
            })),
            Some(previous) if previous != artifact => operations.push(json!({
                "op": "update",
                "kind": id.kind,
                "name": id.name,
                "artifact": artifact,
            })),
            _ => {}
        }
    }
    operations
}

fn schema_effects(before: &[Value], after: &[Value]) -> Vec<meta::SchemaEffect> {
    let mut effects = Vec::new();
    for artifact in after {
        if artifact.get("kind").and_then(Value::as_str) == Some("table") {
            let name = artifact.get("name").and_then(Value::as_str).unwrap_or("");
            let existed = before.iter().any(|item| {
                item.get("kind").and_then(Value::as_str) == Some("table")
                    && item.get("name").and_then(Value::as_str) == Some(name)
            });
            effects.push(meta::SchemaEffect {
                effect_type: if existed {
                    "metadata-only".into()
                } else {
                    "create-table".into()
                },
                target: name.into(),
            });
        }
    }
    for artifact in before {
        if artifact.get("kind").and_then(Value::as_str) == Some("table") {
            let name = artifact.get("name").and_then(Value::as_str).unwrap_or("");
            if !after.iter().any(|item| {
                item.get("kind").and_then(Value::as_str) == Some("table")
                    && item.get("name").and_then(Value::as_str) == Some(name)
            }) {
                effects.push(meta::SchemaEffect {
                    effect_type: "orphan-table".into(),
                    target: name.into(),
                });
            }
        }
    }
    effects
}

pub(super) fn script_unavailable() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "script_check_unavailable",
        "The scripts could not be checked right now. Nothing was changed; try again.",
    )
}

/// Makes apply's script check before anyone confirms, when a valid change holds
/// code. Only the Master Admin may publish code, so only their previews run it.
fn check_scripts(
    caller: &Caller,
    read: &DesignerRead,
    preview: &mut meta::ChangeSetPreview,
    checks: &mut ScriptChecks,
) -> ApiResult<()> {
    let stale = || {
        ApiError::conflict(
            "stale_revision",
            "Workspace changed; validate the change set again",
        )
    };
    // A change made during the check may leave no code in this preview.
    if !checks.first_pass() && !checks.same_workspace(&preview.workspace_revision) {
        return Err(stale());
    }
    if !caller.is_owner
        || !preview.valid
        || !preview
            .diff
            .iter()
            .any(|item| is_executable_kind(&item.kind))
    {
        return Ok(());
    }
    if !checks.same_workspace(&preview.workspace_revision) {
        return Err(stale());
    }
    let mut check = |artifacts: &[Value]| -> ApiResult<Vec<(String, String, String)>> {
        match checks.publication(artifacts).ok_or_else(pending)? {
            Ok(()) => Ok(Vec::new()),
            Err(PublicationError::Unavailable) => Err(script_unavailable()),
            Err(PublicationError::Refused(errors)) => Ok(errors
                .into_iter()
                .map(|item| (item.kind, item.name, item.error))
                .collect()),
        }
    };
    let mut errors = check(&preview.candidate_artifacts)?;
    if errors.is_empty() {
        return Ok(());
    }
    // A limited reader hears only what their own part of the metadata says.
    if !read.owner {
        errors = check(&read.world(&preview.candidate_artifacts))?;
        errors.retain(|(kind, name, _)| {
            name.is_empty()
                || preview.candidate_artifacts.iter().any(|artifact| {
                    artifact.get("kind").and_then(Value::as_str) == Some(kind)
                        && artifact.get("name").and_then(Value::as_str) == Some(name)
                        && read.visible(artifact)
                })
        });
    }
    preview.valid = false;
    preview.next_revision = preview.base_revision.clone();
    preview
        .diagnostics
        .extend(errors.iter().map(|(kind, name, message)| {
            meta::SchemaDiagnostic {
                path: format!("/operations/{name}"),
                code: match kind.as_str() {
                    TOO_LARGE => "script_too_large",
                    OUT_OF_MEMORY => "script_out_of_memory",
                    _ => "script_refused",
                }
                .into(),
                message: message.clone(),
            }
        }));
    if errors.is_empty() {
        preview.diagnostics.push(meta::SchemaDiagnostic {
            path: "/".into(),
            code: "metadata_conflict".into(),
            message: OUTSIDE_CONFLICT.into(),
        });
    }
    Ok(())
}

/// A publication can fail on stored code of any app, so only the Master Admin hears
/// which script and line that is.
pub(super) fn apply_script_refused(caller: &Caller, message: String) -> ApiError {
    script_refused(if caller.is_owner {
        message
    } else {
        OUTSIDE_CONFLICT.into()
    })
}

/// Script code that does not load stops the publication. The author's line is shown.
fn script_refused(message: String) -> ApiError {
    ApiError::new(
        axum::http::StatusCode::UNPROCESSABLE_ENTITY,
        "script_refused",
        message,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_errors_hide_other_apps_for_customizers() {
        let read = DesignerRead {
            owner: false,
            customize: HashSet::from(["sales".to_string()]),
            references: HashSet::new(),
        };
        let artifacts = vec![
            json!({"kind":"form","name":"SALES_Form","app":"sales"}),
            json!({"kind":"form","name":"HR_Form","app":"hr"}),
        ];
        let errors = vec![
            meta::RegistryError {
                kind: "form".into(),
                name: "HR_Form".into(),
                error: "hidden".into(),
            },
            meta::RegistryError {
                kind: "form".into(),
                name: "SALES_Form".into(),
                error: "visible".into(),
            },
        ];
        let (visible, hidden) = read.registry_errors(&errors, &artifacts);
        assert!(hidden);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].error, "visible");
    }
}
