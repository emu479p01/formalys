//! The designer's field layer history (`GET /api/field-provenance`): each
//! layer's own contribution, only up to the layer asked for, only for the
//! session's app, and nothing written. Synthetic data only.
use super::{
    COOKIE, Runtime, api, db,
    db::{Action, Result},
    impact_tests::{add_field, everything, relabel, save_layer},
    layers::Layer,
    operator,
    portable_tests::{Lab, context, status},
    provenance::{LayerQuery, Query},
    records::Request as Data,
};
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, header},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const STATUS: &str = "isv.asset.status";
const SERIAL: &str = "isv.asset.serial";
const UNKNOWN: (u16, &str) = (404, "unknown field");

fn core(version: i64, options: &[&str]) -> Value {
    json!({"core":"asset","version":version,"title":"Asset","fields":[
        {"key":"status","label":"Status","kind":"choice","required":true,"options":options},
        {"key":"serial","label":"Serial","kind":"text","required":false}]})
}

fn grant(lab: &mut Lab, user: &str, app: &str) {
    for layer in ["LOC", "CUS"] {
        operator::grant(&mut lab.db, &lab.c, user, app, layer, true).unwrap();
    }
}

/// Append `option` to a choice field as `layer`.
fn append(lab: &mut Lab, token: &str, layer: Layer, id: &str, option: &str) {
    save_layer(lab, token, layer, |fields| {
        let field = fields.iter_mut().find(|f| f["id"] == id).unwrap();
        field["options"].as_array_mut().unwrap().push(json!(option));
    });
}

/// alice's `inventory` and olga's `orders`, both bound to asset 2.
fn bound() -> (Lab, String, String) {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    let olga = lab.session("olga", "designer", "orders");
    lab.publish(&core(1, &["New", "Used"])).unwrap();
    lab.publish(&core(2, &["New", "Used"])).unwrap();
    lab.change("inventory", 2).unwrap();
    lab.change("orders", 2).unwrap();
    grant(&mut lab, "alice", "inventory");
    grant(&mut lab, "olga", "orders");
    (lab, alice, olga)
}

/// LOC relabels Status and appends to it, DEV leaves it, CUS relabels it and
/// also names "Used", which a core upgrade can leave in an overlay (see
/// `a_core_upgrade_leaves_an_option_already_present`).
fn example() -> (Lab, String, String) {
    let (mut lab, alice, olga) = bound();
    relabel(&mut lab, &alice, Layer::Loc, STATUS, "Estado");
    append(&mut lab, &alice, Layer::Loc, STATUS, "Refurbished");
    relabel(&mut lab, &alice, Layer::Cus, STATUS, "Condition");
    let body = json!({"patches":{STATUS:{"label":"Condition","options":["Used"]}}});
    lab.db
        .execute(
            "UPDATE overlays SET body=? WHERE app='inventory' AND layer='CUS'",
            [body.to_string()],
        )
        .unwrap();
    (lab, alice, olga)
}

/// One read, checked to have written nothing, whether it answers or refuses.
fn ask_at(
    lab: &mut Lab,
    token: &str,
    layer: Layer,
    field: &str,
    revision: Option<i64>,
) -> Result<Value> {
    let before = (everything(lab), std::fs::read(&lab.path).unwrap());
    let action = Action::FieldProvenance(Query {
        layer,
        field: field.into(),
    });
    let reply = db::scoped(&mut lab.db, &lab.c, token, action, None, revision);
    assert_eq!(everything(lab), before.0, "provenance wrote rows");
    assert_eq!(
        std::fs::read(&lab.path).unwrap(),
        before.1,
        "provenance wrote"
    );
    reply
}

fn ask(lab: &mut Lab, token: &str, layer: Layer, field: &str) -> Result<Value> {
    ask_at(lab, token, layer, field, None)
}

/// The ID of the field the view through CUS labels `label`.
fn id_of(lab: &mut Lab, token: &str, label: &str) -> String {
    let view = lab.run(token, Action::ReadLayer(Layer::Cus)).unwrap();
    let fields = view["fields"].as_array().unwrap();
    let field = fields.iter().find(|f| f["label"] == label).unwrap();
    field["id"].as_str().unwrap().to_owned()
}

fn layers(reply: &Value) -> Vec<(&str, &str)> {
    reply["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["layer"].as_str().unwrap(),
                s["contribution"].as_str().unwrap(),
            )
        })
        .collect()
}

/// The effective field must be the one `GET /api/form?layer=` shows.
fn same_as_form(lab: &mut Lab, token: &str, through: Layer, reply: &Value) {
    let view = lab.run(token, Action::ReadLayer(through)).unwrap();
    let id = &reply["field"]["id"];
    let fields = view["fields"].as_array().unwrap();
    let field = fields.iter().find(|f| f["id"] == *id).unwrap();
    let effective = &reply["effective"];
    for key in ["label", "kind", "required"] {
        assert_eq!(effective[key], field[key], "{through:?} {key}");
    }
    match effective["options"].as_array() {
        Some(options) => {
            let values: Vec<&Value> = options.iter().map(|o| &o["value"]).collect();
            assert_eq!(json!(values), field["options"], "{through:?}");
        }
        None => assert!(field.get("options").is_none()),
    }
    assert_eq!(
        view["layers"]["owners"][id.as_str().unwrap()],
        reply["field"]["owner"]
    );
    assert_eq!(view["revision"], reply["revision"]);
}

