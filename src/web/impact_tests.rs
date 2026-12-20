//! The designer's core change assessment (`POST /api/core-review` with a
//! version): it must give the verdict of `core-change-preview`, name every
//! blocker, and write nothing. Synthetic data only.
use super::{
    COOKIE, Runtime, api, db,
    db::Action,
    layers::Layer,
    operator,
    portable_tests::{Lab, asset, context, status},
    records::Request as Data,
};
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, header},
};
use rusqlite::params;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const BOUGHT: &str = "isv.asset.bought";
const SERIAL: &str = "isv.asset.serial";
const STATE: &str = "isv.asset.state";

/// Asset 1 and 2 are installed and alice's `inventory` is bound to `version`.
/// Its fields are Item (its own, required), Serial, State and, from 2, Bought.
fn bound(version: i64) -> (Lab, String) {
    let mut lab = Lab::new();
    let alice = lab.session("alice", "designer", "inventory");
    lab.publish(&asset(1)).unwrap();
    lab.publish(&asset(2)).unwrap();
    lab.change("inventory", version).unwrap();
    (lab, alice)
}

/// A version the publisher would refuse, stored directly: version 2, edited.
pub(super) fn crafted(lab: &mut Lab, version: i64, edit: impl Fn(&mut Value)) {
    let mut core = asset(2);
    core["version"] = json!(version);
    edit(&mut core);
    lab.db
        .execute(
            "INSERT INTO cores(name,version,body) VALUES('asset',?,?)",
            params![version, core.to_string()],
        )
        .unwrap();
}

pub(super) fn view(lab: &mut Lab, token: &str, name: &str, sort: Value, filter: Value) -> Value {
    let view = json!({"op":"create","name":name,"q":"","sort":{"by":sort,"dir":"asc"},
        "filter":filter});
    lab.data(token, Data::ChangeView(view.to_string().into_bytes()))["id"].clone()
}

/// Save one layer of alice's app after `edit` changes its posted fields.
pub(super) fn save_layer(lab: &mut Lab, token: &str, layer: Layer, edit: impl Fn(&mut Vec<Value>)) {
    let seen = lab.run(token, Action::ReadLayer(layer)).unwrap();
    let mut fields = seen["fields"].as_array().unwrap().clone();
    edit(&mut fields);
    let body = json!({"revision":seen["revision"],"title":seen["title"],"fields":fields});
    lab.run(
        token,
        Action::SaveLayer(layer, body.to_string().into_bytes()),
    )
    .unwrap();
}

pub(super) fn relabel(lab: &mut Lab, token: &str, layer: Layer, id: &str, label: &str) {
    save_layer(lab, token, layer, |fields| {
        let field = fields.iter_mut().find(|f| f["id"] == id).unwrap();
        field["label"] = json!(label);
    });
}

pub(super) fn add_field(lab: &mut Lab, token: &str, layer: Layer, label: &str) {
    save_layer(lab, token, layer, |fields| {
        fields.push(json!({"label":label,"kind":"text","required":false}));
    });
}

/// Every table a read must leave alone.
pub(super) fn everything(lab: &Lab) -> Vec<String> {
    let mut rows = lab.dump();
    for sql in [
        "SELECT app||core||version||from_version||app_revision||impact||expires||hex(digest)
            FROM change_previews ORDER BY app",
        "SELECT user||role||app||hex(digest) FROM principals ORDER BY user",
        "SELECT user||expires||hex(digest) FROM sessions ORDER BY rowid",
        "SELECT user||app||layer FROM layer_grants ORDER BY user,app,layer",
        "SELECT CAST(count(*) AS TEXT) FROM records",
        "SELECT CAST(total_changes() AS TEXT)",
    ] {
        rows.extend(lab.query(sql));
    }
    rows
}

