//! Removing an application with its data, in any environment. It is a Master
//! Admin operation of its own: the Designer's rules are not changed by it.
use crate::{
    auth::{self, Caller, SessionBinding, store},
    data::{
        removal::{self, Plan},
        sweep,
    },
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
    js::check::ScriptChecks,
    meta::{self, ChangeSetPreview, Registry, RegistryError},
    system::backup,
};
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    routing::{delete, get},
};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::RefCell;

/// A removal needs a backup made within this many seconds.
const BACKUP_MAX_AGE_SECS: i64 = 15 * 60;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/system/apps/{app}", delete(remove))
        .route("/api/system/apps/{app}/removal", get(preview))
}

#[derive(Deserialize)]
struct RemoveBody {
    #[serde(default)]
    confirmation: String,
    #[serde(default)]
    backup: String,
    /// The `revision` of the look this removal was decided from.
    #[serde(default)]
    revision: Option<Value>,
}

/// The metadata change that removes the app.
struct Change {
    change_set: Value,
    preview: ChangeSetPreview,
}

/// Whether there is such an app to remove.
fn check_app(state: &AppState, db: &Connection, app: &str) -> ApiResult<()> {
    if app == "system" {
        return Err(ApiError::invalid("system", "Cannot delete system app"));
    }
    let registry = super::designer::store(state)
        .ensure_loaded(db)
        .map_err(|_| ApiError::internal())?;
    if registry.app(app).is_none() {
        return Err(ApiError::not_found());
    }
    Ok(())
}

fn change_of(stored: &[Value], app: &str) -> Change {
    let change_set = json!({
        "version": 1,
        "baseRevision": meta::metadata_revision(stored),
        "source": "designer",
        "operations": [{"op": "delete", "kind": "app", "name": app}],
    });
    let preview = meta::preview_change_set(stored, &change_set, true);
    Change {
        change_set,
        preview,
    }
}

/// What keeps the app: metadata that would not load without it, then its data.
/// `after` is the registry of what remains, with what did not load.
fn plan(
    state: &AppState,
    db: &Connection,
    app: &str,
    change: &Change,
    stored: &[Value],
    after: (&Registry, &[RegistryError]),
) -> ApiResult<Plan> {
    let registry = super::designer::store(state)
        .ensure_loaded(db)
        .map_err(|_| ApiError::internal())?;
    let (after_registry, errors) = after;
    let mut plan = removal::plan(
        db,
        &state.instance.state_dir,
        &registry,
        stored,
        &change.preview.candidate_artifacts,
        after_registry,
        app,
    )
    .map_err(|_| ApiError::internal())?;
    let mut broken: Vec<String> = errors
        .iter()
        .map(|error| {
            format!(
                "Without it, the {} '{}' would stop working ({})",
                error.kind, error.name, error.error
            )
        })
        .collect();
    if !change.preview.valid && broken.is_empty() {
        broken = change
            .preview
            .diagnostics
            .iter()
            .map(|item| item.message.clone())
            .collect();
        broken.push("The remaining metadata would not be valid".into());
    }
    plan.blockers.splice(0..0, broken);
    Ok(plan)
}

async fn preview(
    State(state): State<AppState>,
    caller: Caller,
    Path(app): Path<String>,
) -> ApiResult<Json<Value>> {
    let db_state = state.clone();
    state
        .db(move |db| {
            if !store::is_owner(db, caller.account_id)? {
                return Err(ApiError::forbidden());
            }
            check_app(&db_state, db, &app)?;
            let revision = meta::workspace_stamp(db)?;
            let stored = super::designer::store(&db_state).load(db)?;
            let change = change_of(&stored, &app);
            let (after, errors) = meta::preview_registry(&change.preview.candidate_artifacts);
            let plan = plan(&db_state, db, &app, &change, &stored, (&after, &errors))?;
            let tables: Vec<Value> = plan
                .tables
                .iter()
                .map(|(name, records)| json!({"name": name, "records": records}))
                .collect();
            let columns = |items: &[removal::ExtensionField]| -> Vec<Value> {
                items
                    .iter()
                    .map(|item| json!({"table": item.table, "field": item.field, "records": item.records}))
                    .collect()
            };
            let fields = columns(&plan.fields);
            let staying = json!({
                "fields": columns(&plan.staying_fields),
                "documents": plan.staying_documents
                    .iter()
                    .map(|(entity, records)| json!({"entity": entity, "records": records}))
                    .collect::<Vec<_>>(),
            });
            let deleted_entities: Vec<Value> = plan
                .deleted_entities
                .iter()
                .map(|(entity, documents)| json!({"entity": entity, "documents": documents}))
                .collect();
            let code: Vec<Value> = plan
                .code
                .iter()
                .map(|item| json!({"app": item.app, "kind": item.kind, "name": item.name}))
                .collect();
            Ok(Json(json!({
                "fields": fields,
                "deletedEntities": deleted_entities,
                "staying": staying,
                "code": code,
                "revision": revision,
                "app": plan.app,
                "label": plan.label,
                "tables": tables,
                "attachments": plan.attachments,
                "accounts": plan.accounts,
                "blockers": plan.blockers,
            })))
        })
        .await
}

