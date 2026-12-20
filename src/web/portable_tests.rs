//! Portable cores, previewed version changes and the designer's core review,
//! end to end against a real database.
use super::{
    COOKIE, Context, Runtime, api, db,
    db::{Action, Result},
    layers::{self, Layer},
    operator, portable,
    records::Request as Data,
};
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, header},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

pub(super) struct Lab {
    pub(super) db: Connection,
    pub(super) c: Context,
    pub(super) path: PathBuf,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub(super) fn context(env: &str) -> Context {
    Context {
        env: env.into(),
        origin: "https://demo.test:8443".into(),
        instance: "demo".into(),
    }
}

impl Lab {
    pub(super) fn new() -> Self {
        let c = context("DEV");
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let db = db::open(&path, &c, true).unwrap();
        Self { db, c, path }
    }
    pub(super) fn session(&mut self, user: &str, role: &str, app: &str) -> String {
        let key = db::issue(&mut self.db, &self.c, user, role, app).unwrap();
        db::login(&mut self.db, &key).unwrap()
    }
    pub(super) fn run(&mut self, token: &str, action: Action) -> Result<Value> {
        db::scoped(&mut self.db, &self.c, token, action, None, None)
    }
    pub(super) fn get(&mut self, token: &str) -> Value {
        self.run(token, Action::Read).unwrap()
    }
    pub(super) fn data(&mut self, token: &str, request: Data) -> Value {
        self.run(token, Action::Data(request)).unwrap()
    }
    pub(super) fn record(&mut self, token: &str, values: Value) -> Value {
        let revision = self.get(token)["revision"].clone();
        let change = json!({"op":"create","revision":revision,"values":values});
        self.data(token, Data::Change(change.to_string().into_bytes()))["id"].clone()
    }
    pub(super) fn delete(&mut self, token: &str, id: &Value) {
        let revision = self.get(token)["revision"].clone();
        let change = json!({"op":"delete","revision":revision,"id":id,"version":1});
        self.data(token, Data::Change(change.to_string().into_bytes()));
    }
    pub(super) fn view(&mut self, token: &str, sort: Value, filter: Value) -> Value {
        let view = json!({"op":"create","name":"v","q":"","sort":{"by":sort,"dir":"asc"},
            "filter":filter});
        self.data(token, Data::ChangeView(view.to_string().into_bytes()))["id"].clone()
    }
    pub(super) fn drop_view(&mut self, token: &str, id: &Value) {
        let change = json!({"op":"delete","id":id});
        self.data(token, Data::ChangeView(change.to_string().into_bytes()));
    }
    pub(super) fn publish(&mut self, core: &Value) -> Result<Value> {
        operator::publish(&mut self.db, &self.c, core.to_string().as_bytes())
    }
    pub(super) fn export(&mut self, core: &str, version: i64) -> Result<Value> {
        portable::export(&mut self.db, &self.c, core, version)
            .map(|text| serde_json::from_str(&text).unwrap())
    }
    pub(super) fn import(&mut self, package: &Value) -> Result<Value> {
        portable::import(&mut self.db, &self.c, package.to_string().as_bytes())
    }
    pub(super) fn preview(&mut self, app: &str, version: i64) -> Result<Value> {
        operator::change_preview(&mut self.db, &self.c, app, "asset", version)
    }
    pub(super) fn apply(&mut self, preview: &Value) -> Result<Value> {
        operator::change_apply(&mut self.db, &self.c, preview["token"].as_str().unwrap())
    }
    pub(super) fn change(&mut self, app: &str, version: i64) -> Result<Value> {
        let preview = self.preview(app, version)?;
        self.apply(&preview)
    }
    pub(super) fn review(&mut self, token: &str, body: &str) -> Result<Value> {
        self.run(token, Action::CoreReview(body.as_bytes().to_vec()))
    }
    pub(super) fn query(&self, sql: &str) -> Vec<String> {
        let mut stmt = self.db.prepare(sql).unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }
    /// Everything a refusal or a read must leave alone.
    pub(super) fn dump(&self) -> Vec<String> {
        [
            "SELECT app||body FROM forms ORDER BY app",
            "SELECT app||revision||body FROM form_history ORDER BY app,revision",
            "SELECT app||id||version||form_revision||body FROM records ORDER BY id",
            "SELECT app||name||query FROM saved_views ORDER BY id",
            "SELECT app||core||version FROM bindings ORDER BY app",
            "SELECT app||layer||body FROM overlays ORDER BY app,layer",
            "SELECT name||version||body FROM cores ORDER BY name,version",
            "SELECT name||lineage FROM core_lineages ORDER BY name",
            "SELECT id||action FROM events ORDER BY id",
        ]
        .iter()
        .flat_map(|sql| self.query(sql))
        .collect()
    }
}

pub(super) fn asset(version: i64) -> Value {
    let mut core = json!({"core":"asset","version":version,"title":"Asset","fields":[
        {"key":"serial","label":"Serial","kind":"text","required":false},
        {"key":"state","label":"State","kind":"choice","required":false,"options":["New","Used"]}]});
    if version > 1 {
        core["fields"][1]["options"] = json!(["New", "Used", "Retired"]);
        core["fields"]
            .as_array_mut()
            .unwrap()
            .push(json!({"key":"bought","label":"Bought","kind":"date","required":false}));
    }
    core
}

pub(super) fn status<T: std::fmt::Debug>(result: Result<T>) -> (u16, &'static str) {
    let error = result.unwrap_err();
    (error.0, error.1)
}

#[test]
fn a_package_carries_only_the_lineage_and_installs_once() {
    let mut source = Lab::new();
    let alice = source.session("alice", "designer", "inventory");
    source.record(&alice, json!(["secret-record"]));
    source.publish(&asset(1)).unwrap();
    source.publish(&asset(2)).unwrap();
    source.change("inventory", 2).unwrap();

    let first = source.export("asset", 1).unwrap();
    let both = source.export("asset", 2).unwrap();
    assert_eq!(both.as_object().unwrap().len(), 4);
    assert_eq!(both["format"], "formalys.core.v2");
    assert_eq!(both["core"], "asset");
    assert_eq!(both["lineage"].as_str().unwrap().len(), 64);
    assert_eq!(both["lineage"], first["lineage"]);
    assert_eq!(both["versions"], json!([asset(1), asset(2)]));
    assert_eq!(first["versions"], json!([asset(1)]));
    assert!(!both.to_string().contains("secret-record"));
    assert_eq!(source.export("asset", 3).unwrap_err().0, 404);
    assert_eq!(source.export("other", 1).unwrap_err().0, 404);
    // The exporting instance accepts its own package as a retry.
    assert_eq!(source.import(&both).unwrap()["added"], json!([]));

    let mut target = Lab::new();
    assert_eq!(target.import(&first).unwrap()["added"], json!([1]));
    assert_eq!(target.import(&both).unwrap()["added"], json!([2]));
    let installed = target.dump();
    // Exact retries and older packages add nothing, not even audit rows.
    for package in [&both, &first] {
        assert_eq!(target.import(package).unwrap()["added"], json!([]));
    }
    assert_eq!(target.dump(), installed);
    assert_eq!(target.export("asset", 2).unwrap(), both);
    assert!(target.query("SELECT app FROM bindings").is_empty());
    // A later local publication keeps the lineage.
    let mut third = asset(2);
    third["version"] = json!(3);
    target.publish(&third).unwrap();
    assert_eq!(
        target.export("asset", 3).unwrap()["lineage"],
        both["lineage"]
    );
}

#[test]
fn independent_reused_conflicting_and_diverged_lineages_are_refused() {
    let mut source = Lab::new();
    source.publish(&asset(1)).unwrap();
    source.publish(&asset(2)).unwrap();
    let package = source.export("asset", 2).unwrap();

    // Same name, published independently: with and without a lineage yet.
    let mut independent = Lab::new();
    independent.publish(&asset(1)).unwrap();
    let before = independent.dump();
    assert_eq!(
        status(independent.import(&package)),
        (409, "an independent core with this name exists")
    );
    assert_eq!(independent.dump(), before);
    independent
        .db
        .execute_batch("DROP TRIGGER core_lineages_keep_delete; DELETE FROM core_lineages;")
        .unwrap();
    assert_eq!(
        status(independent.import(&package)),
        (409, "an independent core with this name exists")
    );

    let mut target = Lab::new();
    target.import(&package).unwrap();
    let edited = |edit: &dyn Fn(&mut Value)| {
        let mut p = package.clone();
        edit(&mut p);
        p
    };
    let renamed = edited(&|p| {
        p["core"] = json!("renamed");
        for v in p["versions"].as_array_mut().unwrap() {
            v["core"] = json!("renamed");
        }
    });
    let conflicting = edited(&|p| p["versions"][1]["title"] = json!("Changed"));
    // Version 3 in place of 2, and an extra version between them.
    let skipped = edited(&|p| p["versions"][1]["version"] = json!(3));
    let before = target.dump();
    for (bad, reason) in [
        (&renamed, "lineage already belongs to another core"),
        (
            &conflicting,
            "core version conflicts with the installed one",
        ),
        (&skipped, "core lineage has diverged"),
    ] {
        assert_eq!(status(target.import(bad)), (409, reason));
    }
    assert_eq!(target.dump(), before);
}

#[test]
fn a_package_must_be_strict_compatible_and_bounded() {
    let mut source = Lab::new();
    source.publish(&asset(1)).unwrap();
    source.publish(&asset(2)).unwrap();
    let package = source.export("asset", 2).unwrap();
    let mut target = Lab::new();
    let empty = target.dump();
    let edited = |edit: &dyn Fn(&mut Value)| {
        let mut p = package.clone();
        edit(&mut p);
        p
    };
    for bad in [
        edited(&|p| p["format"] = json!("formalys.core.v1")),
        edited(&|p| p["lineage"] = json!("A".repeat(64))),
        edited(&|p| p["lineage"] = json!("a".repeat(63))),
        edited(&|p| p["records"] = json!([])),
        edited(&|p| p["versions"] = json!([])),
        edited(&|p| p["core"] = json!("other")),
        edited(&|p| p["versions"][0]["grants"] = json!([])),
        edited(&|p| p["versions"][0]["fields"][0]["options"] = json!(null)),
        edited(&|p| p["versions"][0] = json!(["asset", 1, "Asset", []])),
        edited(&|p| p["versions"][0]["version"] = json!(2)),
        edited(&|p| p["versions"].as_array_mut().unwrap().reverse()),
        // Incompatible with its predecessor.
        edited(&|p| p["versions"][1]["fields"][0]["kind"] = json!("number")),
        edited(&|p| p["versions"][1]["fields"][2]["required"] = json!(true)),
    ] {
        assert_eq!(target.import(&bad).unwrap_err().0, 422, "{bad}");
    }
    let twice = package
        .to_string()
        .replacen('{', r#"{"format":"formalys.core.v2","#, 1);
    let import = |lab: &mut Lab, bytes: &[u8]| portable::import(&mut lab.db, &lab.c, bytes);
    assert_eq!(import(&mut target, twice.as_bytes()).unwrap_err().0, 422);
    let huge = vec![b' '; portable::MAX_BYTES + 1];
    assert_eq!(import(&mut target, &huge).unwrap_err().0, 413);
    // At the limit itself a bad package is judged by its content, not its size.
    let mut full = edited(&|p| p["records"] = json!([]))
        .to_string()
        .into_bytes();
    full.resize(portable::MAX_BYTES, b' ');
    assert_eq!(import(&mut target, &full).unwrap_err().0, 422);
    let many = edited(&|p| {
        p["versions"] = (1..=129)
            .map(|n| {
                let mut v = asset(1);
                v["version"] = json!(n);
                v
            })
            .collect()
    });
    assert_eq!(target.import(&many).unwrap_err().0, 413);
    // DEV only, both directions.
    for env in ["UAT", "PROD"] {
        target.c.env = env.into();
        assert_eq!(target.import(&package).unwrap_err().0, 403);
        source.c.env = env.into();
        assert_eq!(source.export("asset", 1).unwrap_err().0, 403);
    }
    assert_eq!(target.dump(), empty);
}

/// A valid single-version core whose compact JSON is exactly `bytes` long.
fn sized(bytes: usize) -> Value {
    let option = |n: usize| format!("{n:02}{}", "x".repeat(78));
    let fields: Vec<Value> = (0..13)
        .map(|n| {
            json!({"key":format!("f{n}"),"label":format!("Field {n}"),"kind":"choice",
                "required":false,"options":(0..30).map(option).collect::<Vec<_>>()})
        })
        .collect();
    let mut core = json!({"core":"asset","version":1,"title":"Asset","fields":fields});
    let mut excess = core.to_string().len().checked_sub(bytes).unwrap();
    for field in core["fields"].as_array_mut().unwrap() {
        for value in field["options"].as_array_mut().unwrap() {
            // The two digits stay, so shortened options remain distinct.
            let text = value.as_str().unwrap();
            let cut = excess.min(text.len() - 2);
            *value = json!(text[..text.len() - cut]);
            excess -= cut;
        }
    }
    assert_eq!(core.to_string().len(), bytes);
    core
}

#[test]
fn a_version_over_32_kib_is_refused_whole() {
    let mut target = Lab::new();
    let empty = target.dump();
    let package = |core: Value| {
        json!({"format":"formalys.core.v2","lineage":"a".repeat(64),"core":"asset",
            "versions":[core]})
    };
    let over = package(sized(layers::MAX_CORE_BYTES + 1));
    assert_eq!(status(target.import(&over)), (422, "invalid core package"));
    assert_eq!(target.dump(), empty);
    // One byte less is accepted, so only the size was wrong.
    let at = package(sized(layers::MAX_CORE_BYTES));
    assert_eq!(target.import(&at).unwrap()["added"], json!([1]));
}

#[test]
fn a_package_of_128_versions_installs_once() {
    // Version numbers need only increase, so leave gaps.
    let numbers: Vec<i64> = (1..=128).map(|n| n * 3).collect();
    let versions: Vec<Value> = numbers
        .iter()
        .map(|&n| {
            let mut core = asset(1);
            core["version"] = json!(n);
            core
        })
        .collect();
    let package = json!({"format":"formalys.core.v2","lineage":"a".repeat(64),"core":"asset",
        "versions":versions});
    let mut target = Lab::new();
    assert_eq!(target.import(&package).unwrap()["added"], json!(numbers));
    let installed = target.dump();
    assert_eq!(target.import(&package).unwrap()["added"], json!([]));
    assert_eq!(target.dump(), installed);
    assert_eq!(target.export("asset", 384).unwrap(), package);
}

#[test]
fn an_existing_schema_8_core_migrates_and_gets_one_lineage_on_first_export() {
    let mut lab = Lab::new();
    lab.publish(&asset(1)).unwrap();
    lab.db
        .execute_batch(
            "DROP TABLE sso_links; DROP TABLE change_previews; DROP TABLE core_lineages; PRAGMA user_version=8;",
        )
        .unwrap();
    lab.db = db::open(&lab.path, &lab.c, false).unwrap();
    assert!(lab.query("SELECT name FROM core_lineages").is_empty());
    let first = lab.export("asset", 1).unwrap();
    assert_eq!(lab.export("asset", 1).unwrap(), first);
    for sql in [
        "UPDATE core_lineages SET name='x'",
        "DELETE FROM core_lineages",
    ] {
        assert!(lab.db.execute(sql, []).is_err(), "{sql}");
    }
}

#[test]
fn a_change_token_binds_upgrades_and_rolls_back_once() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&asset(1)).unwrap();
    lab.publish(&asset(2)).unwrap();
    lab.record(&alice, json!(["widget"]));

