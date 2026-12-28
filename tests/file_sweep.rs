//! The background sweep that frees the disk space of files nothing uses any more.
use formalys::access::Environment;
use formalys::data::files;
use formalys::http::routes::sweep_files;
use formalys::http::state::{AppState, InstanceInfo};
use formalys::schema;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const ORIGIN: &str = "https://forms.example.test";
const DAY: i64 = 86_400;

struct Harness {
    dir: PathBuf,
    state: AppState,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn harness() -> Harness {
    let dir =
        std::env::temp_dir().join(format!("formalys-sweep-{:032x}", getrandom::u64().unwrap()));
    std::fs::create_dir(&dir).unwrap();
    let db = schema::initialize(
        &dir.join("web.db"),
        schema::Instance {
            name: "test",
            environment: "DEV",
            origin: ORIGIN,
        },
        |_| Ok(()),
    )
    .unwrap();
    let state = AppState::new(
        InstanceInfo {
            name: "test".into(),
            environment: Environment::Dev,
            origin: ORIGIN.into(),
            state_dir: dir.clone(),
        },
        db,
    );
    Harness { dir, state }
}

impl Harness {
    fn db(&self) -> Connection {
        Connection::open(self.dir.join("web.db")).unwrap()
    }

    fn sql(&self, sql: &str) {
        self.db().execute_batch(sql).unwrap();
    }

    fn count(&self, sql: &str) -> i64 {
        self.db().query_row(sql, [], |row| row.get(0)).unwrap()
    }

    /// Writes a file under the state directory, `age_days` old.
    fn file(&self, relative: &str, age_days: i64) -> PathBuf {
        let path = self.dir.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"12345").unwrap();
        age(&path, age_days);
        path
    }

    /// A stored attachment file with its blob row.
    fn blob(&self, sha: &str, age_days: i64) -> PathBuf {
        self.sql(&format!(
            "INSERT OR IGNORE INTO FW_Blob(sha256, bytes) VALUES('{sha}', 5)"
        ));
        self.file(&blob_name("files", sha), age_days)
    }

    fn retire(&self, sha: &str, days_ago: i64) {
        self.sql(&format!(
            "INSERT OR REPLACE INTO FW_BlobRetired(sha256, retiredAt) VALUES('{sha}', {})",
            files::now_secs() - days_ago * DAY
        ));
    }

    async fn sweep(&self) -> (usize, u64) {
        let freed = sweep_files(&self.state, files::now_secs())
            .await
            .expect("the sweep ran");
        (freed.files, freed.bytes)
    }
}

