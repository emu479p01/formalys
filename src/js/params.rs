//! Function parameters and the function query: what a function declares, the
//! check of a call against it, and the contract a program reads. Nothing here
//! knows how the caller signed in.
use crate::{
    access::{ActorVia, Environment, PolicyGrants},
    data::{DataError, DataPolicy, Engine, open_crypto, record},
    http::error::{ApiError, ApiResult},
    meta::{
        FieldMeta, FunctionMeta, FunctionParameter, LocaleResolver, Registry, TableMeta,
        is_system_field,
    },
};
use axum::http::StatusCode;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use std::path::Path;

pub(crate) const OPERATORS: [&str; 8] = ["=", "!=", ">", ">=", "<", "<=", "LIKE", "IN"];
const MAX_FILTERS: usize = 20;
const MAX_LIST: usize = 200;
/// The largest whole number a script and a browser hold exactly.
const SAFE_INTEGER: i64 = 9_007_199_254_740_991;
const OUT_OF_RANGE: &str = "is outside the supported number range";

/// Who a call is for. The function's own rights are checked before this.
pub(crate) struct Subject<'a> {
    pub account_id: i64,
    pub email: &'a str,
    pub owner: bool,
    pub environment: Environment,
    pub state_dir: &'a Path,
}

fn refused(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", message)
}

/// Checks and converts the arguments of one call. A function that declares no
/// parameters, record table or query gets them unchanged.
pub(crate) fn check_arguments(
    db: &Connection,
    registry: &Registry,
    subject: &Subject<'_>,
    name: &str,
    args: Value,
) -> ApiResult<Value> {
    let Some(function) = registry.function(name) else {
        return Ok(args);
    };
    if function.parameters.is_none() && function.record_table.is_none() && function.query.is_none()
    {
        return Ok(args);
    }
    let Value::Object(mut args) = args else {
        return Err(refused("Arguments must be an object"));
    };
    let parameters = function.parameters.as_deref().unwrap_or_default();
    check_names(function, parameters, &args)?;
    args.retain(|_, value| !value.is_null());

    let crypto = open_crypto(subject.state_dir, db).map_err(|_| ApiError::internal())?;
    let grants = PolicyGrants { registry };
    let policy = DataPolicy {
        environment: subject.environment,
        owner: subject.owner,
        account_id: subject.account_id,
        email: subject.email,
        via: ActorVia::Script,
        grants: &grants,
    };
    let engine = Engine::new(db, registry, &policy, &crypto);
    // A missing row and one the caller may not read get the same answer.
    let readable = |table: &str, id: i64, label: &str| match engine.get(table, id) {
        Ok(_) => Ok(()),
        Err(DataError::Forbidden | DataError::NotFound) => {
            Err(refused(format!("{label}: record not found")))
        }
        Err(_) => Err(ApiError::internal()),
    };

    for parameter in parameters {
        let label = parameter.label.as_deref().unwrap_or(&parameter.name);
        let given = args
            .get(&parameter.name)
            .filter(|value| value.as_str() != Some(""))
            .or(parameter.default.as_ref());
        let Some(given) = given else {
            if parameter.required == Some(true) {
                return Err(refused(format!("{label} is required")));
            }
            args.remove(&parameter.name);
            continue;
        };
        let value = check_value(registry, parameter, given)
            .map_err(|reason| refused(format!("{label} {reason}")))?;
        if let Some(table) = parameter.table.as_deref()
            && parameter.kind == "reference"
        {
            readable(table, value.as_i64().unwrap_or(0), label)?;
        }
        args.insert(parameter.name.clone(), value);
    }

    let id = record_id(&args)?;
    if let Some(table) = function.record_table.as_deref() {
        let id = id.ok_or_else(|| refused("recordId is required"))?;
        readable(table, id, "recordId")?;
        args.insert("recordId".into(), json!(id));
        args.insert("id".into(), json!(id));
    }

    if let Some(query) = &function.query {
        let enums = |name: &str| choices(registry, Some(name));
        let table = registry
            .table(&query.table)
            .ok_or_else(ApiError::internal)?;
        let mut filters = Vec::new();
        let defined = query.filters.as_deref().unwrap_or_default();
        let chosen = args.get("query");
        for filter in defined {
            // A filter without a value only offers its field to the person.
            if filter.locked == Some(true) || (chosen.is_none() && filter.value.is_some()) {
                filters.push(check_filter(
                    &enums,
                    table,
                    &filter.field,
                    &filter.op,
                    filter.value.as_ref(),
                )?);
            }
        }
        if let Some(chosen) = chosen {
            let list = chosen
                .as_object()
                .filter(|object| object.keys().all(|key| key == "filters"))
                .ok_or_else(|| refused("query takes only filters"))?
                .get("filters")
                .map_or(Some(&[][..]), |list| list.as_array().map(Vec::as_slice))
                .filter(|list| list.len() <= MAX_FILTERS)
                .ok_or_else(|| refused(format!("query takes at most {MAX_FILTERS} filters")))?;
            for filter in list {
                let text = |key: &str| filter.get(key).and_then(Value::as_str).unwrap_or("");
                filters.push(check_filter(
                    &enums,
                    table,
                    text("field"),
                    text("op"),
                    filter.get("value"),
                )?);
            }
        }
        args.insert(
            "query".into(),
            json!({"table": query.table, "filters": filters}),
        );
    }
    Ok(Value::Object(args))
}

