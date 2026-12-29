//! Persistence, per-account previews and atomic apply.
use super::changeset::ChangeSetPreview;
use super::registry::{ApplyHook, HookRefusal, Registry};
use super::types::{is_executable_kind, *};
use super::validate::build_registry;
use crate::js::check::ScriptChecks;
use crate::js::worker::PublicationError;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use serde_json::Value;
use sha2::Digest;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static STORES: Mutex<Option<HashMap<PathBuf, Weak<MetaStore>>>> = Mutex::new(None);

fn store_key(state_dir: &Path) -> PathBuf {
    state_dir
        .canonicalize()
        .unwrap_or_else(|_| state_dir.to_path_buf())
}

/// Per-instance metadata store. Keyed by the canonical state directory so tests
/// that boot isolated servers do not share previews or snapshots. Entries are
/// weak so a dropped AppState releases the store.
pub fn store_for(state_dir: &Path) -> Arc<MetaStore> {
    let mut guard = STORES.lock().unwrap_or_else(|err| err.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    let key = store_key(state_dir);
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let store = Arc::new(MetaStore::new());
    map.insert(key, Arc::downgrade(&store));
    store
}

const PREVIEW_TTL: Duration = Duration::from_secs(10 * 60);
const PREVIEW_LIMIT: usize = 3;

/// Where a preview built by the server from an uploaded package comes from.
/// Only the server sets it, so no request body can claim the rights of a
/// package import.
#[derive(Debug, Clone)]
pub struct PackageOrigin {
    pub app: String,
    pub models: String,
    pub checksum: String,
}

struct StoredPreview {
    package: Option<PackageOrigin>,
    id: String,
    account_id: i64,
    expires_at: Instant,
    change_set: Value,
    preview: ChangeSetPreview,
}

/// Process-local metadata state for one instance.
pub struct MetaStore {
    snapshot: RwLock<Arc<Registry>>,
    loaded: AtomicBool,
    previews: Mutex<Vec<StoredPreview>>,
    hooks: Mutex<Vec<Arc<dyn ApplyHook>>>,
}

impl Default for MetaStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MetaStore {
    pub fn new() -> Self {
        Self {
            snapshot: RwLock::new(Arc::new(Registry::empty())),
            loaded: AtomicBool::new(false),
            previews: Mutex::new(Vec::new()),
            hooks: Mutex::new(Vec::new()),
        }
    }

    pub fn snapshot(&self) -> Arc<Registry> {
        self.snapshot
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    pub fn register_hook(&self, hook: Arc<dyn ApplyHook>) {
        self.hooks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .push(hook);
    }

    pub fn load(&self, db: &Connection) -> rusqlite::Result<Vec<Value>> {
        load_artifacts(db)
    }

    pub fn rebuild(&self, db: &Connection) -> Result<Arc<Registry>, Vec<RegistryError>> {
        let artifacts = self.load(db).map_err(|error| {
            vec![RegistryError {
                kind: "store".into(),
                name: "FW_Artifact".into(),
                error: error.to_string(),
            }]
        })?;
        let mut registry = if artifacts.is_empty() {
            Registry::empty()
        } else {
            build_registry(&artifacts)?
        };
        registry.keep_scripts_of(&self.snapshot());
        let snapshot = Arc::new(registry);
        *self.snapshot.write().unwrap_or_else(|err| err.into_inner()) = snapshot.clone();
        crate::js::worker::warm(&snapshot);
        self.loaded.store(true, Ordering::SeqCst);
        Ok(snapshot)
    }

    /// Load the snapshot once. Later reads reuse the committed snapshot.
    pub fn ensure_loaded(&self, db: &Connection) -> Result<Arc<Registry>, Vec<RegistryError>> {
        if self.loaded.load(Ordering::SeqCst) {
            return Ok(self.snapshot());
        }
        self.rebuild(db)
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }

    fn prune(previews: &mut Vec<StoredPreview>) {
        let now = Instant::now();
        previews.retain(|item| item.expires_at > now);
    }

    pub fn remember_preview(
        &self,
        account_id: i64,
        change_set: Value,
        preview: ChangeSetPreview,
        package: Option<PackageOrigin>,
    ) -> (String, String) {
        let mut previews = self.previews.lock().unwrap_or_else(|err| err.into_inner());
        Self::prune(&mut previews);
        let owned: Vec<usize> = previews
            .iter()
            .enumerate()
            .filter(|(_, item)| item.account_id == account_id)
            .map(|(index, _)| index)
            .collect();
        if owned.len() >= PREVIEW_LIMIT {
            previews.remove(owned[0]);
        }
        let id = format!("{:032x}", getrandom_u128());
        let expires_unix = Self::now() + PREVIEW_TTL.as_secs();
        previews.push(StoredPreview {
            id: id.clone(),
            account_id,
            expires_at: Instant::now() + PREVIEW_TTL,
            change_set,
            preview,
            package,
        });
        (id, iso8601(expires_unix))
    }

    pub fn take_preview(
        &self,
        preview_id: &str,
        account_id: i64,
    ) -> Result<(Value, ChangeSetPreview), PreviewError> {
        let mut previews = self.previews.lock().unwrap_or_else(|err| err.into_inner());
        Self::prune(&mut previews);
        let Some(index) = previews.iter().position(|item| item.id == preview_id) else {
            return Err(PreviewError::Expired);
        };
        if previews[index].account_id != account_id {
            return Err(PreviewError::Foreign);
        }
        let item = previews.remove(index);
        Ok((item.change_set, item.preview))
    }

    pub fn peek_preview(
        &self,
        preview_id: &str,
        account_id: i64,
    ) -> Result<(Value, ChangeSetPreview), PreviewError> {
        let mut previews = self.previews.lock().unwrap_or_else(|err| err.into_inner());
        Self::prune(&mut previews);
        let Some(item) = previews.iter().find(|item| item.id == preview_id) else {
            return Err(PreviewError::Expired);
        };
        if item.account_id != account_id {
            return Err(PreviewError::Foreign);
        }
        Ok((item.change_set.clone(), item.preview.clone()))
    }

    /// The package behind one of this account's previews, if any.
    pub fn package_origin(&self, preview_id: &str, account_id: i64) -> Option<PackageOrigin> {
        let previews = self.previews.lock().unwrap_or_else(|err| err.into_inner());
        previews
            .iter()
            .find(|item| item.id == preview_id && item.account_id == account_id)
            .and_then(|item| item.package.clone())
    }

    pub fn drop_preview(&self, preview_id: &str) {
        let mut previews = self.previews.lock().unwrap_or_else(|err| err.into_inner());
        previews.retain(|item| item.id != preview_id);
    }

    /// [`Self::apply_checked`] for a caller with nothing to re-check.
    pub fn apply(
        &self,
        db: &mut Connection,
        account_id: i64,
        source: &str,
        change_set: &Value,
        preview: &ChangeSetPreview,
    ) -> Result<String, ApplyError> {
        self.apply_checked(db, account_id, source, change_set, preview, &|_, _| true)
    }

    /// Persist candidate artifacts, run hooks, write audit and bump revision.
    /// `allowed` reads the writer's rights inside the same transaction, against
    /// the artifacts it replaces. On any failure the transaction rolls back and
    /// the live snapshot stays.
    pub fn apply_checked(
        &self,
        db: &mut Connection,
        account_id: i64,
        source: &str,
        change_set: &Value,
        preview: &ChangeSetPreview,
        allowed: &dyn Fn(&Connection, &[Value]) -> bool,
    ) -> Result<String, ApplyError> {
        self.apply_checked_with(
            db,
            account_id,
            source,
            change_set,
            preview,
            allowed,
            None,
            |_| Ok(()),
        )
    }

    /// Finish a coordinated write in the metadata transaction.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_checked_with(
        &self,
        db: &mut Connection,
        account_id: i64,
        source: &str,
        change_set: &Value,
        preview: &ChangeSetPreview,
        allowed: &dyn Fn(&Connection, &[Value]) -> bool,
        checks: Option<&mut ScriptChecks>,
        finish: impl FnOnce(&Connection) -> rusqlite::Result<()>,
    ) -> Result<String, ApplyError> {
        self.ensure_loaded(db).map_err(ApplyError::Registry)?;
        let mut before = self.snapshot();
        let after = build_registry(&preview.candidate_artifacts).map_err(ApplyError::Registry)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(ApplyError::Database)?;
        let stored = load_artifacts(&tx).map_err(ApplyError::Database)?;
        if !allowed(&tx, &stored) {
            return Err(ApplyError::Refused);
        }
        if super::changeset::metadata_revision(&stored) != preview.workspace_revision {
            return Err(ApplyError::StaleRevision);
        }
        if before.revision() != preview.workspace_revision {
            before = if stored.is_empty() {
                Arc::new(Registry::empty())
            } else {
                Arc::new(build_registry(&stored).map_err(ApplyError::Registry)?)
            };
        }
        // A request that checks outside the lock has its outcome ready, or stops
        // here with nothing written and comes back.
        let checked = match checks {
            Some(checks) => {
                if !checks.same_workspace(&preview.workspace_revision) {
                    return Err(ApplyError::StaleRevision);
                }
                checks
                    .publication(&preview.candidate_artifacts)
                    .ok_or(ApplyError::ScriptPending)?
            }
            None => crate::js::worker::validate_publication(&after),
        };
        checked.map_err(|error| match error {
            PublicationError::Refused(errors) => ApplyError::Script(
                errors
                    .into_iter()
                    .next()
                    .map(|first| first.error)
                    .unwrap_or_default(),
            ),
            PublicationError::Unavailable => ApplyError::ScriptUnavailable,
        })?;
        persist_artifacts(&tx, &preview.candidate_artifacts).map_err(ApplyError::Database)?;
        crate::js::function_token::drop_missing(&tx, &after).map_err(ApplyError::Database)?;
        record_orphans(&tx, preview).map_err(ApplyError::Database)?;
        {
            let hooks = self.hooks.lock().unwrap_or_else(|err| err.into_inner());
            for hook in hooks.iter() {
                hook.apply(&tx, &before, &after).map_err(ApplyError::Hook)?;
            }
        }
        // AI proposals already retain the change set in the separately authorized
        // inbox. Keep user-supplied text and code out of shared audit records.
        let ai = source == "ai";
        let description = (!ai)
            .then(|| change_set.get("description").and_then(Value::as_str))
            .flatten();
        let payload = if ai {
            "{}".into()
        } else {
            redact_audit_payload(change_set).to_string()
        };
        let result = if ai {
            serde_json::json!({"operations": preview.diff.len()})
        } else {
            serde_json::json!({"diff": preview.diff, "schemaEffects": preview.schema_effects})
        };
        tx.execute(
            "INSERT INTO FW_ChangeSetAudit(account_id, source, base_revision, next_revision, description, change_set_json, result_json)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                account_id,
                source,
                preview.base_revision,
                preview.next_revision,
                description,
                payload,
                result.to_string(),
            ],
        )
        .map_err(ApplyError::Database)?;
        if !ai {
            tx.execute(
                "INSERT INTO FW_Audit(account_id, app, operation, revision, outcome) VALUES(?1, ?2, 'metadata.apply', (SELECT revision FROM FW_Revision WHERE id=1) + 1, 'success')",
                params![account_id, audit_app(change_set, preview)],
            )
            .map_err(ApplyError::Database)?;
        }
        crate::ai::data::store::follow_revision(&tx).map_err(ApplyError::Database)?;
        tx.execute(
            "UPDATE FW_Revision SET revision = revision + 1 WHERE id = 1",
            [],
        )
        .map_err(ApplyError::Database)?;
        finish(&tx).map_err(ApplyError::Database)?;
        // A coordinated approval is already reviewed by this point.
        drop_app_access(&tx, &stored, &preview.candidate_artifacts, account_id)
            .map_err(ApplyError::Database)?;
        drop_replaced_app_history(&tx, change_set).map_err(ApplyError::Database)?;
        crate::ai::data::store::revoke_replaced(&tx, &stored, change_set)
            .map_err(ApplyError::Database)?;
        crate::ai::data::store::prune(&tx, &after).map_err(ApplyError::Database)?;
        tx.commit().map_err(ApplyError::Database)?;
        let after = Arc::new(after);
        *self.snapshot.write().unwrap_or_else(|err| err.into_inner()) = after.clone();
        crate::js::worker::warm(&after);
        self.loaded.store(true, Ordering::SeqCst);
        Ok(preview.next_revision.clone())
    }
}

