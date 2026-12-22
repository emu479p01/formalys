#[path = "common/auth.rs"]
mod auth;

use auth::*;
use std::fs;

#[test]
fn missing_init_flags_name_the_setting() {
    let dir = Dir::new("flags");
    let err = run_cmd(&["init", "--state-dir", dir.path().to_str().unwrap()]).unwrap_err();
    assert!(err.contains("--instance"), "{err}");
}

#[test]
fn removed_sso_init_flags_are_refused() {
    let dir = Dir::new("removed-mode");
    let err = run_cmd(&[
        "init",
        "--state-dir",
        dir.path().to_str().unwrap(),
        "--instance",
        "test",
        "--env",
        "DEV",
        "--origin",
        ORIGIN,
        "--owner-email",
        OWNER,
        "--mode",
        "local",
        "--setup-code",
    ])
    .unwrap_err();
    assert!(err.contains("removed setting --mode"), "{err}");
}

#[test]
fn local_mode_requires_password_or_setup_code() {
    let dir = Dir::new("local-flag");
    let err = run_cmd(&[
        "init",
        "--state-dir",
        dir.path().to_str().unwrap(),
        "--instance",
        "test",
        "--env",
        "DEV",
        "--origin",
        ORIGIN,
        "--owner-email",
        OWNER,
    ])
    .unwrap_err();
    assert!(
        err.contains("--password-file") || err.contains("--setup-code"),
        "{err}"
    );
}

#[test]
fn fresh_local_install_has_one_owner_and_no_demo_data() {
    let dir = Dir::new("t1");
    init_local_password(dir.path());
    let checked = run_cmd(&["check", "--state-dir", dir.path().to_str().unwrap()]).unwrap();
    assert!(checked.contains("owner: present"), "{checked}");
    let db = dir.path().join("web.db");
    let dump = CommandDump::tables(&db);
    assert!(!dump.contains("alice"), "{dump}");
    assert!(!dump.contains("inventory"), "{dump}");
    let marker = fs::read_to_string(dir.path().join("instance.json")).unwrap();
    assert!(
        marker.contains("\"signIn\":\"password\"") || marker.contains("\"signIn\": \"password\"")
    );
    assert!(dir.path().join("instance.lock").is_file());
    let owners = dump.lines().rev().nth(1).unwrap_or("");
    let accounts = dump.lines().last().unwrap_or("");
    assert_eq!(owners, "1", "{dump}");
    assert_eq!(accounts, "1", "{dump}");
}

#[test]
fn legacy_state_is_refused_and_left_byte_identical() {
    let dir = Dir::new("legacy");
    fs::write(dir.path().join("current.json"), b"legacy-bytes").unwrap();
    fs::write(dir.path().join("alice-designer.key"), b"secret-key").unwrap();
    let before_current = fs::read(dir.path().join("current.json")).unwrap();
    let before_key = fs::read(dir.path().join("alice-designer.key")).unwrap();
    let pw = dir.path().with_extension("password");
    write_secret(&pw, PASSWORD);
    let err = run_cmd(&[
        "init",
        "--state-dir",
        dir.path().to_str().unwrap(),
        "--instance",
        "test",
        "--env",
        "DEV",
        "--origin",
        ORIGIN,
        "--owner-email",
        OWNER,
        "--password-file",
        pw.to_str().unwrap(),
    ])
    .unwrap_err();
    assert!(err.contains("legacy") || err.contains("refusing"), "{err}");
    assert_eq!(
        fs::read(dir.path().join("current.json")).unwrap(),
        before_current
    );
    assert_eq!(
        fs::read(dir.path().join("alice-designer.key")).unwrap(),
        before_key
    );
    assert!(!dir.path().join("web.db").exists());
    assert!(!dir.path().join("instance.json").exists());
}

#[test]
fn nonempty_unrecognized_directory_is_refused() {
    let dir = Dir::new("unknown");
    fs::write(dir.path().join("notes.txt"), b"keep-me").unwrap();
    let pw = dir.path().with_extension("password");
    write_secret(&pw, PASSWORD);
    let err = run_cmd(&[
        "init",
        "--state-dir",
        dir.path().to_str().unwrap(),
        "--instance",
        "test",
        "--env",
        "PROD",
        "--origin",
        ORIGIN,
        "--owner-email",
        OWNER,
        "--password-file",
        pw.to_str().unwrap(),
    ])
    .unwrap_err();
    let _ = fs::remove_file(&pw);
    assert!(
        err.contains("unrecognized") || err.contains("refusing"),
        "{err}"
    );
    assert_eq!(fs::read(dir.path().join("notes.txt")).unwrap(), b"keep-me");
    assert!(!dir.path().join("web.db").exists());
}