/// The review of `version`, after checking that it wrote nothing and that its
/// verdict is the one `core-change-preview` gives for the same state.
fn parity(lab: &mut Lab, token: &str, app: &str, version: i64) -> Value {
    let before = everything(lab);
    let reply = lab
        .review(token, &format!(r#"{{"version":{version}}}"#))
        .unwrap();
    assert_eq!(everything(lab), before, "review wrote");
    let assessment = &reply["assessment"];
    assert_eq!(assessment["version"], version);
    assert_eq!(assessment["from_version"], reply["current_version"]);
    match lab.preview(app, version) {
        Ok(preview) => {
            assert_eq!(assessment["outcome"], "safe", "{assessment}");
            assert_eq!(assessment["blockers"], json!([]));
            assert_eq!(reply["impact"], preview["impact"]);
            assert_eq!(
                assessment["app_revision"],
                preview["impact"]["app_revision"]
            );
        }
        Err(e) if assessment["outcome"] == "unchanged" => {
            assert_eq!((e.0, e.1), (409, "app is already at this core version"));
        }
        Err(e) => {
            assert_eq!(e.0, 409);
            assert_eq!(assessment["outcome"], "blocked", "{assessment}");
            assert_eq!(assessment["blockers"][0]["message"], e.1);
        }
    }
    reply
}

fn blockers(reply: &Value) -> &Value {
    &reply["assessment"]["blockers"]
}

fn layer<'a>(reply: &'a Value, name: &str) -> &'a Value {
    reply["assessment"]["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["layer"] == name)
        .unwrap()
}

#[test]
fn a_removed_field_names_its_values_and_its_views() {
    let (mut lab, alice) = bound(2);
    let first = lab.record(&alice, json!(["a", null, null, "2026-01-01"]));
    let second = lab.record(&alice, json!(["b", null, null, "2026-01-02"]));
    lab.record(&alice, json!(["c", null, null, null]));
    view(&mut lab, &alice, "one", json!(3), Value::Null);
    let other = view(&mut lab, &alice, "two", json!(3), Value::Null);

    let reply = parity(&mut lab, &alice, "inventory", 1);
    let values = json!({"code":"removed_field_has_values",
        "message":"records store values in a removed field",
        "field":BOUGHT,"label":"Bought","records":2});
    let views = json!({"code":"removed_field_in_view",
        "message":"a saved view uses a removed field",
        "field":BOUGHT,"label":"Bought","views":2});
    assert_eq!(*blockers(&reply), json!([values, views]));
    assert_eq!(reply["assessment"]["direction"], "rollback");
    // The stack composes, so the impact is still shown.
    assert_eq!(reply["impact"]["removed"][0]["id"], BOUGHT);

    lab.delete(&alice, &first);
    lab.delete(&alice, &second);
    lab.drop_view(&alice, &other);
    let reply = parity(&mut lab, &alice, "inventory", 1);
    let mut one = views.clone();
    one["views"] = json!(1);
    assert_eq!(*blockers(&reply), json!([one]));
}

#[test]
fn a_view_is_counted_once_whether_it_sorts_filters_or_both() {
    let (mut lab, alice) = bound(2);
    crafted(&mut lab, 3, |core| {
        core["fields"].as_array_mut().unwrap().remove(1);
    });
    let filter = json!({"field":2,"value":"New"});
    view(&mut lab, &alice, "both", json!(2), filter.clone());
    view(&mut lab, &alice, "sorts", json!(2), Value::Null);
    view(&mut lab, &alice, "filters", json!("id"), filter);
    view(&mut lab, &alice, "neither", json!("id"), Value::Null);
    let reply = parity(&mut lab, &alice, "inventory", 3);
    assert_eq!(
        *blockers(&reply),
        json!([{"code":"removed_field_in_view","message":"a saved view uses a removed field",
            "field":STATE,"label":"State","views":3}])
    );
}

#[test]
fn a_removed_option_names_its_records_and_its_views() {
    let (mut lab, alice) = bound(2);
    let held = lab.record(&alice, json!(["a", null, "Retired", null]));
    lab.record(&alice, json!(["b", null, "Used", null]));
    view(
        &mut lab,
        &alice,
        "old",
        json!("id"),
        json!({"field":2,"value":"Retired"}),
    );
    let stored = json!({"code":"removed_option_stored",
        "message":"records store a removed option",
        "field":STATE,"label":"State","option":"Retired","records":1});
    let filtered = json!({"code":"removed_option_in_view",
        "message":"a saved view uses a removed option",
        "field":STATE,"label":"State","option":"Retired","views":1});
    let reply = parity(&mut lab, &alice, "inventory", 1);
    assert_eq!(*blockers(&reply), json!([stored, filtered]));
    lab.delete(&alice, &held);
    let reply = parity(&mut lab, &alice, "inventory", 1);
    assert_eq!(*blockers(&reply), json!([filtered]));
}

#[test]
fn a_changed_type_and_a_new_requirement_match_the_cli() {
    let (mut lab, alice) = bound(2);
    crafted(&mut lab, 3, |core| {
        core["fields"][0]["kind"] = json!("number");
    });
    crafted(&mut lab, 4, |core| {
        core["fields"][0]["required"] = json!(true);
    });
    lab.record(&alice, json!(["a", null, null, null]));
    lab.record(&alice, json!(["b", null, null, null]));
    lab.record(&alice, json!(["c", "SN-1", null, null]));

    let reply = parity(&mut lab, &alice, "inventory", 3);
    assert_eq!(
        *blockers(&reply),
        json!([{"code":"type_changed","message":"a core change cannot alter a field type",
            "field":SERIAL,"label":"Serial"}])
    );
    let reply = parity(&mut lab, &alice, "inventory", 4);
    assert_eq!(
        *blockers(&reply),
        json!([{"code":"required_missing",
            "message":"records lack a value for a required field",
            "field":SERIAL,"label":"Serial","records":2}])
    );
    assert_eq!(layer(&reply, "DEV")["touched"], json!([]));
    assert_eq!(reply["impact"]["required_changed"][0]["id"], SERIAL);
}

#[test]
fn every_blocker_is_collected_in_field_order_then_requirements() {
    let (mut lab, alice) = bound(2);
    crafted(&mut lab, 3, |core| {
        core["fields"][0]["kind"] = json!("number");
        core["fields"][1]["options"] = json!(["New", "Lost"]);
        core["fields"][2] = json!({"key":"owner","label":"Owner","kind":"text","required":true});
    });
    lab.record(&alice, json!(["a", "SN-1", "Used", "2026-01-01"]));
    lab.record(&alice, json!(["b", null, "Retired", null]));
    view(
        &mut lab,
        &alice,
        "mine",
        json!(3),
        json!({"field":2,"value":"Retired"}),
    );

    let reply = parity(&mut lab, &alice, "inventory", 3);
    let found: Vec<(&str, &str)> = blockers(&reply)
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["code"].as_str().unwrap(),
                b["option"].as_str().or(b["field"].as_str()).unwrap(),
            )
        })
        .collect();
    let owner = "isv.asset.owner";
    assert_eq!(
        found,
        [
            ("type_changed", SERIAL),
            ("removed_option_stored", "Used"),
            ("removed_option_stored", "Retired"),
            ("removed_option_in_view", "Retired"),
            ("removed_field_has_values", BOUGHT),
            ("removed_field_in_view", BOUGHT),
            ("required_missing", owner),
        ]
    );
    assert_eq!(blockers(&reply)[6]["records"], 2);
}