#[test]
fn every_layer_up_to_the_one_asked_for_shows_its_own_contribution() {
    let (mut lab, alice, _) = example();
    let revision = lab.get(&alice)["revision"].clone();
    let reply = ask(&mut lab, &alice, Layer::Cus, STATUS).unwrap();
    let all = json!(["New", "Used", "Refurbished"]);
    let expected = json!({
        "ok":true,"app":"inventory","revision":revision,"core":"asset","version":2,
        "through":"CUS",
        "field":{"id":STATUS,"owner":"ISV","kind":"choice","required":true},
        "steps":[
            {"layer":"ISV","contribution":"defined",
                "defined":{"label":"Status","kind":"choice","required":true,
                    "options":["New","Used"]},
                "label_override":null,"options_appended":[],"options_already_present":[],
                "result":{"label":"Status","options":["New","Used"]}},
            {"layer":"LOC","contribution":"patched","label_override":"Estado",
                "options_appended":["Refurbished"],"options_already_present":[],
                "result":{"label":"Estado","options":all}},
            {"layer":"DEV","contribution":"none","label_override":null,"options_appended":[],
                "options_already_present":[],"result":{"label":"Estado","options":all}},
            {"layer":"CUS","contribution":"patched","label_override":"Condition",
                "options_appended":[],"options_already_present":["Used"],
                "result":{"label":"Condition","options":all}}],
        "effective":{"label":"Condition","label_layer":"CUS","kind":"choice","required":true,
            "options":[{"value":"New","layer":"ISV"},{"value":"Used","layer":"ISV"},
                {"value":"Refurbished","layer":"LOC"}]},
        "saved_state":true,
        "inherited_label":{"label":"Estado","layer":"LOC"}});
    assert_eq!(reply, expected, "{reply}");
    // The same request gives the same bytes.
    let again = ask(&mut lab, &alice, Layer::Cus, STATUS).unwrap();
    assert_eq!(again.to_string(), reply.to_string());
    for through in Layer::ALL {
        let reply = ask(&mut lab, &alice, through, STATUS).unwrap();
        same_as_form(&mut lab, &alice, through, &reply);
    }
}

#[test]
fn a_core_upgrade_leaves_an_option_already_present() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&core(1, &["New", "Spare"])).unwrap();
    lab.publish(&core(2, &["New", "Spare", "Used"])).unwrap();
    lab.change("inventory", 1).unwrap();
    grant(&mut lab, "alice", "inventory");
    append(&mut lab, &alice, Layer::Cus, STATUS, "Used");
    let before = ask(&mut lab, &alice, Layer::Cus, STATUS).unwrap();
    assert_eq!(before["steps"][3]["options_appended"], json!(["Used"]));
    assert_eq!(before["effective"]["options"][2]["layer"], "CUS");

    lab.change("inventory", 2).unwrap();
    let after = ask(&mut lab, &alice, Layer::Cus, STATUS).unwrap();
    assert_eq!(after["version"], 2);
    let step = &after["steps"][3];
    assert_eq!(step["contribution"], "patched");
    assert_eq!(step["label_override"], Value::Null);
    assert_eq!(step["options_appended"], json!([]));
    assert_eq!(step["options_already_present"], json!(["Used"]));
    let used = json!({"value":"Used","layer":"ISV"});
    assert!(
        after["effective"]["options"]
            .as_array()
            .unwrap()
            .contains(&used)
    );
    // No patch set the label, so it is still the owner's.
    assert_eq!(after["effective"]["label_layer"], "ISV");
    same_as_form(&mut lab, &alice, Layer::Cus, &after);
}

