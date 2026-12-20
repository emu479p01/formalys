//! Offline, read-only SSO mapping-plan preflight. Never writes, migrates, or echoes input.
use super::{
    Context,
    db::{Error, Result},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    io::Read,
};

pub(super) const MAX_PLAN_BYTES: usize = 256 * 1024;
pub(super) const MAX_MAPPINGS: usize = 1000;
const PLAN_FORMAT: &str = "formalys.sso-mapping-plan.v1";
const REPORT_FORMAT: &str = "formalys.sso-preflight-report.v1";
const NEXT_STEP: &str = "Read only. Preflight only checks existing accounts; no SSO login, linking or database changes were performed.";
const INVALID_PLAN: Error = Error(400, "invalid mapping plan");

const INVALID_ISSUER: (&str, &str) = (
    "invalid_issuer",
    "issuer must be a valid https URL of 1..=256 printable ASCII characters without query, fragment or userinfo",
);
const INVALID_SUBJECT: (&str, &str) = (
    "invalid_subject",
    "subject must be an opaque non-empty string of 1..=256 characters without control characters or outer whitespace",
);
const INVALID_USER: (&str, &str) = ("invalid_user", "user must be a valid Formalys identifier");
const INVALID_APP: (&str, &str) = ("invalid_app", "app must be a valid Formalys app identifier");
const INVALID_EXPECTED_ROLE: (&str, &str) = (
    "invalid_expected_role",
    "expected_role must be designer, viewer, editor or app-admin",
);
const DUPLICATE_IDENTITY: (&str, &str) = (
    "duplicate_identity",
    "duplicate issuer and subject pair in mapping plan",
);
const DUPLICATE_TARGET: (&str, &str) =
    ("duplicate_target", "duplicate target user in mapping plan");
const UNKNOWN_APP: (&str, &str) = (
    "unknown_app",
    "expected app does not exist in this database",
);
const UNKNOWN_USER: (&str, &str) = (
    "unknown_user",
    "target user does not exist in this database",
);
const APP_MISMATCH: (&str, &str) = (
    "app_mismatch",
    "existing account is bound to a different app",
);
const IDENTITY_LINKED_ELSEWHERE: (&str, &str) = (
    "identity_linked_elsewhere",
    "issuer and subject are already linked to another account",
);
const USER_ALREADY_LINKED: (&str, &str) = (
    "user_already_linked",
    "target account is already linked to a different identity",
);
const ROLE_MISMATCH: (&str, &str) = (
    "role_mismatch",
    "existing account role does not match expected_role",
);

pub(super) fn read_bounded<R: Read>(reader: R) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_PLAN_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error(400, "could not read mapping plan"))?;
    if bytes.len() > MAX_PLAN_BYTES {
        return Err(Error(413, "mapping plan exceeds 256 KiB limit"));
    }
    if bytes.is_empty() {
        return Err(Error(400, "empty mapping plan"));
    }
    Ok(bytes)
}

pub(super) struct MappingRow {
    pub(super) issuer: String,
    pub(super) subject: String,
    pub(super) user: String,
    pub(super) app: String,
    pub(super) expected_role: String,
}

struct MappingPlan {
    mappings: Vec<MappingRow>,
}

impl<'de> Deserialize<'de> for MappingRow {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct RowVisitor;
        impl<'de> Visitor<'de> for RowVisitor {
            type Value = MappingRow;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a mapping row object")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut issuer = None;
                let mut subject = None;
                let mut user = None;
                let mut app = None;
                let mut expected_role = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "issuer" => {
                            if issuer.is_some() {
                                return Err(de::Error::duplicate_field("issuer"));
                            }
                            issuer = Some(map.next_value::<String>()?);
                        }
                        "subject" => {
                            if subject.is_some() {
                                return Err(de::Error::duplicate_field("subject"));
                            }
                            subject = Some(map.next_value::<String>()?);
                        }
                        "user" => {
                            if user.is_some() {
                                return Err(de::Error::duplicate_field("user"));
                            }
                            user = Some(map.next_value::<String>()?);
                        }
                        "app" => {
                            if app.is_some() {
                                return Err(de::Error::duplicate_field("app"));
                            }
                            app = Some(map.next_value::<String>()?);
                        }
                        "expected_role" => {
                            if expected_role.is_some() {
                                return Err(de::Error::duplicate_field("expected_role"));
                            }
                            expected_role = Some(map.next_value::<String>()?);
                        }
                        _ => {
                            return Err(de::Error::unknown_field(
                                "field",
                                &["issuer", "subject", "user", "app", "expected_role"],
                            ));
                        }
                    }
                }
                Ok(MappingRow {
                    issuer: issuer.ok_or_else(|| de::Error::missing_field("issuer"))?,
                    subject: subject.ok_or_else(|| de::Error::missing_field("subject"))?,
                    user: user.ok_or_else(|| de::Error::missing_field("user"))?,
                    app: app.ok_or_else(|| de::Error::missing_field("app"))?,
                    expected_role: expected_role
                        .ok_or_else(|| de::Error::missing_field("expected_role"))?,
                })
            }
        }
        deserializer.deserialize_map(RowVisitor)
    }
}

