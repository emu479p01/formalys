//! Legacy normalization and extension merge into effective artifacts.
use super::types::*;
use serde_json::{Value, json};

fn stable_part(value: &str) -> String {
    let mut cleaned = String::new();
    let mut dash = false;
    for c in value.chars() {
        if c.is_ascii_alphanumeric() {
            cleaned.push(c.to_ascii_lowercase());
            dash = false;
        } else if !cleaned.is_empty() && !dash {
            cleaned.push('-');
            dash = true;
        }
    }
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "item".into()
    } else {
        trimmed.to_string()
    }
}

fn assign_stable_ids(items: &mut [Value], prefix: &str, semantic: impl Fn(&Value) -> String) {
    let mut used = Vec::new();
    for item in items.iter_mut() {
        let generated = format!("{prefix}-{}", stable_part(&semantic(item)));
        let Some(object) = item.as_object_mut() else {
            continue;
        };
        let mut id = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or(generated);
        let root = id.clone();
        let mut suffix = 2;
        while used.iter().any(|existing| existing == &id) {
            id = format!("{root}-{suffix}");
            suffix += 1;
        }
        object.insert("id".into(), Value::String(id.clone()));
        used.push(id);
    }
}

fn normalize_bands(bands: &mut [Value]) {
    for band in bands {
        let Some(object) = band.as_object_mut() else {
            continue;
        };
        match object.get("kind").and_then(Value::as_str) {
            Some("pageHeader") => {
                object.insert("kind".into(), json!("header"));
                object.insert("displayOn".into(), json!("everyPage"));
            }
            Some("pageFooter") => {
                object.insert("kind".into(), json!("footer"));
                object.insert("displayOn".into(), json!("everyPage"));
            }
            Some("header") if object.get("displayOn").is_none() => {
                object.insert("displayOn".into(), json!("firstPage"));
            }
            Some("footer") if object.get("displayOn").is_none() => {
                object.insert("displayOn".into(), json!("lastPage"));
            }
            _ => {}
        }
        if object.get("layout").is_none() {
            let layout = if object.get("tablix").is_some() {
                "tablix"
            } else {
                "freeform"
            };
            object.insert("layout".into(), json!(layout));
        }
    }
}