#[test]
fn dev_and_cus_fields_start_at_their_owner() {
    let (mut lab, alice, _) = bound();
    add_field(&mut lab, &alice, Layer::Dev, "Keeper");
    add_field(&mut lab, &alice, Layer::Cus, "Note");
    let keeper = id_of(&mut lab, &alice, "Keeper");
    let note = id_of(&mut lab, &alice, "Note");
    relabel(&mut lab, &alice, Layer::Cus, &keeper, "Custodian");

    let reply = ask(&mut lab, &alice, Layer::Cus, &keeper).unwrap();
    assert_eq!(
        reply["field"],
        json!({"id":keeper,"owner":"DEV","kind":"text","required":false})
    );
    assert_eq!(layers(&reply), [("DEV", "defined"), ("CUS", "patched")]);
    assert_eq!(
        reply["steps"][0]["defined"],
        json!({"label":"Keeper","kind":"text","required":false,"options":null})
    );
    assert_eq!(
        reply["steps"][0]["result"],
        json!({"label":"Keeper","options":null})
    );
    assert!(reply["steps"][1].get("defined").is_none());
    assert_eq!(reply["steps"][1]["options_appended"], json!([]));
    assert_eq!(reply["steps"][1]["options_already_present"], json!([]));
    assert_eq!(reply["effective"]["label"], "Custodian");
    assert_eq!(reply["effective"]["label_layer"], "CUS");
    assert_eq!(reply["effective"]["options"], Value::Null);
    same_as_form(&mut lab, &alice, Layer::Cus, &reply);

    let reply = ask(&mut lab, &alice, Layer::Cus, &note).unwrap();
    assert_eq!(reply["field"]["owner"], "CUS");
    assert_eq!(layers(&reply), [("CUS", "defined")]);
    assert_eq!(reply["effective"]["label_layer"], "CUS");
    same_as_form(&mut lab, &alice, Layer::Cus, &reply);
}

#[test]
fn layers_above_the_one_asked_for_stay_unknown() {
    let (mut lab, alice, _) = example();
    add_field(&mut lab, &alice, Layer::Dev, "Keeper");
    add_field(&mut lab, &alice, Layer::Cus, "Note");
    let keeper = id_of(&mut lab, &alice, "Keeper");
    let note = id_of(&mut lab, &alice, "Note");

    let reply = ask(&mut lab, &alice, Layer::Loc, STATUS).unwrap();
    assert_eq!(layers(&reply), [("ISV", "defined"), ("LOC", "patched")]);
    assert_eq!(reply["through"], "LOC");
    assert_eq!(reply["effective"]["label"], "Estado");
    assert!(!reply.to_string().contains("Condition"));
    let reply = ask(&mut lab, &alice, Layer::Isv, STATUS).unwrap();
    assert_eq!(layers(&reply), [("ISV", "defined")]);
    assert!(!reply.to_string().contains("Refurbished"));

    for (through, field) in [
        (Layer::Dev, note.as_str()),
        (Layer::Loc, keeper.as_str()),
        (Layer::Isv, keeper.as_str()),
        (Layer::Cus, "cus.f0000000000000000"),
        (Layer::Dev, "no such field"),
        (Layer::Cus, "isv.asset.statu"),
    ] {
        assert_eq!(
            status(ask(&mut lab, &alice, through, field)),
            UNKNOWN,
            "{through:?} {field}"
        );
    }
}

#[test]
fn an_app_sees_only_its_own_contributions_to_a_shared_core() {
    let (mut lab, alice, olga) = bound();
    relabel(&mut lab, &alice, Layer::Dev, SERIAL, "Asset tag");
    add_field(&mut lab, &alice, Layer::Dev, "Keeper");
    relabel(&mut lab, &olga, Layer::Loc, SERIAL, "Order serial");
    append(&mut lab, &olga, Layer::Cus, STATUS, "Returned");
    let keeper = id_of(&mut lab, &alice, "Keeper");

    let mine = ask(&mut lab, &alice, Layer::Cus, SERIAL).unwrap();
    assert_eq!(mine["app"], "inventory");
    assert_eq!(mine["steps"][1]["contribution"], "none");
    assert_eq!(mine["steps"][2]["label_override"], "Asset tag");
    let theirs = ask(&mut lab, &olga, Layer::Cus, SERIAL).unwrap();
    assert_eq!(theirs["app"], "orders");
    assert_eq!(theirs["steps"][1]["label_override"], "Order serial");
    assert_eq!(theirs["steps"][2]["contribution"], "none");
    for text in ["Asset tag", "Keeper", "inventory"] {
        assert!(!theirs.to_string().contains(text), "{text}");
    }
    let status_of_mine = ask(&mut lab, &alice, Layer::Cus, STATUS).unwrap();
    assert!(!status_of_mine.to_string().contains("Returned"));
    assert_eq!(status(ask(&mut lab, &olga, Layer::Cus, &keeper)), UNKNOWN);
}

#[test]
fn only_a_designer_of_the_app_reads_history_in_any_environment() {
    let (mut lab, alice, _) = example();
    let viewer = lab.session("bob", "viewer", "inventory");
    let admin = lab.session("boss", "app-admin", "inventory");
    let peer = lab.session("peer", "designer", "inventory");
    let revision = lab.get(&alice)["revision"].as_i64().unwrap();
    for env in ["DEV", "UAT", "PROD"] {
        lab.c = context(env);
        for token in [&viewer, &admin] {
            // The role is checked first: neither the revision nor the field matters.
            for (field, seen) in [(STATUS, None), ("nothing", Some(revision + 1))] {
                let refused = ask_at(&mut lab, token, Layer::Cus, field, seen);
                assert_eq!(status(refused), (403, "permission denied"), "{env}");
            }
        }
        // No layer grant is needed to read.
        for token in [&alice, &peer] {
            let reply = ask(&mut lab, token, Layer::Cus, STATUS).unwrap();
            assert_eq!(layers(&reply).len(), 4, "{env}");
        }
    }
    let gone = ask(&mut lab, "not a session", Layer::Cus, STATUS);
    assert_eq!(status(gone), (401, "sign in required"));
}

