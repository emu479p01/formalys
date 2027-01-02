//! AI credential management and metadata tools.
use super::designer;
use crate::js::check::{ScriptChecks, checked, pending};
use crate::{
    access::{self, DesignChange},
    ai::{
        bearer::{self, Bearer},
        mcp::{self, Tool},
        proposals::{self, Proposal},
        results, schemas,
        tokens::{self, CreateToken},
    },
    auth::{self, Caller, SessionBinding, client_address::ClientAddress},
    http::{
        error::{ApiError, ApiResult},
        guard,
        state::AppState,
    },
    meta,
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use rusqlite::{Connection, TransactionBehavior};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/system/ai-tokens", get(list_tokens).post(create_token))
        .route("/api/system/ai-tokens/{id}/revoke", post(revoke_token))
        .route("/api/v1/ai/capabilities", get(capabilities))
        .route("/api/v1/ai/schemas/artifact", get(artifact_schema))
        .route("/api/v1/ai/schemas/change-set", get(change_set_schema))
        .route("/api/v1/ai/workspace", get(workspace))
        .route("/api/designer/ai-proposals", get(list_proposals))
        .route(
            "/api/designer/ai-proposals/{id}/approve",
            post(approve_proposal),
        )
        .route(
            "/api/designer/ai-proposals/{id}/reject",
            post(reject_proposal),
        )
        .route("/api/designer/ai-proposals/{id}", delete(delete_proposal))
        .route("/mcp", get(mcp_get))
        .merge(
            Router::new()
                .route("/mcp", post(mcp_post))
                .route("/api/v1/ai/change-sets/validate", post(validate_change_set))
                .route("/api/v1/ai/proposals", post(propose_change_set))
                .layer(DefaultBodyLimit::max(designer::DESIGNER_BODY)),
        )
}

async fn list_tokens(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        session_work(
            &state,
            caller,
            session,
            "ai.token.list",
            |db, caller, owner| tokens::list(db, caller.account_id, owner),
        )
        .await?,
    ))
}

async fn create_token(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    via: Option<Extension<auth::store::SessionVia>>,
    Json(body): Json<CreateToken>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let context = state.clone();
    let value = session_work(
        &state,
        caller,
        session,
        "ai.token.create",
        move |db, caller, _| {
            auth::fresh_sign_in(caller, auth::request_via(via.as_ref().map(|v| &v.0))?)?;
            let registry = state_registry(&context, db)?;
            tokens::create(db, caller.account_id, body, |app| {
                app != "system"
                    && registry.app(app).is_some()
                    && designer::may_change(
                        &context,
                        db,
                        caller,
                        app,
                        false,
                        DesignChange::ConfirmedPackage,
                    )
            })
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(value)))
}

async fn revoke_token(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        session_work(
            &state,
            caller,
            session,
            "ai.token.revoke",
            move |db, caller, owner| {
                if tokens::creator(db, id)?.is_some_and(|creator| {
                    !auth::store::may_change_account(db, caller.account_id, creator)
                        .unwrap_or(false)
                }) {
                    return Err(ApiError::forbidden());
                }
                tokens::revoke(db, caller.account_id, owner, id)
            },
        )
        .await?,
    ))
}

fn state_registry(
    state: &AppState,
    db: &Connection,
) -> ApiResult<std::sync::Arc<crate::meta::Registry>> {
    designer::store(state)
        .ensure_loaded(db)
        .map_err(|_| ApiError::forbidden())
}

/// True when the app exists in this instance's registry.
pub(crate) fn app_exists(state: &AppState, db: &Connection, app: &str) -> bool {
    state_registry(state, db).is_ok_and(|registry| registry.app(app).is_some())
}

async fn session_work<T: Send + 'static>(
    state: &AppState,
    mut caller: Caller,
    session: Option<Extension<SessionBinding>>,
    operation: &'static str,
    work: impl FnOnce(&Connection, &Caller, bool) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    state
        .db(move |db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let result = (|| {
                let owner = tokens::session_owner(&tx, &caller, session.as_ref().map(|s| &s.0))?;
                caller.is_owner = owner;
                if !owner && !access::has_any_customize(&tx, caller.account_id, false) {
                    return Err(ApiError::forbidden());
                }
                work(&tx, &caller, owner)
            })();
            finish(&tx, Some(caller.account_id), operation, &result)?;
            tx.commit()?;
            result
        })
        .await
}

