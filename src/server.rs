//! Fresh-instance commands used by the installer: init, check, serve, setup-code, recover-owner.
use crate::{
    access::Environment,
    auth::{
        crypto::{self, hash_password, hash_setup_code, normalize_email, password_ok},
        store::{self, Mode},
    },
    http::{app, state::*},
    origin,
    schema::{self, Instance},
};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::json;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const USAGE: &str = "formalys-web instance init|check|serve|setup-code|recover-owner ...";

pub async fn instance(args: &[String]) -> Result<(), (u8, String)> {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err((2, USAGE.into()));
    };
    match cmd {
        "serve" => serve(&args[1..]).await,
        _ => {
            let printed = command(args)?;
            if !printed.is_empty() {
                println!("{printed}");
            }
            Ok(())
        }
    }
}

/// Run a non-serve instance command and return any stdout text (setup codes).
pub fn command(args: &[String]) -> Result<String, (u8, String)> {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err((2, USAGE.into()));
    };
    match cmd {
        "init" => init(&args[1..]),
        "check" => check_cmd(&args[1..]).map(|()| String::new()),
        "setup-code" => setup_code(&args[1..]),
        "recover-owner" => recover_owner(&args[1..]).map(|()| String::new()),
        "serve" => Err((2, "serve is not a synchronous command".into())),
        _ => Err((2, USAGE.into())),
    }
}

struct InitArgs {
    state_dir: PathBuf,
    instance: String,
    env: String,
    origin: String,
    owner_email: String,
    mode: Mode,
    password_file: Option<PathBuf>,
    setup_code: bool,
    access_issuer: Option<String>,
    access_aud: Option<String>,
    oidc_issuer: Option<String>,
    oidc_client_id: Option<String>,
    oidc_secret_file: Option<PathBuf>,
}

fn init(args: &[String]) -> Result<String, (u8, String)> {
    let parsed = parse_init(args)?;
    refuse_unrecognized(&parsed.state_dir)?;
    if parsed.state_dir.exists()
        && parsed
            .state_dir
            .read_dir()
            .map(|mut d| d.next().is_some())
            .unwrap_or(false)
    {
        return Err((
            1,
            format!(
                "state directory {} is not empty",
                parsed.state_dir.display()
            ),
        ));
    }
    fs::create_dir_all(&parsed.state_dir)
        .map_err(|_| (1, "could not create state directory".into()))?;
    set_private_dir(&parsed.state_dir)?;
    let lock = acquire_lock(&parsed.state_dir, true)?;
    let db_path = parsed.state_dir.join("web.db");
    let password_hash = if parsed.mode == Mode::Local {
        if let Some(path) = &parsed.password_file {
            let password = read_secret_file(path)?;
            if !password_ok(&password) {
                return Err((1, "password must be at least 12 characters".into()));
            }
            Some(hash_password(&password).map_err(|_| (1, "could not hash password".into()))?)
        } else {
            None
        }
    } else {
        None
    };
    let setup_plain = if parsed.mode == Mode::Local && parsed.setup_code {
        Some(crypto::generate_setup_code().map_err(|_| (1, "entropy unavailable".into()))?)
    } else {
        None
    };
    let setup_hash = setup_plain.as_ref().map(|c| hash_setup_code(c));
    let oidc_secret = if let Some(path) = &parsed.oidc_secret_file {
        Some(read_secret_file(path)?)
    } else {
        None
    };
    let owner_email = parsed.owner_email.clone();
    let mode = parsed.mode;
    let access_issuer = parsed.access_issuer.clone();
    let access_aud = parsed.access_aud.clone();
    let oidc_issuer = parsed.oidc_issuer.clone();
    let oidc_client_id = parsed.oidc_client_id.clone();
    let instance = parsed.instance.clone();
    let env = parsed.env.clone();
    let origin = parsed.origin.clone();
    schema::initialize(
        &db_path,
        Instance {
            name: &instance,
            environment: &env,
            origin: &origin,
        },
        |tx| {
            tx.execute(
                "INSERT INTO FW_AuthConfig(id, mode, owner_email, access_issuer, access_aud, oidc_issuer, oidc_client_id, oidc_secret) VALUES(1,?,?,?,?,?,?,?)",
                params![
                    mode.as_str(),
                    owner_email,
                    access_issuer,
                    access_aud,
                    oidc_issuer,
                    oidc_client_id,
                    oidc_secret
                ],
            )?;
            if let Some(hash) = &password_hash {
                tx.execute(
                    "INSERT INTO FW_Account(email, display_name) VALUES(?,?)",
                    params![owner_email, owner_email.split('@').next().unwrap_or(&owner_email)],
                )?;
                let account_id = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO FW_Credential(account_id, password_hash) VALUES(?,?)",
                    params![account_id, hash],
                )?;
                tx.execute(
                    "INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,?)",
                    [account_id],
                )?;
            } else {
                let expires = setup_hash
                    .as_ref()
                    .map(|_| crypto::now() + crypto::SETUP_TTL_SECS);
                tx.execute(
                    "INSERT INTO FW_PendingClaim(id, email, setup_hash, setup_expires_at, setup_failures) VALUES(1,?,?,?,0)",
                    params![owner_email, setup_hash, expires],
                )?;
            }
            tx.execute(
                "INSERT INTO FW_AuthAudit(account_id, operation, outcome) VALUES(NULL, 'instance.init', 'success')",
                [],
            )?;
            tx.execute(
                "INSERT INTO FW_Audit(account_id, operation, revision, outcome) VALUES(NULL, 'instance.init', 0, 'success')",
                [],
            )?;
            Ok(())
        },
    )
    .map_err(|e| (1, install_message(e)))?;
    let marker = json!({
        "schema": schema::VERSION,
        "instance": parsed.instance,
        "env": parsed.env,
        "origin": parsed.origin,
        "mode": parsed.mode.as_str()
    });
    write_private(
        &parsed.state_dir.join("instance.json"),
        marker.to_string().as_bytes(),
    )?;
    drop(lock);
    Ok(setup_plain.unwrap_or_default())
}