#[derive(Debug)]
pub enum PreviewError {
    Expired,
    Foreign,
}

#[derive(Debug)]
pub enum ApplyError {
    Database(rusqlite::Error),
    Registry(Vec<RegistryError>),
    Hook(HookRefusal),
    /// Script code in the candidate does not load. The message names the artifact and line.
    Script(String),
    /// The script code could not be checked, so nothing was published.
    ScriptUnavailable,
    /// The check has not run yet. Run it without the database lock and try again.
    ScriptPending,
    StaleRevision,
    /// The writer no longer has the right to make this change.
    Refused,
}

/// What the stored change sets wrote, also what was deleted since.
pub struct History {
    /// Every artifact an operation wrote, oldest first.
    pub upserts: Vec<Value>,
    /// False when one of the changes can no longer be read, so the upserts may
    /// not be all there were.
    pub complete: bool,
}

/// Reads the change sets that were applied. The record of an assistant's change
/// holds no content, so it is read from the approved proposal of that revision.
pub fn history(db: &Connection) -> rusqlite::Result<History> {
    let mut out = History {
        upserts: Vec::new(),
        complete: true,
    };
    let mut stmt = db.prepare(
        // A revision says what the metadata is, so several changes can lead to one: every
        // proposal that did counts.
        "SELECT CASE WHEN c.source = 'ai' THEN p.change_set_json ELSE c.change_set_json END
         FROM FW_ChangeSetAudit c
         LEFT JOIN FW_AiProposal p ON c.source = 'ai' AND p.status = 'approved'
             AND CASE WHEN json_valid(p.result_json)
                 THEN p.result_json ->> '$.revision' = c.next_revision END
         ORDER BY c.id, p.id",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let change_set = row
            .get::<_, Option<String>>(0)?
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let Some(operations) = change_set
            .as_ref()
            .and_then(|value| value["operations"].as_array())
        else {
            out.complete = false;
            continue;
        };
        out.upserts.extend(
            operations
                .iter()
                .filter_map(|operation| operation.get("artifact"))
                .cloned(),
        );
    }
    Ok(out)
}

