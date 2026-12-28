//! Backup sets: the online copy, the full check, the runner's commands and the owner routes.
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use formalys::{
    access::Environment,
    auth::{cookie, store},
    data::crypto::FieldEncryption,
    http::{app, state::*},
    schema, server,
    system::backup::{self, Failure},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";

/// A directory outside the checkout, removed also when a test fails.
struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "formalys-backup-{:016x}",
            getrandom::u64().unwrap()
        ));
        fs::create_dir(&path).unwrap();
        mode(&path, 0o700);
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mode(path: &Path, bits: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(bits)).unwrap();
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    mode(path, 0o600);
}

fn sha(bytes: &[u8]) -> String {
    formalys::data::files::hex(&Sha256::digest(bytes))
}

struct State {
    temp: Temp,
    dir: PathBuf,
}

fn db(dir: &Path) -> Connection {
    let db = Connection::open(dir.join("web.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db
}

fn add_attachment(db: &Connection, dir: &Path, bytes: &[u8]) -> String {
    let digest = sha(bytes);
    write(&dir.join("files").join(&digest[..2]).join(&digest), bytes);
    db.execute(
        "INSERT OR IGNORE INTO FW_Blob(sha256, bytes) VALUES(?1, ?2)",
        params![digest, bytes.len() as i64],
    )
    .unwrap();
    db.execute(
        "INSERT INTO FW_Attachment(attachmentId, parentTable, parentId, kind, name, sha256, createdBy)
         VALUES(?1, 'SALES_Order', 1, 'file', 'a.txt', ?2, 'owner@example.test')",
        params![formalys::data::files::new_id(), digest],
    )
    .unwrap();
    digest
}

/// An archived document under an entity name long enough to need a pax path.
fn add_archived(db: &Connection, dir: &Path) -> String {
    let id = formalys::data::files::new_id();
    let relative = format!("documents/SALES_{}/{id}.json", "Order".repeat(30));
    let body = br#"{"schemaVersion":1}"#;
    write(&dir.join("archive").join(&relative), body);
    db.execute(
        "INSERT INTO FW_ArchiveDocument(archiveId, entityName, businessKey, payloadPath, checksum, bytes, createdAt, createdBy)
         VALUES(?1, 'SALES_Order', ?1, ?2, ?3, ?4, 1, 'owner@example.test')",
        params![id, relative, sha(body), body.len() as i64],
    )
    .unwrap();
    relative
}

fn state() -> State {
    let temp = Temp::new();
    let dir = temp.0.join("state");
    fs::create_dir(&dir).unwrap();
    mode(&dir, 0o700);
    let database = schema::initialize(
        &dir.join("web.db"),
        schema::Instance {
            name: "test",
            environment: "DEV",
            origin: ORIGIN,
        },
        |tx| {
            tx.execute_batch(
                "INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');
                 INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','owner');
                 INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','member');
                 INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);
                 CREATE TABLE SALES_Order(id INTEGER PRIMARY KEY, note TEXT);
                 INSERT INTO SALES_Order(id, note) VALUES(1,'first');",
            )
        },
    )
    .unwrap();
    let field = FieldEncryption::open(&dir, Some(&database)).unwrap();
    database
        .execute(
            "INSERT INTO FW_EncryptionKey(id, key_id) VALUES(1, ?1)",
            [field.key_id()],
        )
        .unwrap();
    write(
        &dir.join("config"),
        format!(
            "origin={ORIGIN}\nlisten=127.0.0.1:8443\ninstance=test\nenv=DEV\nowner_email=owner@example.test\n"
        )
        .as_bytes(),
    );
    write(
        &dir.join("instance.json"),
        json!({"schema":11,"instance":"test","env":"DEV","origin":ORIGIN})
            .to_string()
            .as_bytes(),
    );
    let key = [7u8; 32];
    write(&dir.join("encryption.key"), &key);
    write(
        &dir.join("encryption.key-id"),
        format!("{}\n", &sha(&key)[..16]).as_bytes(),
    );
    add_attachment(&database, &dir, b"hello");
    add_archived(&database, &dir);
    write(&dir.join("files/tmp/upload"), b"half");
    write(&dir.join("files/provider.secret"), b"not-for-a-backup");
    State { temp, dir }
}

fn make(dir: &Path) -> Result<String, Failure> {
    let name = backup::new_name(dir);
    backup::create(dir, &name, &|step| step(), &|_| {})?;
    Ok(name)
}

fn set(dir: &Path, name: &str) -> PathBuf {
    dir.join("backups").join(name)
}

fn manifest(dir: &Path, name: &str) -> Value {
    serde_json::from_slice(&fs::read(set(dir, name).join("manifest.json")).unwrap()).unwrap()
}

#[test]
fn a_set_holds_the_files_and_the_archive_but_no_key_or_secret() {
    let state = state();
    let name = make(&state.dir).unwrap();
    backup::verify(&state.dir, &name).unwrap();
    let manifest = manifest(&state.dir, &name);
    assert_eq!(manifest["format"], 2);
    assert_eq!(manifest["field_key_id"].as_str().unwrap().len(), 16);
    let paths: Vec<&str> = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap())
        .collect();
    assert!(paths.iter().any(|p| p.starts_with("archive/documents/")));
    assert!(paths.iter().any(|p| p.starts_with("files/")));
    for path in &paths {
        assert!(!path.contains("tmp") && !path.contains("secret") && !path.contains(".key"));
    }
    let root = set(&state.dir, &name);
    assert_eq!(
        fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(!root.join("field-encryption.key").exists());
    assert!(!root.join("encryption.key").exists());
    let listed = backup::list(&state.dir).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["readable"], true);
    assert_eq!(listed[0]["keyMatches"], true);
    assert_eq!(listed[0]["fieldKeyMatches"], true);
    assert_eq!(listed[0]["sameInstance"], true);
    assert_eq!(listed[0]["lastVerified"]["ok"], true);
}