fn denied(db: &Connection, account_id: i64) {
    store::audit(db, Some(account_id), "app.remove", "denied", None);
}

fn backup_required() -> ApiError {
    ApiError::conflict(
        "backup_required",
        "Make a new backup first. The removal needs a verified backup with this application from the last 15 minutes.",
    )
}

fn recent_backup(name: &str) -> bool {
    backup::created_at(name).is_some_and(|at| auth::crypto::now() - at <= BACKUP_MAX_AGE_SECS)
}

async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    via: Option<Extension<store::SessionVia>>,
    session: Option<Extension<SessionBinding>>,
    Path(app): Path<String>,
    Json(body): Json<RemoveBody>,
) -> ApiResult<Json<Value>> {
    let account_id = caller.account_id;
    let checked = if caller.is_owner {
        auth::request_via(via.as_ref().map(|via| &via.0))
            .and_then(|via| auth::fresh_sign_in(&caller, via))
    } else {
        Err(ApiError::forbidden())
    };
    if let Err(refused) = checked {
        state
            .db(move |db| {
                denied(db, account_id);
                Ok(())
            })
            .await?;
        return Err(refused);
    }
    // Held until the work ends, also when the request is cancelled.
    let gate = super::backups::hold_idle(&state, account_id).await?;
    let runs = crate::ai::chat::runs::store_for(&state.instance.state_dir);
    let db_state = state.clone();
    let (name, confirmation, revision) = (app.clone(), body.confirmation, body.revision);
    // The workspace in which the typed name was accepted: only it is removed from.
    let accepted = state
        .db(move |db| {
            check_app(&db_state, db, &name)?;
            if confirmation != name {
                return Err(ApiError::invalid(
                    "confirmation",
                    format!("Type '{name}' to confirm permanent removal"),
                ));
            }
            let stamp = meta::workspace_stamp(db)?;
            if let Some(revision) = revision {
                let Some(seen) = revision.as_i64() else {
                    return Err(ApiError::invalid(
                        "revision",
                        "The revision must be a whole number",
                    ));
                };
                if seen != stamp {
                    return Err(stale());
                }
            }
            Ok(stamp)
        })
        .await?;
    if !recent_backup(&body.backup) {
        return Err(backup_required());
    }
    // The set is checked again in full now, not only remembered as checked.
    let state_dir = state.instance.state_dir.clone();
    let (set, name) = (body.backup.clone(), app.clone());
    let (gate, usable) = tokio::task::spawn_blocking(move || {
        let usable =
            backup::verify(&state_dir, &set).is_ok() && backup::holds_app(&state_dir, &set, &name);
        (gate, usable)
    })
    .await
    .map_err(|_| ApiError::internal())?;
    if !usable {
        return Err(backup_required());
    }
    // The script check of what remains takes seconds: it runs before the lock.
    let db_state = state.clone();
    let (who, name) = (caller.clone(), app.clone());
    let commit_state = state.clone();
    let answer = state
        .beside(
            move |db| {
                let ready = prepare_removal(&db_state, db, &who, &name, accepted);
                Ok((gate, ready))
            },
            move |db, (gate, ready)| {
                let _gate = gate;
                let session = session.as_ref().map(|session| &session.0);
                let ready = match ready {
                    Ok(ready) => ready,
                    Err(error) => {
                        return Err(unprepared(db, &caller, session, accepted, error));
                    }
                };
                remove_now(
                    &commit_state,
                    db,
                    &caller,
                    session,
                    &app,
                    ready,
                    &body.backup,
                )
            },
        )
        .await?;
    runs.recheck(None);
    Ok(Json(answer))
}

/// A removal that is checked and not yet written.
struct Ready {
    change: Change,
    prepared: meta::Prepared,
}

fn blocked(blockers: &[String]) -> ApiError {
    ApiError::conflict("blocked", blockers.join("; "))
}

fn stale() -> ApiError {
    ApiError::conflict("stale_revision", "Workspace changed; try the removal again")
}

fn removal_refused(caller: &Caller, error: meta::ApplyError) -> ApiError {
    match error {
        meta::ApplyError::StaleRevision => stale(),
        meta::ApplyError::Script(message) => super::designer::apply_script_refused(caller, message),
        meta::ApplyError::ScriptUnavailable => super::designer::script_unavailable(),
        _ => ApiError::internal(),
    }
}