fn load_artifacts(db: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = db.prepare("SELECT json FROM FW_Artifact ORDER BY kind, name, app, model")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut artifacts = Vec::new();
    for row in rows {
        let json = row?;
        let value = serde_json::from_str(&json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?;
        artifacts.push(value);
    }
    Ok(artifacts)
}

fn persist_artifacts(tx: &Transaction<'_>, artifacts: &[Value]) -> rusqlite::Result<()> {
    let mut existing = tx.prepare("SELECT kind, name, app, model, json FROM FW_Artifact")?;
    let stored: Vec<(String, String, String, String, String)> = existing
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    drop(existing);
    let keep: Vec<ArtifactId> = artifacts.iter().filter_map(ArtifactId::of).collect();
    for (kind, name, app, model, json) in stored {
        if serde_json::from_str::<Value>(&json).is_err() {
            continue;
        }
        if !keep
            .iter()
            .any(|id| id.kind == kind && id.name == name && id.app == app && id.model == model)
        {
            tx.execute(
                "DELETE FROM FW_Artifact WHERE kind = ?1 AND name = ?2 AND app = ?3 AND model = ?4",
                params![kind, name, app, model],
            )?;
        }
    }
    for artifact in artifacts {
        let Some(id) = ArtifactId::of(artifact) else {
            continue;
        };
        let layer = artifact.get("layer").and_then(Value::as_str);
        tx.execute(
            "INSERT INTO FW_Artifact(kind, name, app, model, layer, json) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(kind, name, app, model) DO UPDATE SET layer=excluded.layer, json=excluded.json",
            params![id.kind, id.name, id.app, id.model, layer, artifact.to_string()],
        )?;
    }
    Ok(())
}

/// Both chats' conversations of an app, with their runs, views and proposed values.
fn drop_app_history(tx: &Transaction<'_>, app: &str) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM FW_AiConversation WHERE app=?1", [app])?;
    tx.execute("DELETE FROM FW_AiAssistantConversation WHERE app=?1", [app])?;
    Ok(())
}

/// An app the change deletes and creates again is another app: its history goes too.
fn drop_replaced_app_history(tx: &Transaction<'_>, change_set: &Value) -> rusqlite::Result<()> {
    for operation in change_set["operations"].as_array().into_iter().flatten() {
        if operation["op"] == "delete"
            && operation["kind"] == "app"
            && let Some(app) = operation["name"].as_str()
        {
            drop_app_history(tx, app)?;
        }
    }
    Ok(())
}

/// Access to an app lives only as long as the app. For an app this change removes
/// or creates, every grant, `<app>:admin` assignment and assignment of a role the
/// app owns goes in the same transaction, so an app that takes an old name gives
/// nobody access. Every change to artifacts commits through here.
fn drop_app_access(
    tx: &Transaction<'_>,
    before: &[Value],
    after: &[Value],
    account_id: i64,
) -> rusqlite::Result<()> {
    let old: HashSet<_> = before
        .iter()
        .filter_map(ArtifactId::of)
        .filter(|id| id.kind == "app")
        .map(|id| id.name)
        .collect();
    let new: HashSet<_> = after
        .iter()
        .filter_map(ArtifactId::of)
        .filter(|id| id.kind == "app")
        .map(|id| id.name)
        .collect();
    let roles = |artifacts: &[Value]| -> Vec<ArtifactId> {
        artifacts
            .iter()
            .filter_map(ArtifactId::of)
            .filter(|id| id.kind == "role")
            .collect()
    };
    let (old_roles, new_roles) = (roles(before), roles(after));
    let current_names: HashSet<_> = new_roles.iter().map(|role| role.name.as_str()).collect();
    let kept = |app: &str| old.contains(app) && new.contains(app);
    let now = crate::auth::crypto::now();
    for app in old.symmetric_difference(&new) {
        drop_app_history(tx, app)?;
        crate::ai::data::store::drop_app(tx, app)?;
        tx.execute(
            "UPDATE FW_AiToken
             SET apps_json=(SELECT json_group_array(value) FROM json_each(apps_json) WHERE value<>?1),
                 revoked_at=CASE
                     WHEN NOT EXISTS (SELECT 1 FROM json_each(apps_json) WHERE value<>?1)
                     THEN COALESCE(revoked_at, ?2) ELSE revoked_at END
             WHERE EXISTS (SELECT 1 FROM json_each(apps_json) WHERE value=?1)",
            params![app, now],
        )?;
        tx.execute(
            "UPDATE FW_AiProposal SET status='rejected', reviewed_at=?2, reviewed_by=?3
             WHERE status='pending' AND EXISTS
                 (SELECT 1 FROM json_each(preview_json, '$.apps') WHERE value=?1)",
            params![app, now, account_id],
        )?;
    }
    for (select, delete) in [
        (
            "SELECT DISTINCT app FROM FW_AppAccess",
            "DELETE FROM FW_AppAccess WHERE app=?1",
        ),
        (
            "SELECT DISTINCT app FROM FW_AppAccessOrigin",
            "DELETE FROM FW_AppAccessOrigin WHERE app=?1",
        ),
    ] {
        let names: Vec<String> = tx
            .prepare(select)?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for app in names.into_iter().filter(|app| !kept(app)) {
            tx.execute(delete, [app])?;
        }
    }
    let names: Vec<String> = tx
        .prepare("SELECT DISTINCT role FROM FW_UserRole")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for name in names {
        let gone = if let Some(app) = crate::access::admin_role_app(&name) {
            !kept(app)
        } else {
            old_roles
                .iter()
                .chain(&new_roles)
                .filter(|role| role.name == name)
                .any(|role| !kept(&role.app) || !current_names.contains(name.as_str()))
        };
        if gone {
            tx.execute("DELETE FROM FW_UserRole WHERE role=?1", [&name])?;
        }
    }
    Ok(())
}

fn record_orphans(tx: &Transaction<'_>, preview: &ChangeSetPreview) -> rusqlite::Result<()> {
    for effect in &preview.schema_effects {
        if effect.effect_type == "orphan-table" {
            let app = preview.diff.iter().find_map(|item| {
                if item.op == "delete" && item.kind == "table" && item.name == effect.target {
                    item.before
                        .as_ref()
                        .and_then(|before| before.get("app"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                } else {
                    None
                }
            });
            tx.execute(
                "INSERT OR IGNORE INTO FW_OrphanTable(name, app) VALUES(?1, ?2)",
                params![effect.target, app],
            )?;
        }
        if effect.effect_type == "create-table" {
            tx.execute(
                "DELETE FROM FW_OrphanTable WHERE name = ?1",
                params![effect.target],
            )?;
        }
    }
    Ok(())
}

fn audit_app(change_set: &Value, preview: &ChangeSetPreview) -> Option<String> {
    change_set
        .get("operations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|operation| {
            operation.get("artifact").and_then(|artifact| {
                let app = if artifact.get("kind").and_then(Value::as_str) == Some("app") {
                    artifact.get("name").and_then(Value::as_str)
                } else {
                    artifact.get("app").and_then(Value::as_str)
                };
                app.map(str::to_string)
            })
        })
        .or_else(|| {
            preview.diff.iter().find_map(|item| {
                item.before
                    .as_ref()
                    .or(item.after.as_ref())
                    .and_then(|placement| placement.get("app"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        })
}

fn secret_audit_key(key: &str) -> bool {
    matches!(
        key,
        "password"
            | "passwordHash"
            | "token"
            | "tokenHash"
            | "secret"
            | "apiKey"
            | "license"
            | "credentials"
    )
}

fn redact_audit_payload(value: &Value) -> Value {
    redact_audit_value(value, None)
}

fn redact_audit_value(value: &Value, kind: Option<&str>) -> Value {
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_audit_value(item, kind))
                .collect(),
        ),
        Value::Object(map) => {
            let nested_kind = map.get("kind").and_then(Value::as_str).or(kind);
            let executable = nested_kind.is_some_and(is_executable_kind);
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                if key == "code"
                    && executable
                    && let Some(code) = item.as_str()
                {
                    out.insert(
                        "code".into(),
                        serde_json::json!({
                            "sha256": format!("{:x}", sha2::Sha256::digest(code.as_bytes())),
                            "bytes": code.len(),
                        }),
                    );
                    continue;
                }
                if key == "dataBase64"
                    && let Some(data) = item.as_str()
                {
                    out.insert(
                        "dataBase64".into(),
                        serde_json::json!({
                            "sha256": format!("{:x}", sha2::Sha256::digest(data.as_bytes())),
                            "bytes": data.len(),
                        }),
                    );
                    continue;
                }
                if secret_audit_key(key) {
                    out.insert(key.clone(), json_redacted());
                    continue;
                }
                out.insert(key.clone(), redact_audit_value(item, nested_kind));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn json_redacted() -> Value {
    serde_json::json!({"redacted": true})
}

fn iso8601(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let tod = secs % 86400;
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
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

fn getrandom_u128() -> u128 {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("preview id");
    u128::from_le_bytes(bytes)
}