/// Normalize v0.1.3.x metadata in memory, matching Emu.
pub fn normalize_legacy(artifact: &Value) -> Value {
    let mut meta = artifact.clone();
    let kind = meta
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if (kind == "table" || kind == "tableExtension")
        && let Some(fields) = meta.get_mut("fields").and_then(Value::as_array_mut)
    {
        for field in fields {
            let Some(object) = field.as_object_mut() else {
                continue;
            };
            if object.get("type").and_then(Value::as_str) == Some("enum")
                || object.get("readOnly") == Some(&Value::Bool(true))
            {
                object.remove("mandatory");
            }
            if object.get("readOnly") == Some(&Value::Bool(true)) {
                object.remove("allowEdit");
                object.remove("allowEditOnCreate");
            }
        }
    }
    if kind == "form" || kind == "formExtension" {
        if let Some(groups) = meta.get_mut("groups").and_then(Value::as_array_mut) {
            assign_stable_ids(groups, "group", |item| {
                item.get("label")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        item.get("fields")
                            .and_then(Value::as_array)
                            .map(|fields| {
                                fields
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join("-")
                            })
                            .unwrap_or_default()
                    })
            });
        }
        if let Some(actions) = meta.get_mut("actions").and_then(Value::as_array_mut) {
            assign_stable_ids(actions, "action", |item| {
                item.get("target")
                    .or_else(|| item.get("action"))
                    .or_else(|| item.get("label"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            });
        }
        if let Some(lines) = meta.get_mut("lines").and_then(Value::as_array_mut) {
            assign_stable_ids(lines, "line", |item| {
                format!(
                    "{}-{}",
                    item.get("table").and_then(Value::as_str).unwrap_or(""),
                    item.get("refField").and_then(Value::as_str).unwrap_or("")
                )
            });
        }
        if let Some(charts) = meta.get_mut("charts").and_then(Value::as_array_mut) {
            assign_stable_ids(charts, "chart", |item| {
                item.get("chart")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            });
        }
    }
    if kind == "menu" || kind == "menuExtension" {
        fn walk(items: &mut [Value], prefix: &str) {
            assign_stable_ids(items, prefix, |item| {
                item.get("target")
                    .and_then(|target| target.get("name"))
                    .or_else(|| item.get("form"))
                    .or_else(|| item.get("route"))
                    .or_else(|| item.get("action"))
                    .or_else(|| item.get("label"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            });
            for item in items.iter_mut() {
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if let Some(nested) = item.get_mut("items").and_then(Value::as_array_mut) {
                    walk(nested, &format!("{prefix}-{}", stable_part(&id)));
                }
            }
        }
        let name = meta.get("name").and_then(Value::as_str).unwrap_or("");
        let root_prefix = if kind == "menuExtension" {
            format!("menu-{}", stable_part(name))
        } else {
            "menu".into()
        };
        if let Some(items) = meta.get_mut("items").and_then(Value::as_array_mut) {
            walk(items, &root_prefix);
        }
        if let Some(insertions) = meta.get_mut("insertions").and_then(Value::as_array_mut) {
            for (index, insertion) in insertions.iter_mut().enumerate() {
                if let Some(items) = insertion.get_mut("items").and_then(Value::as_array_mut) {
                    walk(items, &format!("{root_prefix}-insertion-{}", index + 1));
                }
            }
        }
    }
    if kind == "report" {
        if let Some(bands) = meta.get_mut("bands").and_then(Value::as_array_mut) {
            normalize_bands(bands);
        }
        if let Some(lines) = meta.get_mut("lineSources").and_then(Value::as_array_mut) {
            for line in lines {
                if let Some(bands) = line.get_mut("bands").and_then(Value::as_array_mut) {
                    normalize_bands(bands);
                }
            }
        }
    }
    if kind == "translation"
        && let Some(locale) = meta.get("locale").and_then(Value::as_str)
        && let Ok(canonical) = super::locale::normalize_locale(locale, "locale")
    {
        meta.as_object_mut()
            .unwrap()
            .insert("locale".into(), Value::String(canonical));
    }
    meta
}

fn unique(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

fn merge_table_permissions(base: &[Value], additions: &[Value]) -> Vec<Value> {
    let mut merged: Vec<Value> = base.to_vec();
    for permission in additions {
        let table = permission
            .get("table")
            .and_then(Value::as_str)
            .unwrap_or("");
        if let Some(current) = merged
            .iter_mut()
            .find(|item| item.get("table").and_then(Value::as_str) == Some(table))
        {
            let object = current.as_object_mut().unwrap();
            for operation in ["read", "create", "update", "delete"] {
                if permission.get(operation) == Some(&Value::Bool(true)) {
                    object.insert(operation.into(), Value::Bool(true));
                }
            }
        } else {
            merged.push(permission.clone());
        }
    }
    merged
}

fn sort_presented(items: &mut Vec<Value>) {
    let mut indexed: Vec<(usize, Value)> = items.drain(..).enumerate().collect();
    indexed.sort_by(|(left_index, left), (right_index, right)| {
        let left_order = left
            .get("order")
            .and_then(Value::as_f64)
            .unwrap_or(*left_index as f64);
        let right_order = right
            .get("order")
            .and_then(Value::as_f64)
            .unwrap_or(*right_index as f64);
        left_order.total_cmp(&right_order)
    });
    items.extend(indexed.into_iter().map(|(_, item)| item));
}

fn find_menu_item<'a>(items: &'a mut [Value], id: &str) -> Option<&'a mut Value> {
    for item in items {
        if item.get("id").and_then(Value::as_str) == Some(id) {
            return Some(item);
        }
        if let Some(nested) = item.get_mut("items").and_then(Value::as_array_mut)
            && let Some(found) = find_menu_item(nested, id)
        {
            return Some(found);
        }
    }
    None
}

fn sort_menu_items(items: &mut Vec<Value>) {
    sort_presented(items);
    for item in items.iter_mut() {
        if let Some(nested) = item.get_mut("items").and_then(Value::as_array_mut) {
            sort_menu_items(nested);
        }
    }
}

fn insert_at_path(
    items: &mut [Value],
    path: &[String],
    insertion: &Value,
    extension: &str,
) -> Result<(), String> {
    fn walk(
        items: &mut [Value],
        path: &[String],
        walked: &mut Vec<String>,
        insertion: &Value,
        extension: &str,
    ) -> Result<(), String> {
        let segment = &path[0];
        walked.push(segment.clone());
        let matches: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.get("id").and_then(Value::as_str) == Some(segment.as_str()))
            .map(|(index, _)| index)
            .collect();
        if matches.len() != 1 {
            let reason = if matches.is_empty() {
                "was not found"
            } else {
                "is ambiguous"
            };
            return Err(format!(
                "Extension '{extension}': menu path '{}' {reason}",
                walked.join(" / ")
            ));
        }
        let item = &mut items[matches[0]];
        let is_leaf = item.get("items").is_none()
            && item
                .get("target")
                .and_then(|target| target.get("type"))
                .and_then(Value::as_str)
                != Some("group");
        if is_leaf {
            return Err(format!(
                "Extension '{extension}': menu path '{}' targets a leaf item",
                walked.join(" / ")
            ));
        }
        if item.get("items").is_none() {
            item.as_object_mut()
                .unwrap()
                .insert("items".into(), json!([]));
        }
        if path.len() == 1 {
            append_menu_items(
                item.get_mut("items").unwrap().as_array_mut().unwrap(),
                insertion
                    .get("items")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
                extension,
                &walked.join(" / "),
            )
        } else {
            walk(
                item.get_mut("items").unwrap().as_array_mut().unwrap(),
                &path[1..],
                walked,
                insertion,
                extension,
            )
        }
    }
    walk(items, path, &mut Vec::new(), insertion, extension)
}

