//! Declarative view queries. Every SQL statement over business tables for views,
//! charts and reports is built here, from validated metadata names and bound
//! parameters, under the caller's policy.
//!
//! Each source and joined table needs Read on its owning app and object, and
//! gets the caller's row scope. Encrypted fields are refused wherever a name can
//! appear. Nothing here writes, so it runs on a read transaction; the caller
//! writes the audit rows.
use super::crypto::FieldEncryption;
use super::decimal::Decimal;
use super::grants::{DataOp, DataPolicy};
use super::query::storage_field;
use super::record::{DataError, ROW_VERSION, Record, hydrate_row};
use crate::access::Decision;
use crate::meta::{Registry, TableMeta, ViewMeta};
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{Connection, params_from_iter};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::mpsc;
use std::time::Duration;

/// Longest one query may run. Shorter than the writer's busy timeout, so a
/// reader never makes a save fail.
pub const QUERY_TIME: Duration = Duration::from_secs(4);
/// Most bytes of values one result may hold.
pub const MAX_RESULT_BYTES: usize = 32 * 1024 * 1024;

const SYSTEM: &[&str] = &[
    "id",
    "createdAt",
    "createdBy",
    "modifiedAt",
    "modifiedBy",
    "sys_version",
    "sys_createdBy",
    "sys_createdAt",
    "sys_modifiedBy",
    "sys_modifiedAt",
];

/// One output value. Exact keeps a total's digits all the way to the response.
#[derive(Debug, Clone, PartialEq)]
pub enum Datum {
    Null,
    Int(i64),
    Real(f64),
    Exact(Decimal),
    Text(String),
}

impl serde::Serialize for Datum {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_none(),
            Self::Int(value) => serializer.serialize_i64(*value),
            Self::Real(value) => serializer.serialize_f64(*value),
            Self::Exact(value) => serde_json::value::RawValue::from_string(value.to_string())
                .map_err(serde::ser::Error::custom)?
                .serialize(serializer),
            Self::Text(value) => serializer.serialize_str(value),
        }
    }
}

impl Datum {
    pub fn text(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Int(value) => value.to_string(),
            Self::Real(value) => value.to_string(),
            Self::Exact(value) => value.to_string(),
            Self::Text(value) => value.clone(),
        }
    }

    fn size(&self) -> usize {
        match self {
            Self::Text(value) => value.len() + 8,
            _ => 8,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct OutputColumn {
    pub name: String,
    pub label: String,
    #[serde(rename = "type")]
    pub field_type: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Total {
    None,
    Sum,
    Average,
}

#[derive(Debug)]
pub struct Compiled {
    pub columns: Vec<OutputColumn>,
    /// Every table read, in source then join order.
    pub tables: Vec<String>,
    select: Vec<(String, Total)>,
    body: String,
    order: String,
    params: Vec<Sql>,
}

/// Fails with `Forbidden` when the table is unknown or the caller may not read
/// it, so the two cannot be told apart.
pub fn check_read<'a>(
    db: &Connection,
    registry: &'a Registry,
    policy: &DataPolicy<'_>,
    table: &str,
) -> Result<&'a TableMeta, DataError> {
    let meta = registry
        .table(table)
        .filter(|_| !table.starts_with("FW_"))
        .ok_or(DataError::Forbidden)?;
    let app = meta.app.as_deref().unwrap_or("");
    if policy.decide(db, app, table, DataOp::Read) == Decision::Deny {
        return Err(DataError::Forbidden);
    }
    Ok(meta)
}

fn quote(name: &str) -> Result<String, DataError> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(DataError::Invalid("Invalid identifier".into()));
    }
    Ok(format!("\"{name}\""))
}

fn invalid(message: impl Into<String>) -> DataError {
    DataError::Invalid(message.into())
}

/// The type of a field that may be read, filtered, grouped or sorted.
fn field_type<'a>(table: &'a TableMeta, field: &str) -> Result<&'a str, DataError> {
    if field == "id" || field == "sys_version" {
        return Ok("int");
    }
    if let Some(meta) = table.fields.iter().find(|item| item.name == field) {
        if meta.is_encrypted() {
            return Err(invalid(format!(
                "{}.{field}: encrypted fields cannot be used in a view or report",
                table.name
            )));
        }
        return Ok(&meta.field_type);
    }
    if SYSTEM.contains(&field) {
        return Ok("string");
    }
    Err(invalid(format!("Unknown field '{}.{field}'", table.name)))
}

