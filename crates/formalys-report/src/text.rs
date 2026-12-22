//! Line breaking as the reference does it (pdfmake 0.3 `TextBreaker`, `TextInlines` and
//! `buildNextLine`): UAX #14 opportunities, greedy packing, and a character split for a word
//! wider than the line. UAX #14 gives no opportunity inside Thai text.

use unicode_linebreak::{BreakOpportunity, linebreaks};
use unicode_segmentation::UnicodeSegmentation;

use crate::Wrap;
use crate::fonts::{Face, Family, face};

#[derive(Clone, Debug)]
pub(crate) struct Inline {
    pub text: String,
    pub family: Family,
    pub width: f64,
    leading_cut: f64,
    trailing_cut: f64,
    line_end: bool,
    no_new_line: bool,
}

/// A packed line. `x` of an inline is relative to the line's left edge.
pub(crate) struct Packed {
    pub inlines: Vec<(f64, Inline)>,
    pub width: f64,
    pub height: f64,
    pub ascender: f64,
}

pub(crate) struct TextStyle {
    pub family: Family,
    pub size: f64,
    pub bold: bool,
}

fn is_thai(text: &str) -> bool {
    text.chars().any(|c| ('\u{0e00}'..='\u{0e7f}').contains(&c))
}

/// JavaScript's `\s`.
fn is_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// Splits by grapheme into runs of one family that has every character
/// (`reportTextRuns` in the reference). Empty text has no run, so it takes no line.
fn runs(text: &str, requested: Family) -> Vec<(String, Family)> {
    let (roboto, thai) = (Family::Roboto, Family::NotoSansThai);
    let mut runs: Vec<(String, Family)> = Vec::new();
    for segment in text.graphemes(true) {
        let candidates = if is_thai(segment) {
            [requested, thai, roboto]
        } else {
            [requested, roboto, thai]
        };
        let blank = segment.chars().all(is_space);
        let family = candidates
            .into_iter()
            .enumerate()
            .find(|(index, family)| {
                let face = face(*family, false);
                segment.chars().all(|c| is_space(c) || face.has(c)) || (blank && *index == 0)
            })
            .map_or(roboto, |(_, family)| family);
        match runs.last_mut() {
            Some((run, previous)) if *previous == family => run.push_str(segment),
            _ => runs.push((segment.to_string(), family)),
        }
    }
    runs
}

/// Words with a flag for a forced line end.
fn words(text: &str) -> Vec<(&str, bool)> {
    if text.is_empty() {
        return vec![("", false)];
    }
    let mut last = 0;
    linebreaks(text)
        .map(|(end, opportunity)| {
            let word = &text[last..end];
            last = end;
            let trimmed = word
                .strip_suffix("\r\n")
                .or_else(|| word.strip_suffix(['\n', '\r']));
            let forced = opportunity == BreakOpportunity::Mandatory && end < text.len();
            (trimmed.unwrap_or(word), forced || trimmed.is_some())
        })
        .collect()
}

fn measure(text: &str, family: Family, style: &TextStyle) -> f64 {
    face(family, style.bold).width(text, style.size)
}

fn inlines(text: &str, style: &TextStyle) -> Vec<Inline> {
    let runs = runs(text, style.family);
    let mut inlines: Vec<Inline> = Vec::new();
    let mut previous_word: Option<String> = None;
    for (index, (run, family)) in runs.iter().enumerate() {
        // pdfmake prints a tab as four spaces.
        let run = run.replace('\t', "    ");
        let words = words(&run);
        // A word split across two runs must not break between them.
        if let (Some(before), Some((first, _)), Some(inline)) =
            (&previous_word, words.first(), inlines.last_mut())
        {
            let joined = format!("{before}{first}");
            if linebreaks(&joined).count() <= 1 {
                inline.no_new_line = true;
            }
        }
        previous_word = match words.last() {
            Some((word, false)) if index + 1 < runs.len() => Some(word.to_string()),
            _ => None,
        };
        for (word, line_end) in words {
            let leading = &word[..word.len() - word.trim_start_matches(is_space).len()];
            let trailing = &word[word.trim_end_matches(is_space).len()..];
            let cut = |part: &str| {
                if part.is_empty() {
                    0.0
                } else {
                    measure(part, *family, style)
                }
            };
            inlines.push(Inline {
                text: word.to_string(),
                family: *family,
                width: measure(word, *family, style),
                leading_cut: cut(leading),
                trailing_cut: cut(trailing),
                line_end,
                no_new_line: false,
            });
        }
    }
    inlines
}