    let untouched = lab.dump();
    let bind = lab.preview("inventory", 1).unwrap();
    assert_eq!(bind["impact"]["from_version"], 0);
    assert_eq!(bind["impact"]["added"].as_array().unwrap().len(), 2);
    assert_eq!(lab.dump(), untouched);
    assert_eq!(lab.apply(&bind).unwrap()["revision"], 2);
    assert_eq!(lab.apply(&bind).unwrap_err().0, 409);
    lab.change("inventory", 2).unwrap();

    // A DEV overlay and a saved view that the rollback must not touch.
    let mut dev = lab.run(&alice, Action::ReadLayer(Layer::Dev)).unwrap();
    dev["fields"][0]["label"] = json!("Thing");
    let body = json!({"revision":dev["revision"],"title":dev["title"],"fields":dev["fields"]});
    lab.run(
        &alice,
        Action::SaveLayer(Layer::Dev, body.to_string().into_bytes()),
    )
    .unwrap();
    lab.view(&alice, json!(0), json!({"field":2,"value":"Used"}));
    let records = lab.query("SELECT body FROM records");
    let overlays = lab.query("SELECT layer||body FROM overlays ORDER BY layer");
    let views = lab.query("SELECT query FROM saved_views");
    let history = lab.query("SELECT revision||body FROM form_history ORDER BY revision");

