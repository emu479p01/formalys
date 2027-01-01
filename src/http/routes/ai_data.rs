//! What the Master Admin opens to the AI assistant, and the record changes it proposed.
//! These routes work in DEV, UAT and PROD and accept a browser session only.
use crate::js::{ready, worker::Budget};
use crate::{
    access::{self, ActorVia},
    ai::chat::runs,
    ai::{
        data::{
            policy::{blocked, owned_table},
            proposals::{self, Person, Proposal},
            store::{self, TableRow},
        },
        tokens,
    },
    auth::{self, Caller, SessionBinding, store::SessionVia},
    http::{
        error::{ApiError, ApiResult},
        state::AppState,
    },
    meta::{Registry, TableMeta},
};
use axum::{
    Extension, Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use rusqlite::{Connection, TransactionBehavior};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/ai/data-access", get(list_apps))
        .route("/api/ai/data-access/{app}", get(read_app).put(save_app))
        .route("/api/ai/record-proposals/{id}", get(read_proposal))
        .route(
            "/api/ai/record-proposals/{id}/confirm",
            post(confirm_proposal),
        )
        .route(
            "/api/ai/record-proposals/{id}/discard",
            post(discard_proposal),
        )
}

type Binding = Option<Extension<SessionBinding>>;

/// Runs `body` in an Immediate transaction. A refusal commits what it recorded; a server
/// error rolls everything back.
async fn transaction<T: Send + 'static>(
    state: &AppState,
    body: impl FnOnce(&Connection) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    state.db(move |db| immediate(db, body)).await
}

/// Commits unless the error is a server error.
fn immediate<T>(
    db: &mut Connection,
    body: impl FnOnce(&Connection) -> ApiResult<T>,
) -> ApiResult<T> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = body(&tx);
    if !matches!(&result, Err(error) if error.status.is_server_error()) {
        tx.commit()?;
    }
    result
}

fn registry(state: &AppState, db: &Connection) -> ApiResult<Arc<Registry>> {
    crate::data::live_registry(&state.instance.state_dir, db).map_err(|_| ApiError::internal())
}

fn master_admin(
    db: &Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
) -> ApiResult<()> {
    if tokens::session_owner(db, caller, session)? {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

/// Records a refused request. The operation names a target only for the person's own
/// proposal; a miss names none.
fn refused<T>(
    db: &Connection,
    account: i64,
    via: ActorVia,
    app: &str,
    operation: &str,
    result: ApiResult<T>,
) -> ApiResult<T> {
    if let Err(error) = &result
        && !error.status.is_server_error()
    {
        let outcome = if matches!(error.status.as_u16(), 401 | 403 | 404) {
            "denied"
        } else {
            "failed"
        };
        access::record_audit(db, Some(account), via, app, operation, outcome)?;
    }
    result
}

fn app_tables<'a>(registry: &'a Registry, app: &str) -> Vec<&'a TableMeta> {
    registry
        .all_tables()
        .into_iter()
        .filter(|table| owned_table(registry, app, &table.name).is_some())
        .collect()
}

fn known_app<'a>(registry: &'a Registry, app: &str) -> ApiResult<&'a str> {
    registry
        .app(app)
        .filter(|_| app != "system")
        .map(|manifest| manifest.name.as_str())
        .ok_or_else(ApiError::not_found)
}

async fn list_apps(
    State(state): State<AppState>,
    caller: Caller,
    session: Binding,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    transaction(&state, move |db| {
        let allowed = master_admin(db, &caller, session.as_ref().map(|s| &s.0));
        refused(
            db,
            caller.account_id,
            ActorVia::Session,
            "",
            "ai.data_access.read",
            allowed,
        )?;
        let registry = registry(&context, db)?;
        let mut apps = Vec::new();
        for manifest in registry.loaded_apps() {
            if manifest.name == "system" {
                continue;
            }
            let tables = app_tables(&registry, &manifest.name);
            let current = store::current(db, &manifest.name)?;
            let open = store::tables(db, &manifest.name)?
                .iter()
                .filter(|_| current)
                .filter(|row| row.read && tables.iter().any(|table| table.name == row.name))
                .count();
            apps.push(json!({
                "app":manifest.name,
                "label":manifest.label.as_ref().unwrap_or(&manifest.name),
                "enabled":store::app_enabled(db, &manifest.name),
                "tableCount":tables.len(),
                "openTables":open,
            }));
        }
        Ok(Json(json!({"apps":apps})))
    })
    .await
}

