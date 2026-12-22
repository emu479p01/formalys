//! Report layout diagnostics matching Emu `validateReportLayout`.
//! Layout v2 treats printable-area overflow as an error; earlier layouts warn.
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportLayoutDiagnostic {
    pub path: String,
    pub code: String,
    pub message: String,
    pub severity: String,
}

fn page_points(size: &str) -> (f64, f64) {
    match size {
        "A3" => (842.0, 1191.0),
        "A5" => (420.0, 595.0),
        "Letter" => (612.0, 792.0),
        "Legal" => (612.0, 1008.0),
        _ => (595.0, 842.0),
    }
}

pub fn report_page_dimensions(page: Option<&Value>) -> (f64, f64) {
    let size = page
        .and_then(|page| page.get("size"))
        .and_then(Value::as_str)
        .unwrap_or("A4");
    let (mut width, mut height) = if size == "Custom" {
        (
            page.and_then(|page| page.get("width"))
                .and_then(Value::as_f64)
                .unwrap_or(595.0),
            page.and_then(|page| page.get("height"))
                .and_then(Value::as_f64)
                .unwrap_or(842.0),
        )
    } else {
        page_points(size)
    };
    if page
        .and_then(|page| page.get("orientation"))
        .and_then(Value::as_str)
        == Some("landscape")
    {
        std::mem::swap(&mut width, &mut height);
    }
    (width, height)
}

fn as_f64(value: Option<&Value>) -> Option<f64> {
    value.and_then(|item| item.as_f64().or_else(|| item.as_i64().map(|n| n as f64)))
}

