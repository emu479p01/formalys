//! A report as the PDF crate prints it: rows read under the caller's rights,
//! every value already formatted and every picture already loaded.
//!
//! Formalys additions to Emu's report artifact, both only in literal text
//! elements: `{page}` and `{pages}` in header and footer bands, and the totals
//! `{count}`, `{sum:field}` and `{sum:Table.field}`, optionally followed by
//! `:#,##0.00`.
use super::values::{Language, apply_format, number_text};
use super::{Audit, OutputError, ReadCtx};
use crate::data::decimal::Decimal;
use crate::data::view::{RowFilter, read_rows, rows_beyond};
use crate::data::{DataError, DataPolicy};
use crate::meta::{FieldMeta, LocaleResolver, ReportMeta, TableMeta, validate_report_layout};
use base64::Engine as _;
use formalys_report::{Images, Picture, Record, Report, Wrap, layout, render};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// Rows of the main table in one PDF (Emu's cap).
pub const ROW_CAP: i64 = 1_000;
/// Child rows of one line source in one PDF.
pub const LINE_CAP: i64 = 5_000;
pub const MAX_PAGES: usize = 500;
pub const MAX_PDF_BYTES: usize = 50 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_IMAGES_BYTES: u64 = 40 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 25_000_000;

type Row = HashMap<String, Value>;

pub enum Prepared {
    Preflight { truncated: bool },
    Document(Box<Document>),
}

/// Everything the PDF needs. No database is read after this.
pub struct Document {
    pub name: String,
    pub truncated: bool,
    pub warnings: usize,
    report: Report,
    records: Vec<Record>,
}

impl Document {
    /// Lays the report out and writes the PDF.
    pub fn render(&self) -> Result<Vec<u8>, DataError> {
        let failed = |error: formalys_report::Error| DataError::Invalid(error.to_string());
        let pages = layout(&self.report, &self.records, Wrap::Grapheme).map_err(failed)?;
        if pages.pages.len() > MAX_PAGES {
            return Err(DataError::Invalid(format!(
                "The report is longer than {MAX_PAGES} pages. Narrow it with a parameter"
            )));
        }
        let bytes = render(&pages).map_err(failed)?;
        if bytes.len() > MAX_PDF_BYTES {
            return Err(DataError::Invalid("The PDF is too large".into()));
        }
        Ok(bytes)
    }
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// The name of a parameter as the report page shows it.
fn parameter_label(
    ctx: &ReadCtx<'_>,
    report: &ReportMeta,
    table: &TableMeta,
    parameter: &Value,
) -> String {
    let stored = || {
        parameter
            .get("label")
            .and_then(Value::as_str)
            .filter(|label| !label.is_empty())
            .map(str::to_string)
    };
    let own = LocaleResolver::new(&ctx.registry).report_parameter(
        &report.name,
        report.app.as_deref(),
        parameter,
        &ctx.locale,
    );
    if let Some(label) = own.or_else(stored) {
        return label;
    }
    let field = str_of(parameter, "field");
    let label = ctx
        .translate(
            &format!("table.{}.field.{field}.label", table.name),
            table.app.as_deref(),
        )
        .or_else(|| field_of(table, field).and_then(|item| item.label.clone()))
        .unwrap_or_else(|| field.to_string());
    match str_of(parameter, "operator") {
        operator @ ("from" | "to") => Language::of(&ctx.locale)
            .word(operator)
            .replace("{label}", &label),
        _ => label,
    }
}

/// Declared `param.<field>.<operator>` values as filters.
fn filters(
    ctx: &ReadCtx<'_>,
    report: &ReportMeta,
    table: &TableMeta,
    request: &HashMap<String, String>,
) -> Result<Vec<RowFilter>, OutputError> {
    let declared: BTreeMap<String, &Value> = report
        .parameters
        .iter()
        .flatten()
        .map(|item| {
            let operator = item.get("operator").and_then(Value::as_str).unwrap_or("eq");
            (format!("param.{}.{operator}", str_of(item, "field")), item)
        })
        .collect();
    for key in request.keys() {
        if key.starts_with("param.") && !declared.contains_key(key) {
            return Err(
                DataError::BadRequest(format!("Report parameter '{key}' is not declared")).into(),
            );
        }
    }
    let mut out = Vec::new();
    for (key, parameter) in declared {
        let value = request.get(&key).filter(|value| !value.is_empty());
        let field = str_of(parameter, "field").to_string();
        if parameter.get("required").and_then(Value::as_bool) == Some(true) && value.is_none() {
            let label = parameter_label(ctx, report, table, parameter);
            return Err(
                DataError::BadRequest(format!("Report parameter '{label}' is required")).into(),
            );
        }
        if let Some(value) = value {
            let operator = match str_of(parameter, "operator") {
                "from" => "gte",
                "to" => "lte",
                _ => "eq",
            };
            out.push(RowFilter {
                field,
                operator,
                values: vec![Value::String(value.clone())],
            });
        }
    }
    Ok(out)
}

fn field_of<'a>(table: &'a TableMeta, name: &str) -> Option<&'a FieldMeta> {
    table.fields.iter().find(|field| field.name == name)
}