fn finish<T>(
    db: &Connection,
    actor: Option<i64>,
    operation: &str,
    result: &ApiResult<T>,
) -> ApiResult<()> {
    if let Err(err) = result
        && err.status.is_server_error()
    {
        return Err(err.clone());
    }
    tokens::audit(
        db,
        actor,
        operation,
        if result.is_ok() { "success" } else { "denied" },
    )
}

async fn bearer_work<T: Send + 'static>(
    state: &AppState,
    headers: HeaderMap,
    source: ClientAddress,
    scope: Option<&'static str>,
    operation: &'static str,
    work: impl FnOnce(&Connection, &Bearer) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    let mut work = Some(work);
    bearer_checked(
        state,
        headers,
        source,
        scope,
        operation,
        move |db, token, _| work.take().ok_or_else(ApiError::internal)?(db, token),
    )
    .await
}

/// [`bearer_work`] for work that may stage script code: it runs again after the
/// check, and a pass that waits for one writes nothing.
async fn bearer_checked<T: Send + 'static>(
    state: &AppState,
    headers: HeaderMap,
    source: ClientAddress,
    scope: Option<&'static str>,
    operation: &'static str,
    mut work: impl FnMut(&Connection, &Bearer, &mut ScriptChecks) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    let context = state.clone();
    checked(state, move |db, checks| {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let credential = bearer::lookup(&tx, &headers)?;
        let key = credential.as_ref().map_or_else(
            || format!("ai:source:{}", source.0),
            bearer::Credential::rate_key,
        );
        let actor = credential.as_ref().map(bearer::Credential::actor);
        let mut counted = false;
        let result = (|| {
            if auth::store::source_delay_secs(&tx, &key)? > 0 {
                return Err(tokens::throttled());
            }
            let token = credential
                .ok_or_else(ApiError::unauthenticated)?
                .authorize(&tx, || state_registry(&context, &tx), scope)?;
            if matches!(scope, Some("validate" | "propose")) {
                auth::store::record_source_failure(&tx, &key)?;
                counted = true;
            }
            token.mark_used(&tx)?;
            work(&tx, &token, checks)
        })();
        // Dropping the transaction undoes what this pass wrote.
        if checks.waiting() {
            return result;
        }
        if !counted
            && result
                .as_ref()
                .is_err_and(|err| err.status != StatusCode::TOO_MANY_REQUESTS)
        {
            auth::store::record_source_failure(&tx, &key)?;
        }
        finish(&tx, actor, operation, &result)?;
        tx.commit()?;
        result
    })
    .await
}

fn capabilities_for(token: &Bearer) -> Value {
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "changeSetVersion": 1,
        "scopes": token.scopes,
        "apps": token.apps,
        "apply": false,
        "businessData": false,
        "executableArtifacts": true,
    })
}

async fn capabilities(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    bearer_work(
        &state,
        headers,
        source,
        Some("inspect"),
        "ai.capabilities",
        |_, token| Ok(Json(capabilities_for(token))),
    )
    .await
}

fn schema_for(name: &str) -> Value {
    meta::schema_document()[name].clone()
}

async fn artifact_schema(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    bearer_work(
        &state,
        headers,
        source,
        Some("inspect"),
        "ai.artifact_schema",
        |_, _| Ok(Json(schema_for("metadataArtifactSchema"))),
    )
    .await
}

async fn change_set_schema(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    bearer_work(
        &state,
        headers,
        source,
        Some("inspect"),
        "ai.change_set_schema",
        |_, _| Ok(Json(schema_for("metadataChangeSetSchema"))),
    )
    .await
}

#[derive(Default, Deserialize)]
struct WorkspaceQuery {
    app: Option<String>,
    model: Option<String>,
    kind: Option<String>,
    cursor: Option<String>,
    limit: Option<String>,
}

