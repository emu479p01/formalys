//! Shared ISV cores and LOC/DEV/CUS overlays, end to end against a real database.
use super::{
    Context, db,
    db::{Action, Result},
    layers::{Layer, MAX_CORE_BYTES},
    operator,
    records::Request as Data,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::PathBuf;

struct Lab {
    db: Connection,
    c: Context,
    path: PathBuf,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn context(env: &str) -> Context {
    Context {
        env: env.into(),
        origin: "https://demo.test:8443".into(),
        instance: "demo".into(),
    }
}

impl Lab {
    fn new() -> Self {
        let c = context("DEV");
        let path = std::env::temp_dir().join(format!("formalys-{}.db", db::random().unwrap()));
        let db = db::open(&path, &c, true).unwrap();
        Self { db, c, path }
    }
    fn session(&mut self, user: &str, role: &str, app: &str) -> String {
        let key = db::issue(&mut self.db, &self.c, user, role, app).unwrap();
        db::login(&mut self.db, &key).unwrap()
    }
    fn run(&mut self, token: &str, action: Action) -> Result<Value> {
        db::scoped(&mut self.db, &self.c, token, action, None, None)
    }
    fn get(&mut self, token: &str) -> Value {
        self.run(token, Action::Read).unwrap()
    }
    fn through(&mut self, token: &str, layer: Layer) -> Value {
        self.run(token, Action::ReadLayer(layer)).unwrap()
    }
    fn save(&mut self, token: &str, layer: Layer, form: &Value) -> Result<Value> {
        let body = body(form);
        self.run(token, Action::SaveLayer(layer, body))
    }
    fn record(&mut self, token: &str, values: Value) -> Result<Value> {
        let revision = self.get(token)["revision"].clone();
        let change = json!({"op":"create","revision":revision,"values":values});
        self.run(
            token,
            Action::Data(Data::Change(change.to_string().into_bytes())),
        )
    }
    fn rows(&mut self, token: &str) -> Value {
        self.run(token, Action::Data(Data::List(Default::default())))
            .unwrap()["records"]
            .clone()
    }
    fn publish(&mut self, core: &Value) -> Result<Value> {
        operator::publish(&mut self.db, &self.c, core.to_string().as_bytes())
    }
    fn preview(&mut self, app: &str, core: &str, version: i64) -> Result<Value> {
        operator::preview(&mut self.db, app, core, version)
    }
    /// Preview, then apply with exactly the preconditions it reported.
    fn apply(&mut self, app: &str, core: &str, version: i64) -> Result<Value> {
        let seen = self.preview(app, core, version)?;
        operator::apply(
            &mut self.db,
            &self.c,
            app,
            core,
            version,
            seen["from_version"].as_i64().unwrap(),
            seen["app_revision"].as_i64().unwrap(),
        )
    }
    fn grant(&mut self, user: &str, app: &str, layer: &str) {
        operator::grant(&mut self.db, &self.c, user, app, layer, true).unwrap();
    }
    /// Everything a refusal or dry run must leave alone.
    fn dump(&self) -> Vec<String> {
        [
            "SELECT app||body FROM forms ORDER BY app",
            "SELECT app||revision||body FROM form_history ORDER BY app,revision",
            "SELECT app||id||version||form_revision||body FROM records ORDER BY id",
            "SELECT app||name||query FROM saved_views ORDER BY id",
            "SELECT app||core||version FROM bindings ORDER BY app",
            "SELECT app||layer||body FROM overlays ORDER BY app,layer",
            "SELECT name||version||body FROM cores ORDER BY name,version",
            "SELECT user||app||layer FROM layer_grants ORDER BY user,app,layer",
        ]
        .iter()
        .flat_map(|sql| {
            let mut stmt = self.db.prepare(sql).unwrap();
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        })
        .collect()
    }
}

fn body(form: &Value) -> Vec<u8> {
    json!({"revision":form["revision"],"title":form["title"],"fields":form["fields"]})
        .to_string()
        .into_bytes()
}
fn fields(form: &mut Value) -> &mut Vec<Value> {
    form["fields"].as_array_mut().unwrap()
}
fn labels(form: &Value) -> Vec<&str> {
    form["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["label"].as_str().unwrap())
        .collect()
}
fn at(form: &Value, label: &str) -> usize {
    labels(form)
        .iter()
        .position(|l| *l == label)
        .unwrap_or_else(|| panic!("no field {label} in {form}"))
}
fn field<'a>(form: &'a Value, label: &str) -> &'a Value {
    &form["fields"][at(form, label)]
}
fn id(form: &Value, label: &str) -> String {
    field(form, label)["id"].as_str().unwrap().to_owned()
}
fn owner<'a>(form: &'a Value, label: &str) -> &'a str {
    form["layers"]["owners"][id(form, label)].as_str().unwrap()
}
fn text(label: &str) -> Value {
    json!({"label":label,"kind":"text","required":false})
}

