//! Several Master Admins: who adds and removes them, what protects their accounts,
//! and what ends with the right.
#[path = "common/auth.rs"]
mod auth;

use auth::*;
use axum::http::StatusCode;
use formalys::system::backup;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;
use tower::ServiceExt;

const PEER_PASSWORD: &str = "peer-password-12";

/// What the launcher writes next to the database; a backup needs it.
fn launcher_files(dir: &std::path::Path) {
    let key = [7u8; 32];
    let id: String = Sha256::digest(key)
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let config = format!(
        "origin={ORIGIN}\nlisten=127.0.0.1:8443\ninstance=test\nenv=DEV\nowner_email={OWNER}\n"
    );
    for (name, bytes) in [
        ("config", config.into_bytes()),
        ("encryption.key", key.to_vec()),
        ("encryption.key-id", format!("{id}\n").into_bytes()),
    ] {
        std::fs::write(dir.join(name), bytes).unwrap();
        std::fs::set_permissions(dir.join(name), PermissionsExt::from_mode(0o600)).unwrap();
    }
}

struct World {
    dir: Dir,
    app: axum::Router,
    owner: String,
}

async fn world(label: &str) -> World {
    let dir = Dir::new(label);
    init_local_password(dir.path());
    // A backup needs a private state directory.
    std::fs::set_permissions(dir.path(), PermissionsExt::from_mode(0o700)).unwrap();
    launcher_files(dir.path());
    let app = app(dir.path());
    let owner = login_owner(&app).await;
    World { dir, app, owner }
}

impl World {
    fn db(&self) -> Connection {
        Connection::open(self.dir.path().join("web.db")).unwrap()
    }
    fn sql(&self, sql: &str) {
        self.db().execute_batch(sql).unwrap();
    }
    fn count(&self, sql: &str) -> i64 {
        self.db().query_row(sql, [], |row| row.get(0)).unwrap()
    }
    async fn send(&self, method: &str, path: &str, body: Value, cookie: &str) -> Reply {
        let body = (method != "GET").then_some(body);
        send(&self.app, method, path, body, Some(cookie), None).await
    }
    async fn expect(&self, status: u16, method: &str, path: &str, body: Value, cookie: &str) {
        let reply = self.send(method, path, body, cookie).await;
        assert_eq!(
            reply.status.as_u16(),
            status,
            "{method} {path}: {}",
            String::from_utf8_lossy(&reply.body)
        );
    }
    async fn login(&self, email: &str) -> String {
        let reply = send(
            &self.app,
            "POST",
            "/api/login",
            Some(json!({"email": email, "password": PEER_PASSWORD})),
            None,
            None,
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "login {email}");
        reply.cookie().unwrap()
    }
    /// Invites and accepts `name@example.test`; returns its session.
    async fn join(&self, name: &str) -> String {
        let email = format!("{name}@example.test");
        let invite = self
            .send("POST", "/api/invites", json!({"email": email}), &self.owner)
            .await;
        let token = invite.json()["token"].as_str().unwrap().to_string();
        let accepted = send(
            &self.app,
            "POST",
            "/api/invites/accept",
            Some(json!({"token": token, "email": email, "password": PEER_PASSWORD})),
            None,
            None,
        )
        .await;
        accepted.cookie().unwrap()
    }
    /// Makes account `id` a Master Admin and signs it in again.
    async fn promote(&self, id: i64, name: &str) -> String {
        let email = format!("{name}@example.test");
        self.expect(
            200,
            "PUT",
            &format!("/api/system/master-admins/{id}"),
            json!({"confirmation": email}),
            &self.owner,
        )
        .await;
        self.login(&email).await
    }
}

fn path(id: i64) -> String {
    format!("/api/system/master-admins/{id}")
}