impl<'de> Deserialize<'de> for MappingPlan {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct PlanVisitor;
        impl<'de> Visitor<'de> for PlanVisitor {
            type Value = MappingPlan;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a mapping plan object")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut format = None;
                let mut mappings = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "format" => {
                            if format.is_some() {
                                return Err(de::Error::duplicate_field("format"));
                            }
                            format = Some(map.next_value::<String>()?);
                        }
                        "mappings" => {
                            if mappings.is_some() {
                                return Err(de::Error::duplicate_field("mappings"));
                            }
                            mappings = Some(map.next_value::<Mappings>()?);
                        }
                        _ => {
                            return Err(de::Error::unknown_field("field", &["format", "mappings"]));
                        }
                    }
                }
                let format = format.ok_or_else(|| de::Error::missing_field("format"))?;
                if format != PLAN_FORMAT {
                    return Err(de::Error::custom("invalid mapping plan"));
                }
                Ok(MappingPlan {
                    mappings: mappings
                        .ok_or_else(|| de::Error::missing_field("mappings"))?
                        .0,
                })
            }
        }
        deserializer.deserialize_map(PlanVisitor)
    }
}

struct Mappings(Vec<MappingRow>);

impl<'de> Deserialize<'de> for Mappings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct MappingsVisitor;
        impl<'de> Visitor<'de> for MappingsVisitor {
            type Value = Mappings;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an array of mapping rows")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut rows = Vec::new();
                while let Some(row) = seq.next_element::<MappingRow>()? {
                    rows.push(row);
                }
                Ok(Mappings(rows))
            }
        }
        deserializer.deserialize_seq(MappingsVisitor)
    }
}

pub(super) fn parse_plan(bytes: &[u8]) -> Result<Vec<MappingRow>> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let plan = MappingPlan::deserialize(&mut deserializer).map_err(|_| INVALID_PLAN)?;
    deserializer.end().map_err(|_| INVALID_PLAN)?;
    if plan.mappings.is_empty() {
        return Err(Error(400, "mapping plan must contain at least one mapping"));
    }
    if plan.mappings.len() > MAX_MAPPINGS {
        return Err(Error(413, "mapping plan exceeds 1000 mappings limit"));
    }
    Ok(plan.mappings)
}

fn valid_issuer(issuer: &str) -> bool {
    if issuer.is_empty()
        || issuer.len() > 256
        || !issuer.bytes().all(|b| (0x21..=0x7e).contains(&b))
        || issuer
            .bytes()
            .any(|b| matches!(b, b'?' | b'#' | b'@' | b'\\'))
    {
        return false;
    }
    let Some(rest) = issuer.strip_prefix("https://") else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    let authority = rest.split_once('/').map(|(head, _)| head).unwrap_or(rest);
    if authority.is_empty() {
        return false;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host.is_empty()
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    {
        return false;
    }
    if let Some(port) = port {
        let Ok(n) = port.parse::<u16>() else {
            return false;
        };
        if n == 0 || n.to_string() != port {
            return false;
        }
    }
    true
}

fn valid_subject(subject: &str) -> bool {
    !subject.is_empty()
        && subject.len() <= 256
        && subject.trim() == subject
        && !subject.chars().any(char::is_control)
}

fn valid_user(user: &str) -> bool {
    formalys::validate_identifier(user).is_ok()
}

fn valid_app(app: &str) -> bool {
    app != "system" && formalys::validate_identifier(app).is_ok()
}

fn valid_expected_role(role: &str) -> bool {
    matches!(role, "designer" | "viewer" | "editor" | "app-admin")
}

pub(super) fn effective_role(role: &str, admin: bool, editor: bool) -> &'static str {
    if admin {
        "app-admin"
    } else if role == "designer" {
        "designer"
    } else if role == "viewer" && editor {
        "editor"
    } else {
        "viewer"
    }
}

