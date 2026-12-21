#[path = "common/auth.rs"]
mod auth;

use formalys::auth::http::{HttpClient, LoopbackClient, UreqClient};

#[test]
fn production_client_rejects_http_userinfo_and_loopback() {
    let client = UreqClient::new();
    assert!(client.get("http://127.0.0.1/jwks").is_err());
    assert!(client.get("https://127.0.0.1/jwks").is_err());
    assert!(client.get("http://127.0.0.1:80@evil.test/jwks").is_err());
    assert!(client.get("https://user:pass@example.test/jwks").is_err());
}

#[test]
fn loopback_client_rejects_userinfo_and_non_loopback_hosts() {
    let client = LoopbackClient::new();
    assert!(client.get("http://127.0.0.1:80@evil.test/jwks").is_err());
    assert!(client.get("http://example.test/jwks").is_err());
}

#[test]
fn old_pending_claim_table_is_removed_by_design() {
    let dir = auth::Dir::new("no-claim");
    auth::init_local_password(dir.path());
    let db = dir.path().join("web.db");
    let out = std::process::Command::new("python3")
        .args([
            "-c",
            "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); names=[r[0] for r in c.execute(\"select name from sqlite_schema where type='table'\")]; print('FW_PendingClaim' in names); print('FW_PendingSetup' in names); print(any(r[1]=='oidc_secret' for r in c.execute('pragma table_info(FW_AuthConfig)')))",
            db.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines, ["False", "True", "False"], "{text}");
}