#[tokio::test]
async fn only_the_primary_owner_with_a_fresh_sign_in_changes_the_list() {
    let w = world("admins-list").await;
    let second = w.join("second").await; // account 2
    w.join("third").await; // account 3
    let confirm = json!({"confirmation": "third@example.test"});

    w.expect(403, "PUT", &path(3), confirm.clone(), &second)
        .await;
    w.expect(403, "DELETE", &path(3), json!({}), &second).await;
    w.expect(404, "PUT", &path(99), confirm.clone(), &w.owner)
        .await;
    w.expect(
        400,
        "PUT",
        &path(3),
        json!({"confirmation": "other@example.test"}),
        &w.owner,
    )
    .await;
    w.expect(400, "PUT", &path(3), json!({}), &w.owner).await;
    w.expect(
        409,
        "PUT",
        &path(1),
        json!({"confirmation": OWNER}),
        &w.owner,
    )
    .await;
    w.sql("UPDATE FW_Account SET enabled=0 WHERE id=3");
    w.expect(409, "PUT", &path(3), confirm.clone(), &w.owner)
        .await;
    w.sql("UPDATE FW_Account SET enabled=1 WHERE id=3");
    w.sql("UPDATE FW_Session SET signed_in_at=1 WHERE account_id=1");
    let stale = w.send("PUT", &path(3), confirm.clone(), &w.owner).await;
    assert_eq!(stale.status, StatusCode::FORBIDDEN);
    assert_eq!(stale.json()["code"], "reauth_required");
    w.expect(403, "DELETE", &path(3), json!({}), &w.owner).await;
    assert_eq!(w.count("SELECT count(*) FROM FW_InstanceAdmin"), 0);
    let owner = login_owner(&w.app).await;

    w.expect(
        200,
        "PUT",
        &path(2),
        json!({"confirmation": "Second@example.test"}),
        &owner,
    )
    .await;
    // Sessions from before do not gain the right.
    w.expect(401, "GET", "/api/me", json!({}), &second).await;
    let second = w.login("second@example.test").await;
    let me = w.send("GET", "/api/me", json!({}), &second).await.json();
    assert_eq!(me["isMasterAdmin"], true);
    assert_eq!(me["isPrimaryOwner"], false);
    assert_eq!(me["capabilities"]["transferOwner"], false);
    let me = w.send("GET", "/api/me", json!({}), &owner).await.json();
    assert_eq!(me["isPrimaryOwner"], true);
    let users = w
        .send("GET", "/api/system/security/users", json!({}), &second)
        .await
        .json();
    let flags: Vec<_> = users["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| {
            (
                u["id"].as_i64(),
                u["isMasterAdmin"].as_bool(),
                u["isPrimaryOwner"].as_bool(),
            )
        })
        .collect();
    assert!(
        flags.contains(&(Some(1), Some(true), Some(true))),
        "{flags:?}"
    );
    assert!(
        flags.contains(&(Some(2), Some(true), Some(false))),
        "{flags:?}"
    );
    assert!(
        flags.contains(&(Some(3), Some(false), Some(false))),
        "{flags:?}"
    );

    // An added Master Admin changes neither the list nor the ownership.
    w.expect(403, "PUT", &path(3), confirm.clone(), &second)
        .await;
    w.expect(403, "DELETE", &path(2), json!({}), &second).await;
    w.expect(
        403,
        "POST",
        "/api/owner/transfer",
        json!({"email": "third@example.test"}),
        &second,
    )
    .await;
    assert_eq!(w.count("SELECT account_id FROM FW_InstanceOwner"), 1);
    w.expect(
        409,
        "PUT",
        &path(2),
        json!({"confirmation": "second@example.test"}),
        &owner,
    )
    .await;
    w.expect(409, "DELETE", &path(1), json!({}), &owner).await;
    w.expect(404, "DELETE", &path(3), json!({}), &owner).await;
    assert!(
        w.count("SELECT count(*) FROM FW_AuthAudit WHERE operation='master-admin.add' AND outcome='denied'") >= 4
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_AuthAudit WHERE operation='master-admin.add' AND outcome='success'"),
        1
    );
}

