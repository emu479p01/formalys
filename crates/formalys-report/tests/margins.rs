//! Text of the header, footer and detail bands ends at the right page margin.

use formalys_report::{Page, Record, Report, TextLine, Wrap, layout};
use serde_json::{Value, json};

/// A4 portrait, margins 40: text starts at 40 and ends at 555.28.
const LEFT: f64 = 40.0;
const END: f64 = 595.28 - 40.0;
const BANDS: [&str; 3] = ["pageHeader", "detail", "pageFooter"];
const LONG: &str = "one two three four five six seven eight nine ten eleven twelve thirteen \
    fourteen fifteen sixteen seventeen eighteen nineteen twenty twenty-one twenty-two";

/// One page with the same text element in the header, detail and footer bands.
fn page(x: f64, text: &str, align: &str, border: f64) -> Page {
    let bands: Vec<Value> = BANDS
        .iter()
        .map(|kind| {
            json!({"kind": kind, "height": 80, "elements": [{
                "id": kind, "type": "text", "x": x, "y": 0, "width": 100, "height": 16,
                "text": text, "style": {"align": align, "borderWidth": border},
            }]})
        })
        .collect();
    let report: Report = serde_json::from_value(json!({
        "name": "margins",
        "page": {"size": "A4", "margins": [40, 40, 40, 40]},
        "bands": bands,
    }))
    .unwrap();
    let records: Vec<Record> = serde_json::from_value(json!([{"values": {}}])).unwrap();
    layout(&report, &records, Wrap::Emu)
        .unwrap()
        .pages
        .remove(0)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.001
}

fn all_bands(page: &Page, text: &str) -> Vec<TextLine> {
    let lines: Vec<TextLine> = page
        .lines
        .iter()
        .filter(|line| line.text() == text)
        .cloned()
        .collect();
    assert_eq!(lines.len(), BANDS.len(), "{text}");
    lines
}

#[test]
fn right_centre_and_left_text_keep_to_the_margin() {
    for x in [0.0, 100.0] {
        // A border moves both edges in by its inset.
        for (border, inset) in [(0.0, 0.0), (1.0, 2.0)] {
            let (start, end) = (LEFT + x + inset, END - inset);
            for line in all_bands(&page(x, "Total", "right", border), "Total") {
                assert!(
                    close(line.x + line.width, end),
                    "right {x} {border}: {line:?}"
                );
            }
            for line in all_bands(&page(x, "Total", "center", border), "Total") {
                let middle = line.x + line.width / 2.0;
                assert!(
                    close(middle, (start + end) / 2.0),
                    "centre {x} {border}: {line:?}"
                );
            }
            for line in all_bands(&page(x, "Total", "left", border), "Total") {
                assert!(close(line.x, start), "left {x} {border}: {line:?}");
            }
        }
    }
}

#[test]
fn long_text_wraps_at_the_margin() {
    for x in [0.0, 300.0] {
        for border in [0.0, 1.0] {
            let page = page(x, LONG, "left", border);
            assert!(page.lines.len() > BANDS.len(), "{x} {border}");
            for line in &page.lines {
                assert!(line.x + line.width <= END + 0.001, "{x} {border}: {line:?}");
            }
        }
    }
}

#[test]
fn text_that_starts_at_or_past_the_margin_prints_whole_from_its_start() {
    // With the margin at 555.28, the first x leaves no room at all.
    for x in [END - LEFT, END - LEFT + 30.0] {
        for align in ["left", "center", "right"] {
            let page = page(x, "kept whole", align, 0.0);
            for line in all_bands(&page, "kept whole") {
                assert!(close(line.x, LEFT + x), "{align} {x}: {line:?}");
            }
            assert_eq!(page.lines.len(), BANDS.len());
        }
    }
}
