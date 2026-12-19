//! `core-change-impact`: one read-only summary of moving every app bound to a
//! core to one version. Each entry must be the designer's assessment and agree
//! with `core-change-preview`. Synthetic data only.
use super::{
    db,
    impact_tests::{add_field, crafted, everything, relabel, view},
    layers::Layer,
    operator,
    portable_tests::{Lab, asset, context, status},
};
use serde_json::{Value, json};
use std::collections::HashMap;

const NEXT_STEP: &str = "Read only. Move one app at a time with core-change-preview APP CORE VERSION, then core-change-apply TOKEN.";
const TOO_MANY: &str = "too many apps bound to this core, at most 1000";

/// A designer of `app`, bound to asset `version` when one is given.
fn app(lab: &mut Lab, sessions: &mut HashMap<&str, String>, name: &'static str, version: i64) {
    let token = lab.session(&format!("owner-{name}"), "designer", name);
    if version > 0 {
        lab.change(name, version).unwrap();
    }
    sessions.insert(name, token);
}

fn summary(lab: &mut Lab, version: i64) -> Value {
    let before = (everything(lab), std::fs::read(&lab.path).unwrap());
    let reply = operator::change_impact(&mut lab.db, &lab.c, "asset", version).unwrap();
    assert_eq!(everything(lab), before.0, "summary wrote rows");
    assert_eq!(std::fs::read(&lab.path).unwrap(), before.1, "summary wrote");
    reply
}

fn entry<'a>(reply: &'a Value, app: &str) -> &'a Value {
    reply["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["app"] == app)
        .unwrap()
}