fn workspace_for(
    state: &AppState,
    db: &Connection,
    token: &Bearer,
    query: WorkspaceQuery,
) -> ApiResult<Value> {
    if query
        .app
        .as_ref()
        .is_some_and(|app| !token.apps.contains(app))
    {
        return Err(ApiError::forbidden());
    }
    let stored = designer::store(state).load(db)?;
    let in_scope = |artifact: &Value| token.apps.contains(&designer::artifact_app(artifact));
    let revision = crate::meta::scoped_revision(&stored, &in_scope);
    let artifacts: Vec<_> = stored
        .iter()
        .filter(|artifact| {
            in_scope(artifact)
                && query
                    .app
                    .as_ref()
                    .is_none_or(|app| *app == designer::artifact_app(artifact))
                && query
                    .model
                    .as_deref()
                    .is_none_or(|model| artifact["model"].as_str() == Some(model))
                && query
                    .kind
                    .as_deref()
                    .is_none_or(|kind| artifact["kind"].as_str() == Some(kind))
        })
        .collect();
    let cursor = query
        .cursor
        .as_deref()
        .and_then(|raw| raw.parse::<usize>().ok())
        .unwrap_or(0);
    let limit = query
        .limit
        .as_deref()
        .and_then(|raw| raw.parse::<usize>().ok())
        .unwrap_or(100)
        .clamp(1, 500);
    let total = artifacts.len();
    let next = cursor.saturating_add(limit);
    Ok(json!({
        "revision": revision,
        "artifacts": artifacts.into_iter().skip(cursor).take(limit).map(designer::safe_artifact).collect::<Vec<_>>(),
        "nextCursor": (next < total).then(|| next.to_string()),
        "total": total,
    }))
}

async fn workspace(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
    Query(query): Query<WorkspaceQuery>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    bearer_work(
        &state,
        headers,
        source,
        Some("inspect"),
        "ai.workspace",
        move |db, token| workspace_for(&context, db, token, query).map(Json),
    )
    .await
}

fn outside_conflict() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "metadata_conflict",
        designer::OUTSIDE_CONFLICT,
    )
}

fn scoped_operation_apps(
    body: &Value,
    stored: &[Value],
    scope: &BTreeSet<String>,
) -> ApiResult<BTreeSet<String>> {
    let mut apps = BTreeSet::new();
    let Some(operations) = body["operations"].as_array() else {
        return Ok(apps);
    };
    for operation in operations {
        let kind = operation["kind"].as_str();
        let name = operation["name"].as_str();
        if name.is_some_and(|name| name.to_ascii_uppercase().starts_with("FW_")) {
            return Err(outside_conflict());
        }
        let existing = stored
            .iter()
            .filter(|artifact| artifact["name"].as_str() == name);
        if operation["op"] == "upsert" {
            let app = designer::artifact_app(&operation["artifact"]);
            if !scope.contains(&app)
                || existing
                    .into_iter()
                    .any(|artifact| !scope.contains(&designer::artifact_app(artifact)))
            {
                return Err(outside_conflict());
            }
            apps.insert(app);
        } else if operation["op"] == "delete" {
            let targets: Vec<_> = existing
                .filter(|artifact| artifact["kind"].as_str() == kind)
                .filter(|artifact| {
                    meta::placed(
                        artifact,
                        operation["app"].as_str(),
                        operation["model"].as_str(),
                    )
                })
                .map(designer::artifact_app)
                .collect();
            if targets.is_empty() || targets.iter().any(|app| !scope.contains(app)) {
                return Err(outside_conflict());
            }
            apps.extend(targets);
        }
    }
    Ok(apps)
}

fn artifact_changes<'a>(
    before: &'a [Value],
    after: &'a [Value],
) -> Vec<(meta::ArtifactId, Option<&'a Value>, Option<&'a Value>)> {
    let index = |values: &'a [Value]| -> std::collections::BTreeMap<_, _> {
        values
            .iter()
            .filter_map(|value| meta::ArtifactId::of(value).map(|id| (id.key(), (id, value))))
            .collect()
    };
    let before = index(before);
    let after = index(after);
    before
        .keys()
        .chain(after.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|key| {
            let old = before.get(key);
            let new = after.get(key);
            if old == new {
                return None;
            }
            let id = new.or(old)?.0.clone();
            Some((
                id,
                old.map(|(_, value)| *value),
                new.map(|(_, value)| *value),
            ))
        })
        .collect()
}

fn changed_apps(before: &[Value], after: &[Value]) -> BTreeSet<String> {
    artifact_changes(before, after)
        .into_iter()
        .map(|(id, _, _)| id.app)
        .collect()
}