fn asset() -> Value {
    json!({"core":"asset","version":1,"title":"Asset","fields":[
        {"key":"serial","label":"Serial","kind":"text","required":false},
        {"key":"state","label":"State","kind":"choice","required":false,"options":["New","Used"]}]})
}
/// Version 2 relabels, appends an option and adds an optional field.
fn asset_2() -> Value {
    let mut core = asset();
    core["version"] = json!(2);
    core["fields"][0]["label"] = json!("Serial number");
    core["fields"][1]["options"] = json!(["New", "Used", "Retired"]);
    core["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"key":"bought","label":"Bought","kind":"date","required":false}));
    core
}

#[test]
fn one_core_binds_two_apps_and_keeps_their_ids_records_views_and_members() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    let olga = lab.session("olga", "designer", "orders");
    lab.session("bob", "viewer", "inventory");
    lab.record(&alice, json!(["widget"])).unwrap();
    let view =
        json!({"op":"create","name":"by item","q":"","sort":{"by":0,"dir":"asc"},"filter":null});
    lab.run(
        &alice,
        Action::Data(Data::ChangeView(view.to_string().into_bytes())),
    )
    .unwrap();
    let before = lab.get(&alice);
    assert!(before.get("layers").is_none());
    let history = lab.dump();
    lab.publish(&asset()).unwrap();

    // A dry run writes nothing.
    let untouched = lab.dump();
    let seen = lab.preview("inventory", "asset", 1).unwrap();
    assert_eq!(seen["from_version"], 0);
    assert_eq!(seen["app_revision"], before["revision"]);
    assert_eq!(seen["records"], 1);
    assert_eq!(seen["added"].as_array().unwrap().len(), 2);
    assert_eq!(lab.dump(), untouched);

    lab.apply("inventory", "asset", 1).unwrap();
    lab.apply("orders", "asset", 1).unwrap();

    let inventory = lab.get(&alice);
    let orders = lab.get(&olga);
    assert_eq!(labels(&inventory), ["Item", "Serial", "State"]);
    assert_eq!(id(&inventory, "Item"), id(&before, "Item"));
    assert_eq!(inventory["title"], before["title"]);
    assert_eq!(orders["title"], "orders");
    assert_eq!(id(&inventory, "Serial"), "isv.asset.serial");
    assert_eq!(id(&orders, "Serial"), "isv.asset.serial");
    assert_ne!(id(&orders, "Item"), id(&inventory, "Item"));
    assert_eq!(inventory["layers"]["core"], "asset");
    assert_eq!(inventory["layers"]["version"], 1);
    assert_eq!(inventory["layers"]["editable"], json!(["DEV"]));
    assert_eq!(owner(&inventory, "Item"), "DEV");
    assert_eq!(owner(&inventory, "Serial"), "ISV");
    assert_eq!(
        lab.rows(&alice),
        json!([{"id":1,"version":1,"values":["widget",null,null]}])
    );
    let views = lab.run(&alice, Action::Data(Data::Views)).unwrap();
    assert_eq!(views["views"][0]["valid"], true);
    assert_eq!(views["views"][0]["sort"]["by"], 0);
    // Earlier snapshots stay; binding appends one.
    let after = lab.dump();
    // Only the two published form rows are replaced.
    for row in history
        .iter()
        .filter(|row| !row.starts_with("inventory{") && !row.starts_with("orders{"))
    {
        assert!(after.contains(row), "{row} changed");
    }
    let members: i64 = lab
        .db
        .query_row("SELECT count(*) FROM principals", [], |r| r.get(0))
        .unwrap();
    assert_eq!(members, 3);
    // Apps do not see each other, and each writes records against its own form.
    assert_eq!(lab.rows(&olga), json!([]));
    lab.record(&olga, json!(["order", "S-1", "New"])).unwrap();
    // A core field's dotted ID works in record sorting and filtering.
    let query = json!({"sort":"1","field":"2","value":"New"});
    let query = serde_json::from_value(query).unwrap();
    let found = lab.run(&olga, Action::Data(Data::List(query))).unwrap();
    assert_eq!(found["total"], 1);
    assert_eq!(
        found["records"][0]["values"],
        json!(["order", "S-1", "New"])
    );
    assert_eq!(lab.rows(&alice).as_array().unwrap().len(), 1);
    let audit = lab.run(&alice, Action::Audit).unwrap().to_string();
    assert!(audit.contains("core.bind") && audit.contains("asset@1"));
    assert!(!audit.contains("orders"));
}

/// LOC, DEV and CUS each add something of their own to the bound inventory.
fn layered(lab: &mut Lab) -> String {
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&asset()).unwrap();
    lab.apply("inventory", "asset", 1).unwrap();
    lab.grant("alice", "inventory", "LOC");
    lab.grant("alice", "inventory", "CUS");
    assert_eq!(
        lab.get(&alice)["layers"]["editable"],
        json!(["DEV", "LOC", "CUS"])
    );

    let mut loc = lab.through(&alice, Layer::Loc);
    assert_eq!(labels(&loc), ["Serial", "State"]);
    fields(&mut loc).push(text("Tax code"));
    loc["fields"][0]["label"] = json!("เลขเครื่อง");
    loc["fields"][1]["options"]
        .as_array_mut()
        .unwrap()
        .push(json!("Leased"));
    lab.save(&alice, Layer::Loc, &loc).unwrap();

    let mut dev = lab.through(&alice, Layer::Dev);
    fields(&mut dev).push(text("Owner"));
    let state = at(&dev, "State");
    dev["fields"][state]["options"]
        .as_array_mut()
        .unwrap()
        .push(json!("Lost"));
    lab.save(&alice, Layer::Dev, &dev).unwrap();

    let mut cus = lab.through(&alice, Layer::Cus);
    cus["title"] = json!("Our assets");
    let owner_at = at(&cus, "Owner");
    cus["fields"][owner_at]["label"] = json!("Keeper");
    fields(&mut cus).push(text("Note"));
    lab.save(&alice, Layer::Cus, &cus).unwrap();
    alice
}