struct Sources<'a> {
    /// Alias and table.
    items: Vec<(String, &'a TableMeta)>,
}

impl Sources<'_> {
    /// SQL and field type of `alias.field`.
    fn field(&self, reference: &str) -> Result<(String, String), DataError> {
        let unknown = || invalid(format!("Unknown View field '{reference}'"));
        let (alias, field) = reference.split_once('.').ok_or_else(unknown)?;
        let table = self
            .items
            .iter()
            .find(|(name, _)| name == alias)
            .map(|(_, table)| *table)
            .ok_or_else(unknown)?;
        let kind = field_type(table, field)?.to_string();
        Ok((
            format!("{}.{}", quote(alias)?, quote(&storage_field(field))?),
            kind,
        ))
    }

    /// A boolean in a unique index keeps NULL for unset, which still means false.
    fn nullable_boolean(&self, reference: &str) -> bool {
        let Some((alias, field)) = reference.split_once('.') else {
            return false;
        };
        self.items.iter().any(|(name, table)| {
            name == alias
                && table.indexes.iter().flatten().any(|index| {
                    index.unique == Some(true) && index.fields.iter().any(|item| item == field)
                })
        })
    }
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Converts a request value to the declared parameter type.
pub fn convert_parameter(kind: &str, raw: &str) -> Result<Sql, DataError> {
    if raw.trim().is_empty() {
        return Err(invalid("View parameter cannot be blank"));
    }
    let expected = |what: &str| invalid(format!("Expected {what} parameter, received '{raw}'"));
    Ok(match kind {
        "int" => Sql::Integer(raw.trim().parse().map_err(|_| expected("an integer"))?),
        "real" => {
            let value: f64 = raw.trim().parse().map_err(|_| expected("a numeric"))?;
            if !value.is_finite() {
                return Err(expected("a numeric"));
            }
            Sql::Real(value)
        }
        "boolean" => match raw.to_ascii_lowercase().as_str() {
            "true" | "1" => Sql::Integer(1),
            "false" | "0" => Sql::Integer(0),
            _ => return Err(expected("a boolean")),
        },
        "date" => {
            if !is_date(raw) {
                return Err(expected("an ISO date"));
            }
            Sql::Text(raw.to_string())
        }
        "datetime" => Sql::Text(utc_datetime(raw).ok_or_else(|| expected("an ISO datetime"))?),
        _ => Sql::Text(raw.to_string()),
    })
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn digits(text: &str, length: usize) -> Option<u32> {
    (text.len() == length && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok())?
}

/// Year, month and day of a real `YYYY-MM-DD` date.
pub fn date_parts(text: &str) -> Option<(i64, u32, u32)> {
    let mut parts = text.splitn(3, '-');
    let year = i64::from(digits(parts.next()?, 4)?);
    let month = digits(parts.next()?, 2)?;
    let day = digits(parts.next()?, 2)?;
    ((1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month))
        .then_some((year, month, day))
}

fn is_date(text: &str) -> bool {
    date_parts(text).is_some()
}

/// An ISO datetime as `YYYY-MM-DDTHH:MM:SS.sssZ`. A value without an offset is UTC.
pub fn utc_datetime(text: &str) -> Option<String> {
    use crate::data::exchange::{civil_from_days, days_from_civil};
    let (date, time) = text.split_once(['T', ' '])?;
    let (year, month, day) = date_parts(date)?;
    let (time, offset) = if let Some(time) = time.strip_suffix(['Z', 'z']) {
        (time, 0i64)
    } else if let Some(at) = time.rfind(['+', '-']) {
        let (clock, zone) = time.split_at(at);
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        let zone = zone[1..].replace(':', "");
        if zone.len() != 4 {
            return None;
        }
        let hours = i64::from(digits(zone.get(..2)?, 2)?);
        let minutes = i64::from(digits(zone.get(2..)?, 2)?);
        (clock, sign * (hours * 60 + minutes))
    } else {
        (time, 0)
    };
    let mut clock = time.split(':');
    let hour = digits(clock.next()?, 2)?;
    let minute = digits(clock.next()?, 2)?;
    let (second, millis) = match clock.next() {
        Some(rest) => {
            let (second, fraction) = rest.split_once('.').unwrap_or((rest, ""));
            let fraction: String = format!("{fraction}000").chars().take(3).collect();
            (digits(second, 2)?, digits(&fraction, 3)?)
        }
        None => (0, 0),
    };
    if clock.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let total = days_from_civil(year, i64::from(month), i64::from(day)) * 1440
        + i64::from(hour) * 60
        + i64::from(minute)
        - offset;
    let (year, month, day) = civil_from_days(total.div_euclid(1440));
    let minutes = total.rem_euclid(1440);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{second:02}.{millis:03}Z",
        minutes / 60,
        minutes % 60
    ))
}

