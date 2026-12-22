//! Splitting a run that has no break opportunity, which is normal for Thai.

use formalys_report::{Record, Report, Wrap, layout};
use serde_json::json;

const TEXT: &str = "น้ำดื่มตราช้างขนาดใหญ่พิเศษบรรจุหกขวดต่อแพ็คผู้จำหน่ายทั่วประเทศญี่ปุ่นและกัมพูชา";

fn lines(width: u32, wrap: Wrap) -> Vec<String> {
    let report: Report = serde_json::from_value(json!({
        "bands": [],
        "lineSources": [{ "bands": [{ "kind": "detail", "layout": "tablix", "height": 18,
            "tablix": { "columns": [{ "field": "a", "label": "", "width": width }] } }] }]
    }))
    .unwrap();
    let row = [("a".to_string(), TEXT.to_string())].into();
    let record = Record {
        lines: vec![vec![row]],
        ..Default::default()
    };
    let result = layout(&report, &[record], wrap).unwrap();
    result.pages[0]
        .lines
        .iter()
        .map(|line| line.text())
        .collect()
}

/// Thai marks that sit above, below or after a consonant and cannot start a line.
fn starts_with_mark(line: &str) -> bool {
    line.starts_with(
        |c| matches!(c, '\u{0e31}' | '\u{0e33}'..='\u{0e3a}' | '\u{0e47}'..='\u{0e4e}'),
    )
}

#[test]
fn emu_wrapping_can_separate_a_mark_from_its_consonant() {
    // Documents the reference behaviour that `Wrap::Emu` keeps.
    let broken = (20..60).any(|w| lines(w, Wrap::Emu).iter().any(|l| starts_with_mark(l)));
    assert!(broken);
}

#[test]
fn grapheme_wrapping_never_starts_a_line_with_a_mark_and_keeps_all_text() {
    for width in 20..60 {
        let lines = lines(width, Wrap::Grapheme);
        assert!(lines.len() > 1);
        assert_eq!(lines.concat(), TEXT);
        assert!(
            !lines.iter().any(|l| starts_with_mark(l)),
            "{width}: {lines:?}"
        );
    }
}