#[test]
fn layers_add_append_and_relabel_without_changing_each_other() {
    let mut lab = Lab::new();
    let alice = layered(&mut lab);
    let full = lab.get(&alice);
    assert_eq!(full["title"], "Our assets");
    assert_eq!(
        labels(&full),
        ["Item", "เลขเครื่อง", "State", "Tax code", "Keeper", "Note"]
    );
    assert_eq!(
        field(&full, "State")["options"],
        json!(["New", "Used", "Leased", "Lost"])
    );
    for (label, layer) in [
        ("เลขเครื่อง", "ISV"),
        ("State", "ISV"),
        ("Tax code", "LOC"),
        ("Item", "DEV"),
        ("Keeper", "DEV"),
        ("Note", "CUS"),
    ] {
        assert_eq!(owner(&full, label), layer, "{label}");
    }
    assert!(id(&full, "Tax code").starts_with("loc."));
    assert!(id(&full, "Keeper").starts_with("dev."));
    assert!(id(&full, "Note").starts_with("cus."));

    let isv = lab.through(&alice, Layer::Isv);
    assert_eq!(isv["title"], "Asset");
    assert_eq!(labels(&isv), ["Serial", "State"]);
    assert_eq!(field(&isv, "State")["options"], json!(["New", "Used"]));
    let dev = lab.through(&alice, Layer::Dev);
    assert_eq!(dev["title"], "Inventory");
    assert_eq!(
        labels(&dev),
        ["Item", "เลขเครื่อง", "State", "Tax code", "Owner"]
    );
    assert_eq!(dev["layers"]["owners"].as_object().unwrap().len(), 5);

    // Saving either view unchanged changes no overlay and no published field.
    let overlays = |lab: &Lab| {
        lab.dump()
            .into_iter()
            .filter(|row| row.starts_with("inventoryLOC") || row.starts_with("inventoryDEV"))
            .collect::<Vec<_>>()
    };
    let kept = overlays(&lab);
    for layer in [Layer::Loc, Layer::Dev, Layer::Cus] {
        for partial in [true, false] {
            let form = if partial {
                lab.through(&alice, layer)
            } else {
                lab.get(&alice)
            };
            let saved = lab.save(&alice, layer, &form).unwrap();
            assert_eq!(saved["fields"], full["fields"], "{layer:?} {partial}");
            assert_eq!(saved["title"], full["title"]);
        }
    }
    assert_eq!(overlays(&lab), kept);

    // A DEV edit of the whole effective form leaves CUS's override alone.
    let mut all = lab.get(&alice);
    fields(&mut all).push(text("Room"));
    let state = at(&all, "State");
    all["fields"][state]["options"]
        .as_array_mut()
        .unwrap()
        .push(json!("Sold"));
    let saved = lab.save(&alice, Layer::Dev, &all).unwrap();
    assert_eq!(saved["title"], "Our assets");
    assert_eq!(
        field(&saved, "State")["options"],
        json!(["New", "Used", "Leased", "Lost", "Sold"])
    );
    assert_eq!(owner(&saved, "Keeper"), "DEV");
    assert_eq!(lab.through(&alice, Layer::Dev)["title"], "Inventory");

    // Removing an override returns to the lower label.
    let mut loc = lab.through(&alice, Layer::Loc);
    loc["fields"][0]["label"] = json!("Serial");
    lab.save(&alice, Layer::Loc, &loc).unwrap();
    assert!(labels(&lab.get(&alice)).contains(&"Serial"));
    let audit = lab.run(&alice, Action::Audit).unwrap();
    assert!(
        audit["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "layer.save" && e["target"] == "LOC" && e["ok"] == true)
    );
}

#[test]
fn hidden_higher_fields_do_not_follow_a_moved_lower_layer_field() {
    let mut lab = Lab::new();
    let alice = layered(&mut lab);
    // Without records, DEV moves its own field last; the CUS field that followed
    // it must stay behind the fields it was behind.
    let mut dev = lab.through(&alice, Layer::Dev);
    let owner_field = fields(&mut dev).remove(4);
    fields(&mut dev).insert(0, owner_field);
    let saved = lab.save(&alice, Layer::Dev, &dev).unwrap();
    assert_eq!(
        labels(&saved),
        ["Keeper", "Item", "เลขเครื่อง", "State", "Tax code", "Note"]
    );
}

#[test]
fn core_upgrade_keeps_overlays_records_and_positions() {
    let mut lab = Lab::new();
    let alice = layered(&mut lab);
    lab.record(
        &alice,
        json!(["widget", "S-1", "Lost", "T1", "ann", "keep"]),
    )
    .unwrap();
    let before = lab.get(&alice);
    let rows = lab.rows(&alice);
    lab.publish(&asset_2()).unwrap();

    let untouched = lab.dump();
    let seen = lab.preview("inventory", "asset", 2).unwrap();
    assert_eq!(seen["from_version"], 1);
    assert_eq!(seen["added"][0]["id"], "isv.asset.bought");
    assert_eq!(seen["options_added"][0]["options"], json!(["Retired"]));
    // The LOC label override wins over the core's new label.
    assert_eq!(seen["relabelled"], json!([]));
    let revision = seen["app_revision"].as_i64().unwrap();
    for (from, expected) in [(0, revision), (2, revision), (1, revision - 1)] {
        let refused = operator::apply(&mut lab.db, &lab.c, "inventory", "asset", 2, from, expected);
        assert_eq!(refused.unwrap_err().0, 409);
    }
    assert_eq!(lab.dump(), untouched);
    lab.apply("inventory", "asset", 2).unwrap();

    let after = lab.get(&alice);
    assert_eq!(after["layers"]["version"], 2);
    assert_eq!(after["title"], before["title"]);
    let old = before["fields"].as_array().unwrap();
    for (i, field) in old.iter().enumerate() {
        assert_eq!(after["fields"][i]["id"], field["id"]);
        assert_eq!(after["fields"][i]["label"], field["label"]);
    }
    assert_eq!(after["fields"][old.len()]["label"], "Bought");
    assert_eq!(
        field(&after, "State")["options"],
        json!(["New", "Used", "Leased", "Lost", "Retired"])
    );
    let mut padded = rows[0]["values"].clone();
    padded.as_array_mut().unwrap().push(Value::Null);
    assert_eq!(lab.rows(&alice)[0]["values"], padded);
    assert_eq!(lab.rows(&alice)[0]["id"], rows[0]["id"]);
    assert_eq!(
        lab.through(&alice, Layer::Isv)["fields"][0]["label"],
        "Serial number"
    );
    // The same preview cannot be applied again.
    assert_eq!(lab.preview("inventory", "asset", 2).unwrap_err().0, 409);
}

#[test]
fn layer_saves_cannot_change_other_layers_or_break_records() {
    let mut lab = Lab::new();
    let alice = layered(&mut lab);
    lab.record(
        &alice,
        json!(["widget", "S-1", "Lost", "T1", "ann", "keep"]),
    )
    .unwrap();
    let dev = lab.through(&alice, Layer::Dev);
    let all = lab.get(&alice);
    let before = lab.dump();
    let edit = |form: &Value, change: &dyn Fn(&mut Value)| {
        let mut next = form.clone();
        change(&mut next);
        next
    };
    let serial = at(&dev, "เลขเครื่อง");
    let state = at(&dev, "State");
    let note = at(&all, "Note");
    let cases: Vec<(&str, Value, u16)> = vec![
        (
            "remove ISV",
            edit(&dev, &|f| drop(fields(f).remove(serial))),
            409,
        ),
        (
            "remove LOC",
            edit(&dev, &|f| drop(fields(f).remove(3))),
            409,
        ),
        (
            "kind",
            edit(&dev, &|f| f["fields"][serial]["kind"] = json!("number")),
            409,
        ),
        (
            "require lower",
            edit(&dev, &|f| f["fields"][serial]["required"] = json!(true)),
            409,
        ),
        (
            "require own",
            edit(&dev, &|f| f["fields"][4]["required"] = json!(true)),
            409,
        ),
        (
            "drop lower option",
            edit(&dev, &|f| {
                f["fields"][state]["options"] = json!(["New", "Leased", "Lost"])
            }),
            409,
        ),
        (
            "reorder lower options",
            edit(&dev, &|f| {
                f["fields"][state]["options"] = json!(["Used", "New", "Leased", "Lost"])
            }),
            409,
        ),
        (
            "reorder lower fields",
            edit(&dev, &|f| fields(f).swap(serial, state)),
            409,
        ),
        (
            "new required",
            edit(&dev, &|f| {
                fields(f).push(json!({"label":"Must","kind":"text","required":true}))
            }),
            422,
        ),
        (
            "label collision",
            edit(&dev, &|f| fields(f).push(text("state"))),
            422,
        ),
        (
            "hidden label collision",
            edit(&dev, &|f| fields(f).push(text("Note"))),
            409,
        ),
        (
            "unknown id",
            edit(&dev, &|f| {
                f["fields"][4]["id"] = json!("dev.f0000000000000000")
            }),
            422,
        ),
        (
            "duplicate id",
            edit(&dev, &|f| {
                let mut copy = f["fields"][4].clone();
                copy["label"] = json!("Copy");
                fields(f).push(copy);
            }),
            422,
        ),
        (
            "remove own with records",
            edit(&dev, &|f| drop(fields(f).remove(4))),
            409,
        ),
        (
            "higher field",
            edit(&all, &|f| f["fields"][note]["label"] = json!("Mine")),
            409,
        ),
        ("stale", edit(&dev, &|f| f["revision"] = json!(1)), 409),
        ("invalid", edit(&dev, &|f| f["title"] = json!("")), 422),
    ];
    for (name, form, status) in cases {
        let refused = lab.save(&alice, Layer::Dev, &form).unwrap_err();
        assert_eq!(refused.0, status, "{name}: {}", refused.1);
        assert_eq!(lab.dump(), before, "{name}");
    }
    // Unscoped writes would bypass the layers.
    let unscoped = body(&all);
    assert_eq!(
        lab.run(&alice, Action::Save(unscoped.clone()))
            .unwrap_err()
            .0,
        409
    );
    assert_eq!(
        lab.run(&alice, Action::SaveWithFieldIds(unscoped))
            .unwrap_err()
            .0,
        409
    );
    let restore = json!({"revision":all["revision"],"source":1}).to_string();
    assert_eq!(
        lab.run(&alice, Action::Restore(restore.into_bytes()))
            .unwrap_err()
            .0,
        409
    );
    // ISV is never editable on the web.
    assert_eq!(lab.save(&alice, Layer::Isv, &dev).unwrap_err().0, 403);
    assert_eq!(lab.dump(), before);
    // History stays readable.
    assert!(
        lab.run(&alice, Action::History(Default::default())).is_ok(),
        "history"
    );
}

#[test]
fn a_higher_layer_protects_the_fields_it_depends_on() {
    let mut lab = Lab::new();
    let alice = layered(&mut lab);
    // CUS relabels DEV's "Owner", so DEV may not remove it even without records.
    let mut dev = lab.through(&alice, Layer::Dev);
    let i = at(&dev, "Owner");
    fields(&mut dev).remove(i);
    let refused = lab.save(&alice, Layer::Dev, &dev).unwrap_err();
    assert_eq!(
        (refused.0, refused.1),
        (409, "a higher layer depends on this field")
    );
    // Its own unreferenced field may go while there are no records.
    let mut dev = lab.through(&alice, Layer::Dev);
    let i = at(&dev, "Item");
    fields(&mut dev).remove(i);
    let saved = lab.save(&alice, Layer::Dev, &dev).unwrap();
    assert!(!labels(&saved).contains(&"Item"));
}

#[test]
fn layer_access_needs_a_dev_designer_with_a_grant() {
    let mut lab = Lab::new();
    let alice = layered(&mut lab);
    let peer = lab.session("peer", "designer", "inventory");
    let viewer = lab.session("bob", "viewer", "inventory");
    let admin = lab.session("boss", "app-admin", "inventory");
    let other = lab.session("other", "designer", "other");
    let form = lab.get(&alice);
    assert_eq!(lab.get(&peer)["layers"]["editable"], json!(["DEV"]));
    for layer in [Layer::Loc, Layer::Cus] {
        assert_eq!(lab.save(&peer, layer, &form).unwrap_err().0, 403);
    }
    for token in [&viewer, &admin] {
        assert_eq!(lab.get(token)["layers"]["editable"], json!([]));
        for layer in [Layer::Loc, Layer::Dev, Layer::Cus] {
            assert_eq!(lab.save(token, layer, &form).unwrap_err().0, 403);
        }
    }
    // Another app is unbound and sees nothing of this one.
    assert!(lab.get(&other).get("layers").is_none());
    assert_eq!(
        lab.run(&other, Action::ReadLayer(Layer::Dev))
            .unwrap_err()
            .0,
        409
    );
    let own = lab.get(&other);
    assert_eq!(lab.save(&other, Layer::Dev, &own).unwrap_err().0, 409);
    assert_eq!(lab.save(&other, Layer::Loc, &own).unwrap_err().0, 403);

    for env in ["UAT", "PROD"] {
        lab.c = context(env);
        assert_eq!(lab.get(&alice)["layers"]["editable"], json!([]));
        assert_eq!(lab.save(&alice, Layer::Dev, &form).unwrap_err().0, 403);
        let before = lab.dump();
        assert_eq!(lab.publish(&asset_2()).unwrap_err().0, 403);
        let refused = operator::apply(&mut lab.db, &lab.c, "other", "asset", 1, 0, 1);
        assert_eq!(refused.unwrap_err().0, 403);
        let refused = operator::grant(&mut lab.db, &lab.c, "peer", "inventory", "LOC", true);
        assert_eq!(refused.unwrap_err().0, 403);
        assert_eq!(lab.dump(), before);
    }
    lab.c = context("DEV");
    for (user, app, layer, status) in [
        ("bob", "inventory", "LOC", 404),
        ("boss", "inventory", "LOC", 404),
        ("alice", "other", "LOC", 404),
        ("alice", "inventory", "DEV", 422),
        ("alice", "inventory", "ISV", 422),
    ] {
        let refused = operator::grant(&mut lab.db, &lab.c, user, app, layer, true);
        assert_eq!(refused.unwrap_err().0, status, "{user} {app} {layer}");
    }

    operator::grant(&mut lab.db, &lab.c, "alice", "inventory", "CUS", false).unwrap();
    assert_eq!(lab.save(&alice, Layer::Cus, &form).unwrap_err().0, 403);
    // A rotated designer key keeps grants; a role change drops them for good.
    let again = lab.session("alice", "designer", "inventory");
    assert_eq!(lab.get(&again)["layers"]["editable"], json!(["DEV", "LOC"]));
    lab.session("alice", "viewer", "inventory");
    let back = lab.session("alice", "designer", "inventory");
    assert_eq!(lab.get(&back)["layers"]["editable"], json!(["DEV"]));
}

#[test]
fn incompatible_cores_and_collisions_are_refused_without_changes() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.record(&alice, json!(["widget"])).unwrap();
    lab.publish(&asset()).unwrap();
    let before = lab.dump();
    assert_eq!(lab.publish(&asset()).unwrap_err().0, 409, "same version");
    for (name, change) in [
        ("removed key", json!([asset()["fields"][0]])),
        (
            "changed kind",
            json!([{"key":"serial","label":"Serial","kind":"number","required":false}, asset()["fields"][1]]),
        ),
        (
            "removed option",
            json!([asset()["fields"][0], {"key":"state","label":"State","kind":"choice","required":false,"options":["New","Sold"]}]),
        ),
        (
            "new required",
            json!([asset()["fields"][0], asset()["fields"][1], {"key":"x","label":"X","kind":"text","required":true}]),
        ),
    ] {
        let mut core = asset();
        core["version"] = json!(2);
        core["fields"] = change;
        assert_eq!(lab.publish(&core).unwrap_err().0, 409, "{name}");
    }
    let broken = |edit: &dyn Fn(&mut Value)| {
        let mut core = asset();
        core["core"] = json!("broken");
        edit(&mut core);
        core
    };
    for bad in [
        broken(&|c| c["core"] = json!("Bad Name")),
        broken(&|c| c["version"] = json!(0)),
        broken(&|c| c["title"] = json!("")),
        broken(&|c| c["fields"] = json!([])),
        broken(&|c| c["fields"][1]["key"] = json!("serial")),
        broken(&|c| c["fields"][0]["key"] = json!("a.b")),
        broken(&|c| c["fields"][0]["id"] = json!("isv.x")),
        broken(&|c| c["fields"][1]["label"] = json!("serial")),
        broken(&|c| c["extra"] = json!(1)),
    ] {
        assert_eq!(lab.publish(&bad).unwrap_err().0, 422, "{bad}");
    }
    for sql in ["UPDATE cores SET body='{}'", "DELETE FROM cores"] {
        assert!(lab.db.execute(sql, []).is_err(), "{sql}");
    }

    // A required core field cannot join an app that already has records.
    let strict = json!({"core":"strict","version":1,"title":"Strict","fields":[
        {"key":"code","label":"Code","kind":"text","required":true}]});
    lab.publish(&strict).unwrap();
    // An existing app field with a core label is a collision.
    let clash = json!({"core":"clash","version":1,"title":"Clash","fields":[
        {"key":"item","label":"ITEM","kind":"text","required":false}]});
    lab.publish(&clash).unwrap();
    for (core, version, status) in [("strict", 1, 409), ("clash", 1, 409), ("asset", 9, 404)] {
        assert_eq!(
            lab.preview("inventory", core, version).unwrap_err().0,
            status,
            "{core}"
        );
        assert_eq!(lab.apply("inventory", core, version).unwrap_err().0, status);
    }
    assert_eq!(lab.preview("missing", "asset", 1).unwrap_err().0, 404);
    let after = lab.dump();
    assert_eq!(
        after
            .iter()
            .filter(|r| r.starts_with("inventory"))
            .collect::<Vec<_>>(),
        before
            .iter()
            .filter(|r| r.starts_with("inventory"))
            .collect::<Vec<_>>(),
    );

    // A bound app takes only its own core.
    lab.apply("inventory", "asset", 1).unwrap();
    assert_eq!(lab.preview("inventory", "strict", 1).unwrap_err().0, 409);
}