fn review_artifacts(before: &[Value], after: &[Value]) -> Value {
    Value::Array(artifact_changes(before, after).into_iter().map(|(id, old, new)| {
        let op = match (old, new) {
            (None, _) => "create",
            (_, None) => "delete",
            _ => "update",
        };
        json!({
            "op": op, "kind": id.kind, "name": id.name, "app": id.app,
            "model": (!id.model.is_empty()).then_some(id.model),
            "before": old.map(designer::safe_artifact), "after": new.map(designer::safe_artifact),
        })
    }).collect())
}

fn stage(
    state: &AppState,
    db: &Connection,
    token: &Bearer,
    change_set: Value,
    persist: bool,
    checks: &mut ScriptChecks,
) -> ApiResult<(StatusCode, Value)> {
    proposals::enabled(state)?;
    let caller = Caller {
        account_id: token.account_id,
        email: String::new(),
        is_owner: token.owner,
        signed_in_at: 0,
    };
    let stored = designer::store(state).load(db)?;
    let diagnostics = meta::validate_change_set_operations(&change_set, &stored);
    if !diagnostics.is_empty() {
        let revision = proposal_revision(&stored, &token.apps);
        return Ok((
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({
                "valid": false, "baseRevision": revision, "nextRevision": revision,
                "diagnostics": diagnostics, "registryErrors": [], "warnings": [],
                "diff": [], "schemaEffects": [], "destructive": false
            }),
        ));
    }
    let mut apps = scoped_operation_apps(&change_set, &stored, &token.apps)?;
    let mut preview = designer::ai_preview(state, db, &caller, &change_set, &stored, &token.apps)?;
    designer::ai_check_scripts(&caller, &token.apps, &mut preview, checks)?;
    if !preview.valid {
        // Only the generic answer: nothing of the token's own to report.
        if preview.registry_errors.is_empty()
            && preview
                .diagnostics
                .iter()
                .all(|item| item.message == designer::OUTSIDE_CONFLICT)
        {
            return Err(outside_conflict());
        }
        // An invalid candidate can inherit differences from its reduced diagnostic
        // workspace. Never publish those diffs or schema effects.
        preview.diff.clear();
        preview.schema_effects.clear();
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, json!(preview)));
    }
    apps.extend(changed_apps(&stored, &preview.candidate_artifacts));
    if !apps.is_subset(&token.apps) {
        return Err(outside_conflict());
    }
    let affected_names: BTreeSet<_> = preview
        .candidate_artifacts
        .iter()
        .filter(|artifact| apps.contains(&designer::artifact_app(artifact)))
        .filter_map(|artifact| artifact["name"].as_str())
        .collect();
    preview.warnings.retain(|warning| {
        affected_names.iter().any(|name| {
            warning.path.starts_with(&format!("/artifacts/{name}/"))
                || warning.path == format!("/operations/{name}")
        })
    });
    if !persist {
        return Ok((StatusCode::OK, json!(preview)));
    }
    if preview.diff.is_empty() || apps.is_empty() {
        return Err(ApiError::invalid(
            "empty_proposal",
            "A proposal must change the workspace",
        ));
    }
    let record = proposals::Preview {
        revision: proposal_revision(&stored, &apps),
        apps,
        owner_only: meta::owner_only_diff(&stored, &preview.candidate_artifacts),
        executable_changes: meta::executable_changes(&stored, &preview.candidate_artifacts),
        function_fields: preview.function_fields.clone(),
        public: preview,
    };
    let value = proposals::create(db, token.account_id, token.source, &change_set, &record)?;
    Ok((StatusCode::CREATED, value))
}

fn proposal_revision(stored: &[Value], apps: &BTreeSet<String>) -> String {
    proposals::revision(stored, apps, designer::artifact_app)
}

fn ai_json(body: Result<Json<Value>, JsonRejection>) -> ApiResult<Value> {
    body.map(|Json(value)| value).map_err(|error| {
        ApiError::new(
            error.status(),
            "invalid_json",
            "Provide a valid JSON change set",
        )
    })
}

async fn validate_change_set(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
    body: Result<Json<Value>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let context = state.clone();
    let body = ai_json(body);
    bearer_checked(
        &state,
        headers,
        source,
        Some("validate"),
        "ai.changeset.validate",
        move |db, token, checks| {
            stage(&context, db, token, body.clone()?, false, checks)
                .map(|(status, value)| (status, Json(value)))
        },
    )
    .await
}