#[test]
fn symlink_and_legacy_database_are_refused() {
    let dir = Dir::new("symlink");
    let target = dir.path().join("real");
    fs::create_dir(&target).unwrap();
    let link = dir.path().join("state-link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let pw = dir.path().with_extension("password");
    write_secret(&pw, PASSWORD);
    let err = run_cmd(&[
        "init",
        "--state-dir",
        link.to_str().unwrap(),
        "--instance",
        "test",
        "--env",
        "DEV",
        "--origin",
        ORIGIN,
        "--owner-email",
        OWNER,
        "--password-file",
        pw.to_str().unwrap(),
    ])
    .unwrap_err();
    assert!(err.contains("symlink") || err.contains("refusing"), "{err}");

    let legacy = Dir::new("legacy-db");
    fs::write(legacy.path().join("web.db"), b"legacy-db").unwrap();
    let err = run_cmd(&[
        "init",
        "--state-dir",
        legacy.path().to_str().unwrap(),
        "--instance",
        "test",
        "--env",
        "DEV",
        "--origin",
        ORIGIN,
        "--owner-email",
        OWNER,
        "--password-file",
        pw.to_str().unwrap(),
    ])
    .unwrap_err();
    assert!(err.contains("legacy") || err.contains("refusing"), "{err}");
    assert_eq!(
        fs::read(legacy.path().join("web.db")).unwrap(),
        b"legacy-db"
    );
}

#[test]
fn invalid_email_and_short_password_do_not_create_state() {
    let dir = Dir::new("validate-first");
    let pw = dir.path().with_extension("password");
    write_secret(&pw, "short");
    let err = run_cmd(&[
        "init",
        "--state-dir",
        dir.path().to_str().unwrap(),
        "--instance",
        "test",
        "--env",
        "DEV",
        "--origin",
        ORIGIN,
        "--owner-email",
        OWNER,
        "--password-file",
        pw.to_str().unwrap(),
    ])
    .unwrap_err();
    assert!(err.contains("12"), "{err}");
    assert!(!dir.path().join("web.db").exists());
    assert!(!dir.path().join("instance.lock").exists());

    write_secret(&pw, PASSWORD);
    for email in ["owner", "owner@", "@example.test", "o wner@example.test"] {
        let err = run_cmd(&[
            "init",
            "--state-dir",
            dir.path().to_str().unwrap(),
            "--instance",
            "test",
            "--env",
            "DEV",
            "--origin",
            ORIGIN,
            "--owner-email",
            email,
            "--password-file",
            pw.to_str().unwrap(),
        ])
        .unwrap_err();
        assert!(err.contains("email"), "{email}: {err}");
        assert!(!dir.path().join("web.db").exists(), "{email}");
    }
}

#[tokio::test]
async fn missing_auth_config_fails_closed_on_a_provisioned_instance() {
    let dir = Dir::new("not-ready");
    init_local_password(dir.path());
    let app = app(dir.path());
    let db = dir.path().join("web.db");
    let status = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.execute('delete from FW_AuthConfig'); c.commit()",
            db.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let reply = send(&app, "GET", "/api/me", None, None, None).await;
    assert_eq!(reply.status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(reply.json()["code"], "not_ready");
}

#[test]
fn setup_code_install_reports_pending_owner() {
    let dir = Dir::new("pending-check");
    let code = init_local_code(dir.path());
    assert!(!code.is_empty());
    let checked = run_cmd(&["check", "--state-dir", dir.path().to_str().unwrap()]).unwrap();
    assert!(checked.contains("owner: pending"), "{checked}");
    assert!(checked.contains("setup-code: pending"), "{checked}");
}

struct CommandDump;
impl CommandDump {
    fn tables(db: &std::path::Path) -> String {
        let out = std::process::Command::new("python3")
            .args([
                "-c",
                "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print('\\n'.join(r[0] for r in c.execute(\"select name from sqlite_schema\"))); print(c.execute('select count(*) from FW_InstanceOwner').fetchone()[0]); print(c.execute('select count(*) from FW_Account').fetchone()[0])",
                db.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    }
}