/// Byte offset at which to cut a word that is wider than `room`, keeping at least one piece.
fn split_point(inline: &Inline, style: &TextStyle, room: f64, wrap: Wrap) -> usize {
    let ends: Vec<usize> = match wrap {
        Wrap::Emu => inline
            .text
            .char_indices()
            .map(|(at, c)| at + c.len_utf8())
            .collect(),
        Wrap::Grapheme => inline
            .text
            .grapheme_indices(true)
            .map(|(at, g)| at + g.len())
            .collect(),
    };
    // The reference's binary search over piece counts, midpoints included.
    let (mut low, mut high, mut best) = (1, ends.len(), 1);
    while low <= high {
        let middle = (low + high) / 2;
        if measure(&inline.text[..ends[middle - 1]], inline.family, style) <= room {
            best = middle;
            low = middle + 1;
        } else {
            high = middle - 1;
        }
    }
    ends.get(best - 1).copied().unwrap_or(inline.text.len())
}

/// Breaks `text` into lines no wider than `max_width`, where it can.
pub(crate) fn wrap_text(text: &str, style: &TextStyle, max_width: f64, wrap: Wrap) -> Vec<Packed> {
    let mut queue = inlines(text, style);
    queue.reverse(); // The next inline is at the end.
    let mut lines = Vec::new();
    while !queue.is_empty() {
        let mut line: Vec<(f64, Inline)> = Vec::new();
        let (mut total, mut leading, mut trailing) = (0.0, 0.0, 0.0);
        let mut forced_end = false;
        let mut must_continue = false;
        while let Some(next) = queue.last() {
            let fits = line.is_empty()
                || (!forced_end && {
                    let (mut width, mut cut) = (next.width, next.trailing_cut);
                    if next.no_new_line {
                        for later in queue.iter().rev().skip(1) {
                            width += later.width;
                            cut += later.trailing_cut;
                            if !later.no_new_line {
                                break;
                            }
                        }
                    }
                    total + width - leading - cut <= max_width
                });
            if !fits && !must_continue {
                break;
            }
            let Some(mut inline) = queue.pop() else { break };
            let mut split = false;
            let room = max_width - (total - leading - trailing);
            if inline.text.chars().nth(1).is_some() && inline.width > room {
                let at = split_point(&inline, style, room, wrap);
                if at < inline.text.len() {
                    // Both halves keep the original's cuts and flags, as in the reference.
                    let mut rest = inline.clone();
                    rest.text = inline.text.split_off(at);
                    rest.width = measure(&rest.text, rest.family, style);
                    inline.width = measure(&inline.text, inline.family, style);
                    queue.push(rest);
                    split = true;
                }
            }
            if line.is_empty() {
                leading = inline.leading_cut;
            }
            trailing = inline.trailing_cut;
            forced_end |= inline.line_end;
            must_continue = inline.no_new_line && !split;
            let x = total - leading;
            total += inline.width;
            line.push((x, inline));
        }
        let largest = |metric: fn(&Face, f64) -> f64| {
            line.iter()
                .map(|(_, i)| metric(face(i.family, style.bold), style.size))
                .fold(0.0, f64::max)
        };
        lines.push(Packed {
            width: total - leading - trailing,
            height: largest(|f, size| f.line_height(size)),
            ascender: largest(|f, size| f.ascender * size),
            inlines: line,
        });
    }
    lines
}
