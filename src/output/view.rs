//! View schema, data and export, and chart definitions.
use super::{Audit, OutputError, ReadCtx};
use crate::data::DataError;
use crate::data::exchange::{Cell, write_csv};
use crate::data::view::{Compiled, Datum, OutputColumn, compile};
use crate::meta::{ChartMeta, ViewMeta};
use serde::ser::{SerializeMap, SerializeSeq};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Rows of one view export (Emu's default).
pub const CSV_CAP: i64 = 100_000;
pub const DEFAULT_ROWS: i64 = 1_000;
pub const MAX_ROWS: i64 = 10_000;

/// The view, when the caller holds its privilege and may open its app.
fn visible<'a>(ctx: &'a ReadCtx<'_>, name: &str) -> Option<&'a ViewMeta> {
    let view = ctx.registry.view(name)?;
    let allowed =
        ctx.owner || (ctx.privileges().views.contains(name) && ctx.can_open(view.app.as_deref()));
    allowed.then_some(view)
}

/// Compiles a visible view. A refusal is audited and looks like a missing view.
fn open<'a>(
    ctx: &'a ReadCtx<'_>,
    audit: &mut Audit,
    name: &str,
    request: &HashMap<String, String>,
    require_parameters: bool,
    adjust: impl FnOnce(&mut ViewMeta),
) -> Result<(&'a ViewMeta, Compiled), OutputError> {
    let Some(view) = visible(ctx, name) else {
        audit.denied("view.read");
        return Err(OutputError::NotFound);
    };
    let mut adjusted = view.clone();
    adjust(&mut adjusted);
    let compiled = ctx.with_policy(|policy| {
        compile(
            ctx.db,
            &ctx.registry,
            policy,
            &adjusted,
            request,
            require_parameters,
        )
    });
    match compiled {
        Ok(compiled) => {
            if ctx.owner {
                for table in &compiled.tables {
                    let app = ctx
                        .registry
                        .table(table)
                        .and_then(|meta| meta.app.as_deref());
                    audit.success(app.unwrap_or(""), format!("data.read:{table}"));
                }
            }
            Ok((view, compiled))
        }
        Err(DataError::Forbidden) => {
            audit.denied("data.read");
            Err(OutputError::NotFound)
        }
        Err(error) => Err(error.into()),
    }
}

fn view_label(ctx: &ReadCtx<'_>, view: &ViewMeta) -> String {
    ctx.translate(&format!("view.{}.label", view.name), view.app.as_deref())
        .or_else(|| view.label.clone())
        .unwrap_or_else(|| view.name.clone())
}

/// Output columns with the translation of the view's own column key, or, for a
/// column without a label, of the source field.
fn columns(ctx: &ReadCtx<'_>, view: &ViewMeta, compiled: &Compiled) -> Vec<OutputColumn> {
    let mut columns = compiled.columns.clone();
    for (column, meta) in columns.iter_mut().zip(&view.columns) {
        let key = format!("view.{}.column.{}.label", view.name, column.name);
        if let Some(label) = ctx.translate(&key, view.app.as_deref()) {
            column.label = label;
            continue;
        }
        let reference = meta
            .get("expression")
            .filter(|_| meta.get("label").is_none())
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("field"))
            .and_then(|item| item.get("ref"))
            .and_then(Value::as_str);
        let Some((alias, field)) = reference.and_then(|item| item.split_once('.')) else {
            continue;
        };
        let table = std::iter::once(&view.source)
            .chain(view.joins.iter().flatten())
            .find(|source| source.get("alias").and_then(Value::as_str) == Some(alias))
            .and_then(|source| source.get("table"))
            .and_then(Value::as_str);
        if let Some(meta) = table.and_then(|name| ctx.registry.table(name))
            && let Some(label) = ctx.translate(
                &format!("table.{}.field.{field}.label", meta.name),
                meta.app.as_deref(),
            )
        {
            column.label = label;
        }
    }
    columns
}

pub fn schema(
    ctx: &ReadCtx<'_>,
    audit: &mut Audit,
    name: &str,
    request: &HashMap<String, String>,
) -> Result<Value, OutputError> {
    let (view, compiled) = open(ctx, audit, name, request, false, |_| {})?;
    Ok(json!({
        "name": view.name,
        "label": view_label(ctx, view),
        "columns": columns(ctx, view, &compiled),
        "parameters": view.parameters.clone().unwrap_or_default(),
    }))
}

/// Rows as objects that keep the view's column order and exact totals.
pub struct Rows {
    names: Vec<String>,
    rows: Vec<Vec<Datum>>,
}

struct Row<'a>(&'a [String], &'a [Datum]);

