//! Table exchange shared by every export and import: cell rules, CSV and XLSX
//! readers and writers, archive guards and job records.
//!
//! Formula safety: text that starts (after spaces) with `=`, `+`, `-` or `@` is
//! prefixed with an apostrophe in both CSV and XLSX output, as Emu does.
//! Limits apply before parsing: file size, ZIP entries, expanded size, ratio,
//! rows and XLSX cells.
use super::crypto::ENCRYPTED_FIELD_MASK;
use super::query::ListQuery;
use super::record::{DataError, Engine, Record};
use crate::meta::{FieldMeta, Registry, TableMeta};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::sync::Mutex;

pub const MB: u64 = 1024 * 1024;
/// Export row cap, and the value Emu sends in `X-Emu-Export-Truncated`.
pub const EXPORT_CAP: usize = 50_000;
/// Rows read from the database per call, so the write lock is never held for a whole export.
pub const PAGE_ROWS: i64 = 1_000;
pub const IMPORT_FILE_LIMIT: u64 = 25 * MB;
pub const IMPORT_ROW_LIMIT: usize = 100_000;
pub const XLSX_ENTRY_LIMIT: usize = 2_000;
pub const XLSX_EXPANDED_LIMIT: u64 = 256 * MB;
pub const XLSX_MAX_RATIO: u64 = 200;
pub const XLSX_CELL_LIMIT: usize = 2_000_000;
/// Rows per database transaction during an import. Each chunk is atomic.
pub const IMPORT_CHUNK_ROWS: usize = 200;

/// A file that cannot be used, with the status it should be refused with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileError {
    /// 400: the file is not in the expected format.
    Format(String),
    /// 422: the file is well formed but cannot be imported as given.
    Invalid(String),
    /// 413: a limit was reached before or during parsing.
    TooLarge(String),
}

/// Formula safety for text written to CSV or XLSX.
pub fn safe_text(value: &str) -> String {
    if value.trim_start().starts_with(['=', '+', '-', '@']) {
        format!("'{value}")
    } else {
        value.to_string()
    }
}

/// Undoes the apostrophe escape written by [`safe_text`] and by the entity
/// export (`apostrophe-v1`). Only one escape is removed.
pub fn unescape_text(value: &str, apostrophe_v1: bool) -> String {
    let Some(rest) = value.strip_prefix('\'') else {
        return value.to_string();
    };
    let trimmed = rest.trim_start();
    if trimmed.starts_with(['=', '+', '-', '@']) || (apostrophe_v1 && trimmed.starts_with('\'')) {
        rest.to_string()
    } else {
        value.to_string()
    }
}

/// One cell read from a CSV or XLSX file.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Empty,
    Text(String),
    Number(String),
    Bool(bool),
    /// `YYYY-MM-DD`, from an XLSX date with no time.
    Date(String),
    /// ISO 8601 UTC, from an XLSX date with a time.
    DateTime(String),
}

impl Cell {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Text(text) | Self::Number(text) => text.is_empty(),
            _ => false,
        }
    }

    /// The cell as the text a person would read in the file.
    pub fn text(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Text(text) | Self::Number(text) | Self::Date(text) | Self::DateTime(text) => {
                text.clone()
            }
            Self::Bool(true) => "TRUE".into(),
            Self::Bool(false) => "FALSE".into(),
        }
    }
}

/// A parsed table: column names, then one row of cells per data row.
#[derive(Debug, Default)]
pub struct Parsed {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

/// CSV: BOM stripped, first row is the header, fields trimmed, blank rows skipped.
pub fn parse_csv(bytes: &[u8]) -> Result<Parsed, FileError> {
    let text = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes);
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .flexible(true)
        .from_reader(text);
    let columns: Vec<String> = match reader.headers() {
        Ok(headers) => headers.iter().map(str::to_string).collect(),
        Err(_) => return Err(FileError::Format("The file is not valid CSV".into())),
    };
    let mut parsed = Parsed {
        columns,
        rows: Vec::new(),
    };
    if parsed.columns.iter().all(|name| name.is_empty()) {
        parsed.columns.clear();
        return Ok(parsed);
    }
    for record in reader.records() {
        let record = record.map_err(|_| FileError::Format("The file is not valid CSV".into()))?;
        let cells: Vec<Cell> = record
            .iter()
            .map(|value| {
                if value.is_empty() {
                    Cell::Empty
                } else {
                    Cell::Text(value.to_string())
                }
            })
            .collect();
        if cells.iter().all(Cell::is_empty) {
            continue;
        }
        if parsed.rows.len() >= IMPORT_ROW_LIMIT {
            return Err(FileError::TooLarge(format!(
                "The file has more than {IMPORT_ROW_LIMIT} data rows"
            )));
        }
        parsed.rows.push(cells);
    }
    Ok(parsed)
}