/// A layer conflict is the only blocker, attributed to `name`, with no impact.
fn conflict(reply: &Value, name: &str, rest: Value) {
    let mut expected = json!({"code":"layer_conflict","layer":name});
    expected
        .as_object_mut()
        .unwrap()
        .extend(rest.as_object().unwrap().clone());
    assert_eq!(*blockers(reply), json!([expected]));
    assert!(reply.get("impact").is_none(), "{reply}");
    for overlay in ["LOC", "DEV", "CUS"] {
        assert_eq!(layer(reply, overlay)["conflict"], overlay == name);
    }
}

#[test]
fn a_layer_conflict_is_attributed_to_the_first_layer_that_fails() {
    for (name, overlay) in [
        ("LOC", Layer::Loc),
        ("DEV", Layer::Dev),
        ("CUS", Layer::Cus),
    ] {
        let (mut lab, alice) = bound(2);
        if overlay != Layer::Dev {
            operator::grant(&mut lab.db, &lab.c, "alice", "inventory", name, true).unwrap();
        }
        relabel(&mut lab, &alice, overlay, BOUGHT, "Purchased");
        let reply = parity(&mut lab, &alice, "inventory", 1);
        conflict(
            &reply,
            name,
            json!({"message":"a layer overrides a missing field","field":BOUGHT,"label":"Purchased"}),
        );
        assert_eq!(layer(&reply, name)["patches"], 1);
        assert_eq!(layer(&reply, name)["touched"], json!([BOUGHT]));
        assert_eq!(reply["assessment"]["direction"], "rollback");
    }
}