#[test]
fn core_upgrade_coalesces_an_option_already_in_an_overlay() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&asset()).unwrap();
    lab.apply("inventory", "asset", 1).unwrap();
    let mut dev = lab.through(&alice, Layer::Dev);
    let state = at(&dev, "State");
    dev["fields"][state]["options"]
        .as_array_mut()
        .unwrap()
        .push(json!("Retired"));
    lab.save(&alice, Layer::Dev, &dev).unwrap();
    lab.publish(&asset_2()).unwrap();
    lab.record(&alice, json!(["widget", null, "Retired"]))
        .unwrap();
    let before = lab.dump();
    let preview = lab.preview("inventory", "asset", 2).unwrap();
    assert_eq!(preview["options_added"], json!([]));
    assert_eq!(lab.dump(), before);
    lab.apply("inventory", "asset", 2).unwrap();
    assert_eq!(
        field(&lab.get(&alice), "State")["options"],
        json!(["New", "Used", "Retired"])
    );
    assert_eq!(
        lab.rows(&alice)[0]["values"],
        json!(["widget", null, "Retired", null])
    );
}

#[test]
fn a_failed_apply_or_layer_save_keeps_nothing() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&asset()).unwrap();
    lab.apply("inventory", "asset", 1).unwrap();
    lab.publish(&asset_2()).unwrap();
    let mut dev = lab.through(&alice, Layer::Dev);
    fields(&mut dev).push(text("Owner"));
    for table in ["form_history", "events", "overlays"] {
        lab.db
            .execute_batch(&format!(
                "CREATE TRIGGER broken BEFORE INSERT ON {table}
                BEGIN SELECT RAISE(ABORT,'fail'); END;"
            ))
            .unwrap();
        let before = lab.dump();
        assert_eq!(lab.apply("inventory", "asset", 2).unwrap_err().0, 500);
        assert_eq!(lab.save(&alice, Layer::Dev, &dev).unwrap_err().0, 500);
        assert_eq!(lab.dump(), before, "{table}");
        lab.db.execute_batch("DROP TRIGGER broken").unwrap();
    }
    lab.save(&alice, Layer::Dev, &dev).unwrap();
    lab.apply("inventory", "asset", 2).unwrap();
}

