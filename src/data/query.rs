//! List, filter, sort, paging and lookup. Encrypted fields cannot be queried.
use super::grants::DataOp;
use super::record::{DataError, Engine, Record};
use super::secrets::{SecretScope, audit_disclosure};
use crate::meta::TableMeta;
use rusqlite::{OptionalExtension, params_from_iter};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct ListQuery {
    pub limit: i64,
    pub offset: i64,
    pub sort: Option<String>,
    pub search: Option<String>,
    pub lookup: bool,
    pub ids: Option<Vec<i64>>,
    pub filters: Vec<(String, String, String)>,
}

#[derive(Debug, Clone)]
pub struct LookupHit {
    pub id: i64,
    pub display: String,
}

impl<'a> Engine<'a> {
    pub fn list_response(
        &self,
        table: &str,
        params: &HashMap<String, String>,
    ) -> Result<Value, DataError> {
        let meta = self.enter(table, DataOp::Read)?;
        let query = parse_list_query(params)?;
        if query.lookup {
            return Ok(json!({ "data": self.lookup_after_enter(table, meta, &query)? }));
        }
        let (data, total) = self.list_after_enter(table, meta, &query)?;
        Ok(json!({ "data": data, "total": total }))
    }

    pub fn list(&self, table: &str, query: &ListQuery) -> Result<(Vec<Record>, i64), DataError> {
        let meta = self.enter(table, DataOp::Read)?;
        self.list_after_enter(table, meta, query)
    }

    pub fn lookup(&self, table: &str, query: &ListQuery) -> Result<Vec<Value>, DataError> {
        let meta = self.enter(table, DataOp::Read)?;
        self.lookup_after_enter(table, meta, query)
    }