#[test]
fn label_limit_and_crafted_layer_conflicts_match_the_cli() {
    // The next version adds a label the DEV layer already uses.
    let (mut lab, alice) = bound(1);
    add_field(&mut lab, &alice, Layer::Dev, "Bought");
    let own = lab.get(&alice)["fields"][3]["id"].clone();
    let reply = parity(&mut lab, &alice, "inventory", 2);
    conflict(
        &reply,
        "DEV",
        json!({"message":"label collision between layers","label":"Bought"}),
    );
    assert_eq!(
        *layer(&reply, "DEV"),
        json!({"layer":"DEV","fields":2,"patches":0,"touched":[own],"conflict":true})
    );
    assert_eq!(reply["assessment"]["direction"], "upgrade");

    // 3 fields on version 1, filled up to 32, leave no room for Bought.
    let (mut lab, alice) = bound(1);
    for n in 0..29 {
        add_field(&mut lab, &alice, Layer::Dev, &format!("Extra {n}"));
    }
    let reply = parity(&mut lab, &alice, "inventory", 2);
    conflict(
        &reply,
        "DEV",
        json!({"message":"composed form exceeds a title, label, option or field limit"}),
    );

    // Options patched onto a field that a crafted version turns into text.
    let (mut lab, alice) = bound(2);
    save_layer(&mut lab, &alice, Layer::Dev, |fields| {
        fields[2]["options"] = json!(["New", "Used", "Retired", "Lost"]);
    });
    crafted(&mut lab, 3, |core| {
        core["fields"][1] = json!({"key":"state","label":"State","kind":"text","required":false});
    });
    let reply = parity(&mut lab, &alice, "inventory", 3);
    conflict(
        &reply,
        "DEV",
        json!({"message":"options appended to a field that is not a choice","field":STATE,"label":"State"}),
    );

    // A stored overlay field under the ID the next version introduces.
    let (mut lab, alice) = bound(1);
    lab.db
        .execute(
            "UPDATE overlays SET body=? WHERE app='inventory' AND layer='CUS'",
            [
                json!({"fields":[{"id":BOUGHT,"label":"Odd","kind":"text","required":false}],
                "patches":{}})
                .to_string(),
            ],
        )
        .unwrap();
    let reply = parity(&mut lab, &alice, "inventory", 2);
    conflict(
        &reply,
        "CUS",
        json!({"message":"field id collision between layers","field":BOUGHT}),
    );
}

#[test]
fn layers_report_what_each_overlay_holds_and_what_the_change_touches() {
    let (mut lab, alice) = bound(1);
    relabel(&mut lab, &alice, Layer::Dev, SERIAL, "Serial number");
    relabel(&mut lab, &alice, Layer::Dev, STATE, "Condition");
    let reply = parity(&mut lab, &alice, "inventory", 2);
    // Only State gains an option; the kept Serial patch is not touched.
    assert_eq!(
        reply["assessment"]["layers"],
        json!([
            {"layer":"LOC","fields":0,"patches":0,"touched":[],"conflict":false},
            {"layer":"DEV","fields":1,"patches":2,"touched":[STATE],"conflict":false},
            {"layer":"CUS","fields":0,"patches":0,"touched":[],"conflict":false},
        ])
    );
}

#[test]
fn safe_moves_and_the_current_version_follow_applied_tokens() {
    let (mut lab, alice) = bound(1);
    lab.record(&alice, json!(["widget", "SN-1", "Used"]));
    let up = parity(&mut lab, &alice, "inventory", 2);
    assert_eq!(up["assessment"]["direction"], "upgrade");
    assert_eq!(up["assessment"]["outcome"], "safe");

    let same = parity(&mut lab, &alice, "inventory", 1);
    assert_eq!(same["assessment"]["direction"], "unchanged");
    assert_eq!(same["assessment"]["outcome"], "unchanged");
    assert_eq!(*blockers(&same), json!([]));
    assert_eq!(same["impact"]["added"], json!([]));

    lab.change("inventory", 2).unwrap();
    let now = lab.review(&alice, "{}").unwrap();
    assert_eq!(
        now,
        json!({"core":"asset","current_version":2,"versions":[1,2]})
    );
    let same = parity(&mut lab, &alice, "inventory", 2);
    assert_eq!(same["assessment"]["outcome"], "unchanged");

    let down = parity(&mut lab, &alice, "inventory", 1);
    assert_eq!(down["assessment"]["direction"], "rollback");
    assert_eq!(down["assessment"]["outcome"], "safe");
    assert!(
        down["assessment"]["app_revision"].as_i64() > up["assessment"]["app_revision"].as_i64()
    );
    let applied = lab.change("inventory", 1).unwrap();
    assert_eq!(applied["applied"]["removed"], down["impact"]["removed"]);
    let again = parity(&mut lab, &alice, "inventory", 2);
    assert_eq!(again["assessment"]["outcome"], "safe");
    assert_eq!(again["assessment"]["from_version"], 1);
}

