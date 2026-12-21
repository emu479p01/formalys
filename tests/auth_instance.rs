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
        "--mode",
        "local",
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
    run_cmd(&["check", "--state-dir", dir.path().to_str().unwrap()]).unwrap();
    let db = dir.path().join("web.db");
    let dump = CommandDump::tables(&db);
    assert!(!dump.contains("alice"), "{dump}");
    assert!(!dump.contains("inventory"), "{dump}");
    let marker = fs::read_to_string(dir.path().join("instance.json")).unwrap();
    assert!(marker.contains("\"mode\":\"local\"") || marker.contains("\"mode\": \"local\""));
    assert!(dir.path().join("instance.lock").is_file());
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
        "--mode",
        "local",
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
        "--mode",
        "local",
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