/// The rows a reference field points at, as display text by id. A target the
/// caller may not read stays a number: it shows nothing the row does not.
fn displays(
    ctx: &ReadCtx<'_>,
    policy: &DataPolicy<'_>,
    field: &FieldMeta,
    rows: &[&Row],
    audit: &mut Audit,
) -> Result<HashMap<i64, String>, DataError> {
    let Some(reference) = &field.reference else {
        return Ok(HashMap::new());
    };
    let ids: HashSet<i64> = rows
        .iter()
        .filter_map(|row| row.get(&field.name).and_then(Value::as_i64))
        .collect();
    let target = ctx.registry.table(&reference.table);
    let Some(target) = target.filter(|_| !ids.is_empty()) else {
        return Ok(HashMap::new());
    };
    let shown: Vec<String> = reference.display_fields.clone().unwrap_or_else(|| {
        vec![
            reference
                .display_field
                .clone()
                .or_else(|| target.title_field.clone())
                .unwrap_or_else(|| "id".into()),
        ]
    });
    let filter = RowFilter {
        field: "id".into(),
        operator: "in",
        values: ids.iter().map(|id| json!(id)).collect(),
    };
    let found = read_rows(
        ctx.db,
        &ctx.registry,
        policy,
        &target.name,
        &[filter],
        None,
        ids.len() as i64,
    );
    let found = match found {
        Ok(found) => found,
        Err(DataError::Forbidden) => return Ok(HashMap::new()),
        Err(error) => return Err(error),
    };
    if ctx.owner {
        let app = target.app.as_deref().unwrap_or("");
        audit.success(app, format!("data.read:{}", target.name));
    }
    Ok(found
        .iter()
        .filter_map(|row| {
            let id = row.get("id").and_then(Value::as_i64)?;
            let text = shown
                .iter()
                .map(|name| match row.get(name) {
                    Some(Value::String(text)) => text.clone(),
                    Some(value) => number_text(value).unwrap_or_default(),
                    None => String::new(),
                })
                .collect::<Vec<_>>()
                .join(" | ");
            Some((id, text))
        })
        .collect())
}

/// One table of the report with what is needed to print its values.
struct Source<'a> {
    table: &'a TableMeta,
    references: HashMap<String, HashMap<i64, String>>,
    /// Value keys asked for by the bands: key, field, format.
    wanted: BTreeMap<String, (String, Option<String>)>,
}