/// Checks a ZIP container before any sheet is parsed: entry count, declared
/// and real expanded size, and compression ratio. Forged sizes are caught by
/// counting the bytes actually produced.
pub fn guard_zip(
    bytes: &[u8],
    max_entries: usize,
    max_expanded: u64,
    max_ratio: u64,
) -> Result<(), FileError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| FileError::Format("Not a valid .xlsx workbook".into()))?;
    if archive.len() > max_entries {
        return Err(FileError::TooLarge(
            "The workbook has too many internal files".into(),
        ));
    }
    let mut declared: u64 = 0;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|_| FileError::Format("Not a valid .xlsx workbook".into()))?;
        declared = declared.saturating_add(entry.size());
        let compressed = entry.compressed_size().max(1);
        if entry.size() / compressed > max_ratio {
            return Err(FileError::TooLarge(
                "The workbook expands beyond the compression ratio limit".into(),
            ));
        }
    }
    if declared > max_expanded {
        return Err(FileError::TooLarge(
            "XLSX expands beyond the uncompressed size limit".into(),
        ));
    }
    let mut produced: u64 = 0;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|_| FileError::Format("Not a valid .xlsx workbook".into()))?;
        let mut limited = entry.take(max_expanded + 1 - produced);
        let copied = std::io::copy(&mut limited, &mut std::io::sink())
            .map_err(|_| FileError::Format("Not a valid .xlsx workbook".into()))?;
        produced += copied;
        if produced > max_expanded {
            return Err(FileError::TooLarge(
                "XLSX expands beyond the uncompressed size limit".into(),
            ));
        }
    }
    Ok(())
}

/// First worksheet of an XLSX file. Header names are the non-empty cells of
/// row 1; data starts at row 2 and blank rows are skipped.
pub fn parse_xlsx(bytes: Vec<u8>) -> Result<Parsed, FileError> {
    use calamine::{Data, Reader, Xlsx, open_workbook_from_rs};
    guard_zip(
        &bytes,
        XLSX_ENTRY_LIMIT,
        XLSX_EXPANDED_LIMIT,
        XLSX_MAX_RATIO,
    )?;
    let mut workbook: Xlsx<_> = open_workbook_from_rs(Cursor::new(bytes))
        .map_err(|_| FileError::Format("Not a valid .xlsx workbook".into()))?;
    let Some(sheet) = workbook.worksheet_range_at(0) else {
        return Ok(Parsed::default());
    };
    let range = sheet.map_err(|_| FileError::Format("Not a valid .xlsx workbook".into()))?;
    let (height, width) = (range.height(), range.width());
    if height.saturating_mul(width) > XLSX_CELL_LIMIT {
        return Err(FileError::TooLarge(
            "The workbook has too many cells".into(),
        ));
    }
    let mut rows = range.rows();
    let Some(header) = rows.next() else {
        return Ok(Parsed::default());
    };
    let mut positions = Vec::new();
    let mut columns = Vec::new();
    for (index, cell) in header.iter().enumerate() {
        let name = cell.to_string().trim().to_string();
        if !name.is_empty() {
            positions.push(index);
            columns.push(name);
        }
    }
    let mut parsed = Parsed {
        columns,
        rows: Vec::new(),
    };
    for row in rows {
        let cells: Vec<Cell> = positions
            .iter()
            .map(|index| match row.get(*index) {
                None | Some(Data::Empty) => Cell::Empty,
                Some(Data::String(text)) if text.trim().is_empty() => Cell::Empty,
                Some(Data::String(text)) => Cell::Text(text.clone()),
                Some(Data::Int(number)) => Cell::Number(number.to_string()),
                Some(Data::Float(number)) => Cell::Number(float_text(*number)),
                Some(Data::Bool(flag)) => Cell::Bool(*flag),
                Some(Data::DateTime(serial)) => excel_cell(serial.as_f64()),
                Some(Data::DateTimeIso(text)) => Cell::Text(text.clone()),
                Some(Data::DurationIso(text)) => Cell::Text(text.clone()),
                Some(Data::Error(_)) => Cell::Empty,
            })
            .collect();
        if cells.iter().all(Cell::is_empty) {
            continue;
        }
        if parsed.rows.len() >= IMPORT_ROW_LIMIT {
            return Err(FileError::TooLarge(format!(
                "The file has more than {IMPORT_ROW_LIMIT} data rows"
            )));
        }
        parsed.rows.push(cells);
    }
    Ok(parsed)
}