/// Printable-area diagnostics for a report artifact.
pub fn validate_report_layout(report: &Value) -> Vec<ReportLayoutDiagnostic> {
    let strict = report.get("layoutVersion").and_then(Value::as_i64) == Some(2);
    let severity = if strict { "error" } else { "warning" };
    let mut diagnostics = Vec::new();
    let add = |diagnostics: &mut Vec<ReportLayoutDiagnostic>,
               path: String,
               code: &str,
               message: String,
               always_error: bool| {
        diagnostics.push(ReportLayoutDiagnostic {
            path,
            code: code.into(),
            message,
            severity: if always_error {
                "error".into()
            } else {
                severity.into()
            },
        });
    };

    let page = report.get("page");
    let (page_width, page_height) = report_page_dimensions(page);
    let margins = page
        .and_then(|page| page.get("margins"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| {
            vec![
                Value::from(40),
                Value::from(40),
                Value::from(40),
                Value::from(40),
            ]
        });
    if page
        .and_then(|page| page.get("size"))
        .and_then(Value::as_str)
        == Some("Custom")
    {
        let width = page
            .and_then(|page| as_f64(page.get("width")))
            .unwrap_or(0.0);
        let height = page
            .and_then(|page| as_f64(page.get("height")))
            .unwrap_or(0.0);
        if width <= 0.0 || height <= 0.0 {
            add(
                &mut diagnostics,
                "/page".into(),
                "custom_size",
                "Custom paper requires positive width and height".into(),
                true,
            );
        }
    }
    for (index, value) in margins.iter().enumerate() {
        let number = as_f64(Some(value)).unwrap_or(f64::NAN);
        if !number.is_finite() || number < 0.0 {
            add(
                &mut diagnostics,
                format!("/page/margins/{index}"),
                "negative_margin",
                "Margins must be non-negative".into(),
                true,
            );
        }
    }
    let margin = |index: usize| as_f64(margins.get(index)).unwrap_or(40.0);
    let usable_width = page_width - margin(1) - margin(3);
    let usable_height = page_height - margin(0) - margin(2);
    if usable_width <= 0.0 || usable_height <= 0.0 {
        add(
            &mut diagnostics,
            "/page/margins".into(),
            "no_usable_area",
            "Margins leave no printable page area".into(),
            true,
        );
    }

    let assets = report.get("assets").and_then(Value::as_array);
    let validate_bands = |bands: &[Value],
                          path: &str,
                          page_bands: bool,
                          diagnostics: &mut Vec<ReportLayoutDiagnostic>|
     -> f64 {
        let mut reserved = 0.0;
        for (band_index, band) in bands.iter().enumerate() {
            let band_path = format!("{path}/{band_index}");
            let height = as_f64(band.get("height")).unwrap_or(f64::NAN);
            if !height.is_finite() || height < 0.0 {
                add(
                    diagnostics,
                    format!("{band_path}/height"),
                    "negative_band",
                    "Band height must be non-negative".into(),
                    true,
                );
            }
            let kind = band.get("kind").and_then(Value::as_str).unwrap_or("");
            if page_bands && matches!(kind, "header" | "footer" | "pageHeader" | "pageFooter") {
                reserved += height.max(0.0);
            }
            for (element_index, element) in band
                .get("elements")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                let element_path = format!("{band_path}/elements/{element_index}");
                let x = as_f64(element.get("x")).unwrap_or(f64::NAN);
                let y = as_f64(element.get("y")).unwrap_or(f64::NAN);
                let width = as_f64(element.get("width")).unwrap_or(f64::NAN);
                let elem_height = as_f64(element.get("height")).unwrap_or(f64::NAN);
                if ![x, y, width, elem_height]
                    .iter()
                    .all(|value| value.is_finite() && *value >= 0.0)
                {
                    add(
                        diagnostics,
                        element_path.clone(),
                        "negative_geometry",
                        "Element position and size must be finite and non-negative".into(),
                        true,
                    );
                }
                if x + width > usable_width + 0.01 {
                    add(
                        diagnostics,
                        element_path.clone(),
                        "element_width",
                        format!("Element exceeds usable page width ({usable_width:.2}pt)"),
                        false,
                    );
                }
                if y + elem_height > height + 0.01 {
                    add(
                        diagnostics,
                        element_path.clone(),
                        "element_height",
                        format!("Element exceeds its {kind} band ({height:.2}pt)"),
                        false,
                    );
                }
                if element.get("type").and_then(Value::as_str) == Some("image") {
                    match element.get("image") {
                        None => add(
                            diagnostics,
                            format!("{element_path}/image"),
                            "image_source",
                            "Image element requires an asset or attachment source".into(),
                            true,
                        ),
                        Some(image)
                            if image.get("source").and_then(Value::as_str) == Some("asset")
                                && (image.get("assetId").and_then(Value::as_str).is_none()
                                    || !assets.is_some_and(|items| {
                                        items
                                            .iter()
                                            .any(|asset| asset.get("id") == image.get("assetId"))
                                    })) =>
                        {
                            add(
                                diagnostics,
                                format!("{element_path}/image/assetId"),
                                "image_asset",
                                "Image asset is missing".into(),
                                true,
                            );
                        }
                        Some(image)
                            if image.get("source").and_then(Value::as_str)
                                == Some("attachment")
                                && image.get("attachmentIdField").is_none()
                                && image.get("attachmentName").is_none() =>
                        {
                            add(
                                diagnostics,
                                format!("{element_path}/image"),
                                "image_attachment",
                                "Attachment image requires attachmentIdField or attachmentName"
                                    .into(),
                                true,
                            );
                        }
                        _ => {}
                    }
                }
            }
            if band.get("layout").and_then(Value::as_str) == Some("tablix")
                && let Some(tablix) = band.get("tablix")
            {
                let explicit_width: f64 = tablix
                    .get("columns")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|column| as_f64(column.get("width")).unwrap_or(0.0))
                    .sum();
                if explicit_width > usable_width + 0.01 {
                    add(
                        diagnostics,
                        format!("{band_path}/tablix/columns"),
                        "tablix_width",
                        format!("Tablix columns exceed usable page width ({usable_width:.2}pt)"),
                        false,
                    );
                }
            }
        }
        reserved
    };

    let reserved = validate_bands(
        report
            .get("bands")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        "/bands",
        true,
        &mut diagnostics,
    );
    if reserved > usable_height + 0.01 {
        add(
            &mut diagnostics,
            "/bands".into(),
            "page_bands_height",
            format!("Header and footer exceed usable page height ({usable_height:.2}pt)"),
            false,
        );
    }
    for (index, line) in report
        .get("lineSources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        validate_bands(
            line.get("bands")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            &format!("/lineSources/{index}/bands"),
            false,
            &mut diagnostics,
        );
    }
    diagnostics
}