fn literal(value: &Value) -> Option<Sql> {
    Some(match value {
        Value::Null => Sql::Null,
        Value::Bool(flag) => Sql::Integer(i64::from(*flag)),
        Value::Number(number) => match number.as_i64() {
            Some(value) => Sql::Integer(value),
            None => Sql::Real(number.as_f64()?),
        },
        Value::String(text) => Sql::Text(text.clone()),
        _ => return None,
    })
}

fn like_pattern(value: &Sql) -> Sql {
    let text = match value {
        Sql::Text(text) => text.clone(),
        Sql::Integer(number) => number.to_string(),
        Sql::Real(number) => number.to_string(),
        _ => String::new(),
    };
    Sql::Text(format!(
        "%{}%",
        text.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    ))
}

/// One condition on `field`, with booleans and NULL treated as Emu treats them.
fn condition(
    field: &str,
    operator: &str,
    value: Vec<Sql>,
    boolean: bool,
    nullable_boolean: bool,
    params: &mut Vec<Sql>,
) -> Result<String, DataError> {
    if operator == "in" {
        if value.is_empty() {
            return Ok("0=1".into());
        }
        let marks = vec!["?"; value.len()].join(",");
        params.extend(value);
        return Ok(format!("{field} IN ({marks})"));
    }
    let value = value.into_iter().next().unwrap_or(Sql::Null);
    if operator == "contains" {
        params.push(like_pattern(&value));
        return Ok(format!("{field} LIKE ? ESCAPE '\\'"));
    }
    let sql = match operator {
        "eq" => "=",
        "ne" => "<>",
        "gt" => ">",
        "gte" => ">=",
        "lt" => "<",
        "lte" => "<=",
        _ => return Err(invalid(format!("Unsupported filter operator '{operator}'"))),
    };
    let unset = format!("({field} IS NULL OR {field} = 0)");
    Ok(match (&value, operator) {
        (Sql::Null, "eq") if boolean => unset,
        (Sql::Null, "ne") if boolean => format!("{field} <> 0"),
        (Sql::Null, "eq") => format!("{field} IS NULL"),
        (Sql::Null, "ne") => format!("{field} IS NOT NULL"),
        (Sql::Integer(0), "eq") | (Sql::Integer(1), "ne") if nullable_boolean => unset,
        _ => {
            params.push(value);
            format!("{field} {sql} ?")
        }
    })
}

/// The equality the caller's row scope adds for one table.
fn scope_condition(
    db: &Connection,
    policy: &DataPolicy<'_>,
    table: &TableMeta,
    alias: &str,
    params: &mut Vec<Sql>,
) -> Result<Option<String>, DataError> {
    let Some((field, value)) = policy.row_scope(db, &table.name) else {
        return Ok(None);
    };
    let kind = field_type(table, &field).map_err(|_| DataError::Forbidden)?;
    let bound = match kind {
        "int" | "enum" | "reference" => {
            Sql::Integer(value.parse().map_err(|_| DataError::Forbidden)?)
        }
        "real" => Sql::Real(value.parse().map_err(|_| DataError::Forbidden)?),
        "boolean" => Sql::Integer(i64::from(value == "true" || value == "1")),
        _ => Sql::Text(value),
    };
    params.push(bound);
    Ok(Some(format!(
        "{}.{} = ?",
        quote(alias)?,
        quote(&storage_field(&field))?
    )))
}

