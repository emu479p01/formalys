//! Removing an application with its data: what goes, what stays, what blocks it
//! and who may do it.
#[path = "common/auth.rs"]
mod auth;
#[path = "common/held.rs"]
mod held;

use auth::*;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use formalys::access::Environment;
use formalys::http::{app, state::*};
use formalys::system::backup;
use held::Held;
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

fn artifact(kind: &str, name: &str, app: &str, extra: Value) -> Value {
    let mut value =
        json!({"kind": kind, "name": name, "app": app, "model": "Core", "layer": "CUS"});
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    value
}

impl World {
    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let reply = self.send(method, path, body, &self.owner).await;
        assert!(
            reply.status.is_success(),
            "{method} {path}: {}",
            String::from_utf8_lossy(&reply.body)
        );
        reply.json()
    }

    async fn add_app(&self, app: &str, depends_on: &[&str]) {
        self.ok(
            "POST",
            "/api/designer/artifacts",
            json!({"kind": "app", "name": app, "label": format!("{app} label"), "icon": "chart",
                   "dependsOn": depends_on, "models": [{"name": "Core", "layer": "CUS"}]}),
        )
        .await;
    }

    async fn put(&self, value: Value) {
        let path = format!(
            "/api/designer/artifacts/{}/{}",
            value["kind"].as_str().unwrap(),
            value["name"].as_str().unwrap()
        );
        self.ok("PUT", &path, value).await;
    }

    async fn table(&self, name: &str, app: &str) {
        self.put(artifact(
            "table",
            name,
            app,
            json!({"fields": [{"name": "code", "type": "string"}]}),
        ))
        .await;
    }

    /// An app with a table, a menu and one record.
    async fn app_with_record(&self, app: &str, table: &str) -> i64 {
        self.add_app(app, &[]).await;
        self.table(table, app).await;
        self.put(artifact(
            "menu",
            &format!("{table}_Menu"),
            app,
            json!({"items": [{"label": "Designer", "route": "/designer", "icon": "wrench"}]}),
        ))
        .await;
        self.ok("POST", &format!("/api/data/{table}"), json!({"code": "A"}))
            .await["id"]
            .as_i64()
            .unwrap()
    }

    async fn upload(&self, table: &str, record: i64, data: &[u8]) {
        let mut body = b"--edge\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\n".to_vec();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n--edge--\r\n");
        let request = Request::builder()
            .method("POST")
            .uri(format!("/api/attachments/{table}/{record}/file"))
            .header(header::HOST, HOST)
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, format!("__Host-formalys={}", self.owner))
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=edge")
            .body(Body::from(body))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let reply = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        assert!(
            status.is_success(),
            "upload to {table}: {}",
            String::from_utf8_lossy(&reply)
        );
    }

    /// An archived document as a row of the catalogue and its payload file.
    fn archived(&self, number: u8, entity: &str, payload: Value) {
        let bytes = payload.to_string();
        let checksum: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let dir = self.dir.path().join("archive/documents").join(entity);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{number}.json"));
        std::fs::write(&file, &bytes).unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o600)).unwrap();
        self.sql(&format!(
            "INSERT INTO FW_ArchiveDocument(archiveId, entityName, businessKey, payloadPath, checksum, bytes, createdAt, createdBy)
             VALUES('{number:032}','{entity}','{{\"n\":{number}}}','documents/{entity}/{number}.json','{checksum}',{},1,'owner@example.test')",
            bytes.len()
        ));
    }

    async fn entity(&self, name: &str, app: &str, table: &str) {
        self.put(artifact(
            "dataEntity",
            name,
            app,
            json!({"rootTable": table, "businessKey": ["code"], "fields": ["code"]}),
        ))
        .await;
    }

    async fn blockers(&self, app: &str) -> String {
        self.removal(app).await["blockers"].to_string()
    }

    async fn backup(&self) -> String {
        self.ok("POST", "/api/system/backups", json!({})).await;
        for _ in 0..600 {
            let list = self.ok("GET", "/api/system/backups", Value::Null).await;
            if list["job"]["state"] != "running" {
                assert_eq!(list["job"]["state"], "succeeded", "{list}");
                return list["job"]["name"].as_str().unwrap().to_string();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("the backup did not finish");
    }

    async fn removal(&self, app: &str) -> Value {
        self.ok(
            "GET",
            &format!("/api/system/apps/{app}/removal"),
            Value::Null,
        )
        .await
    }

    async fn remove(&self, app: &str, backup: &str, cookie: &str) -> Reply {
        self.send(
            "DELETE",
            &format!("/api/system/apps/{app}"),
            json!({"confirmation": app, "backup": backup}),
            cookie,
        )
        .await
    }

    async fn refused(
        &self,
        status: u16,
        code: &str,
        app: &str,
        body: Value,
        cookie: &str,
    ) -> Value {
        let reply = self
            .send("DELETE", &format!("/api/system/apps/{app}"), body, cookie)
            .await;
        let value = reply.json();
        assert_eq!(
            (reply.status.as_u16(), value["code"].as_str()),
            (status, Some(code)),
            "{app}: {value}"
        );
        value
    }

    fn tables(&self) -> Vec<String> {
        let db = self.db();
        let mut statement = db
            .prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'FW\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite%' ORDER BY name")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

const BOUND: &[&str] = &[
    "SELECT count(*) FROM FW_Artifact WHERE app='shop' OR (kind='app' AND name='shop')",
    "SELECT count(*) FROM FW_RecordHistory WHERE tableName='SHOP_Item'",
    "SELECT count(*) FROM FW_SavedFilter WHERE tableName='SHOP_Item'",
    "SELECT count(*) FROM FW_RecordDraft WHERE tableName='SHOP_Item'",
    "SELECT count(*) FROM FW_Attachment WHERE parentTable='SHOP_Item'",
    "SELECT count(*) FROM FW_ManagedIndex WHERE tableName='SHOP_Item'",
    "SELECT count(*) FROM FW_FunctionSecretField WHERE table_name='SHOP_Item'",
    "SELECT count(*) FROM FW_OrphanTable WHERE app='shop'",
    "SELECT count(*) FROM FW_AppAccess WHERE app='shop'",
    "SELECT count(*) FROM FW_UserRole WHERE role='shop:admin'",
    "SELECT count(*) FROM FW_ModelLicense WHERE app='shop' AND json<>''",
    "SELECT count(*) FROM FW_DataJob WHERE entityName='SHOP_Item'",
    "SELECT count(*) FROM FW_NavigationItem WHERE menu_name='SHOP_Item_Menu'",
    "SELECT count(*) FROM FW_ViewTokenScope WHERE viewName='SHOP_View'",
    "SELECT count(*) FROM FW_FunctionTokenScope WHERE functionName='SHOP_Fn'",
];

#[tokio::test]
async fn an_app_goes_with_its_data_and_comes_back_only_from_the_backup() {
    let w = world("removal-all").await;
    // Names that are prefixes of each other, or differ only in case after the prefix.
    let record = w.app_with_record("shop", "SHOP_Item").await;
    let near = w.app_with_record("shop2", "SHOP2_Item").await;
    let upper = w.app_with_record("Shop", "SHOP_Other").await;
    w.table("SHOP_Gone", "shop").await;
    w.ok("POST", "/api/data/SHOP_Gone", json!({"code": "old"}))
        .await;
    // Its metadata is deleted in Dev; the physical table stays behind.
    w.ok(
        "DELETE",
        "/api/designer/artifacts/table/SHOP_Gone",
        Value::Null,
    )
    .await;
    w.put(artifact(
        "view",
        "SHOP_View",
        "shop",
        json!({"source": {"table": "SHOP_Item", "alias": "i"},
               "columns": [{"name": "code", "expression": {"type": "field", "ref": "i.code"}}]}),
    ))
    .await;
    w.ok(
        "POST",
        "/api/system/view-tokens",
        json!({"name": "feed", "views": ["SHOP_View"]}),
    )
    .await;
    w.put(artifact(
        "function",
        "SHOP_Fn",
        "shop",
        json!({"code": "return {};"}),
    ))
    .await;
    w.ok(
        "POST",
        "/api/system/function-tokens",
        json!({"name": "job", "functions": ["SHOP_Fn"], "runAs": 1}),
    )
    .await;
    w.put(artifact(
        "dataEntity",
        "SHOP_Entity",
        "shop",
        json!({"rootTable": "SHOP_Item", "businessKey": ["code"], "fields": ["code"]}),
    ))
    .await;
    // An archived document of the app: a catalogue row, its payload and a file of its own.
    let sha: String = Sha256::digest(b"archived")
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let blob = w.dir.path().join("files").join(&sha[..2]);
    std::fs::create_dir_all(&blob).unwrap();
    std::fs::write(blob.join(&sha), b"archived").unwrap();
    std::fs::set_permissions(blob.join(&sha), PermissionsExt::from_mode(0o600)).unwrap();
    let kept = w.dir.path().join("archive/blobs").join(&sha[..2]);
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::write(kept.join(&sha), b"archived").unwrap();
    std::fs::set_permissions(kept.join(&sha), PermissionsExt::from_mode(0o600)).unwrap();
    let payload = w.dir.path().join("archive/documents/SHOP_Entity");
    std::fs::create_dir_all(&payload).unwrap();
    let document = br#"{"schemaVersion":1,"entity":"SHOP_Entity","table":"SHOP_Item","header":{"code":"x"},"lines":[]}"#;
    std::fs::write(payload.join("one.json"), document).unwrap();
    std::fs::set_permissions(payload.join("one.json"), PermissionsExt::from_mode(0o600)).unwrap();
    let checksum: String = Sha256::digest(document)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    w.sql(&format!(
        "INSERT INTO FW_Blob(sha256, bytes) VALUES('{sha}', 8);
         INSERT INTO FW_ArchiveDocument(archiveId, entityName, businessKey, payloadPath, checksum, bytes, createdAt, createdBy)
             VALUES('0123456789012345678901234567890b','SHOP_Entity','{{}}','documents/SHOP_Entity/one.json','{checksum}',2,1,'owner@example.test');
         INSERT INTO FW_ArchiveBlobRef(archiveId, sha256) VALUES('0123456789012345678901234567890b','{sha}');"
    ));
    // The same bytes under two apps, and bytes only the removed app has.
    w.upload("SHOP_Item", record, b"shared bytes").await;
    w.upload("SHOP2_Item", near, b"shared bytes").await;
    w.upload("SHOP_Item", record, b"only shop").await;
    w.upload("SHOP_Other", upper, b"other bytes").await;
    w.join("member").await; // account 2
    w.sql(
        "INSERT INTO FW_AppAccess(account_id, app, can_open, can_customize, modified_by) VALUES(2,'shop',1,0,1),(2,'shop2',1,0,1);
         INSERT INTO FW_UserRole(account_id, role) VALUES(2,'shop:admin'),(2,'shop2:admin');
         INSERT INTO FW_SavedFilter(account_id, app, tableName, name, query) VALUES(2,'shop','SHOP_Item','f','{}');
         INSERT INTO FW_RecordDraft(token, owner, account_id, app, tableName, revision, expiresAt, snapshot) VALUES('d','member@example.test',2,'shop','SHOP_Item','r',9999999999,'{}');
         INSERT INTO FW_ModelLicense(app, model, json, sequence) VALUES('shop','Core','{}',1);
         INSERT INTO FW_NavigationItem(account_id, menu_name, item_id, favorite) VALUES(2,'SHOP_Item_Menu','x',1);
         INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy) VALUES('0123456789012345678901234567890a','table-import','SHOP_Item','completed','owner@example.test');",
    );

    let preview = w.removal("shop").await;
    assert_eq!(preview["label"], "shop label");
    assert_eq!(
        preview["tables"],
        json!([{"name": "SHOP_Gone", "records": 1}, {"name": "SHOP_Item", "records": 1}])
    );
    assert_eq!(preview["attachments"], 2);
    assert_eq!(preview["accounts"], 1);
    assert_eq!(preview["blockers"], json!([]));

    let set = w.backup().await;
    let removed = w.remove("shop", &set, &w.owner).await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.json());
    assert_eq!(
        removed.json(),
        json!({"ok": true, "app": "shop",
               "tables": [{"name": "SHOP_Gone", "deleted": 1}, {"name": "SHOP_Item", "deleted": 1}]})
    );
    assert_eq!(w.tables(), ["SHOP2_Item", "SHOP_Other", "web_identity"]);
    for sql in BOUND {
        assert_eq!(w.count(sql), 0, "{sql}");
    }
    assert_eq!(
        w.count("SELECT sum(sequence) FROM FW_ModelLicense WHERE app='shop'"),
        1
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_ViewToken WHERE revokedAt IS NULL"),
        0
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_FunctionToken WHERE revokedAt IS NULL"),
        0
    );
    // Only the bytes nothing else uses are retired.
    assert_eq!(w.count("SELECT count(*) FROM FW_BlobRetired"), 2);
    assert_eq!(w.count("SELECT count(*) FROM FW_ArchiveDocument"), 0);
    assert_eq!(w.count("SELECT count(*) FROM FW_ArchiveBlobRef"), 0);
    assert!(!payload.join("one.json").exists());
    assert!(!kept.join(&sha).exists());
    // The neighbours keep their records, history, grants and files.
    for sql in [
        "SELECT count(*) FROM SHOP2_Item",
        "SELECT count(*) FROM SHOP_Other",
        "SELECT count(*) FROM FW_RecordHistory WHERE tableName='SHOP2_Item'",
        "SELECT count(*) FROM FW_Attachment WHERE parentTable='SHOP2_Item'",
        "SELECT count(*) FROM FW_AppAccess WHERE app='shop2'",
        "SELECT count(*) FROM FW_UserRole WHERE role='shop2:admin'",
        "SELECT count(*) FROM FW_Artifact WHERE kind='app' AND name='Shop'",
    ] {
        assert_eq!(w.count(sql), 1, "{sql}");
    }
    assert_eq!(
        w.count("SELECT count(*) FROM FW_AppDataAudit WHERE appName='shop' AND action='delete'"),
        1
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_Audit WHERE operation='app.remove' AND outcome='success'"),
        1
    );
    // History is immutable again.
    assert!(w.db().execute("DELETE FROM FW_RecordHistory", []).is_err());
    w.expect(
        404,
        "GET",
        "/api/system/apps/shop/removal",
        Value::Null,
        &w.owner,
    )
    .await;

    // The same names again give a new app with nothing of the old one.
    w.add_app("shop", &[]).await;
    w.table("SHOP_Item", "shop").await;
    assert_eq!(w.count("SELECT count(*) FROM SHOP_Item"), 0);
    let fresh = w
        .ok("POST", "/api/data/SHOP_Item", json!({"code": "B"}))
        .await;
    assert_eq!(fresh["id"], 1);
    assert_eq!(
        w.count("SELECT count(*) FROM FW_RecordHistory WHERE tableName='SHOP_Item'"),
        1
    );
    assert_eq!(w.removal("shop").await["accounts"], 0);
    assert_eq!(w.removal("shop").await["attachments"], 0);

    // What a restore prepares from the backup still has the app.
    let out = w.dir.path().with_extension("prepared");
    std::fs::create_dir(&out).unwrap();
    std::fs::set_permissions(&out, PermissionsExt::from_mode(0o700)).unwrap();
    backup::prepare(w.dir.path(), &set, &out, 1).unwrap();
    let restored = Connection::open(out.join("web.db")).unwrap();
    let count = |sql: &str| -> i64 { restored.query_row(sql, [], |row| row.get(0)).unwrap() };
    assert_eq!(count("SELECT count(*) FROM SHOP_Item"), 1);
    assert_eq!(count("SELECT count(*) FROM SHOP_Gone"), 1);
    assert_eq!(
        count("SELECT count(*) FROM FW_Artifact WHERE kind='app' AND name='shop'"),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM FW_Attachment WHERE parentTable='SHOP_Item'"),
        2
    );
    assert_eq!(
        count("SELECT count(*) FROM FW_AppAccess WHERE app='shop'"),
        1
    );
    std::fs::remove_dir_all(&out).unwrap();
}

#[tokio::test]
async fn another_app_that_needs_it_keeps_it_whole() {
    let w = world("removal-blocked").await;
    let record = w.app_with_record("shop", "SHOP_Item").await;
    w.add_app("sales", &["shop"]).await;
    w.put(artifact(
        "table",
        "SALES_Line",
        "sales",
        json!({"fields": [{"name": "item", "type": "reference", "reference": {"table": "SHOP_Item"}}]}),
    ))
    .await;
    w.ok("POST", "/api/data/SALES_Line", json!({"item": record}))
        .await;

    let blockers = w.removal("shop").await["blockers"].to_string();
    assert!(blockers.contains("sales"), "{blockers}");
    assert!(blockers.contains("SALES_Line.item (1)"), "{blockers}");
    let set = w.backup().await;
    let body = json!({"confirmation": "shop", "backup": set});
    let refused = w.refused(409, "blocked", "shop", body, &w.owner).await;
    assert!(
        refused["error"].as_str().unwrap().contains("sales"),
        "{refused}"
    );
    assert_eq!(w.count("SELECT count(*) FROM SHOP_Item"), 1);
    assert_eq!(
        w.count("SELECT count(*) FROM FW_Artifact WHERE kind='app' AND name='shop'"),
        1
    );

    // The app that depends can go first; then nothing holds the other.
    assert_eq!(
        w.remove("sales", &set, &w.owner).await.status,
        StatusCode::OK
    );
    assert_eq!(
        w.remove("shop", &set, &w.owner).await.status,
        StatusCode::OK
    );
    assert_eq!(w.tables(), ["web_identity"]);
}

#[tokio::test]
async fn fields_added_to_another_app_go_with_the_app_that_added_them() {
    let w = world("removal-extension").await;
    // The extended table is in a lower layer than the app that extends it.
    w.ok(
        "POST",
        "/api/designer/artifacts",
        json!({"kind": "app", "name": "shop", "icon": "chart", "models": [{"name": "Core", "layer": "ISV"}]}),
    )
    .await;
    let mut shop = artifact(
        "table",
        "SHOP_Item",
        "shop",
        json!({"fields": [{"name": "code", "type": "string"}]}),
    );
    shop["layer"] = json!("ISV");
    w.put(shop).await;
    let item = w
        .ok("POST", "/api/data/SHOP_Item", json!({"code": "A"}))
        .await["id"]
        .clone();
    w.add_app("extra", &["shop"]).await;
    w.put(artifact(
        "tableExtension",
        "EXTRA_SHOP_Item_Extension",
        "extra",
        json!({"table": "SHOP_Item", "fields": [
            {"name": "EXTRA_note", "type": "string"}
        ], "indexes": [{"name": "EXTRA_noteIdx", "fields": ["EXTRA_note"]}]}),
    ))
    .await;
    w.ok("POST", "/api/data/SHOP_Item", json!({"code": "B"}))
        .await;
    w.sql(&format!(
        "UPDATE SHOP_Item SET EXTRA_note='n' WHERE id={item}"
    ));
    let history = w.count("SELECT count(*) FROM FW_RecordHistory WHERE tableName='SHOP_Item'");
    assert_eq!(
        w.count("SELECT count(*) FROM FW_ManagedIndex WHERE tableName='SHOP_Item'"),
        1
    );

    let preview = w.removal("extra").await;
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(
        preview["fields"],
        json!([{"table": "SHOP_Item", "field": "EXTRA_note", "records": 1}])
    );
    let set = w.backup().await;
    assert_eq!(
        w.remove("extra", &set, &w.owner).await.status,
        StatusCode::OK
    );
    assert_eq!(
        w.count("SELECT count(*) FROM pragma_table_info('SHOP_Item') WHERE name LIKE 'EXTRA%'"),
        0
    );
    assert_eq!(
        w.count("SELECT count(*) FROM SHOP_Item WHERE code IN ('A','B') AND FW_RowVersion=1"),
        2
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_RecordHistory WHERE tableName='SHOP_Item'"),
        history
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_ManagedIndex WHERE tableName='SHOP_Item'"),
        0
    );
}

#[tokio::test]
async fn only_a_master_admin_with_a_fresh_sign_in_and_a_new_backup_removes() {
    let w = world("removal-denied").await;
    w.app_with_record("shop", "SHOP_Item").await;
    let member = w.join("member").await; // account 2
    let second = w.join("second").await; // account 3
    let set = w.backup().await;
    let body = json!({"confirmation": "shop", "backup": set});

    let preview = "/api/system/apps/shop/removal";
    w.expect(403, "GET", preview, Value::Null, &member).await;
    w.refused(403, "forbidden", "shop", body.clone(), &member)
        .await;
    // The App Admin of the app, with every right on it, is still not enough.
    w.sql(
        "INSERT INTO FW_AppAccess(account_id, app, can_open, can_customize, modified_by) VALUES(2,'shop',1,1,1);
         INSERT INTO FW_UserRole(account_id, role) VALUES(2,'shop:admin');",
    );
    w.expect(403, "GET", preview, Value::Null, &member).await;
    w.refused(403, "forbidden", "shop", body.clone(), &member)
        .await;

    w.expect(
        404,
        "GET",
        "/api/system/apps/Shop/removal",
        Value::Null,
        &w.owner,
    )
    .await;
    w.refused(404, "not_found", "nothing", body.clone(), &w.owner)
        .await;
    w.refused(400, "system", "system", body.clone(), &w.owner)
        .await;
    for confirmation in ["", "SHOP", "shop "] {
        let body = json!({"confirmation": confirmation, "backup": set});
        w.refused(400, "confirmation", "shop", body, &w.owner).await;
    }
    for name in ["", "../x", "formalys-20200101T000000Z"] {
        let body = json!({"confirmation": "shop", "backup": name});
        w.refused(409, "backup_required", "shop", body, &w.owner)
            .await;
    }
    // A set that is there but is older than the limit, and one that failed its check.
    let dir = backup::backups_dir(w.dir.path());
    let old = "formalys-20200101T000000Z";
    std::fs::rename(dir.join(&set), dir.join(old)).unwrap();
    backup::verify(w.dir.path(), old).unwrap();
    let stale = json!({"confirmation": "shop", "backup": old});
    w.refused(409, "backup_required", "shop", stale, &w.owner)
        .await;
    std::fs::rename(dir.join(old), dir.join(&set)).unwrap();
    std::fs::write(dir.join(&set).join("web.db"), b"damaged").unwrap();
    assert!(backup::verify(w.dir.path(), &set).is_err());
    w.refused(409, "backup_required", "shop", body, &w.owner)
        .await;
    assert_eq!(w.count("SELECT count(*) FROM SHOP_Item"), 1);

    let set = w.backup().await;
    let body = json!({"confirmation": "shop", "backup": set});
    w.sql("UPDATE FW_Session SET signed_in_at = signed_in_at - 3600 WHERE account_id=1");
    w.refused(403, "reauth_required", "shop", body.clone(), &w.owner)
        .await;
    assert!(
        w.count(
            "SELECT count(*) FROM FW_AuthAudit WHERE operation='app.remove' AND outcome='denied'"
        ) > 0
    );

    // Any Master Admin may, not only the primary owner.
    let second = {
        drop(second);
        w.sql("UPDATE FW_Session SET signed_in_at = signed_in_at + 3600 WHERE account_id=1");
        w.promote(3, "second").await
    };
    // The same in an environment where the Designer is closed.
    let db = Connection::open(w.dir.path().join("web.db")).unwrap();
    let prod = app::build(AppState::new(
        InstanceInfo {
            name: "test".into(),
            environment: Environment::Prod,
            origin: ORIGIN.into(),
            state_dir: w.dir.path().to_path_buf(),
        },
        db,
    ));
    let removed = send(
        &prod,
        "DELETE",
        "/api/system/apps/shop",
        Some(json!({"confirmation": "shop", "backup": set})),
        Some(&second),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.json());
    assert_eq!(w.tables(), ["web_identity"]);
}

#[tokio::test]
async fn a_removal_made_from_an_older_look_asks_for_a_new_one() {
    let w = world("removal-revision").await;
    w.app_with_record("shop", "SHOP_Item").await;
    let seen = w.removal("shop").await["revision"].clone();
    assert!(seen.is_i64(), "{seen}");
    w.table("SHOP_Other", "shop").await;
    let set = w.backup().await;
    let with =
        |revision: &Value| json!({"confirmation": "shop", "backup": set, "revision": revision});
    for wrong in [json!("7"), json!(1.5), json!([]), json!({}), json!(true)] {
        w.refused(400, "revision", "shop", with(&wrong), &w.owner)
            .await;
    }
    w.refused(409, "stale_revision", "shop", with(&seen), &w.owner)
        .await;
    // Noticed before the backup is looked at.
    let none = json!({"confirmation": "shop", "backup": "", "revision": seen});
    w.refused(409, "stale_revision", "shop", none, &w.owner)
        .await;
    assert_eq!(w.count("SELECT count(*) FROM SHOP_Item"), 1);
    let now = w.removal("shop").await["revision"].clone();
    assert_ne!(now, seen);
    w.expect(200, "DELETE", "/api/system/apps/shop", with(&now), &w.owner)
        .await;
}

#[tokio::test]
async fn code_of_another_app_that_names_a_table_is_listed_but_does_not_block() {
    let w = world("removal-code").await;
    w.app_with_record("shop", "SHOP_Item").await;
    w.add_app("sales", &[]).await;
    for (name, code) in [
        (
            "SALES_Reads",
            "function run(ctx) { return 'select * from shop_item'; }",
        ),
        (
            "SALES_Near",
            "function run(ctx) { return 'SHOP_Item2 XSHOP_Item'; }",
        ),
    ] {
        w.put(artifact("function", name, "sales", json!({"code": code})))
            .await;
    }
    let preview = w.removal("shop").await;
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(preview["fields"], json!([]));
    assert_eq!(
        preview["code"],
        json!([{"app": "sales", "kind": "function", "name": "SALES_Reads"}])
    );
    let set = w.backup().await;
    assert_eq!(
        w.remove("shop", &set, &w.owner).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn the_backup_is_read_again_and_must_hold_the_application() {
    let w = world("removal-backup").await;
    let before = w.backup().await;
    w.app_with_record("shop", "SHOP_Item").await;
    let body = json!({"confirmation": "shop", "backup": before});
    w.refused(409, "backup_required", "shop", body, &w.owner)
        .await;
    // Changed after its check passed: the remembered result is not enough.
    let set = w.backup().await;
    let file = backup::backups_dir(w.dir.path()).join(&set).join("web.db");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.push(0);
    std::fs::write(&file, bytes).unwrap();
    let body = json!({"confirmation": "shop", "backup": set});
    w.refused(409, "backup_required", "shop", body, &w.owner)
        .await;
    assert_eq!(w.count("SELECT count(*) FROM SHOP_Item"), 1);
}

#[tokio::test]
async fn archived_documents_are_judged_by_the_tables_they_hold() {
    let w = world("removal-documents").await;
    w.app_with_record("shop", "SHOP_Item").await;
    w.app_with_record("sales", "SALES_Item").await;
    // The entity now points at the app's table; the document was written from another.
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    w.archived(
        1,
        "SHOP_Entity",
        json!({"schemaVersion": 1, "table": "SALES_Item", "header": {"code": "x"}, "lines": []}),
    );
    let blockers = w.blockers("shop").await;
    assert!(blockers.contains("records of another app"), "{blockers}");

    // An entity of another app, which no longer touches the app, with lines of it.
    w.sql("DELETE FROM FW_ArchiveDocument");
    w.entity("SALES_Entity", "sales", "SALES_Item").await;
    w.archived(
        2,
        "SALES_Entity",
        json!({"schemaVersion": 1, "table": "SALES_Item", "header": {"code": "x"},
               "lines": [{"name": "lines", "table": "SHOP_Item", "rows": [{"code": "y"}]}]}),
    );
    let blockers = w.blockers("shop").await;
    assert!(blockers.contains("SALES_Entity"), "{blockers}");

    // An older document does not name its table, and its values fit no table of
    // the app: it stays, is listed and holds nothing back.
    w.sql("DELETE FROM FW_ArchiveDocument");
    w.archived(
        3,
        "SHOP_Entity",
        json!({"schemaVersion": 1, "header": {"amount": 1}, "lines": []}),
    );
    let preview = w.removal("shop").await;
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(
        preview["staying"]["documents"],
        json!([{"entity": "SHOP_Entity", "records": 1}])
    );
}

/// A document as an earlier release wrote it: the table of the header is not named.
fn unrecorded(lines: Value) -> Value {
    json!({"schemaVersion": 1, "header": {"code": "x"}, "lines": lines})
}

impl World {
    /// Two apps with tables of equal columns; `shop` may use those of `sales`.
    async fn equal_tables(&self) {
        self.app_with_record("sales", "SALES_Item").await;
        self.add_app("shop", &["sales"]).await;
        self.table("SHOP_Item", "shop").await;
        self.ok("POST", "/api/data/SHOP_Item", json!({"code": "A"}))
            .await;
    }

    /// The preview keeps `entity`'s one document, and so does the removal of `shop`.
    async fn shop_goes_and_keeps_one_document(&self, entity: &str) {
        let preview = self.removal("shop").await;
        assert_eq!(preview["blockers"], json!([]), "{preview}");
        assert_eq!(
            preview["staying"]["documents"],
            json!([{"entity": entity, "records": 1}]),
            "{preview}"
        );
        self.remove_with_backup("shop").await;
        assert_eq!(self.count("SELECT count(*) FROM FW_ArchiveDocument"), 1);
        assert!(
            self.dir
                .path()
                .join(format!("archive/documents/{entity}/1.json"))
                .exists()
        );
    }
}

#[tokio::test]
async fn an_unrecorded_document_goes_when_history_proves_its_table() {
    let w = world("removal-proven").await;
    w.equal_tables().await;
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    w.entity("SHOP_Deleted", "shop", "SHOP_Item").await;
    w.archived(1, "SHOP_Entity", unrecorded(json!([])));
    w.archived(2, "SHOP_Deleted", unrecorded(json!([])));
    w.ok(
        "DELETE",
        "/api/designer/artifacts/dataEntity/SHOP_Deleted",
        Value::Null,
    )
    .await;

    let preview = w.removal("shop").await;
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(preview["staying"]["documents"], json!([]), "{preview}");
    assert_eq!(
        preview["deletedEntities"],
        json!([{"entity": "SHOP_Deleted", "documents": 1}])
    );
    w.remove_with_backup("shop").await;
    assert_eq!(w.count("SELECT count(*) FROM FW_ArchiveDocument"), 0);
}

#[tokio::test]
async fn an_unrecorded_document_stays_when_history_is_incomplete() {
    let w = world("removal-unproven-history").await;
    w.equal_tables().await;
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    w.archived(1, "SHOP_Entity", unrecorded(json!([])));
    w.sql(
        "INSERT INTO FW_ChangeSetAudit(account_id, source, base_revision, next_revision, change_set_json, result_json)
         VALUES(1, 'ai', 'a', 'b', '{}', '{}')",
    );
    w.shop_goes_and_keeps_one_document("SHOP_Entity").await;
}

#[tokio::test]
async fn an_unrecorded_document_stays_when_the_entity_had_another_table() {
    let w = world("removal-unproven-root").await;
    w.equal_tables().await;
    w.entity("SHOP_Entity", "shop", "SALES_Item").await;
    w.archived(1, "SHOP_Entity", unrecorded(json!([])));
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    w.shop_goes_and_keeps_one_document("SHOP_Entity").await;
    assert_eq!(w.count("SELECT count(*) FROM SALES_Item"), 1);
}

#[tokio::test]
async fn an_unrecorded_document_stays_when_another_app_had_the_entity_or_table() {
    let w = world("removal-unproven-owner").await;
    w.equal_tables().await;
    // `Shop` has the same prefix, so it can have had the same names.
    w.add_app("Shop", &[]).await;
    w.table("SHOP_Other", "Shop").await;
    // The name of the entity belonged to another app first.
    w.entity("SHOP_Entity", "Shop", "SHOP_Other").await;
    w.ok(
        "DELETE",
        "/api/designer/artifacts/dataEntity/SHOP_Entity",
        Value::Null,
    )
    .await;
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    w.archived(1, "SHOP_Entity", unrecorded(json!([])));
    assert_eq!(
        w.removal("shop").await["staying"]["documents"],
        json!([{"entity": "SHOP_Entity", "records": 1}])
    );
    // The table name belonged to another app first.
    w.table("SHOP_Moved", "Shop").await;
    w.ok(
        "DELETE",
        "/api/designer/artifacts/table/SHOP_Moved",
        Value::Null,
    )
    .await;
    w.sql("DROP TABLE SHOP_Moved; DELETE FROM FW_OrphanTable WHERE name='SHOP_Moved'");
    w.table("SHOP_Moved", "shop").await;
    w.entity("SHOP_MovedEntity", "shop", "SHOP_Moved").await;
    w.archived(2, "SHOP_MovedEntity", unrecorded(json!([])));
    let preview = w.removal("shop").await;
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(
        preview["staying"]["documents"],
        json!([{"entity": "SHOP_Entity", "records": 1},
               {"entity": "SHOP_MovedEntity", "records": 1}])
    );
}

#[tokio::test]
async fn an_unrecorded_document_with_rows_of_another_app_stays() {
    let w = world("removal-unproven-mixed").await;
    w.equal_tables().await;
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    w.archived(
        1,
        "SHOP_Entity",
        unrecorded(json!([{"table": "SALES_Item", "rows": []}])),
    );
    w.shop_goes_and_keeps_one_document("SHOP_Entity").await;
}

#[tokio::test]
async fn a_document_with_an_entry_that_cannot_be_judged_is_never_deleted() {
    let w = world("removal-unjudged").await;
    w.equal_tables().await;
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    let recorded = |part: &str, entries: Value| {
        let mut payload = json!({"schemaVersion": 1, "table": "SHOP_Item",
                                 "header": {"code": "x"}, "lines": []});
        payload[part] = entries;
        payload
    };
    let entries = [
        (
            "lines",
            json!([{"name": "Lines", "rows": [{"code": "L1"}]}]),
        ),
        ("lines", json!([{"table": 7, "rows": []}])),
        ("lines", json!(["SHOP_Item"])),
        ("lines", json!([{"table": "SHOP_Item", "rows": ["L1"]}])),
        (
            "lines",
            json!([{"table": "SHOP_Item", "rows": {"code": "L1"}}]),
        ),
        ("lines", json!({"table": "SHOP_Item"})),
        ("attachments", json!([{"kind": "note", "parentId": 1}])),
        ("attachments", json!([null])),
        ("attachments", json!("note")),
    ];
    let mut number = 0;
    for (part, value) in &entries {
        number += 1;
        w.archived(number, "SHOP_Entity", recorded(part, value.clone()));
        number += 1;
        let mut payload = unrecorded(json!([]));
        payload[*part] = value.clone();
        w.archived(number, "SHOP_Entity", payload);
    }
    let preview = w.removal("shop").await;
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(
        preview["staying"]["documents"],
        json!([{"entity": "SHOP_Entity", "records": number}]),
        "{preview}"
    );
    w.remove_with_backup("shop").await;
    assert_eq!(
        w.count("SELECT count(*) FROM FW_ArchiveDocument"),
        i64::from(number)
    );
}

#[tokio::test]
async fn files_of_a_staying_document_survive_the_removal_and_the_sweep() {
    let w = world("removal-staying-files").await;
    let record = w.app_with_record("shop", "SHOP_Item").await;
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    // The same bytes are a file of a live record, which goes with the app.
    w.upload("SHOP_Item", record, b"archived").await;
    let sha: String = Sha256::digest(b"archived")
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let live = w.dir.path().join("files").join(&sha[..2]).join(&sha);
    let copy = w
        .dir
        .path()
        .join("archive/blobs")
        .join(&sha[..2])
        .join(&sha);
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::write(&copy, b"archived").unwrap();
    w.archived(
        1,
        "SHOP_Entity",
        json!({"schemaVersion": 1, "header": {"code": "x"},
               "lines": [{"table": "SALES_Gone", "rows": []}],
               "attachments": [{"parentTable": "SHOP_Item", "kind": "file", "sha256": sha,
                                "archivedBlob": format!("blobs/{}/{sha}", &sha[..2])}]}),
    );
    // Stored under a name of the shape the sweep looks at.
    let folder = w.dir.path().join("archive/documents/SHOP_Entity");
    let payload = folder.join(format!("{:032}.json", 7));
    std::fs::rename(folder.join("1.json"), &payload).unwrap();
    w.sql(&format!(
        "UPDATE FW_ArchiveDocument SET payloadPath='documents/SHOP_Entity/{:032}.json';
         INSERT INTO FW_ArchiveBlobRef(archiveId, sha256) VALUES('{:032}', '{sha}')",
        7, 1
    ));
    let bytes = std::fs::read(&payload).unwrap();

    w.remove_with_backup("shop").await;
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60 * 86_400);
    for path in [&payload, &copy, &live] {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let state = AppState::new(
        InstanceInfo {
            name: "test".into(),
            environment: Environment::Dev,
            origin: ORIGIN.into(),
            state_dir: w.dir.path().to_path_buf(),
        },
        w.db(),
    );
    let later = formalys::data::files::now_secs() + 60 * 86_400;
    formalys::http::routes::sweep_files(&state, later)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&payload).unwrap(), bytes);
    assert!(copy.exists() && live.exists());
    assert_eq!(w.count("SELECT count(*) FROM FW_ArchiveBlobRef"), 1);
}

#[tokio::test]
async fn an_unrecorded_document_still_keeps_the_fields_it_may_name() {
    let w = world("removal-unrecorded-field").await;
    w.base_and_shop().await;
    w.entity("BASE_Entity", "base", "BASE_Item").await;
    w.extension("shop", &["keep", "old"]).await;
    w.extension("shop", &["keep"]).await;
    w.archived(
        1,
        "BASE_Entity",
        json!({"header": {"code": "x", "old": "v"}, "lines": []}),
    );
    let preview = w.removal("shop").await;
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(
        preview["staying"]["fields"],
        json!([{"table": "BASE_Item", "field": "old", "records": 0}])
    );
    // An entity of the app on the same table: its document no longer blocks by
    // itself, but the field it names still does.
    w.entity("SHOP_Entity", "shop", "BASE_Item").await;
    w.archived(
        2,
        "SHOP_Entity",
        json!({"header": {"code": "y", "keep": null}, "lines": []}),
    );
    let blockers = w.blockers("shop").await;
    assert!(blockers.contains("BASE_Item.keep"), "{blockers}");
    assert!(!blockers.contains("records of another app"), "{blockers}");
}

#[tokio::test]
async fn a_field_of_the_app_in_another_apps_document_keeps_the_app() {
    let w = world("removal-document-field").await;
    w.ok(
        "POST",
        "/api/designer/artifacts",
        json!({"kind": "app", "name": "shop", "icon": "chart", "models": [{"name": "Core", "layer": "ISV"}]}),
    )
    .await;
    let mut table = artifact(
        "table",
        "SHOP_Item",
        "shop",
        json!({"fields": [{"name": "code", "type": "string"}]}),
    );
    table["layer"] = json!("ISV");
    w.put(table).await;
    w.add_app("extra", &["shop"]).await;
    w.put(artifact(
        "tableExtension",
        "EXTRA_SHOP_Item_Extension",
        "extra",
        json!({"table": "SHOP_Item", "fields": [{"name": "EXTRA_note", "type": "string"}]}),
    ))
    .await;
    w.archived(
        1,
        "SHOP_Entity",
        json!({"schemaVersion": 1, "table": "SHOP_Item", "header": {"code": "x"}, "lines": []}),
    );
    assert_eq!(w.blockers("extra").await, "[]");
    w.archived(
        2,
        "SHOP_Entity",
        json!({"schemaVersion": 1, "table": "SHOP_Item", "header": {"code": "y", "EXTRA_note": null}, "lines": []}),
    );
    let blockers = w.blockers("extra").await;
    assert!(blockers.contains("SHOP_Item.EXTRA_note"), "{blockers}");
}

#[tokio::test]
async fn a_running_import_or_archive_keeps_the_app() {
    let w = world("removal-jobs").await;
    w.app_with_record("shop", "SHOP_Item").await;
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    for (kind, name) in [
        ("table-import", "SHOP_Item"),
        ("entity-import", "SHOP_Entity"),
        ("archive", "SHOP_Entity"),
    ] {
        w.sql(&format!(
            "DELETE FROM FW_DataJob;
             INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy)
                 VALUES('{:032}','{kind}','{name}','running','owner@example.test')",
            1
        ));
        let blockers = w.blockers("shop").await;
        assert!(blockers.contains("is running"), "{kind}: {blockers}");
    }
    w.sql("UPDATE FW_DataJob SET status='completed'");
    assert_eq!(w.blockers("shop").await, "[]");
}