fn issue(pair: (&'static str, &'static str)) -> Value {
    json!({"code": pair.0, "message": pair.1})
}

pub(super) type Issues = Vec<(&'static str, &'static str)>;

/// Evaluate every row inside the caller's transaction. Link checks run only on schema 10.
pub(super) fn check(tx: &Connection, mappings: &[MappingRow]) -> Result<Vec<Issues>> {
    let links = tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? >= 10;
    let mut identity_counts: HashMap<(&str, &str), usize> = HashMap::new();
    let mut user_counts: HashMap<&str, usize> = HashMap::new();
    for row in mappings {
        if valid_issuer(&row.issuer) && valid_subject(&row.subject) {
            *identity_counts
                .entry((row.issuer.as_str(), row.subject.as_str()))
                .or_insert(0) += 1;
        }
        if valid_user(&row.user) {
            *user_counts.entry(row.user.as_str()).or_insert(0) += 1;
        }
    }
    let mut all = Vec::with_capacity(mappings.len());
    for row in mappings {
        let issuer_ok = valid_issuer(&row.issuer);
        let subject_ok = valid_subject(&row.subject);
        let user_ok = valid_user(&row.user);
        let app_ok = valid_app(&row.app);
        let role_ok = valid_expected_role(&row.expected_role);
        let mut issues: Issues = Vec::new();
        if !issuer_ok {
            issues.push(INVALID_ISSUER);
        }
        if !subject_ok {
            issues.push(INVALID_SUBJECT);
        }
        if !user_ok {
            issues.push(INVALID_USER);
        }
        if !app_ok {
            issues.push(INVALID_APP);
        }
        if !role_ok {
            issues.push(INVALID_EXPECTED_ROLE);
        }
        if issuer_ok
            && subject_ok
            && identity_counts
                .get(&(row.issuer.as_str(), row.subject.as_str()))
                .copied()
                .unwrap_or(0)
                > 1
        {
            issues.push(DUPLICATE_IDENTITY);
        }
        if user_ok && user_counts.get(row.user.as_str()).copied().unwrap_or(0) > 1 {
            issues.push(DUPLICATE_TARGET);
        }
        if app_ok {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM forms WHERE app=?)",
                [&row.app],
                |r| r.get(0),
            )?;
            if !exists {
                issues.push(UNKNOWN_APP);
            }
        }
        let principal: Option<(String, String, bool, bool)> = if user_ok {
            tx.query_row(
                "SELECT role,app,app_admin,editor FROM principals WHERE user=?",
                [&row.user],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
        } else {
            None
        };
        if user_ok && principal.is_none() {
            issues.push(UNKNOWN_USER);
        }
        let mut app_mismatch = false;
        if let Some((_, principal_app, _, _)) = &principal
            && app_ok
            && principal_app != &row.app
        {
            issues.push(APP_MISMATCH);
            app_mismatch = true;
        }
        if let Some((role, principal_app, admin, editor)) = &principal
            && app_ok
            && principal_app == &row.app
            && role_ok
            && !app_mismatch
            && effective_role(role, *admin, *editor) != row.expected_role
        {
            issues.push(ROLE_MISMATCH);
        }
        if links {
            if issuer_ok
                && subject_ok
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sso_links WHERE issuer=? AND subject=? AND user<>?)",
                    [&row.issuer, &row.subject, &row.user],
                    |r| r.get::<_, bool>(0),
                )?
            {
                issues.push(IDENTITY_LINKED_ELSEWHERE);
            }
            if principal.is_some()
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sso_links WHERE user=? AND (issuer<>? OR subject<>?))",
                    [&row.user, &row.issuer, &row.subject],
                    |r| r.get::<_, bool>(0),
                )?
            {
                issues.push(USER_ALREADY_LINKED);
            }
        }
        all.push(issues);
    }
    Ok(all)
}

