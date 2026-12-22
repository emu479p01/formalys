//! Execution order of scripts and functions.

use formalys_js::{Program, compare_names};
use serde_json::{Value, json};

/// `fixtures/name-order.json` is Node's `localeCompare` order, see
/// `oracle/names.mjs`.
#[test]
fn names_sort_like_node() {
    let expected: Vec<String> =
        serde_json::from_str(include_str!("fixtures/name-order.json")).expect("names");
    let mut names = expected.clone();
    names.sort();
    names.sort_by(|a, b| compare_names(a, b));
    assert_eq!(names, expected);
}

fn script(kind: &str, name: &str, layer: &str, base: &str) -> Value {
    json!({ "kind": kind, "name": name, "layer": layer, "script": base, "code": "x" })
}

/// The `orderScriptsForExecution` case of Emu's `webArtifacts.test.ts`.
#[test]
fn extensions_follow_their_base_and_orphans_come_last() {
    let program = Program::new(
        vec![],
        &[
            script("script", "B_Cus", "CUS", ""),
            script("scriptExtension", "A_Sys_Extension", "CUS", "A_Sys"),
            script("script", "A_Sys", "SYS", ""),
            script("scriptExtension", "Orphan_Extension", "DEV", "FileBased"),
            script("script", "C_Dev", "DEV", ""),
        ],
    )
    .expect("program");
    let names: Vec<&str> = program.scripts.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "A_Sys",
            "A_Sys_Extension",
            "C_Dev",
            "B_Cus",
            "Orphan_Extension"
        ]
    );
}