/// The designer refuses such metadata today; a reference column that goes with the
/// app must still not hold it back where it is met.
#[test]
fn a_reference_that_is_dropped_with_the_app_is_no_blocker() {
    let dir = Dir::new("removal-dropped-reference");
    let db = formalys::schema::initialize(
        &dir.path().join("web.db"),
        formalys::schema::Instance {
            name: "test",
            environment: "DEV",
            origin: ORIGIN,
        },
        |tx| {
            tx.execute_batch(
                "CREATE TABLE BASE_Row(id INTEGER PRIMARY KEY, EXTRA_tag INTEGER);
                 CREATE TABLE EXTRA_Tag(id INTEGER PRIMARY KEY);
                 INSERT INTO EXTRA_Tag VALUES(1);
                 INSERT INTO BASE_Row VALUES(1, 1);",
            )
        },
    )
    .unwrap();
    let app = |name: &str, layer: &str| json!({"kind": "app", "name": name, "models": [{"name": "Core", "layer": layer}]});
    let field = |name: &str, kind: &str| json!({"name": name, "type": kind});
    let mut reference = field("EXTRA_tag", "reference");
    reference["reference"] = json!({"table": "EXTRA_Tag"});
    let mut extra = app("extra", "CUS");
    extra["dependsOn"] = json!(["base"]);
    let mut row = artifact(
        "table",
        "BASE_Row",
        "base",
        json!({"fields": [field("code", "string")]}),
    );
    row["layer"] = json!("ISV");
    let before = vec![
        app("base", "ISV"),
        row,
        extra,
        artifact(
            "table",
            "EXTRA_Tag",
            "extra",
            json!({"fields": [field("code", "string")]}),
        ),
        artifact(
            "tableExtension",
            "EXTRA_BASE_Row_Extension",
            "extra",
            json!({"table": "BASE_Row", "fields": [reference]}),
        ),
    ];
    let after: Vec<Value> = before[..2].to_vec();
    let registry = formalys::meta::preview_registry(&before).0;
    let after_registry = formalys::meta::preview_registry(&after).0;
    let plan = formalys::data::removal::plan(
        &db,
        dir.path(),
        &registry,
        &before,
        &after,
        &after_registry,
        "extra",
    )
    .unwrap();
    assert_eq!(plan.fields.len(), 1);
    assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
}

