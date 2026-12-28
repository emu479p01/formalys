//! Fresh-instance commands used by the installer: init, check, serve, setup-code, recover-owner.
use crate::{
    access::Environment,
    auth::{
        client_address::{ClientHeader, ProxyTrust, TrustedRange},
        crypto::{self, hash_password, hash_setup_code, normalize_email, password_ok},
        store::{self},
    },
    http::{app, state::*},
    origin,
    schema::{self, Instance},
};
use axum::Extension;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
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
        "check" => check_cmd(&args[1..]),
        "setup-code" => setup_code(&args[1..]),
        "recover-owner" => recover_owner(&args[1..]),
        "serve" => Err((2, "serve is not a synchronous command".into())),
        "backup-create" | "backup-verify" | "backup-prepare" | "restore-protocol" => {
            crate::system::backup::command(cmd, &args[1..])
        }
        _ => Err((2, USAGE.into())),
    }
}

struct InitArgs {
    state_dir: PathBuf,
    instance: String,
    env: String,
    origin: String,
    owner_email: String,
    password_file: Option<PathBuf>,
    password_stdin: bool,
    setup_code: bool,
}

fn init(args: &[String]) -> Result<String, (u8, String)> {
    let parsed = parse_init(args)?;
    refuse_unrecognized(&parsed.state_dir)?;
    if path_exists(&parsed.state_dir)?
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
    let password = match &parsed.password_file {
        Some(path) => Some(read_secret_file(path)?),
        None if parsed.password_stdin => Some(read_secret(std::io::stdin().lock())?),
        None => None,
    };
    let password_hash = if let Some(password) = password {
        if !password_ok(&password) {
            return Err((1, "password must be at least 12 characters".into()));
        }
        Some(hash_password(&password).map_err(|_| (1, "could not hash password".into()))?)
    } else {
        None
    };
    let setup_plain = if parsed.setup_code {
        Some(crypto::generate_setup_code().map_err(|_| (1, "entropy unavailable".into()))?)
    } else {
        None
    };
    let setup_hash = setup_plain.as_ref().map(|c| hash_setup_code(c));
    fs::create_dir_all(&parsed.state_dir)
        .map_err(|_| (1, "could not create state directory".into()))?;
    refuse_symlink(&parsed.state_dir)?;
    set_private_dir(&parsed.state_dir)?;
    let lock = acquire_lock(&parsed.state_dir, true)?;
    let db_path = parsed.state_dir.join("web.db");
    let owner_email = parsed.owner_email.clone();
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
                "INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,?)",
                params![owner_email],
            )?;
            if let Some(hash) = &password_hash {
                tx.execute(
                    "INSERT INTO FW_Account(email, display_name) VALUES(?,?)",
                    params![
                        owner_email,
                        owner_email.split('@').next().unwrap_or(&owner_email)
                    ],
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
                    "INSERT INTO FW_PendingSetup(id, email, setup_hash, setup_expires_at, setup_failures) VALUES(1,?,?,?,0)",
                    params![owner_email, setup_hash, expires],
                )?;
            }
            tx.execute(
                "INSERT INTO FW_AuthAudit(account_id, via, operation, outcome) VALUES(NULL, NULL, 'instance.init', 'success')",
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
        "signIn": "password"
    });
    write_ready_marker(&parsed.state_dir, marker.to_string().as_bytes())?;
    drop(lock);
    Ok(setup_plain.unwrap_or_default())
}

