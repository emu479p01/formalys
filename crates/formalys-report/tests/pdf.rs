//! The written PDF, read back with an independent parser.

use formalys_report::{Error, Picture, Record, Report, Wrap, layout, render};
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
fn draws_shapes_colours_automatic_widths_page_numbers_and_the_note() {
    let element = |kind: &str, style: Value| {
        json!({ "id": kind, "type": kind, "x": 0, "y": 0, "width": 50, "height": 20,
            "text": "Boxed", "style": style })
    };
    let report: Report = serde_json::from_value(json!({
        "page": { "size": "A5", "margins": [30, 30, 30, 30] },
        "bands": [
            { "kind": "pageFooter", "height": 14, "elements": [
                { "type": "text", "x": 0, "y": 0, "width": 100, "height": 12,
                  "text": "Page {page} of {pages}" }] },
            { "kind": "detail", "height": 40, "elements": [
                element("line", json!({})),
                element("rect", json!({ "borderColor": "#ff0000", "borderStyle": "dashed" })),
                element("text", json!({ "borderWidth": 1, "italic": true, "color": "#00f" })),
                element("image", json!({})),
            ] },
            { "kind": "detail", "layout": "tablix", "height": 18,
              "tablix": { "columns": [{ "field": "a", "width": 40 }, { "field": "b" }] } }
        ]
    }))
    .unwrap();
    let mut report = report;
    report.note = Some("Showing the first 1 rows".to_string());
    let result = layout(&report, &[Record::default()], Wrap::Emu).unwrap();
    let page = &result.pages[0];
    let texts: Vec<String> = page.lines.iter().map(|line| line.text()).collect();
    for expected in [
        "Boxed",
        "Page 1 of 1",
        "Showing the first 1 rows",
        "[Image ",
    ] {
        assert!(
            texts.iter().any(|text| text.starts_with(expected)),
            "{expected}: {texts:?}"
        );
    }
    assert!(
        page.rules
            .iter()
            .any(|r| r.color == [255, 0, 0] && r.dash.is_some())
    );
    assert!(page.areas.iter().all(|a| a.color == [0xee; 3]));
    assert_eq!(page.areas.len(), 2);
    // The second column takes the rest of the printable width.
    let right = page.rules.iter().map(|r| r.x2).fold(0.0, f64::max);
    assert!((right - (page.width - 30.0)).abs() < 0.6, "{right}");
    Document::load_mem(&render(&result).unwrap()).unwrap();
}

#[test]
fn places_pictures_and_refuses_what_is_not_one() {
    // A 2 by 1 red PNG.
    let png: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x7b,
        0x40, 0xe8, 0xdd, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x44, 0x00, 0x08, 0xfe, 0x01, 0xff, 0xc6, 0x9e, 0x79, 0xf7, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let picture = Picture::new(png.to_vec(), 1_000).unwrap();
    assert_eq!((picture.width, picture.height), (2, 1));
    assert!(Picture::new(png.to_vec(), 1).is_err());
    assert!(Picture::new(b"<svg/>".to_vec(), 1_000).is_err());
    let report: Report = serde_json::from_value(json!({
        "bands": [{ "kind": "detail", "height": 40, "elements": [
            { "id": "logo", "type": "image", "x": 0, "y": 0, "width": 40, "height": 40 },
            { "id": "tile", "type": "image", "x": 50, "y": 0, "width": 40, "height": 40,
              "image": { "fit": "cover" } }
        ] }]
    }))
    .unwrap();
    let picture = std::sync::Arc::new(picture);
    let record = Record {
        images: [
            ("logo".to_string(), Ok(picture.clone())),
            ("tile".to_string(), Ok(picture)),
        ]
        .into(),
        ..Default::default()
    };
    let result = layout(&report, &[record], Wrap::Emu).unwrap();
    let placed = &result.pages[0].pictures;
    assert_eq!((placed[0].width, placed[0].height), (40.0, 20.0));
    assert_eq!((placed[1].width, placed[1].height), (80.0, 40.0));
    assert_eq!(placed[1].clip, Some([90.0, 40.0, 40.0, 40.0]));
    let bytes = render(&result).unwrap();
    let document = Document::load_mem(&bytes).unwrap();
    assert!(document.objects.values().any(|object| {
        object.as_stream().is_ok_and(|stream| {
            stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image".as_slice())
        })
    }));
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

#[test]
fn an_installed_face_is_used_by_the_name_the_layout_gives() {
    let bundled = formalys_report::bundled_face(formalys_report::Family::NotoSansThai, true);
    let face = formalys_report::install_face("sample", bundled.unwrap().to_vec()).unwrap();
    assert_eq!(
        formalys_report::install_face("sample", Vec::new()),
        Some(face)
    );
    assert!(!formalys_report::usable_face(b"not a font"));
    assert_eq!(
        formalys_report::install_face("other", b"OTTO".to_vec()),
        None
    );

    let report = json!({"name":"R","defaultFont":"Sample","bands":[{"kind":"detail","height":20,
        "elements":[{"id":"t","type":"text","x":0,"y":0,"width":200,"height":16,"text":"สวัสดี"}]}]});
    let mut report: Report = serde_json::from_value(report).unwrap();
    report.fonts.insert(
        "Sample".into(),
        formalys_report::Family::Installed {
            regular: face,
            bold: face,
        },
    );
    let records = [Record::default()];
    let bytes = render(&layout(&report, &records, Wrap::Grapheme).unwrap()).unwrap();
    let document = Document::load_mem(&bytes).unwrap();
    let names: Vec<String> = document
        .objects
        .values()
        .filter_map(|object| object.as_dict().ok()?.get(b"BaseFont").ok()?.as_name().ok())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect();
    assert!(
        names.iter().any(|n| n.contains("NotoSansThai-Bold")),
        "{names:?}"
    );
    assert!(!names.iter().any(|n| n.contains("Roboto")), "{names:?}");
}