fn parse_init(args: &[String]) -> Result<InitArgs, (u8, String)> {
    let mut state_dir = None;
    let mut instance = None;
    let mut env = None;
    let mut origin = None;
    let mut owner_email = None;
    let mut mode = None;
    let mut password_file = None;
    let mut setup_code = false;
    let mut access_issuer = None;
    let mut access_aud = None;
    let mut oidc_issuer = None;
    let mut oidc_client_id = None;
    let mut oidc_secret_file = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state-dir" => state_dir = Some(PathBuf::from(need(args, i, "--state-dir")?)),
            "--instance" => instance = Some(need(args, i, "--instance")?.to_string()),
            "--env" => env = Some(need(args, i, "--env")?.to_string()),
            "--origin" => origin = Some(need(args, i, "--origin")?.to_string()),
            "--owner-email" => owner_email = Some(need(args, i, "--owner-email")?.to_string()),
            "--mode" => mode = Some(need(args, i, "--mode")?.to_string()),
            "--password-file" => {
                password_file = Some(PathBuf::from(need(args, i, "--password-file")?))
            }
            "--setup-code" => {
                setup_code = true;
                i += 1;
                continue;
            }
            "--access-issuer" => {
                access_issuer = Some(need(args, i, "--access-issuer")?.to_string())
            }
            "--access-aud" => access_aud = Some(need(args, i, "--access-aud")?.to_string()),
            "--oidc-issuer" => oidc_issuer = Some(need(args, i, "--oidc-issuer")?.to_string()),
            "--oidc-client-id" => {
                oidc_client_id = Some(need(args, i, "--oidc-client-id")?.to_string())
            }
            "--oidc-secret-file" => {
                oidc_secret_file = Some(PathBuf::from(need(args, i, "--oidc-secret-file")?))
            }
            other => return Err((2, format!("unknown setting {other}"))),
        }
        i += 2;
    }
    let state_dir = state_dir.ok_or((2, "missing setting --state-dir".into()))?;
    let instance = instance.ok_or((2, "missing setting --instance".into()))?;
    let env = env.ok_or((2, "missing setting --env".into()))?;
    let origin = origin.ok_or((2, "missing setting --origin".into()))?;
    let owner_email = owner_email.ok_or((2, "missing setting --owner-email".into()))?;
    let mode_text = mode.ok_or((2, "missing setting --mode".into()))?;
    if crate::validate_identifier(&instance).is_err() {
        return Err((2, "invalid setting --instance".into()));
    }
    if !matches!(env.as_str(), "DEV" | "UAT" | "PROD") {
        return Err((2, "invalid setting --env".into()));
    }
    if origin::parse_origin(&origin).is_none() {
        return Err((2, "invalid setting --origin".into()));
    }
    let owner_email =
        normalize_email(&owner_email).ok_or((2, "invalid setting --owner-email".into()))?;
    let mode = Mode::parse(&mode_text).ok_or((2, "invalid setting --mode".into()))?;
    match mode {
        Mode::Local => {
            if password_file.is_some() == setup_code {
                return Err((2, "missing setting --password-file or --setup-code".into()));
            }
        }
        Mode::Access => {
            if access_issuer.as_deref().unwrap_or("").is_empty() {
                return Err((2, "missing setting --access-issuer".into()));
            }
            if access_aud.as_deref().unwrap_or("").is_empty() {
                return Err((2, "missing setting --access-aud".into()));
            }
        }
        Mode::Oidc => {
            if oidc_issuer.as_deref().unwrap_or("").is_empty() {
                return Err((2, "missing setting --oidc-issuer".into()));
            }
            if oidc_client_id.as_deref().unwrap_or("").is_empty() {
                return Err((2, "missing setting --oidc-client-id".into()));
            }
            if oidc_secret_file.is_none() {
                return Err((2, "missing setting --oidc-secret-file".into()));
            }
        }
    }
    Ok(InitArgs {
        state_dir,
        instance,
        env,
        origin,
        owner_email,
        mode,
        password_file,
        setup_code,
        access_issuer,
        access_aud,
        oidc_issuer,
        oidc_client_id,
        oidc_secret_file,
    })
}