#[test]
fn a_backup_taken_while_rows_and_attachments_arrive_verifies() {
    let state = state();
    let writer = db(&state.dir);
    // Large enough that the copy takes many steps and writes restart it.
    writer
        .execute_batch(
            "CREATE TABLE SALES_Bulk(id INTEGER PRIMARY KEY, body BLOB);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 5000)
             INSERT INTO SALES_Bulk(body) SELECT randomblob(3000) FROM n;",
        )
        .unwrap();
    let writer = Mutex::new(writer);
    let stop = AtomicBool::new(false);
    let written = std::thread::scope(|scope| {
        let thread = scope.spawn(|| {
            let mut count = 0;
            while !stop.load(Ordering::Acquire) {
                {
                    let db = writer.lock().unwrap();
                    db.execute("INSERT INTO SALES_Order(note) VALUES('more')", [])
                        .unwrap();
                    add_attachment(&db, &state.dir, format!("file {count}").as_bytes());
                }
                count += 1;
                std::thread::sleep(Duration::from_millis(2));
            }
            count
        });
        std::thread::sleep(Duration::from_millis(50));
        let name = backup::new_name(&state.dir);
        let result = backup::create(
            &state.dir,
            &name,
            &|step| {
                let _held = writer.lock().unwrap();
                step();
            },
            &|_| {},
        );
        stop.store(true, Ordering::Release);
        let count = thread.join().unwrap();
        result.unwrap();
        backup::verify(&state.dir, &name).unwrap();
        let copy = Connection::open_with_flags(
            set(&state.dir, &name).join("web.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let copied: i64 = copy
            .query_row("SELECT count(*) FROM FW_Attachment", [], |r| r.get(0))
            .unwrap();
        assert!(copied >= 1);
        count
    });
    assert!(written > 0);
}

#[test]
fn a_changed_set_is_refused() {
    let state = state();
    let name = make(&state.dir).unwrap();
    let root = set(&state.dir, &name);
    let blob = sha(b"hello");
    let blob = root.join("files").join(&blob[..2]).join(&blob);
    let check = || backup::verify(&state.dir, &name);

    write(&blob, b"HELLO");
    assert_eq!(check(), Err(Failure::Corrupt));
    write(&blob, b"hello");
    check().unwrap();

    let database = fs::read(root.join("web.db")).unwrap();
    write(&root.join("web.db"), &database[..database.len() / 2]);
    assert_eq!(check(), Err(Failure::Corrupt));
    write(&root.join("web.db"), &database);

    write(&root.join("files/extra"), b"x");
    assert_eq!(check(), Err(Failure::Corrupt));
    fs::remove_file(root.join("files/extra")).unwrap();
    write(&root.join("web.db-journal"), b"x");
    assert_eq!(check(), Err(Failure::Corrupt));
    fs::remove_file(root.join("web.db-journal")).unwrap();

    mode(&blob, 0o644);
    assert_eq!(check(), Err(Failure::Corrupt));
    mode(&blob, 0o600);

    fs::hard_link(&blob, state.temp.0.join("second-name")).unwrap();
    assert_eq!(check(), Err(Failure::Corrupt));
    fs::remove_file(state.temp.0.join("second-name")).unwrap();

    let outside = state.temp.0.join("outside");
    write(&outside, b"hello");
    fs::remove_file(&blob).unwrap();
    assert_eq!(check(), Err(Failure::Incomplete));
    symlink(&outside, &blob).unwrap();
    assert_eq!(check(), Err(Failure::Corrupt));
    let listed = backup::list(&state.dir).unwrap();
    assert_eq!(listed[0]["readable"], false);
    assert!(listed[0].get("bytes").is_none());
}

#[test]
fn another_instance_or_launcher_key_is_refused() {
    let state = state();
    let name = make(&state.dir).unwrap();
    let marker = fs::read(state.dir.join("instance.json")).unwrap();
    let config = fs::read_to_string(state.dir.join("config")).unwrap();
    write(
        &state.dir.join("config"),
        config.replace("instance=test", "instance=other").as_bytes(),
    );
    write(
        &state.dir.join("instance.json"),
        json!({"schema":11,"instance":"other","env":"DEV","origin":ORIGIN})
            .to_string()
            .as_bytes(),
    );
    assert_eq!(
        backup::verify(&state.dir, &name),
        Err(Failure::WrongInstance)
    );
    assert_eq!(backup::list(&state.dir).unwrap()[0]["sameInstance"], false);
    write(&state.dir.join("config"), config.as_bytes());
    write(&state.dir.join("instance.json"), &marker);

    let other = [9u8; 32];
    write(&state.dir.join("encryption.key"), &other);
    write(
        &state.dir.join("encryption.key-id"),
        &sha(&other).as_bytes()[..16],
    );
    assert_eq!(backup::verify(&state.dir, &name), Err(Failure::KeyMismatch));
    assert_eq!(backup::list(&state.dir).unwrap()[0]["keyMatches"], false);
}

#[test]
fn another_field_key_is_reported_and_blocks_a_restore() {
    let state = state();
    let name = make(&state.dir).unwrap();
    write(
        &state.dir.join("field-encryption.key"),
        "ab".repeat(32).as_bytes(),
    );
    assert_eq!(backup::verify(&state.dir, &name), Err(Failure::KeyMismatch));
    assert_eq!(
        backup::list(&state.dir).unwrap()[0]["fieldKeyMatches"],
        false
    );
    let preview = backup::preview(&state.dir, &name).unwrap();
    assert!(
        preview["warnings"]
            .as_array()
            .unwrap()
            .contains(&json!("field_key_mismatch"))
    );
    let out = state.temp.0.join("out");
    assert_eq!(
        backup::prepare(&state.dir, &name, &out, 1),
        Err(Failure::KeyMismatch)
    );
    assert!(!out.exists());
}

#[test]
fn a_missing_blob_fails_and_leaves_nothing_behind() {
    let state = state();
    let digest = sha(b"hello");
    fs::remove_file(state.dir.join("files").join(&digest[..2]).join(&digest)).unwrap();
    // A crashed job's leftovers are cleared by the next one.
    fs::create_dir_all(state.dir.join("backups/.scratch-dead/set")).unwrap();
    mode(&state.dir.join("backups"), 0o700);
    assert_eq!(make(&state.dir), Err(Failure::Incomplete));
    assert!(backup::list(&state.dir).unwrap().is_empty());
    assert_eq!(fs::read_dir(state.dir.join("backups")).unwrap().count(), 0);
}

#[test]
fn a_missing_archive_document_fails() {
    let state = state();
    fs::remove_dir_all(state.dir.join("archive")).unwrap();
    assert_eq!(make(&state.dir), Err(Failure::Incomplete));
}

/// An installed font as the server stores it: a row naming files by their digest.
/// An attachment of an archived document: kept only under archive/blobs.
fn add_archive_blob(db: &Connection, dir: &Path, relative: &str, bytes: &[u8]) -> String {
    let digest = sha(bytes);
    let id = Path::new(relative).file_stem().unwrap().to_str().unwrap();
    let path = format!("blobs/{}/{digest}", &digest[..2]);
    write(&dir.join("archive").join(path), bytes);
    db.execute(
        "INSERT OR IGNORE INTO FW_Blob(sha256, bytes) VALUES(?1, ?2)",
        params![digest, bytes.len() as i64],
    )
    .unwrap();
    db.execute(
        "INSERT INTO FW_ArchiveBlobRef(archiveId, sha256) VALUES(?1, ?2)",
        params![id, digest],
    )
    .unwrap();
    digest
}

/// Changes one manifest entry, or removes it when `digest` is None.
fn relist(dir: &Path, name: &str, path: &str, digest: Option<&str>) {
    let mut manifest = manifest(dir, name);
    let files = manifest["files"].as_array_mut().unwrap();
    let at = files.iter().position(|f| f["path"] == path).unwrap();
    match digest {
        Some(digest) => files[at]["sha256"] = json!(digest),
        None => drop(files.remove(at)),
    }
    write(
        &set(dir, name).join("manifest.json"),
        format!("{manifest}\n").as_bytes(),
    );
}

#[test]
fn the_archive_copy_of_an_attachment_is_required() {
    let state = state();
    let database = db(&state.dir);
    let document = add_archived(&database, &state.dir);
    let digest = add_archive_blob(&database, &state.dir, &document, b"kept by the archive");
    let path = format!("archive/blobs/{}/{digest}", &digest[..2]);

    // No files/ copy is needed for a blob only the archive uses.
    let name = make(&state.dir).unwrap();
    backup::verify(&state.dir, &name).unwrap();

    // Damaged, with a manifest that agrees with the damage.
    let copy = set(&state.dir, &name).join(&path);
    write(&copy, b"other");
    assert_eq!(backup::verify(&state.dir, &name), Err(Failure::Corrupt));
    relist(&state.dir, &name, &path, Some(&sha(b"other")));
    assert_eq!(backup::verify(&state.dir, &name), Err(Failure::Incomplete));

    // Only the archive copy is missing, also from the manifest.
    fs::remove_file(&copy).unwrap();
    relist(&state.dir, &name, &path, None);
    assert_eq!(backup::verify(&state.dir, &name), Err(Failure::Incomplete));

    fs::remove_file(state.dir.join(&path)).unwrap();
    assert_eq!(make(&state.dir), Err(Failure::Incomplete));

    // A restored document has its files again, so the archive copy is not asked for.
    database
        .execute("UPDATE FW_ArchiveDocument SET restoredAt = 2", [])
        .unwrap();
    make(&state.dir).unwrap();
}

fn add_font(db: &Connection, dir: &Path) -> String {
    let digest = sha(b"font");
    write(&dir.join("fonts").join(format!("{digest}.ttf")), b"font");
    db.execute(
        "INSERT INTO FW_Font(family, json) VALUES('Test', ?1)",
        [json!({"variants": {"regular": digest}}).to_string()],
    )
    .unwrap();
    digest
}

#[test]
fn a_set_holds_the_fonts_and_warns_when_an_old_one_cannot() {
    let state = state();
    let digest = add_font(&db(&state.dir), &state.dir);
    let font = format!("fonts/{digest}.ttf");
    write(&state.dir.join("fonts/half.tmp"), b"half");
    let name = make(&state.dir).unwrap();
    backup::verify(&state.dir, &name).unwrap();
    let paths = manifest(&state.dir, &name)["files"].to_string();
    assert!(paths.contains(&font) && !paths.contains("half.tmp"));
    let out = state.temp.0.join("prepared");
    backup::prepare(&state.dir, &name, &out, 1).unwrap();
    assert!(out.join(&font).is_file());

    downgrade(&state.dir, &name);
    fs::remove_dir_all(set(&state.dir, &name).join("fonts")).unwrap();
    let mut old = manifest(&state.dir, &name);
    old["files"]
        .as_array_mut()
        .unwrap()
        .retain(|entry| entry["path"] != font.as_str());
    write(
        &set(&state.dir, &name).join("manifest.json"),
        old.to_string().as_bytes(),
    );
    backup::verify(&state.dir, &name).unwrap();
    let preview = backup::preview(&state.dir, &name).unwrap();
    assert!(
        preview["warnings"]
            .as_array()
            .unwrap()
            .contains(&json!("fonts_missing"))
    );

    fs::remove_file(state.dir.join(&font)).unwrap();
    assert_eq!(make(&state.dir), Err(Failure::Incomplete));
}

#[test]
fn an_entity_named_like_a_secret_does_not_break_a_backup() {
    let state = state();
    let body = br#"{"schemaVersion":1}"#;
    let relative = "documents/SALES_client_secret/one.json";
    write(&state.dir.join("archive").join(relative), body);
    db(&state.dir)
        .execute(
            "INSERT INTO FW_ArchiveDocument(archiveId, entityName, businessKey, payloadPath, checksum, bytes, createdAt, createdBy)
             VALUES('0123456789abcdef0123456789abcdef', 'SALES_client_secret', 'one', ?1, ?2, ?3, 1, 'owner@example.test')",
            params![relative, sha(body), body.len() as i64],
        )
        .unwrap();
    let name = make(&state.dir).unwrap();
    backup::verify(&state.dir, &name).unwrap();
    assert!(
        set(&state.dir, &name)
            .join("archive")
            .join(relative)
            .is_file()
    );
}

/// Rewrites a set as the Home kit's earlier versions wrote it.
fn downgrade(dir: &Path, name: &str) {
    let mut value = manifest(dir, name);
    value["format"] = json!(1);
    value.as_object_mut().unwrap().remove("field_key_id");
    value["files"]
        .as_array_mut()
        .unwrap()
        .retain(|entry| !entry["path"].as_str().unwrap().starts_with("archive/"));
    write(
        &set(dir, name).join("manifest.json"),
        value.to_string().as_bytes(),
    );
    fs::remove_dir_all(set(dir, name).join("archive")).unwrap();
}

#[test]
fn a_format_1_set_is_accepted_and_warns_about_the_archive() {
    let state = state();
    let name = make(&state.dir).unwrap();
    downgrade(&state.dir, &name);
    backup::verify(&state.dir, &name).unwrap();
    let listed = backup::list(&state.dir).unwrap();
    assert_eq!(listed[0]["format"], 1);
    assert_eq!(listed[0]["fieldKeyMatches"], true);
    let preview = backup::preview(&state.dir, &name).unwrap();
    assert_eq!(
        preview["warnings"],
        json!(["archives_missing", "sessions_end", "password_from_backup"])
    );
    assert_eq!(preview["counts"]["records"], 1);
    assert_eq!(preview["counts"]["attachments"], 1);
    assert_eq!(preview["counts"]["archived"], 1);
    assert_eq!(preview["counts"]["accounts"], 2);
}

fn cli(args: &[&str]) -> Result<Value, String> {
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    server::command(&args)
        .map(|line| serde_json::from_str(&line).unwrap())
        .map_err(|(_, message)| message)
}

#[test]
fn the_runner_commands_create_verify_and_prepare() {
    let state = state();
    let live = db(&state.dir);
    live.execute_batch(
        "UPDATE FW_AuthConfig SET oidc_enabled=1;
         INSERT INTO FW_Session(token_hash, account_id, signed_in_at, expires_at, via)
         VALUES(x'00', 1, 1, 9999999999, 'password');",
    )
    .unwrap();
    let dir = state.dir.to_str().unwrap();
    assert_eq!(cli(&["restore-protocol"]).unwrap(), json!({"v":1}));
    let name = cli(&["backup-create", "--state-dir", dir]).unwrap()["name"]
        .as_str()
        .unwrap()
        .to_owned();
    cli(&["backup-verify", "--state-dir", dir, "--name", &name]).unwrap();
    assert!(cli(&["backup-verify", "--state-dir", dir, "--name", ".."]).is_err());

    let out = state.temp.0.join("prepared");
    let args = [
        "backup-prepare",
        "--state-dir",
        dir,
        "--name",
        &name,
        "--out",
        out.to_str().unwrap(),
        "--account",
        "1",
    ];
    cli(&args).unwrap();
    let prepared = db(&out);
    let count = |sql: &str| -> i64 { prepared.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT count(*) FROM FW_Session"), 0);
    assert_eq!(count("SELECT oidc_enabled FROM FW_AuthConfig"), 0);
    assert_eq!(
        count("SELECT account_id FROM FW_AuthAudit WHERE operation='backup_restore'"),
        1
    );
    let digest = sha(b"hello");
    assert!(out.join("files").join(&digest[..2]).join(&digest).is_file());
    assert!(out.join("archive/documents").is_dir());
    assert!(!out.join("config").exists());
    // The set and the live database are left as they were.
    cli(&["backup-verify", "--state-dir", dir, "--name", &name]).unwrap();
    let sessions: i64 = live
        .query_row("SELECT count(*) FROM FW_Session", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sessions, 1);
    // A directory that already holds something is not written into.
    assert!(cli(&args).is_err());
    assert!(out.join("web.db").is_file());
}

// ---------------------------------------------------------------- routes

/// The runner socket is named by a process-wide variable.
fn env_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Default::default)
}

struct Server {
    state: State,
    app: axum::Router,
    owner: String,
    member: String,
}

fn serve() -> Server {
    let state = state();
    let database = db(&state.dir);
    let session = |account| {
        store::create_session(
            &database,
            account,
            store::SessionVia::Password,
            None,
            None,
            None,
        )
        .unwrap()
    };
    let (owner, member) = (session(1), session(2));
    let info = InstanceInfo {
        name: "test".into(),
        environment: Environment::Dev,
        origin: ORIGIN.into(),
        state_dir: state.dir.clone(),
    };
    Server {
        app: app::build(AppState::new(info, database)),
        state,
        owner,
        member,
    }
}

fn request(method: &str, path: &str, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder
            .header("origin", ORIGIN)
            .header("content-type", "application/json");
    }
    if let Some(token) = token {
        builder = builder.header("cookie", format!("{}={token}", cookie::SESSION_COOKIE));
    }
    let body = if method == "POST" { "{}" } else { "" };
    builder.body(Body::from(body)).unwrap()
}