#[test]
fn schema_7_migrates_in_one_transaction_and_keeps_data() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.record(&alice, json!(["widget"])).unwrap();
    let before = lab.get(&alice);
    let rows = lab.rows(&alice);
    lab.db
        .execute_batch(
            "DROP TABLE sso_links; DROP TABLE change_previews; DROP TABLE core_lineages;
            DROP TABLE layer_grants; DROP TABLE overlays; DROP TABLE bindings; DROP TABLE cores;
            PRAGMA user_version=7; CREATE TABLE overlays(sentinel TEXT);",
        )
        .unwrap();
    let version = |db: &Connection| {
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert!(db::open(&lab.path, &lab.c, false).is_err());
    assert_eq!(version(&lab.db), 7);
    assert!(
        lab.db.prepare("SELECT 1 FROM cores").is_err(),
        "partial upgrade"
    );
    lab.db.execute_batch("DROP TABLE overlays").unwrap();
    lab.db = db::open(&lab.path, &lab.c, false).unwrap();
    assert_eq!(version(&lab.db), 10);
    assert_eq!(lab.get(&alice), before);
    assert_eq!(lab.rows(&alice), rows);
}

#[tokio::test]
async fn form_route_takes_only_one_exact_layer_name() {
    use super::{COOKIE, Runtime, api};
    use axum::{
        body::Bytes,
        extract::State,
        http::{HeaderMap, Method, header},
    };
    use std::sync::{Arc, Mutex};

    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&asset()).unwrap();
    lab.apply("inventory", "asset", 1).unwrap();
    let conn = db::open(&lab.path, &lab.c, false).unwrap();
    let state = Arc::new(Runtime {
        context: context("DEV"),
        db: Mutex::new(conn),
        attempts: Mutex::new(Vec::new()),
        slots: tokio::sync::Semaphore::new(1),
        active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        update_client: None,
    });
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, format!("{COOKIE}={alice}").parse().unwrap());
    let call = |method: Method, query: &str, body: Vec<u8>| {
        api(
            State(state.clone()),
            method,
            format!("/api/form{query}").parse().unwrap(),
            headers.clone(),
            Ok(Bytes::from(body)),
        )
    };
    async fn json_of(response: axum::response::Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
    for query in [
        "?",
        "?layer=dev",
        "?layer=SYS",
        "?layer=DEV&layer=CUS",
        "?app=other",
    ] {
        for method in [Method::GET, Method::POST] {
            let refused = call(method, query, b"{}".to_vec()).await.unwrap_err();
            assert_eq!(refused.0, 422, "{query}");
        }
    }
    let full = json_of(call(Method::GET, "", Vec::new()).await.unwrap()).await;
    assert_eq!(full["layers"]["core"], "asset");
    let core = json_of(call(Method::GET, "?layer=ISV", Vec::new()).await.unwrap()).await;
    assert_eq!(labels(&core), ["Serial", "State"]);
    let mut dev = json_of(call(Method::GET, "?layer=DEV", Vec::new()).await.unwrap()).await;
    fields(&mut dev).push(text("Owner"));
    let unscoped = call(Method::POST, "", body(&dev)).await.unwrap_err();
    assert_eq!(unscoped.0, 409);
    let saved = json_of(call(Method::POST, "?layer=DEV", body(&dev)).await.unwrap()).await;
    assert!(labels(&saved).contains(&"Owner"));
    let refused = call(Method::POST, "?layer=CUS", body(&saved))
        .await
        .unwrap_err();
    assert_eq!(refused.0, 403);
}