// ---- Fields and entities deleted before the removal ----

impl World {
    /// App `base` with a table and one record, and app `shop` that extends it.
    async fn base_and_shop(&self) {
        self.ok(
            "POST",
            "/api/designer/artifacts",
            json!({"kind": "app", "name": "base", "label": "base label", "icon": "chart",
                   "models": [{"name": "Core", "layer": "ISV"}]}),
        )
        .await;
        self.base_table(&["code"]).await;
        self.ok("POST", "/api/data/BASE_Item", json!({"code": "A"}))
            .await;
        self.add_app("shop", &["base"]).await;
        self.extension("shop", &["keep"]).await;
    }

    async fn base_table(&self, fields: &[&str]) {
        let fields: Vec<Value> = fields
            .iter()
            .map(|name| json!({"name": name, "type": "string"}))
            .collect();
        let mut table = artifact("table", "BASE_Item", "base", json!({"fields": fields}));
        table["layer"] = json!("ISV");
        self.put(table).await;
    }

    /// Writes `app`'s extension of `BASE_Item` with these string fields.
    async fn extension(&self, app: &str, fields: &[&str]) {
        let fields: Vec<Value> = fields
            .iter()
            .map(|name| json!({"name": name, "type": "string"}))
            .collect();
        self.put(artifact(
            "tableExtension",
            &format!("{}_Core_BASE_Item_Extension", app.to_uppercase()),
            app,
            json!({"table": "BASE_Item", "fields": fields}),
        ))
        .await;
    }