/// Integral floats print without a fraction; others use the shortest text that
/// reads back to the same double.
fn float_text(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 9.0e15 {
        format!("{}", number as i64)
    } else {
        format!("{number}")
    }
}

/// Excel serial day to a date, or a date with a time. Excel's 1900 leap-day bug is kept.
fn excel_cell(serial: f64) -> Cell {
    if !serial.is_finite() || serial < 0.0 {
        return Cell::Empty;
    }
    let days = serial.floor() as i64;
    let base = days_from_civil(1899, 12, 30);
    let day_number = if days < 60 { days + 1 } else { days } + base;
    let (year, month, day) = civil_from_days(day_number);
    let date = format!("{year:04}-{month:02}-{day:02}");
    let seconds = ((serial - serial.floor()) * 86_400.0).round() as i64;
    if seconds == 0 {
        Cell::Date(date)
    } else {
        let (h, m, s) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
        Cell::DateTime(format!("{date}T{h:02}:{m:02}:{s:02}Z"))
    }
}

pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Import coercion, after Emu's `coerceImportValue`. Returns the JSON value
/// for the engine, or the reason the cell cannot be stored in that field.
pub fn coerce(field: &FieldMeta, cell: &Cell) -> Result<Value, String> {
    if cell.is_empty() {
        return Ok(Value::Null);
    }
    let name = field.name.as_str();
    let fail = |what: &str| Err(format!("{name} expects {what}"));
    match field.field_type.as_str() {
        "boolean" => match cell {
            Cell::Bool(flag) => Ok(json!(flag)),
            Cell::Text(text) | Cell::Number(text) => Ok(json!(matches!(
                text.trim().to_ascii_lowercase().as_str(),
                "true" | "1" | "yes"
            ))),
            _ => fail("a boolean, got a date"),
        },
        "int" | "enum" | "reference" => match cell {
            Cell::Number(text) | Cell::Text(text) => text
                .trim()
                .parse::<i64>()
                .map(|number| json!(number))
                .map_err(|_| format!("{name} expects a number")),
            _ => fail("a number, got a date or boolean"),
        },
        "real" => match cell {
            Cell::Number(text) | Cell::Text(text) => text
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .map(|number| json!(number))
                .ok_or_else(|| format!("{name} expects a number")),
            _ => fail("a number, got a date or boolean"),
        },
        "date" => Ok(match cell {
            Cell::Date(text) => json!(text),
            Cell::DateTime(text) => json!(text.get(0..10).unwrap_or(text)),
            other => json!(other.text().trim()),
        }),
        "datetime" => Ok(match cell {
            Cell::Date(text) => json!(format!("{text}T00:00:00Z")),
            other => json!(other.text().trim()),
        }),
        _ => Ok(match cell {
            Cell::Date(text) => json!(text),
            Cell::DateTime(text) => json!(text),
            other => json!(other.text()),
        }),
    }
}

/// Suggests the field a column means: a case-insensitive match on the name, then the label.
pub fn suggest_field<'a>(column: &str, fields: &'a [FieldMeta]) -> Option<&'a str> {
    let wanted = column.trim().to_ascii_lowercase();
    fields
        .iter()
        .find(|field| field.name.to_ascii_lowercase() == wanted)
        .or_else(|| {
            fields.iter().find(|field| {
                field
                    .label
                    .as_deref()
                    .is_some_and(|label| label.to_ascii_lowercase() == wanted)
            })
        })
        .map(|field| field.name.as_str())
}