#[test]
fn a_changed_form_is_refused_before_anything_about_layers() {
    let (mut lab, alice, _) = example();
    let revision = lab.get(&alice)["revision"].as_i64().unwrap();
    let reply = ask_at(&mut lab, &alice, Layer::Cus, STATUS, Some(revision)).unwrap();
    assert_eq!(reply["revision"], revision);
    let changed = (409, "form changed, reload to see provenance");
    for (field, seen) in [(STATUS, revision - 1), ("nothing", revision + 1)] {
        let refused = ask_at(&mut lab, &alice, Layer::Cus, field, Some(seen));
        assert_eq!(status(refused), changed);
    }
    let lone = lab.session("lee", "designer", "other");
    let refused = ask_at(&mut lab, &lone, Layer::Cus, "nothing", Some(9));
    assert_eq!(status(refused), changed);
}

#[test]
fn an_unbound_app_has_no_layer_history() {
    let (mut lab, ..) = bound();
    let lone = lab.session("lee", "designer", "other");
    let item = lab.get(&lone)["fields"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for field in [item.as_str(), STATUS, "nothing"] {
        for through in Layer::ALL {
            let refused = ask(&mut lab, &lone, through, field);
            assert_eq!(status(refused), (409, "form is not layered"));
        }
    }
}

#[test]
fn an_adopted_app_shows_its_old_fields_as_dev_and_no_values() {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    let item = lab.get(&alice)["fields"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    lab.record(&alice, json!(["SENTINEL-RECORD"]));
    let view = json!({"op":"create","name":"SENTINEL-VIEW","q":"SENTINEL-SEARCH",
        "sort":{"by":0,"dir":"asc"},"filter":null});
    lab.data(&alice, Data::ChangeView(view.to_string().into_bytes()));
    lab.session("sentinel-member", "viewer", "inventory");
    let mut optional = core(1, &["New", "Used"]);
    optional["fields"][0]["required"] = json!(false);
    lab.publish(&optional).unwrap();
    lab.change("inventory", 1).unwrap();
    grant(&mut lab, "alice", "inventory");

    let reply = ask(&mut lab, &alice, Layer::Cus, &item).unwrap();
    assert_eq!(reply["field"]["owner"], "DEV");
    assert_eq!(layers(&reply), [("DEV", "defined"), ("CUS", "none")]);
    assert_eq!(reply["effective"]["label"], "Item");
    same_as_form(&mut lab, &alice, Layer::Cus, &reply);
    let status_field = ask(&mut lab, &alice, Layer::Cus, STATUS).unwrap();
    let text = format!("{reply}{status_field}");
    for secret in ["SENTINEL", "sentinel", "alice", "Serial", "title", &alice] {
        assert!(!text.contains(secret), "{secret}: {text}");
    }
}

#[tokio::test]
async fn the_route_needs_a_scope_and_one_exact_query() {
    let (lab, alice, _) = example();
    let state = Arc::new(Runtime {
        context: context("DEV"),
        db: Mutex::new(db::open(&lab.path, &lab.c, false).unwrap()),
        attempts: Mutex::new(Vec::new()),
        slots: tokio::sync::Semaphore::new(1),
        active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        update_client: None,
    });
    let call = |query: String, scope: Option<&str>, revision: Option<&str>| {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={alice}").parse().unwrap());
        for (name, value) in [
            ("x-formalys-scope", scope),
            ("x-formalys-form-revision", revision),
        ] {
            if let Some(value) = value {
                headers.insert(name, value.parse().unwrap());
            }
        }
        api(
            State(state.clone()),
            Method::GET,
            format!("/api/field-provenance{query}").parse().unwrap(),
            headers,
            Ok(Bytes::new()),
        )
    };
    let good = format!("?layer=CUS&field={STATUS}");
    let mine = Some("alice/inventory");
    let response = call(good.clone(), mine, None).await.unwrap();
    assert_eq!(response.status(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reply["field"]["id"], STATUS);
    // Percent encoding reaches the same field.
    let encoded = "?field=isv%2Easset%2Estatus&layer=CUS".to_owned();
    assert_eq!(call(encoded, mine, None).await.unwrap().status(), 200);

    for (scope, revision, expected) in [
        (None, None, (400, "scope required")),
        (Some("alice/orders"), None, (412, "session changed")),
        (mine, Some("0"), (400, "invalid form revision")),
        (mine, Some("x"), (400, "invalid form revision")),
        (
            mine,
            Some("999"),
            (409, "form changed, reload to see provenance"),
        ),
    ] {
        let refused = call(good.clone(), scope, revision).await.unwrap_err();
        assert_eq!((refused.0, refused.1), expected);
    }
    let long = "x".repeat(201);
    for query in [
        String::new(),
        "?".into(),
        "?layer=CUS".into(),
        format!("?field={STATUS}"),
        "?layer=CUS&field=".into(),
        format!("?layer=CUS&field={long}"),
        format!("?layer=cus&field={STATUS}"),
        format!("?layer=SYS&field={STATUS}"),
        format!("?layer=CUS&field={STATUS}&app=orders"),
        format!("?layer=CUS&layer=DEV&field={STATUS}"),
        format!("?layer=CUS&field={STATUS}&field={SERIAL}"),
    ] {
        let refused = call(query.clone(), mine, None).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (422, "invalid query"), "{query}");
    }
    // 200 bytes is a lookup like any other.
    let edge = format!("?layer=CUS&field={}", "x".repeat(200));
    assert_eq!(call(edge, mine, None).await.unwrap_err().0, 404);
}

#[test]
fn the_form_tells_the_ui_whether_the_session_is_a_designer() {
    let (mut lab, alice, _) = example();
    let viewer = lab.session("bob", "viewer", "inventory");
    let admin = lab.session("boss", "app-admin", "inventory");
    for env in ["DEV", "UAT", "PROD"] {
        lab.c = context(env);
        assert_eq!(lab.get(&alice)["layers"]["history"], json!(true), "{env}");
        assert_eq!(lab.get(&viewer)["layers"]["history"], json!(false), "{env}");
        assert_eq!(lab.get(&admin)["layers"]["history"], json!(false), "{env}");
    }
}

#[test]
fn an_empty_stored_patch_contributes_nothing() {
    let (mut lab, alice, _) = example();
    lab.db
        .execute(
            "UPDATE overlays SET body=? WHERE app='inventory' AND layer='DEV'",
            [json!({"patches":{STATUS:{}}}).to_string()],
        )
        .unwrap();
    let reply = ask(&mut lab, &alice, Layer::Cus, STATUS).unwrap();
    let dev = &reply["steps"][2];
    assert_eq!(dev["layer"], "DEV");
    assert_eq!(dev["contribution"], "none");
    assert_eq!(dev["label_override"], Value::Null);
}

#[test]
fn inherited_label_is_the_last_layer_below_through() {
    let (mut lab, alice, _) = example();
    add_field(&mut lab, &alice, Layer::Dev, "Keeper");
    add_field(&mut lab, &alice, Layer::Cus, "Note");
    let keeper = id_of(&mut lab, &alice, "Keeper");
    let note = id_of(&mut lab, &alice, "Note");
    relabel(&mut lab, &alice, Layer::Dev, STATUS, "Asset status");
    relabel(&mut lab, &alice, Layer::Cus, &keeper, "Custodian");

    let through_isv = ask(&mut lab, &alice, Layer::Isv, STATUS).unwrap();
    assert_eq!(through_isv["inherited_label"], Value::Null);
    assert_eq!(through_isv["effective"]["label"], "Status");
    assert!(!through_isv.to_string().contains("Estado"));
    assert!(!through_isv.to_string().contains("Asset status"));
    assert!(!through_isv.to_string().contains("Condition"));

    let through_loc = ask(&mut lab, &alice, Layer::Loc, STATUS).unwrap();
    assert_eq!(
        through_loc["inherited_label"],
        json!({"label":"Status","layer":"ISV"})
    );
    assert_eq!(through_loc["steps"][1]["label_override"], "Estado");
    assert!(!through_loc.to_string().contains("Asset status"));
    assert!(!through_loc.to_string().contains("Condition"));

    let through_dev = ask(&mut lab, &alice, Layer::Dev, STATUS).unwrap();
    assert_eq!(
        through_dev["inherited_label"],
        json!({"label":"Estado","layer":"LOC"})
    );
    assert_eq!(through_dev["steps"][2]["label_override"], "Asset status");
    assert!(!through_dev.to_string().contains("Condition"));

    let through_cus = ask(&mut lab, &alice, Layer::Cus, STATUS).unwrap();
    assert_eq!(
        through_cus["inherited_label"],
        json!({"label":"Asset status","layer":"DEV"})
    );
    assert_eq!(through_cus["steps"][3]["label_override"], "Condition");

    let keeper_dev = ask(&mut lab, &alice, Layer::Dev, &keeper).unwrap();
    assert_eq!(keeper_dev["field"]["owner"], "DEV");
    assert_eq!(keeper_dev["inherited_label"], Value::Null);
    assert!(!keeper_dev.to_string().contains("Custodian"));

    let keeper_cus = ask(&mut lab, &alice, Layer::Cus, &keeper).unwrap();
    assert_eq!(
        keeper_cus["inherited_label"],
        json!({"label":"Keeper","layer":"DEV"})
    );

    let note_cus = ask(&mut lab, &alice, Layer::Cus, &note).unwrap();
    assert_eq!(note_cus["field"]["owner"], "CUS");
    assert_eq!(note_cus["inherited_label"], Value::Null);

    for (through, field) in [
        (Layer::Loc, keeper.as_str()),
        (Layer::Dev, note.as_str()),
        (Layer::Isv, keeper.as_str()),
    ] {
        assert_eq!(
            status(ask(&mut lab, &alice, through, field)),
            UNKNOWN,
            "{through:?} {field}"
        );
    }

    let again = ask(&mut lab, &alice, Layer::Cus, STATUS).unwrap();
    assert_eq!(again.to_string(), through_cus.to_string());
}

const PRIORITY: &str = "isv.asset.priority";

fn ticket_core(version: i64) -> Value {
    json!({"core":"asset","version":version,"title":"Asset","fields":[
        {"key":"status","label":"Status","kind":"choice","required":true,
            "options":["New","Used"]},
        {"key":"serial","label":"Serial","kind":"text","required":false},
        {"key":"priority","label":"Priority","kind":"choice","required":false,
            "options":["Low","High"]}]})
}

/// Bound inventory with Status, Serial and Priority, plus LOC/CUS grants.
fn layered() -> (Lab, String) {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&ticket_core(1)).unwrap();
    lab.publish(&ticket_core(2)).unwrap();
    lab.change("inventory", 2).unwrap();
    grant(&mut lab, "alice", "inventory");
    (lab, alice)
}

/// Store an explicit label patch that a save would drop as redundant.
fn plant_label(lab: &mut Lab, layer: Layer, id: &str, label: &str) {
    let body: String = lab
        .db
        .query_row(
            "SELECT body FROM overlays WHERE app='inventory' AND layer=?",
            [layer.name()],
            |r| r.get(0),
        )
        .unwrap();
    let mut overlay: Value = serde_json::from_str(&body).unwrap();
    let patches = overlay["patches"].as_object_mut().unwrap();
    let mut patch = patches.get(id).cloned().unwrap_or_else(|| json!({}));
    patch["label"] = json!(label);
    patches.insert(id.to_owned(), patch);
    lab.db
        .execute(
            "UPDATE overlays SET body=? WHERE app='inventory' AND layer=?",
            rusqlite::params![overlay.to_string(), layer.name()],
        )
        .unwrap();
}

fn ask_overrides_at(
    lab: &mut Lab,
    token: &str,
    layer: Layer,
    revision: Option<i64>,
) -> Result<Value> {
    let before = (everything(lab), std::fs::read(&lab.path).unwrap());
    let action = Action::LayerLabelOverrides(LayerQuery { layer });
    let reply = db::scoped(&mut lab.db, &lab.c, token, action, None, revision);
    assert_eq!(everything(lab), before.0, "label overrides wrote rows");
    assert_eq!(
        std::fs::read(&lab.path).unwrap(),
        before.1,
        "label overrides wrote"
    );
    reply
}

fn ask_overrides(lab: &mut Lab, token: &str, layer: Layer) -> Result<Value> {
    ask_overrides_at(lab, token, layer, None)
}

fn override_ids(reply: &Value) -> Vec<&str> {
    reply["overrides"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["field"]["id"].as_str().unwrap())
        .collect()
}

#[test]
fn layer_label_overrides_lists_local_and_redundant_and_excludes_owner_and_options_only() {
    let (mut lab, alice) = layered();
    relabel(&mut lab, &alice, Layer::Loc, STATUS, "Estado");
    relabel(&mut lab, &alice, Layer::Dev, STATUS, "Asset status");
    plant_label(&mut lab, Layer::Dev, SERIAL, "Serial");
    append(&mut lab, &alice, Layer::Dev, PRIORITY, "Urgent");
    add_field(&mut lab, &alice, Layer::Dev, "Keeper");
    let keeper = id_of(&mut lab, &alice, "Keeper");
    let revision = lab.get(&alice)["revision"].clone();

    let reply = ask_overrides(&mut lab, &alice, Layer::Dev).unwrap();
    let expected = json!({
        "ok": true,
        "app": "inventory",
        "revision": revision,
        "core": "asset",
        "version": 2,
        "layer": "DEV",
        "saved_state": true,
        "overrides": [
            {
                "field": {"id": STATUS, "owner": "ISV", "kind": "choice", "required": true},
                "current_label": "Asset status",
                "inherited_label": {"label": "Estado", "layer": "LOC"},
                "redundant": false
            },
            {
                "field": {"id": SERIAL, "owner": "ISV", "kind": "text", "required": false},
                "current_label": "Serial",
                "inherited_label": {"label": "Serial", "layer": "ISV"},
                "redundant": true
            }
        ]
    });
    assert_eq!(reply, expected, "{reply}");
    assert_eq!(override_ids(&reply), [STATUS, SERIAL]);
    let text = reply.to_string();
    for hidden in [PRIORITY, keeper.as_str(), "Urgent", "Keeper", "Priority"] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
    let again = ask_overrides(&mut lab, &alice, Layer::Dev).unwrap();
    assert_eq!(again.to_string(), reply.to_string());

    let isv = ask_overrides(&mut lab, &alice, Layer::Isv).unwrap();
    assert_eq!(isv["layer"], "ISV");
    assert_eq!(isv["overrides"], json!([]));
    assert_eq!(isv["saved_state"], true);
}

#[test]
fn layer_label_overrides_no_higher_layer_disclosure() {
    let (mut lab, alice) = layered();
    relabel(&mut lab, &alice, Layer::Loc, STATUS, "Estado");
    relabel(&mut lab, &alice, Layer::Dev, SERIAL, "Asset tag");
    relabel(&mut lab, &alice, Layer::Cus, STATUS, "Condition");
    add_field(&mut lab, &alice, Layer::Cus, "Note");
    let note = id_of(&mut lab, &alice, "Note");

    let loc = ask_overrides(&mut lab, &alice, Layer::Loc).unwrap();
    assert_eq!(override_ids(&loc), [STATUS]);
    assert_eq!(loc["overrides"][0]["current_label"], "Estado");
    assert_eq!(
        loc["overrides"][0]["inherited_label"],
        json!({"label":"Status","layer":"ISV"})
    );
    let loc_text = loc.to_string();
    for hidden in [
        "Asset tag",
        "Condition",
        "Note",
        note.as_str(),
        SERIAL,
        "CUS",
        "DEV",
    ] {
        assert!(!loc_text.contains(hidden), "{hidden}: {loc_text}");
    }

    let dev = ask_overrides(&mut lab, &alice, Layer::Dev).unwrap();
    assert_eq!(override_ids(&dev), [SERIAL]);
    assert_eq!(dev["overrides"][0]["current_label"], "Asset tag");
    assert_eq!(
        dev["overrides"][0]["inherited_label"],
        json!({"label":"Serial","layer":"ISV"})
    );
    let dev_text = dev.to_string();
    for hidden in ["Condition", "Note", note.as_str(), "CUS"] {
        assert!(!dev_text.contains(hidden), "{hidden}: {dev_text}");
    }
}

#[test]
fn layer_label_overrides_role_scope_revision_and_errors() {
    let (mut lab, alice) = layered();
    relabel(&mut lab, &alice, Layer::Dev, STATUS, "Asset status");
    let viewer = lab.session("bob", "viewer", "inventory");
    let editor = lab.session("erin", "viewer", "inventory");
    lab.db
        .execute("UPDATE principals SET editor=1 WHERE user='erin'", [])
        .unwrap();
    let admin = lab.session("boss", "app-admin", "inventory");
    let revision = lab.get(&alice)["revision"].as_i64().unwrap();

    for env in ["DEV", "UAT", "PROD"] {
        lab.c = context(env);
        let reply = ask_overrides(&mut lab, &alice, Layer::Dev).unwrap();
        assert_eq!(
            reply["overrides"][0]["current_label"], "Asset status",
            "{env}"
        );
        for token in [&viewer, &editor, &admin] {
            let refused = ask_overrides_at(&mut lab, token, Layer::Dev, Some(revision + 1));
            assert_eq!(status(refused), (403, "permission denied"), "{env}");
        }
    }
    lab.c = context("DEV");

    let matching = ask_overrides_at(&mut lab, &alice, Layer::Dev, Some(revision)).unwrap();
    assert_eq!(matching["revision"], revision);
    let stale = ask_overrides_at(&mut lab, &alice, Layer::Dev, Some(revision + 1));
    assert_eq!(
        status(stale),
        (409, "form changed, reload to see label overrides")
    );

    let lone = lab.session("lee", "designer", "other");
    let unbound = ask_overrides(&mut lab, &lone, Layer::Dev);
    assert_eq!(status(unbound), (409, "form is not layered"));
}

#[tokio::test]
async fn layer_label_overrides_route_needs_a_scope_and_one_exact_query() {
    let (lab, alice) = layered();
    let state = Arc::new(Runtime {
        context: context("DEV"),
        db: Mutex::new(db::open(&lab.path, &lab.c, false).unwrap()),
        attempts: Mutex::new(Vec::new()),
        slots: tokio::sync::Semaphore::new(1),
        active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        update_client: None,
    });
    let call = |query: String, scope: Option<&str>, revision: Option<&str>| {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, format!("{COOKIE}={alice}").parse().unwrap());
        for (name, value) in [
            ("x-formalys-scope", scope),
            ("x-formalys-form-revision", revision),
        ] {
            if let Some(value) = value {
                headers.insert(name, value.parse().unwrap());
            }
        }
        api(
            State(state.clone()),
            Method::GET,
            format!("/api/layer-label-overrides{query}")
                .parse()
                .unwrap(),
            headers,
            Ok(Bytes::new()),
        )
    };
    let mine = Some("alice/inventory");
    let response = call("?layer=DEV".into(), mine, None).await.unwrap();
    assert_eq!(response.status(), 200);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reply["layer"], "DEV");
    assert_eq!(reply["overrides"], json!([]));

    for (scope, revision, expected) in [
        (None, None, (400, "scope required")),
        (Some("alice/orders"), None, (412, "session changed")),
        (mine, Some("0"), (400, "invalid form revision")),
        (mine, Some("x"), (400, "invalid form revision")),
        (
            mine,
            Some("999"),
            (409, "form changed, reload to see label overrides"),
        ),
    ] {
        let refused = call("?layer=DEV".into(), scope, revision)
            .await
            .unwrap_err();
        assert_eq!((refused.0, refused.1), expected);
    }

    let mut invalid = HeaderMap::new();
    invalid.insert(header::COOKIE, format!("{COOKIE}={alice}").parse().unwrap());
    invalid.append("x-formalys-scope", "alice/inventory".parse().unwrap());
    invalid.append("x-formalys-scope", "alice/inventory".parse().unwrap());
    let refused = api(
        State(state.clone()),
        Method::GET,
        "/api/layer-label-overrides?layer=DEV".parse().unwrap(),
        invalid,
        Ok(Bytes::new()),
    )
    .await
    .unwrap_err();
    assert_eq!((refused.0, refused.1), (400, "invalid scope"));

    for query in [
        String::new(),
        "?".into(),
        "?layer=".into(),
        "?layer=dev".into(),
        "?layer=SYS".into(),
        "?field=isv.asset.status".into(),
        "?layer=DEV&app=orders".into(),
        "?layer=DEV&layer=CUS".into(),
        "?layer=DEV&field=isv.asset.status".into(),
    ] {
        let refused = call(query.clone(), mine, None).await.unwrap_err();
        assert_eq!((refused.0, refused.1), (422, "invalid query"), "{query}");
    }
}

