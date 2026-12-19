use crate::package::{hash, ident, parse, validate_url};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::{fs::OpenOptions, path::Path};

pub struct Store {
    db: Connection,
    nonce: Vec<u8>,
}
type Reply = Result<String, String>;
fn storage(_: rusqlite::Error) -> String {
    "storage failure or busy database".into()
}

impl Store {
    pub fn open(path: &Path, instance: &str, url: &str, init: bool) -> Result<Self, String> {
        ident(instance)?;
        validate_url(url)?;
        if init {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(path)
                .map_err(|_| "cannot create database, use a fresh path")?;
        }
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err("expected a local database file".into());
        }
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(storage)?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")
            .map_err(storage)?;
        if init {
            let tx = db.transaction().map_err(storage)?;
            tx.execute_batch(include_str!("schema.sql"))
                .map_err(storage)?;
            tx.execute(
                "INSERT INTO identity VALUES(?,?,'DEV',randomblob(32))",
                params![instance, url],
            )
            .map_err(storage)?;
            tx.execute("INSERT INTO audit(actor,action,app,ok,reason) VALUES('operator','init','system',1,'ok')",[]).map_err(storage)?;
            tx.commit().map_err(storage)?;
        }
        let nonce = db
            .query_row(
                "SELECT nonce FROM identity WHERE instance=? AND url=? AND env='DEV'",
                params![instance, url],
                |r| r.get(0),
            )
            .map_err(|_| "database identity mismatch or invalid database")?;
        Ok(Self { db, nonce })
    }

    pub fn execute(
        &mut self,
        actor: &str,
        command: &str,
        app: &str,
        args: &[String],
        package: Option<&[u8]>,
    ) -> Reply {
        ident(actor)?;
        ident(app)?;
        let command = if matches!(
            command,
            "create" | "grant" | "access" | "preview" | "apply" | "rollback" | "audit"
        ) {
            command
        } else {
            "unknown"
        };
        let mut tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let before = revision(&tx, app)?;
        let mut sp = tx.savepoint().map_err(storage)?;
        let result = perform(&sp, &self.nonce, actor, command, app, args, package, before);
        if result.is_err() {
            sp.rollback().map_err(storage)?;
        }
        sp.commit().map_err(storage)?;
        let after = revision(&tx, app)?;
        let target = args
            .first()
            .filter(|s| matches!(command, "create" | "grant") && ident(s).is_ok());
        let reason = result.as_ref().err().map(String::as_str).unwrap_or("ok");
        tx.execute("INSERT INTO audit(actor,action,app,target,ok,reason,prior,current) VALUES(?,?,?,?,?,?,?,?)",params![actor,command,app,target,result.is_ok(),reason,before,after]).map_err(storage)?;
        tx.commit().map_err(storage)?;
        result
    }
}
fn revision(db: &Connection, app: &str) -> Result<i64, String> {
    db.query_row(
        "SELECT coalesce(max(rev),0) FROM history WHERE app=?",
        [app],
        |r| r.get(0),
    )
    .map_err(storage)
}
fn principal(s: &str) -> Result<(), String> {
    ident(s)?;
    if matches!(s, "operator" | "deployer" | "auditor") {
        return Err("reserved identity".into());
    }
    Ok(())
}
fn role(db: &Connection, app: &str, user: &str) -> Reply {
    db.query_row(
        "SELECT role FROM members WHERE app=? AND user=?",
        [app, user],
        |r| r.get(0),
    )
    .optional()
    .map_err(storage)?
    .ok_or("access denied".into())
}

#[allow(clippy::too_many_arguments)]
fn perform(
    db: &Connection,
    nonce: &[u8],
    actor: &str,
    command: &str,
    app: &str,
    args: &[String],
    package: Option<&[u8]>,
    rev: i64,
) -> Reply {
    match (actor, command, args) {
        ("operator", "create", [admin]) => {
            if app == "system" {
                return Err("reserved app name".into());
            }
            principal(admin)?;
            if db
                .execute("INSERT OR IGNORE INTO apps VALUES(?)", [app])
                .map_err(storage)?
                == 0
            {
                return Err("app already exists".into());
            }
            db.execute(
                "INSERT INTO members VALUES(?,?,'admin')",
                params![app, admin],
            )
            .map_err(storage)?;
            Ok("created revision 0".into())
        }
        (_, "grant", [user]) => {
            if role(db, app, actor)? != "admin" || user == actor {
                return Err("grant denied".into());
            }
            principal(user)?;
            if db
                .execute(
                    "INSERT OR IGNORE INTO members VALUES(?,?,'member')",
                    params![app, user],
                )
                .map_err(storage)?
                == 0
            {
                return Err("already a member".into());
            }
            Ok("membership granted".into())
        }
        (_, "access", []) => {
            let role = role(db, app, actor)?;
            let version: i64 = db
                .query_row(
                    "SELECT version FROM history WHERE app=? AND rev=?",
                    params![app, rev],
                    |r| r.get(0),
                )
                .optional()
                .map_err(storage)?
                .unwrap_or(0);
            Ok(format!("role={role} revision={rev} version={version}"))
        }
        ("deployer", "preview", [_]) | ("deployer", "apply", [_, _]) => {
            let body = package.ok_or("package unavailable or too large")?;
            let p = parse(body, app)?;
            let max: i64 = db
                .query_row(
                    "SELECT coalesce((SELECT max(version) FROM history WHERE app=name),0)
                 FROM apps WHERE name=?",
                    [app],
                    |r| r.get(0),
                )
                .optional()
                .map_err(storage)?
                .ok_or("unknown app")?;
            if p.version <= max {
                return Err("version must exceed all previously deployed versions".into());
            }
            let token = hash(&[nonce, app.as_bytes(), &rev.to_be_bytes(), body]);
            if command == "preview" {
                return Ok(token);
            }
            if args[1] != token {
                return Err("package or revision changed, preview again".into());
            }
            db.execute(
                "INSERT INTO history VALUES(?,?,?,?)",
                params![app, rev + 1, p.version, body],
            )
            .map_err(storage)?;
            Ok(format!("applied revision {}", rev + 1))
        }
        ("deployer", "rollback", [expected]) => {
            if *expected != rev.to_string() || rev < 2 {
                return Err("expected current revision with a predecessor".into());
            }
            let copied = db.execute(
                "INSERT INTO history SELECT app,?,version,body FROM history WHERE app=? AND rev=?",
                params![rev + 1, app, rev - 1],
            )
            .map_err(storage)?;
            if copied != 1 {
                return Err("missing predecessor".into());
            }
            Ok(format!("rolled back as revision {}", rev + 1))
        }
        ("auditor", "audit", []) => {
            let mut q = db
                .prepare(
                    "SELECT json_object('id',id,'at',at,'instance',instance,'env',env,
                 'actor',actor,'action',action,'app',app,'target',target,
                 'ok',json(CASE WHEN ok THEN 'true' ELSE 'false' END),'reason',reason,'before',prior,'after',current)
                 FROM audit CROSS JOIN identity WHERE app=? ORDER BY id",
                )
                .map_err(storage)?;
            let rows = q
                .query_map([app], |r| r.get::<_, String>(0))
                .map_err(storage)?;
            Ok(rows
                .collect::<Result<Vec<_>, _>>()
                .map_err(storage)?
                .join("\n"))
        }
        _ => Err("access denied or invalid arguments".into()),
    }
}