fn parse_init(args: &[String]) -> Result<InitArgs, (u8, String)> {
    let mut state_dir = None;
    let mut instance = None;
    let mut env = None;
    let mut origin = None;
    let mut owner_email = None;
    let mut password_file = None;
    let mut setup_code = false;
    let mut password_stdin = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state-dir" => state_dir = Some(PathBuf::from(need(args, i, "--state-dir")?)),
            "--instance" => instance = Some(need(args, i, "--instance")?.to_string()),
            "--env" => env = Some(need(args, i, "--env")?.to_string()),
            "--origin" => origin = Some(need(args, i, "--origin")?.to_string()),
            "--owner-email" => owner_email = Some(need(args, i, "--owner-email")?.to_string()),
            "--password-file" => {
                password_file = Some(PathBuf::from(need(args, i, "--password-file")?))
            }
            "--password-stdin" => {
                password_stdin = true;
                i += 1;
                continue;
            }
            "--setup-code" => {
                setup_code = true;
                i += 1;
                continue;
            }
            "--mode" | "--access-issuer" | "--access-aud" | "--oidc-issuer"
            | "--oidc-client-id" | "--oidc-secret-file" => {
                return Err((
                    2,
                    format!(
                        "removed setting {}; installation uses email and password only",
                        args[i]
                    ),
                ));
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
    if u8::from(password_file.is_some()) + u8::from(password_stdin) + u8::from(setup_code) != 1 {
        return Err((2, "missing setting --password-file or --setup-code".into()));
    }
    Ok(InitArgs {
        state_dir,
        instance,
        env,
        origin,
        owner_email,
        password_file,
        password_stdin,
        setup_code,
    })
}

fn need<'a>(args: &'a [String], i: usize, flag: &str) -> Result<&'a str, (u8, String)> {
    args.get(i + 1)
        .map(String::as_str)
        .filter(|v| !v.starts_with("--"))
        .ok_or((2, format!("missing setting {flag}")))
}

fn check_cmd(args: &[String]) -> Result<String, (u8, String)> {
    let dir = flag_dir(args)?;
    check_state(&dir).map_err(|e| (1, e))?;
    let db = open_db(&dir.join("web.db")).map_err(|_| (1, "could not open database".into()))?;
    let owners: i64 = db
        .query_row("SELECT count(*) FROM FW_InstanceOwner", [], |r| r.get(0))
        .map_err(|_| (1, "state is not a valid 1.0 instance".into()))?;
    let pending =
        store::pending_setup(&db).map_err(|_| (1, "state is not a valid 1.0 instance".into()))?;
    if owners == 1 {
        Ok("owner: present".into())
    } else if pending.as_ref().is_some_and(|p| p.setup_hash.is_some()) {
        let pending = pending.unwrap();
        if pending.expires_at.is_none_or(|t| t <= crypto::now()) {
            Ok(format!(
                "owner: pending\nsetup-code: pending\nsetup-code: reissue with formalys-web instance setup-code --state-dir {}",
                dir.display()
            ))
        } else {
            Ok("owner: pending\nsetup-code: pending".into())
        }
    } else {
        Ok("owner: pending".into())
    }
}

pub fn check_state(dir: &Path) -> Result<(), String> {
    refuse_unrecognized(dir).map_err(|e| e.1)?;
    refuse_symlink(dir).map_err(|e| e.1)?;
    let marker = dir.join("instance.json");
    let db_path = dir.join("web.db");
    refuse_symlink(&marker).map_err(|e| e.1)?;
    refuse_symlink(&db_path).map_err(|e| e.1)?;
    if !is_regular_file(&marker) || !is_regular_file(&db_path) {
        return Err("state is not a valid 1.0 instance".into());
    }
    validate_marker(&marker)?;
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
        .query_row("SELECT count(*) FROM FW_PendingSetup", [], |r| r.get(0))
        .map_err(|_| "state is not a valid 1.0 instance".to_string())?;
    if !((owners == 1 && pending == 0) || (owners == 0 && pending == 1)) {
        return Err("instance must have exactly one owner or a pending setup".into());
    }
    if store::load_config(&db).ok().flatten().is_none() {
        return Err("state is not a valid 1.0 instance".into());
    }
    Ok(())
}