impl Source<'_> {
    /// Registers a field with its format and returns the key that holds it.
    fn want(&mut self, field: &str, format: Option<&str>) -> String {
        let key = match format {
            Some(format) => format!("{field}\u{1}{format}"),
            None => field.to_string(),
        };
        self.wanted
            .insert(key.clone(), (field.to_string(), format.map(str::to_string)));
        key
    }

    fn text(
        &self,
        ctx: &ReadCtx<'_>,
        language: Language,
        row: &Row,
        name: &str,
        format: Option<&str>,
    ) -> String {
        let value = match row.get(name) {
            Some(Value::Null) | None => return String::new(),
            Some(value) => value,
        };
        if let Some(text) = format.and_then(|format| apply_format(value, format)) {
            return text;
        }
        let raw = || match value {
            Value::String(text) => text.clone(),
            other => number_text(other).unwrap_or_else(|| other.to_string()),
        };
        let Some(field) = field_of(self.table, name) else {
            return match name {
                "createdAt" | "modifiedAt" => language.date(&raw()),
                _ => raw(),
            };
        };
        match field.field_type.as_str() {
            "boolean" => {
                let on = value.as_i64() != Some(0) && value.as_bool() != Some(false);
                language.word(if on { "yes" } else { "no" }).to_string()
            }
            "enum" => {
                let definition = field
                    .enum_name
                    .as_deref()
                    .and_then(|name| ctx.registry.enum_def(name));
                let found = definition.and_then(|item| {
                    item.values
                        .iter()
                        .find(|entry| Some(entry.value) == value.as_i64())
                        .map(|entry| (item, entry))
                });
                match found {
                    Some((item, entry)) => ctx
                        .translate(
                            &format!("enum.{}.value.{}.label", item.name, entry.name),
                            item.app.as_deref(),
                        )
                        .or_else(|| entry.label.clone())
                        .unwrap_or_else(|| entry.name.clone()),
                    None => raw(),
                }
            }
            "reference" => value
                .as_i64()
                .and_then(|id| self.references.get(name)?.get(&id).cloned())
                .unwrap_or_else(raw),
            "date" | "datetime" => language.date(&raw()),
            _ => raw(),
        }
    }

    fn values(&self, ctx: &ReadCtx<'_>, language: Language, row: &Row) -> BTreeMap<String, String> {
        self.wanted
            .iter()
            .map(|(key, (field, format))| {
                let text = self.text(ctx, language, row, field, format.as_deref());
                (key.clone(), text)
            })
            .collect()
    }
}

/// A `{count}` or `{sum:…}` token inside literal text.
struct Token {
    start: usize,
    end: usize,
    /// `None` for count.
    sum: Option<(Option<String>, String)>,
    format: Option<String>,
}

fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find('{') {
        let start = from + open;
        let Some(length) = text[start..].find('}') else {
            break;
        };
        let end = start + length + 1;
        let inner = &text[start + 1..end - 1];
        let mut parts = inner.splitn(3, ':');
        let kind = parts.next().unwrap_or("");
        let token = match kind {
            "count" => Some(Token {
                start,
                end,
                sum: None,
                format: parts.next().map(str::to_string),
            }),
            "sum" => parts.next().map(|path| {
                let (table, field) = match path.split_once('.') {
                    Some((table, field)) => (Some(table.to_string()), field),
                    None => (None, path),
                };
                Token {
                    start,
                    end,
                    sum: Some((table, field.to_string())),
                    format: parts.next().map(str::to_string),
                }
            }),
            _ => None,
        };
        match token {
            Some(token) => {
                out.push(token);
                from = end;
            }
            None => from = start + 1,
        }
    }
    out
}

/// What a total adds up: the main rows and each line source's rows.
struct Totals<'a> {
    main: (&'a TableMeta, Vec<&'a Row>),
    lines: Vec<(&'a TableMeta, Vec<&'a Row>)>,
}

impl Totals<'_> {
    /// The text with its tokens replaced. A token naming no numeric field stays.
    fn fill(&self, text: &str, found: &[Token]) -> String {
        let mut out = String::new();
        let mut at = 0;
        for token in found {
            out.push_str(&text[at..token.start]);
            at = token.end;
            match self.value(token) {
                Some(value) => out.push_str(&value),
                None => out.push_str(&text[token.start..token.end]),
            }
        }
        out.push_str(&text[at..]);
        out
    }

    fn value(&self, token: &Token) -> Option<String> {
        let total = match &token.sum {
            None => Decimal::parse(&self.main.1.len().to_string())?,
            Some((table, field)) => {
                let (meta, rows) = match table {
                    Some(name) => std::iter::once(&self.main)
                        .chain(&self.lines)
                        .find(|(meta, _)| meta.name == *name)?,
                    None => &self.main,
                };
                let kind = field_of(meta, field).filter(|item| !item.is_encrypted())?;
                if !matches!(kind.field_type.as_str(), "int" | "real") {
                    return None;
                }
                rows.iter()
                    .filter_map(|row| number_text(row.get(field)?))
                    .try_fold(Decimal::ZERO, |sum, value| {
                        sum.checked_add(Decimal::parse(&value)?)
                    })?
            }
        };
        match &token.format {
            Some(format) => apply_format(&Value::String(total.to_string()), format),
            None => Some(total.to_string()),
        }
    }
}