/// Builds the query for a view. Permissions are checked before anything in the
/// request is looked at, so a refused caller learns nothing from an error.
pub fn compile(
    db: &Connection,
    registry: &Registry,
    policy: &DataPolicy<'_>,
    view: &ViewMeta,
    request: &HashMap<String, String>,
    require_parameters: bool,
) -> Result<Compiled, DataError> {
    let mut sources = Sources { items: Vec::new() };
    let mut tables = Vec::new();
    for source in std::iter::once(&view.source).chain(view.joins.iter().flatten()) {
        let table = str_of(source, "table");
        let meta = check_read(db, registry, policy, table)?;
        sources
            .items
            .push((str_of(source, "alias").to_string(), meta));
        tables.push(table.to_string());
    }

    let declared: Vec<(String, String, bool)> = view
        .parameters
        .iter()
        .flatten()
        .map(|item| {
            (
                str_of(item, "name").to_string(),
                str_of(item, "type").to_string(),
                item.get("required").and_then(Value::as_bool) == Some(true),
            )
        })
        .collect();
    let empty = Vec::new();
    let filters = view.filters.as_ref().unwrap_or(&empty);
    let parameter_of = |filter: &Value| {
        filter
            .get("value")
            .and_then(|value| value.get("parameter"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let given = |name: &str| {
        request
            .get(&format!("param.{name}"))
            .filter(|value| !value.is_empty())
    };
    // Every supplied value is checked before any SQL exists.
    for (name, kind, required) in &declared {
        let Some(raw) = given(name) else {
            if *required && require_parameters {
                return Err(invalid(format!(
                    "Required View parameter '{name}' is missing"
                )));
            }
            continue;
        };
        let uses = |list: bool| {
            filters.iter().any(|filter| {
                (str_of(filter, "operator") == "in") == list
                    && parameter_of(filter).as_deref() == Some(name)
            })
        };
        if uses(true) {
            for entry in raw.split(',') {
                convert_parameter(kind, entry.trim())?;
            }
        }
        if uses(false) || !uses(true) {
            convert_parameter(kind, raw)?;
        }
    }

    let mut columns = Vec::new();
    let mut select = Vec::new();
    for column in &view.columns {
        let name = str_of(column, "name").to_string();
        let label = column
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or(&name)
            .to_string();
        let expression = column.get("expression").unwrap_or(&Value::Null);
        let (sql, total, kind) = if str_of(expression, "type") == "field" {
            let (sql, kind) = sources.field(str_of(expression, "ref"))?;
            (sql, Total::None, kind)
        } else {
            let function = str_of(expression, "fn");
            let field = match expression.get("ref").and_then(Value::as_str) {
                Some(reference) => Some(sources.field(reference)?),
                None => None,
            };
            match (function, field) {
                ("count", None) => ("COUNT(*)".to_string(), Total::None, "int".to_string()),
                ("count", Some((sql, _))) => (format!("COUNT({sql})"), Total::None, "int".into()),
                ("sum", Some((sql, kind))) => (sql, Total::Sum, kind),
                ("avg", Some((sql, _))) => (sql, Total::Average, "real".into()),
                ("min", Some((sql, kind))) => (format!("MIN({sql})"), Total::None, kind),
                ("max", Some((sql, kind))) => (format!("MAX({sql})"), Total::None, kind),
                _ => return Err(invalid(format!("Unsupported aggregate '{function}'"))),
            }
        };
        columns.push(OutputColumn {
            name,
            label,
            field_type: kind,
        });
        select.push((sql, total));
    }
    if select.is_empty() {
        return Err(invalid("The view has no columns"));
    }

    let mut params = Vec::new();
    let first = sources.items.first().ok_or(DataError::Internal)?;
    let mut body = format!(" FROM {} AS {}", quote(&first.1.name)?, quote(&first.0)?);
    for (join, (alias, table)) in view
        .joins
        .iter()
        .flatten()
        .zip(sources.items.iter().skip(1))
    {
        let kind = match str_of(join, "type") {
            "left" => "LEFT",
            "inner" => "INNER",
            _ => return Err(invalid("Unsupported join type")),
        };
        let conditions = join
            .get("on")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|on| {
                Ok(format!(
                    "{} = {}",
                    sources.field(str_of(on, "left"))?.0,
                    sources.field(str_of(on, "right"))?.0
                ))
            })
            .collect::<Result<Vec<_>, DataError>>()?;
        if conditions.is_empty() {
            return Err(invalid("A join needs a condition"));
        }
        body.push_str(&format!(
            " {kind} JOIN {} AS {} ON {}",
            quote(&table.name)?,
            quote(alias)?,
            conditions.join(" AND ")
        ));
    }

    let mut clauses = Vec::new();
    for filter in filters {
        let reference = str_of(filter, "ref");
        let operator = str_of(filter, "operator");
        let (field, kind) = sources.field(reference)?;
        let values = if let Some(name) = parameter_of(filter) {
            let Some(raw) = given(&name) else { continue };
            let parameter_type = declared
                .iter()
                .find(|(item, _, _)| *item == name)
                .map(|(_, kind, _)| kind.as_str())
                .ok_or_else(|| invalid(format!("Unknown view parameter '{name}'")))?;
            if operator == "in" {
                raw.split(',')
                    .map(|entry| convert_parameter(parameter_type, entry.trim()))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                vec![convert_parameter(parameter_type, raw)?]
            }
        } else {
            match filter.get("value").unwrap_or(&Value::Null) {
                Value::Array(items) => items.iter().filter_map(literal).collect(),
                other => literal(other).into_iter().collect(),
            }
        };
        clauses.push(condition(
            &field,
            operator,
            values,
            kind == "boolean",
            sources.nullable_boolean(reference),
            &mut params,
        )?);
    }
    for (alias, table) in &sources.items {
        if let Some(clause) = scope_condition(db, policy, table, alias, &mut params)? {
            clauses.push(clause);
        }
    }
    if !clauses.is_empty() {
        body.push_str(&format!(" WHERE {}", clauses.join(" AND ")));
    }
    let group = view
        .group_by
        .iter()
        .flatten()
        .map(|reference| Ok(sources.field(reference)?.0))
        .collect::<Result<Vec<_>, DataError>>()?;
    if !group.is_empty() {
        body.push_str(&format!(" GROUP BY {}", group.join(", ")));
    }
    let mut order = Vec::new();
    for item in view.order_by.iter().flatten() {
        let name = str_of(item, "column");
        let index = columns
            .iter()
            .position(|column| column.name == name)
            .ok_or_else(|| invalid(format!("Unknown sort column '{name}'")))?;
        let target = match &select[index] {
            (sql, Total::Sum) => format!("SUM({sql})"),
            (sql, Total::Average) => format!("AVG({sql})"),
            _ => (index + 1).to_string(),
        };
        let direction = if str_of(item, "direction").eq_ignore_ascii_case("desc") {
            "DESC"
        } else {
            "ASC"
        };
        order.push(format!("{target} {direction}"));
    }
    let order = if order.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {}", order.join(", "))
    };
    Ok(Compiled {
        columns,
        tables,
        select,
        body,
        order,
        params,
    })
}

/// Interrupts the connection when a query outlives its time.
pub(crate) struct Deadline {
    done: Option<mpsc::Sender<()>>,
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl Deadline {
    pub(crate) fn start(db: &Connection, limit: Duration) -> Self {
        let interrupt = db.get_interrupt_handle();
        let (done, finished) = mpsc::channel();
        let watcher = std::thread::spawn(move || {
            if finished.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
                interrupt.interrupt();
            }
        });
        Self {
            done: Some(done),
            watcher: Some(watcher),
        }
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        drop(self.done.take());
        // Joined, so a late interrupt cannot reach the next statement.
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}

fn query_failed(error: rusqlite::Error) -> DataError {
    if error.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) {
        invalid("The query took too long. Narrow it with a parameter or a filter")
    } else if error.to_string().contains("too big") {
        too_large()
    } else {
        DataError::Internal
    }
}

fn too_large() -> DataError {
    invalid("The result is too large. Ask for fewer rows")
}

fn total_of(list: Option<String>, total: Total) -> Result<Datum, DataError> {
    let Some(list) = list else {
        return Ok(Datum::Null);
    };
    let out_of_range = || invalid("A total is out of range");
    let mut sum = Decimal::ZERO;
    let mut count = 0i128;
    for part in list.split(',') {
        let value: f64;
        let exact = if part.contains(['.', 'e', 'E']) {
            value = part.parse().map_err(|_| out_of_range())?;
            Decimal::from_f64(value)
        } else {
            Decimal::parse(part)
        }
        .ok_or_else(out_of_range)?;
        sum = sum.checked_add(exact).ok_or_else(out_of_range)?;
        count += 1;
    }
    if total == Total::Average {
        sum = sum.divide(count).ok_or_else(out_of_range)?;
    }
    Ok(Datum::Exact(sum))
}

impl Compiled {
    /// Runs the query. `limit` rows from `offset`.
    pub fn rows(
        &self,
        db: &Connection,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Vec<Datum>>, DataError> {
        let select = self
            .select
            .iter()
            .map(|(sql, total)| match total {
                Total::None => sql.clone(),
                // The summed values as text; they are added exactly outside SQL.
                _ => format!(
                    "group_concat(CASE typeof({sql}) WHEN 'integer' THEN CAST({sql} AS TEXT) \
                     WHEN 'real' THEN printf('%!.17g', {sql}) END)"
                ),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT {select}{}{} LIMIT ? OFFSET ?",
            self.body, self.order
        );
        let mut params = self.params.clone();
        params.push(Sql::Integer(limit.max(0)));
        params.push(Sql::Integer(offset.max(0)));
        let _deadline = Deadline::start(db, QUERY_TIME);
        let mut statement = db.prepare(&sql).map_err(query_failed)?;
        let mut rows = statement
            .query(params_from_iter(params))
            .map_err(query_failed)?;
        let mut out = Vec::new();
        let mut bytes = 0;
        while let Some(row) = rows.next().map_err(query_failed)? {
            let mut values = Vec::with_capacity(self.select.len());
            for (index, (_, total)) in self.select.iter().enumerate() {
                let value = if *total == Total::None {
                    datum(row.get_ref(index).map_err(query_failed)?)
                } else {
                    let list = row.get(index).map_err(query_failed)?;
                    total_of(list, *total)?
                };
                bytes += value.size();
                values.push(value);
            }
            if bytes > MAX_RESULT_BYTES {
                return Err(too_large());
            }
            out.push(values);
        }
        Ok(out)
    }

    /// True when more than `cap` rows match. Reads no row and sorts nothing.
    pub fn exists_beyond(&self, db: &Connection, cap: i64) -> Result<bool, DataError> {
        let select = self
            .select
            .iter()
            .map(|(sql, total)| match total {
                Total::None => sql.clone(),
                Total::Sum => format!("SUM({sql})"),
                Total::Average => format!("AVG({sql})"),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT 1 FROM (SELECT {select}{}) LIMIT 1 OFFSET ?",
            self.body
        );
        let mut params = self.params.clone();
        params.push(Sql::Integer(cap.max(0)));
        let _deadline = Deadline::start(db, QUERY_TIME);
        let mut statement = db.prepare(&sql).map_err(query_failed)?;
        statement
            .exists(params_from_iter(params))
            .map_err(query_failed)
    }
}

fn datum(value: ValueRef<'_>) -> Datum {
    match value {
        ValueRef::Null | ValueRef::Blob(_) => Datum::Null,
        ValueRef::Integer(value) => Datum::Int(value),
        ValueRef::Real(value) => Datum::Real(value),
        ValueRef::Text(value) => Datum::Text(String::from_utf8_lossy(value).into_owned()),
    }
}

/// The fields of a row a report may print: id, system fields and every field
/// that is not encrypted.
pub fn readable_fields(table: &TableMeta) -> Vec<String> {
    ["id", "createdAt", "createdBy", "modifiedAt", "modifiedBy"]
        .into_iter()
        .map(str::to_string)
        .chain(
            table
                .fields
                .iter()
                .filter(|field| !field.is_encrypted())
                .map(|field| field.name.clone()),
        )
        .collect()
}

/// A filter of a row read. `field` comes from the request or the metadata and is
/// validated here.
pub struct RowFilter {
    pub field: String,
    pub operator: &'static str,
    pub values: Vec<Value>,
}

/// `WHERE` of a row read: the request filters, then the caller's row scope.
fn row_clauses(
    db: &Connection,
    policy: &DataPolicy<'_>,
    meta: &TableMeta,
    filters: &[RowFilter],
    params: &mut Vec<Sql>,
) -> Result<String, DataError> {
    let alias = quote(&meta.name)?;
    let mut clauses = Vec::new();
    for filter in filters {
        let kind = field_type(meta, &filter.field)?.to_string();
        let column = format!("{alias}.{}", quote(&storage_field(&filter.field))?);
        let values = filter
            .values
            .iter()
            .map(|value| match value {
                Value::String(raw) => match kind.as_str() {
                    "int" | "enum" | "reference" => convert_parameter("int", raw),
                    "real" => convert_parameter("real", raw),
                    "boolean" => convert_parameter("boolean", raw),
                    _ => Ok(Sql::Text(raw.clone())),
                },
                other => literal(other).ok_or_else(|| invalid("Invalid filter value")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        clauses.push(condition(
            &column,
            filter.operator,
            values,
            kind == "boolean",
            false,
            params,
        )?);
    }
    if let Some(clause) = scope_condition(db, policy, meta, &meta.name, params)? {
        clauses.push(clause);
    }
    Ok(if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    })
}

/// True when more than `cap` rows of the table match. Reads no row.
pub fn rows_beyond(
    db: &Connection,
    registry: &Registry,
    policy: &DataPolicy<'_>,
    table: &str,
    filters: &[RowFilter],
    cap: i64,
) -> Result<bool, DataError> {
    let meta = check_read(db, registry, policy, table)?;
    let mut params = Vec::new();
    let clauses = row_clauses(db, policy, meta, filters, &mut params)?;
    let sql = format!(
        "SELECT 1 FROM {}{clauses} LIMIT 1 OFFSET ?",
        quote(&meta.name)?
    );
    params.push(Sql::Integer(cap.max(0)));
    let _deadline = Deadline::start(db, QUERY_TIME);
    let mut statement = db.prepare(&sql).map_err(query_failed)?;
    statement
        .exists(params_from_iter(params))
        .map_err(query_failed)
}

/// Rows of one table under the caller's Read right and row scope, for reports.
pub fn read_rows(
    db: &Connection,
    registry: &Registry,
    policy: &DataPolicy<'_>,
    table: &str,
    filters: &[RowFilter],
    sort: Option<&str>,
    limit: i64,
) -> Result<Vec<HashMap<String, Value>>, DataError> {
    let meta = check_read(db, registry, policy, table)?;
    let names = readable_fields(meta);
    let select = names
        .iter()
        .map(|name| quote(name))
        .collect::<Result<Vec<_>, _>>()?
        .join(", ");
    let mut params = Vec::new();
    let clauses = row_clauses(db, policy, meta, filters, &mut params)?;
    let mut sql = format!("SELECT {select} FROM {}{clauses}", quote(&meta.name)?);
    let (field, direction) = sort
        .filter(|value| !value.is_empty())
        .map(|value| value.split_once(':').unwrap_or((value, "asc")))
        .unwrap_or(("id", "asc"));
    field_type(meta, field)?;
    let direction = if direction.eq_ignore_ascii_case("desc") {
        "DESC"
    } else {
        "ASC"
    };
    sql.push_str(&format!(
        " ORDER BY {} {direction}, \"id\" ASC LIMIT ?",
        quote(&storage_field(field))?
    ));
    params.push(Sql::Integer(limit.max(0)));
    let _deadline = Deadline::start(db, QUERY_TIME);
    let mut statement = db.prepare(&sql).map_err(query_failed)?;
    let mut rows = statement
        .query(params_from_iter(params))
        .map_err(query_failed)?;
    let mut out = Vec::new();
    let mut bytes = 0;
    while let Some(row) = rows.next().map_err(query_failed)? {
        let mut record = HashMap::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            let value = datum(row.get_ref(index).map_err(query_failed)?);
            bytes += value.size();
            let value = match value {
                Datum::Null | Datum::Exact(_) => Value::Null,
                Datum::Int(number) => json!(number),
                Datum::Real(number) => json!(number),
                Datum::Text(text) => Value::String(text),
            };
            record.insert(name.clone(), value);
        }
        if bytes > MAX_RESULT_BYTES {
            return Err(too_large());
        }
        out.push(record);
    }
    Ok(out)
}

/// A read of one table that selects `fields`, `id` and `sys_version` and no other column.
pub struct Projection<'a> {
    pub fields: &'a [String],
    pub filters: &'a [RowFilter],
    /// Text to find in any of these fields.
    pub search: Option<(&'a [String], &'a str)>,
    /// Field and descending.
    pub sort: Option<(&'a str, bool)>,
    pub limit: i64,
    pub offset: i64,
}

/// The rows of one page and the number that match, under the caller's Read right and row
/// scope. Encrypted fields are refused. The caller writes the audit rows.
pub fn project_rows(
    db: &Connection,
    registry: &Registry,
    policy: &DataPolicy<'_>,
    crypto: &FieldEncryption,
    table: &str,
    query: &Projection<'_>,
) -> Result<(Vec<Record>, i64), DataError> {
    let meta = check_read(db, registry, policy, table)?;
    let mut projected = meta.clone();
    projected
        .fields
        .retain(|field| query.fields.contains(&field.name) && !field.is_encrypted());
    let mut params = Vec::new();
    let mut clauses = row_clauses(db, policy, meta, query.filters, &mut params)?;
    if let Some((fields, text)) = query.search {
        let mut matches = Vec::new();
        for field in fields {
            field_type(meta, field)?;
            matches.push(format!(
                "CAST({} AS TEXT) LIKE ? ESCAPE '\\'",
                quote(&storage_field(field))?
            ));
            params.push(like_pattern(&Sql::Text(text.to_string())));
        }
        if matches.is_empty() {
            return Err(invalid("No field to search"));
        }
        let joiner = if clauses.is_empty() {
            " WHERE "
        } else {
            " AND "
        };
        clauses.push_str(&format!("{joiner}({})", matches.join(" OR ")));
    }
    let ident = quote(&meta.name)?;
    let _deadline = Deadline::start(db, QUERY_TIME);
    let total: i64 = db
        .query_row(
            &format!("SELECT count(*) FROM {ident}{clauses}"),
            params_from_iter(params.clone()),
            |row| row.get(0),
        )
        .map_err(query_failed)?;
    let mut select = vec![quote("id")?, quote(ROW_VERSION)?];
    for field in &projected.fields {
        select.push(quote(&field.name)?);
    }
    let order = match query.sort {
        Some((field, descending)) => {
            field_type(meta, field)?;
            let direction = if descending { "DESC" } else { "ASC" };
            format!("{} {direction}, \"id\" ASC", quote(&storage_field(field))?)
        }
        None => "\"id\" ASC".into(),
    };
    let sql = format!(
        "SELECT {} FROM {ident}{clauses} ORDER BY {order} LIMIT ? OFFSET ?",
        select.join(", ")
    );
    params.push(Sql::Integer(query.limit.max(0)));
    params.push(Sql::Integer(query.offset.max(0)));
    let mut statement = db.prepare(&sql).map_err(query_failed)?;
    let mut rows = statement
        .query(params_from_iter(params))
        .map_err(query_failed)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(query_failed)? {
        let mut record = hydrate_row(&projected, row, crypto)?;
        for name in ["createdAt", "createdBy", "modifiedAt", "modifiedBy"] {
            record.remove(name);
        }
        out.push(record);
    }
    Ok((out, total))
}