fn age(path: &Path, days: i64) {
    let time = SystemTime::now() - Duration::from_secs((days * DAY) as u64);
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn sha(digit: char) -> String {
    std::iter::repeat_n(digit, 64).collect()
}

fn id(digit: char) -> String {
    std::iter::repeat_n(digit, 32).collect()
}

fn blob_name(root: &str, sha: &str) -> String {
    format!("{root}/{}/{sha}", &sha[0..2])
}

fn attach(h: &Harness, attachment: &str, sha: &str) {
    h.sql(&format!(
        "INSERT INTO FW_Attachment(attachmentId, parentTable, parentId, kind, name, sha256, originalName, mimeType, bytes, createdBy)
         VALUES('{attachment}', 'Order', 1, 'file', 'a.txt', '{sha}', 'a.txt', 'text/plain', 5, 'owner@example.test')"
    ));
}

#[tokio::test]
async fn a_retired_file_goes_only_after_retention_and_only_when_nothing_uses_it() {
    let h = harness();
    let (young, old, used, archived) = (sha('a'), sha('b'), sha('c'), sha('d'));
    let young_path = h.blob(&young, 0);
    h.retire(&young, 29);
    let old_path = h.blob(&old, 40);
    h.retire(&old, 31);
    let used_path = h.blob(&used, 40);
    attach(&h, &id('1'), &used);
    h.retire(&used, 31);
    let archived_path = h.blob(&archived, 40);
    h.sql(&format!(
        "INSERT INTO FW_ArchiveBlobRef(archiveId, sha256) VALUES('{}', '{archived}')",
        id('2')
    ));
    h.retire(&archived, 31);

    assert_eq!(h.sweep().await, (1, 5));
    assert!(!old_path.exists());
    assert!(young_path.exists() && used_path.exists() && archived_path.exists());
    assert_eq!(h.count("SELECT count(*) FROM FW_BlobRetired"), 1);
    assert_eq!(h.count("SELECT count(*) FROM FW_Blob"), 3);
}

#[test]
fn a_failed_delete_is_retried_and_does_not_hold_back_others() {
    let h = harness();
    let (stuck, free) = (sha('a'), sha('b'));
    let db = h.db();
    let root = files::root(&h.dir);
    // A directory cannot be removed as a file.
    let stuck_path = h.dir.join(blob_name("files", &stuck));
    std::fs::create_dir_all(&stuck_path).unwrap();
    h.sql(&format!(
        "INSERT INTO FW_Blob(sha256, bytes) VALUES('{stuck}', 5);
         INSERT INTO FW_BlobRetired(sha256, retiredAt) VALUES('{stuck}', 1);"
    ));
    let free_path = h.blob(&free, 40);
    h.sql(&format!(
        "INSERT INTO FW_BlobRetired(sha256, retiredAt) VALUES('{free}', 2)"
    ));

    let mut freed = 0;
    loop {
        let batch = files::collect_retired(&db, &root, 10, 1, &Default::default()).unwrap();
        freed += batch.removed;
        if batch.seen == 0 {
            break;
        }
    }
    assert_eq!(freed, 1);
    assert!(!free_path.exists());
    assert_eq!(h.count("SELECT count(*) FROM FW_BlobRetired"), 1);
    assert_eq!(h.count("SELECT count(*) FROM FW_Blob"), 1);

    std::fs::remove_dir(&stuck_path).unwrap();
    std::fs::write(&stuck_path, b"12345").unwrap();
    let batch = files::collect_retired(&db, &root, 10 + DAY, 1, &Default::default()).unwrap();
    assert_eq!((batch.removed, batch.bytes), (1, 5));
    assert!(!stuck_path.exists());
    assert_eq!(h.count("SELECT count(*) FROM FW_Blob"), 0);
}

#[test]
fn a_file_that_is_already_gone_counts_as_deleted() {
    let h = harness();
    let gone = sha('a');
    h.sql(&format!(
        "INSERT INTO FW_Blob(sha256, bytes) VALUES('{gone}', 5);
         INSERT INTO FW_BlobRetired(sha256, retiredAt) VALUES('{gone}', 1);"
    ));
    files::collect_retired(&h.db(), &files::root(&h.dir), 10, 10, &Default::default()).unwrap();
    assert_eq!(h.count("SELECT count(*) FROM FW_BlobRetired"), 0);
    assert_eq!(h.count("SELECT count(*) FROM FW_Blob"), 0);
}

#[test]
fn a_failed_query_counts_as_in_use() {
    for table in ["FW_Attachment", "FW_ArchiveBlobRef"] {
        let h = harness();
        h.sql(&format!("DROP TABLE {table}"));
        assert!(files::blob_referenced(&h.db(), &sha('a')), "{table}");
    }
}

#[tokio::test]
async fn an_attachment_added_again_keeps_its_file() {
    let h = harness();
    let again = sha('a');
    let path = h.blob(&again, 40);
    h.retire(&again, 31);
    let tmp = h.file("files/tmp/staged", 0);
    files::adopt_file(&h.db(), &files::root(&h.dir), &tmp, &again, 5).unwrap();
    attach(&h, &id('1'), &again);
    assert_eq!(h.sweep().await, (0, 0));
    assert!(path.exists());
}

#[tokio::test]
async fn old_files_that_no_row_names_are_removed() {
    let h = harness();
    let stray = sha('e');
    let upload = format!("files/tmp/{}.upload", id('1'));
    let old: Vec<PathBuf> = [
        blob_name("files", &stray),
        upload,
        format!("files/tmp/{}", id('2')),
        blob_name("archive/blobs", &stray),
        format!("{}.tmp", blob_name("archive/blobs", &sha('f'))),
        format!("archive/documents/Orders/{}.json", id('3')),
        format!("archive/documents/Orders/{}.tmp", id('4')),
        format!("jobs/{}.json", id('5')),
        format!("jobs/{}-errors.csv", id('6')),
    ]
    .iter()
    .map(|name| h.file(name, 31))
    .collect();
    let young: Vec<PathBuf> = [
        blob_name("files", &sha('9')),
        format!("jobs/{}.json", id('7')),
        format!("archive/documents/Orders/{}.json", id('8')),
    ]
    .iter()
    .map(|name| h.file(name, 29))
    .collect();

    assert_eq!(h.sweep().await, (old.len(), 5 * old.len() as u64));
    assert!(old.iter().all(|path| !path.exists()));
    assert!(young.iter().all(|path| path.exists()));
}

#[tokio::test]
async fn old_files_that_a_row_names_stay() {
    let h = harness();
    let (live, archived, retired) = (sha('a'), sha('b'), sha('c'));
    let mut kept = vec![h.blob(&live, 90), h.blob(&retired, 90)];
    attach(&h, &id('1'), &live);
    h.retire(&retired, 1);
    let document = format!("documents/Orders/{}.json", id('2'));
    h.sql(&format!(
        "INSERT INTO FW_Blob(sha256, bytes) VALUES('{archived}', 5);
         INSERT INTO FW_ArchiveBlobRef(archiveId, sha256) VALUES('{}', '{archived}');
         INSERT INTO FW_ArchiveDocument(archiveId, entityName, businessKey, payloadPath, checksum, bytes, createdAt, createdBy)
         VALUES('{}', 'Orders', '{{}}', '{document}', '{archived}', 5, 1, 'owner@example.test');
         INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy, inputPath)
         VALUES('{}', 'entity-import', 'Orders', 'staged', 'o', 'x');
         INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy, resultPath)
         VALUES('{}', 'entity-import', 'Orders', 'completed', 'o', 'x');",
        id('2'),
        id('2'),
        id('3'),
        id('4'),
    ));
    kept.push(h.file(&blob_name("archive/blobs", &archived), 90));
    kept.push(h.file(&format!("archive/{document}"), 90));
    kept.push(h.file(&format!("jobs/{}.json", id('3')), 90));
    kept.push(h.file(&format!("jobs/{}-errors.csv", id('4')), 90));

    assert_eq!(h.sweep().await, (0, 0));
    assert!(kept.iter().all(|path| path.exists()));
}