async fn propose_change_set(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
    body: Result<Json<Value>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let context = state.clone();
    let body = ai_json(body);
    bearer_checked(
        &state,
        headers,
        source,
        Some("propose"),
        "ai.proposal.create",
        move |db, token, checks| {
            stage(&context, db, token, body.clone()?, true, checks)
                .map(|(status, value)| (status, Json(value)))
        },
    )
    .await
}

fn can_review(state: &AppState, db: &Connection, caller: &Caller, proposal: &Proposal) -> bool {
    !proposal.preview.apps.is_empty()
        && proposal
            .preview
            .apps
            .iter()
            .all(|app| designer::may_change(state, db, caller, app, false, DesignChange::Edit))
}

fn proposal_for(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    id: i64,
) -> ApiResult<Proposal> {
    proposals::enabled(state)?;
    let proposal = proposals::get(db, id)?;
    if !can_review(state, db, caller, &proposal) {
        return Err(ApiError::not_found());
    }
    Ok(proposal)
}

async fn list_proposals(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    session_work(
        &state,
        caller,
        session,
        "ai.proposal.list",
        move |db, caller, owner| {
            proposals::enabled(&context)?;
            let stored = designer::store(&context).load(db)?;
            let mut data = Vec::new();
            proposals::list(db, |mut proposal| {
                if !can_review(&context, db, caller, &proposal) {
                    return Ok(());
                }
                let pending = proposal.pending();
                let mut stale = pending
                    && proposal.preview.revision
                        != proposal_revision(&stored, &proposal.preview.apps);
                let mut candidate = Vec::new();
                let artifacts = if pending {
                    match live_proposal_preview(&context, db, caller, &proposal, &stored) {
                        Ok(preview) => {
                            let artifacts =
                                review_artifacts(&stored, &preview.candidate_artifacts);
                            candidate = preview.candidate_artifacts;
                            artifacts
                        }
                        Err(error) if error.status.is_server_error() => return Err(error),
                        Err(_) => {
                            stale = true;
                            json!([])
                        }
                    }
                } else {
                    Value::Null
                };
                // Only for the Master Admin: the grants are theirs alone to know.
                stale = stale
                    || pending
                        && owner
                        && designer::function_fields_changed(
                            db,
                            &proposal.preview.public.diff,
                            &stored,
                            &candidate,
                            &proposal.preview.function_fields,
                        )?;
                if pending && owner {
                    proposal.preview.public.candidate_artifacts = candidate;
                    designer::mark_secret_functions(
                        db,
                        &mut proposal.preview.public,
                        &stored,
                        true,
                    )?;
                }
                let executable = if pending {
                    proposal.preview.executable_changes
                } else {
                    Vec::new()
                };
                data.push(json!({
                    "id": proposal.id,
                    "conversationId": proposal.conversation.filter(|(_, author)| *author == caller.account_id).map(|(id, _)| id),
                    "tokenName": proposal.token_name,
                    "createdBy": proposal.created_by,
                    "status": proposal.status,
                    "createdAt": proposal.created_at,
                    "reviewedBy": proposal.reviewed_by,
                    "reviewedAt": proposal.reviewed_at,
                    "changeSet": proposal.change_set,
                    "preview": proposal.preview.public,
                    "executableChanges": executable,
                    "artifacts": artifacts,
                    "canApprove": pending && !stale && (owner || !proposal.preview.owner_only),
                    "stale": stale,
                }));
                Ok(())
            })?;
            Ok(Json(json!({"data":data})))
        },
    )
    .await
}

async fn reject_proposal(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    session_work(
        &state,
        caller,
        session,
        "ai.proposal.reject",
        move |db, caller, _| {
            proposal_for(&context, db, caller, id)?.require_pending()?;
            proposals::review(db, id, caller.account_id, "rejected", None)?;
            Ok(Json(json!({"ok":true})))
        },
    )
    .await
}

