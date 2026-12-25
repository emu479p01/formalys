//! The six data tools. A tool reaches only tables and fields in [`Access`], and reads only
//! their columns, so nothing closed can be seen, searched, sorted, counted or named.
use super::{
    policy::{self, Access, TableAccess, not_available},
    proposals,
};
use crate::{
    access::{self, ActorVia, PolicyGrants},
    auth,
    data::{
        DataError, DataPolicy, FieldEncryption, Record, open_crypto,
        view::{self, Deadline, Projection, RowFilter},
    },
    http::{
        error::{ApiError, ApiResult},
        routes::data::map_error,
        state::AppState,
    },
    meta::{FieldMeta, Registry, TableMeta, ViewMeta},
};
use axum::http::StatusCode;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

/// Largest result of one call. The command-line connector cuts anything from 40 KB.
const MAX_BYTES: usize = 39 * 1024;
/// Longest text of one value.
pub(crate) const MAX_TEXT: usize = 2_000;
const CALL_TIME: Duration = Duration::from_secs(5);
const MAX_GROUPS: usize = 100;
const MAX_IN_VALUES: usize = 100;
const MAX_QUERY_TEXT: usize = 1_000;

/// Who a tool runs for. The account, Open, the app's switch and the rights are read again on
/// every call.
#[derive(Debug, Clone)]
pub struct Caller {
    pub account_id: i64,
    pub email: String,
    pub owner: bool,
    pub app: String,
    pub conversation: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Describe,
    Search,
    Get,
    Summarize,
    ProposeCreate,
    ProposeUpdate,
}

impl Tool {
    const ALL: [Self; 6] = [
        Self::Describe,
        Self::Search,
        Self::Get,
        Self::Summarize,
        Self::ProposeCreate,
        Self::ProposeUpdate,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Describe => "describe_data",
            Self::Search => "search_records",
            Self::Get => "get_record",
            Self::Summarize => "summarize_records",
            Self::ProposeCreate => "propose_record_create",
            Self::ProposeUpdate => "propose_record_update",
        }
    }

    fn proposes(self) -> bool {
        matches!(self, Self::ProposeCreate | Self::ProposeUpdate)
    }

    fn definition(self) -> Value {
        let table = json!({"type":"string","description":"Table name from describe_data"});
        let id = json!({"type":"integer","minimum":1});
        let filters = json!({
            "type":"array", "maxItems":20,
            "items":{"type":"object","properties":{
                "field":{"type":"string"},
                "op":{"type":"string","enum":["eq","ne","gt","gte","lt","lte","contains","in"]},
                "value":{"description":"A value of the field's type; an array for in"},
            },"required":["field","op","value"],"additionalProperties":false},
        });
        let values = json!({"type":"object","description":"Field name to new value"});
        let (description, properties, required) = match self {
            Self::Describe => (
                "List the tables and fields you may use, with types and allowed operations",
                json!({"table":table}),
                vec![],
            ),
            Self::Search => (
                "Find records. Returns at most 50 rows, the total that match and truncated",
                json!({
                    "table":table,
                    "search":{"type":"string","description":"Text to find in text fields"},
                    "filters":filters,
                    "sort":{"type":"object","properties":{
                        "field":{"type":"string"},"dir":{"type":"string","enum":["asc","desc"]},
                    },"required":["field"],"additionalProperties":false},
                    "limit":{"type":"integer","minimum":1,"maximum":50,"default":20},
                    "offset":{"type":"integer","minimum":0},
                }),
                vec!["table"],
            ),
            Self::Get => (
                "Read one record. Its sys_version is needed to propose a change",
                json!({"table":table,"id":id}),
                vec!["table", "id"],
            ),
            Self::Summarize => (
                "Count, sum, average, minimum and maximum, optionally grouped by one field",
                json!({
                    "table":table,
                    "measures":{"type":"array","minItems":1,"maxItems":5,"items":{
                        "type":"object","properties":{
                            "fn":{"type":"string","enum":["count","sum","avg","min","max"]},
                            "field":{"type":"string"},
                        },"required":["fn"],"additionalProperties":false,
                    }},
                    "groupBy":{"type":"string"},
                    "filters":filters,
                }),
                vec!["table", "measures"],
            ),
            Self::ProposeCreate => (
                "Propose one new record. Nothing is saved until the person confirms it",
                json!({"table":table,"values":values}),
                vec!["table", "values"],
            ),
            Self::ProposeUpdate => (
                "Propose changes to one record. Nothing is saved until the person confirms it",
                json!({"table":table,"id":id,"sysVersion":{"type":"integer"},"values":values}),
                vec!["table", "id", "sysVersion", "values"],
            ),
        };
        json!({
            "name":self.name(), "description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint":!self.proposes(), "openWorldHint":false},
        })
    }
}

