//! Page planning. The cases and expected numbers are the `planReportPages` tests of
//! EmuFramework 1.4.8 (`packages/server/test/reports.test.ts`).

use formalys_report::{Error, PagePlan, Record, Report, plan};
use serde_json::{Value, json};

fn report(value: Value) -> Report {
    serde_json::from_value(value).unwrap()
}

/// `count` records without child rows.
fn records(count: usize) -> Vec<Record> {
    (0..count).map(|_| Record::default()).collect()
}

/// One record with `count` child rows in its only line source.
fn with_lines(count: usize) -> Vec<Record> {
    vec![Record {
        lines: vec![vec![Default::default(); count]],
        ..Default::default()
    }]
}

fn counts(pages: &[PagePlan]) -> Vec<usize> {
    pages.iter().map(|page| page.units.len()).collect()
}

fn used(pages: &[PagePlan]) -> Vec<f64> {
    pages.iter().map(|page| page.used_height).collect()
}

/// A4 with margins that leave exactly 100pt of height.
fn narrow(bands: Value) -> Report {
    report(json!({ "page": { "size": "A4", "margins": [371, 40, 371, 40] }, "bands": bands }))
}

#[test]
fn fits_twenty_11pt_rows_into_100pt_bodies_as_9_9_2() {
    let pages = plan(
        &narrow(json!([{ "kind": "detail", "height": 11 }])),
        &records(20),
    )
    .unwrap();
    assert_eq!(counts(&pages), [9, 9, 2]);
    assert_eq!(used(&pages), [99.0, 99.0, 22.0]);
}

#[test]
fn reserves_first_and_last_page_bands_only_where_they_show() {
    let bands = json!([
        { "kind": "header", "displayOn": "firstPage", "height": 10 },
        { "kind": "detail", "height": 10 },
        { "kind": "footer", "displayOn": "lastPage", "height": 10 }
    ]);
    let pages = plan(&narrow(bands), &records(10)).unwrap();
    let heights: Vec<_> = pages
        .iter()
        .map(|p| (p.header_height, p.footer_height, p.body_height))
        .collect();
    assert_eq!(heights, [(10.0, 0.0, 90.0), (0.0, 10.0, 90.0)]);
    assert_eq!(counts(&pages), [9, 1]);
}

#[test]
fn adds_up_every_visible_footer_including_legacy_page_footers() {
    let bands = json!([
        { "kind": "detail", "height": 10 },
        { "kind": "footer", "displayOn": "firstPage", "height": 5 },
        { "kind": "pageFooter", "height": 10 },
        { "kind": "footer", "displayOn": "lastPage", "height": 20 }
    ]);
    let pages = plan(&narrow(bands), &records(10)).unwrap();
    let footers: Vec<_> = pages.iter().map(|p| p.footer_height).collect();
    assert_eq!(footers, [15.0, 30.0]);
    assert_eq!(counts(&pages), [8, 2]);
}

#[test]
fn breaks_the_sales_order_geometry_between_line_18_and_19() {
    let order = report(json!({
        "page": { "size": "A4", "margins": [30, 30, 30, 30] },
        "bands": [
            { "kind": "header", "displayOn": "everyPage", "height": 224 },
            { "kind": "footer", "displayOn": "lastPage", "height": 150 }
        ],
        "lineSources": [{ "bands": [{ "kind": "detail", "layout": "freeform", "height": 22 }] }]
    }));
    assert_eq!(counts(&plan(&order, &with_lines(18)).unwrap()), [18]);
    let pages = plan(&order, &with_lines(19)).unwrap();
    let bodies: Vec<_> = pages
        .iter()
        .map(|p| (p.body_height, p.units.len()))
        .collect();
    assert_eq!(bodies, [(558.0, 18), (408.0, 1)]);
}

#[test]
fn takes_body_height_from_the_paper_and_orientation() {
    for (size, orientation, height) in [
        ("A4", "portrait", 842.0),
        ("A4", "landscape", 595.0),
        ("Letter", "portrait", 792.0),
        ("Letter", "landscape", 612.0),
    ] {
        let bands = json!([
            { "kind": "header", "displayOn": "everyPage", "height": 10 },
            { "kind": "detail", "height": 10 },
            { "kind": "footer", "displayOn": "everyPage", "height": 20 }
        ]);
        let page = json!({ "size": size, "orientation": orientation, "margins": [30, 40, 50, 40] });
        let pages = plan(
            &report(json!({ "page": page, "bands": bands })),
            &records(1),
        )
        .unwrap();
        assert_eq!(pages[0].body_height, height - 30.0 - 50.0 - 10.0 - 20.0);
    }
}

#[test]
fn counts_the_tablix_header_again_after_a_planned_break() {
    let tablix = json!({
        "page": { "size": "A4", "margins": [311, 40, 311, 40] },
        "bands": [],
        "lineSources": [{ "bands": [{
            "kind": "detail", "layout": "tablix", "height": 99,
            "tablix": { "headerHeight": 20, "rowHeight": 60, "columns": [{ "field": "qty", "width": 100 }] }
        }] }]
    });
    let pages = plan(&report(tablix), &with_lines(5)).unwrap();
    assert_eq!(counts(&pages), [3, 2]);
    assert_eq!(used(&pages), [200.0, 140.0]);
}

#[test]
fn refuses_a_band_taller_than_the_body() {
    let bands = json!([{ "kind": "detail", "height": 101 }]);
    let error = plan(&narrow(bands), &records(1)).unwrap_err();
    assert!(matches!(error, Error::CannotFit { .. }));
    assert!(
        error
            .to_string()
            .contains("requires 101pt, available 100pt"),
        "{error}"
    );
}

#[test]
fn an_empty_result_still_has_one_page() {
    let bands = json!([{ "kind": "detail", "height": 10 }]);
    let pages = plan(&narrow(bands), &[]).unwrap();
    assert_eq!(counts(&pages), [0]);
}