fn validate_marker(path: &Path) -> Result<(), String> {
    let text =
        fs::read_to_string(path).map_err(|_| "state is not a valid 1.0 instance".to_string())?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "state is not a valid 1.0 instance".to_string())?;
    let schema = value.get("schema").and_then(|v| v.as_i64());
    let instance = value.get("instance").and_then(|v| v.as_str());
    let env = value.get("env").and_then(|v| v.as_str());
    let origin = value.get("origin").and_then(|v| v.as_str());
    if schema != Some(schema::VERSION)
        || instance.is_none_or(|s| s.is_empty())
        || !matches!(env, Some("DEV" | "UAT" | "PROD"))
        || origin.is_none_or(|s| crate::origin::parse_origin(s).is_none())
    {
        return Err("state is not a valid 1.0 instance".into());
    }
    Ok(())
}

fn setup_code(args: &[String]) -> Result<String, (u8, String)> {
    let dir = flag_dir(args)?;
    check_state(&dir).map_err(|e| (1, e))?;
    let mut db = open_db(&dir.join("web.db")).map_err(|_| (1, "could not open database".into()))?;
    let pending =
        store::pending_setup(&db).map_err(|_| (1, "could not read pending setup".into()))?;
    if pending.is_none() {
        return Err((1, "the owner setup is not pending".into()));
    }
    let code = crypto::generate_setup_code().map_err(|_| (1, "entropy unavailable".into()))?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| (1, "could not store setup code".into()))?;
    let updated = tx
        .execute(
            "UPDATE FW_PendingSetup SET setup_hash=?, setup_expires_at=?, setup_failures=0 WHERE id=1",
            params![
                hash_setup_code(&code),
                crypto::now() + crypto::SETUP_TTL_SECS
            ],
        )
        .map_err(|_| (1, "could not store setup code".into()))?;
    if updated != 1 {
        return Err((1, "the owner setup is not pending".into()));
    }
    store::clear_setup_failures(&tx).map_err(|_| (1, "could not store setup code".into()))?;
    store::audit(&tx, None, "setup.code", "success", None);
    tx.commit()
        .map_err(|_| (1, "could not store setup code".into()))?;
    Ok(code)
}