fn append_menu_items(
    target: &mut Vec<Value>,
    additions: &[Value],
    extension: &str,
    path: &str,
) -> Result<(), String> {
    let mut existing: Vec<String> = target
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    for item in additions {
        if let Some(id) = item.get("id").and_then(Value::as_str) {
            if existing.iter().any(|value| value == id) {
                return Err(format!(
                    "Extension '{extension}': duplicate menu item id '{id}' at '{path}'"
                ));
            }
            existing.push(id.to_string());
        }
    }
    target.extend(additions.iter().cloned());
    Ok(())
}

fn array_mut<'a>(value: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
    let object = value.as_object_mut().unwrap();
    if !object.get(key).is_some_and(Value::is_array) {
        object.insert(key.into(), json!([]));
    }
    object.get_mut(key).unwrap().as_array_mut().unwrap()
}

/// Merge one extension into the effective base artifact.
pub fn apply_extension(base: &mut Value, ext: &Value) -> Result<(), String> {
    let kind = ext.get("kind").and_then(Value::as_str).unwrap_or("");
    let name = ext.get("name").and_then(Value::as_str).unwrap_or("");
    match kind {
        "tableExtension" => {
            let fields = array_mut(base, "fields");
            for field in ext
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let field_name = field.get("name").and_then(Value::as_str).unwrap_or("");
                if fields
                    .iter()
                    .any(|item| item.get("name").and_then(Value::as_str) == Some(field_name))
                {
                    return Err(format!(
                        "Extension '{name}': field '{field_name}' already exists on '{}'",
                        ext.get("table").and_then(Value::as_str).unwrap_or("")
                    ));
                }
                fields.push(field.clone());
            }
            if let Some(indexes) = ext.get("indexes").and_then(Value::as_array) {
                array_mut(base, "indexes").extend(indexes.iter().cloned());
            }
            for override_field in ext
                .get("fieldOverrides")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let field_name = override_field
                    .get("field")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let fields = array_mut(base, "fields");
                let Some(field) = fields
                    .iter_mut()
                    .find(|item| item.get("name").and_then(Value::as_str) == Some(field_name))
                else {
                    return Err(format!(
                        "Extension '{name}': unknown field '{field_name}' on '{}'",
                        ext.get("table").and_then(Value::as_str).unwrap_or("")
                    ));
                };
                let object = field.as_object_mut().unwrap();
                for key in [
                    "label",
                    "readOnly",
                    "allowEdit",
                    "allowEditOnCreate",
                    "multiline",
                    "decimals",
                    "encrypted",
                ] {
                    if let Some(value) = override_field.get(key) {
                        object.insert(key.into(), value.clone());
                    }
                }
                if object.get("readOnly") == Some(&Value::Bool(true)) {
                    object.remove("mandatory");
                    object.remove("allowEdit");
                    object.remove("allowEditOnCreate");
                }
            }
        }
        "formExtension" => {
            if let Some(list) = ext.get("listFields").and_then(Value::as_array) {
                array_mut(base, "listFields").extend(list.iter().cloned());
            }
            if let Some(filters) = ext.get("filterFields").and_then(Value::as_array) {
                let current = array_mut(base, "filterFields");
                for field in filters {
                    if !current.contains(field) {
                        current.push(field.clone());
                    }
                }
            }
            for key in ["groups", "charts", "actions", "lines"] {
                if let Some(items) = ext.get(key).and_then(Value::as_array) {
                    array_mut(base, key).extend(items.iter().cloned());
                }
            }
            let mut elements = Vec::new();
            for key in ["groups", "charts", "actions", "lines"] {
                if let Some(items) = base.get(key).and_then(Value::as_array) {
                    elements.extend(items.iter().cloned());
                }
            }
            for override_item in ext
                .get("elementOverrides")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let target = override_item
                    .get("targetId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut found = false;
                for key in ["groups", "charts", "actions", "lines"] {
                    for element in array_mut(base, key) {
                        if element.get("id").and_then(Value::as_str) == Some(target) {
                            let object = element.as_object_mut().unwrap();
                            for field in ["label", "hidden", "order"] {
                                if let Some(value) = override_item.get(field) {
                                    object.insert(field.into(), value.clone());
                                }
                            }
                            found = true;
                        }
                    }
                }
                if !found {
                    return Err(format!(
                        "Extension '{name}': unknown form element '{target}'"
                    ));
                }
            }
            for override_item in ext
                .get("lineOverrides")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let target = override_item
                    .get("targetId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let lines = array_mut(base, "lines");
                let Some(line) = lines
                    .iter_mut()
                    .find(|item| item.get("id").and_then(Value::as_str) == Some(target))
                else {
                    return Err(format!("Extension '{name}': unknown form line '{target}'"));
                };
                let object = line.as_object_mut().unwrap();
                for key in [
                    "label",
                    "hidden",
                    "order",
                    "fields",
                    "aggregates",
                    "actions",
                ] {
                    if let Some(value) = override_item.get(key) {
                        object.insert(key.into(), value.clone());
                    }
                }
            }
            for key in ["groups", "charts", "actions", "lines"] {
                if base.get(key).is_some() {
                    sort_presented(array_mut(base, key));
                }
            }
        }
        "menuExtension" => {
            let items = array_mut(base, "items");
            let additions = ext
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let parent_id_of = |item: &Value| {
                item.get("parentId")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
            };
            let roots: Vec<Value> = additions
                .iter()
                .filter(|item| parent_id_of(item).is_none())
                .cloned()
                .collect();
            append_menu_items(items, &roots, name, "<root>")?;
            for item in additions.iter().filter(|item| parent_id_of(item).is_some()) {
                let parent_id = parent_id_of(item).unwrap_or_default();
                let items = array_mut(base, "items");
                let Some(parent) = find_menu_item(items, &parent_id) else {
                    return Err(format!(
                        "Extension '{name}': unknown menu parent '{parent_id}'"
                    ));
                };
                let is_leaf = parent.get("items").is_none()
                    && parent
                        .get("target")
                        .and_then(|target| target.get("type"))
                        .and_then(Value::as_str)
                        != Some("group");
                if is_leaf {
                    return Err(format!(
                        "Extension '{name}': menu parent '{parent_id}' targets a leaf item"
                    ));
                }
                if parent.get("items").is_none() {
                    parent
                        .as_object_mut()
                        .unwrap()
                        .insert("items".into(), json!([]));
                }
                append_menu_items(
                    parent.get_mut("items").unwrap().as_array_mut().unwrap(),
                    std::slice::from_ref(item),
                    name,
                    &parent_id,
                )?;
            }
            for insertion in ext
                .get("insertions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let path: Vec<String> = insertion
                    .get("path")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                if path.is_empty() {
                    return Err(format!(
                        "Extension '{name}': menu insertion path cannot be empty"
                    ));
                }
                insert_at_path(array_mut(base, "items"), &path, insertion, name)?;
            }
            for override_item in ext
                .get("itemOverrides")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let target = override_item
                    .get("targetId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let items = array_mut(base, "items");
                let Some(item) = find_menu_item(items, target) else {
                    return Err(format!("Extension '{name}': unknown menu item '{target}'"));
                };
                let object = item.as_object_mut().unwrap();
                for key in ["label", "icon", "visible", "hidden", "order", "target"] {
                    if let Some(value) = override_item.get(key) {
                        object.insert(key.into(), value.clone());
                    }
                }
            }
            sort_menu_items(array_mut(base, "items"));
        }
        "enumExtension" => {
            if let Some(values) = ext.get("values").and_then(Value::as_array) {
                array_mut(base, "values").extend(values.iter().cloned());
            }
            for override_item in ext
                .get("valueOverrides")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let value_name = override_item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let values = array_mut(base, "values");
                let Some(value) = values
                    .iter_mut()
                    .find(|item| item.get("name").and_then(Value::as_str) == Some(value_name))
                else {
                    return Err(format!(
                        "Extension '{name}': unknown enum value '{value_name}'"
                    ));
                };
                if let Some(label) = override_item.get("label") {
                    value
                        .as_object_mut()
                        .unwrap()
                        .insert("label".into(), label.clone());
                }
            }
        }
        "privilegeExtension" => {
            if let Some(permissions) = ext.get("tablePermissions").and_then(Value::as_array) {
                let current = base
                    .get("tablePermissions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                base.as_object_mut().unwrap().insert(
                    "tablePermissions".into(),
                    Value::Array(merge_table_permissions(&current, permissions)),
                );
            }
            for key in ["forms", "functions", "reports", "views"] {
                if let Some(items) = ext.get(key).and_then(Value::as_array) {
                    let mut merged: Vec<String> = base
                        .get(key)
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect();
                    merged.extend(items.iter().filter_map(Value::as_str).map(str::to_string));
                    base.as_object_mut()
                        .unwrap()
                        .insert(key.into(), json!(unique(merged)));
                }
            }
        }
        "dutyExtension" => {
            if let Some(items) = ext.get("privileges").and_then(Value::as_array) {
                let mut merged: Vec<String> = base
                    .get("privileges")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                merged.extend(items.iter().filter_map(Value::as_str).map(str::to_string));
                base.as_object_mut()
                    .unwrap()
                    .insert("privileges".into(), json!(unique(merged)));
            }
        }
        "roleExtension" => {
            for key in ["duties", "privileges"] {
                if let Some(items) = ext.get(key).and_then(Value::as_array) {
                    let mut merged: Vec<String> = base
                        .get(key)
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect();
                    merged.extend(items.iter().filter_map(Value::as_str).map(str::to_string));
                    base.as_object_mut()
                        .unwrap()
                        .insert(key.into(), json!(unique(merged)));
                }
            }
        }
        "scriptExtension" | "functionExtension" => {}
        "viewExtension" => {
            for key in ["joins", "columns", "filters", "orderBy"] {
                if let Some(items) = ext.get(key).and_then(Value::as_array) {
                    array_mut(base, key).extend(items.iter().cloned());
                }
            }
            for override_item in ext
                .get("columnOverrides")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let column = override_item
                    .get("column")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let columns = array_mut(base, "columns");
                let Some(item) = columns
                    .iter_mut()
                    .find(|entry| entry.get("name").and_then(Value::as_str) == Some(column))
                else {
                    return Err(format!(
                        "Extension '{name}': unknown view column '{column}'"
                    ));
                };
                if let Some(label) = override_item.get("label") {
                    item.as_object_mut()
                        .unwrap()
                        .insert("label".into(), label.clone());
                }
            }
        }
        "chartExtension" => {
            if let Some(measures) = ext.get("measures").and_then(Value::as_array) {
                array_mut(base, "measures").extend(measures.iter().cloned());
            }
            for key in ["label", "legend", "stacked"] {
                if let Some(value) = ext.get(key) {
                    base.as_object_mut()
                        .unwrap()
                        .insert(key.into(), value.clone());
                }
            }
            for override_item in ext
                .get("measureOverrides")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let field = override_item
                    .get("field")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let measures = array_mut(base, "measures");
                let Some(measure) = measures
                    .iter_mut()
                    .find(|item| item.get("field").and_then(Value::as_str) == Some(field))
                else {
                    return Err(format!(
                        "Extension '{name}': unknown chart measure '{field}'"
                    ));
                };
                let object = measure.as_object_mut().unwrap();
                if let Some(label) = override_item.get("label") {
                    object.insert("label".into(), label.clone());
                }
                if let Some(color) = override_item.get("color") {
                    object.insert("color".into(), color.clone());
                }
            }
        }
        "dataEntityExtension" => {
            for field in ext
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let field_name = field.as_str().unwrap_or("");
                let fields = array_mut(base, "fields");
                if fields.iter().any(|item| item.as_str() == Some(field_name)) {
                    return Err(format!(
                        "Extension '{name}': field '{field_name}' already exists on '{}'",
                        ext.get("dataEntity").and_then(Value::as_str).unwrap_or("")
                    ));
                }
                fields.push(field.clone());
            }
            for line in ext
                .get("lines")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let line_name = line.get("name").and_then(Value::as_str).unwrap_or("");
                let lines = array_mut(base, "lines");
                if lines
                    .iter()
                    .any(|item| item.get("name").and_then(Value::as_str) == Some(line_name))
                {
                    return Err(format!(
                        "Extension '{name}': line '{line_name}' already exists on '{}'",
                        ext.get("dataEntity").and_then(Value::as_str).unwrap_or("")
                    ));
                }
                lines.push(line.clone());
            }
            for line_ext in ext
                .get("lineExtensions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let line_name = line_ext.get("name").and_then(Value::as_str).unwrap_or("");
                let lines = array_mut(base, "lines");
                let Some(line) = lines
                    .iter_mut()
                    .find(|item| item.get("name").and_then(Value::as_str) == Some(line_name))
                else {
                    return Err(format!(
                        "Extension '{name}': unknown line '{line_name}' on '{}'",
                        ext.get("dataEntity").and_then(Value::as_str).unwrap_or("")
                    ));
                };
                for field in line_ext
                    .get("fields")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let field_name = field.as_str().unwrap_or("");
                    let fields = array_mut(line, "fields");
                    if fields.iter().any(|item| item.as_str() == Some(field_name)) {
                        return Err(format!(
                            "Extension '{name}': field '{field_name}' already exists on line '{line_name}'"
                        ));
                    }
                    fields.push(field.clone());
                }
            }
        }
        _ => return Err(format!("Unsupported extension kind '{kind}'")),
    }
    let _ = is_extension_kind(kind);
    Ok(())
}