/// The name of a data tool, when `name` is one.
pub(crate) fn known(name: &str) -> Option<&'static str> {
    Tool::ALL
        .into_iter()
        .map(Tool::name)
        .find(|tool| *tool == name)
}

/// The tool list, shaped as the design tools' list.
pub fn definitions() -> Value {
    json!({"tools":Tool::ALL.into_iter().map(Tool::definition).collect::<Vec<_>>()})
}

/// Runs one tool and audits it. Runs in the caller's transaction, or in its own when none is
/// open. A refusal leaves its audit row, so commit unless the error is a server error.
pub fn call(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    name: &str,
    args: Value,
) -> ApiResult<(StatusCode, Value)> {
    let tool = Tool::ALL
        .into_iter()
        .find(|tool| tool.name() == name)
        .ok_or_else(|| ApiError::invalid("unknown_tool", "Unknown tool"))?;
    if !db.is_autocommit() {
        return run(state, db, caller, tool, args);
    }
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    let result = run(state, &tx, caller, tool, args);
    if !matches!(&result, Err(error) if error.status.is_server_error()) {
        tx.commit()?;
    }
    result
}

fn run(
    state: &AppState,
    db: &Connection,
    caller: &Caller,
    tool: Tool,
    args: Value,
) -> ApiResult<(StatusCode, Value)> {
    let registry = crate::data::live_registry(&state.instance.state_dir, db)
        .map_err(|_| ApiError::internal())?;
    let crypto = open_crypto(&state.instance.state_dir, db).map_err(failure)?;
    let owner = caller.owner && auth::store::is_owner(db, caller.account_id)?;
    // Only a table this person may use is ever named in the audit.
    let mut named = None;
    // One limit for the whole call: a running statement is interrupted, and the time is
    // checked between steps. It ends before the audit is written.
    let end = Instant::now() + CALL_TIME;
    let limit = Deadline::start(db, CALL_TIME);
    let result = (|| {
        let access = Access::load(db, &registry, caller.account_id, owner, &caller.app)?;
        named = args["table"]
            .as_str()
            .filter(|table| access.tables.contains_key(*table))
            .map(str::to_string);
        let grants = PolicyGrants {
            registry: &registry,
        };
        let scope = Scope {
            db,
            registry: &registry,
            crypto: &crypto,
            policy: policy::data_policy(
                state.instance.environment,
                caller.account_id,
                &caller.email,
                owner,
                &grants,
            ),
            access: &access,
            deadline: Some(end),
        };
        let args = Args::new(tool, &args)?;
        let value = match tool {
            Tool::Describe => scope.describe(&args)?,
            Tool::Search => scope.search(&args)?,
            Tool::Get => scope.get(&args)?,
            Tool::Summarize => scope.summarize(&args)?,
            Tool::ProposeCreate | Tool::ProposeUpdate => {
                let values = args.0["values"]
                    .as_object()
                    .ok_or_else(|| arguments("Provide values as an object"))?;
                let target = match tool {
                    Tool::ProposeUpdate => Some((
                        args.positive("id")?,
                        args.0["sysVersion"]
                            .as_i64()
                            .ok_or_else(|| arguments("Provide the record's sys_version"))?,
                    )),
                    _ => None,
                };
                let value =
                    proposals::propose(&scope, caller.conversation, args.table()?, target, values)?;
                return Ok((StatusCode::CREATED, value));
            }
        };
        // Nothing larger leaves, whatever its shape.
        let value = if size(&value) > MAX_BYTES {
            json!({"truncated":true,
                   "message":"The result is too large to show. Ask for fewer fields or rows"})
        } else {
            value
        };
        scope.in_time()?;
        Ok((StatusCode::OK, value))
    })();
    drop(limit);
    let outcome = match &result {
        Ok(_) => "success",
        Err(ApiError { status, .. }) if status.is_server_error() => return result,
        Err(ApiError {
            status: StatusCode::NOT_FOUND | StatusCode::FORBIDDEN,
            ..
        }) => "denied",
        Err(_) => "failed",
    };
    let mut operation = if tool.proposes() {
        "ai.record.propose".to_string()
    } else {
        format!("ai.tool.{}", tool.name())
    };
    if let Some(table) = &named {
        operation = format!("{operation}:{table}");
    }
    // A refused app name is the caller's text, so it is left out.
    let app = registry
        .app(&caller.app)
        .map_or("", |app| app.name.as_str());
    access::record_audit(
        db,
        Some(caller.account_id),
        ActorVia::Ai,
        app,
        &operation,
        outcome,
    )?;
    result
}