    let back = lab.preview("inventory", 1).unwrap();
    let impact = &back["impact"];
    assert_eq!(impact["removed"][0]["id"], "isv.asset.bought");
    assert_eq!(
        impact["options_removed"],
        json!([{"id":"isv.asset.state","options":["Retired"]}])
    );
    let done = lab.apply(&back).unwrap();
    assert_eq!(done["applied"], back["impact"]);
    let form = lab.get(&alice);
    assert_eq!(form["layers"]["version"], 1);
    assert_eq!(form["fields"].as_array().unwrap().len(), 3);
    assert_eq!(form["fields"][0]["label"], "Thing");
    assert_eq!(lab.query("SELECT body FROM records"), records);
    assert_eq!(
        lab.query("SELECT layer||body FROM overlays ORDER BY layer"),
        overlays
    );
    assert_eq!(lab.query("SELECT query FROM saved_views"), views);
    let now = lab.query("SELECT revision||body FROM form_history ORDER BY revision");
    assert_eq!(now[..history.len()], history[..]);
    assert_eq!(now.len(), history.len() + 1);
    assert_eq!(
        lab.query("SELECT action||target FROM events WHERE action LIKE 'core.%' AND app='inventory' ORDER BY id"),
        ["core.bindasset@1", "core.upgradeasset@2", "core.rollbackasset@1"]
    );
    assert_eq!(
        status(lab.preview("inventory", 1)),
        (409, "app is already at this core version")
    );
    assert_eq!(lab.preview("inventory", 9).unwrap_err().0, 404);
    // The forward-only commands still refuse to go back.
    lab.change("inventory", 2).unwrap();
    assert_eq!(
        operator::preview(&mut lab.db, "inventory", "asset", 1)
            .unwrap_err()
            .0,
        409
    );
}