/// One column of an export: the field, or the id.
#[derive(Debug, Clone)]
pub struct ExportColumn {
    pub name: String,
    pub label: String,
    pub field_type: String,
    pub encrypted: bool,
    pub enum_values: Vec<(i64, String)>,
}

pub fn export_columns(table: &TableMeta, registry: &Registry) -> Vec<ExportColumn> {
    let mut columns = vec![ExportColumn {
        name: "id".into(),
        label: "ID".into(),
        field_type: "int".into(),
        encrypted: false,
        enum_values: Vec::new(),
    }];
    for field in &table.fields {
        let enum_values = field
            .enum_name
            .as_deref()
            .and_then(|name| registry.enum_def(name))
            .map(|definition| {
                definition
                    .values
                    .iter()
                    .map(|item| {
                        (
                            item.value,
                            item.label.clone().unwrap_or_else(|| item.name.clone()),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        columns.push(ExportColumn {
            name: field.name.clone(),
            label: field.label.clone().unwrap_or_else(|| field.name.clone()),
            field_type: field.field_type.clone(),
            encrypted: field.is_encrypted(),
            enum_values,
        });
    }
    columns
}

/// The text of one exported cell. Encrypted values never leave the database in clear text.
pub fn export_cell(column: &ExportColumn, value: Option<&Value>) -> Cell {
    if column.encrypted || value.is_none_or(Value::is_null) {
        return Cell::Empty;
    }
    let value = value.unwrap_or(&Value::Null);
    if column.field_type == "boolean" {
        return match value {
            Value::Bool(flag) => Cell::Bool(*flag),
            Value::Number(number) => Cell::Bool(number.as_i64().unwrap_or(0) != 0),
            _ => Cell::Empty,
        };
    }
    if let Some(number) = value.as_i64()
        && !column.enum_values.is_empty()
    {
        let label = column
            .enum_values
            .iter()
            .find(|(stored, _)| *stored == number)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| number.to_string());
        return Cell::Text(label);
    }
    match value {
        Value::String(text) if text == ENCRYPTED_FIELD_MASK => Cell::Empty,
        Value::String(text) => Cell::Text(text.clone()),
        Value::Number(number) if number.is_f64() && column.field_type == "real" => {
            Cell::Number(format!("{}", number.as_f64().unwrap_or(0.0)))
        }
        Value::Number(number) => Cell::Number(number.to_string()),
        Value::Bool(flag) => Cell::Bool(*flag),
        other => Cell::Text(other.to_string()),
    }
}

/// Export cells as text, with formula safety applied to text only.
pub fn cell_for_file(cell: &Cell) -> String {
    match cell {
        Cell::Text(text) => safe_text(text),
        other => other.text(),
    }
}

/// CSV with a UTF-8 BOM, the way Emu writes it.
pub fn write_csv(headers: &[String], rows: &[Vec<Cell>]) -> Result<Vec<u8>, FileError> {
    let mut out = Vec::from("\u{feff}".as_bytes());
    {
        let mut writer = csv::Writer::from_writer(&mut out);
        writer
            .write_record(headers.iter().map(|header| safe_text(header)))
            .map_err(|_| FileError::Invalid("The file could not be written".into()))?;
        for row in rows {
            writer
                .write_record(row.iter().map(cell_for_file))
                .map_err(|_| FileError::Invalid("The file could not be written".into()))?;
        }
        writer
            .flush()
            .map_err(|_| FileError::Invalid("The file could not be written".into()))?;
    }
    Ok(out)
}

/// A worksheet to write: its name, header row and data rows.
pub type Sheet = (String, Vec<String>, Vec<Vec<Cell>>);

/// One worksheet per entry. Sheet names are cut to Excel's 31 characters.
pub fn write_xlsx(sheets: &[Sheet]) -> Result<Vec<u8>, FileError> {
    use rust_xlsxwriter::Workbook;
    let fail = |_| FileError::Invalid("The workbook could not be written".to_string());
    let mut workbook = Workbook::new();
    for (name, headers, rows) in sheets {
        let sheet = workbook.add_worksheet();
        let short: String = name.chars().take(31).collect();
        sheet.set_name(&short).map_err(fail)?;
        for (column, header) in headers.iter().enumerate() {
            sheet
                .write_string(0, column as u16, safe_text(header))
                .map_err(fail)?;
        }
        for (row_index, row) in rows.iter().enumerate() {
            let line = (row_index + 1) as u32;
            for (column, cell) in row.iter().enumerate() {
                let column = column as u16;
                match cell {
                    Cell::Empty => {}
                    Cell::Number(text) => match text.parse::<f64>() {
                        Ok(number) => {
                            sheet.write_number(line, column, number).map_err(fail)?;
                        }
                        Err(_) => {
                            sheet
                                .write_string(line, column, safe_text(text))
                                .map_err(fail)?;
                        }
                    },
                    Cell::Bool(flag) => {
                        sheet.write_boolean(line, column, *flag).map_err(fail)?;
                    }
                    other => {
                        sheet
                            .write_string(line, column, cell_for_file(other))
                            .map_err(fail)?;
                    }
                }
            }
        }
    }
    workbook.save_to_buffer().map_err(fail)
}

/// Writes a ZIP of named entries with deflate, the format Emu's entity exports use.
pub fn write_zip(entries: &[(String, Vec<u8>)]) -> Result<Vec<u8>, FileError> {
    use std::io::Write;
    let mut out = Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut out);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in entries {
            zip.start_file(name.as_str(), options)
                .map_err(|_| FileError::Invalid("The package could not be written".into()))?;
            zip.write_all(bytes)
                .map_err(|_| FileError::Invalid("The package could not be written".into()))?;
        }
        zip.finish()
            .map_err(|_| FileError::Invalid("The package could not be written".into()))?;
    }
    Ok(out.into_inner())
}

/// Reads every entry of a ZIP with the limits applied before bytes are kept.
pub fn read_zip_entries(
    bytes: &[u8],
    max_entries: usize,
    max_entry: u64,
    max_total: u64,
    accept: impl Fn(&str) -> bool,
) -> Result<Vec<(String, Vec<u8>)>, FileError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| FileError::Format("Invalid ZIP archive".into()))?;
    if archive.len() > max_entries {
        return Err(FileError::TooLarge("ZIP contains too many files".into()));
    }
    let mut seen = HashSet::new();
    let mut total: u64 = 0;
    let mut out = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|_| FileError::Format("Invalid ZIP archive".into()))?;
        let name = entry.name().to_string();
        if !seen.insert(name.clone()) {
            return Err(FileError::Format("Duplicate ZIP entry".into()));
        }
        if !accept(&name) {
            continue;
        }
        if entry.size() > max_entry {
            return Err(FileError::TooLarge(
                "ZIP expands beyond the uncompressed size limit".into(),
            ));
        }
        let mut data = Vec::new();
        (&mut entry)
            .take(max_entry + 1)
            .read_to_end(&mut data)
            .map_err(|_| FileError::Format("Invalid ZIP archive".into()))?;
        if data.len() as u64 > max_entry {
            return Err(FileError::TooLarge(
                "ZIP expands beyond the uncompressed size limit".into(),
            ));
        }
        total += data.len() as u64;
        if total > max_total {
            return Err(FileError::TooLarge(
                "ZIP expands beyond the uncompressed size limit".into(),
            ));
        }
        out.push((name, data));
    }
    Ok(out)
}