#[test]
fn a_compact_core_over_the_canonical_limit_is_not_published() {
    // Arrays omit the field names, so a file can fit 32 KiB while the
    // canonical form that a portable package carries does not.
    let spelled = |width: usize| {
        let fields: Vec<(Value, Value)> = (0..32)
            .map(|f| {
                let options: Vec<String> = (0..30).map(|o| format!("{f:02}{o:02}{}", "x".repeat(width))).collect();
                let key = format!("f{f:02}");
                let label = format!("Field {f:02}");
                (
                    json!({"key":key,"label":label,"kind":"choice","required":false,"options":options}),
                    json!([key, label, "choice", false, options]),
                )
            })
            .collect();
        let (canonical, compact): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
        (
            json!({"core":"asset","version":1,"title":"Asset","fields":canonical}),
            json!(["asset", 1, "Asset", compact]),
        )
    };
    let (canonical, compact) = (0..76)
        .map(spelled)
        .find(|(canonical, _)| canonical.to_string().len() > MAX_CORE_BYTES)
        .unwrap();
    assert!(compact.to_string().len() <= MAX_CORE_BYTES);
    let mut lab = Lab::new();
    let before = lab.dump();
    for file in [&compact, &canonical] {
        let err = operator::publish(&mut lab.db, &lab.c, file.to_string().as_bytes()).unwrap_err();
        assert_eq!(err.0, 422);
    }
    assert_eq!(lab.dump(), before);
    lab.publish(&asset()).unwrap();
}

const SERIAL: &str = "isv.asset.serial";
const STATE: &str = "isv.asset.state";
const BAD_ID: (u16, &str) = (422, "unknown or duplicate field id");
const OWN_INHERIT: (u16, &str) = (422, "only lower-layer fields can inherit labels");
const MISMATCH: (u16, &str) = (422, "inherited field label must match the inherited label");
const READ_ONLY: (u16, &str) = (403, "read-only form");
const STALE: (u16, &str) = (409, "form changed, reload before saving");
const CLASH: (u16, &str) = (409, "label collision between layers");

fn overlay(lab: &Lab, layer: &str) -> Value {
    let body: String = lab
        .db
        .query_row(
            "SELECT body FROM overlays WHERE app='inventory' AND layer=?",
            [layer],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&body).unwrap()
}

fn last_save(lab: &mut Lab, token: &str) -> Value {
    lab.run(token, Action::Audit).unwrap()["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["action"] == "layer.save")
        .cloned()
        .unwrap()
}

fn save_inherit(
    lab: &mut Lab,
    token: &str,
    layer: Layer,
    form: &Value,
    inherit: &[&str],
) -> Result<Value> {
    let mut body = json!({
        "revision": form["revision"],
        "title": form["title"],
        "fields": form["fields"],
        "inherit_labels": inherit,
    });
    if inherit.is_empty() {
        body.as_object_mut().unwrap().remove("inherit_labels");
    }
    lab.run(
        token,
        Action::SaveLayer(layer, body.to_string().into_bytes()),
    )
}

fn field_id<'a>(form: &'a Value, id: &str) -> &'a Value {
    form["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == id)
        .unwrap()
}

fn set_label(form: &mut Value, id: &str, label: &str) {
    let field = form["fields"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f["id"] == id)
        .unwrap();
    field["label"] = json!(label);
}

/// Bound inventory: LOC labels Serial "Estado" and appends Leased; DEV overrides
/// Serial and appends Lost; CUS relabels Serial and DEV's Owner.
fn inherited_setup(lab: &mut Lab) -> String {
    let alice = layered(lab);
    let mut loc = lab.through(&alice, Layer::Loc);
    set_label(&mut loc, SERIAL, "Estado");
    lab.save(&alice, Layer::Loc, &loc).unwrap();
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Asset tag");
    lab.save(&alice, Layer::Dev, &dev).unwrap();
    let mut cus = lab.through(&alice, Layer::Cus);
    set_label(&mut cus, SERIAL, "Condition");
    lab.save(&alice, Layer::Cus, &cus).unwrap();
    alice
}

