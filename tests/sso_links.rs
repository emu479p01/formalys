//! Black-box checks for `formalys-web sso-link-*`. Synthetic data only.

use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

const ISSUER: &str = "https://idp-secret.test/realm";
const SUBJECT: &str = "subject-SECRET-7";
const CTX: [&str; 3] = ["demo", "DEV", "https://demo.test:8443"];

fn web(db: &str, cmd: &str, extra: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_formalys-web"))
        .args([cmd, db])
        .args(CTX)
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

fn plan(user: &str, role: &str) -> Vec<u8> {
    json!({"format":"formalys.sso-mapping-plan.v1","mappings":[
        {"issuer":ISSUER,"subject":SUBJECT,"user":user,"app":"inventory","expected_role":role}]})
    .to_string()
    .into_bytes()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn apply_list_reapply_fail_revoke_never_print_raw_identity() {
    let dir = std::env::temp_dir().join(format!("formalys-links-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("web.db");
    let db = db.to_str().unwrap();
    assert!(web(db, "init", &[], b"").status.success());
    assert!(
        web(db, "issue", &["bob", "viewer", "inventory"], b"")
            .status
            .success()
    );
    let mut all = String::new();
    let o = web(db, "sso-link-apply", &[], &plan("bob", "viewer"));
    assert!(o.status.success(), "{}", text(&o));
    all += &text(&o);
    let o = web(db, "sso-link-list", &[], b"");
    assert!(o.status.success());
    all += &text(&o);
    let listed: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(listed["links"][0]["user"], "bob");
    let o = web(db, "sso-link-apply", &[], &plan("bob", "viewer"));
    all += &text(&o);
    let report: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(report["rows"][0]["status"], "unchanged");
    let o = web(db, "sso-link-apply", &[], &plan("bob", "editor"));
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("sso link apply failed"));
    all += &text(&o);
    let o = web(db, "sso-link-revoke", &["bob"], b"");
    assert!(o.status.success());
    assert_eq!(
        web(db, "sso-link-revoke", &["bob"], b"").status.code(),
        Some(1)
    );
    all += &text(&o);
    let o = web(db, "sso-link-list", &[], b"");
    assert_eq!(
        serde_json::from_slice::<Value>(&o.stdout).unwrap()["links"],
        json!([])
    );
    for secret in [ISSUER, SUBJECT, "idp-secret", "SECRET"] {
        assert!(!all.contains(secret), "{secret}");
    }
    let events = rusqlite::Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM events WHERE action LIKE 'sso.%' AND (target LIKE '%secret%' OR user LIKE '%secret%')",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    assert_eq!(events, 0);
    let _ = std::fs::remove_dir_all(dir);
}

fn schema9(name: &str) -> (std::path::PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("formalys-links-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("web.db");
    let path = db.to_str().unwrap().to_string();
    assert!(web(&path, "init", &[], b"").status.success());
    assert!(
        web(&path, "issue", &["alice", "designer", "inventory"], b"")
            .status
            .success()
    );
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("DROP TABLE sso_links; PRAGMA user_version=9;")
        .unwrap();
    (dir, path)
}

fn version(db: &str) -> i64 {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn invalid_plan_leaves_schema_9_untouched() {
    let (dir, db) = schema9("badplan");
    let o = web(&db, "sso-link-apply", &[], b"{not json");
    assert!(!o.status.success());
    assert_eq!(version(&db), 9);
    let o = web(
        &db,
        "sso-link-apply",
        &[],
        br#"{"format":"x","mappings":[]}"#,
    );
    assert!(!o.status.success());
    assert_eq!(version(&db), 9);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn preflight_reads_a_schema_9_file_without_migrating_it() {
    let (dir, db) = schema9("preflight9");
    let o = web(&db, "sso-preflight", &[], &plan("alice", "designer"));
    assert!(o.status.success(), "{}", text(&o));
    let report: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(report["ok"], true);
    assert_eq!(version(&db), 9);
    let _ = std::fs::remove_dir_all(dir);
}
