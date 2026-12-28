//! App access without menus, and the built-in `<app>:admin` role.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use formalys::access::Environment;
use formalys::auth::Caller;
use formalys::http::{app, state::*};
use formalys::schema;
use serde_json::{Value, json};
use tower::ServiceExt;

const ORIGIN: &str = "https://forms.example.test";
const USERS: &str = "/api/system/security/users";

struct Harness {
    dir: std::path::PathBuf,
    app: axum::Router,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn caller(account_id: i64) -> Caller {
    Caller {
        account_id,
        email: format!("{account_id}@example.test"),
        is_owner: account_id == 1,
        signed_in_at: 1,
    }
}

impl Harness {
    async fn send(
        &self,
        method: &str,
        path: &str,
        account: i64,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "forms.example.test");
        if method != "GET" {
            builder = builder
                .header("origin", ORIGIN)
                .header("content-type", "application/json");
        }
        let mut request = builder
            .body(
                body.map(|value| Body::from(value.to_string()))
                    .unwrap_or_else(Body::empty),
            )
            .unwrap();
        request.extensions_mut().insert(caller(account));
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn create(&self, artifact: Value) {
        let (status, body) = self
            .send("POST", "/api/designer/artifacts", 1, Some(artifact))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    /// Sets the roles and app access of account 2.
    async fn grant(&self, roles: Value, access: Value) -> (StatusCode, Value) {
        self.send(
            "PATCH",
            &format!("{USERS}/2"),
            1,
            Some(json!({"roles": roles, "appAccess": access})),
        )
        .await
    }

    /// Sends only the roles of account 2.
    async fn roles_only(&self, roles: Value) -> (StatusCode, Value) {
        self.send(
            "PATCH",
            &format!("{USERS}/2"),
            1,
            Some(json!({"roles": roles})),
        )
        .await
    }

    async fn metadata(&self) -> Value {
        let (status, body) = self.send("GET", "/api/metadata", 2, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.dir.join("web.db")).unwrap()
    }

    fn role_rows(&self) -> Vec<String> {
        self.sql()
            .prepare("SELECT role FROM FW_UserRole WHERE account_id=2 ORDER BY role")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

fn sales_app() -> Value {
    json!({"kind":"app","name":"sales","label":"Sales","models":[{"name":"Custom","layer":"CUS"}]})
}

fn sales_table(name: &str) -> Value {
    json!({"kind":"table","name":name,"app":"sales","model":"Custom","layer":"CUS","fields":[{"name":"secretfield","type":"string"}]})
}

/// Owner 1 and member 2 (no grants). The app has a table, a form and a menu,
/// but no privilege or role.
async fn harness() -> Harness {
    let dir = std::env::temp_dir().join(format!(
        "formalys-appadmin-{:032x}",
        getrandom::u64().unwrap()
    ));
    std::fs::create_dir(&dir).unwrap();
    let instance = schema::Instance {
        name: "test",
        environment: "DEV",
        origin: ORIGIN,
    };
    let db = schema::initialize(&dir.join("web.db"), instance, |tx| {
        tx.execute_batch(
            "INSERT INTO FW_AuthConfig(id, owner_email) VALUES(1,'1@example.test');
             INSERT INTO FW_Account(id, email, display_name) VALUES(1,'1@example.test','Owner');
             INSERT INTO FW_Account(id, email, display_name) VALUES(2,'2@example.test','Member');
             INSERT INTO FW_InstanceOwner(id, account_id) VALUES(1,1);",
        )?;
        Ok(())
    })
    .unwrap();
    let harness = Harness {
        app: app::build(AppState::new(
            InstanceInfo {
                name: "test".into(),
                environment: Environment::Dev,
                origin: ORIGIN.into(),
                state_dir: dir.clone(),
            },
            db,
        )),
        dir,
    };
    harness.create(sales_app()).await;
    harness.create(sales_table("SALES_Customer")).await;
    harness
        .create(json!({"kind":"form","name":"SALES_CustomerForm","app":"sales","model":"Custom","layer":"CUS","table":"SALES_Customer"}))
        .await;
    harness
        .create(json!({"kind":"menu","name":"SALES_Menu","app":"sales","model":"Custom","layer":"CUS","items":[{"id":"c","label":"Customers","target":{"type":"form","name":"SALES_CustomerForm"}}]}))
        .await;
    harness
}

fn access(open: bool, customize: bool) -> Value {
    json!([{"appName":"sales","canOpen":open,"canCustomize":customize}])
}

#[tokio::test]
async fn an_openable_app_without_a_visible_menu_is_listed_and_leaks_nothing() {
    let h = harness().await;
    for customize in [false, true] {
        let (status, body) = h.grant(json!([]), access(true, customize)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let meta = h.metadata().await;
        assert_eq!(
            meta["apps"],
            json!([{"name":"sales","label":"Sales","menus":[]}]),
            "{meta}"
        );
        let text = meta.to_string();
        for hidden in ["SALES_Customer", "SALES_CustomerForm", "secretfield"] {
            assert!(!text.contains(hidden), "{hidden} leaked: {text}");
        }
    }
    // Customize without Open is not an openable app.
    h.grant(json!([]), access(false, true)).await;
    let meta = h.metadata().await;
    assert_eq!(meta["apps"], json!([]), "{meta}");
    assert_eq!(meta["customizeApps"], json!(["sales"]), "{meta}");
}

#[tokio::test]
async fn artifact_names_cannot_contain_a_colon() {
    let h = harness().await;
    for artifact in [
        json!({"kind":"role","name":"sales:admin","app":"sales","model":"Custom","layer":"CUS","privileges":[]}),
        json!({"kind":"app","name":"sales:admin","models":[{"name":"Custom","layer":"CUS"}]}),
        sales_table("SALES:Customer"),
    ] {
        let (status, body) = h
            .send("POST", "/api/designer/artifacts", 1, Some(artifact.clone()))
            .await;
        assert!(status.is_client_error(), "{artifact} => {status} {body}");
    }
}

#[tokio::test]
async fn only_a_loaded_app_has_an_admin_role_and_only_the_owner_assigns_it() {
    let h = harness().await;
    for unknown in ["stock:admin", "system:admin", ":admin", "SALES:admin"] {
        let (status, body) = h.grant(json!([unknown]), json!([])).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unknown}: {body}");
    }
    let (status, body) = h
        .send(
            "PATCH",
            &format!("{USERS}/2"),
            2,
            Some(json!({"roles":["sales:admin"]})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(h.role_rows().is_empty());
    let (status, body) = h.grant(json!(["sales:admin"]), json!([])).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["roles"], json!(["sales:admin"]));
}

#[tokio::test]
async fn app_admin_opens_the_app_covers_new_screens_and_never_customizes() {
    let h = harness().await;
    h.grant(json!(["sales:admin"]), json!([])).await;
    let meta = h.metadata().await;
    assert_eq!(meta["apps"][0]["name"], "sales", "{meta}");
    assert_eq!(meta["apps"][0]["menus"][0]["name"], "SALES_Menu", "{meta}");
    assert_eq!(meta["forms"][0]["name"], "SALES_CustomerForm", "{meta}");
    assert_eq!(meta["customizeApps"], json!([]), "{meta}");
    assert_eq!(meta["capabilities"]["designer"], false, "{meta}");
    assert_eq!(
        meta["tables"][0]["allowed"],
        json!({"create": true, "update": true, "delete": true}),
        "{meta}"
    );

    // A table added later needs no edit of any role.
    h.create(sales_table("SALES_Order")).await;
    let (status, body) = h
        .send(
            "POST",
            "/api/data/SALES_Order",
            2,
            Some(json!({"secretfield":"x"})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // A menu item of the app can be a favourite.
    let (status, body) = h
        .send(
            "PUT",
            "/api/navigation/favorites/SALES_Menu/c",
            2,
            Some(json!({"favorite":true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // No framework table, and no role catalog or designer.
    for path in [
        "/api/data/FW_Account",
        "/api/data/FW_UserRole",
        "/api/system/security/catalog",
    ] {
        let (status, body) = h.send("GET", path, 2, None).await;
        assert!(status.is_client_error(), "{path} => {status} {body}");
    }
}

#[tokio::test]
async fn the_catalog_and_the_explanation_name_the_role() {
    let h = harness().await;
    h.create(json!({"kind":"role","name":"SALES_User","app":"sales","model":"Custom","layer":"CUS","privileges":[]}))
        .await;
    let (status, catalog) = h.send("GET", "/api/system/security/catalog", 1, None).await;
    assert_eq!(status, StatusCode::OK, "{catalog}");
    let admins: Vec<&Value> = catalog["roles"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|role| role["builtIn"] == true)
        .collect();
    assert_eq!(admins.len(), 1, "{catalog}");
    assert_eq!(admins[0]["name"], "sales:admin");
    assert_eq!(admins[0]["label"], "Sales Admin");
    assert_eq!(admins[0]["app"], "sales");
    // The user editor warns about an open app without a role, so it needs the app.
    assert!(
        catalog["roles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|role| role["name"] == "SALES_User" && role["app"] == "sales"),
        "{catalog}"
    );

    h.grant(json!(["sales:admin"]), json!([])).await;
    let (status, explained) = h
        .send(
            "GET",
            "/api/system/security/explain?account=2&app=sales",
            1,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{explained}");
    let texts: Vec<&str> = explained["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|reason| reason["text"].as_str())
        .collect();
    for wanted in [
        "can open sales because role sales:admin",
        "can read SALES_Customer because role sales:admin",
    ] {
        assert!(
            texts.iter().any(|text| text.contains(wanted)),
            "{wanted}: {texts:?}"
        );
    }
    assert_eq!(explained["warnings"], json!([]), "{explained}");
}

async fn delete_app(h: &Harness, by_change_set: bool) {
    if !by_change_set {
        let (status, body) = h
            .send("DELETE", "/api/designer/artifacts/app/sales", 1, None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        return;
    }
    let (_, snapshot) = h.send("GET", "/api/designer/snapshot", 1, None).await;
    let operations: Vec<Value> = [
        ("menu", "SALES_Menu"),
        ("form", "SALES_CustomerForm"),
        ("table", "SALES_Customer"),
        ("app", "sales"),
    ]
    .iter()
    .map(|(kind, name)| {
        let mut operation = json!({"op":"delete","kind":kind,"name":name});
        // An app manifest has no `app` of its own.
        if *kind != "app" {
            operation["app"] = json!("sales");
        }
        operation
    })
    .collect();
    let (status, preview) = h
        .send(
            "POST",
            "/api/designer/change-sets/validate",
            1,
            Some(json!({"version":1,"baseRevision":snapshot["revision"],"source":"designer","operations":operations})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let (status, body) = h
        .send(
            "POST",
            "/api/designer/change-sets/apply",
            1,
            Some(json!({"previewId":preview["previewId"],"confirmation":true,"confirmHighRisk":true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn deleting_an_app_removes_its_admin_role_rows() {
    for by_change_set in [false, true] {
        let h = harness().await;
        h.create(json!({"kind":"app","name":"stock","models":[{"name":"Custom","layer":"CUS"}]}))
            .await;
        let (status, body) = h
            .grant(json!(["sales:admin", "stock:admin"]), json!([]))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        delete_app(&h, by_change_set).await;
        assert_eq!(h.role_rows(), ["stock:admin"], "{by_change_set}");
        h.create(sales_app()).await;
        let meta = h.metadata().await;
        assert!(!meta.to_string().contains("sales"), "{meta}");
    }
}

/// Open, Customize and the app's own roles end with the app too. Other apps keep theirs.
#[tokio::test]
async fn deleting_an_app_ends_every_grant_on_it() {
    let h = harness().await;
    h.create(json!({"kind":"app","name":"stock","models":[{"name":"Custom","layer":"CUS"}]}))
        .await;
    for (app, role) in [("sales", "SALES_User"), ("stock", "STOCK_User")] {
        h.create(json!({"kind":"role","name":role,"app":app,"model":"Custom","layer":"CUS","privileges":[]}))
            .await;
    }
    let grant = |app: &str| json!({"appName":app,"canOpen":true,"canCustomize":true});
    let (status, body) = h
        .grant(
            json!(["SALES_User", "STOCK_User"]),
            json!([grant("sales"), grant("stock")]),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = h
        .send("DELETE", "/api/designer/artifacts/app/sales", 1, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.create(sales_app()).await;
    let meta = h.metadata().await;
    assert_eq!(meta["customizeApps"], json!(["stock"]), "{meta}");
    assert!(!meta.to_string().contains("sales"), "{meta}");
    assert_eq!(h.role_rows(), ["STOCK_User"]);
}

/// A 1.0.x runner does not remove the rows, so a rollback can leave some behind.
#[tokio::test]
async fn a_new_app_never_inherits_left_over_admin_rows() {
    let h = harness().await;
    h.sql()
        .execute(
            "INSERT INTO FW_UserRole(account_id, role) VALUES(2,'stock:admin')",
            [],
        )
        .unwrap();
    h.create(json!({"kind":"app","name":"stock","models":[{"name":"Custom","layer":"CUS"}]}))
        .await;
    assert!(h.role_rows().is_empty(), "{:?}", h.role_rows());
}

/// A screen of the app over a table of a dependency app gives none of its rows.
#[tokio::test]
async fn an_own_screen_over_a_dependency_table_gives_no_rows() {
    let h = harness().await;
    h.create(json!({"kind":"app","name":"base","models":[{"name":"Custom","layer":"CUS"}]}))
        .await;
    h.create(json!({"kind":"table","name":"BASE_Unit","app":"base","model":"Custom","layer":"CUS","fields":[{"name":"name","type":"string"}]}))
        .await;
    let mut app = sales_app();
    app["dependsOn"] = json!(["base"]);
    let (status, body) = h
        .send("PUT", "/api/designer/artifacts/app/sales", 1, Some(app))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    h.create(json!({"kind":"view","name":"SALES_Units","app":"sales","model":"Custom","layer":"CUS","source":{"table":"BASE_Unit","alias":"u"},"columns":[{"name":"name","expression":{"type":"field","ref":"u.name"}}]}))
        .await;
    h.create(json!({"kind":"report","name":"SALES_UnitList","app":"sales","model":"Custom","layer":"CUS","dataSource":"BASE_Unit","bands":[{"kind":"detail","height":20,"elements":[]}]}))
        .await;
    h.grant(json!(["sales:admin"]), json!([])).await;
    for path in [
        "/api/data/BASE_Unit",
        "/api/views/SALES_Units/data",
        "/api/report/SALES_UnitList/pdf",
    ] {
        let (status, body) = h.send("GET", path, 2, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path} => {body}");
    }
    let meta = h.metadata().await.to_string();
    for hidden in ["BASE_Unit", "SALES_Units", "SALES_UnitList"] {
        assert!(!meta.contains(hidden), "{hidden}: {meta}");
    }
}

#[tokio::test]
async fn deleting_a_role_while_keeping_its_app_removes_its_assignments() {
    let h = harness().await;
    h.create(json!({"kind":"role","name":"SALES_User","app":"sales","model":"Custom","layer":"CUS","privileges":[]})).await;
    let (status, response) = h
        .grant(json!(["SALES_User", "sales:admin"]), json!([]))
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let (status, response) = h
        .send("DELETE", "/api/designer/artifacts/role/SALES_User", 1, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(h.role_rows(), ["sales:admin"]);
}

fn note_table() -> Value {
    sales_table("SALES_Note")
}

#[tokio::test]
async fn an_app_admin_customizes_only_with_the_option() {
    let h = harness().await;
    let admin = json!(["sales:admin"]);
    let (status, body) = h.grant(admin.clone(), json!([])).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["appAccess"], json!([]));
    let (status, body) = h
        .send("POST", "/api/designer/artifacts", 2, Some(note_table()))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, body) = h.grant(admin.clone(), access(true, true)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["roles"], admin);
    assert_eq!(body["appAccess"], access(true, true));
    let (status, body) = h
        .send("POST", "/api/designer/artifacts", 2, Some(note_table()))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, explained) = h
        .send(
            "GET",
            "/api/system/security/explain?account=2&app=sales",
            1,
            None,
        )
        .await;
    assert!(
        explained.to_string().contains("can customize sales"),
        "{explained}"
    );
    let (_, review) = h
        .send("GET", "/api/system/security/customize-review", 1, None)
        .await;
    assert_eq!(review["data"][0]["appName"], "sales", "{review}");
    assert_eq!(review["data"][0]["modifiedBy"], "1@example.test");
    let audited: i64 = h
        .sql()
        .query_row(
            "SELECT count(*) FROM FW_Audit WHERE operation='security.users.update' AND account_id=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(audited >= 1);

    // Neither to themselves nor to anybody else: account administration is the Master Admin's.
    for path in [format!("{USERS}/2"), format!("{USERS}/1")] {
        let (status, body) = h
            .send(
                "PATCH",
                &path,
                2,
                Some(json!({"appAccess": access(true, true)})),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    let (status, _) = h
        .send(
            "POST",
            USERS,
            2,
            Some(
                json!({"email":"3@example.test","password":"long-enough-password",
                        "roles":["sales:admin"],"appAccess":access(true,true)}),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn removing_the_admin_role_takes_customize_unless_the_request_keeps_it() {
    let h = harness().await;
    for (open, left) in [(true, access(true, false)), (false, json!([]))] {
        h.grant(json!(["sales:admin"]), access(open, true)).await;
        let (status, body) = h.roles_only(json!([])).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["appAccess"], left, "{body}");
    }
    // The revocation is on record.
    let revoked: i64 = h
        .sql()
        .query_row(
            "SELECT count(*) FROM FW_AccessRevocation WHERE account_id=2 AND app='sales'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(revoked >= 1);
    // Stating app access keeps it; a role change that keeps the admin role does too.
    h.grant(json!(["sales:admin"]), access(true, true)).await;
    let (_, body) = h.roles_only(json!(["sales:admin"])).await;
    assert_eq!(body["appAccess"], access(true, true), "{body}");
    let (_, body) = h.grant(json!([]), access(true, true)).await;
    assert_eq!(body["appAccess"], access(true, true), "{body}");
}