/// Rows, issue counts and failed total for a report.
pub(super) fn rows_report(all: Vec<Issues>) -> (Vec<Value>, BTreeMap<&'static str, usize>, usize) {
    let mut rows = Vec::with_capacity(all.len());
    let mut issue_counts = BTreeMap::new();
    let mut failed = 0;
    for (index, issues) in all.into_iter().enumerate() {
        for (code, _) in &issues {
            *issue_counts.entry(*code).or_insert(0) += 1;
        }
        let status = if issues.is_empty() {
            "ready"
        } else {
            failed += 1;
            "failed"
        };
        rows.push(json!({
            "row": index,
            "status": status,
            "issues": issues.into_iter().map(issue).collect::<Vec<_>>(),
        }));
    }
    (rows, issue_counts, failed)
}

pub(super) fn evaluate(db: &mut Connection, c: &Context, bytes: &[u8]) -> Result<(bool, Value)> {
    let mappings = parse_plan(bytes)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let (rows, issue_counts, failed) = rows_report(check(&tx, &mappings)?);
    let ready = mappings.len() - failed;
    let ok = failed == 0;
    let report = json!({
        "ok": ok,
        "format": REPORT_FORMAT,
        "read_only": true,
        "instance": c.instance,
        "env": c.env,
        "rows_total": mappings.len(),
        "counts": { "ready": ready, "failed": failed },
        "issue_counts": issue_counts,
        "rows": rows,
        "next_step": NEXT_STEP,
    });
    // Read-only snapshot: drop without commit so the connection stays unchanged.
    drop(tx);
    Ok((ok, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::db;
    use std::{
        fs,
        io::Cursor,
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
    };

    fn temp_db() -> PathBuf {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).unwrap();
        std::env::temp_dir().join(format!("formalys-sso-{:x}.db", u64::from_le_bytes(bytes)))
    }

    fn context(env: &str) -> Context {
        Context {
            instance: "demo".into(),
            env: env.into(),
            origin: "https://demo.test:8443".into(),
        }
    }

    fn setup(env: &str) -> (PathBuf, Connection, Context) {
        let path = temp_db();
        let c = context(env);
        let db = db::open(&path, &c, true).unwrap();
        (path, db, c)
    }

    fn cleanup(path: &Path) {
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(sidecar(path, "-wal"));
        let _ = fs::remove_file(sidecar(path, "-shm"));
        let _ = fs::remove_file(sidecar(path, "-journal"));
    }

    fn sidecar(path: &Path, suffix: &str) -> PathBuf {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        PathBuf::from(name)
    }

    fn plan(rows: &[Value]) -> Vec<u8> {
        json!({"format": PLAN_FORMAT, "mappings": rows})
            .to_string()
            .into_bytes()
    }

    fn row(issuer: &str, subject: &str, user: &str, app: &str, role: &str) -> Value {
        json!({
            "issuer": issuer,
            "subject": subject,
            "user": user,
            "app": app,
            "expected_role": role,
        })
    }

    fn codes(report: &Value, index: usize) -> Vec<String> {
        report["rows"][index]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|issue| issue["code"].as_str().unwrap().to_string())
            .collect()
    }

    fn events(db: &Connection) -> i64 {
        db.query_row("SELECT count(*) FROM events", [], |r| r.get(0))
            .unwrap()
    }

    fn redact_ok(text: &str, secrets: &[&str]) {
        for secret in secrets {
            assert!(
                !text.contains(secret),
                "preflight output leaked a redacted value"
            );
        }
    }

    fn seed_roles(db: &mut Connection, c: &Context) {
        db::issue(db, c, "alice", "designer", "inventory").unwrap();
        db::issue(db, c, "bob", "viewer", "inventory").unwrap();
        db::issue(db, c, "erin", "viewer", "inventory").unwrap();
        db.execute("UPDATE principals SET editor=1 WHERE user='erin'", [])
            .unwrap();
        db::issue(db, c, "boss", "app-admin", "inventory").unwrap();
        db::issue(db, c, "dana", "viewer", "inventory").unwrap();
        db::issue(db, c, "cara", "viewer", "inventory").unwrap();
        db::issue(db, c, "carl", "viewer", "inventory").unwrap();
        db::issue(db, c, "ida", "viewer", "inventory").unwrap();
        db::issue(db, c, "idb", "viewer", "inventory").unwrap();
        if c.env == "DEV" {
            db::issue(db, c, "owen", "designer", "orders").unwrap();
        }
    }

    #[test]
    fn read_bounded_rejects_empty_and_oversized_plans() {
        let empty = read_bounded(Cursor::new(Vec::<u8>::new())).unwrap_err();
        assert_eq!((empty.0, empty.1), (400, "empty mapping plan"));
        let exact = vec![b'x'; MAX_PLAN_BYTES];
        assert_eq!(
            read_bounded(Cursor::new(exact)).unwrap().len(),
            MAX_PLAN_BYTES
        );
        let over = vec![b'x'; MAX_PLAN_BYTES + 1];
        let err = read_bounded(Cursor::new(over)).unwrap_err();
        assert_eq!((err.0, err.1), (413, "mapping plan exceeds 256 KiB limit"));
    }

    #[test]
    fn parser_rejects_structure_errors_without_echoing_input() {
        let (path, mut db, c) = setup("DEV");
        seed_roles(&mut db, &c);
        let cases: &[(&[u8], u16, &str)] = &[
            (b"[]", 400, "invalid mapping plan"),
            (b"\"plan\"", 400, "invalid mapping plan"),
            (b"null", 400, "invalid mapping plan"),
            (
                br#"{"format":"formalys.sso-mapping-plan.v1","mappings":[]}"#,
                400,
                "mapping plan must contain at least one mapping",
            ),
            (
                br#"{"format":"other.plan","mappings":[{"issuer":"https://idp.test","subject":"s","user":"alice","app":"inventory","expected_role":"designer"}]}"#,
                400,
                "invalid mapping plan",
            ),
            (
                br#"{"format":"formalys.sso-mapping-plan.v1","format":"formalys.sso-mapping-plan.v1","mappings":[{"issuer":"https://idp.test","subject":"s","user":"alice","app":"inventory","expected_role":"designer"}]}"#,
                400,
                "invalid mapping plan",
            ),
            (
                br#"{"format":"formalys.sso-mapping-plan.v1","mappings":[{"issuer":"https://idp.test","subject":"s","user":"alice","app":"inventory","expected_role":"designer","issuer":"https://idp.test"}]}"#,
                400,
                "invalid mapping plan",
            ),
            (
                br#"{"format":"formalys.sso-mapping-plan.v1","mappings":[{"issuer":"https://idp.test","subject":"s","user":"alice","app":"inventory","expected_role":"designer"}],"token":"secret-token"}"#,
                400,
                "invalid mapping plan",
            ),
            (
                br#"{"format":"formalys.sso-mapping-plan.v1","mappings":[{"issuer":"https://idp.test","subject":"s","user":"alice","app":"inventory","expected_role":"designer","email":"alice@example.test"}]}"#,
                400,
                "invalid mapping plan",
            ),
            (
                br#"{"format":"formalys.sso-mapping-plan.v1","mappings":["row"]}"#,
                400,
                "invalid mapping plan",
            ),
            (
                br#"{"format":"formalys.sso-mapping-plan.v1","mappings":[{"issuer":1,"subject":"s","user":"alice","app":"inventory","expected_role":"designer"}]}"#,
                400,
                "invalid mapping plan",
            ),
            (
                br#"{"format":"formalys.sso-mapping-plan.v1","mappings":[{"issuer":"https://idp.test","subject":"s","user":"alice","app":"inventory"}]}"#,
                400,
                "invalid mapping plan",
            ),
            (
                br#"{"mappings":[{"issuer":"https://idp.test","subject":"s","user":"alice","app":"inventory","expected_role":"designer"}]}"#,
                400,
                "invalid mapping plan",
            ),
            (
                br#"{"format":"formalys.sso-mapping-plan.v1","mappings":[{"issuer":"https://idp.test","subject":"s","user":"alice","app":"inventory","expected_role":"designer"}]} trailing"#,
                400,
                "invalid mapping plan",
            ),
        ];
        for (bytes, status, message) in cases {
            let err = evaluate(&mut db, &c, bytes).unwrap_err();
            assert_eq!((err.0, err.1), (*status, *message));
            redact_ok(
                err.1,
                &["secret-token", "alice@example.test", "idp.test", "alice"],
            );
        }
        let ok_ws = br#"{"format":"formalys.sso-mapping-plan.v1","mappings":[{"issuer":"https://idp.test","subject":"s","user":"alice","app":"inventory","expected_role":"designer"}]}   "#;
        assert!(evaluate(&mut db, &c, ok_ws).unwrap().0);
        cleanup(&path);
    }

    #[test]
    fn parser_enforces_mapping_count_bounds() {
        let (path, mut db, c) = setup("DEV");
        seed_roles(&mut db, &c);
        let mut rows = Vec::new();
        for i in 0..MAX_MAPPINGS {
            rows.push(row(
                "https://idp.test",
                &format!("subject-{i}"),
                "alice",
                "inventory",
                "designer",
            ));
        }
        // 1000 rows parse; duplicate users fail evaluation rather than bounds.
        let (ok, report) = evaluate(&mut db, &c, &plan(&rows)).unwrap();
        assert!(!ok);
        assert_eq!(report["rows_total"], MAX_MAPPINGS);
        rows.push(row(
            "https://idp.test",
            "subject-extra",
            "alice",
            "inventory",
            "designer",
        ));
        let err = evaluate(&mut db, &c, &plan(&rows)).unwrap_err();
        assert_eq!(
            (err.0, err.1),
            (413, "mapping plan exceeds 1000 mappings limit")
        );
        cleanup(&path);
    }

    #[test]
    fn four_roles_and_viewer_versus_editor_are_distinguished() {
        let (path, mut db, c) = setup("DEV");
        seed_roles(&mut db, &c);
        let ready = plan(&[
            row(
                "https://idp.test",
                "s-alice",
                "alice",
                "inventory",
                "designer",
            ),
            row("https://idp.test", "s-bob", "bob", "inventory", "viewer"),
            row("https://idp.test", "s-erin", "erin", "inventory", "editor"),
            row(
                "https://idp.test",
                "s-boss",
                "boss",
                "inventory",
                "app-admin",
            ),
        ]);
        let (ok, report) = evaluate(&mut db, &c, &ready).unwrap();
        assert!(ok);
        assert_eq!(report["counts"]["ready"], 4);
        assert_eq!(report["issue_counts"], json!({}));
        let mismatch = plan(&[
            row("https://idp.test", "s-bob", "bob", "inventory", "editor"),
            row("https://idp.test", "s-erin", "erin", "inventory", "viewer"),
            row(
                "https://idp.test",
                "s-alice",
                "alice",
                "inventory",
                "viewer",
            ),
            row(
                "https://idp.test",
                "s-boss",
                "boss",
                "inventory",
                "designer",
            ),
        ]);
        let (ok, report) = evaluate(&mut db, &c, &mismatch).unwrap();
        assert!(!ok);
        for i in 0..4 {
            assert_eq!(codes(&report, i), ["role_mismatch"]);
        }
        cleanup(&path);
    }

    #[test]
    fn all_eleven_issue_codes_follow_canonical_order() {
        let (path, mut db, c) = setup("DEV");
        seed_roles(&mut db, &c);
        let bytes = plan(&[
            row("http://idp.test", "s-a", "alice", "inventory", "designer"),
            row("https://idp.test", " bad", "bob", "inventory", "viewer"),
            row("https://idp.test", "s-c", "Alice", "inventory", "designer"),
            row("https://idp.test", "s-d", "cara", "system", "viewer"),
            row("https://idp.test", "s-e", "carl", "inventory", "admin"),
            row("https://idp.test", "dup", "ida", "inventory", "viewer"),
            row("https://idp.test", "dup", "idb", "inventory", "viewer"),
            row("https://idp.test", "s-h", "erin", "inventory", "editor"),
            row("https://idp.test", "s-i", "erin", "inventory", "editor"),
            row("https://idp.test", "s-j", "nobody", "missing", "viewer"),
            row("https://idp.test", "s-k", "owen", "inventory", "viewer"),
            row("https://idp.test", "s-l", "boss", "inventory", "viewer"),
            row("not a url", "", "BAD", "SYSTEM", "nope"),
        ]);
        let (ok, report) = evaluate(&mut db, &c, &bytes).unwrap();
        assert!(!ok);
        assert_eq!(codes(&report, 0), ["invalid_issuer"]);
        assert_eq!(codes(&report, 1), ["invalid_subject"]);
        assert_eq!(codes(&report, 2), ["invalid_user"]);
        assert_eq!(codes(&report, 3), ["invalid_app"]);
        assert_eq!(codes(&report, 4), ["invalid_expected_role"]);
        assert_eq!(codes(&report, 5), ["duplicate_identity"]);
        assert_eq!(codes(&report, 6), ["duplicate_identity"]);
        assert_eq!(codes(&report, 7), ["duplicate_target"]);
        assert_eq!(codes(&report, 8), ["duplicate_target"]);
        assert_eq!(codes(&report, 9), ["unknown_app", "unknown_user"]);
        assert_eq!(codes(&report, 10), ["app_mismatch"]);
        assert_eq!(codes(&report, 11), ["role_mismatch"]);
        assert_eq!(
            codes(&report, 12),
            [
                "invalid_issuer",
                "invalid_subject",
                "invalid_user",
                "invalid_app",
                "invalid_expected_role"
            ]
        );
        let counts = report["issue_counts"].as_object().unwrap();
        let keys: Vec<_> = counts.keys().cloned().collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        assert_eq!(counts["duplicate_identity"], 2);
        assert_eq!(counts["duplicate_target"], 2);
        cleanup(&path);
    }

    #[test]
    fn role_mismatch_is_skipped_when_app_mismatch_is_present() {
        let (path, mut db, c) = setup("DEV");
        seed_roles(&mut db, &c);
        let bytes = plan(&[row(
            "https://idp.test",
            "s-owen",
            "owen",
            "inventory",
            "viewer",
        )]);
        let (ok, report) = evaluate(&mut db, &c, &bytes).unwrap();
        assert!(!ok);
        assert_eq!(codes(&report, 0), ["app_mismatch"]);
        let text = report.to_string();
        assert!(!text.contains("orders"));
        assert!(!text.contains("designer"));
        cleanup(&path);
    }

    #[test]
    fn duplicate_identity_requires_valid_issuer_and_subject() {
        let (path, mut db, c) = setup("DEV");
        seed_roles(&mut db, &c);
        let bytes = plan(&[
            row("http://idp.test", "same", "alice", "inventory", "designer"),
            row("http://idp.test", "same", "bob", "inventory", "viewer"),
        ]);
        let (_, report) = evaluate(&mut db, &c, &bytes).unwrap();
        assert_eq!(codes(&report, 0), ["invalid_issuer"]);
        assert_eq!(codes(&report, 1), ["invalid_issuer"]);
        cleanup(&path);
    }

    #[test]
    fn uat_and_prod_evaluate_existing_accounts_read_only() {
        for env in ["UAT", "PROD"] {
            let (path, mut db, c) = setup(env);
            seed_roles(&mut db, &c);
            let before = events(&db);
            let bytes = plan(&[
                row(
                    "https://idp.test",
                    "s-alice",
                    "alice",
                    "inventory",
                    "designer",
                ),
                row("https://idp.test", "s-bob", "bob", "inventory", "viewer"),
                row("https://idp.test", "s-erin", "erin", "inventory", "editor"),
                row(
                    "https://idp.test",
                    "s-boss",
                    "boss",
                    "inventory",
                    "app-admin",
                ),
            ]);
            let (ok, report) = evaluate(&mut db, &c, &bytes).unwrap();
            assert!(ok, "{env}");
            assert_eq!(report["env"], env);
            assert_eq!(events(&db), before);
            cleanup(&path);
        }
    }

    #[test]
    fn report_schema_is_deterministic_and_redacted() {
        let (path, mut db, c) = setup("DEV");
        seed_roles(&mut db, &c);
        let issuer = "https://secret-idp.test/realms/hidden";
        let subject = "subject-SECRET-999";
        let bytes = plan(&[
            row(issuer, subject, "alice", "inventory", "designer"),
            row(issuer, "other-SECRET-111", "ghost", "inventory", "viewer"),
        ]);
        let (ok, report) = evaluate(&mut db, &c, &bytes).unwrap();
        assert!(!ok);
        assert_eq!(report["ok"], false);
        assert_eq!(report["format"], REPORT_FORMAT);
        assert_eq!(report["read_only"], true);
        assert_eq!(report["instance"], "demo");
        assert_eq!(report["env"], "DEV");
        assert_eq!(report["rows_total"], 2);
        assert_eq!(report["counts"], json!({"ready": 1, "failed": 1}));
        assert_eq!(report["rows"][0]["row"], 0);
        assert_eq!(report["rows"][0]["status"], "ready");
        assert_eq!(report["rows"][0]["issues"], json!([]));
        assert_eq!(report["rows"][1]["status"], "failed");
        assert_eq!(report["next_step"], NEXT_STEP);
        let text = report.to_string();
        redact_ok(
            &text,
            &[
                issuer,
                subject,
                "other-SECRET-111",
                "alice",
                "ghost",
                "inventory",
                "secret-idp",
            ],
        );
        assert!(!text.contains("expected_role"));
        cleanup(&path);
    }

    #[test]
    fn open_readonly_rejects_symlinks_identity_mismatch_and_old_schema() {
        let (path, db, c) = setup("DEV");
        drop(db);
        let link = path.with_extension("link.db");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        let symlink = db::open_readonly(&link, &c).unwrap_err();
        assert_eq!(
            (symlink.0, symlink.1),
            (400, "expected regular database file")
        );
        fs::remove_file(&link).unwrap();
        let directory = db::open_readonly(Path::new("/tmp"), &c).unwrap_err();
        assert_eq!(
            (directory.0, directory.1),
            (400, "expected regular database file")
        );
        let mut other = context("DEV");
        other.instance = "other".into();
        let mismatch = db::open_readonly(&path, &other).unwrap_err();
        assert_eq!(
            (mismatch.0, mismatch.1),
            (400, "web database identity mismatch")
        );
        let writable = db::open(&path, &context("DEV"), false).unwrap();
        writable.execute_batch("PRAGMA user_version=8;").unwrap();
        drop(writable);
        let version = db::open_readonly(&path, &context("DEV")).unwrap_err();
        assert_eq!(
            (version.0, version.1),
            (400, "unsupported web schema version")
        );
        cleanup(&path);
    }

    #[test]
    fn readonly_0444_file_stays_byte_identical_with_zero_events() {
        let (path, mut db, c) = setup("DEV");
        seed_roles(&mut db, &c);
        let before_events = events(&db);
        drop(db);
        let before = fs::read(&path).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o444);
        fs::set_permissions(&path, perms).unwrap();
        let dir = path.parent().unwrap().join(format!(
            "formalys-sso-ro-{}",
            path.file_stem().unwrap().to_string_lossy()
        ));
        fs::create_dir(&dir).unwrap();
        let ro_path = dir.join("formalys.db");
        fs::copy(&path, &ro_path).unwrap();
        let mut file_perms = fs::metadata(&ro_path).unwrap().permissions();
        file_perms.set_mode(0o444);
        fs::set_permissions(&ro_path, file_perms).unwrap();
        let mut dir_perms = fs::metadata(&dir).unwrap().permissions();
        dir_perms.set_mode(0o555);
        fs::set_permissions(&dir, dir_perms).unwrap();
        let mut readonly = db::open_readonly(&ro_path, &c).unwrap();
        let bytes = plan(&[row(
            "https://idp.test",
            "s-alice",
            "alice",
            "inventory",
            "designer",
        )]);
        let (ok, report) = evaluate(&mut readonly, &c, &bytes).unwrap();
        assert!(ok);
        assert_eq!(report["read_only"], true);
        assert_eq!(events(&readonly), before_events);
        assert!(
            readonly
                .execute("INSERT INTO events(app,user,action,revision,ok) VALUES('inventory','alice','x',1,1)", [])
                .is_err()
        );
        drop(readonly);
        assert_eq!(fs::read(&ro_path).unwrap(), before);
        assert!(!sidecar(&ro_path, "-wal").exists());
        assert!(!sidecar(&ro_path, "-shm").exists());
        assert!(!sidecar(&ro_path, "-journal").exists());
        let mut dir_perms = fs::metadata(&dir).unwrap().permissions();
        dir_perms.set_mode(0o755);
        fs::set_permissions(&dir, dir_perms).unwrap();
        fs::remove_file(&ro_path).unwrap();
        fs::remove_dir(&dir).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&path, perms).unwrap();
        cleanup(&path);
    }

    #[test]
    fn evaluate_writes_nothing_on_a_writable_connection() {
        let (path, mut db, c) = setup("DEV");
        seed_roles(&mut db, &c);
        let before_events = events(&db);
        let before_principals: i64 = db
            .query_row("SELECT count(*) FROM principals", [], |r| r.get(0))
            .unwrap();
        let bytes = plan(&[row(
            "https://idp.test",
            "s-alice",
            "alice",
            "inventory",
            "designer",
        )]);
        assert!(evaluate(&mut db, &c, &bytes).unwrap().0);
        assert_eq!(events(&db), before_events);
        assert_eq!(
            db.query_row("SELECT count(*) FROM principals", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            before_principals
        );
        cleanup(&path);
    }
}