fn arguments(message: impl Into<String>) -> ApiError {
    ApiError::invalid("arguments", message)
}

/// Engine refusals as the routes answer them, except that missing and refused are one answer.
pub(crate) fn failure(error: DataError) -> ApiError {
    match error {
        DataError::Forbidden | DataError::NotFound => not_available(),
        other => map_error(other),
    }
}

struct Args<'a>(&'a Value);

impl<'a> Args<'a> {
    fn new(tool: Tool, args: &'a Value) -> ApiResult<Self> {
        let definition = tool.definition();
        let object = args
            .as_object()
            .ok_or_else(|| arguments("Provide an object"))?;
        if object
            .keys()
            .any(|key| definition["inputSchema"]["properties"].get(key).is_none())
        {
            return Err(arguments("Unknown argument"));
        }
        Ok(Self(args))
    }

    fn table(&self) -> ApiResult<&'a str> {
        self.0["table"]
            .as_str()
            .ok_or_else(|| arguments("Provide a table name"))
    }

    fn positive(&self, key: &str) -> ApiResult<i64> {
        self.0[key]
            .as_i64()
            .filter(|value| *value > 0)
            .ok_or_else(|| arguments(format!("Provide a positive {key}")))
    }

    fn whole(&self, key: &str, fallback: i64, max: i64) -> ApiResult<i64> {
        match &self.0[key] {
            Value::Null => Ok(fallback),
            value => value
                .as_i64()
                .filter(|value| *value >= 0)
                .map(|value| value.min(max))
                .ok_or_else(|| arguments(format!("{key} must be a whole number"))),
        }
    }
}

/// One person's assistant in one transaction.
pub(crate) struct Scope<'a> {
    pub db: &'a Connection,
    pub registry: &'a Registry,
    pub crypto: &'a FieldEncryption,
    pub policy: DataPolicy<'a>,
    pub access: &'a Access,
    /// When a tool call must have ended. Unset for the confirmation card and save.
    pub deadline: Option<Instant>,
}

impl<'a> Scope<'a> {
    pub fn table(&self, name: &str) -> ApiResult<(&'a TableMeta, &'a TableAccess)> {
        let access = self.access.table(name)?;
        let meta =
            policy::owned_table(self.registry, &self.access.app, name).ok_or_else(not_available)?;
        Ok((meta, access))
    }

