//! A running instance with an owner, one member and the `erp` application.
#![allow(dead_code)]
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::{Caller, crypto, store::SessionVia};
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

pub const ORIGIN: &str = "https://forms.example.test";

pub fn owner() -> Caller {
    Caller {
        account_id: 1,
        email: "owner@example.test".into(),
        is_owner: true,
        signed_in_at: crypto::now(),
    }
}

pub fn member() -> Caller {
    Caller {
        account_id: 2,
        email: "member@example.test".into(),
        is_owner: false,
        signed_in_at: 1,
    }
}

pub struct Harness {
    pub dir: std::path::PathBuf,
    pub app: axum::Router,
    pub state: AppState,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub bytes: Vec<u8>,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap_or(Value::Null)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
}

impl Harness {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "formalys-output-{:032x}",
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
        Self { dir, app, state }
    }

    pub async fn request(
        &self,
        method: &str,
        path: &str,
        caller: Option<Caller>,
        bearer: Option<&str>,
        body: Option<Value>,
    ) -> Reply {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "forms.example.test");
        if method != "GET" {
            builder = builder
                .header("origin", ORIGIN)
                .header("content-type", "application/json");
        }
        if let Some(token) = bearer {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        let mut request = builder
            .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
            .unwrap();
        if let Some(caller) = caller {
            request.extensions_mut().insert(caller);
            request.extensions_mut().insert(SessionVia::Password);
        }
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), 128 * 1024 * 1024)
            .await
            .unwrap()
            .to_vec();
        Reply {
            status,
            headers,
            bytes,
        }
    }

    pub async fn get(&self, path: &str, caller: Caller) -> Reply {
        self.request("GET", path, Some(caller), None, None).await
    }

    pub async fn artifact(&self, artifact: Value) {
        let reply = self
            .request(
                "POST",
                "/api/designer/artifacts",
                Some(owner()),
                None,
                Some(artifact),
            )
            .await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
    }

    /// Creates a record and returns its id.
    pub async fn record(&self, table: &str, body: Value) -> i64 {
        let reply = self
            .request(
                "POST",
                &format!("/api/data/{table}"),
                Some(owner()),
                None,
                Some(body),
            )
            .await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.text());
        reply.json()["id"].as_i64().unwrap()
    }

    pub fn sql(&self, sql: &str) {
        rusqlite::Connection::open(self.dir.join("web.db"))
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    pub fn count(&self, sql: &str) -> i64 {
        rusqlite::Connection::open(self.dir.join("web.db"))
            .unwrap()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    /// Gives the member a role and lets them open `erp`.
    pub fn grant(&self, role: Option<&str>, open: bool) {
        self.sql("DELETE FROM FW_UserRole WHERE account_id=2; DELETE FROM FW_AppAccess WHERE account_id=2;");
        if let Some(role) = role {
            self.sql(&format!(
                "INSERT INTO FW_UserRole(account_id, role) VALUES(2,'{role}')"
            ));
        }
        if open {
            self.sql("INSERT INTO FW_AppAccess(account_id, app, can_open, can_customize) VALUES(2,'erp',1,0)");
        }
    }
}

pub fn base(kind: &str, name: &str, mut body: Value) -> Value {
    let object = body.as_object_mut().unwrap();
    object.insert("kind".into(), json!(kind));
    object.insert("name".into(), json!(name));
    object.insert("app".into(), json!("erp"));
    object.insert("model".into(), json!("Custom"));
    object.insert("layer".into(), json!("CUS"));
    body
}

pub fn view(name: &str, body: Value) -> Value {
    base("view", name, body)
}

pub fn field(name: &str, reference: &str) -> Value {
    json!({"name": name, "expression": {"type": "field", "ref": reference}})
}

pub fn total(name: &str, function: &str, reference: &str) -> Value {
    json!({"name": name, "expression": {"type": "aggregate", "fn": function, "ref": reference}})
}

/// The app, the customer and sales tables, the customer sales view and chart,
/// and the roles `ERP_Analyst` (everything) and `ERP_CustomerOnly` (the view
/// privilege without Read on the sales table).
pub async fn erp() -> Harness {
    let h = Harness::new();
    h.artifact(json!({"kind":"app","name":"erp","models":[{"name":"Custom","layer":"CUS"}]}))
        .await;
    h.artifact(base(
        "enum",
        "ERP_Status",
        json!({"values":[{"name":"Open","value":0},{"name":"Done","value":1,"label":"Finished"}]}),
    ))
    .await;
    h.artifact(base(
        "table",
        "ERP_CustTable",
        json!({"titleField":"name","fields":[
            {"name":"accountNum","type":"string","label":"Account"},
            {"name":"name","type":"string","label":"Name"},
            {"name":"secret","type":"string","encrypted":true}
        ]}),
    ))
    .await;
    h.artifact(base(
        "table",
        "ERP_SalesTable",
        json!({"fields":[
            {"name":"salesId","type":"string","label":"Order"},
            {"name":"custId","type":"reference","reference":{"table":"ERP_CustTable"}},
            {"name":"totalAmount","type":"real","label":"Amount"},
            {"name":"orderDate","type":"date"},
            {"name":"status","type":"enum","enumName":"ERP_Status"},
            {"name":"paid","type":"boolean"}
        ]}),
    ))
    .await;
    h.artifact(view(
        "ERP_CustomerSalesView",
        json!({
            "label": "Customer sales",
            "source": {"table":"ERP_CustTable","alias":"c"},
            "joins": [{"type":"left","table":"ERP_SalesTable","alias":"s","on":[{"left":"c.id","right":"s.custId"}]}],
            "parameters": [{"name":"minimum","type":"real"}],
            "filters": [{"ref":"s.totalAmount","operator":"gte","value":{"parameter":"minimum"}}],
            "columns": [
                field("customerId", "c.id"),
                field("customer", "c.name"),
                total("orders", "count", "s.id"),
                total("total", "sum", "s.totalAmount"),
                total("average", "avg", "s.totalAmount")
            ],
            "groupBy": ["c.id", "c.name"],
            "orderBy": [{"column":"total","direction":"desc"}]
        }),
    ))
    .await;
    h.artifact(base(
        "chart",
        "ERP_CustomerSalesChart",
        json!({"type":"bar","view":"ERP_CustomerSalesView","dimension":"customer","measures":[{"field":"total","label":"Sales"}],"legend":true}),
    ))
    .await;
    h.artifact(base(
        "privilege",
        "ERP_AnalyticsPrivilege",
        json!({"tablePermissions":[{"table":"ERP_CustTable","read":true},{"table":"ERP_SalesTable","read":true}],"views":["ERP_CustomerSalesView"]}),
    ))
    .await;
    h.artifact(base(
        "privilege",
        "ERP_CustomerPrivilege",
        json!({"tablePermissions":[{"table":"ERP_CustTable","read":true}],"views":["ERP_CustomerSalesView"]}),
    ))
    .await;
    h.artifact(base(
        "role",
        "ERP_Analyst",
        json!({"privileges":["ERP_AnalyticsPrivilege"]}),
    ))
    .await;
    h.artifact(base(
        "role",
        "ERP_CustomerOnly",
        json!({"privileges":["ERP_CustomerPrivilege"]}),
    ))
    .await;
    h
}

/// Two customers and their orders; returns the customer ids.
pub async fn seed(h: &Harness) -> (i64, i64) {
    let acme = h
        .record("ERP_CustTable", json!({"accountNum":"C100","name":"Acme"}))
        .await;
    let other = h
        .record(
            "ERP_CustTable",
            json!({"accountNum":"C200","name":"=Formula Co"}),
        )
        .await;
    for (order, customer, amount) in [
        ("SO1", acme, 0.1),
        ("SO2", acme, 0.2),
        ("SO3", other, 125.0),
    ] {
        h.record(
            "ERP_SalesTable",
            json!({"salesId":order,"custId":customer,"totalAmount":amount,"orderDate":"2026-08-15"}),
        )
        .await;
    }
    (acme, other)
}