#[tokio::test]
async fn unknown_names_and_links_are_left_alone() {
    let h = harness();
    let stray = sha('e');
    let mut kept: Vec<PathBuf> = [
        "files/readme.txt".to_string(),
        format!("files/{stray}"),
        format!("files/aa/{stray}"),
        format!("files/ee/{stray}.bak"),
        format!("files/tmp/{}.other", id('1')),
        format!("archive/documents/{}.json", id('2')),
        "archive/documents/Orders/notes.json".to_string(),
        "jobs/notes.json".to_string(),
        format!("fonts/{stray}"),
        format!("other/ee/{stray}"),
    ]
    .iter()
    .map(|name| h.file(name, 90))
    .collect();
    // A link with a name the server writes, and a linked folder.
    let outside = h.file("outside/ee/target", 90);
    let link = h.dir.join(blob_name("files", &sha('7')));
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let held = h.file(&format!("outside/blobs/ee/{stray}"), 90);
    std::fs::create_dir_all(h.dir.join("archive")).unwrap();
    std::os::unix::fs::symlink(h.dir.join("outside/blobs"), h.dir.join("archive/blobs")).unwrap();
    kept.extend([outside, held, link]);

    assert_eq!(h.sweep().await, (0, 0));
    for path in &kept {
        assert!(std::fs::symlink_metadata(path).is_ok(), "{path:?}");
    }
}