fn recover_owner(args: &[String]) -> Result<String, (u8, String)> {
    let mut state_dir = None;
    let mut owner_email = None;
    let mut password_file = None;
    let mut setup_code = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state-dir" => state_dir = Some(PathBuf::from(need(args, i, "--state-dir")?)),
            "--owner-email" => owner_email = Some(need(args, i, "--owner-email")?.to_string()),
            "--password-file" => {
                password_file = Some(PathBuf::from(need(args, i, "--password-file")?))
            }
            "--setup-code" => {
                setup_code = true;
                i += 1;
                continue;
            }
            other => return Err((2, format!("unknown setting {other}"))),
        }
        i += 2;
    }
    if password_file.is_some() && setup_code {
        return Err((2, "use either --password-file or --setup-code".into()));
    }
    let dir = state_dir.ok_or((2, "missing setting --state-dir".into()))?;
    let email = owner_email.ok_or((2, "missing setting --owner-email".into()))?;
    let email = normalize_email(&email).ok_or((2, "invalid setting --owner-email".into()))?;
    let password_hash = if let Some(path) = &password_file {
        let password = read_secret_file(path)?;
        if !password_ok(&password) {
            return Err((1, "password must be at least 12 characters".into()));
        }
        Some(hash_password(&password).map_err(|_| (1, "could not hash password".into()))?)
    } else {
        None
    };
    check_state(&dir).map_err(|e| (1, e))?;
    let _lock = acquire_lock(&dir, false)?;
    let mut db = open_db(&dir.join("web.db")).map_err(|_| (1, "could not open database".into()))?;
    let setup_plain = if setup_code {
        Some(crypto::generate_setup_code().map_err(|_| (1, "entropy unavailable".into()))?)
    } else {
        None
    };
    // A restored state from an earlier release has not been started yet.
    schema::ensure_additions(&mut db).map_err(|_| (1, "could not recover owner".into()))?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| (1, "could not recover owner".into()))?;
    store::clear_all_login_locks(&tx).map_err(|_| (1, "could not recover owner".into()))?;
    store::clear_all_pending_auth(&tx).map_err(|_| (1, "could not recover owner".into()))?;
    tx.execute(
        "UPDATE FW_AuthConfig SET owner_email=? WHERE id=1",
        [&email],
    )
    .map_err(|_| (1, "could not recover owner".into()))?;
    if store::pending_email(&tx)
        .map_err(|_| (1, "could not recover owner".into()))?
        .is_some()
    {
        if password_hash.is_some() {
            return Err((
                1,
                "owner setup is still pending; use --setup-code, not --password-file".into(),
            ));
        }
        tx.execute("UPDATE FW_PendingSetup SET email=? WHERE id=1", [&email])
            .map_err(|_| (1, "could not recover owner".into()))?;
        if let Some(code) = &setup_plain {
            tx.execute(
                "UPDATE FW_PendingSetup SET setup_hash=?, setup_expires_at=?, setup_failures=0 WHERE id=1",
                params![hash_setup_code(code), crypto::now() + crypto::SETUP_TTL_SECS],
            )
            .map_err(|_| (1, "could not recover owner".into()))?;
        }
    } else if let Some(owner_id) =
        store::owner_account_id(&tx).map_err(|_| (1, "could not recover owner".into()))?
    {
        if setup_plain.is_some() {
            return Err((
                1,
                "setup codes apply only while owner setup is pending".into(),
            ));
        }
        let target_id = if let Some(existing) = store::account_by_email(&tx, &email)
            .map_err(|_| (1, "could not recover owner".into()))?
        {
            tx.execute("UPDATE FW_Account SET enabled=1 WHERE id=?", [existing.id])
                .map_err(|_| (1, "could not recover owner".into()))?;
            tx.execute(
                "UPDATE FW_InstanceOwner SET account_id=? WHERE id=1",
                [existing.id],
            )
            .map_err(|_| (1, "could not recover owner".into()))?;
            existing.id
        } else {
            tx.execute(
                "UPDATE FW_Account SET email=?, enabled=1 WHERE id=?",
                params![email, owner_id],
            )
            .map_err(|_| (1, "could not recover owner".into()))?;
            owner_id
        };
        if let Some(hash) = &password_hash {
            tx.execute(
                "INSERT INTO FW_Credential(account_id, password_hash) VALUES(?,?)
                 ON CONFLICT(account_id) DO UPDATE SET password_hash=excluded.password_hash",
                params![target_id, hash],
            )
            .map_err(|_| (1, "could not recover owner".into()))?;
        } else if store::credential_hash(&tx, target_id)
            .map_err(|_| (1, "could not recover owner".into()))?
            .is_none()
        {
            return Err((
                1,
                "recovered owner has no password; pass --password-file".into(),
            ));
        }
        // The primary owner is not also listed among the added Master Admins.
        tx.execute(
            "DELETE FROM FW_InstanceAdmin WHERE account_id IN (?, ?)",
            [owner_id, target_id],
        )
        .map_err(|_| (1, "could not recover owner".into()))?;
        // Recovery may follow a stolen SSO identity: the owner links again.
        for id in [owner_id, target_id] {
            tx.execute("DELETE FROM FW_Identity WHERE account_id=?", [id])
                .map_err(|_| (1, "could not recover owner".into()))?;
            tx.execute("DELETE FROM FW_SsoLinkAllow WHERE account_id=?", [id])
                .map_err(|_| (1, "could not recover owner".into()))?;
        }
        store::delete_account_sessions(&tx, owner_id)
            .map_err(|_| (1, "could not recover owner".into()))?;
        store::delete_account_sessions(&tx, target_id)
            .map_err(|_| (1, "could not recover owner".into()))?;
        tx.execute("DELETE FROM FW_Session", [])
            .map_err(|_| (1, "could not recover owner".into()))?;
    }
    store::audit(&tx, None, "owner.recover", "success", None);
    tx.commit()
        .map_err(|_| (1, "could not recover owner".into()))?;
    Ok(setup_plain.unwrap_or_default())
}

