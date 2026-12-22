//! Real Grants implementation. Privileges and Open are read in the same transaction.
use super::AppGrant;
use super::eval::{app_grant, can_table, effective, roles_of};
use crate::data::{DataOp, Grants};
use crate::meta::Registry;
use rusqlite::Connection;

pub struct PolicyGrants<'a> {
    pub registry: &'a Registry,
}

impl Grants for PolicyGrants<'_> {
    fn app_grant(&self, db: &Connection, account_id: i64, app: &str) -> AppGrant {
        app_grant(db, account_id, app, false)
    }

    fn object_privilege(&self, db: &Connection, account_id: i64, table: &str, op: DataOp) -> bool {
        let enabled = db
            .query_row(
                "SELECT enabled FROM FW_Account WHERE id=?1",
                [account_id],
                |row| row.get::<_, i64>(0),
            )
            .ok()
            == Some(1);
        if !enabled {
            return false;
        }
        let roles = roles_of(db, account_id).unwrap_or_default();
        can_table(&effective(self.registry, &roles), table, op)
    }
}
