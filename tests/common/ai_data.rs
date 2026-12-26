//! A DEV instance with a sales and a stock app, people with different rights, and the AI data
//! policy set through its route.
#![allow(dead_code)]
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use formalys::{
    access::Environment,
    ai_data::tools::{self, Caller},
    auth::{
        cookie::SESSION_COOKIE,
        store::{self, SessionVia},
    },
    http::{
        app,
        error::ApiResult,
        state::{AppState, InstanceInfo},
    },
    schema,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::PathBuf;
use tower::ServiceExt;

pub const ORIGIN: &str = "https://forms.example.test";
pub const OWNER: i64 = 1;
/// Open and the sales privilege.
pub const MEMBER: i64 = 2;
pub const OPEN_ONLY: i64 = 3;
pub const PRIVILEGE_ONLY: i64 = 4;
pub const CUSTOMIZE_ONLY: i64 = 5;
pub const DISABLED: i64 = 6;
/// A second member, to show proposals belong to their author.
pub const SECOND: i64 = 7;

const PEOPLE: [&str; 7] = [
    "owner",
    "member",
    "open",
    "privilege",
    "customize",
    "disabled",
    "second",
];

pub struct Site {
    pub dir: PathBuf,
    pub state: AppState,
    pub app: Router,
    sessions: Vec<String>,
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn instance(dir: &std::path::Path, environment: Environment) -> InstanceInfo {
    InstanceInfo {
        name: "test".into(),
        environment,
        origin: ORIGIN.into(),
        state_dir: dir.to_path_buf(),
    }
}

/// The sales tables. `extra` is appended to the customer's fields.
pub fn customer_table(extra: &[Value]) -> Value {
    let mut fields = vec![
        json!({"name":"name","type":"string","label":"Name"}),
        json!({"name":"city","type":"string"}),
        json!({"name":"note","type":"string"}),
        json!({"name":"salary","type":"int"}),
        json!({"name":"token","type":"string","encrypted":true}),
        json!({"name":"level","type":"enum","enumName":"SALES_Level"}),
        json!({"name":"active","type":"boolean"}),
    ];
    fields.extend_from_slice(extra);
    json!({"kind":"table","name":"SALES_Customer","app":"sales","model":"Custom","layer":"CUS",
           "label":"Customer","titleField":"name","fields":fields})
}

impl Site {
    pub async fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "formalys-aidata-{:032x}",
            getrandom::u64().unwrap()
        ));
        std::fs::create_dir(&dir).unwrap();
        let db = schema::initialize(
            &dir.join("web.db"),
            schema::Instance {
                name: "test",
                environment: "DEV",
                origin: ORIGIN,
            },
            |tx| {
                for (index, name) in PEOPLE.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO FW_Account(id,email,display_name) VALUES(?1,?2,?3)",
                        params![index as i64 + 1, format!("{name}@example.test"), name],
                    )?;
                }
                tx.execute_batch(
                    "INSERT INTO FW_InstanceOwner VALUES(1,1);
                     INSERT INTO FW_AuthConfig(id,owner_email) VALUES(1,'owner@example.test');",
                )
            },
        )
        .unwrap();
        let sessions = (1..=PEOPLE.len() as i64)
            .map(|id| {
                store::create_session(&db, id, SessionVia::Password, None, None, None).unwrap()
            })
            .collect();
        let state = AppState::new(instance(&dir, Environment::Dev), db);
        let site = Self {
            app: app::build(state.clone()),
            state,
            dir,
            sessions,
        };
        for artifact in [
            json!({"kind":"app","name":"sales","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"app","name":"stock","models":[{"name":"Custom","layer":"CUS"}]}),
            json!({"kind":"enum","name":"SALES_Level","app":"sales","model":"Custom","layer":"CUS",
                   "values":[{"name":"low","value":0},{"name":"high","value":1}]}),
            customer_table(&[]),
            json!({"kind":"table","name":"SALES_Hidden","app":"sales","model":"Custom","layer":"CUS",
                   "fields":[{"name":"name","type":"string"}]}),
            json!({"kind":"table","name":"SALES_Order","app":"sales","model":"Custom","layer":"CUS","fields":[
                {"name":"number","type":"string","mandatory":true},
                {"name":"customer","type":"reference","reference":{"table":"SALES_Customer"}},
                {"name":"secret","type":"reference","reference":{"table":"SALES_Hidden"}},
                {"name":"amount","type":"real"},
                {"name":"due","type":"date"}]}),
            json!({"kind":"table","name":"STOCK_Item","app":"stock","model":"Custom","layer":"CUS",
                   "fields":[{"name":"name","type":"string"}]}),
            json!({"kind":"script","name":"SALES_Rules","app":"sales","model":"Custom","layer":"CUS",
                   "code":"kernel.events.on('SALES_Order', 'onInserting', (e) => { if (e.record.get('amount') < 0) e.cancel('Amount cannot be negative'); });"}),
            json!({"kind":"privilege","name":"SALES_All","app":"sales","model":"Custom","layer":"CUS","tablePermissions":[
                {"table":"SALES_Customer","read":true,"create":true,"update":true,"delete":true},
                {"table":"SALES_Order","read":true,"create":true,"update":true,"delete":true},
                {"table":"SALES_Hidden","read":true,"create":true,"update":true,"delete":true}]}),
            json!({"kind":"role","name":"SALES_Role","app":"sales","model":"Custom","layer":"CUS",
                   "privileges":["SALES_All"]}),
        ] {
            let (status, body) = site
                .call_http(OWNER, "POST", "/api/designer/artifacts", artifact)
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
        }
        site.db()
            .execute_batch(
                "INSERT INTO FW_AppAccess(account_id,app,can_open,can_customize) VALUES
                    (2,'sales',1,0),(3,'sales',1,0),(5,'sales',0,1),(6,'sales',1,0),(7,'sales',1,0);
                 INSERT INTO FW_UserRole VALUES(2,'SALES_Role'),(4,'SALES_Role'),
                    (6,'SALES_Role'),(7,'SALES_Role');
                 UPDATE FW_Account SET enabled=0 WHERE id=6;",
            )
            .unwrap();
        site
    }

    pub fn db(&self) -> Connection {
        let db = Connection::open(self.dir.join("web.db")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;")
            .unwrap();
        db
    }

    /// The same instance started as another environment.
    pub fn restart_as(&mut self, environment: Environment) {
        self.state = AppState::new(instance(&self.dir, environment), self.db());
        self.app = app::build(self.state.clone());
    }

    /// A request with the person's session; person 0 sends none.
    pub async fn call_http(
        &self,
        person: i64,
        method: &str,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "forms.example.test")
            .header("origin", ORIGIN)
            .header("content-type", "application/json");
        if person > 0 {
            request = request.header(
                "cookie",
                format!("{SESSION_COOKIE}={}", self.sessions[person as usize - 1]),
            );
        }
        let payload = if method == "GET" {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };
        let response = self
            .app
            .clone()
            .oneshot(request.body(payload).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 4_000_000).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// Creates a record as the owner and returns its id.
    pub async fn record(&self, table: &str, body: Value) -> i64 {
        let (status, body) = self
            .call_http(OWNER, "POST", &format!("/api/data/{table}"), body)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["id"].as_i64().unwrap()
    }

    pub async fn set_policy(&self, app: &str, enabled: bool, tables: Value) {
        let (status, body) = self
            .call_http(
                OWNER,
                "PUT",
                &format!("/api/ai/data-access/{app}"),
                json!({"enabled":enabled,"tables":tables}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    /// Customer and Order open for everything; `note`, `salary` and Hidden stay closed.
    pub async fn open_sales(&self) {
        self.set_policy(
            "sales",
            true,
            json!([
                table(
                    "SALES_Customer",
                    true,
                    true,
                    &["name", "city", "level", "active"]
                ),
                table(
                    "SALES_Order",
                    true,
                    true,
                    &["number", "customer", "secret", "amount", "due"]
                ),
            ]),
        )
        .await;
    }

    /// The conversation a person's tool calls belong to.
    pub fn conversation(&self, person: i64) -> i64 {
        let db = self.db();
        db.execute(
            "INSERT INTO FW_AiAssistantConversation(account_id,app,title,created_at,updated_at)
             VALUES(?1,'sales','t',0,0)",
            [person],
        )
        .unwrap();
        db.last_insert_rowid()
    }

    pub fn tool_in(
        &self,
        person: i64,
        app: &str,
        conversation: i64,
        name: &str,
        args: Value,
    ) -> ApiResult<(StatusCode, Value)> {
        let email = PEOPLE
            .get(person.max(1) as usize - 1)
            .map_or("nobody", |name| name);
        let caller = Caller {
            account_id: person,
            email: format!("{email}@example.test"),
            owner: person == OWNER,
            app: app.into(),
            conversation,
        };
        tools::call(&self.state, &self.db(), &caller, name, args)
    }

    /// A read tool in the sales app.
    pub fn tool(&self, person: i64, name: &str, args: Value) -> ApiResult<(StatusCode, Value)> {
        self.tool_in(person, "sales", 0, name, args)
    }

    pub fn ok(&self, person: i64, name: &str, args: Value) -> Value {
        self.tool(person, name, args)
            .unwrap_or_else(|error| panic!("{name}: {error:?}"))
            .1
    }

    pub fn count(&self, sql: &str) -> i64 {
        self.db().query_row(sql, [], |row| row.get(0)).unwrap()
    }
}

pub fn table(name: &str, create: bool, edit: bool, fields: &[&str]) -> Value {
    json!({"name":name,"read":true,"create":create,"edit":edit,"fields":fields})
}