/// Rows are fetched in pages through the engine. A page is one call, so no
/// call holds the write lock for the whole export.
pub fn page_query(base: &ListQuery, offset: i64) -> ListQuery {
    ListQuery {
        limit: PAGE_ROWS,
        offset,
        sort: base.sort.clone(),
        search: base.search.clone(),
        lookup: false,
        filters: base.filters.clone(),
    }
}

/// True when the caller may create or update rows in `table`. Denials are not
/// audited here, so the caller can decide which denial to record.
pub fn may_write(engine: &Engine<'_>, table: &str) -> bool {
    let app = engine
        .registry
        .table(table)
        .and_then(|meta| meta.app.clone())
        .unwrap_or_default();
    [crate::data::DataOp::Create, crate::data::DataOp::Update]
        .into_iter()
        .any(|op| engine.policy.decide(engine.db, &app, table, op) != crate::access::Decision::Deny)
}

/// Keeps the record's business values for a write body, without system fields.
pub fn body_from(record: &Record) -> Value {
    Value::Object(record.clone())
}

// ----- Jobs -----------------------------------------------------------------

static RUNNING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn with_running<T>(work: impl FnOnce(&mut HashSet<String>) -> T) -> T {
    let mut guard = RUNNING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    work(guard.get_or_insert_with(HashSet::new))
}