async fn delete_proposal(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    session_work(
        &state,
        caller,
        session,
        "ai.proposal.delete",
        move |db, caller, _| {
            if proposal_for(&context, db, caller, id)?.pending() {
                return Err(ApiError::conflict(
                    "pending",
                    "Review the pending proposal before deleting it",
                ));
            }
            db.execute("DELETE FROM FW_AiProposal WHERE id=?", [id])?;
            Ok(Json(json!({"ok":true})))
        },
    )
    .await
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Approval {
    confirmation: Option<bool>,
    confirm_high_risk: Option<bool>,
}

fn stale_proposal() -> ApiError {
    ApiError::conflict("stale_revision", "Workspace changed; submit a new proposal")
}

fn live_proposal_preview(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    proposal: &Proposal,
    stored: &[Value],
) -> ApiResult<meta::ChangeSetPreview> {
    let mut change_set = proposal.change_set.clone();
    change_set["baseRevision"] = json!(proposal_revision(stored, &proposal.preview.apps));
    scoped_operation_apps(&change_set, stored, &proposal.preview.apps)
        .map_err(|_| stale_proposal())?;
    let preview = designer::ai_preview(
        state,
        db,
        caller,
        &change_set,
        stored,
        &proposal.preview.apps,
    )
    .map_err(|error| {
        if error.status.is_server_error() {
            error
        } else {
            stale_proposal()
        }
    })?;
    if !preview.valid
        || !changed_apps(stored, &preview.candidate_artifacts).is_subset(&proposal.preview.apps)
    {
        return Err(stale_proposal());
    }
    Ok(preview)
}

async fn approve_proposal(
    State(state): State<AppState>,
    caller: Caller,
    session: Option<Extension<SessionBinding>>,
    Path(id): Path<i64>,
    Json(body): Json<Approval>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    checked(&state, move |db, checks| {
        let mut caller = caller.clone();
        let binding = session.as_ref().map(|value| &value.0);
        let result = (|| {
            caller.is_owner = tokens::session_owner(db, &caller, binding)?;
            let proposal = proposal_for(&context, db, &caller, id)?;
            proposal.require_pending()?;
            if proposal.preview.owner_only && !caller.is_owner {
                return Err(ApiError::forbidden());
            }
            if body.confirmation != Some(true) {
                return Err(ApiError::invalid(
                    "confirmation",
                    "Human confirmation is required",
                ));
            }
            let stored = designer::store(&context).load(db)?;
            let revision = proposal_revision(&stored, &proposal.preview.apps);
            if revision != proposal.preview.revision {
                return Err(stale_proposal());
            }
            let preview = live_proposal_preview(&context, db, &caller, &proposal, &stored)?;
            let mut change_set = proposal.change_set.clone();
            change_set["baseRevision"] = json!(revision);
            if preview.diff.iter().any(|item| item.high_risk == Some(true))
                && body.confirm_high_risk != Some(true)
            {
                return Err(ApiError::invalid(
                    "high_risk",
                    "High-risk changes require separate confirmation",
                ));
            }
            let response =
                json!({"ok":true, "revision": preview.next_revision, "diff":preview.diff});
            auth::recheck::seam::run(&context.instance.state_dir, "ai_proposal", db);
            let moved = std::cell::Cell::new(false);
            designer::store(&context)
                .apply_checked_with(
                    db,
                    caller.account_id,
                    "ai",
                    &change_set,
                    &preview,
                    &|tx, before| {
                        tokens::session_owner(tx, &caller, binding)
                            .is_ok_and(|owner| owner == caller.is_owner)
                            && proposals::get(tx, id).is_ok_and(|live| live.pending())
                            && can_review(&context, tx, &caller, &proposal)
                            && designer::still_allowed(
                                &context,
                                tx,
                                &caller,
                                before,
                                &preview.candidate_artifacts,
                                DesignChange::Edit,
                            )
                            && designer::function_fields_changed(
                                tx,
                                &preview.diff,
                                before,
                                &preview.candidate_artifacts,
                                &proposal.preview.function_fields,
                            )
                            .is_ok_and(|changed| {
                                moved.set(changed);
                                !changed
                            })
                    },
                    Some(&mut *checks),
                    |tx| {
                        proposals::review(tx, id, caller.account_id, "approved", Some(&response))?;
                        access::record_audit(
                            tx,
                            Some(caller.account_id),
                            access::ActorVia::Ai,
                            "",
                            "ai.proposal.approve",
                            "success",
                        )
                    },
                )
                .map_err(|error| match error {
                    meta::ApplyError::StaleRevision => stale_proposal(),
                    meta::ApplyError::Refused if moved.get() => stale_proposal(),
                    meta::ApplyError::Refused => ApiError::conflict(
                        "proposal_changed",
                        "Proposal or approval rights changed",
                    ),
                    // The loader names a script of any app.
                    meta::ApplyError::Script(message) => ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "script",
                        if caller.is_owner {
                            message
                        } else {
                            "Executable metadata failed validation".into()
                        },
                    ),
                    meta::ApplyError::ScriptUnavailable => ApiError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "script_check_unavailable",
                        "The scripts could not be checked right now. Try again.",
                    ),
                    meta::ApplyError::ScriptPending => pending(),
                    _ => ApiError::internal(),
                })?;
            Ok(Json(response))
        })();
        if let Err(err) = &result
            && !checks.waiting()
        {
            tokens::audit(
                db,
                Some(caller.account_id),
                "ai.proposal.approve",
                if err.status.is_server_error() {
                    "failed"
                } else {
                    "denied"
                },
            )?;
        }
        result
    })
    .await
}