fn need<'a>(args: &'a [String], i: usize, flag: &str) -> Result<&'a str, (u8, String)> {
    args.get(i + 1)
        .map(String::as_str)
        .filter(|v| !v.starts_with("--"))
        .ok_or((2, format!("missing setting {flag}")))
}

fn check_cmd(args: &[String]) -> Result<(), (u8, String)> {
    let dir = flag_dir(args)?;
    check_state(&dir).map_err(|e| (1, e))
}

pub fn check_state(dir: &Path) -> Result<(), String> {
    refuse_unrecognized(dir).map_err(|e| e.1)?;
    let marker = dir.join("instance.json");
    let db_path = dir.join("web.db");
    if !marker.is_file() || !db_path.is_file() {
        return Err("state is not a valid 1.0 instance".into());
    }
    let db = open_db(&db_path).map_err(|_| "state is not a valid 1.0 instance".to_string())?;
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|_| "state is not a valid 1.0 instance".to_string())?;
    if version != schema::VERSION {
        return Err("state is not a valid 1.0 instance".into());
    }
    let owners: i64 = db
        .query_row("SELECT count(*) FROM FW_InstanceOwner", [], |r| r.get(0))
        .map_err(|_| "state is not a valid 1.0 instance".to_string())?;
    let pending: i64 = db
        .query_row("SELECT count(*) FROM FW_PendingClaim", [], |r| r.get(0))
        .map_err(|_| "state is not a valid 1.0 instance".to_string())?;
    if !((owners == 1 && pending == 0) || (owners == 0 && pending == 1)) {
        return Err("instance must have exactly one owner or a pending claim".into());
    }
    if store::load_config(&db).ok().flatten().is_none() {
        return Err("state is not a valid 1.0 instance".into());
    }
    Ok(())
}

fn setup_code(args: &[String]) -> Result<String, (u8, String)> {
    let dir = flag_dir(args)?;
    check_state(&dir).map_err(|e| (1, e))?;
    let db = open_db(&dir.join("web.db")).map_err(|_| (1, "could not open database".into()))?;
    let config = store::load_config(&db)
        .map_err(|_| (1, "could not read identity settings".into()))?
        .ok_or((1, "state is not a valid 1.0 instance".into()))?;
    if config.mode != Mode::Local {
        return Err((1, "setup codes apply only in local mode".into()));
    }
    let pending =
        store::pending_setup(&db).map_err(|_| (1, "could not read pending claim".into()))?;
    if pending.is_none() {
        return Err((1, "the owner claim is not pending".into()));
    }
    let code = crypto::generate_setup_code().map_err(|_| (1, "entropy unavailable".into()))?;
    db.execute(
        "UPDATE FW_PendingClaim SET setup_hash=?, setup_expires_at=?, setup_failures=0 WHERE id=1",
        params![
            hash_setup_code(&code),
            crypto::now() + crypto::SETUP_TTL_SECS
        ],
    )
    .map_err(|_| (1, "could not store setup code".into()))?;
    store::audit(&db, None, "setup.code", "success");
    Ok(code)
}