#[tokio::test]
async fn an_added_master_admin_cannot_change_other_master_admins() {
    let w = world("admins-protect").await;
    w.join("second").await;
    w.join("third").await;
    w.join("member").await; // account 4
    let second = w.promote(2, "second").await;
    w.promote(3, "third").await;
    w.sql(
        "INSERT INTO FW_AiToken(id, account_id, name, token_hash, apps_json, scopes_json, expires_at, created_at)
           VALUES(1,1,'t',randomblob(32),'[]','[]',9999999999,1);
         INSERT INTO FW_Identity(id, account_id, issuer, subject, email, provider)
           VALUES(1,1,'https://issuer.example.test','s','owner@example.test','oidc');
         INSERT INTO FW_ViewToken(id, name, tokenHash, account_id, createdBy)
           VALUES(1,'primary',randomblob(32),1,'owner@example.test'),
                 (2,'other',randomblob(32),3,'third@example.test'),
                 (3,'own',randomblob(32),2,'second@example.test'),
                 (4,'mine too',randomblob(32),2,'second@example.test');",
    );
    let revoke = |id: i64| format!("/api/system/view-tokens/{id}/revoke");
    let list = w
        .send("GET", "/api/system/view-tokens", json!({}), &second)
        .await
        .json();
    let may: Vec<_> = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["id"].as_i64().unwrap(), t["canRevoke"].as_bool().unwrap()))
        .collect();
    assert_eq!(may, [(4, true), (3, true), (2, false), (1, false)]);
    for id in [1, 2] {
        w.expect(403, "POST", &revoke(id), json!({}), &second).await;
    }
    assert_eq!(
        w.count("SELECT count(*) FROM FW_ViewToken WHERE revokedAt IS NOT NULL"),
        0
    );
    w.expect(200, "POST", &revoke(3), json!({}), &second).await;
    w.expect(200, "POST", &revoke(2), json!({}), &w.owner).await;
    w.expect(404, "POST", &revoke(3), json!({}), &second).await;
    w.expect(404, "POST", &revoke(99), json!({}), &second).await;
    for target in [1, 3] {
        let user = format!("/api/system/security/users/{target}");
        w.expect(409, "PATCH", &user, json!({"displayName": "x"}), &second)
            .await;
        w.expect(409, "PATCH", &user, json!({"enabled": false}), &second)
            .await;
        w.expect(409, "PATCH", &user, json!({"roles": []}), &second)
            .await;
        w.expect(409, "DELETE", &user, json!({}), &second).await;
        w.expect(409, "POST", &format!("{user}/unlock"), json!({}), &second)
            .await;
        w.expect(
            409,
            "POST",
            &format!("{user}/reset-password"),
            json!({"newPassword": "another-password-1"}),
            &second,
        )
        .await;
        w.expect(
            409,
            "POST",
            &format!("{user}/allow-sso-link"),
            json!({"email": "mine@example.test"}),
            &second,
        )
        .await;
    }
    w.expect(
        409,
        "DELETE",
        "/api/system/security/users/1/identities/1",
        json!({}),
        &second,
    )
    .await;
    w.expect(
        403,
        "POST",
        "/api/system/ai-tokens/1/revoke",
        json!({}),
        &second,
    )
    .await;
    assert_eq!(w.count("SELECT count(*) FROM FW_SsoLinkAllow"), 0);
    assert_eq!(w.count("SELECT count(*) FROM FW_Identity"), 1);

    // Their own account and ordinary accounts stay theirs to manage.
    w.expect(
        200,
        "PATCH",
        "/api/system/security/users/2",
        json!({"displayName": "Me"}),
        &second,
    )
    .await;
    w.expect(
        200,
        "PATCH",
        "/api/system/security/users/4",
        json!({"displayName": "M"}),
        &second,
    )
    .await;
    w.expect(200, "GET", "/api/system/backups", json!({}), &second)
        .await;
    let backups = w
        .send("GET", "/api/system/backups", json!({}), &second)
        .await;
    assert_eq!(backups.json()["restore"]["reason"], "primary_only");
    w.expect(403, "GET", "/api/updates", json!({}), &second)
        .await;

    // Nor can the primary owner disable or delete one before removing the right.
    for request in [("DELETE", json!({})), ("PATCH", json!({"enabled": false}))] {
        w.expect(
            409,
            request.0,
            "/api/system/security/users/2",
            request.1,
            &w.owner,
        )
        .await;
    }
    w.expect(
        409,
        "POST",
        "/api/system/security/users/2/reset-password",
        json!({"newPassword": "another-password-1"}),
        &w.owner,
    )
    .await;
}