fn check_names(
    function: &FunctionMeta,
    parameters: &[FunctionParameter],
    args: &Map<String, Value>,
) -> ApiResult<()> {
    let image = function
        .image_input
        .as_ref()
        .and_then(|image| image.get("recordIdArgument"))
        .and_then(Value::as_str);
    let unknown = args.keys().find(|key| {
        !(parameters.iter().any(|parameter| parameter.name == **key)
            || *key == "recordId"
            || *key == "id"
            || (*key == "query" && function.query.is_some())
            || (function.image_input.is_some()
                && (*key == "attachmentIds" || image == Some(key.as_str()))))
    });
    match unknown {
        Some(key) => Err(refused(format!(
            "Unknown argument '{}'",
            key.chars().take(100).collect::<String>()
        ))),
        None => Ok(()),
    }
}

/// `recordId` and `id` name the same record.
fn record_id(args: &Map<String, Value>) -> ApiResult<Option<i64>> {
    let mut found = None;
    for key in ["recordId", "id"] {
        let Some(value) = args.get(key) else {
            continue;
        };
        let id = value
            .as_i64()
            .or_else(|| value.as_str()?.parse().ok())
            .filter(|id| (1..=SAFE_INTEGER).contains(id))
            .ok_or_else(|| refused(format!("{key} must be a record id")))?;
        if found.is_some_and(|other| other != id) {
            return Err(refused("recordId and id name different records"));
        }
        found = Some(id);
    }
    Ok(found)
}

/// The value as the function receives it, or why it does not fit the parameter.
fn check_value(
    registry: &Registry,
    parameter: &FunctionParameter,
    value: &Value,
) -> Result<Value, &'static str> {
    let kind = if parameter.kind == "text" {
        "string"
    } else {
        parameter.kind.as_str()
    };
    let choices = choices(registry, parameter.enum_name.as_deref());
    check_typed(kind, &choices, value)
}

fn choices(registry: &Registry, name: Option<&str>) -> Vec<i64> {
    name.and_then(|name| registry.enum_def(name))
        .map(|entry| entry.values.iter().map(|item| item.value).collect())
        .unwrap_or_default()
}

/// Converts one value as a record field of that type would. `choices` are the
/// numbers of its enum.
pub(crate) fn check_typed(
    kind: &str,
    choices: &[i64],
    value: &Value,
) -> Result<Value, &'static str> {
    let reason = match kind {
        "int" => "expects a whole number",
        "real" => "expects a number",
        "boolean" => "expects true or false",
        "date" => "expects a date",
        "datetime" => "expects a date and time",
        "enum" => "has an unknown choice",
        "reference" => "expects a record id",
        _ => "expects text",
    };
    let field = FieldMeta {
        name: String::new(),
        field_type: kind.into(),
        ..FieldMeta::default()
    };
    let whole = matches!(kind, "int" | "enum" | "reference");
    let converted = record::coerce(&field, value).map_err(|_| {
        // Digits too long for any integer type are still a whole number.
        let digits = value.as_u64().is_some()
            || value.as_str().is_some_and(|text| {
                let text = text.strip_prefix('-').unwrap_or(text);
                !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
            });
        if whole && digits {
            OUT_OF_RANGE
        } else {
            reason
        }
    })?;
    if whole
        && converted
            .as_i64()
            .is_some_and(|number| !(-SAFE_INTEGER..=SAFE_INTEGER).contains(&number))
    {
        return Err(OUT_OF_RANGE);
    }
    let fits = match kind {
        "date" => converted.as_str().is_some_and(record::valid_date),
        "enum" => converted
            .as_i64()
            .is_some_and(|number| choices.contains(&number)),
        "reference" => converted.as_i64().is_some_and(|id| id > 0),
        _ => !converted.is_null(),
    };
    if fits { Ok(converted) } else { Err(reason) }
}