fn recover_owner(args: &[String]) -> Result<(), (u8, String)> {
    let mut state_dir = None;
    let mut owner_email = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state-dir" => state_dir = Some(PathBuf::from(need(args, i, "--state-dir")?)),
            "--owner-email" => owner_email = Some(need(args, i, "--owner-email")?.to_string()),
            other => return Err((2, format!("unknown setting {other}"))),
        }
        i += 2;
    }
    let dir = state_dir.ok_or((2, "missing setting --state-dir".into()))?;
    let email = owner_email.ok_or((2, "missing setting --owner-email".into()))?;
    let email = normalize_email(&email).ok_or((2, "invalid setting --owner-email".into()))?;
    check_state(&dir).map_err(|e| (1, e))?;
    let _lock = acquire_lock(&dir, false)?;
    let mut db = open_db(&dir.join("web.db")).map_err(|_| (1, "could not open database".into()))?;
    let config = store::load_config(&db)
        .map_err(|_| (1, "could not read identity settings".into()))?
        .ok_or((1, "state is not a valid 1.0 instance".into()))?;
    let tx = db
        .transaction()
        .map_err(|_| (1, "could not recover owner".into()))?;
    tx.execute(
        "UPDATE FW_AuthConfig SET owner_email=? WHERE id=1",
        [&email],
    )
    .map_err(|_| (1, "could not recover owner".into()))?;
    if store::pending_email(&tx)
        .map_err(|_| (1, "could not recover owner".into()))?
        .is_some()
    {
        tx.execute("UPDATE FW_PendingClaim SET email=? WHERE id=1", [&email])
            .map_err(|_| (1, "could not recover owner".into()))?;
    } else if let Some(owner_id) =
        store::owner_account_id(&tx).map_err(|_| (1, "could not recover owner".into()))?
    {
        if config.mode == Mode::Local {
            if let Some(existing) = store::account_by_email(&tx, &email)
                .map_err(|_| (1, "could not recover owner".into()))?
            {
                tx.execute(
                    "UPDATE FW_InstanceOwner SET account_id=? WHERE id=1",
                    [existing.id],
                )
                .map_err(|_| (1, "could not recover owner".into()))?;
                store::delete_account_sessions(&tx, owner_id)
                    .map_err(|_| (1, "could not recover owner".into()))?;
                store::delete_account_sessions(&tx, existing.id)
                    .map_err(|_| (1, "could not recover owner".into()))?;
            } else {
                tx.execute(
                    "UPDATE FW_Account SET email=? WHERE id=?",
                    params![email, owner_id],
                )
                .map_err(|_| (1, "could not recover owner".into()))?;
                store::delete_account_sessions(&tx, owner_id)
                    .map_err(|_| (1, "could not recover owner".into()))?;
            }
        } else {
            tx.execute("DELETE FROM FW_Session", [])
                .map_err(|_| (1, "could not recover owner".into()))?;
            tx.execute("DELETE FROM FW_Identity WHERE account_id=?", [owner_id])
                .map_err(|_| (1, "could not recover owner".into()))?;
            tx.execute("DELETE FROM FW_InstanceOwner WHERE id=1", [])
                .map_err(|_| (1, "could not recover owner".into()))?;
            tx.execute(
                "INSERT INTO FW_PendingClaim(id, email, setup_hash, setup_expires_at, setup_failures) VALUES(1,?,NULL,NULL,0)",
                [&email],
            )
            .map_err(|_| (1, "could not recover owner".into()))?;
        }
    }
    store::audit(&tx, None, "owner.recover", "success");
    tx.commit()
        .map_err(|_| (1, "could not recover owner".into()))?;
    Ok(())
}

async fn serve(args: &[String]) -> Result<(), (u8, String)> {
    let mut state_dir = None;
    let mut listen = None;
    let mut cert = None;
    let mut key = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state-dir" => state_dir = Some(PathBuf::from(need(args, i, "--state-dir")?)),
            "--listen" => listen = Some(need(args, i, "--listen")?.to_string()),
            "--tls-cert" => cert = Some(PathBuf::from(need(args, i, "--tls-cert")?)),
            "--tls-key" => key = Some(PathBuf::from(need(args, i, "--tls-key")?)),
            other => return Err((2, format!("unknown setting {other}"))),
        }
        i += 2;
    }
    let dir = state_dir.ok_or((2, "missing setting --state-dir".into()))?;
    let listen = listen.ok_or((2, "missing setting --listen".into()))?;
    let cert = cert.ok_or((2, "missing setting --tls-cert".into()))?;
    let key = key.ok_or((2, "missing setting --tls-key".into()))?;
    check_state(&dir).map_err(|e| (1, e))?;
    let addr = origin::parse_listen(&listen).ok_or((
        2,
        "expected --listen ADDR:PORT with an IP literal and a port of 1024 or more".into(),
    ))?;
    let _lock = acquire_lock(&dir, false)?;
    let state = load_app(&dir).map_err(|e| (1, e))?;
    let config = axum_server::tls_rustls::RustlsConfig::from_pem_file(&cert, &key)
        .await
        .map_err(|_| (1, "could not load TLS certificate and key".into()))?;
    eprintln!(
        "Formalys {} | {} | {} | listen {addr} (tls)",
        state.instance.environment.as_str(),
        state.instance.name,
        state.instance.origin
    );
    axum_server::tls_rustls::bind_rustls(addr, config)
        .first_request_timeout(Duration::from_secs(10))
        .serve(app::build(state).into_make_service())
        .await
        .map_err(|_| (1, "HTTPS server failed".into()))?;
    Ok(())
}