#[tokio::test]
async fn removal_ends_what_was_opened_under_the_right() {
    let w = world("admins-remove").await;
    w.join("second").await;
    w.sql("INSERT INTO FW_UserRole(account_id, role) VALUES(2,'kept')");
    let second = w.promote(2, "second").await;
    w.expect(
        200,
        "POST",
        "/api/invites",
        json!({"email": "late@example.test"}),
        &second,
    )
    .await;
    w.sql(
        "INSERT INTO FW_AiToken(id, account_id, name, token_hash, apps_json, scopes_json, expires_at, created_at)
           VALUES(1,2,'t',randomblob(32),'[]','[]',9999999999,1);
         INSERT INTO FW_ViewToken(id, name, tokenHash, account_id, createdBy)
           VALUES(1,'v',randomblob(32),2,'second@example.test');",
    );

    w.expect(200, "DELETE", &path(2), json!({}), &w.owner).await;

    w.expect(401, "GET", "/api/me", json!({}), &second).await;
    assert_eq!(
        w.count("SELECT count(*) FROM FW_Session WHERE account_id=2"),
        0
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_AiToken WHERE revoked_at IS NULL"),
        0
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_ViewToken WHERE revokedAt IS NULL"),
        0
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_Invite WHERE email='late@example.test'"),
        0
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_UserRole WHERE account_id=2"),
        1
    );
    let again = w.login("second@example.test").await;
    let me = w.send("GET", "/api/me", json!({}), &again).await.json();
    assert_eq!(me["isMasterAdmin"], false);
    w.expect(403, "GET", "/api/system/security/users", json!({}), &again)
        .await;
}

#[tokio::test]
async fn transfer_and_recovery_leave_one_primary_owner() {
    let w = world("admins-transfer").await;
    w.join("second").await;
    w.join("third").await;
    w.promote(2, "second").await;
    w.promote(3, "third").await;
    w.expect(
        200,
        "POST",
        "/api/owner/transfer",
        json!({"email": "second@example.test"}),
        &w.owner,
    )
    .await;
    assert_eq!(w.count("SELECT account_id FROM FW_InstanceOwner"), 2);
    assert_eq!(w.count("SELECT sum(account_id) FROM FW_InstanceAdmin"), 3);
    let old = login_owner(&w.app).await;
    let me = w.send("GET", "/api/me", json!({}), &old).await.json();
    assert_eq!(me["isMasterAdmin"], false);

    run_cmd(&[
        "recover-owner",
        "--state-dir",
        w.dir.path().to_str().unwrap(),
        "--owner-email",
        "third@example.test",
    ])
    .unwrap();
    assert_eq!(w.count("SELECT account_id FROM FW_InstanceOwner"), 3);
    assert_eq!(w.count("SELECT count(*) FROM FW_InstanceAdmin"), 0);
}