async fn serve(args: &[String]) -> Result<(), (u8, String)> {
    let mut state_dir = None;
    let mut listen = None;
    let mut cert = None;
    let mut key = None;
    let mut proxies = Vec::new();
    let mut client_header = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--state-dir" => state_dir = Some(PathBuf::from(need(args, i, "--state-dir")?)),
            "--listen" => listen = Some(need(args, i, "--listen")?.to_string()),
            "--tls-cert" => cert = Some(PathBuf::from(need(args, i, "--tls-cert")?)),
            "--tls-key" => key = Some(PathBuf::from(need(args, i, "--tls-key")?)),
            "--trusted-proxy" => {
                let text = need(args, i, "--trusted-proxy")?;
                proxies.push(TrustedRange::parse(text).map_err(|e| (2, e))?);
            }
            "--client-address-header" => {
                let text = need(args, i, "--client-address-header")?;
                client_header = Some(ClientHeader::parse(text).ok_or((
                    2,
                    "expected --client-address-header cf-connecting-ip or x-forwarded-for".into(),
                ))?);
            }
            other => return Err((2, format!("unknown setting {other}"))),
        }
        i += 2;
    }
    let trust = match (proxies.is_empty(), client_header) {
        (true, None) => ProxyTrust::default(),
        (false, Some(header)) => ProxyTrust {
            ranges: proxies,
            header: Some(header),
        },
        _ => {
            return Err((
                2,
                "--trusted-proxy and --client-address-header must be given together".into(),
            ));
        }
    };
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
    let router = gated_router(&state)?;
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
        .serve(
            router
                .layer(Extension(trust))
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .map_err(|_| (1, "HTTPS server failed".into()))?;
    Ok(())
}

// The runner arms the gate, confirms readiness, then durably selects this
// release before allowing application traffic.
fn gated_router(state: &AppState) -> Result<axum::Router, (u8, String)> {
    let router = app::build(state.clone());
    // Background work starts once and never from a request. A release on trial
    // starts it only after activation, so it writes nothing before that.
    let Some(value) = std::env::var_os("FORMALYS_ACTIVATION_FD") else {
        crate::http::routes::start_background(state);
        return Ok(router);
    };
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        use std::sync::{Arc, atomic::AtomicU8};
        let fd = value
            .to_str()
            .and_then(|value| value.parse::<i32>().ok())
            .filter(|fd| *fd >= 3)
            .ok_or((2, "invalid activation descriptor".into()))?;
        // The runner transfers ownership of the read end of its activation pipe.
        let mut pipe = unsafe { File::from_raw_fd(fd) };
        let phase = Arc::new(AtomicU8::new(0));
        let signal = Arc::clone(&phase);
        let background = state.clone();
        let runtime = tokio::runtime::Handle::current();
        std::thread::spawn(move || {
            use std::sync::atomic::Ordering;
            for (byte, phase) in [(b'A', 1), (b'B', 2)] {
                let mut received = [0];
                if pipe.read_exact(&mut received).is_err() || received[0] != byte {
                    std::process::exit(3);
                }
                signal.store(phase, Ordering::Release);
            }
            let _entered = runtime.enter();
            crate::http::routes::start_background(&background);
        });
        Ok(router.layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                let phase = Arc::clone(&phase);
                async move {
                    gated_request(
                        phase.load(std::sync::atomic::Ordering::Acquire),
                        request,
                        next,
                    )
                    .await
                }
            },
        )))
    }
    #[cfg(not(unix))]
    {
        let _ = value;
        Err((
            2,
            "activation descriptor is unsupported on this platform".into(),
        ))
    }
}

#[cfg(unix)]
async fn gated_request(
    phase: u8,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::{
        http::{Method, StatusCode},
        response::IntoResponse,
    };
    if phase == 2 {
        next.run(request).await
    } else if request.method() == Method::GET && request.uri().path() == "/api/health" {
        axum::Json(json!({"ok": true, "activation": if phase == 1 { "armed" } else { "trial" }}))
            .into_response()
    } else {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    }
}

