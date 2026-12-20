//! Operator-stored SSO account links. Nothing here reads links for sign-in.
use super::{
    Context,
    db::{self, Error, Result},
    operator, sso_preflight,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const REPORT_FORMAT: &str = "formalys.sso-link-report.v1";
const LIST_FORMAT: &str = "formalys.sso-link-list.v1";
const STORED: &str = "Links stored. SSO login is not enabled in this release.";
const NOT_STORED: &str = "No links were stored. Fix the failed rows and run sso-preflight again.";

fn fingerprint(issuer: &str, subject: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(issuer.as_bytes());
    hash.update([0]);
    hash.update(subject.as_bytes());
    hash.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// All or nothing: the whole plan is evaluated and written in one IMMEDIATE transaction.
pub(super) fn apply(
    db: &mut Connection,
    c: &Context,
    mappings: &[sso_preflight::MappingRow],
) -> Result<(bool, Value)> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (mut rows, issue_counts, failed) =
        sso_preflight::rows_report(sso_preflight::check(&tx, mappings)?);
    let ok = failed == 0;
    let (mut linked, mut unchanged) = (0, 0);
    if ok {
        for (row, entry) in mappings.iter().zip(rows.iter_mut()) {
            let stored: Option<(String, String)> = tx
                .query_row(
                    "SELECT app,role FROM sso_links WHERE user=? AND issuer=? AND subject=?",
                    [&row.user, &row.issuer, &row.subject],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match stored {
                Some((app, role)) if app == row.app && role == row.expected_role => {
                    unchanged += 1;
                    entry["status"] = json!("unchanged");
                    continue;
                }
                // Same identity with a stale snapshot: refresh it in place.
                Some(_) => {
                    tx.execute(
                        "UPDATE sso_links SET app=?,role=?,at=unixepoch() WHERE user=?",
                        [&row.app, &row.expected_role, &row.user],
                    )?;
                }
                _ => {
                    tx.execute(
                        "INSERT INTO sso_links(user,issuer,subject,app,role) VALUES(?,?,?,?,?)",
                        [
                            &row.user,
                            &row.issuer,
                            &row.subject,
                            &row.app,
                            &row.expected_role,
                        ],
                    )?;
                }
            }
            let revision = db::load(&tx, &row.app)?.revision;
            operator::audit(&tx, &row.app, "sso.link", revision, &row.user)?;
            linked += 1;
            entry["status"] = json!("linked");
        }
        tx.commit()?;
    }
    let report = json!({
        "ok": ok,
        "format": REPORT_FORMAT,
        "read_only": false,
        "instance": c.instance,
        "env": c.env,
        "rows_total": mappings.len(),
        "counts": { "linked": linked, "unchanged": unchanged, "failed": failed },
        "issue_counts": issue_counts,
        "rows": rows,
        "next_step": if ok { STORED } else { NOT_STORED },
    });
    Ok((ok, report))
}

pub(super) fn list(db: &Connection) -> Result<Value> {
    let mut stmt =
        db.prepare("SELECT user,app,role,at,issuer,subject FROM sso_links ORDER BY user")?;
    let links = stmt
        .query_map([], |r| {
            let (issuer, subject): (String, String) = (r.get(4)?, r.get(5)?);
            Ok(json!({
                "user": r.get::<_, String>(0)?,
                "app": r.get::<_, String>(1)?,
                "role": r.get::<_, String>(2)?,
                "at": r.get::<_, i64>(3)?,
                "fingerprint": fingerprint(&issuer, &subject),
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"format": LIST_FORMAT, "links": links}))
}

pub(super) fn revoke(db: &mut Connection, user: &str) -> Result<Value> {
    if formalys::validate_identifier(user).is_err() {
        return Err(Error(400, "invalid user"));
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let app: String = tx
        .query_row("SELECT app FROM sso_links WHERE user=?", [user], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or(Error(404, "no sso link for this user"))?;
    tx.execute("DELETE FROM sso_links WHERE user=?", params![user])?;
    let revision = db::load(&tx, &app)?.revision;
    operator::audit(&tx, &app, "sso.unlink", revision, user)?;
    tx.commit()?;
    Ok(json!({"ok": true, "user": user, "revoked": true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::{db, sso_preflight};

    const ISSUER: &str = "https://idp-secret.test/realm";

    struct Guard(std::path::PathBuf);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn setup() -> (Connection, Context, Guard) {
        let c = Context {
            instance: "demo".into(),
            env: "DEV".into(),
            origin: "https://demo.test:8443".into(),
        };
        let path = std::env::temp_dir().join(format!(
            "formalys-links-{}-{:x}.db",
            std::process::id(),
            rand_id()
        ));
        let mut conn = db::open(&path, &c, true).unwrap();
        for (user, role) in [
            ("alice", "designer"),
            ("bob", "viewer"),
            ("carol", "viewer"),
        ] {
            db::issue(&mut conn, &c, user, role, "inventory").unwrap();
        }
        (conn, c, Guard(path))
    }

    fn rand_id() -> u64 {
        let mut b = [0u8; 8];
        getrandom::fill(&mut b).unwrap();
        u64::from_le_bytes(b)
    }

    fn row(subject: &str, user: &str, role: &str) -> Value {
        json!({"issuer": ISSUER, "subject": subject, "user": user,
            "app": "inventory", "expected_role": role})
    }

    fn plan(rows: &[Value]) -> Vec<u8> {
        json!({"format": "formalys.sso-mapping-plan.v1", "mappings": rows})
            .to_string()
            .into_bytes()
    }

    fn apply_plan(db: &mut Connection, c: &Context, bytes: &[u8]) -> Result<(bool, Value)> {
        apply(db, c, &sso_preflight::parse_plan(bytes)?)
    }

    fn count(db: &Connection, sql: &str) -> i64 {
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn codes(report: &Value, i: usize) -> Vec<String> {
        report["rows"][i]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["code"].as_str().unwrap().into())
            .collect()
    }

    #[test]
    fn apply_links_is_idempotent_and_redacted() {
        let (mut db, c, _guard) = setup();
        let p = plan(&[row("s1", "alice", "designer"), row("s2", "bob", "viewer")]);
        let (ok, report) = apply_plan(&mut db, &c, &p).unwrap();
        assert!(ok);
        assert_eq!(report["format"], REPORT_FORMAT);
        assert_eq!(report["read_only"], false);
        assert_eq!(
            report["counts"],
            json!({"linked": 2, "unchanged": 0, "failed": 0})
        );
        assert_eq!(report["next_step"], STORED);
        assert_eq!(count(&db, "SELECT count(*) FROM sso_links"), 2);
        assert_eq!(
            count(&db, "SELECT count(*) FROM events WHERE action='sso.link'"),
            2
        );
        let events: i64 = count(
            &db,
            "SELECT count(*) FROM events WHERE user='@operator' AND target IN ('alice','bob')",
        );
        assert_eq!(events, 2);
        let (ok, again) = apply_plan(&mut db, &c, &p).unwrap();
        assert!(ok);
        assert_eq!(
            again["counts"],
            json!({"linked": 0, "unchanged": 2, "failed": 0})
        );
        assert_eq!(again["rows"][0]["status"], "unchanged");
        assert_eq!(
            count(&db, "SELECT count(*) FROM events WHERE action='sso.link'"),
            2
        );
        let text = format!("{report}{again}{}", list(&db).unwrap());
        for secret in [ISSUER, "idp-secret", "s1", "s2"] {
            assert!(!text.contains(secret), "{secret}");
        }
        let hits = count(
            &db,
            "SELECT count(*) FROM events WHERE target LIKE '%idp-secret%' OR user LIKE '%idp%' OR action LIKE '%idp%'",
        );
        assert_eq!(hits, 0);
        let role: String = db
            .query_row("SELECT role FROM sso_links WHERE user='alice'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(role, "designer");
    }

    #[test]
    fn one_failing_row_rolls_everything_back() {
        let (mut db, c, _guard) = setup();
        let p = plan(&[row("s1", "alice", "designer"), row("s2", "bob", "editor")]);
        let (ok, report) = apply_plan(&mut db, &c, &p).unwrap();
        assert!(!ok);
        assert_eq!(
            report["counts"],
            json!({"linked": 0, "unchanged": 0, "failed": 1})
        );
        assert_eq!(report["rows"][0]["status"], "ready");
        assert_eq!(report["rows"][1]["status"], "failed");
        assert_eq!(report["next_step"], NOT_STORED);
        assert_eq!(count(&db, "SELECT count(*) FROM sso_links"), 0);
        assert_eq!(
            count(&db, "SELECT count(*) FROM events WHERE action LIKE 'sso.%'"),
            0
        );
    }

    #[test]
    fn link_conflicts_report_new_codes_in_apply_and_preflight() {
        let (mut db, c, _guard) = setup();
        apply_plan(&mut db, &c, &plan(&[row("s1", "alice", "designer")])).unwrap();
        let p = plan(&[
            row("s1", "bob", "viewer"),
            row("other", "alice", "designer"),
        ]);
        let (ok, report) = apply_plan(&mut db, &c, &p).unwrap();
        assert!(!ok);
        assert_eq!(codes(&report, 0), ["identity_linked_elsewhere"]);
        assert_eq!(codes(&report, 1), ["user_already_linked"]);
        assert_eq!(report["issue_counts"]["user_already_linked"], 1);
        let (ok, pre) = sso_preflight::evaluate(&mut db, &c, &p).unwrap();
        assert!(!ok);
        assert_eq!(codes(&pre, 0), ["identity_linked_elsewhere"]);
        assert_eq!(codes(&pre, 1), ["user_already_linked"]);
        assert_eq!(count(&db, "SELECT count(*) FROM sso_links"), 1);
    }

    #[test]
    fn preflight_on_schema_9_skips_link_checks() {
        let (mut db, c, _guard) = setup();
        db.execute_batch("DROP TABLE sso_links; PRAGMA user_version=9;")
            .unwrap();
        let (ok, report) =
            sso_preflight::evaluate(&mut db, &c, &plan(&[row("s1", "alice", "designer")])).unwrap();
        assert!(ok, "{report}");
    }

    #[test]
    fn revoke_and_list() {
        let (mut db, c, _guard) = setup();
        assert_eq!(revoke(&mut db, "alice").unwrap_err().0, 404);
        assert_eq!(revoke(&mut db, "Bad User").unwrap_err().0, 400);
        apply_plan(
            &mut db,
            &c,
            &plan(&[row("s2", "bob", "viewer"), row("s1", "alice", "designer")]),
        )
        .unwrap();
        let listed = list(&db).unwrap();
        assert_eq!(listed["format"], LIST_FORMAT);
        let links = listed["links"].as_array().unwrap();
        assert_eq!(links[0]["user"], "alice");
        assert_eq!(links[1]["user"], "bob");
        assert_eq!(links[0]["fingerprint"].as_str().unwrap().len(), 16);
        assert_ne!(links[0]["fingerprint"], links[1]["fingerprint"]);
        assert_eq!(
            revoke(&mut db, "alice").unwrap(),
            json!({"ok": true, "user": "alice", "revoked": true})
        );
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM events WHERE action='sso.unlink' AND target='alice' AND app='inventory'"
            ),
            1
        );
        assert_eq!(revoke(&mut db, "alice").unwrap_err().0, 404);
        assert_eq!(list(&db).unwrap()["links"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn reissue_removes_only_stale_links() {
        let (mut db, c, _guard) = setup();
        apply_plan(
            &mut db,
            &c,
            &plan(&[row("s1", "alice", "designer"), row("s2", "bob", "viewer")]),
        )
        .unwrap();
        db::issue(&mut db, &c, "bob", "viewer", "inventory").unwrap();
        assert_eq!(
            count(&db, "SELECT count(*) FROM sso_links WHERE user='bob'"),
            1
        );
        assert_eq!(
            count(&db, "SELECT count(*) FROM events WHERE action='sso.unlink'"),
            0
        );
        db::issue(&mut db, &c, "alice", "viewer", "inventory").unwrap();
        assert_eq!(
            count(&db, "SELECT count(*) FROM sso_links WHERE user='alice'"),
            0
        );
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM events WHERE action='sso.unlink' AND target='alice'"
            ),
            1
        );
        db::issue(&mut db, &c, "bob", "app-admin", "inventory").unwrap();
        assert_eq!(count(&db, "SELECT count(*) FROM sso_links"), 0);
        assert_eq!(
            count(&db, "SELECT count(*) FROM events WHERE action='sso.unlink'"),
            2
        );
    }

    #[test]
    fn reissue_to_another_app_removes_link() {
        let (mut db, c, _guard) = setup();
        apply_plan(&mut db, &c, &plan(&[row("s2", "bob", "viewer")])).unwrap();
        db::issue(&mut db, &c, "bob", "designer", "orders").unwrap();
        assert_eq!(count(&db, "SELECT count(*) FROM sso_links"), 0);
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM events WHERE action='sso.unlink' AND app='inventory'"
            ),
            1
        );
    }

    #[test]
    fn stale_snapshot_is_refreshed_not_unchanged() {
        let (mut db, c, _guard) = setup();
        apply_plan(&mut db, &c, &plan(&[row("s2", "bob", "viewer")])).unwrap();
        db.execute("UPDATE principals SET editor=1 WHERE user='bob'", [])
            .unwrap();
        let (ok, report) = apply_plan(&mut db, &c, &plan(&[row("s2", "bob", "editor")])).unwrap();
        assert!(ok);
        assert_eq!(
            report["counts"],
            json!({"linked": 1, "unchanged": 0, "failed": 0})
        );
        assert_eq!(report["rows"][0]["status"], "linked");
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM sso_links WHERE user='bob' AND role='editor'"
            ),
            1
        );
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM events WHERE action='sso.link' AND target='bob'"
            ),
            2
        );
        let (_, again) = apply_plan(&mut db, &c, &plan(&[row("s2", "bob", "editor")])).unwrap();
        assert_eq!(again["rows"][0]["status"], "unchanged");
    }

    #[test]
    fn audit_failure_rolls_back_every_link() {
        let (mut db, c, _guard) = setup();
        db.execute_batch(
            "CREATE TRIGGER no_audit BEFORE INSERT ON events WHEN NEW.action='sso.link'
            BEGIN SELECT RAISE(ABORT,'audit failed'); END;",
        )
        .unwrap();
        let p = plan(&[row("s1", "alice", "designer"), row("s2", "bob", "viewer")]);
        assert!(apply_plan(&mut db, &c, &p).is_err());
        assert_eq!(count(&db, "SELECT count(*) FROM sso_links"), 0);
        assert_eq!(
            count(&db, "SELECT count(*) FROM events WHERE action='sso.link'"),
            0
        );
    }

    #[test]
    fn editor_link_is_removed_when_reissued_as_viewer() {
        let (mut db, c, _guard) = setup();
        db.execute("UPDATE principals SET editor=1 WHERE user='bob'", [])
            .unwrap();
        apply_plan(&mut db, &c, &plan(&[row("s2", "bob", "editor")])).unwrap();
        db::issue(&mut db, &c, "bob", "viewer", "inventory").unwrap();
        assert_eq!(count(&db, "SELECT count(*) FROM sso_links"), 0);
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM events WHERE action='sso.unlink' AND target='bob' AND app='inventory'"
            ),
            1
        );
    }

    #[test]
    fn deleting_a_principal_cascades() {
        let (mut db, c, _guard) = setup();
        apply_plan(&mut db, &c, &plan(&[row("s2", "bob", "viewer")])).unwrap();
        db.execute("DELETE FROM principals WHERE user='bob'", [])
            .unwrap();
        assert_eq!(count(&db, "SELECT count(*) FROM sso_links"), 0);
    }
}