    pub fn in_time(&self) -> ApiResult<()> {
        if self.deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(arguments("The call took too long. Narrow it with a filter"));
        }
        Ok(())
    }

    fn rows(&self, table: &str, query: &Projection<'_>) -> ApiResult<(Vec<Record>, i64)> {
        self.in_time()?;
        view::project_rows(
            self.db,
            self.registry,
            &self.policy,
            self.crypto,
            table,
            query,
        )
        .map_err(failure)
    }

    /// The open fields of one record the person may see.
    pub fn record(&self, table: &str, id: i64) -> ApiResult<Option<Record>> {
        let (_, access) = self.table(table)?;
        let filters = [RowFilter {
            field: "id".into(),
            operator: "eq",
            values: vec![json!(id)],
        }];
        let (rows, _) = self.rows(
            table,
            &Projection {
                fields: &access.fields,
                filters: &filters,
                search: None,
                sort: None,
                limit: 1,
                offset: 0,
            },
        )?;
        Ok(rows.into_iter().next())
    }

    /// Display texts of referenced records, only where the target table and its title field
    /// are open.
    pub fn displays(
        &self,
        field: &FieldMeta,
        ids: &BTreeSet<i64>,
    ) -> ApiResult<HashMap<i64, String>> {
        let mut out = HashMap::new();
        let Some(reference) = &field.reference else {
            return Ok(out);
        };
        let Some((meta, access)) = self.table(&reference.table).ok() else {
            return Ok(out);
        };
        let Some(title) = meta.title_field.as_ref().filter(|name| access.open(name)) else {
            return Ok(out);
        };
        if ids.is_empty() {
            return Ok(out);
        }
        let filters = [RowFilter {
            field: "id".into(),
            operator: "in",
            values: ids.iter().map(|id| json!(id)).collect(),
        }];
        let fields = [title.clone()];
        let (rows, _) = self.rows(
            &reference.table,
            &Projection {
                fields: &fields,
                filters: &filters,
                search: None,
                sort: None,
                limit: ids.len() as i64,
                offset: 0,
            },
        )?;
        for row in rows {
            let text = match row.get(title) {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Null) | None => continue,
                Some(other) => other.to_string(),
            };
            if let Some(id) = row.get("id").and_then(Value::as_i64) {
                out.insert(id, cut(&text, MAX_TEXT));
            }
        }
        Ok(out)
    }

    /// Adds reference texts to the `key` entry of each row, which holds `field`.
    fn resolve(&self, rows: &mut [Record], key: &str, field: &FieldMeta) -> ApiResult<()> {
        if field.field_type != "reference" {
            return Ok(());
        }
        let ids = rows
            .iter()
            .filter_map(|row| row.get(key).and_then(Value::as_i64))
            .collect();
        let displays = self.displays(field, &ids)?;
        for row in rows {
            let Some(value) = row.get_mut(key) else {
                continue;
            };
            if let Some((id, text)) = value.as_i64().and_then(|id| Some((id, displays.get(&id)?))) {
                *value = json!({"id":id,"display":text});
            }
        }
        Ok(())
    }

    /// Adds the reference texts of the open fields to each row.
    pub fn references(&self, table: &str, rows: &mut [Record]) -> ApiResult<()> {
        let (meta, access) = self.table(table)?;
        for field in meta.fields.iter().filter(|field| access.open(&field.name)) {
            self.resolve(rows, &field.name, field)?;
        }
        Ok(())
    }

    /// Records as the AI sees them: reference texts, long values cut.
    pub fn present(&self, table: &str, rows: &mut [Record]) -> ApiResult<()> {
        self.references(table, rows)?;
        for row in rows {
            cut_texts(row, MAX_TEXT);
        }
        Ok(())
    }

    fn describe(&self, args: &Args<'_>) -> ApiResult<Value> {
        let only = match &args.0["table"] {
            Value::Null => None,
            _ => {
                let name = args.table()?;
                self.table(name)?;
                Some(name)
            }
        };
        let mut tables = Vec::new();
        for name in self.access.tables.keys() {
            self.in_time()?;
            if only.is_some_and(|only| only != name) {
                continue;
            }
            let (meta, access) = self.table(name)?;
            let mut operations = vec!["read"];
            if access.create {
                operations.push("create");
            }
            if access.edit {
                operations.push("edit");
            }
            let fields = meta
                .fields
                .iter()
                .filter(|field| access.open(&field.name))
                .map(|field| self.describe_field(field))
                .collect::<Vec<_>>();
            tables.push(json!({
                "name":name,
                "label":meta.label.as_ref().unwrap_or(name),
                "operations":operations,
                "fields":fields,
            }));
        }
        let (tables, truncated) = fit(tables, |tables| json!({"tables":tables}));
        Ok(json!({"tables":tables,"truncated":truncated}))
    }

    fn describe_field(&self, field: &FieldMeta) -> Value {
        let mut out = json!({
            "name":field.name,
            "label":field.label.as_ref().unwrap_or(&field.name),
            "type":field.field_type,
            "required":field.mandatory == Some(true),
        });
        if field.field_type == "enum"
            && let Some(entry) = field
                .enum_name
                .as_ref()
                .and_then(|name| self.registry.enum_def(name))
        {
            out["values"] = entry
                .values
                .iter()
                .map(|item| {
                    json!({"value":item.value,"name":item.name,
                           "label":item.label.as_ref().unwrap_or(&item.name)})
                })
                .collect();
        }
        if let Some(reference) = &field.reference
            && self.access.tables.contains_key(&reference.table)
        {
            out["reference"] = json!(reference.table);
        }
        out
    }

    /// The type of a field the AI named, refused like any unknown name unless it is open.
    fn kind(&self, table: &str, name: &str) -> ApiResult<&'a str> {
        let (meta, access) = self.table(table)?;
        if !access.available(name) {
            return Err(not_available());
        }
        Ok(meta
            .fields
            .iter()
            .find(|field| field.name == name)
            .map_or("int", |field| field.field_type.as_str()))
    }

    fn filters(&self, table: &str, raw: &Value) -> ApiResult<Vec<RowFilter>> {
        let items = match raw {
            Value::Null => return Ok(Vec::new()),
            Value::Array(items) if items.len() <= 20 => items,
            _ => return Err(arguments("filters must be an array of at most 20")),
        };
        items
            .iter()
            .map(|item| {
                let name = item["field"]
                    .as_str()
                    .ok_or_else(|| arguments("A filter needs a field"))?;
                let kind = self.kind(table, name)?;
                let operator = ["eq", "ne", "gt", "gte", "lt", "lte", "contains", "in"]
                    .into_iter()
                    .find(|op| item["op"].as_str() == Some(op))
                    .ok_or_else(|| arguments("Unknown filter operator"))?;
                let text = matches!(kind, "string" | "date" | "datetime");
                if (operator == "contains" && !text)
                    || (kind == "boolean" && !matches!(operator, "eq" | "ne" | "in"))
                {
                    return Err(arguments(format!("{operator} does not apply to {name}")));
                }
                let values = match (&item["value"], operator) {
                    (Value::Array(values), "in")
                        if !values.is_empty() && values.len() <= MAX_IN_VALUES =>
                    {
                        values.iter().collect()
                    }
                    (_, "in") => return Err(arguments("in needs an array of at most 100")),
                    (value, _) => vec![value],
                };
                let values = values
                    .into_iter()
                    .map(|value| match value {
                        Value::Null if matches!(operator, "eq" | "ne") => Ok(Value::Null),
                        value => typed(kind, value)
                            .ok_or_else(|| arguments(format!("{name} expects {kind} values"))),
                    })
                    .collect::<ApiResult<_>>()?;
                Ok(RowFilter {
                    field: name.to_string(),
                    operator,
                    values,
                })
            })
            .collect()
    }

    fn search(&self, args: &Args<'_>) -> ApiResult<Value> {
        let table = args.table()?;
        let (meta, access) = self.table(table)?;
        let filters = self.filters(table, &args.0["filters"])?;
        let text = match &args.0["search"] {
            Value::Null => "",
            Value::String(text) if text.chars().count() <= MAX_QUERY_TEXT => text.trim(),
            _ => return Err(arguments("search must be a short text")),
        };
        let searched: Vec<String> = meta
            .fields
            .iter()
            .filter(|field| field.field_type == "string" && access.open(&field.name))
            .map(|field| field.name.clone())
            .collect();
        if !text.is_empty() && searched.is_empty() {
            return Err(arguments("This table has no text field to search"));
        }
        let sort = match &args.0["sort"] {
            Value::Null => None,
            sort => {
                let field = sort["field"]
                    .as_str()
                    .ok_or_else(|| arguments("sort needs a field"))?;
                self.kind(table, field)?;
                Some((field, sort["dir"].as_str() == Some("desc")))
            }
        };
        let (mut rows, total) = self.rows(
            table,
            &Projection {
                fields: &access.fields,
                filters: &filters,
                search: (!text.is_empty()).then_some((searched.as_slice(), text)),
                sort,
                limit: args.whole("limit", 20, 50)?.max(1),
                offset: args.whole("offset", 0, i64::MAX)?,
            },
        )?;
        self.present(table, &mut rows)?;
        let (records, truncated) = fit(
            rows.into_iter().map(Value::Object).collect(),
            |rows| json!({"records":rows,"total":total}),
        );
        Ok(json!({"records":records,"total":total,"truncated":truncated}))
    }

    fn get(&self, args: &Args<'_>) -> ApiResult<Value> {
        let table = args.table()?;
        self.table(table)?;
        let mut rows = vec![
            self.record(table, args.positive("id")?)?
                .ok_or_else(not_available)?,
        ];
        self.present(table, &mut rows)?;
        let mut record = rows.remove(0);
        // Many long texts: cut each further until the record fits.
        let mut limit = MAX_TEXT;
        while size(&record) > MAX_BYTES && limit > 16 {
            limit /= 2;
            cut_texts(&mut record, limit);
        }
        Ok(Value::Object(record))
    }

    fn summarize(&self, args: &Args<'_>) -> ApiResult<Value> {
        let table = args.table()?;
        let (meta, _) = self.table(table)?;
        let mut columns = Vec::new();
        let group = match &args.0["groupBy"] {
            Value::Null => None,
            value => {
                let name = value
                    .as_str()
                    .ok_or_else(|| arguments("groupBy is one field name"))?;
                self.kind(table, name)?;
                columns.push(
                    json!({"name":"group","expression":{"type":"field","ref":format!("t.{name}")}}),
                );
                Some(name)
            }
        };
        let measures = args.0["measures"]
            .as_array()
            .filter(|items| (1..=5).contains(&items.len()))
            .ok_or_else(|| arguments("Provide 1 to 5 measures"))?;
        for measure in measures {
            let function = ["count", "sum", "avg", "min", "max"]
                .into_iter()
                .find(|name| measure["fn"].as_str() == Some(name))
                .ok_or_else(|| arguments("Unknown measure"))?;
            let mut expression = json!({"type":"aggregate","fn":function});
            let key = match &measure["field"] {
                Value::Null if function == "count" => function.to_string(),
                value => {
                    let name = value
                        .as_str()
                        .ok_or_else(|| arguments(format!("{function} needs a field")))?;
                    let kind = self.kind(table, name)?;
                    let applies = match function {
                        "sum" | "avg" => matches!(kind, "int" | "real"),
                        "min" | "max" => matches!(kind, "int" | "real" | "date" | "datetime"),
                        _ => true,
                    };
                    if !applies {
                        return Err(arguments(format!("{function} does not apply to {name}")));
                    }
                    expression["ref"] = json!(format!("t.{name}"));
                    format!("{function}_{name}")
                }
            };
            if columns.iter().any(|column| column["name"] == key.as_str()) {
                return Err(arguments("A measure is repeated"));
            }
            columns.push(json!({"name":key,"expression":expression}));
        }
        let filters: Vec<Value> = self
            .filters(table, &args.0["filters"])?
            .into_iter()
            .map(|filter| {
                let mut values = filter.values;
                let value = if filter.operator == "in" {
                    Value::Array(values)
                } else {
                    values.pop().unwrap_or(Value::Null)
                };
                json!({"ref":format!("t.{}", filter.field),"operator":filter.operator,"value":value})
            })
            .collect();
        let definition: ViewMeta = serde_json::from_value(json!({
            "kind":"view",
            "name":"ai_summary",
            "source":{"table":table,"alias":"t"},
            "columns":columns,
            "filters":filters,
            "groupBy":group.map(|name| vec![format!("t.{name}")]),
            "orderBy":group.map(|_| vec![json!({"column":"group","direction":"asc"})]),
        }))
        .map_err(|_| ApiError::internal())?;
        let compiled = view::compile(
            self.db,
            self.registry,
            &self.policy,
            &definition,
            &HashMap::new(),
            false,
        )
        .map_err(failure)?;
        let found = compiled
            .rows(self.db, MAX_GROUPS as i64 + 1, 0)
            .map_err(failure)?;
        let more = found.len() > MAX_GROUPS;
        let mut rows = Vec::new();
        for row in found.into_iter().take(MAX_GROUPS) {
            let mut out = Map::new();
            for (column, value) in compiled.columns.iter().zip(row) {
                let value = serde_json::to_value(value).map_err(|_| ApiError::internal())?;
                out.insert(column.name.clone(), value);
            }
            rows.push(out);
        }
        if let Some(field) = meta
            .fields
            .iter()
            .find(|field| group == Some(field.name.as_str()))
        {
            self.resolve(&mut rows, "group", field)?;
        }
        for row in &mut rows {
            cut_texts(row, MAX_TEXT);
        }
        let (rows, truncated) = fit(
            rows.into_iter().map(Value::Object).collect(),
            |rows| json!({"rows":rows}),
        );
        Ok(json!({"rows":rows,"truncated":truncated || more}))
    }
}