fn names(reply: &Value) -> Vec<&str> {
    reply["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["app"].as_str().unwrap())
        .collect()
}

fn codes(entry: &Value) -> Vec<&str> {
    entry["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["code"].as_str().unwrap())
        .collect()
}

/// Every entry is the designer's assessment of that app, and `core-change-preview`
/// on a copy of the database (it stores a token) gives the same verdict.
fn parity(lab: &mut Lab, sessions: &HashMap<&str, String>, reply: &Value) {
    let version = reply["version"].as_i64().unwrap();
    for found in reply["apps"].as_array().unwrap() {
        let name = found["app"].as_str().unwrap();
        let review = lab
            .review(&sessions[name], &format!(r#"{{"version":{version}}}"#))
            .unwrap();
        for key in [
            "from_version",
            "app_revision",
            "direction",
            "outcome",
            "blockers",
        ] {
            assert_eq!(found[key], review["assessment"][key], "{name} {key}");
        }
    }
    let path = lab.path.with_extension("copy");
    std::fs::copy(&lab.path, &path).unwrap();
    let c = context("DEV");
    let mut copy = Lab {
        db: db::open(&path, &c, false).unwrap(),
        c,
        path,
    };
    for found in reply["apps"].as_array().unwrap() {
        let name = found["app"].as_str().unwrap();
        match (
            found["outcome"].as_str().unwrap(),
            copy.preview(name, version),
        ) {
            ("safe", Ok(_)) => {}
            ("unchanged", Err(e)) => {
                assert_eq!((e.0, e.1), (409, "app is already at this core version"));
            }
            ("blocked", Err(e)) => {
                assert_eq!(e.0, 409);
                assert_eq!(found["blockers"][0]["message"], e.1, "{name}");
            }
            (outcome, preview) => panic!("{name}: {outcome} but {preview:?}"),
        }
    }
}

/// Version 3 requires Serial, drops the Retired option and Bought, and adds
/// Owner. Version 4 is version 3 with a numeric Serial.
fn later(lab: &mut Lab) {
    let three = |core: &mut Value| {
        core["fields"][0]["required"] = json!(true);
        core["fields"][1]["options"] = json!(["New", "Used"]);
        core["fields"][2] = json!({"key":"owner","label":"Owner","kind":"text","required":false});
    };
    crafted(lab, 3, three);
    crafted(lab, 4, |core| {
        three(core);
        core["fields"][0]["kind"] = json!("number");
    });
}

struct Fleet {
    lab: Lab,
    sessions: HashMap<&'static str, String>,
    /// The record and views that block `bravo`.
    held: Value,
    views: [Value; 2],
}

/// For a move to version 3: `alpha` is there already, `bravo` is blocked by
/// data and views, `delta` by a field type, `mike` by its DEV layer and `zulu`
/// can move. `inventory` and `loose` are unbound and `other` uses another core.
fn fleet() -> Fleet {
    let mut lab = Lab::new();
    let mut sessions = HashMap::new();
    lab.publish(&asset(1)).unwrap();
    lab.publish(&asset(2)).unwrap();
    later(&mut lab);
    for (name, version) in [
        ("zulu", 2),
        ("bravo", 2),
        ("mike", 2),
        ("delta", 4),
        ("alpha", 3),
        ("loose", 0),
        ("other", 0),
    ] {
        app(&mut lab, &mut sessions, name, version);
    }
    lab.publish(&json!({"core":"tool","version":1,"title":"Tool","fields":[
        {"key":"code","label":"Code","kind":"text","required":false}]}))
        .unwrap();
    let preview = operator::change_preview(&mut lab.db, &lab.c, "other", "tool", 1).unwrap();
    lab.apply(&preview).unwrap();

    let zulu = sessions["zulu"].clone();
    lab.record(&zulu, json!(["private-zulu", "SN-SECRET-1", "New", null]));
    let bravo = sessions["bravo"].clone();
    let held = lab.record(
        &bravo,
        json!(["private-bravo", null, "Retired", "2031-07-09"]),
    );
    let sorted = view(&mut lab, &bravo, "private-sorted", json!(3), Value::Null);
    let filtered = view(
        &mut lab,
        &bravo,
        "private-filtered",
        json!("id"),
        json!({"field":2,"value":"Retired"}),
    );
    let mike = sessions["mike"].clone();
    add_field(&mut lab, &mike, Layer::Dev, "Owner");
    let alpha = sessions["alpha"].clone();
    lab.record(
        &alpha,
        json!(["private-alpha", "SN-SECRET-2", "Used", null]),
    );
    // Unrelated apps hold data a move of the asset core would strand.
    for (name, values) in [
        ("loose", json!(["private-unrelated"])),
        ("other", json!(["private-unrelated", null])),
    ] {
        let token = sessions[name].clone();
        lab.record(&token, values);
        view(
            &mut lab,
            &token,
            "private-unrelated",
            json!("id"),
            Value::Null,
        );
    }
    Fleet {
        lab,
        sessions,
        held,
        views: [sorted, filtered],
    }
}

#[test]
fn a_mixed_core_is_counted_by_outcome_and_category() {
    let mut fleet = fleet();
    let reply = summary(&mut fleet.lab, 3);
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["core"], "asset");
    assert_eq!(reply["version"], 3);
    assert_eq!(reply["read_only"], true);
    assert_eq!(reply["next_step"], NEXT_STEP);
    assert_eq!(reply["apps_total"], 5);
    assert_eq!(reply["counts"], json!({"safe":1,"blocked":3,"unchanged":1}));
    assert_eq!(
        reply["blocker_categories"],
        json!([
            {"category":"data","apps":1,"blockers":3,"action":"Clear, migrate or fill the named field values in the app's records, or keep the current version."},
            {"category":"views","apps":1,"blockers":2,"action":"Update or delete the saved views that use the named field or option."},
            {"category":"layers","apps":1,"blockers":1,"action":"Adjust the named LOC, DEV or CUS layer of the app so it composes with this core version."},
            {"category":"unsupported","apps":1,"blockers":1,"action":"Not supported by a core change; keep the current version or publish a compatible core."},
        ])
    );
    assert_eq!(names(&reply), ["alpha", "bravo", "delta", "mike", "zulu"]);
    for (name, from, direction, outcome, categories) in [
        ("alpha", 3, "unchanged", "unchanged", json!([])),
        ("bravo", 2, "upgrade", "blocked", json!(["data", "views"])),
        ("delta", 4, "rollback", "blocked", json!(["unsupported"])),
        ("mike", 2, "upgrade", "blocked", json!(["layers"])),
        ("zulu", 2, "upgrade", "safe", json!([])),
    ] {
        let found = entry(&reply, name);
        assert_eq!(found["from_version"], from, "{name}");
        assert_eq!(found["direction"], direction, "{name}");
        assert_eq!(found["outcome"], outcome, "{name}");
        assert_eq!(found["categories"], categories, "{name}");
        assert_eq!(found.as_object().unwrap().len(), 7, "{found}");
        // A blocked app always names at least one category.
        assert_eq!(
            outcome == "blocked",
            !found["categories"].as_array().unwrap().is_empty(),
            "{name}"
        );
    }
    assert_eq!(
        codes(entry(&reply, "bravo")),
        [
            "removed_option_stored",
            "removed_option_in_view",
            "removed_field_has_values",
            "removed_field_in_view",
            "required_missing",
        ]
    );
    assert_eq!(codes(entry(&reply, "delta")), ["type_changed"]);
    assert_eq!(codes(entry(&reply, "mike")), ["layer_conflict"]);
    assert_eq!(entry(&reply, "mike")["blockers"][0]["layer"], "DEV");
    assert_eq!(entry(&reply, "alpha")["blockers"], json!([]));
    assert_eq!(reply.as_object().unwrap().len(), 9);
    assert_eq!(summary(&mut fleet.lab, 3), reply);
    parity(&mut fleet.lab, &fleet.sessions, &reply);
}

#[test]
fn a_summary_carries_no_values_views_users_or_tokens() {
    let mut fleet = fleet();
    // A pending token is neither shown, spent nor replaced.
    let pending = fleet.lab.preview("zulu", 3).unwrap();
    let text = summary(&mut fleet.lab, 3).to_string();
    let token = pending["token"].as_str().unwrap();
    for secret in [
        "private",
        "SN-SECRET",
        "2031-07-09",
        "owner-",
        "\"token\"",
        "impact",
        "touched",
        token,
    ] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    assert!(
        !text
            .split(|c: char| !c.is_ascii_hexdigit())
            .any(|run| run.len() >= 64),
        "{text}"
    );
    fleet.lab.apply(&pending).unwrap();
}

#[test]
fn a_rollback_target_is_summarised_like_any_other() {
    let mut lab = Lab::new();
    let mut sessions = HashMap::new();
    lab.publish(&asset(1)).unwrap();
    lab.publish(&asset(2)).unwrap();
    for (name, version) in [("zulu", 2), ("bravo", 2), ("alpha", 1)] {
        app(&mut lab, &mut sessions, name, version);
    }
    lab.record(&sessions["bravo"], json!(["a", null, null, "2026-01-01"]));
    let reply = summary(&mut lab, 1);
    assert_eq!(reply["counts"], json!({"safe":1,"blocked":1,"unchanged":1}));
    assert_eq!(entry(&reply, "zulu")["direction"], "rollback");
    assert_eq!(entry(&reply, "zulu")["outcome"], "safe");
    assert_eq!(entry(&reply, "bravo")["direction"], "rollback");
    assert_eq!(codes(entry(&reply, "bravo")), ["removed_field_has_values"]);
    assert_eq!(reply["blocker_categories"].as_array().unwrap().len(), 1);
    assert_eq!(reply["blocker_categories"][0]["category"], "data");
    parity(&mut lab, &sessions, &reply);
}

#[test]
fn a_rerun_reflects_applied_moves_and_cleared_blockers() {
    let mut fleet = fleet();
    let first = summary(&mut fleet.lab, 3);
    let revision = |reply: &Value, name: &str| entry(reply, name)["app_revision"].as_i64().unwrap();

    fleet.lab.change("zulu", 3).unwrap();
    let second = summary(&mut fleet.lab, 3);
    assert_eq!(entry(&second, "zulu")["outcome"], "unchanged");
    assert_eq!(entry(&second, "zulu")["from_version"], 3);
    assert!(revision(&second, "zulu") > revision(&first, "zulu"));
    assert_eq!(
        second["counts"],
        json!({"safe":0,"blocked":3,"unchanged":2})
    );

    let bravo = fleet.sessions["bravo"].clone();
    fleet.lab.delete(&bravo, &fleet.held);
    for id in &fleet.views {
        fleet.lab.drop_view(&bravo, id);
    }
    let mike = fleet.sessions["mike"].clone();
    let own = fleet.lab.get(&mike)["fields"][4]["id"].clone();
    relabel(
        &mut fleet.lab,
        &mike,
        Layer::Dev,
        own.as_str().unwrap(),
        "Keeper",
    );
    let third = summary(&mut fleet.lab, 3);
    assert_eq!(entry(&third, "bravo")["outcome"], "safe");
    assert_eq!(entry(&third, "mike")["outcome"], "safe");
    assert!(revision(&third, "mike") > revision(&second, "mike"));
    assert_eq!(third["counts"], json!({"safe":2,"blocked":1,"unchanged":2}));
    assert_eq!(third["blocker_categories"].as_array().unwrap().len(), 1);
    assert_eq!(third["blocker_categories"][0]["category"], "unsupported");
    parity(&mut fleet.lab, &fleet.sessions, &third);
}

#[test]
fn a_summary_reads_beside_a_writer() {
    let mut fleet = fleet();
    let writer = db::open(&fleet.lab.path, &fleet.lab.c, false).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let reply = summary(&mut fleet.lab, 3);
    assert_eq!(reply["apps_total"], 5);
}

#[test]
fn a_core_version_nobody_uses_is_an_empty_summary() {
    let mut lab = Lab::new();
    lab.publish(&asset(1)).unwrap();
    assert_eq!(
        summary(&mut lab, 1),
        json!({"ok":true,"core":"asset","version":1,"read_only":true,"apps_total":0,
            "counts":{"safe":0,"blocked":0,"unchanged":0},"blocker_categories":[],
            "apps":[],"next_step":NEXT_STEP})
    );
}

#[test]
fn only_dev_and_only_published_versions_are_summarised() {
    let mut fleet = fleet();
    let lab = &mut fleet.lab;
    let before = everything(lab);
    for (core, version) in [("asset", 9), ("asset", 0), ("nothing", 1), ("tool", 2)] {
        assert_eq!(
            status(operator::change_impact(&mut lab.db, &lab.c, core, version)),
            (404, "unknown core version")
        );
    }
    for env in ["UAT", "PROD"] {
        lab.c.env = env.into();
        for version in [3, 9] {
            assert_eq!(
                status(operator::change_impact(
                    &mut lab.db,
                    &lab.c,
                    "asset",
                    version
                )),
                (403, "layer changes are allowed in DEV only")
            );
        }
    }
    assert_eq!(everything(lab), before);
}

#[test]
fn more_apps_than_the_cap_are_refused_before_any_is_read() {
    assert_eq!(operator::MAX_IMPACT_APPS, 1000);
    assert!(
        operator::TOO_MANY_APPS
            .1
            .ends_with(&format!("at most {}", operator::MAX_IMPACT_APPS))
    );
    let mut fleet = fleet();
    let lab = &mut fleet.lab;
    let within = |lab: &mut Lab, cap| operator::impact_within(&mut lab.db, &lab.c, "asset", 3, cap);
    assert_eq!(within(lab, 5).unwrap()["apps_total"], 5);
    // Unreadable forms would fail any assessment, so none was started.
    lab.db.execute("UPDATE forms SET body='{}'", []).unwrap();
    assert_eq!(status(within(lab, 4)), (413, TOO_MANY));
    lab.db
        .execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<996)
            INSERT INTO forms SELECT 'bulk'||i,'{}' FROM n;
            INSERT INTO bindings SELECT app,'asset',1 FROM forms WHERE app LIKE 'bulk%';",
        )
        .unwrap();
    assert_eq!(
        status(operator::change_impact(&mut lab.db, &lab.c, "asset", 3)),
        (413, TOO_MANY)
    );
}

#[tokio::test]
async fn the_command_is_wired_with_a_numeric_version() {
    let fleet = fleet();
    let run = |env: &str, rest: &[&str]| {
        let path = fleet.lab.path.to_str().unwrap();
        let mut args = vec![
            "core-change-impact",
            path,
            "demo",
            env,
            "https://demo.test:8443",
        ];
        args.extend(rest);
        let args: Vec<String> = args.into_iter().map(String::from).collect();
        async move { super::run(&args).await }
    };
    run("DEV", &["asset", "3"]).await.unwrap();
    assert_eq!(run("DEV", &["asset", "x"]).await.unwrap_err().0, 400);
    assert_eq!(run("DEV", &["asset"]).await.unwrap_err().0, 400);
    assert_eq!(run("DEV", &["asset", "9"]).await.unwrap_err().0, 404);
    assert!(super::USAGE.contains("core-change-impact CORE VERSION"));
}