/// 1.4.1 has no such tables: its backups verify and restore, and a start adds them.
#[tokio::test]
async fn a_state_without_the_added_tables_still_works() {
    let w = world("admins-old").await;
    w.sql("DROP TABLE FW_SsoLinkAllowBy; DROP TABLE FW_OidcLinkBinding; DROP TABLE FW_LinkBinding; DROP TABLE FW_InstanceAdmin;");
    let dir = w.dir.path().to_path_buf();
    let name = backup::new_name(&dir);
    backup::create(&dir, &name, &|step| step(), &|_| {}).unwrap();
    backup::verify(&dir, &name).unwrap();
    backup::preview(&dir, &name).unwrap();
    let out = dir.with_extension("restored");
    backup::prepare(&dir, &name, &out, 1).unwrap();
    std::fs::remove_dir_all(&out).unwrap();
    let app = app(&dir);
    let owner = login_owner(&app).await;
    let users = send(
        &app,
        "GET",
        "/api/system/security/users",
        None,
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(users.status, StatusCode::OK);
    // An earlier server deleting an account takes its Master Admin row along.
    w.sql(
        "PRAGMA foreign_keys=ON;
         INSERT INTO FW_Account(id, email, display_name) VALUES(9,'gone@example.test','Gone');
         INSERT INTO FW_InstanceAdmin(account_id, granted_by) VALUES(9,1);
         DELETE FROM FW_Account WHERE id=9;",
    );
    assert_eq!(w.count("SELECT count(*) FROM FW_InstanceAdmin"), 0);
}

#[tokio::test]
async fn a_download_in_progress_stops_with_the_right() {
    let w = world("admins-download").await;
    w.join("second").await;
    let second = w.promote(2, "second").await;
    let dir = w.dir.path().to_path_buf();
    let name = backup::new_name(&dir);
    backup::create(&dir, &name, &|step| step(), &|_| {}).unwrap();
    let ticket = w
        .send(
            "POST",
            &format!("/api/system/backups/{name}/download-ticket"),
            json!({}),
            &second,
        )
        .await
        .json();
    let request = axum::http::Request::builder()
        .uri(ticket["url"].as_str().unwrap())
        .header("host", HOST)
        .header("cookie", format!("__Host-formalys={second}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let response = w.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    w.expect(200, "DELETE", &path(2), json!({}), &w.owner).await;
    assert!(
        axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn link_allowances_of_a_removed_admin_end_with_the_right() {
    let w = world("admins-allow").await;
    w.join("second").await; // account 2
    w.join("third").await; // account 3
    w.join("fourth").await; // account 4
    let second = w.promote(2, "second").await;
    // Linking is offered only while a provider is on.
    w.sql("UPDATE FW_AuthConfig SET oidc_enabled=1");
    let allow = |id: i64| format!("/api/system/security/users/{id}/allow-sso-link");
    let body = json!({"email": "third@provider.test"});
    w.expect(200, "POST", &allow(3), body, &second).await;
    let body = json!({"email": "fourth@provider.test"});
    w.expect(200, "POST", &allow(4), body, &w.owner).await;
    w.expect(200, "DELETE", &path(2), json!({}), &w.owner).await;
    assert_eq!(w.count("SELECT sum(account_id) FROM FW_SsoLinkAllow"), 4);
}

#[tokio::test]
async fn a_leftover_row_of_the_former_primary_owner_ends_with_the_transfer() {
    let w = world("admins-leftover").await;
    w.join("second").await; // account 2
    // Left by a run of an earlier release, which does not know the list.
    w.sql("INSERT INTO FW_InstanceAdmin(account_id, granted_by) VALUES(1,1)");
    w.expect(
        200,
        "POST",
        "/api/owner/transfer",
        json!({"email": "second@example.test"}),
        &w.owner,
    )
    .await;
    assert_eq!(w.count("SELECT count(*) FROM FW_InstanceAdmin"), 0);
}

#[tokio::test]
async fn recovery_takes_the_former_primary_owner_off_the_list() {
    let w = world("admins-recover-former").await;
    w.join("second").await; // account 2
    w.join("third").await; // account 3
    w.sql(
        "INSERT INTO FW_InstanceAdmin(account_id, granted_by) VALUES(1,1);
         INSERT INTO FW_InstanceAdmin(account_id, granted_by) VALUES(3,1);",
    );
    let password = w.dir.path().with_extension("recover");
    write_secret(&password, PEER_PASSWORD);
    run_cmd(&[
        "recover-owner",
        "--state-dir",
        w.dir.path().to_str().unwrap(),
        "--owner-email",
        "second@example.test",
        "--password-file",
        password.to_str().unwrap(),
    ])
    .unwrap();
    assert_eq!(w.count("SELECT sum(account_id) FROM FW_InstanceAdmin"), 3);
}

#[tokio::test]
async fn function_tokens_follow_the_maker_and_the_run_as_account() {
    let w = world("admins-function-tokens").await;
    w.join("second").await;
    w.join("member").await; // account 3
    let second = w.promote(2, "second").await;
    // Made by the primary owner, run as member; and two made by the added one.
    w.sql(
        "INSERT INTO FW_FunctionToken(id, name, tokenHash, account_id, run_as, createdBy)
           VALUES(1,'primary',randomblob(32),1,3,'owner@example.test'),
                 (2,'own',randomblob(32),2,2,'second@example.test'),
                 (3,'for member',randomblob(32),2,3,'second@example.test');",
    );
    let list = w
        .send("GET", "/api/system/function-tokens", json!({}), &second)
        .await
        .json();
    let may: Vec<_> = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["id"].as_i64().unwrap(), t["canRevoke"].as_bool().unwrap()))
        .collect();
    assert_eq!(may, [(3, true), (2, true), (1, false)]);
    w.expect(
        403,
        "POST",
        "/api/system/function-tokens/1/revoke",
        json!({}),
        &second,
    )
    .await;
    w.expect(200, "DELETE", &path(2), json!({}), &w.owner).await;
    assert_eq!(
        w.count("SELECT count(*) FROM FW_FunctionToken WHERE revokedAt IS NULL AND account_id=2"),
        0
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_FunctionToken WHERE revokedAt IS NULL"),
        1
    );
}
