//! The written PDF, read back with an independent parser.

use formalys_report::{Error, Record, Report, Wrap, layout, render};
use lopdf::{Document, Object};
use serde_json::{Value, json};

#[derive(serde::Deserialize)]
struct Fixture {
    report: Report,
    records: Vec<Record>,
}

fn golden(name: &str) -> Fixture {
    let path = format!("{}/tests/golden/{name}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Text of every `/ActualText` span, which is where clusters of Thai marks keep their characters.
fn actual_text(document: &Document) -> String {
    let mut text = String::new();
    for (_, page) in document.get_pages() {
        let content = document.get_page_content(page);
        for operation in lopdf::content::Content::decode(&content)
            .unwrap()
            .operations
        {
            if operation.operator != "BDC" {
                continue;
            }
            let Some(Object::Dictionary(properties)) = operation.operands.get(1) else {
                continue;
            };
            let Ok(Object::String(bytes, _)) = properties.get(b"ActualText") else {
                continue;
            };
            // UTF-16BE with a byte order mark.
            let units: Vec<u16> = bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes(*pair))
                .collect();
            text.push_str(&String::from_utf16(&units).unwrap());
        }
    }
    text
}

#[test]
fn writes_one_pdf_page_per_laid_out_page_with_the_right_paper() {
    let fixture = golden("sales-order");
    let result = layout(&fixture.report, &fixture.records, Wrap::Emu).unwrap();
    let bytes = render(&result).unwrap();
    let document = Document::load_mem(&bytes).unwrap();
    let pages = document.get_pages();
    assert_eq!(pages.len(), result.pages.len());
    assert!(pages.len() > 2);
    let page = document.get_dictionary(pages[&1]).unwrap();
    let media: Vec<f32> = page
        .get(b"MediaBox")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_float().unwrap())
        .collect();
    assert!((media[2] - 595.28).abs() < 0.01 && (media[3] - 841.89).abs() < 0.01);
}

#[test]
fn embeds_subsets_of_the_bundled_fonts_and_keeps_thai_extractable() {
    let fixture = golden("thai-wrap");
    let result = layout(&fixture.report, &fixture.records, Wrap::Emu).unwrap();
    let bytes = render(&result).unwrap();
    let document = Document::load_mem(&bytes).unwrap();
    let mut fonts: Vec<String> = document
        .objects
        .values()
        .filter_map(|object| object.as_dict().ok())
        .filter(|dict| dict.has(b"FontDescriptor") || dict.has(b"DescendantFonts"))
        .filter_map(|dict| dict.get(b"BaseFont").ok()?.as_name().ok())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect();
    fonts.sort();
    for face in ["NotoSansThai-Regular", "Roboto-Medium", "Roboto-Regular"] {
        let subset = |name: &String| name.find('+') == Some(6) && name.contains(face);
        assert!(fonts.iter().any(subset), "{face} in {fonts:?}");
    }
    assert!(bytes.len() < 100_000, "fonts are subset: {}", bytes.len());
    let text = actual_text(&document);
    for cluster in ["น้ำ", "ญี่", "ปุ๊", "ก้ำ"] {
        assert!(text.contains(cluster), "{cluster} missing");
    }
}

#[test]
fn the_same_input_gives_the_same_bytes() {
    let fixture = golden("thai-wrap");
    let result = layout(&fixture.report, &fixture.records, Wrap::Emu).unwrap();
    assert_eq!(render(&result).unwrap(), render(&result).unwrap());
}

#[test]
fn refuses_what_it_cannot_draw_instead_of_leaving_it_out() {
    let cases: [(Value, &str); 5] = [
        (
            json!({ "type": "text", "style": { "borderWidth": 1 } }),
            "border",
        ),
        (json!({ "type": "image" }), "image"),
        (json!({ "type": "line" }), "line"),
        (json!({ "type": "rect" }), "rect"),
        (
            json!({ "type": "text", "style": { "italic": true } }),
            "italic",
        ),
    ];
    for (mut element, word) in cases {
        for key in ["x", "y", "width", "height"] {
            element[key] = json!(10);
        }
        element["id"] = json!("e");
        let report: Report = serde_json::from_value(json!({
            "bands": [{ "kind": "detail", "height": 40, "elements": [element] }]
        }))
        .unwrap();
        let error = layout(&report, &[Record::default()], Wrap::Emu).unwrap_err();
        assert!(matches!(error, Error::Unsupported(_)), "{error}");
        assert!(error.to_string().contains(word), "{error}");
    }
    let star: Report = serde_json::from_value(json!({
        "bands": [{ "kind": "detail", "layout": "tablix", "height": 18,
            "tablix": { "columns": [{ "field": "a" }] } }]
    }))
    .unwrap();
    let error = layout(&star, &[Record::default()], Wrap::Emu).unwrap_err();
    assert!(error.to_string().contains("width"), "{error}");
}

#[test]
fn refuses_a_row_that_is_taller_than_the_page() {
    let report: Report = serde_json::from_value(json!({
        "page": { "size": "Custom", "width": 300, "height": 200, "margins": [20, 20, 20, 20] },
        "bands": [{ "kind": "detail", "layout": "tablix", "height": 18,
            "tablix": { "columns": [{ "field": "a", "width": 40 }] } }]
    }))
    .unwrap();
    let record = Record {
        values: [("a".to_string(), "ยาวมาก ".repeat(60))].into(),
        ..Default::default()
    };
    let error = layout(&report, &[record], Wrap::Emu).unwrap_err();
    assert!(matches!(error, Error::CannotFit { .. }), "{error}");
}