#[test]
fn a_rollback_refuses_to_strand_records_views_or_overlays() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&asset(1)).unwrap();
    lab.publish(&asset(2)).unwrap();
    lab.change("inventory", 2).unwrap();
    // Item, Serial, State, Bought.
    let refused = |lab: &mut Lab, reason: &str| {
        let before = lab.dump();
        assert_eq!(status(lab.preview("inventory", 1)), (409, reason));
        assert_eq!(lab.dump(), before);
    };
    let dated = lab.record(&alice, json!(["a", null, null, "2026-01-01"]));
    refused(&mut lab, "records store values in a removed field");
    lab.delete(&alice, &dated);
    let retired = lab.record(&alice, json!(["b", null, "Retired", null]));
    refused(&mut lab, "records store a removed option");
    lab.delete(&alice, &retired);
    let by_field = lab.view(&alice, json!(3), Value::Null);
    refused(&mut lab, "a saved view uses a removed field");
    lab.drop_view(&alice, &by_field);
    let by_option = lab.view(&alice, json!("id"), json!({"field":2,"value":"Retired"}));
    refused(&mut lab, "a saved view uses a removed option");
    lab.drop_view(&alice, &by_option);
    // An overlay override of a field version 1 lacks.
    let mut dev = lab.run(&alice, Action::ReadLayer(Layer::Dev)).unwrap();
    dev["fields"][3]["label"] = json!("Purchased");
    let body = json!({"revision":dev["revision"],"title":dev["title"],"fields":dev["fields"]});
    lab.run(
        &alice,
        Action::SaveLayer(Layer::Dev, body.to_string().into_bytes()),
    )
    .unwrap();
    refused(&mut lab, "a layer overrides a missing field");
}