#[test]
fn layer_label_overrides_ignores_corrupt_higher_layer_overlay() {
    let (mut lab, alice) = layered();
    relabel(&mut lab, &alice, Layer::Loc, STATUS, "Estado");
    relabel(&mut lab, &alice, Layer::Dev, SERIAL, "Asset tag");
    relabel(&mut lab, &alice, Layer::Cus, STATUS, "Condition");
    add_field(&mut lab, &alice, Layer::Cus, "CusOnly");
    let cus_only_id = id_of(&mut lab, &alice, "CusOnly");

    // Store a schema-invalid JSON overlay at CUS (valid JSON for SQLite CHECK,
    // invalid Overlay shape) AND corrupt the CUS-only field's id in published
    // `forms.body`; lower-layer queries must never fail on higher-layer storage.
    lab.db
        .execute(
            "UPDATE overlays SET body='{\"unexpected\":true}' WHERE app='inventory' AND layer='CUS'",
            [],
        )
        .unwrap();
    let form_body: String = lab
        .db
        .query_row("SELECT body FROM forms WHERE app='inventory'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let mut form_json: Value = serde_json::from_str(&form_body).unwrap();
    let fields = form_json["fields"].as_array_mut().unwrap();
    for field in fields.iter_mut() {
        if field["id"] == cus_only_id {
            field["id"] = json!("REPLACE_ID_WITH_OUT_OF_RANGE_NUM");
            field["corrupt_num"] = json!("REPLACE_WITH_OUT_OF_RANGE_NUM");
        }
    }
    // Also append a plain non-JSON scalar string entry to `fields`.
    fields.push(json!("corrupt-scalar-not-json"));
    let patched_body = form_json
        .to_string()
        .replace("\"REPLACE_ID_WITH_OUT_OF_RANGE_NUM\"", "1e99999")
        .replace("\"REPLACE_WITH_OUT_OF_RANGE_NUM\"", "1e99999");
    lab.db
        .execute(
            "UPDATE forms SET body=? WHERE app='inventory'",
            [patched_body],
        )
        .unwrap();

    let isv = ask_overrides(&mut lab, &alice, Layer::Isv).unwrap();
    assert_eq!(isv["overrides"], json!([]));

    let loc = ask_overrides(&mut lab, &alice, Layer::Loc).unwrap();
    assert_eq!(override_ids(&loc), [STATUS]);
    assert_eq!(loc["overrides"][0]["current_label"], "Estado");

    let dev = ask_overrides(&mut lab, &alice, Layer::Dev).unwrap();
    assert_eq!(override_ids(&dev), [SERIAL]);
    assert_eq!(dev["overrides"][0]["current_label"], "Asset tag");

    // Querying CUS itself still fails cleanly because CUS overlay is corrupt.
    let cus = ask_overrides(&mut lab, &alice, Layer::Cus);
    assert_eq!(status(cus), (500, "invalid stored layers"));

    // Invalid boolean revision in `forms.body` is rejected as invalid stored form.
    form_json["revision"] = json!(true);
    lab.db
        .execute(
            "UPDATE forms SET body=? WHERE app='inventory'",
            [form_json.to_string()],
        )
        .unwrap();
    let bad_rev = ask_overrides(&mut lab, &alice, Layer::Dev);
    assert_eq!(status(bad_rev), (500, "invalid stored form"));
}