    async fn remove_with_backup(&self, app: &str) {
        let set = self.backup().await;
        let reply = self.remove(app, &set, &self.owner).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    }

    fn columns(&self, table: &str) -> Vec<String> {
        let db = self.db();
        let mut statement = db
            .prepare("SELECT name FROM pragma_table_info(?1)")
            .unwrap();
        statement
            .query_map([table], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

#[tokio::test]
async fn a_field_deleted_earlier_goes_with_the_app_and_does_not_come_back() {
    let w = world("removal-old-field").await;
    w.base_and_shop().await;
    w.extension("shop", &["keep", "old"]).await;
    w.sql("UPDATE BASE_Item SET old='kept value'");
    w.extension("shop", &["keep"]).await;

    let preview = w.removal("shop").await;
    assert_eq!(
        preview["fields"],
        json!([{"table": "BASE_Item", "field": "keep", "records": 0},
               {"table": "BASE_Item", "field": "old", "records": 1}])
    );
    assert_eq!(preview["staying"], json!({"fields": [], "documents": []}));
    w.remove_with_backup("shop").await;
    assert!(!w.columns("BASE_Item").iter().any(|name| name == "old"));

    w.add_app("shop", &["base"]).await;
    w.extension("shop", &["old"]).await;
    assert_eq!(
        w.count("SELECT count(*) FROM BASE_Item WHERE old IS NOT NULL"),
        0
    );
}

#[tokio::test]
async fn a_field_deleted_earlier_stays_while_an_archived_document_names_it() {
    let w = world("removal-old-field-archived").await;
    w.base_and_shop().await;
    w.entity("BASE_Entity", "base", "BASE_Item").await;
    w.extension("shop", &["keep", "old"]).await;
    w.extension("shop", &["keep"]).await;
    w.archived(
        1,
        "BASE_Entity",
        json!({"table": "BASE_Item", "header": {"code": "x", "old": "v"}, "lines": []}),
    );

    let preview = w.removal("shop").await;
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(
        preview["fields"],
        json!([{"table": "BASE_Item", "field": "keep", "records": 0}])
    );
    assert_eq!(
        preview["staying"]["fields"],
        json!([{"table": "BASE_Item", "field": "old", "records": 0}])
    );
    w.remove_with_backup("shop").await;
    assert!(w.columns("BASE_Item").iter().any(|name| name == "old"));
}

#[tokio::test]
async fn a_field_name_that_another_app_also_had_stays() {
    let w = world("removal-shared-field").await;
    w.base_and_shop().await;
    w.add_app("other", &["base"]).await;
    // `note` was the other app's field first, `theirs` only ever theirs.
    w.extension("other", &["note", "theirs"]).await;
    w.sql("UPDATE BASE_Item SET note='n', theirs='t'");
    w.extension("other", &[]).await;
    w.extension("shop", &["keep", "note"]).await;
    w.extension("shop", &["keep"]).await;
    // This app declares `theirs` now, but it holds the other app's values.
    w.extension("shop", &["keep", "theirs"]).await;
    assert_eq!(
        w.removal("shop").await["staying"]["fields"],
        json!([{"table": "BASE_Item", "field": "note", "records": 1},
               {"table": "BASE_Item", "field": "theirs", "records": 1}])
    );
    w.extension("shop", &["keep"]).await;
    // `mine` belonged to this app once, but the base table has it now.
    w.extension("shop", &["keep", "mine"]).await;
    w.extension("shop", &["keep"]).await;
    w.base_table(&["code", "mine"]).await;

    let preview = w.removal("shop").await;
    assert_eq!(
        preview["fields"],
        json!([{"table": "BASE_Item", "field": "keep", "records": 0}])
    );
    assert_eq!(
        preview["staying"]["fields"],
        json!([{"table": "BASE_Item", "field": "note", "records": 1},
               {"table": "BASE_Item", "field": "theirs", "records": 1}])
    );
    w.remove_with_backup("shop").await;
    let columns = w.columns("BASE_Item");
    for name in ["code", "note", "theirs", "mine"] {
        assert!(columns.iter().any(|column| column == name), "{columns:?}");
    }
}

#[tokio::test]
async fn a_column_without_a_provable_owner_stays_and_is_listed() {
    let w = world("removal-unknown-field").await;
    w.base_and_shop().await;
    w.sql("ALTER TABLE BASE_Item ADD COLUMN unknown TEXT; UPDATE BASE_Item SET unknown='u'");

    let preview = w.removal("shop").await;
    assert_eq!(
        preview["staying"]["fields"],
        json!([{"table": "BASE_Item", "field": "unknown", "records": 1}])
    );
    w.remove_with_backup("shop").await;
    assert_eq!(
        w.count("SELECT count(*) FROM BASE_Item WHERE unknown='u'"),
        1
    );
}

#[tokio::test]
async fn history_that_cannot_be_read_proves_nothing() {
    let w = world("removal-lost-history").await;
    w.base_and_shop().await;
    w.extension("shop", &["keep", "old"]).await;
    w.extension("shop", &["keep"]).await;
    // A change applied for the assistant whose proposal is gone.
    w.sql(
        "INSERT INTO FW_ChangeSetAudit(account_id, source, base_revision, next_revision, change_set_json, result_json)
         VALUES(1, 'ai', 'a', 'b', '{}', '{}')",
    );
    let preview = w.removal("shop").await;
    assert_eq!(
        preview["staying"]["fields"],
        json!([{"table": "BASE_Item", "field": "old", "records": 0}])
    );
    // With its proposal the change is read again, and the field is proved.
    w.sql(
        r#"INSERT INTO FW_AiProposal(account_id, change_set_json, preview_json, status, created_at, result_json)
           VALUES(1, '{"operations":[]}', '{}', 'approved', 1, '{"revision":"b"}')"#,
    );
    let preview = w.removal("shop").await;
    assert_eq!(preview["staying"]["fields"], json!([]));
    assert_eq!(preview["fields"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn an_entity_deleted_earlier_goes_with_its_policy_jobs_and_own_documents() {
    let w = world("removal-old-entity").await;
    w.base_and_shop().await;
    w.table("SHOP_Item", "shop").await;
    // One entity on a table of the app, one on a table of the base app.
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    w.entity("SHOP_OnBase", "shop", "BASE_Item").await;
    w.archived(
        1,
        "SHOP_Entity",
        json!({"table": "SHOP_Item", "header": {"code": "x"}, "lines": []}),
    );
    w.archived(
        2,
        "SHOP_OnBase",
        json!({"table": "BASE_Item", "header": {"code": "y"}, "lines": []}),
    );
    for (number, name) in [(1, "SHOP_Entity"), (2, "SHOP_OnBase")] {
        w.sql(&format!(
            "INSERT INTO FW_ArchivePolicy(entityName, enabled, businessDateField, ageDays, batchSize, includeAttachments, schedule, weekday, timezone, createdAt, createdBy, modifiedAt, modifiedBy)
             VALUES('{name}', 0, 'code', 1, 1, 1, 'daily', 0, '+00:00', 1, 'o', 1, 'o');
             INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy)
             VALUES('{number:032}', 'archive', '{name}', 'completed', 'o');"
        ));
    }
    for name in ["SHOP_Entity", "SHOP_OnBase"] {
        w.ok(
            "DELETE",
            &format!("/api/designer/artifacts/dataEntity/{name}"),
            Value::Null,
        )
        .await;
    }
    // A document of an entity that no history knows.
    w.archived(
        3,
        "Unknown",
        json!({"table": "BASE_Item", "header": {"code": "z"}, "lines": []}),
    );

    let preview = w.removal("shop").await;
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(
        preview["deletedEntities"],
        json!([{"entity": "SHOP_Entity", "documents": 1},
               {"entity": "SHOP_OnBase", "documents": 0}])
    );
    assert_eq!(
        preview["staying"]["documents"],
        json!([{"entity": "SHOP_OnBase", "records": 1}, {"entity": "Unknown", "records": 1}])
    );
    w.remove_with_backup("shop").await;
    assert_eq!(w.count("SELECT count(*) FROM FW_ArchivePolicy"), 0);
    assert_eq!(w.count("SELECT count(*) FROM FW_DataJob"), 0);
    assert_eq!(w.count("SELECT count(*) FROM FW_ArchiveDocument"), 2);
    let documents = w.dir.path().join("archive/documents");
    assert!(!documents.join("SHOP_Entity/1.json").exists());
    assert!(documents.join("SHOP_OnBase/2.json").exists());
    assert!(documents.join("Unknown/3.json").exists());
}

#[tokio::test]
async fn a_mixed_document_of_a_deleted_entity_is_never_deleted() {
    let w = world("removal-old-mixed").await;
    w.base_and_shop().await;
    w.table("SHOP_Item", "shop").await;
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    w.archived(
        1,
        "SHOP_Entity",
        json!({"table": "SHOP_Item", "header": {"code": "x"},
               "lines": [{"table": "BASE_Item", "rows": []}]}),
    );
    w.ok(
        "DELETE",
        "/api/designer/artifacts/dataEntity/SHOP_Entity",
        Value::Null,
    )
    .await;
    let blockers = w.blockers("shop").await;
    assert!(blockers.contains("records of another app"), "{blockers}");
}

#[tokio::test]
async fn files_that_a_rollback_needs_stay_when_the_app_goes() {
    let w = world("removal-rollback").await;
    w.app_with_record("shop", "SHOP_Item").await;
    w.entity("SHOP_Entity", "shop", "SHOP_Item").await;
    let document = |code: &str| json!({"schemaVersion": 1, "entity": "SHOP_Entity", "table": "SHOP_Item", "header": {"code": code}, "lines": []});
    let jobs = w.dir.path().join("jobs");
    std::fs::create_dir_all(&jobs).unwrap();
    let job = |number: u8| {
        let path = jobs.join(format!("{number:032}.json"));
        std::fs::write(&path, b"[]").unwrap();
        w.sql(&format!(
            "INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy, inputPath)
             VALUES('{number:032}', 'table-import', 'SHOP_Item', 'completed', 'o', '{}')",
            path.display()
        ));
        path
    };
    w.archived(1, "SHOP_Entity", document("a"));
    let needed_job = job(1);
    // The database as an update saved it.
    let saved = w.dir.path().join("backups/updates/t1");
    std::fs::create_dir_all(&saved).unwrap();
    std::fs::set_permissions(
        w.dir.path().join("backups"),
        PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    w.sql(&format!("VACUUM INTO '{}'", saved.join("web.db").display()));
    w.archived(2, "SHOP_Entity", document("b"));
    let free_job = job(2);

    let set = w.backup().await;
    let removed = w.remove("shop", &set, &w.owner).await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.json());
    assert_eq!(w.count("SELECT count(*) FROM FW_ArchiveDocument"), 0);
    let documents = w.dir.path().join("archive/documents/SHOP_Entity");
    assert!(documents.join("1.json").exists() && needed_job.exists());
    assert!(!documents.join("2.json").exists() && !free_job.exists());
}

/// `shop` to remove, `sales` with code that stays and is checked, and a second
/// Master Admin who removes.
async fn held_removal(label: &str) -> (World, String, String) {
    let w = world(label).await;
    w.app_with_record("shop", "SHOP_Item").await;
    w.app_with_record("sales", "SALES_Item").await;
    w.put(artifact(
        "script",
        "SALES_Rules",
        "sales",
        json!({"code": "kernel.events.on('SALES_Item', 'onInserting', (e) => {});"}),
    ))
    .await;
    w.join("second").await;
    let second = w.promote(2, "second").await;
    let set = w.backup().await;
    (w, second, set)
}

/// Starts the removal of `shop` and returns once its script check is held.
async fn start_removal(
    w: &World,
    cookie: &str,
    set: &str,
) -> (Held, tokio::task::JoinHandle<Reply>) {
    let held = Held::next_check(w.dir.path());
    let (app, cookie) = (w.app.clone(), cookie.to_string());
    let body = json!({"confirmation": "shop", "backup": set});
    let removal = tokio::spawn(async move {
        send(
            &app,
            "DELETE",
            "/api/system/apps/shop",
            Some(body),
            Some(&cookie),
            None,
        )
        .await
    });
    held.wait().await;
    (held, removal)
}

async fn kept(w: &World, held: Held, removal: tokio::task::JoinHandle<Reply>) -> (u16, Value) {
    held.release.send(()).unwrap();
    let reply = removal.await.unwrap();
    assert_eq!(w.count("SELECT count(*) FROM SHOP_Item"), 1);
    assert_eq!(
        w.count("SELECT count(*) FROM FW_Artifact WHERE kind='app' AND name='shop'"),
        1
    );
    (reply.status.as_u16(), reply.json())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_is_saved_while_a_removal_is_checked() {
    let (w, second, set) = held_removal("removal-held-save").await;
    let (held, removal) = start_removal(&w, &second, &set).await;
    tokio::time::timeout(
        std::time::Duration::from_secs(4),
        w.ok("POST", "/api/data/SALES_Item", json!({"code": "B"})),
    )
    .await
    .expect("a save waited for the removal");
    held.release.send(()).unwrap();
    let reply = removal.await.unwrap();
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    assert_eq!(w.count("SELECT count(*) FROM SALES_Item"), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_change_during_the_check_of_a_removal_removes_nothing() {
    let (w, second, set) = held_removal("removal-held-stale").await;
    let (held, removal) = start_removal(&w, &second, &set).await;
    w.table("SALES_Other", "sales").await;
    let (status, body) = kept(&w, held, removal).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("stale_revision"))
    );
    assert_eq!(
        w.count("SELECT count(*) FROM FW_Artifact WHERE name='SALES_Other'"),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn rights_lost_during_the_check_of_a_removal_remove_nothing() {
    for (label, sql, status) in [
        (
            "removal-held-right",
            "DELETE FROM FW_InstanceAdmin WHERE account_id=2",
            403,
        ),
        (
            "removal-held-session",
            "DELETE FROM FW_Session WHERE account_id=2",
            401,
        ),
    ] {
        let (w, second, set) = held_removal(label).await;
        let (held, removal) = start_removal(&w, &second, &set).await;
        w.sql(sql);
        let (answer, body) = kept(&w, held, removal).await;
        assert_eq!(answer, status, "{label}: {body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blocker_that_appears_during_the_check_stops_the_removal() {
    let (w, second, set) = held_removal("removal-held-blocker").await;
    let (held, removal) = start_removal(&w, &second, &set).await;
    w.sql(&format!(
        "INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy)
             VALUES('{:032}','table-import','SHOP_Item','running','owner@example.test')",
        1
    ));
    let (status, body) = kept(&w, held, removal).await;
    assert_eq!((status, body["code"].as_str()), (409, Some("blocked")));
}

/// Nothing is gone and the backup gate is free again.
fn nothing_removed(w: &World, reply: &Reply, status: u16, code: &str) {
    let body = reply.json();
    assert_eq!(
        (reply.status.as_u16(), body["code"].as_str()),
        (status, Some(code)),
        "{body}"
    );
    assert_eq!(w.count("SELECT count(*) FROM SHOP_Item"), 1);
    assert_eq!(
        w.count("SELECT count(*) FROM FW_Artifact WHERE kind='app' AND name='shop'"),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removal_whose_remaining_code_is_refused_says_so_and_removes_nothing() {
    let (w, second, set) = held_removal("removal-refused-code").await;
    // Code that would not be published today, in an app that stays.
    w.sql("UPDATE FW_Artifact SET json=json_set(json, '$.code', 'const = ;') WHERE name='SALES_Rules'");
    let reply = w.remove("shop", &set, &second).await;
    nothing_removed(&w, &reply, 422, "script_refused");
    w.backup().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removal_that_cannot_be_checked_says_so_and_removes_nothing() {
    let (w, second, set) = held_removal("removal-no-worker").await;
    formalys::js::test_seam::no_worker(w.dir.path());
    let reply = w.remove("shop", &set, &second).await;
    nothing_removed(&w, &reply, 503, "script_check_unavailable");
    w.backup().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_replaced_while_its_backup_is_checked_is_not_removed() {
    let (w, second, set) = held_removal("removal-replaced").await;
    formalys::auth::recheck::seam::set(w.dir.path(), |point, db| {
        if point == "app_remove_prepare" {
            db.execute_batch(
                "UPDATE FW_Artifact SET json=json_set(json, '$.label', 'another')
                     WHERE kind='app' AND name='shop';
                 UPDATE FW_Revision SET revision=revision+1;",
            )
            .unwrap();
        }
    });
    let reply = w.remove("shop", &set, &second).await;
    nothing_removed(&w, &reply, 409, "stale_revision");
}

/// Starts a removal whose check will refuse, and returns while it is held.
async fn refusing_removal(label: &str) -> (World, Held, tokio::task::JoinHandle<Reply>) {
    let (w, second, set) = held_removal(label).await;
    w.sql("UPDATE FW_Artifact SET json=json_set(json, '$.code', 'const = ;') WHERE name='SALES_Rules'");
    let (held, removal) = start_removal(&w, &second, &set).await;
    (w, held, removal)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_right_lost_during_a_check_that_refuses_hides_the_script_details() {
    let (w, held, removal) = refusing_removal("removal-refused-right").await;
    w.sql("DELETE FROM FW_InstanceAdmin WHERE account_id=2");
    held.release.send(()).unwrap();
    let reply = removal.await.unwrap();
    nothing_removed(&w, &reply, 403, "forbidden");
    assert!(
        !reply.json().to_string().contains("SALES"),
        "{}",
        reply.json()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_change_during_a_check_that_refuses_is_stale() {
    let (w, held, removal) = refusing_removal("removal-refused-stale").await;
    // Nothing can be published while the code is broken: move the revision as a publication does.
    w.sql("UPDATE FW_Revision SET revision = revision + 1");
    held.release.send(()).unwrap();
    let reply = removal.await.unwrap();
    nothing_removed(&w, &reply, 409, "stale_revision");
}