impl serde::Serialize for Row<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, value) in self.0.iter().zip(self.1) {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

impl serde::Serialize for Rows {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut list = serializer.serialize_seq(Some(self.rows.len()))?;
        for row in &self.rows {
            list.serialize_element(&Row(&self.names, row))?;
        }
        list.end()
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    schema: Vec<OutputColumn>,
    data: Rows,
    limit: i64,
    offset: i64,
    has_more: bool,
}

fn bounded(value: Option<&String>, fallback: i64, minimum: i64, maximum: i64) -> i64 {
    match value.and_then(|item| item.trim().parse::<f64>().ok()) {
        Some(number) if number.is_finite() => (number.trunc() as i64).clamp(minimum, maximum),
        _ => fallback,
    }
}

pub fn data(
    ctx: &ReadCtx<'_>,
    audit: &mut Audit,
    name: &str,
    request: &HashMap<String, String>,
) -> Result<Page, OutputError> {
    let (view, compiled) = open(ctx, audit, name, request, true, |_| {})?;
    let limit = bounded(request.get("limit"), DEFAULT_ROWS, 1, MAX_ROWS);
    let offset = bounded(request.get("offset"), 0, 0, i64::MAX);
    let rows = compiled.rows(ctx.db, limit, offset)?;
    let has_more = rows.len() as i64 == limit;
    Ok(Page {
        schema: columns(ctx, view, &compiled),
        data: Rows {
            names: compiled
                .columns
                .iter()
                .map(|item| item.name.clone())
                .collect(),
            rows,
        },
        limit,
        offset,
        has_more,
    })
}

pub enum Export {
    Preflight {
        truncated: bool,
        cap: i64,
    },
    Csv {
        bytes: Vec<u8>,
        truncated: Option<i64>,
        name: String,
    },
}

fn cell(value: &Datum) -> Cell {
    match value {
        Datum::Null => Cell::Empty,
        Datum::Text(text) => Cell::Text(text.clone()),
        number => Cell::Number(number.text()),
    }
}

pub fn export(
    ctx: &ReadCtx<'_>,
    audit: &mut Audit,
    name: &str,
    request: &HashMap<String, String>,
    cap: i64,
) -> Result<Export, OutputError> {
    let format = request.get("format").map_or("csv", String::as_str);
    let preflight = request.get("preflight").is_some_and(|value| value == "1");
    let (view, compiled) = open(ctx, audit, name, request, true, |view| {
        // Sorting cannot change the row count.
        if preflight {
            view.order_by = None;
        }
    })?;
    if !format.eq_ignore_ascii_case("csv") {
        return Err(DataError::Invalid("Only CSV export is supported".into()).into());
    }
    if preflight {
        return Ok(Export::Preflight {
            truncated: compiled.exists_beyond(ctx.db, cap)?,
            cap,
        });
    }
    // One extra row tells a capped export from one that has exactly the cap.
    let mut rows = compiled.rows(ctx.db, cap + 1, 0)?;
    let truncated = (rows.len() as i64 > cap).then_some(cap);
    rows.truncate(cap as usize);
    let headers: Vec<String> = columns(ctx, view, &compiled)
        .into_iter()
        .map(|column| column.label)
        .collect();
    let rows: Vec<Vec<Cell>> = rows
        .iter()
        .map(|row| row.iter().map(cell).collect())
        .collect();
    let bytes = write_csv(&headers, &rows).map_err(|_| DataError::Internal)?;
    Ok(Export::Csv {
        bytes,
        truncated,
        name: view.name.clone(),
    })
}

/// The chart definition. It needs the chart's app, its view and every table the
/// view reads.
pub fn chart(ctx: &ReadCtx<'_>, audit: &mut Audit, name: &str) -> Result<ChartMeta, OutputError> {
    let Some(chart) = ctx
        .registry
        .chart(name)
        .filter(|chart| ctx.can_open(chart.app.as_deref()))
    else {
        audit.denied("chart.read");
        return Err(OutputError::NotFound);
    };
    open(ctx, audit, &chart.view, &HashMap::new(), false, |_| {})?;
    let mut chart = chart.clone();
    if let Some(label) = ctx.translate(&format!("chart.{}.label", chart.name), chart.app.as_deref())
    {
        chart.label = Some(label);
    }
    for measure in &mut chart.measures {
        let field = measure.get("field").and_then(Value::as_str).unwrap_or("");
        let key = format!("chart.{}.measure.{field}.label", chart.name);
        if let Some(label) = ctx.translate(&key, chart.app.as_deref()) {
            measure["label"] = json!(label);
        }
    }
    Ok(chart)
}