#[test]
fn an_option_the_app_also_adds_survives_a_rollback_with_its_records() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&asset(1)).unwrap();
    lab.publish(&asset(2)).unwrap();
    lab.change("inventory", 1).unwrap();
    let mut dev = lab.run(&alice, Action::ReadLayer(Layer::Dev)).unwrap();
    dev["fields"][2]["options"] = json!(["New", "Used", "Retired"]);
    let body = json!({"revision":dev["revision"],"title":dev["title"],"fields":dev["fields"]});
    lab.run(
        &alice,
        Action::SaveLayer(Layer::Dev, body.to_string().into_bytes()),
    )
    .unwrap();
    lab.change("inventory", 2).unwrap();
    lab.record(&alice, json!(["b", null, "Retired", null]));
    let done = lab.change("inventory", 1).unwrap();
    assert_eq!(done["applied"]["options_removed"], json!([]));
    assert_eq!(
        lab.get(&alice)["fields"][2]["options"],
        json!(["New", "Used", "Retired"])
    );
}

#[test]
fn a_stale_expired_or_failed_change_publishes_nothing() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&asset(1)).unwrap();
    lab.publish(&asset(2)).unwrap();
    lab.change("inventory", 1).unwrap();

    // A new record changes the impact; the refused token is spent.
    let seen = lab.preview("inventory", 2).unwrap();
    lab.record(&alice, json!(["widget", null, null]));
    let before = lab.dump();
    assert_eq!(
        status(lab.apply(&seen)),
        (409, "app changed since the preview, preview again")
    );
    assert_eq!(lab.dump(), before);
    assert!(lab.query("SELECT app FROM change_previews").is_empty());

    // A newer preview replaces the older one.
    let old = lab.preview("inventory", 2).unwrap();
    let new = lab.preview("inventory", 2).unwrap();
    assert_eq!(lab.apply(&old).unwrap_err().0, 409);

    lab.db
        .execute("UPDATE change_previews SET expires=unixepoch()", [])
        .unwrap();
    assert_eq!(lab.apply(&new).unwrap_err().0, 409);

    // A rollback that became unsafe after its preview.
    lab.change("inventory", 2).unwrap();
    let back = lab.preview("inventory", 1).unwrap();
    let view = lab.view(&alice, json!(3), Value::Null);
    let before = lab.dump();
    assert_eq!(
        status(lab.apply(&back)),
        (409, "a saved view uses a removed field")
    );
    assert_eq!(lab.dump(), before);
    lab.drop_view(&alice, &view);

    // Storage failure keeps the app and the token.
    let back = lab.preview("inventory", 1).unwrap();
    for table in ["form_history", "events"] {
        lab.db
            .execute_batch(&format!(
                "CREATE TRIGGER broken BEFORE INSERT ON {table}
                BEGIN SELECT RAISE(ABORT,'fail'); END;"
            ))
            .unwrap();
        let before = lab.dump();
        assert_eq!(lab.apply(&back).unwrap_err().0, 500);
        assert_eq!(lab.dump(), before, "{table}");
        lab.db.execute_batch("DROP TRIGGER broken").unwrap();
    }
    lab.c.env = "UAT".into();
    assert_eq!(lab.apply(&back).unwrap_err().0, 403);
    assert_eq!(lab.preview("inventory", 1).unwrap_err().0, 403);
    lab.c.env = "DEV".into();
    lab.apply(&back).unwrap();
}