fn policy_json(db: &Connection, registry: &Registry, app: &str) -> ApiResult<Value> {
    // A policy saved against other metadata shows, as it works, nothing open.
    let current = store::current(db, app)?;
    let rows = if current {
        store::tables(db, app)?
    } else {
        Vec::new()
    };
    let mut tables = Vec::new();
    for meta in app_tables(registry, app) {
        let row = rows.iter().find(|row| row.name == meta.name);
        let open = if current {
            store::open_fields(db, app, &meta.name)?
        } else {
            BTreeSet::new()
        };
        let fields: Vec<Value> = meta
            .fields
            .iter()
            .map(|field| {
                let blocked = blocked(field);
                json!({
                    "name":field.name,
                    "label":field.label.as_ref().unwrap_or(&field.name),
                    "type":field.field_type,
                    "open":blocked.is_none() && open.contains(&field.name),
                    "blocked":blocked,
                })
            })
            .collect();
        tables.push(json!({
            "name":meta.name,
            "label":meta.label.as_ref().unwrap_or(&meta.name),
            "read":row.is_some_and(|row| row.read),
            "create":row.is_some_and(|row| row.create),
            "edit":row.is_some_and(|row| row.edit),
            "fields":fields,
        }));
    }
    let manifest = registry.app(app).ok_or_else(ApiError::not_found)?;
    Ok(json!({
        "app":app,
        "label":manifest.label.as_deref().unwrap_or(app),
        "enabled":store::app_enabled(db, app),
        "tables":tables,
    }))
}