/// A filter value of the field's type, or nothing.
fn typed(kind: &str, value: &Value) -> Option<Value> {
    match kind {
        "int" | "enum" | "reference" => value
            .as_i64()
            .or_else(|| value.as_str()?.parse().ok())
            .map(Value::from),
        "real" => value
            .as_f64()
            .or_else(|| value.as_str()?.parse().ok())
            .filter(|number: &f64| number.is_finite())
            .map(Value::from),
        "boolean" => value.as_bool().map(Value::from),
        _ => {
            let text = value
                .as_str()
                .filter(|text| text.chars().count() <= MAX_QUERY_TEXT)?;
            let stored = (kind == "datetime")
                .then(|| view::utc_datetime(text))
                .flatten();
            Some(Value::from(stored.unwrap_or_else(|| text.to_string())))
        }
    }
}

fn cut(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}… [cut]", &text[..end]),
        None => text.to_string(),
    }
}

/// Cuts every long text of a row, reference texts included.
pub(crate) fn cut_texts(row: &mut Record, limit: usize) {
    for value in row.values_mut() {
        match value {
            Value::String(text) if text.chars().count() > limit => *text = cut(text, limit),
            Value::Object(nested) => cut_texts(nested, limit),
            _ => {}
        }
    }
}

fn size(value: &impl serde::Serialize) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
}

/// Drops items from the end until the result built from them fits.
fn fit(mut items: Vec<Value>, result: impl Fn(&[Value]) -> Value) -> (Vec<Value>, bool) {
    // Room for the truncated flag added afterwards.
    let room = MAX_BYTES - 32;
    let mut used = size(&result(&[]));
    let keep = items
        .iter()
        .take_while(|item| {
            used += size(item) + 1;
            used <= room
        })
        .count();
    let truncated = keep < items.len();
    items.truncate(keep);
    (items, truncated)
}