#[test]
fn review_is_a_read_only_look_at_the_own_core_for_dev_designers() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    let olga = lab.session("olga", "designer", "orders");
    assert_eq!(
        status(lab.review(&alice, "{}")),
        (409, "form is not layered")
    );
    lab.publish(&asset(1)).unwrap();
    lab.publish(&asset(2)).unwrap();
    lab.publish(&json!({"core":"secret","version":1,"title":"Secret","fields":asset(1)["fields"]}))
        .unwrap();
    lab.change("inventory", 1).unwrap();
    lab.change("orders", 2).unwrap();
    let viewer = lab.session("bob", "viewer", "inventory");
    let admin = lab.session("boss", "app-admin", "inventory");
    let pending = lab.preview("inventory", 2).unwrap();
    let before = lab.dump();

    assert_eq!(
        lab.review(&alice, "{}").unwrap(),
        json!({"core":"asset","current_version":1,"versions":[1,2]})
    );
    let up = lab.review(&alice, r#"{"version":2}"#).unwrap();
    assert_eq!(up["impact"], pending["impact"]);
    let same = lab.review(&alice, r#"{"version":1}"#).unwrap();
    for key in [
        "added",
        "removed",
        "relabelled",
        "options_added",
        "options_removed",
    ] {
        assert_eq!(same["impact"][key], json!([]), "{key}");
    }
    let text = up.to_string();
    assert!(!text.contains("orders") && !text.contains("secret") && !text.contains("token"));
    assert_eq!(lab.review(&olga, "{}").unwrap()["current_version"], 2);
    assert_eq!(lab.review(&alice, r#"{"version":9}"#).unwrap_err().0, 404);
    for body in [
        "",
        "[]",
        "[2]",
        "null",
        r#"{"version":null}"#,
        r#"{"version":"2"}"#,
        r#"{"version":2,"app":"orders"}"#,
        r#"{"version":2,"version":2}"#,
        r#"{"core":"secret"}"#,
    ] {
        assert_eq!(lab.review(&alice, body).unwrap_err().0, 422, "{body}");
    }
    for token in [&viewer, &admin] {
        assert_eq!(lab.review(token, "{}").unwrap_err().0, 403);
    }
    for env in ["UAT", "PROD"] {
        lab.c.env = env.into();
        assert_eq!(lab.review(&alice, "{}").unwrap_err().0, 403);
    }
    lab.c.env = "DEV".into();
    assert_eq!(lab.dump(), before);
    lab.apply(&pending).unwrap();
}

#[tokio::test]
async fn core_review_route_requires_the_matching_scope() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&asset(1)).unwrap();
    lab.change("inventory", 1).unwrap();
    let state = Arc::new(Runtime {
        context: context("DEV"),
        db: Mutex::new(db::open(&lab.path, &lab.c, false).unwrap()),
        attempts: Mutex::new(Vec::new()),
        slots: tokio::sync::Semaphore::new(1),
        active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        update_client: None,
    });
    for (scope, expected) in [
        (Some("alice/inventory"), 200),
        (Some("alice/orders"), 412),
        (None, 400),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={alice}").parse().unwrap());
        if let Some(scope) = scope {
            headers.insert("x-formalys-scope", scope.parse().unwrap());
        }
        let got = api(
            State(state.clone()),
            Method::POST,
            "/api/core-review".parse().unwrap(),
            headers,
            Ok(Bytes::from("{}")),
        )
        .await
        .map_or_else(|e| e.0, |r| r.status().as_u16());
        assert_eq!(got, expected, "{scope:?}");
    }
}

#[test]
fn a_stored_version_over_the_canonical_limit_is_named_on_export() {
    let mut lab = Lab::new();
    // Stored as an older release could have stored a compact file.
    let mut big = asset(1);
    big["fields"] = (0..32)
        .map(|f| {
            let options: Vec<String> = (0..30).map(|o| format!("{f:02}{o:02}{}", "x".repeat(40))).collect();
            json!({"key":format!("f{f:02}"),"label":format!("Field {f:02}"),"kind":"choice","required":false,"options":options})
        })
        .collect();
    assert!(big.to_string().len() > crate::web::layers::MAX_CORE_BYTES);
    lab.db
        .execute(
            "INSERT INTO cores(name,version,body) VALUES('asset',1,?)",
            [big.to_string()],
        )
        .unwrap();
    let before = lab.dump();
    let (code, message) = status(lab.export("asset", 1));
    assert_eq!(code, 413);
    assert!(message.contains("canonical"), "{message}");
    assert_eq!(lab.dump(), before);
}
