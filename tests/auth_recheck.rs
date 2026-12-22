//! The state changes between a request's checks and its write. The write must
//! read it again inside its transaction. The seam stands in for another request
//! or another process; no test sleeps.
#[path = "common/auth.rs"]
mod auth;

use auth::*;
use axum::http::StatusCode;
use formalys::auth::recheck::seam;
use rusqlite::Connection;
use serde_json::{Value, json};

const AUD: &str = "formalys-parity-aud";
const TRANSFER: &str =
    "INSERT INTO FW_Account(id, email, display_name) VALUES(99,'next@example.test','Next');
     UPDATE FW_InstanceOwner SET account_id=99;";
const DISABLE: &str = "UPDATE FW_Account SET enabled=0 WHERE id=1";
const SIGN_OUT: &str = "DELETE FROM FW_Session";

struct Instance {
    dir: Dir,
    app: axum::Router,
    cookie: String,
}

async fn instance(label: &str) -> Instance {
    let dir = Dir::new(label);
    init_local_password(dir.path());
    install_loopback_client(dir.path());
    let app = app(dir.path());
    let cookie = login_owner(&app).await;
    Instance { dir, app, cookie }
}

impl Instance {
    /// Run `sql` once the request named `point` is about to write.
    fn change_before(&self, point: &'static str, sql: &'static str) {
        seam::set(self.dir.path(), move |at, db| {
            if at == point {
                db.execute_batch(sql).unwrap();
            }
        });
    }