async fn read_app(
    State(state): State<AppState>,
    caller: Caller,
    session: Binding,
    Path(app): Path<String>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    transaction(&state, move |db| {
        let result = (|| {
            master_admin(db, &caller, session.as_ref().map(|s| &s.0))?;
            let registry = registry(&context, db)?;
            let app = known_app(&registry, &app)?;
            Ok(Json(policy_json(db, &registry, app)?))
        })();
        // The app name is the caller's text, so a refusal leaves it out.
        refused(
            db,
            caller.account_id,
            ActorVia::Session,
            "",
            "ai.data_access.read",
            result,
        )
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyInput {
    enabled: bool,
    tables: Vec<TableInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TableInput {
    name: String,
    read: bool,
    create: bool,
    edit: bool,
    fields: Vec<String>,
}

fn invalid_policy() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_policy",
        "Check the tables and fields; create and edit need read",
    )
}

/// Every name must exist in this app and be openable.
fn checked(
    registry: &Registry,
    app: &str,
    input: PolicyInput,
) -> ApiResult<Vec<(TableRow, Vec<String>)>> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for table in input.tables {
        let meta = owned_table(registry, app, &table.name).ok_or_else(invalid_policy)?;
        if !seen.insert(table.name.clone()) || (!table.read && (table.create || table.edit)) {
            return Err(invalid_policy());
        }
        let fields: BTreeSet<String> = table.fields.into_iter().collect();
        if !fields.iter().all(|name| {
            meta.fields
                .iter()
                .any(|field| field.name == *name && blocked(field).is_none())
        }) {
            return Err(invalid_policy());
        }
        out.push((
            TableRow {
                name: table.name,
                read: table.read,
                create: table.create,
                edit: table.edit,
            },
            fields.into_iter().collect(),
        ));
    }
    Ok(out)
}

async fn save_app(
    State(state): State<AppState>,
    caller: Caller,
    session: Binding,
    via: Option<Extension<SessionVia>>,
    Path(app): Path<String>,
    body: Result<Json<PolicyInput>, JsonRejection>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    let changed = app.clone();
    let saved = transaction(&state, move |db| {
        let account = caller.account_id;
        let registry = registry(&context, db)?;
        let result: ApiResult<Json<Value>> = (|| {
            master_admin(db, &caller, session.as_ref().map(|s| &s.0))?;
            auth::fresh_sign_in(&caller, auth::request_via(via.as_ref().map(|v| &v.0))?)?;
            let app = known_app(&registry, &app)?;
            let Json(input) = body.map_err(|_| invalid_policy())?;
            let enabled = input.enabled;
            let tables = checked(&registry, app, input)?;
            store::replace(db, app, enabled, &tables, account)?;
            Ok(Json(policy_json(db, &registry, app)?))
        })();
        let outcome = match &result {
            Ok(_) => "success",
            Err(error) if error.status.is_server_error() => return result,
            Err(_) => "denied",
        };
        access::record_audit(
            db,
            Some(account),
            ActorVia::Session,
            known_app(&registry, &app).unwrap_or(""),
            "ai.data_access.update",
            outcome,
        )?;
        result
    })
    .await?;
    // Live runs of this app look at the new policy now, not at their next check.
    runs::store_for(&state.instance.state_dir).recheck(Some(&changed));
    Ok(saved)
}

/// The author's proposal, then an active session. Someone else's answers like a missing one.
fn authored(
    db: &Connection,
    caller: &Caller,
    session: Option<&SessionBinding>,
    id: &str,
    operation: &str,
) -> ApiResult<(Proposal, bool)> {
    let result = (|| {
        let id = id.parse().map_err(|_| ApiError::not_found())?;
        let row = proposals::find(db, caller.account_id, id)?;
        let owner = tokens::session_owner(db, caller, session)?;
        Ok((row, owner))
    })();
    refused(db, caller.account_id, ActorVia::Ai, "", operation, result)
}

async fn read_proposal(
    State(state): State<AppState>,
    caller: Caller,
    session: Binding,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    transaction(&state, move |db| {
        let session = session.as_ref().map(|s| &s.0);
        let (row, owner) = authored(db, &caller, session, &id, "ai.record.read")?;
        let person = Person {
            account: caller.account_id,
            email: &caller.email,
            owner,
        };
        let (app, operation) = (row.app.clone(), format!("ai.record.read:{}", row.table));
        let result = proposals::card(&context, db, &person, row);
        refused(db, person.account, ActorVia::Ai, &app, &operation, result).map(Json)
    })
    .await
}

async fn confirm_proposal(
    State(state): State<AppState>,
    caller: Caller,
    session: Binding,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let context = state.clone();
    let (asking, asker) = (state.clone(), caller.clone());
    let (asked_session, asked_id) = (session.clone(), id.clone());
    let needs = move |db: &Connection| {
        let session = asked_session.as_ref().map(|s| &s.0);
        let row = proposals::find(db, asker.account_id, asked_id.parse().ok()?).ok()?;
        let person = Person {
            account: asker.account_id,
            email: &asker.email,
            owner: tokens::session_owner(db, &asker, session).ok()?,
        };
        proposals::needs_worker(&asking, db, &person, &row)
    };
    ready::db(&state, Budget::Hook, needs, move |db, ready| {
        immediate(db, |db| {
            let session = session.as_ref().map(|s| &s.0);
            let (row, owner) = authored(db, &caller, session, &id, "ai.record.confirm")?;
            let person = Person {
                account: caller.account_id,
                email: &caller.email,
                owner,
            };
            proposals::confirm(&context, db, &person, row, ready).map(Json)
        })
    })
    .await
}

async fn discard_proposal(
    State(state): State<AppState>,
    caller: Caller,
    session: Binding,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    transaction(&state, move |db| {
        let session = session.as_ref().map(|s| &s.0);
        let (row, _) = authored(db, &caller, session, &id, "ai.record.discard")?;
        let (app, operation) = (row.app.clone(), format!("ai.record.discard:{}", row.table));
        let result = proposals::discard(db, caller.account_id, row);
        refused(
            db,
            caller.account_id,
            ActorVia::Ai,
            &app,
            &operation,
            result,
        )
        .map(Json)
    })
    .await
}