/// Where the elements of a band take their values from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Page,
    Main,
    Line(usize),
}

/// A literal text element with totals: the key that will hold its text.
struct Summed {
    key: String,
    place: Place,
    text: String,
    found: Vec<Token>,
}

/// `own` is the key of this column in the report itself.
fn translate_column(
    ctx: &ReadCtx<'_>,
    report: &ReportMeta,
    own: &str,
    table: &TableMeta,
    column: &Value,
) -> String {
    let field = str_of(column, "field");
    ctx.translate(own, report.app.as_deref())
        .or_else(|| {
            column
                .get("label")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| {
            ctx.translate(
                &format!("table.{}.field.{field}.label", table.name),
                table.app.as_deref(),
            )
        })
        .or_else(|| field_of(table, field).and_then(|item| item.label.clone()))
        .unwrap_or_else(|| field.to_string())
}

/// Points every band at its value keys and collects the totals.
fn rewrite_bands(
    ctx: &ReadCtx<'_>,
    report: &ReportMeta,
    line: bool,
    bands: &mut Value,
    source: &mut Source<'_>,
    place: impl Fn(&str) -> Place,
    summed: &mut Vec<Summed>,
) {
    for band in bands.as_array_mut().into_iter().flatten() {
        let place = place(str_of(band, "kind"));
        let elements = band.get_mut("elements").and_then(Value::as_array_mut);
        for element in elements.into_iter().flatten() {
            match str_of(element, "type") {
                "field" => {
                    let field = str_of(element, "field").to_string();
                    let format = element.get("format").and_then(Value::as_str);
                    let key = source.want(&field, format);
                    element["field"] = json!(key);
                }
                "text" => {
                    let key = format!(
                        "report.{}.element.{}.text",
                        report.name,
                        str_of(element, "id")
                    );
                    // Translated first, so that its tokens are filled in below.
                    if let Some(text) = ctx.translate(&key, report.app.as_deref()) {
                        element["text"] = json!(text);
                    }
                    let text = str_of(element, "text").to_string();
                    let found = tokens(&text);
                    if !found.is_empty() {
                        let key = format!("\u{2}{}", summed.len());
                        element["type"] = json!("field");
                        element["field"] = json!(key);
                        element["numbered"] = json!(place == Place::Page);
                        summed.push(Summed {
                            key,
                            place,
                            text,
                            found,
                        });
                    }
                }
                _ => {}
            }
        }
        let tablix = band.get_mut("tablix");
        let columns = tablix
            .and_then(|item| item.get_mut("columns"))
            .and_then(Value::as_array_mut);
        for column in columns.into_iter().flatten() {
            let field = str_of(column, "field").to_string();
            let own = match line {
                true => format!(
                    "report.{}.line.{}.column.{field}.label",
                    report.name, source.table.name
                ),
                false => format!("report.{}.column.{field}.label", report.name),
            };
            let label = translate_column(ctx, report, &own, source.table, column);
            let format = column.get("format").and_then(Value::as_str);
            let key = source.want(&field, format);
            column["label"] = json!(label);
            column["field"] = json!(key);
        }
    }
}

/// Pictures named by the report's image elements, each file read once.
struct Pictures<'a> {
    report: &'a ReportMeta,
    bytes: u64,
    loaded: HashMap<String, Result<Arc<Picture>, String>>,
}