#[test]
fn inherit_labels_clears_a_dev_override_and_keeps_the_rest() {
    let mut lab = Lab::new();
    let alice = inherited_setup(&mut lab);
    lab.record(
        &alice,
        json!(["widget", "S-1", "Lost", "T1", "ann", "keep"]),
    )
    .unwrap();
    let before_ids: Vec<String> = lab.get(&alice)["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap().to_owned())
        .collect();
    let rows = lab.rows(&alice);
    let loc_before = overlay(&lab, "LOC");
    let cus_before = overlay(&lab, "CUS");
    let mut cus = lab.through(&alice, Layer::Cus);
    set_label(&mut cus, SERIAL, "Estado");
    lab.save(&alice, Layer::Cus, &cus).unwrap();
    assert_eq!(overlay(&lab, "CUS")["patches"][SERIAL]["label"], "Estado");
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Estado");
    set_label(&mut dev, STATE, "Kind");
    dev["title"] = json!("Desk");
    let saved = save_inherit(&mut lab, &alice, Layer::Dev, &dev, &[SERIAL]).unwrap();
    assert_eq!(field_id(&saved, SERIAL)["label"], "Estado");
    assert_eq!(
        field_id(&lab.through(&alice, Layer::Dev), SERIAL)["label"],
        "Estado"
    );
    assert_eq!(field_id(&saved, STATE)["label"], "Kind");
    assert_eq!(lab.through(&alice, Layer::Dev)["title"], "Desk");
    assert_eq!(
        field_id(&saved, STATE)["options"],
        json!(["New", "Used", "Leased", "Lost"])
    );
    assert!(overlay(&lab, "DEV")["patches"].get(SERIAL).is_none());
    assert_eq!(
        overlay(&lab, "DEV")["patches"][STATE]["options"],
        json!(["Lost"])
    );
    assert_eq!(overlay(&lab, "DEV")["patches"][STATE]["label"], "Kind");
    assert_eq!(overlay(&lab, "LOC"), loc_before);
    assert_eq!(overlay(&lab, "CUS")["patches"][SERIAL]["label"], "Estado");
    assert_eq!(overlay(&lab, "CUS")["fields"], cus_before["fields"]);
    let after_ids: Vec<String> = lab.get(&alice)["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(after_ids, before_ids);
    assert!(
        saved["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| !f["id"].as_str().unwrap().starts_with("cus."))
    );
    assert_eq!(lab.rows(&alice), rows);
    let audit = last_save(&mut lab, &alice);
    assert_eq!(audit["ok"], true);
    assert_eq!(audit["target"], "DEV");
}

#[test]
fn inherit_labels_clears_a_redundant_override() {
    let mut lab = Lab::new();
    let alice = layered(&mut lab);
    let mut loc = lab.through(&alice, Layer::Loc);
    set_label(&mut loc, SERIAL, "Serial");
    lab.save(&alice, Layer::Loc, &loc).unwrap();
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Estado");
    lab.save(&alice, Layer::Dev, &dev).unwrap();
    let mut cus = lab.through(&alice, Layer::Cus);
    set_label(&mut cus, SERIAL, "Condition");
    lab.save(&alice, Layer::Cus, &cus).unwrap();
    let mut loc = lab.through(&alice, Layer::Loc);
    set_label(&mut loc, SERIAL, "Estado");
    lab.save(&alice, Layer::Loc, &loc).unwrap();
    assert_eq!(overlay(&lab, "DEV")["patches"][SERIAL]["label"], "Estado");
    assert_eq!(overlay(&lab, "LOC")["patches"][SERIAL]["label"], "Estado");
    let dev = lab.through(&alice, Layer::Dev);
    assert_eq!(field_id(&dev, SERIAL)["label"], "Estado");
    save_inherit(&mut lab, &alice, Layer::Dev, &dev, &[SERIAL]).unwrap();
    assert!(overlay(&lab, "DEV")["patches"].get(SERIAL).is_none());
    assert_eq!(
        overlay(&lab, "DEV")["patches"][STATE]["options"],
        json!(["Lost"])
    );
    assert_eq!(
        field_id(&lab.through(&alice, Layer::Dev), SERIAL)["label"],
        "Estado"
    );
    assert_eq!(field_id(&lab.get(&alice), SERIAL)["label"], "Condition");
}

#[test]
fn a_reverted_dev_label_follows_later_lower_layer_renames() {
    let mut lab = Lab::new();
    let alice = inherited_setup(&mut lab);
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Estado");
    save_inherit(&mut lab, &alice, Layer::Dev, &dev, &[SERIAL]).unwrap();
    let mut cus = lab.through(&alice, Layer::Cus);
    set_label(&mut cus, SERIAL, "Estado");
    lab.save(&alice, Layer::Cus, &cus).unwrap();
    assert!(
        overlay(&lab, "CUS")["patches"]
            .get(SERIAL)
            .and_then(|p| p.get("label"))
            .is_none()
    );

    let mut loc = lab.through(&alice, Layer::Loc);
    set_label(&mut loc, SERIAL, "Etiqueta");
    lab.save(&alice, Layer::Loc, &loc).unwrap();
    assert_eq!(
        field_id(&lab.through(&alice, Layer::Dev), SERIAL)["label"],
        "Etiqueta"
    );
    assert_eq!(field_id(&lab.get(&alice), SERIAL)["label"], "Etiqueta");

    let mut loc = lab.through(&alice, Layer::Loc);
    set_label(&mut loc, SERIAL, "Serial");
    lab.save(&alice, Layer::Loc, &loc).unwrap();
    lab.publish(&asset_2()).unwrap();
    lab.apply("inventory", "asset", 2).unwrap();
    assert_eq!(
        field_id(&lab.through(&alice, Layer::Isv), SERIAL)["label"],
        "Serial number"
    );
    assert_eq!(
        field_id(&lab.through(&alice, Layer::Dev), SERIAL)["label"],
        "Serial number"
    );
    assert_eq!(field_id(&lab.get(&alice), SERIAL)["label"], "Serial number");
}

#[test]
fn inherit_labels_conflict_audit_and_higher_layer_collision() {
    let mut lab = Lab::new();
    let alice = layered(&mut lab);
    let mut loc = lab.through(&alice, Layer::Loc);
    set_label(&mut loc, SERIAL, "Estado");
    lab.save(&alice, Layer::Loc, &loc).unwrap();
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Asset tag");
    lab.save(&alice, Layer::Dev, &dev).unwrap();
    let mut cus = lab.through(&alice, Layer::Cus);
    fields(&mut cus).push(text("Estado"));
    lab.save(&alice, Layer::Cus, &cus).unwrap();
    let before = lab.dump();
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Estado");
    let refused = save_inherit(&mut lab, &alice, Layer::Dev, &dev, &[SERIAL]).unwrap_err();
    assert_eq!((refused.0, refused.1), CLASH);
    assert_eq!(lab.dump(), before);
    let audit = last_save(&mut lab, &alice);
    assert_eq!(audit["ok"], false);
    assert_eq!(audit["target"], "DEV");

    let mut stale = lab.through(&alice, Layer::Dev);
    stale["revision"] = json!(1);
    set_label(&mut stale, SERIAL, "Estado");
    let refused = save_inherit(&mut lab, &alice, Layer::Dev, &stale, &[SERIAL]).unwrap_err();
    assert_eq!((refused.0, refused.1), STALE);
    assert_eq!(lab.dump(), before);
    assert_eq!(last_save(&mut lab, &alice)["ok"], false);
}

#[test]
fn inherit_labels_validation_hides_higher_layers_and_other_apps() {
    let mut lab = Lab::new();
    let alice = inherited_setup(&mut lab);
    let olga = lab.session("olga", "designer", "orders");
    lab.apply("orders", "asset", 1).unwrap();
    let mut orders = lab.through(&olga, Layer::Dev);
    fields(&mut orders).push(text("Foreign"));
    lab.save(&olga, Layer::Dev, &orders).unwrap();
    let foreign = id(&lab.get(&olga), "Foreign");
    let note = id(&lab.get(&alice), "Note");
    let owner = id(&lab.through(&alice, Layer::Dev), "Owner");
    let unbound = lab.session("lee", "designer", "other");
    let peer = lab.session("peer", "designer", "inventory");
    let viewer = lab.session("bob", "viewer", "inventory");
    let before = lab.dump();
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Estado");

    for id in [
        "no-such-field",
        foreign.as_str(),
        note.as_str(),
        "",
        &"x".repeat(201),
    ] {
        let refused = save_inherit(&mut lab, &alice, Layer::Dev, &dev, &[id]).unwrap_err();
        assert_eq!((refused.0, refused.1), BAD_ID, "{id}");
        assert_eq!(lab.dump(), before, "{id}");
    }
    let refused = save_inherit(&mut lab, &alice, Layer::Dev, &dev, &[SERIAL, SERIAL]).unwrap_err();
    assert_eq!((refused.0, refused.1), BAD_ID);
    let refused = save_inherit(&mut lab, &alice, Layer::Dev, &dev, &[owner.as_str()]).unwrap_err();
    assert_eq!((refused.0, refused.1), OWN_INHERIT);

    let mut mismatched = dev.clone();
    set_label(&mut mismatched, SERIAL, "Asset tag");
    let refused = save_inherit(&mut lab, &alice, Layer::Dev, &mismatched, &[SERIAL]).unwrap_err();
    assert_eq!((refused.0, refused.1), MISMATCH);
    assert_eq!(lab.dump(), before);

    let lone = lab.get(&unbound);
    let unbound_body = json!({
        "revision": lone["revision"],
        "title": lone["title"],
        "fields": lone["fields"],
        "inherit_labels": [SERIAL],
    })
    .to_string()
    .into_bytes();
    let refused = lab
        .run(&unbound, Action::Save(unbound_body.clone()))
        .unwrap_err();
    assert_eq!(refused.0, 422);
    let refused = lab
        .run(&unbound, Action::SaveWithFieldIds(unbound_body))
        .unwrap_err();
    assert_eq!(refused.0, 422);

    let loc = lab.through(&alice, Layer::Loc);
    assert_eq!(
        save_inherit(&mut lab, &peer, Layer::Loc, &loc, &[SERIAL])
            .unwrap_err()
            .0,
        403
    );
    assert_eq!(last_save(&mut lab, &alice)["ok"], false);
    let refused = save_inherit(&mut lab, &viewer, Layer::Dev, &dev, &[SERIAL]).unwrap_err();
    assert_eq!((refused.0, refused.1), READ_ONLY);
    assert_eq!(last_save(&mut lab, &alice)["ok"], false);
    lab.c = context("UAT");
    let refused = save_inherit(&mut lab, &alice, Layer::Dev, &dev, &[SERIAL]).unwrap_err();
    assert_eq!((refused.0, refused.1), READ_ONLY);
    assert_eq!(last_save(&mut lab, &alice)["ok"], false);
    lab.c = context("DEV");
    assert_eq!(lab.dump(), before);
}

#[test]
fn omitted_inherit_labels_keeps_a_redundant_override() {
    let mut lab = Lab::new();
    let alice = layered(&mut lab);
    let mut loc = lab.through(&alice, Layer::Loc);
    set_label(&mut loc, SERIAL, "Serial");
    lab.save(&alice, Layer::Loc, &loc).unwrap();
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Estado");
    lab.save(&alice, Layer::Dev, &dev).unwrap();
    let mut cus = lab.through(&alice, Layer::Cus);
    set_label(&mut cus, SERIAL, "Condition");
    lab.save(&alice, Layer::Cus, &cus).unwrap();
    let mut loc = lab.through(&alice, Layer::Loc);
    set_label(&mut loc, SERIAL, "Estado");
    lab.save(&alice, Layer::Loc, &loc).unwrap();
    assert_eq!(overlay(&lab, "DEV")["patches"][SERIAL]["label"], "Estado");
    assert_eq!(overlay(&lab, "LOC")["patches"][SERIAL]["label"], "Estado");
    let kept = overlay(&lab, "DEV");
    let again = lab.through(&alice, Layer::Dev);
    save_inherit(&mut lab, &alice, Layer::Dev, &again, &[]).unwrap();
    assert_eq!(overlay(&lab, "DEV"), kept);
}

#[test]
fn inherit_labels_save_response_hides_higher_layer_fields_and_overrides() {
    let mut lab = Lab::new();
    let alice = inherited_setup(&mut lab);
    let note_id = id(&lab.get(&alice), "Note");
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Estado");
    let reply = save_inherit(&mut lab, &alice, Layer::Dev, &dev, &[SERIAL]).unwrap();
    let reply_ids: Vec<&str> = reply["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(
        !reply_ids.contains(&note_id.as_str()),
        "CUS field must not leak in DEV inherit_labels save response"
    );
    assert!(
        reply["layers"]["owners"].get(&note_id).is_none(),
        "CUS owner must not leak in DEV inherit_labels save response"
    );
    assert_eq!(field_id(&reply, SERIAL)["label"], "Estado");
    // Stored CUS overlay remains intact when read through CUS.
    let cus = lab.get(&alice);
    assert_eq!(field_id(&cus, SERIAL)["label"], "Condition");
    assert_eq!(field_id(&cus, &note_id)["label"], "Note");
}

#[test]
fn inherit_labels_same_layer_collision_returns_409_and_unrelated_duplicate_stays_422() {
    let mut lab = Lab::new();
    let alice = layered(&mut lab);
    let mut loc = lab.through(&alice, Layer::Loc);
    set_label(&mut loc, SERIAL, "Estado");
    lab.save(&alice, Layer::Loc, &loc).unwrap();
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Asset tag");
    fields(&mut dev).push(text("Estado"));
    lab.save(&alice, Layer::Dev, &dev).unwrap();
    let before = lab.dump();
    let audit_before = lab.run(&alice, Action::Audit).unwrap()["events"]
        .as_array()
        .unwrap()
        .len();

    // Same-layer collision caused by reverting SERIAL to inherited "Estado" -> 409 LABEL_CLASH.
    let mut dev = lab.through(&alice, Layer::Dev);
    set_label(&mut dev, SERIAL, "Estado");
    let refused = save_inherit(&mut lab, &alice, Layer::Dev, &dev, &[SERIAL]).unwrap_err();
    assert_eq!((refused.0, refused.1), CLASH);
    assert_eq!(lab.dump(), before);
    let events = lab.run(&alice, Action::Audit).unwrap();
    let list = events["events"].as_array().unwrap();
    assert_eq!(list.len(), audit_before + 1);
    assert_eq!(list[0]["ok"], false);
    assert_eq!(list[0]["target"], "DEV");

    // Unrelated duplicate labels (not involving the reverted field) still return 422.
    let mut unrelated = lab.through(&alice, Layer::Dev);
    set_label(&mut unrelated, SERIAL, "Estado");
    let state_id = id(&unrelated, "State");
    set_label(&mut unrelated, &state_id, "Dup");
    fields(&mut unrelated).push(text("Dup"));
    let refused = save_inherit(&mut lab, &alice, Layer::Dev, &unrelated, &[SERIAL]).unwrap_err();
    assert_eq!(
        (refused.0, refused.1),
        (422, "check title, labels and field types")
    );
    assert_eq!(lab.dump(), before);

    // Stale revision with unrelated duplicate labels still returns 422 before 409.
    let mut stale_unrelated = unrelated.clone();
    stale_unrelated["revision"] = json!(1);
    let refused =
        save_inherit(&mut lab, &alice, Layer::Dev, &stale_unrelated, &[SERIAL]).unwrap_err();
    assert_eq!(
        (refused.0, refused.1),
        (422, "check title, labels and field types")
    );
    assert_eq!(lab.dump(), before);

    // A label group with one inherited field AND two unrelated fields returns 422.
    let mut triple = lab.through(&alice, Layer::Dev);
    set_label(&mut triple, SERIAL, "Estado");
    set_label(&mut triple, &state_id, "Estado");
    let refused = save_inherit(&mut lab, &alice, Layer::Dev, &triple, &[SERIAL]).unwrap_err();
    assert_eq!(
        (refused.0, refused.1),
        (422, "check title, labels and field types")
    );
    assert_eq!(lab.dump(), before);
}