pub fn load_app(dir: &Path) -> Result<AppState, String> {
    check_state(dir)?;
    let db = open_db(&dir.join("web.db")).map_err(|_| "could not open database".to_string())?;
    let (name, env, origin): (String, String, String) = db
        .query_row(
            "SELECT instance, env, origin FROM web_identity WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| "could not read instance identity".to_string())?;
    let environment = match env.as_str() {
        "DEV" => Environment::Dev,
        "UAT" => Environment::Uat,
        "PROD" => Environment::Prod,
        _ => return Err("invalid environment".into()),
    };
    Ok(AppState::new(
        InstanceInfo {
            name,
            environment,
            origin,
            state_dir: dir.to_path_buf(),
        },
        db,
    ))
}

fn flag_dir(args: &[String]) -> Result<PathBuf, (u8, String)> {
    if args.len() == 2 && args[0] == "--state-dir" {
        Ok(PathBuf::from(&args[1]))
    } else {
        Err((2, "missing setting --state-dir".into()))
    }
}

fn refuse_unrecognized(dir: &Path) -> Result<(), (u8, String)> {
    if !dir.exists() {
        return Ok(());
    }
    if !dir.is_dir() {
        return Err((1, format!("{} is not a state directory", dir.display())));
    }
    let legacy = ["current.json", "alice-designer.key"];
    for name in legacy {
        if dir.join(name).exists() {
            return Err((
                1,
                format!("refusing legacy state in {}: found {name}", dir.display()),
            ));
        }
    }
    let db = dir.join("web.db");
    if db.exists() && !dir.join("instance.json").exists() {
        return Err((1, format!("refusing legacy database in {}", dir.display())));
    }
    if dir.join("instance.json").exists() {
        return Ok(());
    }
    let nonempty = dir
        .read_dir()
        .map(|mut d| d.next().is_some())
        .unwrap_or(true);
    if nonempty && !db.exists() {
        return Err((
            1,
            format!(
                "refusing nonempty unrecognized state directory {}",
                dir.display()
            ),
        ));
    }
    Ok(())
}

fn acquire_lock(dir: &Path, create: bool) -> Result<File, (u8, String)> {
    let path = dir.join("instance.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if create {
        options.create(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(&path)
        .map_err(|_| (1, "could not open instance lock".into()))?;
    file.try_lock()
        .map_err(|_| (1, "the service must be stopped".into()))?;
    Ok(file)
}

fn open_db(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
    Ok(db)
}

fn read_secret_file(path: &Path) -> Result<String, (u8, String)> {
    let file = File::open(path).map_err(|_| (1, "could not read secret file".into()))?;
    let mut buf = String::new();
    file.take(4096)
        .read_to_string(&mut buf)
        .map_err(|_| (1, "could not read secret file".into()))?;
    let value = buf.trim_end_matches(['\n', '\r']).to_string();
    if value.is_empty() {
        return Err((1, "secret file is empty".into()));
    }
    Ok(value)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), (u8, String)> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|_| (1, "could not write ready marker".into()))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| (1, "could not write ready marker".into()))?;
    Ok(())
}

fn set_private_dir(path: &Path) -> Result<(), (u8, String)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| (1, "could not protect state directory".into()))?;
    }
    Ok(())
}

fn install_message(err: schema::InstallError) -> String {
    match err {
        schema::InstallError::ExistingState => "database already exists".into(),
        schema::InstallError::InvalidIdentity => "invalid instance identity".into(),
        schema::InstallError::File(_) => "could not create database".into(),
        schema::InstallError::Database(_) => "could not initialize database".into(),
    }
}