/// Records a job as running in this process and returns its id.
pub fn start_job(
    db: &Connection,
    job_type: &str,
    entity: &str,
    requested_by: &str,
) -> Result<String, DataError> {
    let id = super::files::new_id();
    let now = super::files::now_secs();
    db.execute(
        "INSERT INTO FW_DataJob(jobId, type, entityName, status, requestedBy, createdAt, modifiedAt)
         VALUES(?1, ?2, ?3, 'running', ?4, ?5, ?5)",
        params![id, job_type, entity, requested_by, now],
    )
    .map_err(|_| DataError::Internal)?;
    with_running(|set| set.insert(id.clone()));
    Ok(id)
}

/// Ends a job. The job leaves the running set whatever the outcome.
pub fn finish_job(
    db: &Connection,
    id: &str,
    status: &str,
    summary: Option<&Value>,
    error: Option<&str>,
) -> Result<(), DataError> {
    let now = super::files::now_secs();
    db.execute(
        "UPDATE FW_DataJob SET status = ?2, summaryJson = ?3, error = ?4, modifiedAt = ?5 WHERE jobId = ?1",
        params![
            id,
            status,
            summary.map(Value::to_string),
            error,
            now
        ],
    )
    .map_err(|_| DataError::Internal)?;
    with_running(|set| set.remove(id));
    Ok(())
}

/// Jobs left running by a previous process become failed. Jobs running in this process are left alone.
pub fn recover_jobs(db: &Connection) -> Result<usize, DataError> {
    let running: Vec<String> = {
        let mut stmt = db
            .prepare("SELECT jobId FROM FW_DataJob WHERE status = 'running'")
            .map_err(|_| DataError::Internal)?;
        let rows = stmt
            .query_map([], |row| row.get(0))
            .map_err(|_| DataError::Internal)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(|_| DataError::Internal)?
    };
    let live: HashSet<String> = with_running(|set| set.clone());
    let mut failed = 0;
    for id in running.into_iter().filter(|id| !live.contains(id)) {
        db.execute(
            "UPDATE FW_DataJob SET status = 'failed', error = 'Interrupted by a server restart', modifiedAt = ?2
             WHERE jobId = ?1 AND status = 'running'",
            params![id, super::files::now_secs()],
        )
        .map_err(|_| DataError::Internal)?;
        failed += 1;
    }
    Ok(failed)
}

pub fn job_status(db: &Connection, id: &str) -> Result<Option<(String, String)>, DataError> {
    db.query_row(
        "SELECT type, status FROM FW_DataJob WHERE jobId = ?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .map_err(|_| DataError::Internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas_are_escaped_and_unescaped_once() {
        assert_eq!(safe_text("=1+2"), "'=1+2");
        assert_eq!(safe_text("  -5"), "'  -5");
        assert_eq!(safe_text("plain"), "plain");
        assert_eq!(unescape_text("'=1+2", false), "=1+2");
        assert_eq!(unescape_text("'quoted", false), "'quoted");
        assert_eq!(unescape_text("'quoted", true), "quoted");
        assert_eq!(unescape_text("''x", true), "'x");
    }

    #[test]
    fn excel_serials_become_dates() {
        assert_eq!(excel_cell(45_000.0), Cell::Date("2023-03-15".into()));
        assert_eq!(excel_cell(1.0), Cell::Date("1900-01-01".into()));
        assert_eq!(excel_cell(61.0), Cell::Date("1900-03-01".into()));
        assert_eq!(
            excel_cell(45_000.5),
            Cell::DateTime("2023-03-15T12:00:00Z".into())
        );
    }

    #[test]
    fn civil_days_round_trip() {
        for days in [-1000, 0, 1, 19_000, 46_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }
}