#[tokio::test]
async fn a_failed_read_removes_no_stray_file() {
    for table in [
        "FW_Attachment",
        "FW_ArchiveBlobRef",
        "FW_ArchiveDocument",
        "FW_DataJob",
    ] {
        let h = harness();
        let stray = h.file(&blob_name("files", &sha('e')), 90);
        h.sql(&format!("DROP TABLE {table}"));
        assert!(
            sweep_files(&h.state, files::now_secs()).await.is_none(),
            "{table}"
        );
        assert!(stray.exists(), "{table}");
    }
}

#[tokio::test]
async fn files_that_a_rollback_needs_stay() {
    let h = harness();
    let (needed, free) = (sha('a'), sha('b'));
    let needed_path = h.blob(&needed, 90);
    attach(&h, &id('1'), &needed);
    let free_path = h.blob(&free, 90);
    // The database as the update to this version saved it.
    let saved = h.dir.join("backups/updates/t1");
    std::fs::create_dir_all(&saved).unwrap();
    h.sql(&format!(
        "VACUUM INTO '{}'",
        saved.join("web.db").to_str().unwrap()
    ));
    std::fs::write(
        saved.join("meta.json"),
        format!(
            "{{\"target\":\"{}\",\"created\":1}}",
            env!("CARGO_PKG_VERSION")
        ),
    )
    .unwrap();
    h.sql("DELETE FROM FW_Attachment");
    h.retire(&needed, 60);
    h.retire(&free, 60);

    assert_eq!(h.sweep().await.0, 1);
    assert!(needed_path.exists() && !free_path.exists());
    assert_eq!(h.count("SELECT count(*) FROM FW_BlobRetired"), 1);

    // One that cannot be read deletes nothing.
    let other_path = h.blob(&sha('c'), 90);
    h.retire(&sha('c'), 60);
    std::fs::write(saved.join("web.db"), b"not a database").unwrap();
    assert!(sweep_files(&h.state, files::now_secs()).await.is_none());
    assert!(other_path.exists());
}

#[test]
fn a_retired_file_behind_a_linked_folder_stays() {
    let h = harness();
    let retired = sha('a');
    let outside = h.dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join(&retired), b"12345").unwrap();
    let link = h.dir.join(blob_name("files", &retired));
    let link = link.parent().unwrap();
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, link).unwrap();
    h.sql(&format!(
        "INSERT INTO FW_Blob(sha256, bytes) VALUES('{retired}', 5);
         INSERT INTO FW_BlobRetired(sha256, retiredAt) VALUES('{retired}', 1);"
    ));
    let batch =
        files::collect_retired(&h.db(), &files::root(&h.dir), 10, 10, &Default::default()).unwrap();
    assert_eq!(batch.removed, 0);
    assert!(outside.join(&retired).exists());

    // Nor when the whole store is a link.
    let store = files::root(&h.dir);
    std::fs::remove_file(link).unwrap();
    std::fs::remove_dir(&store).unwrap();
    let moved = h.dir.join("moved");
    let file = moved.join(&retired[..2]).join(&retired);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"12345").unwrap();
    std::os::unix::fs::symlink(&moved, &store).unwrap();
    h.sql("UPDATE FW_BlobRetired SET retiredAt=1");
    let batch = files::collect_retired(&h.db(), &store, 10, 10, &Default::default()).unwrap();
    assert_eq!(batch.removed, 0);
    assert!(file.exists());
}