impl Server {
    async fn send(&self, method: &str, path: &str, token: Option<&str>) -> (StatusCode, Vec<u8>) {
        let response = self
            .app
            .clone()
            .oneshot(request(method, path, token))
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
            .await
            .unwrap();
        (status, bytes.to_vec())
    }

    async fn owner(&self, method: &str, path: &str) -> (StatusCode, Value) {
        let (status, bytes) = self.send(method, path, Some(&self.owner)).await;
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn finished(&self) -> Value {
        let started = Instant::now();
        loop {
            let (_, body) = self.owner("GET", "/api/system/backups").await;
            if body["job"]["state"] != "running" {
                return body["job"].clone();
            }
            assert!(started.elapsed() < Duration::from_secs(60));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn backup(&self) -> String {
        let (status, body) = self.owner("POST", "/api/system/backups").await;
        assert_eq!(status, 202, "{body}");
        let job = self.finished().await;
        assert_eq!(job["state"], "succeeded", "{job}");
        job["name"].as_str().unwrap().to_owned()
    }

    /// An application removal, which must not run next to any backup task.
    async fn remove_app(&self) -> (StatusCode, Value) {
        let mut request = request("DELETE", "/api/system/apps/nothing", Some(&self.owner));
        *request.body_mut() = Body::from("{}");
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn restore(&self, name: &str) -> (StatusCode, Value) {
        let path = format!("/api/system/backups/{name}/restore");
        let mut request = request("POST", &path, Some(&self.owner));
        let id = format!("1-{}", "a".repeat(32));
        request
            .headers_mut()
            .insert("x-formalys-update-id", id.parse().unwrap());
        *request.body_mut() = Body::from(r#"{"confirm":"test"}"#);
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    async fn ticket(&self, name: &str) -> String {
        let path = format!("/api/system/backups/{name}/download-ticket");
        let (status, body) = self.owner("POST", &path).await;
        assert_eq!(status, 200, "{body}");
        body["url"].as_str().unwrap().to_owned()
    }
}

fn routes(name: &str) -> Vec<(&'static str, String)> {
    let base = format!("/api/system/backups/{name}");
    vec![
        ("GET", "/api/system/backups".into()),
        ("POST", "/api/system/backups".into()),
        ("POST", format!("{base}/verify")),
        ("GET", format!("{base}/preview")),
        ("DELETE", base.clone()),
        ("POST", format!("{base}/download-ticket")),
        ("GET", format!("{base}/download?ticket=00")),
    ]
}

#[tokio::test]
async fn only_the_owner_reaches_any_route() {
    let _guard = env_lock().lock().await;
    let server = serve();
    let name = server.backup().await;
    for (method, path) in routes(&name) {
        let (status, _) = server.send(method, &path, None).await;
        assert_eq!(status, 401, "{method} {path}");
        let (status, _) = server.send(method, &path, Some(&server.member)).await;
        assert_eq!(status, 403, "{method} {path}");
    }
    assert!(set(&server.state.dir, &name).is_dir());
}

#[tokio::test]
async fn names_that_are_not_set_names_reach_nothing() {
    let _guard = env_lock().lock().await;
    let server = serve();
    server.backup().await;
    for name in [
        "..",
        "%2e%2e",
        "..%2F..%2Fweb.db",
        "formalys-20261224T000000Z%2F..",
        ".verified.json",
        "formalys-20000101T000000Z",
    ] {
        for (method, path) in routes(name).into_iter().skip(2) {
            let (status, _) = server.send(method, &path, Some(&server.owner)).await;
            assert_eq!(status, 404, "{method} {path}");
        }
    }
    assert!(server.state.dir.join("web.db").is_file());
}

#[tokio::test]
async fn jobs_preview_and_delete_work_and_are_audited() {
    let _guard = env_lock().lock().await;
    let server = serve();
    let name = server.backup().await;
    let base = format!("/api/system/backups/{name}");
    let (status, body) = server.owner("POST", &format!("{base}/verify")).await;
    assert_eq!(status, 202, "{body}");
    assert_eq!(body["job"]["op"], "verify");
    assert_eq!(server.finished().await["state"], "succeeded");
    let (status, body) = server.owner("GET", &format!("{base}/preview")).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ownerEmail"], "owner@example.test");
    assert_eq!(body["appVersion"], Value::Null);
    let (_, list) = server.owner("GET", "/api/system/backups").await;
    assert!(list["estimateBytes"].as_u64().unwrap() > 0);
    assert!(list["filesystem"]["free"].as_u64().unwrap() > 0);
    assert!(list["backups"][0]["createdAt"].as_i64().unwrap() > 0);

    // Deleting needs a recent password sign-in.
    let database = db(&server.state.dir);
    database
        .execute(
            "UPDATE FW_Session SET signed_in_at = signed_in_at - 3600",
            [],
        )
        .unwrap();
    for path in [base.clone(), format!("{base}/download-ticket")] {
        let method = if path == base { "DELETE" } else { "POST" };
        let (status, body) = server.owner(method, &path).await;
        assert_eq!(
            (status.as_u16(), &body["code"]),
            (403, &json!("reauth_required"))
        );
    }
    database
        .execute(
            "UPDATE FW_Session SET signed_in_at = signed_in_at + 3600",
            [],
        )
        .unwrap();
    let (status, _) = server.owner("DELETE", &base).await;
    assert_eq!(status, 204);
    assert!(backup::list(&server.state.dir).unwrap().is_empty());
    for operation in [
        "backup.create",
        "backup.verify",
        "backup.preview",
        "backup.delete",
        "backup.list",
    ] {
        let rows: i64 = database
            .query_row(
                "SELECT count(*) FROM FW_AuthAudit WHERE operation=?1 AND account_id=1",
                [operation],
                |r| r.get(0),
            )
            .unwrap();
        assert!(rows > 0, "{operation}");
    }
}

#[tokio::test]
async fn one_job_runs_at_a_time_and_holds_off_a_delete() {
    let _guard = env_lock().lock().await;
    let server = serve();
    let name = server.backup().await;
    // Enough bytes that the next job is still running when the other requests arrive.
    let mut big = fs::File::create(server.state.dir.join("files/big")).unwrap();
    let block = vec![1u8; 1024 * 1024];
    for _ in 0..96 {
        big.write_all(&block).unwrap();
    }
    mode(&server.state.dir.join("files/big"), 0o600);
    let (status, _) = server.owner("POST", "/api/system/backups").await;
    assert_eq!(status, 202);
    for (method, path) in [
        ("POST", "/api/system/backups".to_owned()),
        ("POST", format!("/api/system/backups/{name}/verify")),
        ("DELETE", format!("/api/system/backups/{name}")),
    ] {
        let (status, body) = server.owner(method, &path).await;
        assert_eq!(status, 409, "{method} {path} {body}");
        assert_eq!(body["code"], "busy");
    }
    for (status, body) in [server.restore(&name).await, server.remove_app().await] {
        assert_eq!(
            (status.as_u16(), body["code"].as_str()),
            (409, Some("busy"))
        );
    }
    assert_eq!(server.finished().await["state"], "succeeded");
    assert!(set(&server.state.dir, &name).is_dir());
}

#[tokio::test]
async fn a_downloaded_archive_extracts_into_a_set_that_verifies() {
    let _guard = env_lock().lock().await;
    let server = serve();
    let name = server.backup().await;
    let url = server.ticket(&name).await;
    let response = server
        .app
        .clone()
        .oneshot(request("GET", &url, Some(&server.owner)))
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.headers()["content-disposition"],
        format!("attachment; filename=\"{name}.tar\"").as_str()
    );
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap();
    let archive = server.state.temp.0.join("set.tar");
    fs::write(&archive, &bytes).unwrap();
    let into = server.state.temp.0.join("extracted");
    fs::create_dir(&into).unwrap();
    let status = Command::new("tar")
        .args(["-xpf"])
        .arg(&archive)
        .arg("-C")
        .arg(&into)
        .status()
        .unwrap();
    assert!(status.success());
    fs::remove_dir_all(set(&server.state.dir, &name)).unwrap();
    fs::rename(into.join(&name), set(&server.state.dir, &name)).unwrap();
    backup::verify(&server.state.dir, &name).unwrap();
}

#[tokio::test]
async fn a_ticket_works_once_for_one_session_and_for_a_minute() {
    let _guard = env_lock().lock().await;
    let server = serve();
    let name = server.backup().await;
    let url = server.ticket(&name).await;
    let database = db(&server.state.dir);
    let session = |account| {
        store::create_session(
            &database,
            account,
            store::SessionVia::Password,
            None,
            None,
            None,
        )
        .unwrap()
    };

    // The owner from another session, then the account that owns the instance next.
    let second = session(1);
    let (status, body) = server.send("GET", &url, Some(&second)).await;
    assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
    database
        .execute("UPDATE FW_InstanceOwner SET account_id=2", [])
        .unwrap();
    let (status, _) = server.send("GET", &url, Some(&server.member)).await;
    assert_eq!(status, 403);
    database
        .execute("UPDATE FW_InstanceOwner SET account_id=1", [])
        .unwrap();
    let (status, _) = server.send("GET", &url, Some(&server.owner)).await;
    assert_eq!(status, 200);
    let (status, body) = server.send("GET", &url, Some(&server.owner)).await;
    assert_eq!(status, 403);
    assert!(String::from_utf8_lossy(&body).contains("ticket_invalid"));

    let late = server.ticket(&name).await;
    tokio::time::sleep(Duration::from_secs(61)).await;
    let (status, _) = server.send("GET", &late, Some(&server.owner)).await;
    assert_eq!(status, 403);
}

/// Answers `status` the way a runner does, or never answers.
fn runner(dir: &Path, reply: Option<Value>) -> PathBuf {
    let sock = dir.join(format!("r{:x}.sock", getrandom::u32().unwrap()));
    let listener = UnixListener::bind(&sock).unwrap();
    mode(&sock, 0o600);
    tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let Some(reply) = reply.clone() else {
                held.push(reader);
                continue;
            };
            let id = serde_json::from_str::<Value>(&line).unwrap()["id"].clone();
            let mut answer = json!({"v":1,"id":id,"ok":true,"result":reply,"error":null});
            if let Some(code) = reply.get("refuse") {
                answer = json!({"v":1,"id":id,"ok":false,"result":null,"error":{"code":code}});
            }
            reader
                .into_inner()
                .write_all(format!("{answer}\n").as_bytes())
                .await
                .ok();
        }
    });
    sock
}

#[tokio::test]
async fn the_list_says_whether_the_runner_can_restore() {
    let _guard = env_lock().lock().await;
    let server = serve();
    let name = server.backup().await;
    let restore = async || {
        let (status, body) = server.owner("GET", "/api/system/backups").await;
        assert_eq!(status, 200, "{body}");
        body["restore"].clone()
    };
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    assert_eq!(
        restore().await,
        json!({"available":false,"reason":"runner_missing"})
    );
    // The socket's directory must be private, as the state directory is.
    for (reply, expected) in [
        (
            Some(json!({"features":["restore"],"job":null})),
            json!({"available":true,"reason":null}),
        ),
        (
            Some(json!({"job":null})),
            json!({"available":false,"reason":"runner_old"}),
        ),
        (
            Some(json!({"refuse":"forbidden"})),
            json!({"available":false,"reason":"not_granted"}),
        ),
        (None, json!({"available":false,"reason":"runner_missing"})),
    ] {
        let sock = runner(&server.state.dir, reply);
        unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
        assert_eq!(restore().await, expected);
    }
    // A restore in the runner holds off a delete.
    let sock = runner(
        &server.state.dir,
        Some(json!({"features":["restore"],"job":{"op":"restore","state":"running"}})),
    );
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
    let (status, body) = server
        .owner("DELETE", &format!("/api/system/backups/{name}"))
        .await;
    assert_eq!((status.as_u16(), &body["code"]), (409, &json!("busy")));
    assert!(set(&server.state.dir, &name).is_dir());
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
}

#[tokio::test]
async fn no_backup_task_starts_while_the_runner_restores() {
    let _guard = env_lock().lock().await;
    let server = serve();
    let name = server.backup().await;
    let routes = [
        ("POST", "/api/system/backups".to_owned()),
        ("POST", format!("/api/system/backups/{name}/verify")),
        ("DELETE", format!("/api/system/backups/{name}")),
    ];
    for state in ["queued", "running"] {
        let job = json!({"op":"restore","state":state});
        let sock = runner(&server.state.dir, Some(json!({"job": job})));
        unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
        for (method, path) in &routes {
            let (status, body) = server.owner(method, path).await;
            assert_eq!(status, 409, "{method} {path} {body}");
            assert_eq!(body["code"], "busy");
        }
        let (status, body) = server.remove_app().await;
        assert_eq!((status.as_u16(), &body["code"]), (409, &json!("busy")));
    }
    let job = json!({"op":"restore","state":"failed"});
    let sock = runner(&server.state.dir, Some(json!({"job": job})));
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
    server.backup().await;
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
}

#[test]
fn the_archive_stream_sends_only_listed_files_and_fails_on_a_change() {
    let state = state();
    let name = make(&state.dir).unwrap();
    let root = set(&state.dir, &name);
    write(&root.join("files/unlisted"), b"not in the manifest");
    let mut out = Vec::new();
    backup::write_tar(&root, &name, &mut out).unwrap();
    let has = |out: &[u8], text: &str| out.windows(text.len()).any(|w| w == text.as_bytes());
    assert!(!has(&out, "not in the manifest"));
    assert!(has(&out, "hello"));
    let digest = sha(b"hello");
    let blob = root.join("files").join(&digest[..2]).join(&digest);
    for changed in [b"HELLO".as_slice(), b"hell", b"hello, more"] {
        write(&blob, changed);
        let mut cut = Vec::new();
        backup::write_tar(&root, &name, &mut cut).unwrap_err();
        assert!(!cut.ends_with(&[0; 1024]) || cut.len() < out.len());
    }
    fs::remove_file(&blob).unwrap();
    backup::write_tar(&root, &name, &mut Vec::new()).unwrap_err();
}

#[tokio::test]
async fn a_linked_backups_directory_is_neither_deleted_from_nor_downloaded() {
    let _guard = env_lock().lock().await;
    let server = serve();
    let name = server.backup().await;
    let outside = server.state.temp.0.join("moved");
    fs::rename(server.state.dir.join("backups"), &outside).unwrap();
    symlink(&outside, server.state.dir.join("backups")).unwrap();
    for (method, path) in [
        ("DELETE", format!("/api/system/backups/{name}")),
        (
            "POST",
            format!("/api/system/backups/{name}/download-ticket"),
        ),
        (
            "GET",
            format!("/api/system/backups/{name}/download?ticket=00"),
        ),
    ] {
        let (status, _) = server.owner(method, &path).await;
        assert_eq!(status, 404, "{method} {path}");
    }
    assert!(backup::delete(&server.state.dir, &name).is_err());
    assert!(backup::list(&server.state.dir).is_err());
    assert!(outside.join(&name).join("web.db").is_file());
}

#[tokio::test]
async fn an_unreadable_runner_holds_off_the_backup_tasks() {
    let _guard = env_lock().lock().await;
    let server = serve();
    let name = server.backup().await;
    let routes = [
        ("POST", "/api/system/backups".to_owned()),
        ("POST", format!("/api/system/backups/{name}/verify")),
        ("DELETE", format!("/api/system/backups/{name}")),
    ];
    let gone = server.state.dir.join("no-runner.sock");
    let broken = runner(&server.state.dir, Some(json!({"refuse":"storage"})));
    for sock in [gone, broken] {
        unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
        for (method, path) in &routes {
            let (status, body) = server.owner(method, path).await;
            assert_eq!(status, 409, "{method} {path} {body}");
            assert_eq!(body["code"], "busy");
            assert!(
                body["error"].as_str().unwrap().contains("Try again"),
                "{body}"
            );
        }
    }
    // A runner that refuses for want of the grant, or an old one, is not restoring.
    for reply in [json!({"refuse":"forbidden"}), json!({"job": null})] {
        let sock = runner(&server.state.dir, Some(reply));
        unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
        server.backup().await;
    }
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
}

#[test]
fn a_cancelled_delete_gives_the_slot_back() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let _guard = env_lock().lock().await;
        let server = serve();
        let name = server.backup().await;
        // Many files, so that the delete is still going when the request is dropped.
        let root = set(&server.state.dir, &name);
        fs::create_dir(root.join("files/many")).unwrap();
        for index in 0..20_000 {
            fs::write(root.join(format!("files/many/{index}")), b"").unwrap();
        }
        let path = format!("/api/system/backups/{name}");
        {
            let delete = server.owner("DELETE", &path);
            let renamed = async {
                while root.is_dir() {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            };
            tokio::select! {
                biased;
                () = renamed => {}
                _ = delete => panic!("the delete ended before it could be cancelled"),
            }
        }
        let started = Instant::now();
        loop {
            let (status, body) = server.owner("POST", "/api/system/backups").await;
            if status == 202 {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "{body}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(server.finished().await["state"], "succeeded");
    });
}

#[tokio::test]
async fn stale_scratch_is_removed_before_the_space_is_estimated() {
    let _guard = env_lock().lock().await;
    let server = serve();
    server.backup().await;
    let stale = server.state.dir.join("backups/.scratch-left");
    fs::create_dir(&stale).unwrap();
    // A sparse file larger than any disk, so the request is refused for want of space.
    let huge = fs::File::create(server.state.dir.join("files/huge")).unwrap();
    huge.set_len(1 << 43).unwrap();
    let (status, body) = server.owner("POST", "/api/system/backups").await;
    assert_eq!(
        (status.as_u16(), body["code"].as_str()),
        (507, Some("no_space"))
    );
    assert!(!stale.exists());
}

#[tokio::test]
async fn a_backup_from_before_the_owner_setup_is_not_restored_in_the_browser() {
    let _guard = env_lock().lock().await;
    let server = serve();
    // Such a set comes from the command line: nobody can sign in to make it.
    let database = db(&server.state.dir);
    database
        .execute_batch(
            "DELETE FROM FW_InstanceOwner;
             INSERT INTO FW_PendingSetup(id, email, setup_failures) VALUES(1,'owner@example.test',0);",
        )
        .unwrap();
    let name = make(&server.state.dir).unwrap();
    database
        .execute_batch(
            "DELETE FROM FW_PendingSetup;
             INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);",
        )
        .unwrap();
    let (status, body) = server
        .owner("GET", &format!("/api/system/backups/{name}/preview"))
        .await;
    assert_eq!(status, 200, "{body}");
    let warnings = body["warnings"].as_array().unwrap();
    assert!(warnings.contains(&json!("owner_setup_pending")), "{body}");
    let sock = runner(
        &server.state.dir,
        Some(json!({"features":["restore"],"job":null})),
    );
    unsafe { std::env::set_var("FORMALYS_UPDATE_SOCKET", &sock) };
    let (status, body) = server.restore(&name).await;
    unsafe { std::env::remove_var("FORMALYS_UPDATE_SOCKET") };
    assert_eq!(
        (status.as_u16(), body["code"].as_str()),
        (409, Some("owner_setup_pending"))
    );
}
