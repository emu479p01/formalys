//! Installation boundary for fresh instances. Legacy state must remain untouched.
use rusqlite::{Connection, OpenFlags, Transaction, params};
use std::{fs::OpenOptions, path::Path};

pub const VERSION: i64 = 11;
const BASELINE: [&str; 10] = [
    include_str!("00_instance.sql"),
    include_str!("10_auth.sql"),
    include_str!("20_meta.sql"),
    include_str!("30_data.sql"),
    include_str!("40_access.sql"),
    include_str!("50_exchange.sql"),
    include_str!("60_output.sql"),
    include_str!("70_exchange_meta.sql"),
    include_str!("80_integrations.sql"),
    include_str!("90_system.sql"),
];
/// The tables added within the schema version, each created only when missing.
fn install_additive_tables(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(include_str!("95_ai.sql"))?;
    tx.execute_batch(include_str!("96_ai_chat.sql"))?;
    tx.execute_batch(include_str!("97_ai_data.sql"))?;
    tx.execute_batch(include_str!("98_additions.sql"))
}

pub(crate) fn ensure_additions(db: &mut Connection) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    install_additive_tables(&tx)?;
    tx.commit()
}

pub struct Instance<'a> {
    pub name: &'a str,
    pub environment: &'a str,
    pub origin: &'a str,
}

#[derive(Debug)]
pub enum InstallError {
    ExistingState,
    InvalidIdentity,
    File(std::io::Error),
    Database(rusqlite::Error),
}
impl From<rusqlite::Error> for InstallError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Database(err)
    }
}

/// The installer must create the owner (or pending claim) in this transaction.
/// An interrupted initialization leaves an unmarked file, never a usable instance.
pub fn initialize(
    path: &Path,
    instance: Instance<'_>,
    provision: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<()>,
) -> Result<Connection, InstallError> {
    if !matches!(instance.environment, "DEV" | "UAT" | "PROD")
        || crate::validate_identifier(instance.name).is_err()
        || crate::origin::parse_origin(instance.origin).is_none()
    {
        return Err(InstallError::InvalidIdentity);
    }
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let _file = options.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            InstallError::ExistingState
        } else {
            InstallError::File(e)
        }
    })?;
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA busy_timeout=5000;",
    )?;
    db.busy_timeout(std::time::Duration::from_millis(5000))?;
    let tx = db.transaction()?;
    for script in BASELINE {
        tx.execute_batch(script)?;
    }
    tx.execute(
        "INSERT INTO web_identity VALUES(1,?,?,?)",
        params![instance.name, instance.environment, instance.origin],
    )?;
    install_additive_tables(&tx)?;
    provision(&tx)?;
    tx.pragma_update(None, "user_version", VERSION)?;
    tx.commit()?;
    Ok(db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn instance(environment: &str) -> Instance<'_> {
        Instance {
            name: "test",
            environment,
            origin: "https://forms.example.test",
        }
    }
    fn scratch() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("formalys-{:032x}.db", getrandom::u64().unwrap()))
    }
    #[test]
    fn existing_state_is_never_opened_for_writing() {
        let p = scratch();
        fs::write(&p, b"previous installation").unwrap();
        assert!(matches!(
            initialize(&p, instance("DEV"), |_| panic!()),
            Err(InstallError::ExistingState)
        ));
        assert_eq!(fs::read(&p).unwrap(), b"previous installation");
        fs::remove_file(p).unwrap();
    }
    #[test]
    fn failed_provisioning_rolls_back_identity_and_version() {
        let p = scratch();
        assert!(matches!(
            initialize(&p, instance("UAT"), |_| Err(rusqlite::Error::InvalidQuery)),
            Err(InstallError::Database(_))
        ));
        let db = Connection::open(&p).unwrap();
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        drop(db);
        fs::remove_file(p).unwrap();
    }
    #[test]
    fn empty_baseline_in_each_environment() {
        for env in ["DEV", "UAT", "PROD"] {
            let p = scratch();
            let db=initialize(&p,instance(env),|tx|tx.execute_batch("CREATE TABLE test_owner(email TEXT); INSERT INTO test_owner VALUES('owner@example.test');")).unwrap();
            assert_eq!(
                db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                VERSION
            );
            assert_eq!(
                db.query_row("SELECT env FROM web_identity", [], |r| r
                    .get::<_, String>(0))
                    .unwrap(),
                env
            );
            assert_eq!(
                db.query_row("SELECT revision FROM FW_Revision", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name NOT GLOB 'FW_*' AND name NOT IN ('web_identity','test_owner') AND name NOT GLOB 'sqlite_*'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                0
            );
            drop(db);
            fs::remove_file(p).unwrap();
        }
    }
}