    fn count(&self, sql: &str) -> i64 {
        Connection::open(self.dir.path().join("web.db"))
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    async fn send(&self, method: &str, path: &str, body: Value) -> Reply {
        send(
            &self.app,
            method,
            path,
            Some(body),
            Some(&self.cookie),
            None,
        )
        .await
    }
}

#[tokio::test]
async fn login_reads_the_account_lock_and_password_again_after_hashing() {
    for (label, sql, sessions) in [
        ("disabled", DISABLE, "SELECT count(*) FROM FW_Session"),
        (
            "locked",
            "INSERT INTO FW_LoginLock(email, source, failures, last_failure_at, locked_until)
             SELECT 'owner@example.test', '10.9.9.9', 5, unixepoch(), unixepoch()+600",
            "SELECT count(*) FROM FW_Session",
        ),
        (
            "password",
            "UPDATE FW_Credential SET password_hash='replaced' WHERE account_id=1",
            "SELECT count(*) FROM FW_Session",
        ),
    ] {
        let it = instance(label).await;
        let before = it.count(sessions);
        it.change_before("login", sql);
        let reply = send_from(
            &it.app,
            "POST",
            "/api/login",
            Some(json!({"email": OWNER, "password": PASSWORD})),
            None,
            None,
            Some("10.9.9.9"),
        )
        .await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{label}");
        assert!(reply.cookie().is_none(), "{label}");
        assert_eq!(it.count(sessions), before, "{label}");
    }
}

#[tokio::test]
async fn change_password_and_start_link_need_the_session_after_hashing() {
    for (label, sql) in [("signed-out", SIGN_OUT), ("disabled", DISABLE)] {
        let it = instance(label).await;
        let hash =
            "SELECT length(password_hash) + unicode(substr(password_hash, -1)) FROM FW_Credential";
        let before = it.count(hash);
        it.change_before("change_password", sql);
        let reply = it
            .send(
                "POST",
                "/api/account/change-password",
                json!({"currentPassword": PASSWORD, "newPassword": "another-long-password"}),
            )
            .await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{label}");
        assert_eq!(it.count(hash), before, "{label}");
    }
    let issuer = Loopback::start();
    for (label, sql, status) in [
        ("link-signed-out", SIGN_OUT, StatusCode::UNAUTHORIZED),
        ("link-disabled", DISABLE, StatusCode::UNAUTHORIZED),
        (
            "link-sso-off",
            "UPDATE FW_AuthConfig SET access_enabled=0",
            StatusCode::CONFLICT,
        ),
        (
            "link-provider-changed",
            "UPDATE FW_AuthConfig SET access_aud='other'",
            StatusCode::CONFLICT,
        ),
    ] {
        let it = instance(label).await;
        enable_access(&it.app, &it.cookie, &issuer.issuer, AUD).await;
        it.change_before("start_link", sql);
        let reply = it
            .send(
                "POST",
                "/api/account/identities/link",
                json!({"password": PASSWORD, "provider": "access"}),
            )
            .await;
        assert_eq!(reply.status, status, "{label}");
        assert_eq!(it.count("SELECT count(*) FROM FW_LinkIntent"), 0, "{label}");
    }
}

#[tokio::test]
async fn owner_writes_are_refused_after_ownership_moves() {
    let issuer = Loopback::start();
    for (point, method, path, body, unchanged) in [
        (
            "invite",
            "POST",
            "/api/invites",
            json!({"email": "new@example.test"}),
            "SELECT count(*) FROM FW_Invite",
        ),
        (
            "policy",
            "PUT",
            "/api/system/sign-in-policy",
            json!({"access": {"aud": "other"}}),
            "SELECT count(*) FROM FW_AuthConfig WHERE access_aud IS NOT NULL",
        ),
        (
            "allow_link",
            "POST",
            "/api/system/security/users/1/allow-sso-link",
            json!({"email": "who@example.test"}),
            "SELECT count(*) FROM FW_SsoLinkAllow",
        ),
    ] {
        let it = instance(point).await;
        it.change_before(point, TRANSFER);
        let reply = it.send(method, path, body).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{point}");
        assert_eq!(it.count(unchanged), 0, "{point}");
    }

    let it = instance("test-policy").await;
    let saved = it
        .send(
            "PUT",
            "/api/system/sign-in-policy",
            json!({"access": {"issuer": issuer.issuer, "aud": AUD}}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK);
    it.change_before("test_policy", TRANSFER);
    let reply = it
        .send(
            "POST",
            "/api/system/sign-in-policy/test",
            json!({"provider": "access"}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(
        it.count("SELECT count(*) FROM FW_AuthConfig WHERE access_tested_at IS NOT NULL"),
        0
    );

    let it = instance("admin-unlink").await;
    it.count("SELECT count(*) FROM FW_Identity");
    Connection::open(it.dir.path().join("web.db"))
        .unwrap()
        .execute(
            "INSERT INTO FW_Identity(id, account_id, issuer, subject, email, provider) VALUES(5,1,'i','s','owner@example.test','access')",
            [],
        )
        .unwrap();
    it.change_before("admin_unlink", TRANSFER);
    let reply = it
        .send(
            "DELETE",
            "/api/system/security/users/1/identities/5",
            json!({}),
        )
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(it.count("SELECT count(*) FROM FW_Identity"), 1);
    it.change_before("unlink", DISABLE);
    let reply = it
        .send("DELETE", "/api/account/identities/5", json!({}))
        .await;
    // The session belonged to the former owner and is still open here.
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(it.count("SELECT count(*) FROM FW_Identity"), 1);
}

#[tokio::test]
async fn sso_exchange_rechecks_the_provider_switch_and_settings() {
    let issuer = Loopback::start();
    for (label, sql) in [
        ("off", "UPDATE FW_AuthConfig SET access_enabled=0"),
        ("changed", "UPDATE FW_AuthConfig SET access_aud='other'"),
    ] {
        let it = instance(label).await;
        enable_access(&it.app, &it.cookie, &issuer.issuer, AUD).await;
        link_provider(&it.app, &it.cookie, "access").await;
        let sessions = it.count("SELECT count(*) FROM FW_Session");
        it.change_before("sso", sql);
        let token = issuer.issue(access_claims(&issuer.issuer, AUD, OWNER, "access-owner"));
        let reply = send(
            &it.app,
            "POST",
            "/api/auth/access/session",
            Some(json!({})),
            Some(&it.cookie),
            Some(&token),
        )
        .await;
        assert_eq!(reply.status, StatusCode::CONFLICT, "{label}");
        assert_eq!(it.count("SELECT count(*) FROM FW_Identity"), 0, "{label}");
        assert_eq!(
            it.count("SELECT count(*) FROM FW_Session"),
            sessions,
            "{label}"
        );
    }

    for (label, sql) in [
        ("oidc-off", "UPDATE FW_AuthConfig SET oidc_enabled=0"),
        (
            "oidc-changed",
            "UPDATE FW_AuthConfig SET oidc_client_id='other'",
        ),
    ] {
        let it = instance(label).await;
        enable_oidc(&it.app, &it.cookie, &issuer.issuer).await;
        it.change_before("oidc_start", sql);
        let reply = send(&it.app, "GET", "/api/auth/oidc/start", None, None, None).await;
        assert_eq!(reply.status, StatusCode::CONFLICT, "{label}");
        assert_eq!(it.count("SELECT count(*) FROM FW_OidcLogin"), 0, "{label}");
    }
}