pub fn load_app(dir: &Path) -> Result<AppState, String> {
    check_state(dir)?;
    let mut db = open_db(&dir.join("web.db")).map_err(|_| "could not open database".to_string())?;
    schema::ensure_additions(&mut db).map_err(|_| "could not add new tables".to_string())?;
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

fn path_exists(path: &Path) -> Result<bool, (u8, String)> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err((1, format!("could not inspect {}", path.display()))),
    }
}

fn refuse_symlink(path: &Path) -> Result<(), (u8, String)> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err((1, format!("refusing symlink at {}", path.display())))
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err((1, format!("could not inspect {}", path.display()))),
    }
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
}

fn refuse_unrecognized(dir: &Path) -> Result<(), (u8, String)> {
    if !path_exists(dir)? {
        return Ok(());
    }
    refuse_symlink(dir)?;
    let meta = fs::symlink_metadata(dir)
        .map_err(|_| (1, format!("{} is not a state directory", dir.display())))?;
    if !meta.is_dir() {
        return Err((1, format!("{} is not a state directory", dir.display())));
    }
    let legacy = ["current.json", "alice-designer.key"];
    for name in legacy {
        let path = dir.join(name);
        if path_exists(&path)? {
            return Err((
                1,
                format!("refusing legacy state in {}: found {name}", dir.display()),
            ));
        }
    }
    let db = dir.join("web.db");
    if path_exists(&db)? && !path_exists(&dir.join("instance.json"))? {
        return Err((1, format!("refusing legacy database in {}", dir.display())));
    }
    if path_exists(&dir.join("instance.json"))? {
        return Ok(());
    }
    let nonempty = dir
        .read_dir()
        .map(|mut d| d.next().is_some())
        .unwrap_or(true);
    if nonempty && !path_exists(&db)? {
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
    refuse_symlink(&path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if create {
        options.create(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        options.custom_flags(libc::O_NOFOLLOW);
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
    db.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA busy_timeout=5000;",
    )?;
    Ok(db)
}

fn read_secret_file(path: &Path) -> Result<String, (u8, String)> {
    refuse_symlink(path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| (1, "could not read secret file".into()))?;
    let metadata = file
        .metadata()
        .map_err(|_| (1, "could not read secret file".into()))?;
    if !metadata.is_file() {
        return Err((1, "secret file must be a regular file".into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        // geteuid has no preconditions.
        if metadata.uid() != unsafe { geteuid() } || metadata.mode() & 0o077 != 0 {
            return Err((
                1,
                "secret file must be private and owned by the service user".into(),
            ));
        }
    }
    read_secret(file)
}

fn read_secret(reader: impl Read) -> Result<String, (u8, String)> {
    let mut buf = String::new();
    reader
        .take(4097)
        .read_to_string(&mut buf)
        .map_err(|_| (1, "could not read secret file".into()))?;
    if buf.len() > 4096 {
        return Err((1, "secret exceeds size limit".into()));
    }
    let value = buf.trim_end_matches(['\n', '\r']).to_string();
    if value.is_empty() {
        return Err((1, "secret file is empty".into()));
    }
    Ok(value)
}

fn write_ready_marker(dir: &Path, bytes: &[u8]) -> Result<(), (u8, String)> {
    let tmp = dir.join("instance.json.tmp");
    let dest = dir.join("instance.json");
    refuse_symlink(&tmp)?;
    refuse_symlink(&dest)?;
    let _ = fs::remove_file(&tmp);
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options
        .open(&tmp)
        .map_err(|_| (1, "could not write ready marker".into()))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| (1, "could not write ready marker".into()))?;
    drop(file);
    fs::rename(&tmp, &dest).map_err(|_| (1, "could not write ready marker".into()))?;
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|_| (1, "could not write ready marker".into()))?;
    Ok(())
}

fn set_private_dir(path: &Path) -> Result<(), (u8, String)> {
    refuse_symlink(path)?;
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