/// That the field exists, may be filtered, and takes the operator.
pub(crate) fn check_filter_field<'a>(
    table: &'a TableMeta,
    field: &str,
    op: &str,
) -> ApiResult<Option<&'a FieldMeta>> {
    let meta = table.fields.iter().find(|item| item.name == field);
    if meta.is_none() && !is_system_field(field) && field != "id" {
        return Err(refused("query uses an unknown field"));
    }
    if meta.is_some_and(FieldMeta::is_encrypted) {
        return Err(refused(format!("{field} cannot be filtered")));
    }
    if !OPERATORS.contains(&op) {
        return Err(refused(format!("{field}: unsupported operator")));
    }
    Ok(meta)
}

pub(crate) fn check_filter(
    enums: &dyn Fn(&str) -> Vec<i64>,
    table: &TableMeta,
    field: &str,
    op: &str,
    value: Option<&Value>,
) -> ApiResult<Value> {
    let meta = check_filter_field(table, field, op)?;
    let kind = match meta {
        _ if op == "LIKE" => "string",
        Some(meta) => meta.field_type.as_str(),
        None if field == "id" => "int",
        None => "string",
    };
    let choices = meta
        .and_then(|meta| meta.enum_name.as_deref())
        .map(enums)
        .unwrap_or_default();
    let one = |value: &Value| {
        if value.is_null() {
            return Ok(Value::Null);
        }
        check_typed(kind, &choices, value).map_err(|reason| refused(format!("{field} {reason}")))
    };
    let value = value.unwrap_or(&Value::Null);
    let value = match value.as_array() {
        Some(list) if op == "IN" && !list.is_empty() && list.len() <= MAX_LIST => {
            Value::Array(list.iter().map(one).collect::<ApiResult<_>>()?)
        }
        _ if op == "IN" => {
            return Err(refused(format!(
                "{field}: IN expects 1 to {MAX_LIST} values"
            )));
        }
        _ => one(value)?,
    };
    Ok(json!({"field": field, "op": op, "value": value}))
}

/// What a program needs to call a function. Never its code. With a `locale` the
/// texts a person reads are in that language, otherwise as stored.
pub(crate) fn contract(registry: &Registry, name: &str, locale: Option<&str>) -> ApiResult<Value> {
    let function = registry.function(name).ok_or_else(ApiError::not_found)?;
    let resolver = LocaleResolver::new(registry);
    let words = |key: String, app: Option<&str>| {
        locale.and_then(|locale| resolver.resolve(&key, app, locale))
    };
    let app = function.app.as_deref();
    let mut parameters = json!(function.parameters.clone().unwrap_or_default());
    for parameter in parameters.as_array_mut().into_iter().flatten() {
        // The choices of an enum, which no table of the caller may carry.
        if let Some(entry) = parameter["enumName"]
            .as_str()
            .and_then(|name| registry.enum_def(name))
        {
            let mut values = json!(entry.values);
            for value in values.as_array_mut().into_iter().flatten() {
                let item = value["name"].as_str().unwrap_or_default();
                let key = format!("enum.{}.value.{item}.label", entry.name);
                if let Some(label) = words(key, entry.app.as_deref()) {
                    value["label"] = json!(label);
                }
            }
            parameter["values"] = values;
        }
        for text in ["label", "help"] {
            let item = parameter["name"].as_str().unwrap_or_default();
            let key = format!("function.{name}.parameter.{item}.{text}");
            if let Some(translated) = words(key, app) {
                parameter[text] = json!(translated);
            }
        }
    }
    Ok(json!({
        "name": function.name,
        "label": words(format!("function.{name}.label"), app)
            .unwrap_or_else(|| function.label.clone().unwrap_or_else(|| function.name.clone())),
        "mode": function.execution_mode.as_deref().unwrap_or("transactional"),
        "parameters": parameters,
        "recordTable": function.record_table,
        "query": function.query,
        "imageInput": function.image_input,
    }))
}
