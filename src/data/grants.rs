//! Request-scoped grants. P5 replaces the owner-only default.
use crate::access::{AppGrant, Decision, Environment, Policy};
use rusqlite::Connection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataOp {
    Read,
    Create,
    Update,
    Delete,
}

/// Effective Open/Customize plus object privilege, read in the same transaction.
pub trait Grants: Send + Sync {
    fn app_grant(&self, db: &Connection, account_id: i64, app: &str) -> AppGrant;
    fn object_privilege(&self, db: &Connection, account_id: i64, table: &str, op: DataOp) -> bool;
    /// Optional equality scope applied to every query on `table`.
    fn row_scope(
        &self,
        _db: &Connection,
        _account_id: i64,
        _table: &str,
    ) -> Option<(String, String)> {
        None
    }
}

/// Until P5 lands, only the instance owner may read or write records.
pub struct OwnerOnlyGrants;

impl Grants for OwnerOnlyGrants {
    fn app_grant(&self, _db: &Connection, _account_id: i64, _app: &str) -> AppGrant {
        AppGrant {
            open: false,
            customize: false,
        }
    }

    fn object_privilege(
        &self,
        _db: &Connection,
        _account_id: i64,
        _table: &str,
        _op: DataOp,
    ) -> bool {
        false
    }
}

/// Policy argument required by every data function.
pub struct DataPolicy<'a> {
    pub environment: Environment,
    pub owner: bool,
    pub account_id: i64,
    pub email: &'a str,
    pub via: crate::access::ActorVia,
    pub grants: &'a dyn Grants,
}

impl DataPolicy<'_> {
    pub fn decide(&self, db: &Connection, owning_app: &str, table: &str, op: DataOp) -> Decision {
        let grant = if self.owner {
            AppGrant {
                open: true,
                customize: true,
            }
        } else {
            self.grants.app_grant(db, self.account_id, owning_app)
        };
        let privilege = self.owner || self.grants.object_privilege(db, self.account_id, table, op);
        if owning_app == "system" {
            return Decision::Deny;
        }
        let policy = Policy {
            environment: self.environment,
            owner: self.owner,
            app: owning_app,
            grant,
        };
        policy.data(owning_app, privilege)
    }

    pub fn row_scope(&self, db: &Connection, table: &str) -> Option<(String, String)> {
        if self.owner {
            None
        } else {
            self.grants.row_scope(db, self.account_id, table)
        }
    }
}