fn prepare_removal(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    app: &str,
    accepted: i64,
) -> ApiResult<Ready> {
    auth::recheck::seam::run(&state.instance.state_dir, "app_remove_prepare", db);
    let workspace = meta::read_workspace(db)?;
    if workspace.stamp != accepted {
        return Err(stale());
    }
    check_app(state, db, app)?;
    let change = change_of(&workspace.artifacts, app);
    // Metadata that would not load can never be committed.
    if !change.preview.valid || !change.preview.registry_errors.is_empty() {
        let (after, errors) = meta::preview_registry(&change.preview.candidate_artifacts);
        let found = plan(
            state,
            db,
            app,
            &change,
            &workspace.artifacts,
            (&after, &errors),
        )?;
        return Err(blocked(&found.blockers));
    }
    let applied = meta::Applied {
        account_id: caller.account_id,
        source: "removal",
        change_set: &change.change_set,
        preview: &change.preview,
    };
    let mut checks = ScriptChecks::unlocked(&state.instance.state_dir);
    let prepared = super::designer::store(state)
        .prepare_apply(workspace, &applied, &mut checks)
        .map_err(|error| removal_refused(caller, error))?;
    Ok(Ready { change, prepared })
}

/// Why the preparation failed, told under the database lock after the session,
/// the rights and the workspace were read again.
fn unprepared(
    db: &Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
    accepted: i64,
    error: ApiError,
) -> ApiError {
    if let Err(lost) = super::designer::signed_in_now(db, caller, session) {
        denied(db, caller.account_id);
        return lost;
    }
    match meta::workspace_stamp(db) {
        Ok(stamp) if stamp == accepted => error,
        Ok(_) => stale(),
        Err(failed) => failed.into(),
    }
}

/// One IMMEDIATE transaction: the right and the blockers are read inside it, and
/// metadata, rows and tables go together or not at all.
fn remove_now(
    state: &AppState,
    db: &mut Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
    app: &str,
    ready: Ready,
    backup: &str,
) -> ApiResult<Value> {
    let Ready { change, prepared } = ready;
    auth::recheck::seam::run(&state.instance.state_dir, "app_remove", db);
    let refusal: RefCell<Option<ApiError>> = RefCell::new(None);
    let planned: RefCell<Option<Plan>> = RefCell::new(None);
    let mut removed = removal::Removed::default();
    let dir = state.instance.state_dir.clone();
    let applied = meta::Applied {
        account_id: caller.account_id,
        source: "removal",
        change_set: &change.change_set,
        preview: &change.preview,
    };
    let committed = super::designer::store(state).commit_prepared(
        db,
        prepared,
        &applied,
        &|tx, stored, after| {
            let allowed = (|| -> ApiResult<Plan> {
                auth::still_signed_in(tx, caller, session)?;
                if !crate::access::account_enabled(tx, caller.account_id)
                    || !store::is_owner(tx, caller.account_id)?
                {
                    return Err(ApiError::forbidden());
                }
                if !recent_backup(backup) {
                    return Err(backup_required());
                }
                let plan = plan(state, tx, app, &change, stored, (after, &[]))?;
                if !plan.blockers.is_empty() {
                    return Err(blocked(&plan.blockers));
                }
                Ok(plan)
            })();
            match allowed {
                Ok(plan) => {
                    *planned.borrow_mut() = Some(plan);
                    true
                }
                Err(error) => {
                    *refusal.borrow_mut() = Some(error);
                    false
                }
            }
        },
        |tx| {
            let Some(plan) = planned.borrow_mut().take() else {
                return Err(rusqlite::Error::ExecuteReturnedResults);
            };
            removed = removal::purge(tx, &dir, &plan, auth::crypto::now())?;
            let detail = json!({
                "backup": backup,
                "tables": removed.tables.iter()
                    .map(|(name, deleted)| json!({"name": name, "deleted": deleted}))
                    .collect::<Vec<_>>(),
                "attachments": plan.attachments,
                "accounts": plan.accounts,
            });
            tx.execute(
                "INSERT INTO FW_AppDataAudit(appName, action, detailJson, createdAt, createdBy)
                 SELECT ?1, 'delete', ?2, ?3, email FROM FW_Account WHERE id=?4",
                params![app, detail.to_string(), auth::crypto::now(), caller.account_id],
            )?;
            tx.execute(
                "INSERT INTO FW_Audit(account_id, app, operation, revision, outcome) VALUES(?1, ?2, 'app.remove', (SELECT revision FROM FW_Revision WHERE id=1), 'success')",
                params![caller.account_id, app],
            )?;
            Ok(())
        },
    );
    if let Err(error) = committed {
        return Err(match error {
            meta::ApplyError::Refused => {
                denied(db, caller.account_id);
                refusal.into_inner().unwrap_or_else(ApiError::forbidden)
            }
            other => removal_refused(caller, other),
        });
    }
    // Committed: the files nothing refers to any more.
    let files = sweep::free_now(
        &state.instance.state_dir,
        env!("CARGO_PKG_VERSION"),
        removed.files,
    );
    for line in removal::delete_files(&files) {
        eprintln!("{line}");
    }
    let tables: Vec<Value> = removed
        .tables
        .iter()
        .map(|(name, deleted)| json!({"name": name, "deleted": deleted}))
        .collect();
    Ok(json!({"ok": true, "app": app, "tables": tables}))
}
