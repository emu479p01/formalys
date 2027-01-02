//! A request-scoped decision for one server-resolved application.
//! Never construct a grant from client-provided role names or a cached session.
pub mod classes;
pub mod eval;
pub mod explain;
pub mod grants;
pub mod metadata;
mod translate;
pub mod users;

pub use classes::{AccessClass, RouteDecl, RouteStatus, declared_routes};
pub use eval::{
    account_enabled, admin_role, admin_role_app, app_grant, assigned_roles, has_any_customize,
    roles_of, sso_linked,
};
pub use explain::explain_access;
pub use grants::PolicyGrants;
pub use metadata::{runtime_metadata, runtime_metadata_in};
pub use translate::translate_metadata;

/// How the actor reached the server. 1.0.0 records this; AI features are not built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorVia {
    Session,
    Token,
    Job,
    Script,
    Ai,
}

impl ActorVia {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Token => "token",
            Self::Job => "job",
            Self::Script => "script",
            Self::Ai => "ai",
        }
    }
}

/// Write one audit row with the actor. Never include secrets or private values.
pub fn record_audit(
    db: &rusqlite::Connection,
    account_id: Option<i64>,
    via: ActorVia,
    app: &str,
    operation: &str,
    outcome: &str,
) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO FW_Audit(account_id, app, operation, revision, outcome, via) VALUES(?1, ?2, ?3, (SELECT revision FROM FW_Revision WHERE id=1), ?4, ?5)",
        rusqlite::params![account_id, app, operation, outcome, via.as_str()],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    Dev,
    Uat,
    Prod,
}

impl Environment {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dev => "DEV",
            Self::Uat => "UAT",
            Self::Prod => "PROD",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesignChange {
    Edit,
    ConfirmedPackage,
}

#[derive(Debug, Default)]
pub struct AppGrant {
    pub open: bool,
    pub customize: bool,
}

#[derive(Debug)]
pub struct Policy<'a> {
    pub environment: Environment,
    pub owner: bool,
    pub app: &'a str,
    pub grant: AppGrant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Deny,
    Permit,
    AuditOwner,
}

impl Policy<'_> {
    /// The caller supplies the effective object privilege from the same
    /// transaction. Owner access must be audited before returning any data.
    pub fn data(&self, owning_app: &str, object_privilege: bool) -> Decision {
        if owning_app.is_empty() || owning_app != self.app {
            return Decision::Deny;
        }
        if self.owner {
            Decision::AuditOwner
        } else if self.grant.open && object_privilege {
            Decision::Permit
        } else {
            Decision::Deny
        }
    }

    pub fn design(
        &self,
        owning_app: &str,
        change: DesignChange,
        executable_diff: bool,
    ) -> Decision {
        if owning_app.is_empty()
            || owning_app != self.app
            || owning_app == "system"
            || (self.environment != Environment::Dev && change == DesignChange::Edit)
        {
            return Decision::Deny;
        }
        if self.owner {
            Decision::AuditOwner
        } else if self.grant.customize && !executable_diff {
            Decision::Permit
        } else {
            Decision::Deny
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn data_and_design_permissions_are_independent() {
        for environment in [Environment::Dev, Environment::Uat, Environment::Prod] {
            for bits in 0..16 {
                let open = bits & 1 != 0;
                let customize = bits & 2 != 0;
                let privilege = bits & 4 != 0;
                let owner = bits & 8 != 0;
                let policy = Policy {
                    environment,
                    owner,
                    app: "sales",
                    grant: AppGrant { open, customize },
                };
                assert_eq!(
                    policy.data("sales", privilege) != Decision::Deny,
                    owner || (open && privilege)
                );
                assert_eq!(
                    policy.data("sales", privilege) == Decision::AuditOwner,
                    owner
                );
                assert_eq!(policy.data("stock", true), Decision::Deny);
                for change in [DesignChange::Edit, DesignChange::ConfirmedPackage] {
                    let allowed =
                        environment == Environment::Dev || change == DesignChange::ConfirmedPackage;
                    assert_eq!(
                        policy.design("sales", change, false) != Decision::Deny,
                        allowed && (owner || customize)
                    );
                    assert_eq!(
                        policy.design("sales", change, true) != Decision::Deny,
                        allowed && owner
                    );
                    assert_eq!(policy.design("stock", change, false), Decision::Deny);
                }
            }
        }
    }
}
