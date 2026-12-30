//! P7 part 5: archive policies, runs, catalogue, restore, data jobs and storage (Master Admin only).
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";

fn owner() -> Caller {
    Caller {
        account_id: 1,
        email: "owner@example.test".into(),
        is_owner: true,
        signed_in_at: 1,
    }
}

struct Harness {
    dir: std::path::PathBuf,
    app: axum::Router,
    state: AppState,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn raw(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    content_type: Option<String>,
    body: Vec<u8>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "forms.example.test");
    if method != "GET" {
        builder = builder.header("origin", ORIGIN);
    }
    if let Some(content_type) = content_type {
        builder = builder.header("content-type", content_type);
    }
    let mut request = builder.body(Body::from(body)).unwrap();
    if let Some(caller) = caller {
        request.extensions_mut().insert(caller);
    }
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, headers, bytes)
}

async fn send(
    app: &axum::Router,
    method: &str,
    path: &str,
    caller: Option<Caller>,
    body: Option<Value>,
    _: Option<()>,
) -> (StatusCode, Value) {
    let (content_type, bytes) = match body {
        Some(value) => (
            Some("application/json".to_string()),
            value.to_string().into_bytes(),
        ),
        None => (None, Vec::new()),
    };
    let (status, _, bytes) = raw(app, method, path, caller, content_type, bytes).await;
    (
        status,
        if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        },
    )
}

async fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-archive-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let db = schema::initialize(
        &dir.join("web.db"),
        schema::Instance { name: "test", environment: "DEV", origin: ORIGIN },
        |tx| {
            tx.execute_batch(
                "INSERT INTO FW_Account(id, email, display_name) VALUES(1,'owner@example.test','Owner');
                 INSERT INTO FW_Account(id, email, display_name) VALUES(2,'member@example.test','Member');
                 INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);
                 INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'owner@example.test');",
            )
        },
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
    let app = app::build(state.clone());
    for artifact in [
        json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
        json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","titleField":"code","fields":[{"name":"code","type":"string","mandatory":true},{"name":"qty","type":"int"},{"name":"orderDate","type":"date"}]}),
        json!({"kind":"table","name":"SALES_OrderLine","app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"order","type":"reference","reference":{"table":"SALES_Order","onDelete":"cascade"}},{"name":"item","type":"string"},{"name":"qty","type":"int"}]}),
        json!({"kind":"dataEntity","name":"SALES_OrderEntity","app":"sales","model":"Custom","layer":"CUS","rootTable":"SALES_Order","businessKey":["code"],"fields":["code","qty","orderDate"],"lines":[{"name":"lines","table":"SALES_OrderLine","parentReference":"order","fields":["item","qty"],"lineKeys":["item"]}],"archiveEligible":true,"businessDateField":"orderDate"}),
    ] {
        let (status, body) = send(
            &app,
            "POST",
            "/api/designer/artifacts",
            Some(owner()),
            Some(artifact),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    Harness { dir, app, state }
}

async fn make_order(h: &Harness, code: &str, date: &str) -> Value {
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_Order",
        Some(owner()),
        Some(json!({"code": code, "qty": 1, "orderDate": date})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["id"].clone();
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/data/SALES_OrderLine",
        Some(owner()),
        Some(json!({"order": id, "item": "pen", "qty": 2})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    id
}

async fn live_orders(h: &Harness) -> i64 {
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/data/SALES_Order",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["total"].as_i64().unwrap()
}

#[tokio::test]
async fn policy_values_are_validated_and_normalised() {
    let h = harness().await;
    let put = |body: Value| {
        let app = h.app.clone();
        async move {
            send(
                &app,
                "PUT",
                "/api/system/archive/policies/SALES_OrderEntity",
                Some(owner()),
                Some(body),
                None,
            )
            .await
        }
    };
    let (status, body) = put(json!({"businessDateField": "code"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string()
            .contains("Business date field must be date or datetime"),
        "{body}"
    );
    let (status, body) = put(json!({"schedule": "monthly"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = put(json!({"timezone": "Mars/Olympus"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = put(json!({"ageDays": "soon"})).await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "non-numeric values are refused: {body}"
    );
    let (status, body) = put(json!({"ageDays": 30, "batchSize": 99999, "weekday": 9})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["batchSize"], 10000);
    assert_eq!(body["weekday"], 6);
    assert_eq!(body["timezone"], "Asia/Bangkok");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/archive/policies",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["policies"].as_array().unwrap().len(), 1);
    assert_eq!(body["eligibleEntities"][0]["name"], "SALES_OrderEntity");
}

#[tokio::test]
async fn run_archives_old_documents_and_restore_brings_one_back() {
    let h = harness().await;
    make_order(&h, "OLD-1", "2001-01-01").await;
    make_order(&h, "FUTURE-1", "2999-01-01").await;
    assert_eq!(live_orders(&h).await, 2);
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"ageDays": 0})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/archive/SALES_OrderEntity/preview",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["eligible"], 1, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/SALES_OrderEntity/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["archived"], 1, "{body}");
    assert_eq!(body["failed"], 0, "{body}");
    assert_eq!(live_orders(&h).await, 1, "only the future order stays live");

    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/archive/documents",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let archive_id = body["items"][0]["archiveId"].as_str().unwrap().to_string();
    let (status, body) = send(
        &h.app,
        "GET",
        &format!("/api/system/archive/documents/{archive_id}"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["header"]["code"], "OLD-1");
    assert_eq!(body["lines"][0]["rows"][0]["item"], "pen");

    let (status, body) = send(
        &h.app,
        "POST",
        &format!("/api/system/archive/documents/{archive_id}/restore"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["restored"], true);
    assert_eq!(body["linesInserted"], 1);
    assert_eq!(live_orders(&h).await, 2);
    let (status, body) = send(
        &h.app,
        "POST",
        &format!("/api/system/archive/documents/{archive_id}/restore"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["reason"], "Document has already been restored");

    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/data-jobs?type=archive",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["status"], "completed");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/storage",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["filesystem"]["data"].is_object() || body["filesystem"]["data"].is_null(),
        "{body}"
    );
}

#[tokio::test]
async fn a_tampered_payload_is_refused_with_422() {
    let h = harness().await;
    make_order(&h, "T-1", "2001-01-01").await;
    send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"ageDays": 0})),
        None,
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/SALES_OrderEntity/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = send(
        &h.app,
        "GET",
        "/api/system/archive/documents",
        Some(owner()),
        None,
        None,
    )
    .await;
    let archive_id = body["items"][0]["archiveId"].as_str().unwrap().to_string();
    let dir = h
        .dir
        .join("archive")
        .join("documents")
        .join("SALES_OrderEntity");
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(&file, b"{\"tampered\":true}").unwrap();
    let (status, body) = send(
        &h.app,
        "GET",
        &format!("/api/system/archive/documents/{archive_id}"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("checksum failed"), "{body}");
    let (status, _) = send(
        &h.app,
        "POST",
        &format!("/api/system/archive/documents/{archive_id}/restore"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn running_without_an_enabled_policy_is_refused() {
    let h = harness().await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/SALES_OrderEntity/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body.to_string().contains("enabled archive policy"),
        "{body}"
    );
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/NOPE/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// Background work starts once, from `start_background`, never from a request.
#[tokio::test]
async fn interrupted_jobs_recover_at_start_not_on_a_request() {
    let h = harness().await;
    let job = "0123456789abcdef0123456789abcdef";
    rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute(
            "INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy)
             VALUES(?1, 'archive', 'SALES_OrderEntity', 'running', 'owner@example.test')",
            [job],
        )
        .unwrap();
    let status_of = |dir: &std::path::Path| {
        rusqlite::Connection::open(dir.join("web.db"))
            .unwrap()
            .query_row(
                "SELECT status FROM FW_DataJob WHERE jobId = ?1",
                [job],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    };
    // Requests do not start background work any more.
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/data-jobs",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(status_of(&h.dir), "running");

    // Serve calls start_background once: the job left running becomes failed.
    formalys::http::routes::start_background(&h.state);
    let mut recovered = false;
    for _ in 0..100 {
        if status_of(&h.dir) == "failed" {
            recovered = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(recovered, "start_background recovers the interrupted job");
}

// ---- Time zones with daylight saving time (P7 item 5 of round 2) ----

fn schedule_policy(
    timezone: &str,
    schedule: &str,
    weekday: i64,
) -> formalys::data::archive::Policy {
    formalys::data::archive::Policy {
        entity: "SALES_OrderEntity".into(),
        enabled: true,
        business_date_field: "orderDate".into(),
        age_days: 30,
        batch_size: 100,
        include_attachments: false,
        schedule: schedule.into(),
        weekday,
        timezone: timezone.into(),
    }
}

/// The instants at which the policy ran, for scheduler passes every 30 minutes.
fn passes_and_runs(
    policy: &formalys::data::archive::Policy,
    start: i64,
    half_hours: i64,
) -> (Vec<i64>, Vec<i64>) {
    let mut last = None;
    let (mut passes, mut runs) = (Vec::new(), Vec::new());
    for step in 0..half_hours {
        let now = start + step * 1800;
        passes.push(now);
        if formalys::data::archive::run_due(policy, last, now) {
            last = Some(now);
            runs.push(now);
        }
    }
    (passes, runs)
}

fn local_date(secs: i64, zone: &str) -> chrono::NaiveDate {
    let tz: chrono_tz::Tz = zone.parse().unwrap();
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap()
        .with_timezone(&tz)
        .date_naive()
}

fn utc(year: i32, month: u32, day: u32, hour: u32) -> i64 {
    chrono::NaiveDate::from_ymd_opt(year, month, day)
        .unwrap()
        .and_hms_opt(hour, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp()
}

#[test]
fn a_daily_run_happens_once_per_local_day_in_the_skipped_and_the_repeated_hour() {
    let zone = "America/New_York";
    // New York changes clocks on 8 March 2026 (02:00 to 03:00) and 1 November 2026 (02:00 to 01:00).
    for (label, start) in [
        ("skipped hour", utc(2026, 3, 7, 0)),
        ("repeated hour", utc(2026, 10, 31, 0)),
    ] {
        let policy = schedule_policy(zone, "daily", 0);
        let (passes, runs) = passes_and_runs(&policy, start, 4 * 48);
        let mut pass_days: Vec<_> = passes.iter().map(|at| local_date(*at, zone)).collect();
        pass_days.dedup();
        let run_days: Vec<_> = runs.iter().map(|at| local_date(*at, zone)).collect();
        assert_eq!(
            run_days, pass_days,
            "{label}: exactly one run for each local day that had a pass"
        );
    }
    // The skipped hour itself has no local time; the repeated hour has two instants, and
    // only the first one runs.
    let policy = schedule_policy(zone, "daily", 0);
    let first = utc(2026, 11, 1, 5); // 01:00 EDT
    let second = utc(2026, 11, 1, 6); // 01:00 EST
    assert!(formalys::data::archive::run_due(&policy, None, first));
    assert!(!formalys::data::archive::run_due(
        &policy,
        Some(first),
        second
    ));
    assert!(!formalys::data::archive::run_due(
        &policy,
        Some(first),
        utc(2026, 11, 1, 7)
    ));
    assert!(formalys::data::archive::run_due(
        &policy,
        Some(first),
        utc(2026, 11, 2, 5)
    ));
}

#[test]
fn a_weekly_run_is_due_on_its_local_weekday_once_across_daylight_saving() {
    let zone = "America/New_York";
    // Sunday is weekday 0. Three weeks of passes around the March change.
    let policy = schedule_policy(zone, "weekly", 0);
    let (_, runs) = passes_and_runs(&policy, utc(2026, 3, 1, 0), 3 * 7 * 48);
    let days: Vec<_> = runs.iter().map(|at| local_date(*at, zone)).collect();
    assert_eq!(days.len(), 3, "one run per week: {days:?}");
    for day in &days {
        assert_eq!(
            chrono::Datelike::weekday(day),
            chrono::Weekday::Sun,
            "{day}"
        );
    }
    let mut unique = days.clone();
    unique.dedup();
    assert_eq!(unique, days);
}

#[tokio::test]
async fn time_zones_are_named_by_the_iana_database_or_a_fixed_offset() {
    let h = harness().await;
    for zone in ["America/New_York", "Europe/London", "+05:30"] {
        let (status, body) = send(
            &h.app,
            "PUT",
            "/api/system/archive/policies/SALES_OrderEntity",
            Some(owner()),
            Some(json!({"timezone": zone})),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{zone}: {body}");
        assert_eq!(body["timezone"], zone);
    }
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"timezone": "New York"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

// ---- lastRunAt as ISO-8601 text (P7 item 6 of round 2) ----

#[tokio::test]
async fn the_last_run_is_stored_and_shown_as_iso_text() {
    let h = harness().await;
    make_order(&h, "OLD-9", "2001-01-01").await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"ageDays": 0})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/SALES_OrderEntity/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert!(status.is_success(), "{status} {body}");
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/archive/policies",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let shown = body["policies"][0]["lastRunAt"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        chrono::DateTime::parse_from_rfc3339(&shown).is_ok()
            && shown.ends_with('Z')
            && shown.contains('T'),
        "ISO-8601 UTC text: {shown}"
    );
    let stored: String = rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row(
            "SELECT typeof(lastRunAt) || ':' || lastRunAt FROM FW_ArchivePolicy WHERE entityName = 'SALES_OrderEntity'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, format!("text:{shown}"));
    // The scheduler reads the same value back; an unreadable value counts as never run.
    assert_eq!(
        formalys::data::archive::parse_run_time(Some(shown.as_str())),
        Some(
            chrono::DateTime::parse_from_rfc3339(&shown)
                .unwrap()
                .timestamp()
        )
    );
    assert_eq!(
        formalys::data::archive::parse_run_time(Some("not a time")),
        None
    );
    assert_eq!(formalys::data::archive::parse_run_time(None), None);
}

#[tokio::test]
async fn archive_entity_labels_follow_the_callers_locale() {
    let h = harness().await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/designer/artifacts",
        Some(owner()),
        Some(json!({"kind":"translation","name":"SALES_Th","app":"sales","model":"Custom","layer":"CUS","locale":"th","resources":{"dataEntity.SALES_OrderEntity.label":"ใบสั่งซื้อ"}})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let label_for = |locale: &str| {
        rusqlite::Connection::open(h.dir.join("web.db"))
            .unwrap()
            .execute("UPDATE FW_Account SET locale = ?1 WHERE id = 1", [locale])
            .unwrap();
    };
    let shown = |app: axum::Router| async move {
        let (status, body) = send(
            &app,
            "GET",
            "/api/system/archive/policies",
            Some(owner()),
            None,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["eligibleEntities"][0]["label"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };
    label_for("en");
    let english = shown(h.app.clone()).await;
    label_for("th");
    assert_eq!(shown(h.app.clone()).await, "ใบสั่งซื้อ");
    // A locale without a translation falls back to the owner's default, then to the stored label.
    label_for("fr");
    assert_eq!(shown(h.app.clone()).await, english);
    assert_eq!(
        english, "SALES_OrderEntity",
        "no stored label: the entity name"
    );
}

#[tokio::test]
async fn storage_reports_the_database_backups_and_usage_by_app() {
    let h = harness().await;
    make_order(&h, "STORE-1", "2001-01-01").await;
    let (status, body) = send(
        &h.app,
        "GET",
        "/api/system/storage",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["usage"]["dataDb"].as_i64().unwrap_or(0) > 0, "{body}");
    assert!(body["usage"]["dataWal"].is_i64(), "{body}");
    assert_eq!(
        body["usage"]["backups"], 0,
        "no backup directory yet: {body}"
    );
    let by_app = body["usageByApp"].as_array().unwrap();
    let sales = by_app
        .iter()
        .find(|item| item["app"] == "sales")
        .unwrap_or_else(|| panic!("usage for the sales app: {body}"));
    assert!(sales["bytes"].as_i64().unwrap_or(0) > 0, "{body}");
    let method = sales["method"].as_str().unwrap();
    assert!(
        method == "exact-dbstat" || method == "logical-estimate",
        "{body}"
    );
}

// ---- Deleting a schedule (P7 item 7 of round 2) ----

#[tokio::test]
async fn deleting_a_policy_removes_its_schedule_and_its_last_run_date() {
    let h = harness().await;
    make_order(&h, "OLD-DEL", "2001-01-01").await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"ageDays": 0, "timezone": "UTC"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/SALES_OrderEntity/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert!(status.is_success(), "{status} {body}");

    let (status, body) = send(
        &h.app,
        "DELETE",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, listed) = send(
        &h.app,
        "GET",
        "/api/system/archive/policies",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(listed["policies"], json!([]), "{listed}");

    // A new schedule starts with no last run: the old date does not come back.
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"ageDays": 30})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["lastRunAt"].is_null(), "{body}");
}

/// A scheduled run acts for the account that last saved its schedule. The rights of that
/// account are read again inside each archiving transaction, so a disabled grantor archives
/// nothing, and the run stops at the first refusal.
#[tokio::test]
async fn a_scheduled_run_re_reads_the_grantors_rights_inside_each_write() {
    let h = harness().await;
    make_order(&h, "OLD-1", "2001-01-01").await;
    make_order(&h, "OLD-2", "2001-01-02").await;
    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"ageDays": 0})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.state
        .db(|db| {
            db.execute("UPDATE FW_Account SET enabled = 0 WHERE id = 1", [])
                .map_err(|_| formalys::http::error::ApiError::internal())?;
            Ok(())
        })
        .await
        .unwrap();
    let refused = formalys::http::routes::run_scheduled_entity(
        &h.state,
        "SALES_OrderEntity",
        "owner@example.test",
    )
    .await
    .unwrap();
    assert_eq!(refused["archived"], 0, "{refused}");
    assert_eq!(refused["failed"], 1, "{refused}");
    let live: i64 = h
        .state
        .db(|db| {
            db.query_row("SELECT COUNT(*) FROM SALES_Order", [], |row| row.get(0))
                .map_err(|_| formalys::http::error::ApiError::internal())
        })
        .await
        .unwrap();
    assert_eq!(live, 2, "a refused run archives nothing");

    h.state
        .db(|db| {
            db.execute("UPDATE FW_Account SET enabled = 1 WHERE id = 1", [])
                .map_err(|_| formalys::http::error::ApiError::internal())?;
            Ok(())
        })
        .await
        .unwrap();
    let allowed = formalys::http::routes::run_scheduled_entity(
        &h.state,
        "SALES_OrderEntity",
        "owner@example.test",
    )
    .await
    .unwrap();
    assert_eq!(allowed["archived"], 2, "{allowed}");
}

#[tokio::test]
async fn an_archived_document_names_the_table_of_its_header() {
    let h = harness().await;
    make_order(&h, "T-9", "2001-01-01").await;
    send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"ageDays": 0})),
        None,
    )
    .await;
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/SALES_OrderEntity/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let path: String = rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .query_row("SELECT payloadPath FROM FW_ArchiveDocument", [], |row| {
            row.get(0)
        })
        .unwrap();
    let payload: Value =
        serde_json::from_slice(&std::fs::read(h.dir.join("archive").join(path)).unwrap()).unwrap();
    assert_eq!(payload["table"], "SALES_Order");
}

#[tokio::test]
async fn a_restored_attachment_keeps_its_author_and_time() {
    let restored = restore_attachments(false).await;
    assert_eq!(restored, vec![("alex@example.test".to_string(), 1000); 3]);
}

#[tokio::test]
async fn an_attachment_archived_without_author_and_time_gets_the_restorers() {
    for (author, at) in restore_attachments(true).await {
        assert_eq!(author, "owner@example.test");
        assert!(at > 1000);
    }
}

/// Archives an order with a note, a link and a file that someone else added long
/// ago, restores it, and returns the author and time of each attachment.
async fn restore_attachments(strip: bool) -> Vec<(String, i64)> {
    let h = harness().await;
    let id = make_order(&h, "OLD-1", "2001-01-01").await;
    let base = format!("/api/attachments/SALES_Order/{id}");
    for (kind, body) in [
        ("note", json!({"text": "checked"})),
        ("url", json!({"url": "https://example.test/x"})),
    ] {
        let (status, body) = send(
            &h.app,
            "POST",
            &format!("{base}/{kind}"),
            Some(owner()),
            Some(body),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, _, body) = raw(
        &h.app,
        "POST",
        &format!("{base}/file"),
        Some(owner()),
        Some("multipart/form-data; boundary=b".into()),
        b"--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nhello\r\n--b--\r\n".to_vec(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    // Someone else added all three, long ago.
    rusqlite::Connection::open(h.dir.join("web.db"))
        .unwrap()
        .execute_batch("UPDATE FW_Attachment SET createdBy='alex@example.test', createdAt=1000")
        .unwrap();

    let (status, body) = send(
        &h.app,
        "PUT",
        "/api/system/archive/policies/SALES_OrderEntity",
        Some(owner()),
        Some(json!({"ageDays": 0})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &h.app,
        "POST",
        "/api/system/archive/SALES_OrderEntity/run",
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(body["archived"], 1, "{status} {body}");
    let (_, body) = send(
        &h.app,
        "GET",
        "/api/system/archive/documents",
        Some(owner()),
        None,
        None,
    )
    .await;
    let archive_id = body["items"][0]["archiveId"].as_str().unwrap().to_string();
    let db = rusqlite::Connection::open(h.dir.join("web.db")).unwrap();
    if strip {
        // An archive written without these two values.
        let path: String = db
            .query_row("SELECT payloadPath FROM FW_ArchiveDocument", [], |row| {
                row.get(0)
            })
            .unwrap();
        let path = formalys::data::archive::root(&h.dir).join(path);
        let mut payload: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for attachment in payload["attachments"].as_array_mut().unwrap() {
            let attachment = attachment.as_object_mut().unwrap();
            attachment.remove("createdBy");
            attachment.remove("createdAt");
        }
        let bytes = serde_json::to_vec(&payload).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let checksum: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        db.execute("UPDATE FW_ArchiveDocument SET checksum=?1", [checksum])
            .unwrap();
    }
    let (status, body) = send(
        &h.app,
        "POST",
        &format!("/api/system/archive/documents/{archive_id}/restore"),
        Some(owner()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mut statement = db
        .prepare("SELECT createdBy, createdAt FROM FW_Attachment")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}