impl Pictures<'_> {
    fn decode(&mut self, data: Vec<u8>) -> Result<Arc<Picture>, String> {
        if data.len() as u64 > MAX_IMAGE_BYTES {
            return Err("image is too large".into());
        }
        self.bytes += data.len() as u64;
        if self.bytes > MAX_IMAGES_BYTES {
            return Err("the report holds too many images".into());
        }
        Picture::new(data, MAX_IMAGE_PIXELS).map(Arc::new)
    }

    fn asset(&mut self, id: &str) -> Result<Arc<Picture>, String> {
        let key = format!("asset:{id}");
        if let Some(found) = self.loaded.get(&key) {
            return found.clone();
        }
        let data = self
            .report
            .assets
            .iter()
            .flatten()
            .find(|asset| str_of(asset, "id") == id)
            .and_then(|asset| {
                base64::engine::general_purpose::STANDARD
                    .decode(str_of(asset, "dataBase64"))
                    .ok()
            });
        let picture = match data {
            Some(data) => self.decode(data),
            None => Err("design asset is missing".into()),
        };
        self.loaded.insert(key, picture.clone());
        picture
    }

    /// An attachment of a record the caller has already been given.
    fn attachment(
        &mut self,
        ctx: &ReadCtx<'_>,
        table: &str,
        row: &Row,
        image: &Value,
    ) -> Result<Arc<Picture>, String> {
        let record = row
            .get("id")
            .and_then(Value::as_i64)
            .ok_or("record is unavailable")?;
        let field = str_of(image, "attachmentIdField");
        let id = row.get(field).map(|value| match value {
            Value::String(text) => text.clone(),
            other => number_text(other).unwrap_or_default(),
        });
        let (column, wanted) = match id.filter(|id| !id.is_empty()) {
            Some(id) => ("attachmentId", id),
            None => ("name", str_of(image, "attachmentName").to_string()),
        };
        let sql = format!(
            "SELECT sha256, mimeType, bytes FROM FW_Attachment
             WHERE parentTable=?1 AND parentId=?2 AND kind='file' AND {column}=?3
             ORDER BY createdAt DESC, rowid DESC LIMIT 1"
        );
        let found: Option<(String, String, i64)> = ctx
            .db
            .query_row(&sql, rusqlite::params![table, record, wanted], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .ok();
        let (sha, mime, size) = found.ok_or("record attachment is missing")?;
        if let Some(found) = self.loaded.get(&sha) {
            return found.clone();
        }
        let picture = if !matches!(mime.as_str(), "image/png" | "image/jpeg") {
            Err("image is corrupt or not PNG/JPEG".to_string())
        } else if size as u64 > MAX_IMAGE_BYTES {
            Err("image is too large".to_string())
        } else {
            let root = crate::data::files::root(&ctx.state.instance.state_dir);
            match crate::data::files::read_file(&root, &sha) {
                Ok(data) => self.decode(data),
                Err(_) => Err("record attachment is missing".to_string()),
            }
        };
        self.loaded.insert(sha, picture.clone());
        picture
    }

    /// The pictures of the image elements in `bands` for one row.
    fn of<'b>(
        &mut self,
        ctx: &ReadCtx<'_>,
        bands: impl Iterator<Item = &'b Value>,
        table: &str,
        row: &Row,
    ) -> Images {
        let mut out = Images::new();
        for band in bands {
            for element in list(band, "elements") {
                if str_of(element, "type") != "image" {
                    continue;
                }
                let Some(image) = element.get("image") else {
                    continue;
                };
                let picture = match str_of(image, "source") {
                    "asset" => self.asset(str_of(image, "assetId")),
                    "attachment" => self.attachment(ctx, table, row, image),
                    _ => Err("image source is not configured".to_string()),
                };
                out.insert(str_of(element, "id").to_string(), picture);
            }
        }
        out
    }
}

/// Reads and formats a report under the caller's rights.
pub fn prepare(
    ctx: &ReadCtx<'_>,
    audit: &mut Audit,
    name: &str,
    request: &HashMap<String, String>,
) -> Result<Prepared, OutputError> {
    let allowed = ctx.registry.report(name).filter(|report| {
        ctx.owner
            || (ctx.privileges().reports.contains(name) && ctx.can_open(report.app.as_deref()))
    });
    let Some(meta) = allowed else {
        audit.denied("report.read");
        return Err(OutputError::NotFound);
    };
    let result = ctx.with_policy(|policy| read(ctx, policy, audit, meta, request));
    if matches!(result, Err(OutputError::Data(DataError::Forbidden))) {
        audit.denied("data.read");
    }
    result
}

