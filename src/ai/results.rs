//! Keeps a design tool result small enough for a command-line client to show the model whole.
use super::mcp::Tool;
use serde_json::{Value, json};

pub(crate) const RESULT_BYTES: usize = 40_000;

fn size(value: &Value) -> usize {
    value.to_string().len()
}

pub(crate) fn fit(tool: Tool, args: &Value, mut value: Value) -> Value {
    if size(&value) <= RESULT_BYTES {
        return value;
    }
    match tool {
        Tool::ListArtifacts => page(args, &mut value),
        Tool::ValidateChangeSet => slim(&mut value),
        Tool::ProposeChangeSet => slim(&mut value["preview"]),
        _ => {}
    }
    if size(&value) <= RESULT_BYTES {
        return value;
    }
    json!({
        "truncated": true,
        "id": value["id"], "status": value["status"], "valid": value["valid"],
        "message": "The result is too large to show",
    })
}

/// Fewer artifacts, with the cursor moved back to the first one left out.
fn page(args: &Value, value: &mut Value) {
    let start = args["cursor"]
        .as_str()
        .and_then(|raw| raw.parse::<usize>().ok())
        .unwrap_or(0);
    let Some(mut artifacts) = value["artifacts"].as_array().cloned() else {
        return;
    };
    let total = value["total"].as_u64().unwrap_or(0) as usize;
    value["truncated"] = json!(true);
    loop {
        let next = start.saturating_add(artifacts.len());
        value["nextCursor"] = json!((next < total).then(|| next.to_string()));
        value["artifacts"] = json!(artifacts);
        if size(value) <= RESULT_BYTES || artifacts.len() <= 1 {
            break;
        }
        artifacts.pop();
    }
    if size(value) > RESULT_BYTES
        && let Some(one) = artifacts.first()
    {
        value["artifacts"] = json!([{
            "kind": one["kind"], "name": one["name"], "app": one["app"], "model": one["model"],
            "omitted": "Too large to show. Do not replace this artifact.",
        }]);
    }
}

/// A preview without the artifact bodies: the caller sent them.
fn slim(preview: &mut Value) {
    preview["truncated"] = json!(true);
    for item in preview["diff"].as_array_mut().into_iter().flatten() {
        if let Some(item) = item.as_object_mut() {
            item.remove("before");
            item.remove("after");
        }
    }
    for key in ["diff", "warnings", "schemaEffects"] {
        if let Some(items) = preview[key].as_array_mut() {
            items.truncate(100);
        }
    }
}