async fn mcp_get() -> impl IntoResponse {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")])
}

async fn mcp_post(
    State(state): State<AppState>,
    source: ClientAddress,
    headers: HeaderMap,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    let supported = !headers.contains_key("mcp-protocol-version")
        || guard::single(
            &headers,
            header::HeaderName::from_static("mcp-protocol-version"),
        )
        .is_some_and(|version| mcp::PROTOCOLS.contains(&version));
    let request = match body {
        Ok(Json(value)) => {
            mcp::Request::parse(value).map_err(|error| (StatusCode::BAD_REQUEST, error))
        }
        Err(error) => {
            let code = if matches!(error, JsonRejection::JsonSyntaxError(_)) {
                -32700
            } else {
                -32600
            };
            Err((
                error.status(),
                mcp::error(Value::Null, code, "Invalid JSON request"),
            ))
        }
    };
    let call = request
        .as_ref()
        .ok()
        .filter(|request| request.method == "tools/call");
    let tool = call
        .and_then(|request| request.id.as_ref().and(request.params["name"].as_str()))
        .and_then(Tool::from_name);
    let scope = tool.filter(|tool| tool.costly()).map(Tool::scope);
    let error_id = call.and_then(|request| request.id.clone());
    let context = state.clone();
    let result = bearer_checked(
        &state, headers, source, scope, "ai.mcp", move |db, token, checks| {
            if !supported {
                let id = request.clone().ok().and_then(|request| request.id).unwrap_or(Value::Null);
                return Ok((StatusCode::BAD_REQUEST, Json(mcp::error(id, -32602, "Unsupported protocol version"))).into_response());
            }
            let request = match request.clone() {
                Ok(request) => request,
                Err((status, error)) => return Ok((status, Json(error)).into_response()),
            };
            let Some(id) = request.id else {
                // Notifications never execute a tool or return a JSON-RPC response.
                return Ok(StatusCode::ACCEPTED.into_response());
            };
            let response = match request.method.as_str() {
                "initialize" => {
                    let requested = request.params["protocolVersion"].as_str();
                    if requested.is_none() || !request.params["clientInfo"].is_object()
                        || !request.params["capabilities"].is_object()
                    {
                        mcp::error(id, -32602, "Invalid initialize params")
                    } else {
                        let version = requested.filter(|version| mcp::PROTOCOLS.contains(version))
                            .unwrap_or(mcp::PROTOCOLS[0]);
                        mcp::result(id, json!({
                            "protocolVersion": version,
                            "capabilities":{"tools":{}},
                            "serverInfo":{"name":"formalys","version":env!("CARGO_PKG_VERSION")},
                        }))
                    }
                }
                "ping" => mcp::result(id, json!({})),
                "tools/list" => mcp::result(id, mcp::tools()),
                "tools/call" => {
                    let name = request.params["name"].as_str();
                    let args = request.params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                    if name.is_none() || !args.is_object() {
                        mcp::error(id, -32602, "Invalid tool call params")
                    } else if let Some(tool) = tool {
                        if !token.scopes.contains(tool.scope()) {
                            return Err(ApiError::forbidden());
                        }
                        let (status, value) = call_tool(&context, db, token, tool, args, checks)?;
                        mcp::tool_result(id, value, !status.is_success())
                    } else {
                        return Err(ApiError::invalid("unknown_tool", "Unknown tool"));
                    }
                }
                _ => mcp::error(id, -32601, "Method not found"),
            };
            Ok(Json(response).into_response())
        },
    ).await;
    let mut response = match result {
        Ok(response) => response,
        Err(error) => match error_id {
            Some(id) if error.status != StatusCode::UNAUTHORIZED => Json(mcp::tool_result(
                id,
                json!({"code":error.code,"error":error.message}),
                true,
            ))
            .into_response(),
            _ => error.into_response(),
        },
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

pub(crate) fn call_tool(
    state: &AppState,
    db: &Connection,
    token: &Bearer,
    tool: Tool,
    args: Value,
    checks: &mut ScriptChecks,
) -> ApiResult<(StatusCode, Value)> {
    let (status, value) = run_tool(state, db, token, tool, args.clone(), checks)?;
    Ok((status, results::fit(tool, &args, value)))
}

fn run_tool(
    state: &AppState,
    db: &Connection,
    token: &Bearer,
    tool: Tool,
    mut args: Value,
    checks: &mut ScriptChecks,
) -> ApiResult<(StatusCode, Value)> {
    let value = match tool {
        Tool::GetCapabilities => capabilities_for(token),
        Tool::GetArtifactSchema => {
            let kind = match args.get("kind") {
                None | Some(Value::Null) => None,
                Some(kind) => Some(kind.as_str().unwrap_or_default()),
            };
            schemas::artifact(kind).ok_or_else(|| {
                ApiError::invalid(
                    "arguments",
                    "Unknown kind; call get_artifact_schema without kind for the list",
                )
            })?
        }
        Tool::GetChangeSetSchema => schemas::change_set(),
        Tool::ListArtifacts => {
            if let Some(limit) = args["limit"].as_u64() {
                args["limit"] = json!(limit.to_string());
            }
            let query = serde_json::from_value(args)
                .map_err(|_| ApiError::invalid("arguments", "Invalid workspace filters"))?;
            workspace_for(state, db, token, query)?
        }
        Tool::ValidateChangeSet | Tool::ProposeChangeSet => {
            let change_set = args
                .get_mut("changeSet")
                .filter(|value| value.is_object())
                .ok_or_else(|| ApiError::invalid("arguments", "Provide a change set object"))?;
            let change_set = change_set.take();
            let persist = matches!(tool, Tool::ProposeChangeSet);
            let (status, value) = stage(state, db, token, change_set.clone(), persist, checks)?;
            return Ok((status, explained(&change_set, value)));
        }
        Tool::GetProposalStatus => {
            proposals::enabled(state)?;
            let id = args["id"]
                .as_i64()
                .filter(|id| *id > 0)
                .ok_or_else(|| ApiError::invalid("arguments", "Provide a positive proposal ID"))?;
            proposals::status(db, token, id)?
        }
    };
    Ok((StatusCode::OK, value))
}

/// The most errors a refused change set reports to a tool.
const MAX_ERRORS: usize = 10;

/// A refused preview as a tool reports it: a code and short errors by path, taken from what
/// the preview already shows this caller.
fn explained(change_set: &Value, value: Value) -> Value {
    if value["valid"] != false {
        return value;
    }
    let mut errors: Vec<Value> = meta::explain_change_set_operations(change_set)
        .into_iter()
        .map(|item| json!({"path":item.path,"message":item.message}))
        .collect();
    if errors.is_empty() {
        for item in value["diagnostics"].as_array().into_iter().flatten() {
            errors.push(json!({"path":item["path"],"message":item["message"]}));
        }
        for item in value["registryErrors"].as_array().into_iter().flatten() {
            let path = format!("/operations/{}", item["name"].as_str().unwrap_or_default());
            errors.push(json!({"path":path,"message":item["error"]}));
        }
    }
    errors.truncate(MAX_ERRORS);
    let text = errors
        .iter()
        .map(|item| {
            format!(
                "{} {}",
                item["path"].as_str().unwrap_or_default(),
                item["message"].as_str().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    json!({
        "valid": false, "code": "invalid_change_set", "error": text,
        "baseRevision": value["baseRevision"], "errors": errors,
    })
}