    fn lookup_after_enter(
        &self,
        table: &str,
        meta: &TableMeta,
        query: &ListQuery,
    ) -> Result<Vec<Value>, DataError> {
        let mut lookup_query = ListQuery {
            limit: query.limit,
            offset: query.offset,
            sort: query.sort.clone(),
            search: query.search.clone(),
            lookup: true,
            ids: query.ids.clone(),
            filters: query.filters.clone(),
        };
        if let Some(ids) = &lookup_query.ids {
            if lookup_query.limit <= 0 || lookup_query.limit < ids.len() as i64 {
                lookup_query.limit = ids.len().clamp(1, 200) as i64;
            }
        } else if lookup_query.limit <= 0 {
            lookup_query.limit = 50;
        }
        let (rows, _) = self.list_after_enter(table, meta, &lookup_query)?;
        let display_fields = display_fields(meta);
        Ok(rows
            .into_iter()
            .map(|record| {
                let display = display_fields
                    .iter()
                    .map(|field| display_value(record.get(field)))
                    .filter(|value| !value.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                json!({
                    "id": record.get("id"),
                    "display": display,
                })
            })
            .collect())
    }

    pub fn list_filters(&self, table: &str) -> Result<Vec<Value>, DataError> {
        let meta = self.enter(table, DataOp::Read)?;
        self.finish_audit_public(table, DataOp::Read)?;
        let mut stmt = self
            .db
            .prepare("SELECT id, name, query FROM FW_SavedFilter WHERE account_id=?1 AND tableName=?2 AND app=?3 ORDER BY name")
            .map_err(|_| DataError::Internal)?;
        let rows = stmt
            .query_map(
                rusqlite::params![self.policy.account_id, table, self.owning_app_public(table)],
                |row| {
                    Ok(json!({
                        "id": row.get::<_, i64>(0)?,
                        "name": row.get::<_, String>(1)?,
                        "query": row.get::<_, String>(2)?,
                    }))
                },
            )
            .map_err(|_| DataError::Internal)?;
        let _ = meta;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn save_filter(&self, table: &str, name: &str, query: &Value) -> Result<(), DataError> {
        self.require_write_tx_public()?;
        let meta = self.enter(table, DataOp::Read)?;
        if name.is_empty() {
            return Err(DataError::Invalid("Filter name is required".into()));
        }
        let Some(object) = query.as_object() else {
            return Err(DataError::Invalid("Filter query must be an object".into()));
        };
        let params: HashMap<String, String> = object
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    value
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| value.to_string()),
                )
            })
            .collect();
        let parsed = parse_list_query(&params)?;
        self.build_where(meta, &parsed)?;
        let _ = order_sql(meta, parsed.sort.as_deref())?;
        self.finish_audit_public(table, DataOp::Read)?;
        self.db
            .execute(
                "INSERT INTO FW_SavedFilter(account_id, app, tableName, name, query) VALUES(?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(account_id, tableName, name) DO UPDATE SET query=excluded.query, app=excluded.app",
                rusqlite::params![
                    self.policy.account_id,
                    self.owning_app_public(table),
                    table,
                    name,
                    query.to_string()
                ],
            )
            .map_err(|_| DataError::Internal)?;
        Ok(())
    }

    fn list_after_enter(
        &self,
        table: &str,
        meta: &TableMeta,
        query: &ListQuery,
    ) -> Result<(Vec<Record>, i64), DataError> {
        let (where_sql, values) = self.build_where(meta, query)?;
        let _ = order_sql(meta, query.sort.as_deref())?;
        self.finish_audit_public(table, DataOp::Read)?;
        let ident = quote(table)?;
        let count_sql = format!("SELECT count(*) FROM {ident}{where_sql}");
        let total: i64 = self
            .db
            .query_row(&count_sql, params_from_iter(values.clone()), |row| {
                row.get(0)
            })
            .map_err(|_| DataError::Internal)?;
        let order = order_sql(meta, query.sort.as_deref())?;
        let limit = clamp_limit(query.limit, 500);
        let offset = clamp_limit(query.offset, i64::MAX);
        if limit == 0 {
            return Ok((Vec::new(), total));
        }
        let sql = format!("SELECT * FROM {ident}{where_sql}{order} LIMIT {limit} OFFSET {offset}");
        let mut stmt = self.db.prepare(&sql).map_err(|_| DataError::Internal)?;
        let mut rows = stmt
            .query(params_from_iter(values))
            .map_err(|_| DataError::Internal)?;
        let mut data = Vec::new();
        while let Some(row) = rows.next().map_err(|_| DataError::Internal)? {
            let record = super::record::hydrate_row(meta, row, self.crypto)?;
            data.push(self.public(meta, record)?);
        }
        Ok((data, total))
    }

    /// True when more than `cap` rows match. Does not hydrate rows or change
    /// the query's own limit, offset or ordering.
    pub fn exists_beyond(
        &self,
        table: &str,
        query: &ListQuery,
        cap: f64,
    ) -> Result<bool, DataError> {
        let meta = self.enter(table, DataOp::Read)?;
        let whole = if cap.is_finite() {
            cap.floor().max(0.0) as i64
        } else {
            0
        };
        let (where_sql, values) = self.build_where(meta, query)?;
        self.finish_audit_public(table, DataOp::Read)?;
        let ident = quote(table)?;
        let sql = format!("SELECT 1 FROM {ident}{where_sql} LIMIT 1 OFFSET {whole}");
        let found: Option<i64> = self
            .db
            .query_row(&sql, params_from_iter(values), |row| row.get(0))
            .optional()
            .map_err(|_| DataError::Internal)?;
        Ok(found.is_some())
    }

    fn build_where(
        &self,
        table: &TableMeta,
        query: &ListQuery,
    ) -> Result<(String, Vec<rusqlite::types::Value>), DataError> {
        let mut clauses = Vec::new();
        let mut values = Vec::new();
        if let Some((field, value)) = self.policy.row_scope(self.db, &table.name) {
            assert_queryable(table, &field)?;
            clauses.push(format!("{} = ?", quote(&storage_field(&field))?));
            values.push(coerce_filter(table, &field, &value)?);
        }
        if let Some(ids) = &query.ids {
            if ids.is_empty() {
                clauses.push("1 = 0".into());
            } else {
                let placeholders = std::iter::repeat_n("?", ids.len())
                    .collect::<Vec<_>>()
                    .join(", ");
                clauses.push(format!("id IN ({placeholders})"));
                for id in ids {
                    values.push(rusqlite::types::Value::Integer(*id));
                }
            }
        }
        for (field, operator, raw) in &query.filters {
            assert_queryable(table, field)?;
            let stored = storage_field(field);
            let sql_op = match operator.as_str() {
                "eq" => "=",
                "ne" => "!=",
                "gt" => ">",
                "gte" => ">=",
                "lt" => "<",
                "lte" => "<=",
                "contains" => "LIKE",
                _ => {
                    return Err(DataError::BadRequest(format!(
                        "Unsupported filter operator '{operator}'"
                    )));
                }
            };
            let boolean = is_boolean_field(table, field);
            let unique_boolean = boolean && unique_boolean(table, field);
            let falsy = raw == "false" || raw == "0" || raw.is_empty() || raw == "null";
            let truthy = raw == "true" || raw == "1";
            if unique_boolean && ((operator == "eq" && falsy) || (operator == "ne" && truthy)) {
                clauses.push(format!(
                    "({} IS NULL OR {} = 0)",
                    quote(&stored)?,
                    quote(&stored)?
                ));
                continue;
            }
            if boolean && falsy && (operator == "eq" || operator == "ne") {
                let matched = format!("{} = 0", quote(&stored)?);
                if operator == "eq" {
                    clauses.push(matched);
                } else {
                    clauses.push(format!("NOT ({matched})"));
                }
                continue;
            }
            if operator == "contains" {
                clauses.push(format!("{} {sql_op} ? ESCAPE '\\'", quote(&stored)?));
                values.push(rusqlite::types::Value::Text(format!(
                    "%{}%",
                    escape_like(raw)
                )));
            } else {
                clauses.push(format!("{} {sql_op} ?", quote(&stored)?));
                values.push(coerce_filter(table, field, raw)?);
            }
        }
        if let Some(search) = query
            .search
            .as_ref()
            .filter(|value| !value.trim().is_empty())
        {
            let fields: Vec<&str> = table
                .fields
                .iter()
                .filter(|field| {
                    !field.is_encrypted()
                        && matches!(field.field_type.as_str(), "string" | "int" | "real")
                })
                .map(|field| field.name.as_str())
                .collect();
            if !fields.is_empty() {
                let parts = fields
                    .iter()
                    .map(|field| {
                        quote(&storage_field(field))
                            .map(|name| format!("CAST({name} AS TEXT) LIKE ? ESCAPE '\\'"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                clauses.push(format!("({})", parts.join(" OR ")));
                let pattern = format!("%{}%", escape_like(search.trim()));
                for _ in &fields {
                    values.push(rusqlite::types::Value::Text(pattern.clone()));
                }
            }
        }
        if clauses.is_empty() {
            Ok((String::new(), values))
        } else {
            Ok((format!(" WHERE {}", clauses.join(" AND ")), values))
        }
    }
}

/// Clamp a limit or offset the way Emu's Query.limit and REST wholeNumber do:
/// non-finite values become 0, negatives become 0, fractions are floored.
pub fn clamp_limit(value: i64, max: i64) -> i64 {
    value.clamp(0, max)
}

pub fn parse_whole(raw: Option<&str>, fallback: i64, max: i64) -> i64 {
    let Some(raw) = raw.filter(|value| !value.is_empty()) else {
        return fallback;
    };
    let Ok(parsed) = raw.parse::<f64>() else {
        return fallback;
    };
    if !parsed.is_finite() {
        return fallback;
    }
    clamp_limit(parsed.floor() as i64, max)
}

pub fn parse_list_query(params: &HashMap<String, String>) -> Result<ListQuery, DataError> {
    let ids = match params.get("ids") {
        Some(raw) => Some(parse_ids(raw)?),
        None => None,
    };
    let mut query = ListQuery {
        limit: parse_whole(params.get("limit").map(String::as_str), 50, 500),
        offset: parse_whole(params.get("offset").map(String::as_str), 0, i64::MAX),
        sort: params.get("sort").cloned(),
        search: params.get("search").or_else(|| params.get("q")).cloned(),
        lookup: params
            .get("lookup")
            .is_some_and(|value| value == "1" || value == "true"),
        ids,
        filters: Vec::new(),
    };
    for (key, value) in params {
        if let Some(rest) = key.strip_prefix("filter.") {
            let mut parts = rest.split('.');
            let field = parts.next().unwrap_or("").to_string();
            let operator = parts.next().unwrap_or("eq").to_string();
            query.filters.push((field, operator, value.clone()));
        }
    }
    Ok(query)
}

fn parse_ids(raw: &str) -> Result<Vec<i64>, DataError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let parts: Vec<&str> = trimmed.split(',').collect();
    if parts.len() > 200 {
        return Err(DataError::Invalid("ids accepts at most 200 values".into()));
    }
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        let item = part.trim();
        if item.is_empty() || !item.bytes().all(|b| b.is_ascii_digit()) {
            return Err(DataError::Invalid(
                "ids must contain whole numbers separated by commas".into(),
            ));
        }
        let id: i64 = item.parse().map_err(|_| {
            DataError::Invalid("ids must contain whole numbers separated by commas".into())
        })?;
        if id <= 0 {
            return Err(DataError::Invalid(
                "ids must contain positive whole numbers".into(),
            ));
        }
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

fn display_fields(table: &TableMeta) -> Vec<String> {
    if let Some(title) = &table.title_field {
        return vec![title.clone()];
    }
    table
        .fields
        .iter()
        .filter(|field| !field.is_encrypted() && field.field_type == "string")
        .map(|field| field.name.clone())
        .take(2)
        .collect()
}

pub fn storage_field(name: &str) -> String {
    match name {
        "sys_createdBy" => "createdBy".into(),
        "sys_createdAt" => "createdAt".into(),
        "sys_modifiedBy" => "modifiedBy".into(),
        "sys_modifiedAt" => "modifiedAt".into(),
        "sys_version" => "FW_RowVersion".into(),
        other => other.to_string(),
    }
}

fn is_boolean_field(table: &TableMeta, field: &str) -> bool {
    table
        .fields
        .iter()
        .any(|item| item.name == field && item.field_type == "boolean")
}

fn unique_boolean(table: &TableMeta, field: &str) -> bool {
    table
        .indexes
        .iter()
        .flatten()
        .any(|index| index.unique == Some(true) && index.fields.iter().any(|name| name == field))
}

fn assert_queryable(table: &TableMeta, field: &str) -> Result<(), DataError> {
    if matches!(
        field,
        "id" | "createdAt"
            | "createdBy"
            | "modifiedAt"
            | "modifiedBy"
            | "sys_version"
            | "sys_createdBy"
            | "sys_createdAt"
            | "sys_modifiedBy"
            | "sys_modifiedAt"
    ) {
        return Ok(());
    }
    let Some(meta) = table.fields.iter().find(|item| item.name == field) else {
        return Err(DataError::Invalid(format!(
            "Table '{}' has no field '{field}'",
            table.name
        )));
    };
    if meta.is_encrypted() {
        return Err(DataError::Invalid(format!(
            "{}.{field}: encrypted fields cannot be filtered, searched, or sorted",
            table.name
        )));
    }
    Ok(())
}

fn coerce_filter(
    table: &TableMeta,
    field: &str,
    raw: &str,
) -> Result<rusqlite::types::Value, DataError> {
    let field_type = table
        .fields
        .iter()
        .find(|item| item.name == field)
        .map(|item| item.field_type.as_str())
        .unwrap_or(if field == "id" || field == "sys_version" {
            "int"
        } else {
            "string"
        });
    Ok(match field_type {
        "int" | "enum" | "reference" => rusqlite::types::Value::Integer(
            raw.parse()
                .map_err(|_| DataError::Invalid(format!("{field} expects a number")))?,
        ),
        "real" => {
            let value: f64 = raw
                .parse()
                .map_err(|_| DataError::Invalid(format!("{field} expects a number")))?;
            if !value.is_finite() {
                return Err(DataError::Invalid(format!("{field} expects a number")));
            }
            rusqlite::types::Value::Real(value)
        }
        "boolean" => {
            rusqlite::types::Value::Integer(if raw == "true" || raw == "1" { 1 } else { 0 })
        }
        _ => rusqlite::types::Value::Text(raw.to_string()),
    })
}

fn order_sql(table: &TableMeta, sort: Option<&str>) -> Result<String, DataError> {
    let Some(sort) = sort else {
        return Ok(" ORDER BY id ASC".into());
    };
    let (field, dir) = sort.split_once(':').unwrap_or((sort, "asc"));
    assert_queryable(table, field)?;
    let direction = if dir.eq_ignore_ascii_case("desc") {
        "DESC"
    } else {
        "ASC"
    };
    Ok(format!(
        " ORDER BY {} {direction}",
        quote(&storage_field(field))?
    ))
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn display_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

fn quote(name: &str) -> Result<String, DataError> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(DataError::Invalid("Invalid identifier".into()));
    }
    Ok(format!("\"{name}\""))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptQuery {
    table: String,
    #[serde(default)]
    conditions: Vec<ScriptCondition>,
    #[serde(default)]
    order: Vec<ScriptOrder>,
    search: Option<ScriptSearch>,
    limit: Option<u64>,
    offset: Option<u64>,
    cap: Option<u64>,
}

#[derive(serde::Deserialize)]
struct ScriptCondition {
    field: String,
    op: String,
    value: Value,
}

#[derive(serde::Deserialize)]
struct ScriptOrder {
    field: String,
    dir: String,
}

#[derive(serde::Deserialize)]
struct ScriptSearch {
    fields: Vec<String>,
    value: String,
}

const MAX_SCRIPT_ROWS: u64 = 10_000;

impl Engine<'_> {
    pub(crate) fn script_query(
        &self,
        op: &str,
        request: Value,
        secrets: Option<&SecretScope<'_>>,
    ) -> Result<Value, DataError> {
        let table = request
            .get("table")
            .and_then(Value::as_str)
            .ok_or(DataError::Forbidden)?;
        let table = self.enter(table, DataOp::Read)?;
        let query: ScriptQuery =
            serde_json::from_value(request).map_err(|_| invalid_script_query())?;
        let mut clauses = Vec::new();
        let mut params = Vec::new();
        if let Some((field, value)) = self.policy.row_scope(self.db, &query.table) {
            let column = query_column(table, &field)?;
            clauses.push(format!("{column} = ?"));
            params.push(coerce_filter(table, &field, &value)?);
        }
        for condition in query.conditions {
            let column = query_column(table, &condition.field)?;
            let nullable_boolean = unique_boolean(table, &condition.field);
            let boolean = is_boolean_field(table, &condition.field);
            let bind = |value: Value| {
                if boolean && value.is_null() && condition.op != "LIKE" {
                    Ok(rusqlite::types::Value::Integer(0))
                } else {
                    script_query_param(value)
                }
            };
            let clause = match condition.op.as_str() {
                "IN" => {
                    let entries = match condition.value {
                        Value::Array(entries) => entries,
                        scalar => vec![scalar],
                    };
                    let marks = vec!["?"; entries.len()].join(", ");
                    params.extend(
                        entries
                            .into_iter()
                            .map(bind)
                            .collect::<Result<Vec<_>, _>>()?,
                    );
                    format!("{column} IN ({marks})")
                }
                "=" | "!=" | ">" | ">=" | "<" | "<=" | "LIKE" => {
                    let value = bind(condition.value)?;
                    let operator = &condition.op;
                    match (&value, operator.as_str()) {
                        (rusqlite::types::Value::Integer(0), "=")
                        | (rusqlite::types::Value::Integer(1), "!=")
                            if nullable_boolean =>
                        {
                            format!("({column} IS NULL OR {column} = 0)")
                        }
                        _ => {
                            params.push(value);
                            if operator == "LIKE" {
                                format!("{column} LIKE ? ESCAPE '\\'")
                            } else {
                                format!("{column} {operator} ?")
                            }
                        }
                    }
                }
                _ => return Err(invalid_script_query()),
            };
            clauses.push(clause);
        }
        if let Some(search) = query
            .search
            .filter(|s| !s.fields.is_empty() && !s.value.trim().is_empty())
        {
            let pattern = format!("%{}%", escape_like(search.value.trim()));
            let mut matches = Vec::new();
            for field in search.fields {
                let column = query_column(table, &field)?;
                matches.push(format!(
                    "CAST({column} AS TEXT) LIKE ? ESCAPE '\\' COLLATE NOCASE"
                ));
                params.push(rusqlite::types::Value::Text(pattern.clone()));
            }
            clauses.push(format!("({})", matches.join(" OR ")));
        }
        let ordering = query
            .order
            .into_iter()
            .map(|order| {
                let column = query_column(table, &order.field)?;
                let direction = match order.dir.as_str() {
                    "asc" => "ASC",
                    "desc" => "DESC",
                    _ => return Err(invalid_script_query()),
                };
                Ok(format!("{column} {direction}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let columns = match op {
            "query" => "*",
            "count" => "count(*)",
            "existsBeyond" => "1",
            _ => return Err(invalid_script_query()),
        };
        let ident = quote(&query.table)?;
        let mut sql = format!("SELECT {columns} FROM {ident}");
        if !clauses.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&clauses.join(" AND "));
        }
        self.finish_audit_public(&query.table, DataOp::Read)?;
        let bounded_offset = |offset: Option<u64>| offset.unwrap_or_default().min(i64::MAX as u64);
        if op == "existsBeyond" {
            let cap = bounded_offset(query.cap);
            sql.push_str(&format!(" LIMIT 1 OFFSET {cap}"));
            let result = self
                .db
                .query_row(&sql, params_from_iter(params), |row| row.get::<_, i64>(0))
                .optional()
                .map_err(|_| DataError::Internal)?;
            return Ok(json!(result.is_some()));
        }
        if !ordering.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&ordering.join(", "));
        }
        let offset = bounded_offset(query.offset);
        if op == "count" {
            if let Some(limit) = query.limit {
                sql.push_str(&format!(
                    " LIMIT {} OFFSET {offset}",
                    limit.min(i64::MAX as u64)
                ));
            }
            let count: Option<i64> = self
                .db
                .query_row(&sql, params_from_iter(params), |row| row.get(0))
                .optional()
                .map_err(|_| DataError::Internal)?;
            return Ok(json!(count));
        }
        let limit = query
            .limit
            .unwrap_or(MAX_SCRIPT_ROWS + 1)
            .min(MAX_SCRIPT_ROWS + 1);
        sql.push_str(&format!(" LIMIT {limit} OFFSET {offset}"));
        let mut stmt = self.db.prepare(&sql).map_err(|_| DataError::Internal)?;
        let mut rows = stmt
            .query(params_from_iter(params))
            .map_err(|_| DataError::Internal)?;
        let mut records = Vec::new();
        let mut bytes = 0;
        // Named encrypted fields are the only ones a function ever receives in clear.
        let named = secrets
            .map(|scope| scope.fields_of(&table.name))
            .unwrap_or_default();
        let mut disclosed_rows = 0;
        while let Some(row) = rows.next().map_err(|_| DataError::Internal)? {
            let hydrated = super::record::hydrate_row(table, row, self.crypto)?;
            let clear: Vec<(String, Value)> = named
                .iter()
                .filter_map(|field| {
                    hydrated
                        .get(field)
                        .filter(|value| !value.is_null())
                        .map(|value| (field.clone(), value.clone()))
                })
                .collect();
            let mut record = self.public(table, hydrated)?;
            for field in &table.fields {
                if field.is_encrypted() {
                    record.remove(&field.name);
                }
            }
            if let Some(scope) = secrets.filter(|_| !clear.is_empty()) {
                disclosed_rows += 1;
                for (field, value) in clear {
                    if let Some(text) = value.as_str() {
                        scope.disclose(text);
                    }
                    record.insert(field, value);
                }
            }
            bytes += serde_json::to_vec(&record)
                .map_err(|_| DataError::Internal)?
                .len()
                + 1;
            if records.len() == MAX_SCRIPT_ROWS as usize || bytes > 6 * 1024 * 1024 {
                return Err(DataError::Invalid(
                    "Script query result exceeds the limit".into(),
                ));
            }
            records.push(record);
        }
        if let Some(scope) = secrets.filter(|_| disclosed_rows > 0) {
            audit_disclosure(
                self.db,
                scope,
                table.app.as_deref().unwrap_or(""),
                &table.name,
                &named,
                disclosed_rows,
            )
            .map_err(|_| DataError::Internal)?;
        }
        Ok(json!(records))
    }
}

fn query_column(table: &TableMeta, field: &str) -> Result<String, DataError> {
    assert_queryable(table, field)?;
    quote(&storage_field(field))
}

fn script_query_param(value: Value) -> Result<rusqlite::types::Value, DataError> {
    use rusqlite::types::Value as SqlValue;
    match value {
        Value::Null => Ok(SqlValue::Null),
        Value::Bool(value) => Ok(SqlValue::Integer(i64::from(value))),
        Value::Number(value) => value
            .as_i64()
            .map(SqlValue::Integer)
            .or_else(|| value.as_f64().map(SqlValue::Real))
            .ok_or_else(invalid_script_query),
        Value::String(value) => Ok(SqlValue::Text(value)),
        _ => Err(invalid_script_query()),
    }
}

fn invalid_script_query() -> DataError {
    DataError::Invalid("Invalid script query".into())
}
