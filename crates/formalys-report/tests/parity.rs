//! Layout parity with the EmuFramework 1.4.8 renderer. Each `golden/<name>.json` is laid out
//! here and compared with `<name>.expected.json`, which `reference/generate.mts` captured from
//! the reference itself.
//!
//! One difference is on purpose: band text ends at the right page margin. The positions it
//! moves in `missing-glyphs`, `page-bands`, `sales-order` and `thai-wrap` are this engine's,
//! so regenerating those four files from the reference brings the old positions back.

use formalys_report::{Page, Record, Report, Wrap, layout};
use serde::Deserialize;

/// Points. The expected files are rounded to 0.001.
const TOLERANCE: f64 = 0.002;

#[derive(Deserialize)]
struct Fixture {
    report: Report,
    records: Vec<Record>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Planned {
    header_height: f64,
    footer_height: f64,
    body_height: f64,
    used_height: f64,
    units: usize,
}

#[derive(Deserialize)]
struct Line {
    x: f64,
    baseline: f64,
    width: f64,
    height: f64,
    text: String,
}

#[derive(Deserialize)]
struct ExpectedPage {
    lines: Vec<Line>,
    horizontal: Vec<f64>,
    vertical: Vec<f64>,
}

#[derive(Deserialize)]
struct Expected {
    planned: Vec<Planned>,
    pages: Vec<ExpectedPage>,
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= TOLERANCE
}

fn unique(mut values: Vec<f64>) -> Vec<f64> {
    values.sort_by(f64::total_cmp);
    values.dedup_by(|a, b| close(*a, *b));
    values
}

fn compare_page(name: &str, number: usize, page: &Page, expected: &ExpectedPage) {
    let mut lines: Vec<_> = page.lines.iter().collect();
    lines.sort_by(|a, b| a.baseline.total_cmp(&b.baseline).then(a.x.total_cmp(&b.x)));
    for (index, (actual, want)) in lines.iter().zip(&expected.lines).enumerate() {
        let same = actual.text() == want.text
            && close(actual.x, want.x)
            && close(actual.baseline, want.baseline)
            && close(actual.width, want.width)
            && close(actual.height, want.height);
        assert!(
            same,
            "{name} page {number} line {index}:\n got x={} baseline={} width={} height={} {:?}\n want x={} baseline={} width={} height={} {:?}",
            actual.x,
            actual.baseline,
            actual.width,
            actual.height,
            actual.text(),
            want.x,
            want.baseline,
            want.width,
            want.height,
            want.text
        );
    }
    let got: Vec<_> = lines.iter().map(|l| (l.baseline, l.text())).collect();
    let want: Vec<_> = expected
        .lines
        .iter()
        .map(|l| (l.baseline, l.text.clone()))
        .collect();
    assert_eq!(
        lines.len(),
        expected.lines.len(),
        "{name} page {number} line count\n{got:?}\n{want:?}"
    );
    let horizontal = unique(
        page.rules
            .iter()
            .filter(|r| r.y1 == r.y2)
            .map(|r| r.y1)
            .collect(),
    );
    let vertical = unique(
        page.rules
            .iter()
            .filter(|r| r.x1 == r.x2)
            .map(|r| r.x1)
            .collect(),
    );
    for (axis, got, want) in [
        ("horizontal", horizontal, &expected.horizontal),
        ("vertical", vertical, &expected.vertical),
    ] {
        assert!(
            got.len() == want.len() && got.iter().zip(want).all(|(a, b)| close(*a, *b)),
            "{name} page {number} {axis} borders:\n got {got:?}\n want {want:?}"
        );
    }
}

fn check(name: &str) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");
    let read = |file: String| std::fs::read_to_string(format!("{dir}/{file}")).unwrap();
    let fixture: Fixture = serde_json::from_str(&read(format!("{name}.json"))).unwrap();
    let expected: Expected = serde_json::from_str(&read(format!("{name}.expected.json"))).unwrap();
    let result = layout(&fixture.report, &fixture.records, Wrap::Emu).unwrap();

    assert_eq!(
        result.planned.len(),
        expected.planned.len(),
        "{name} planned pages"
    );
    for (got, want) in result.planned.iter().zip(&expected.planned) {
        assert_eq!(got.units.len(), want.units, "{name} units per planned page");
        assert!(
            close(got.header_height, want.header_height)
                && close(got.footer_height, want.footer_height)
                && close(got.body_height, want.body_height)
                && close(got.used_height, want.used_height),
            "{name} planned heights"
        );
    }
    for (index, (page, want)) in result.pages.iter().zip(&expected.pages).enumerate() {
        compare_page(name, index + 1, page, want);
    }
    assert_eq!(
        result.pages.len(),
        expected.pages.len(),
        "{name} printed pages"
    );
}

#[test]
fn thai_and_mixed_text_wraps_where_the_reference_wraps() {
    check("thai-wrap");
}

#[test]
fn a_long_sales_order_spills_onto_the_same_extra_pages() {
    check("sales-order");
}

#[test]
fn page_bands_padding_and_two_line_sources_match() {
    check("page-bands");
}

#[test]
fn master_detail_on_small_custom_paper_matches() {
    check("master-detail");
}

#[test]
fn a_word_that_only_fits_without_its_space_is_split_like_the_reference() {
    check("word-edges");
}

#[test]
fn a_freeform_band_that_no_longer_fits_after_tall_rows_matches() {
    check("after-table");
}

#[test]
fn empty_text_takes_no_height() {
    check("empty-text");
}

#[test]
fn margin_text_is_clipped_and_tabs_expand_like_the_reference() {
    check("clipped-margins");
}

#[test]
fn characters_a_font_lacks_take_its_missing_glyph_width_like_the_reference() {
    check("missing-glyphs");
}
