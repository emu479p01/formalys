use formalys::Store;
use rusqlite::Connection;
use std::{
    path::PathBuf,
    sync::{Arc, Barrier},
    thread,
};
const URL: &str = "https://demo.test";
const V1: &[u8] = include_bytes!("../examples/v1.json");
struct Sandbox(PathBuf);
impl Sandbox {
    fn new(label: &str) -> (Self, Store) {
        let dir = std::env::temp_dir().join(format!("formalys-{label}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let env = Self(dir.join("state.db"));
        let mut store = Store::open(&env.0, "demo", URL, true).unwrap();
        store
            .execute("operator", "create", "inventory", &["alice".into()], None)
            .unwrap();
        (env, store)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}
#[test]
fn audit_failure_reverts_grant() {
    let (env, mut store) = Sandbox::new("atomic");
    let fault = Connection::open(&env.0).unwrap();
    fault.execute_batch("CREATE TRIGGER abort_log BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'simulated failure'); END;").unwrap();
    assert!(
        store
            .execute("alice", "grant", "inventory", &["bob".into()], None)
            .is_err()
    );
    fault.execute_batch("DROP TRIGGER abort_log;").unwrap();
    assert!(
        store
            .execute("bob", "access", "inventory", &[], None)
            .is_err()
    );
}
#[test]
fn two_applies_of_the_same_preview_have_one_winner() {
    let (env, mut store) = Sandbox::new("race");
    let token = store
        .execute("deployer", "preview", "inventory", &["v1".into()], Some(V1))
        .unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let workers = [0, 1].map(|_| {
        let path = env.0.clone();
        let start = barrier.clone();
        let t = token.clone();
        thread::spawn(move || {
            let mut worker = Store::open(&path, "demo", URL, false).unwrap();
            start.wait();
            worker.execute(
                "deployer",
                "apply",
                "inventory",
                &["v1".into(), t],
                Some(V1),
            )
        })
    });
    let results = workers.map(|w| w.join().unwrap());
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let audit = store
        .execute("auditor", "audit", "inventory", &[], None)
        .unwrap();
    assert_eq!(
        audit
            .lines()
            .filter(|l| l.contains("\"action\":\"apply\""))
            .count(),
        2
    );
    assert!(!audit.contains(&token));
}
#[test]
fn only_project_admin_can_grant_and_instances_are_isolated() {
    let (env, mut store) = Sandbox::new("scope");
    for (instance, url, init) in [
        ("other", URL, false),
        ("demo", "https://other.test", false),
        ("demo", URL, true),
    ] {
        assert!(Store::open(&env.0, instance, url, init).is_err());
    }
    store
        .execute("operator", "create", "other", &["carol".into()], None)
        .unwrap();
    for (actor, app, user) in [
        ("alice", "other", "bob"),
        ("alice", "inventory", "alice"),
        ("alice", "inventory", "deployer"),
        ("operator", "inventory", "bob"),
    ] {
        assert!(
            store
                .execute(actor, "grant", app, &[user.into()], None)
                .is_err()
        );
    }
    store
        .execute("alice", "grant", "inventory", &["bob".into()], None)
        .unwrap();
    assert!(store.execute("bob", "access", "other", &[], None).is_err());
    assert!(
        store
            .execute("bob", "grant", "inventory", &["eve".into()], None)
            .is_err()
    );
}

#[test]
fn preview_is_scoped_to_database_and_exact_bytes() {
    let (_env, mut one) = Sandbox::new("one");
    let (_other, mut two) = Sandbox::new("two");
    let preview = one
        .execute(
            "deployer",
            "preview",
            "inventory",
            &["file".into()],
            Some(V1),
        )
        .unwrap();
    let args = ["file".into(), preview];
    assert!(
        two.execute("deployer", "apply", "inventory", &args, Some(V1))
            .is_err()
    );
    let mut changed = V1.to_vec();
    changed.push(b' ');
    assert!(
        one.execute("deployer", "apply", "inventory", &args, Some(&changed))
            .is_err()
    );
    one.execute("deployer", "apply", "inventory", &args, Some(V1))
        .unwrap();
}

#[test]
fn unsupported_packages_do_not_enter_history_or_audit_payloads() {
    let (env, mut store) = Sandbox::new("invalid");
    for body in [
        r#"{"schema":1,"app":"inventory","version":1,"title":"private","secret":"private"}"#,
        r#"{"schema":2,"app":"inventory","version":1,"title":"private"}"#,
        r#"{"schema":1,"app":"inventory","version":1,"version":2,"title":"private"}"#,
        r#"{"schema":1,"app":"different","version":1,"title":"private"}"#,
    ] {
        assert!(
            store
                .execute(
                    "deployer",
                    "preview",
                    "inventory",
                    &["private.json".into()],
                    Some(body.as_bytes())
                )
                .is_err()
        );
    }
    let events = store
        .execute("auditor", "audit", "inventory", &[], None)
        .unwrap();
    assert!(!events.contains("private"));
    assert_eq!(events.lines().count(), 5);
    let db = Connection::open(&env.0).unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM history", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}
