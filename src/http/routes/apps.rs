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
    meta::{self, ChangeSetPreview},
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
}

/// The metadata change that removes the app, as the commit sees it.
struct Change {
    stored: Vec<Value>,
    change_set: Value,
    preview: ChangeSetPreview,
}

fn check_app(state: &AppState, db: &Connection, app: &str) -> ApiResult<Change> {
    if app == "system" {
        return Err(ApiError::invalid("system", "Cannot delete system app"));
    }
    let store = super::designer::store(state);
    let registry = store.ensure_loaded(db).map_err(|_| ApiError::internal())?;
    if registry.app(app).is_none() {
        return Err(ApiError::not_found());
    }
    let stored = store.load(db)?;
    let change_set = json!({
        "version": 1,
        "baseRevision": meta::metadata_revision(&stored),
        "source": "designer",
        "operations": [{"op": "delete", "kind": "app", "name": app}],
    });
    let preview = meta::preview_change_set(&stored, &change_set, true);
    Ok(Change {
        stored,
        change_set,
        preview,
    })
}

/// What keeps the app: metadata that would not load without it, then its data.
fn plan(state: &AppState, db: &Connection, app: &str, change: &Change) -> ApiResult<Plan> {
    let registry = super::designer::store(state)
        .ensure_loaded(db)
        .map_err(|_| ApiError::internal())?;
    let after = &change.preview.candidate_artifacts;
    let (after_registry, errors) = meta::preview_registry(after);
    let mut plan = removal::plan(
        db,
        &state.instance.state_dir,
        &registry,
        &change.stored,
        after,
        &after_registry,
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
            let change = check_app(&db_state, db, &app)?;
            let plan = plan(&db_state, db, &app, &change)?;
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
    let (name, confirmation) = (app.clone(), body.confirmation);
    state
        .db(move |db| {
            check_app(&db_state, db, &name)?;
            if confirmation != name {
                return Err(ApiError::invalid(
                    "confirmation",
                    format!("Type '{name}' to confirm permanent removal"),
                ));
            }
            Ok(())
        })
        .await?;
    let recent = backup::created_at(&body.backup)
        .is_some_and(|at| auth::crypto::now() - at <= BACKUP_MAX_AGE_SECS);
    if !recent {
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
    let db_state = state.clone();
    let answer = state
        .db(move |db| {
            let _gate = gate;
            let change = check_app(&db_state, db, &app)?;
            remove_now(
                &db_state,
                db,
                &caller,
                session.as_ref().map(|session| &session.0),
                &app,
                &change,
                &body.backup,
            )
        })
        .await?;
    runs.recheck(None);
    Ok(Json(answer))
}

/// One IMMEDIATE transaction: the right and the blockers are read inside it, and
/// metadata, rows and tables go together or not at all.
fn remove_now(
    state: &AppState,
    db: &mut Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
    app: &str,
    change: &Change,
    backup: &str,
) -> ApiResult<Value> {
    let blocked = |blockers: &[String]| ApiError::conflict("blocked", blockers.join("; "));
    // Metadata that would not load can never be committed.
    let first = plan(state, db, app, change)?;
    if !change.preview.valid || !change.preview.registry_errors.is_empty() {
        return Err(blocked(&first.blockers));
    }
    auth::recheck::seam::run(&state.instance.state_dir, "app_remove", db);
    let refusal: RefCell<Option<ApiError>> = RefCell::new(None);
    let planned: RefCell<Option<Plan>> = RefCell::new(None);
    let mut removed = removal::Removed::default();
    let dir = state.instance.state_dir.clone();
    let applied = super::designer::store(state).apply_checked_with(
        db,
        caller.account_id,
        "removal",
        &change.change_set,
        &change.preview,
        &|tx, _| {
            let allowed = (|| -> ApiResult<Plan> {
                auth::still_signed_in(tx, caller, session)?;
                if !crate::access::account_enabled(tx, caller.account_id)
                    || !store::is_owner(tx, caller.account_id)?
                {
                    return Err(ApiError::forbidden());
                }
                let plan = plan(state, tx, app, change)?;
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
        None,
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
    if let Err(error) = applied {
        return Err(match error {
            meta::ApplyError::Refused => {
                denied(db, caller.account_id);
                refusal.into_inner().unwrap_or_else(ApiError::forbidden)
            }
            meta::ApplyError::StaleRevision => {
                ApiError::conflict("stale_revision", "Workspace changed; try the removal again")
            }
            _ => ApiError::internal(),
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