fn read(
    ctx: &ReadCtx<'_>,
    policy: &DataPolicy<'_>,
    audit: &mut Audit,
    meta: &ReportMeta,
    request: &HashMap<String, String>,
) -> Result<Prepared, OutputError> {
    let registry = ctx.registry.as_ref();
    let table = |name: &str| crate::data::view::check_read(ctx.db, registry, policy, name);
    // Every table the report reads is checked before the request is looked at.
    let main_table = table(&meta.data_source)?;
    let line_sources = meta.line_sources.clone().unwrap_or_default();
    let mut line_tables = Vec::new();
    for source in &line_sources {
        line_tables.push(table(str_of(source, "table"))?);
    }
    if ctx.owner {
        for read in std::iter::once(&main_table).chain(&line_tables) {
            let app = read.app.as_deref().unwrap_or("");
            audit.success(app, format!("data.read:{}", read.name));
        }
    }

    let preflight = request.get("preflight").is_some_and(|value| value == "1");
    let single = request.get("id").filter(|id| !id.is_empty());
    let filters = match single {
        Some(id) => {
            let id: i64 = id.parse().map_err(|_| OutputError::NotFound)?;
            vec![RowFilter {
                field: "id".into(),
                operator: "eq",
                values: vec![json!(id)],
            }]
        }
        None => filters(ctx, meta, main_table, request)?,
    };
    if preflight && single.is_none() {
        let truncated = rows_beyond(
            ctx.db,
            registry,
            policy,
            &meta.data_source,
            &filters,
            ROW_CAP,
        )?;
        return Ok(Prepared::Preflight { truncated });
    }
    // One extra row tells a capped document from one that has exactly the cap.
    let mut rows = read_rows(
        ctx.db,
        registry,
        policy,
        &meta.data_source,
        &filters,
        request.get("sort").map(String::as_str),
        ROW_CAP + 1,
    )?;
    if single.is_some() && rows.is_empty() {
        return Err(OutputError::NotFound);
    }
    if preflight {
        return Ok(Prepared::Preflight { truncated: false });
    }
    let truncated = rows.len() as i64 > ROW_CAP;
    rows.truncate(ROW_CAP as usize);

    let ids: Vec<Value> = rows
        .iter()
        .filter_map(|row| row.get("id").cloned())
        .collect();
    let mut lines_cut = false;
    let mut line_rows: Vec<Vec<Row>> = Vec::new();
    for source in &line_sources {
        let filter = RowFilter {
            field: str_of(source, "refField").to_string(),
            operator: "in",
            values: ids.clone(),
        };
        let mut found = read_rows(
            ctx.db,
            registry,
            policy,
            str_of(source, "table"),
            &[filter],
            None,
            LINE_CAP + 1,
        )?;
        lines_cut |= found.len() as i64 > LINE_CAP;
        found.truncate(LINE_CAP as usize);
        line_rows.push(found);
    }

    let language = Language::of(&ctx.locale);
    let mut value = serde_json::to_value(meta).map_err(|_| DataError::Internal)?;
    let original = value.clone();
    let mut main = Source {
        table: main_table,
        references: HashMap::new(),
        wanted: BTreeMap::new(),
    };
    let mut children: Vec<Source<'_>> = line_tables
        .iter()
        .map(|table| Source {
            table,
            references: HashMap::new(),
            wanted: BTreeMap::new(),
        })
        .collect();
    let mut summed = Vec::new();
    let is_page = |kind: &str| kind != "detail";
    if let Some(bands) = value.get_mut("bands") {
        let place = |kind: &str| {
            if is_page(kind) {
                Place::Page
            } else {
                Place::Main
            }
        };
        rewrite_bands(ctx, meta, false, bands, &mut main, place, &mut summed);
    }
    let sources = value.get_mut("lineSources").and_then(Value::as_array_mut);
    for (index, (source, child)) in sources.into_iter().flatten().zip(&mut children).enumerate() {
        if let Some(bands) = source.get_mut("bands") {
            let place = |_: &str| Place::Line(index);
            rewrite_bands(ctx, meta, true, bands, child, place, &mut summed);
        }
    }

    for (source, rows) in
        std::iter::once((&mut main, &rows)).chain(children.iter_mut().zip(line_rows.iter()))
    {
        let rows: Vec<&Row> = rows.iter().collect();
        let fields: HashSet<String> = source
            .wanted
            .values()
            .map(|(field, _)| field.clone())
            .collect();
        for name in fields {
            if let Some(field) = field_of(source.table, &name)
                && field.field_type == "reference"
            {
                let found = displays(ctx, policy, field, &rows, audit)?;
                source.references.insert(name, found);
            }
        }
    }

    let totals = Totals {
        main: (main_table, rows.iter().collect()),
        lines: line_tables
            .iter()
            .zip(&line_rows)
            .map(|(table, rows)| (*table, rows.iter().collect()))
            .collect(),
    };
    let mut pictures = Pictures {
        report: meta,
        bytes: 0,
        loaded: HashMap::new(),
    };
    let main_bands: Vec<&Value> = list(&original, "bands").collect();
    let mut records = Vec::with_capacity(rows.len());
    let mut text_bytes = 0usize;
    for row in &rows {
        let id = row.get("id").and_then(Value::as_i64);
        let mut record = Record {
            values: main.values(ctx, language, row),
            images: pictures.of(ctx, main_bands.iter().copied(), &main_table.name, row),
            ..Default::default()
        };
        let mut own = Totals {
            main: (main_table, vec![row]),
            lines: Vec::new(),
        };
        for (index, (child, rows)) in children.iter().zip(&line_rows).enumerate() {
            let field = str_of(&line_sources[index], "refField");
            let mine: Vec<&Row> = rows
                .iter()
                .filter(|line| line.get(field).and_then(Value::as_i64) == id)
                .collect();
            let source_bands: Vec<&Value> = list(&original, "lineSources")
                .nth(index)
                .map(|source| list(source, "bands").collect())
                .unwrap_or_default();
            record.lines.push(
                mine.iter()
                    .map(|line| child.values(ctx, language, line))
                    .collect(),
            );
            record.line_images.push(
                mine.iter()
                    .map(|line| {
                        pictures.of(ctx, source_bands.iter().copied(), &child.table.name, line)
                    })
                    .collect(),
            );
            own.lines.push((child.table, mine));
        }
        for item in &summed {
            match item.place {
                Place::Page => {
                    let text = totals.fill(&item.text, &item.found);
                    record.values.insert(item.key.clone(), text);
                }
                Place::Main => {
                    let text = own.fill(&item.text, &item.found);
                    record.values.insert(item.key.clone(), text);
                }
                Place::Line(source) => {
                    let text = own.fill(&item.text, &item.found);
                    for line in record.lines.get_mut(source).into_iter().flatten() {
                        line.insert(item.key.clone(), text.clone());
                    }
                }
            }
        }
        text_bytes += record
            .values
            .values()
            .chain(record.lines.iter().flatten().flat_map(|line| line.values()))
            .map(String::len)
            .sum::<usize>();
        if text_bytes > MAX_TEXT_BYTES {
            return Err(DataError::Invalid(
                "The report holds too much text. Narrow it with a parameter".into(),
            )
            .into());
        }
        records.push(record);
    }

    let mut report: Report = serde_json::from_value(strip_nulls(value))
        .map_err(|_| DataError::Invalid("The report layout cannot be printed".into()))?;
    let notes: Vec<String> = [
        (truncated, "cut", ROW_CAP),
        (lines_cut, "linesCut", LINE_CAP),
    ]
    .into_iter()
    .filter(|(cut, _, _)| *cut)
    .map(|(_, key, cap)| {
        let rows = Decimal::parse(&cap.to_string())
            .and_then(|value| value.grouped(0))
            .unwrap_or_default();
        language.word(key).replace("{rows}", &rows)
    })
    .collect();
    report.note = (!notes.is_empty()).then(|| notes.join("\n"));
    report.fonts = super::fonts::faces(ctx.db, &ctx.state.instance.state_dir, &original);

    let diagnostics = validate_report_layout(&original);
    let errors: Vec<&str> = diagnostics
        .iter()
        .filter(|item| item.severity == "error")
        .map(|item| item.message.as_str())
        .collect();
    if !errors.is_empty() {
        return Err(
            DataError::Invalid(format!("Report layout is invalid: {}", errors.join("; "))).into(),
        );
    }
    Ok(Prepared::Document(Box::new(Document {
        name: meta.name.clone(),
        truncated: truncated || lines_cut,
        warnings: diagnostics.len(),
        report,
        records,
    })))
}

/// Stored metadata may hold explicit nulls, which mean "not set".
fn strip_nulls(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| (key, strip_nulls(value)))
                .collect::<Map<String, Value>>(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(strip_nulls).collect()),
        other => other,
    }
}
