//! Effective access of the assistant: the person's own rights and what the Master Admin
//! opened to AI. Loaded again in the transaction of every call.
use super::store;
use crate::{
    access::{self, ActorVia, Decision, Environment, PolicyGrants},
    data::{DataOp, DataPolicy},
    http::error::{ApiError, ApiResult},
    meta::{FieldMeta, Registry, TableMeta},
};
use axum::http::StatusCode;
use rusqlite::Connection;
use std::collections::BTreeMap;

/// Not opened, not allowed and not existing all answer this.
pub fn not_available() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "Not available")
}

/// Why a field can never be opened to AI.
pub fn blocked(field: &FieldMeta) -> Option<&'static str> {
    if field.is_encrypted() {
        return Some("encrypted");
    }
    match field.field_type.as_str() {
        "string" | "int" | "real" | "boolean" | "date" | "datetime" | "enum" | "reference" => None,
        _ => Some("attachment"),
    }
}

#[derive(Debug, Clone)]
pub struct TableAccess {
    pub create: bool,
    pub edit: bool,
    /// Open fields that exist, in the order of the table. `id` and `sys_version` are not
    /// listed and always available.
    pub fields: Vec<String>,
}

impl TableAccess {
    pub fn open(&self, field: &str) -> bool {
        self.fields.iter().any(|name| name == field)
    }

    pub fn available(&self, field: &str) -> bool {
        field == "id" || field == "sys_version" || self.open(field)
    }
}

/// What one person's assistant may do in one app, now. Every table listed is readable.
#[derive(Debug)]
pub struct Access {
    pub app: String,
    pub tables: BTreeMap<String, TableAccess>,
}

impl Access {
    /// Refused when the account is disabled, Open is missing or the app is off for AI.
    /// `owner` must have been read in the same transaction. It passes only the person's own
    /// rights, never the AI policy.
    pub fn load(
        db: &Connection,
        registry: &Registry,
        account: i64,
        owner: bool,
        app: &str,
    ) -> ApiResult<Self> {
        if app == "system"
            || registry.app(app).is_none()
            || !access::account_enabled(db, account)
            || !access::app_grant(db, account, app, owner).open
            || !store::app_enabled(db, app)
        {
            return Err(not_available());
        }
        let grants = PolicyGrants { registry };
        // Only the decision is made here, which reads neither environment nor address.
        let policy = data_policy(Environment::Dev, account, "", owner, &grants);
        let mut tables = BTreeMap::new();
        for row in store::tables(db, app)? {
            let Some(meta) = owned_table(registry, app, &row.name) else {
                continue;
            };
            let allows = |op| policy.decide(db, app, &row.name, op) != Decision::Deny;
            if !row.read || !allows(DataOp::Read) {
                continue;
            }
            let open = store::open_fields(db, app, &row.name)?;
            let fields = meta
                .fields
                .iter()
                .filter(|field| open.contains(&field.name) && blocked(field).is_none())
                .map(|field| field.name.clone())
                .collect();
            tables.insert(
                row.name.clone(),
                TableAccess {
                    create: row.create && allows(DataOp::Create),
                    edit: row.edit && allows(DataOp::Update),
                    fields,
                },
            );
        }
        Ok(Self {
            app: app.to_string(),
            tables,
        })
    }

    pub fn table(&self, name: &str) -> ApiResult<&TableAccess> {
        self.tables.get(name).ok_or_else(not_available)
    }
}

/// A business table that belongs to this app.
pub(crate) fn owned_table<'a>(
    registry: &'a Registry,
    app: &str,
    name: &str,
) -> Option<&'a TableMeta> {
    registry
        .table(name)
        .filter(|meta| !name.starts_with("FW_") && meta.app.as_deref() == Some(app))
}

/// The person's own data rights, with the AI recorded as the way they are used.
pub(crate) fn data_policy<'a>(
    environment: Environment,
    account: i64,
    email: &'a str,
    owner: bool,
    grants: &'a dyn crate::data::Grants,
) -> DataPolicy<'a> {
    DataPolicy {
        environment,
        owner,
        account_id: account,
        email,
        via: ActorVia::Ai,
        grants,
    }
}