#[test]
fn another_app_on_the_same_core_is_neither_counted_nor_touched() {
    let (mut lab, alice) = bound(2);
    let olga = lab.session("olga", "designer", "orders");
    lab.change("orders", 2).unwrap();
    for _ in 0..3 {
        lab.record(&olga, json!(["theirs", null, "Retired", "2026-01-01"]));
    }
    view(&mut lab, &olga, "theirs", json!(3), Value::Null);
    view(
        &mut lab,
        &olga,
        "their-option",
        json!("id"),
        json!({"field":2,"value":"Retired"}),
    );
    let reply = parity(&mut lab, &alice, "inventory", 1);
    assert_eq!(reply["assessment"]["outcome"], "safe");
    assert_eq!(reply["impact"]["records"], 0);

    lab.record(&alice, json!(["mine", null, null, "2026-01-01"]));
    let reply = parity(&mut lab, &alice, "inventory", 1);
    assert_eq!(blockers(&reply).as_array().unwrap().len(), 1);
    assert_eq!(blockers(&reply)[0]["records"], 1);
    assert!(!reply.to_string().contains("orders") && !reply.to_string().contains("their"));
    assert_eq!(
        lab.query("SELECT app||version FROM bindings ORDER BY app"),
        ["inventory2", "orders2"]
    );
    let theirs = parity(&mut lab, &olga, "orders", 1);
    assert_eq!(blockers(&theirs)[0]["records"], 3);
}

#[test]
fn a_blocked_assessment_is_redacted_and_keeps_the_denials() {
    let (mut lab, alice) = bound(2);
    let viewer = lab.session("bob", "viewer", "inventory");
    let admin = lab.session("boss", "app-admin", "inventory");
    lab.record(
        &alice,
        json!(["private-item", "private-serial", "Retired", "2031-07-09"]),
    );
    view(&mut lab, &alice, "private-view", json!(3), Value::Null);
    // A live token is neither shown nor replaced.
    crafted(&mut lab, 3, |core| core["title"] = json!("Asset three"));
    let pending = lab.preview("inventory", 3).unwrap();

    let before = everything(&lab);
    let reply = lab.review(&alice, r#"{"version":1}"#).unwrap();
    assert_eq!(reply["assessment"]["outcome"], "blocked");
    let text = reply.to_string();
    for secret in ["private", "2031-07-09", "alice", "token", "bob"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    let body = r#"{"version":1}"#;
    assert_eq!(
        status(lab.review(&alice, r#"{"version":9}"#)),
        (404, "unknown core version")
    );
    for token in [&viewer, &admin] {
        assert_eq!(lab.review(token, body).unwrap_err().0, 403);
    }
    for env in ["UAT", "PROD"] {
        lab.c.env = env.into();
        assert_eq!(lab.review(&alice, body).unwrap_err().0, 403);
    }
    lab.c.env = "DEV".into();
    assert_eq!(everything(&lab), before);
    lab.apply(&pending).unwrap();
}

#[tokio::test]
async fn a_blocked_move_answers_200_over_http() {
    let (mut lab, alice) = bound(2);
    lab.record(&alice, json!(["a", null, null, "2026-01-01"]));
    let state = Arc::new(Runtime {
        context: context("DEV"),
        db: Mutex::new(db::open(&lab.path, &lab.c, false).unwrap()),
        attempts: Mutex::new(Vec::new()),
        slots: tokio::sync::Semaphore::new(1),
        active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        update_client: None,
    });
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, format!("{COOKIE}={alice}").parse().unwrap());
    headers.insert("x-formalys-scope", "alice/inventory".parse().unwrap());
    let got = api(
        State(state),
        Method::POST,
        "/api/core-review".parse().unwrap(),
        headers,
        Ok(Bytes::from(r#"{"version":1}"#)),
    )
    .await
    .map_or_else(|e| e.0, |r| r.status().as_u16());
    assert_eq!(got, 200);
}
