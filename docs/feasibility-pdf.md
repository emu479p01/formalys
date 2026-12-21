# Feasibility: Thai PDF reports in Rust

## Verdict

The gate passes. A pure Rust crate, `crates/formalys-report`, reproduces the page planner of
EmuFramework 1.4.8 and the printed layout of its pdfmake renderer, with real Thai shaping.
Line breaks, line positions, page counts and table borders match the reference on every
report that both sides could produce.

This is a feasibility slice, not a finished report engine. See [Gaps](#gaps) and
[Decisions needed](#decisions-needed).

## What was built

| Part | Choice |
| --- | --- |
| Shaping | `harfrust` (a Rust port of HarfBuzz) |
| PDF output | `krilla`, with font subsetting and `ActualText` for each glyph cluster |
| Line breaking | `unicode-linebreak` (UAX #14) and `unicode-segmentation` |
| Fonts | Roboto (from pdfmake 0.3.11) and Noto Sans Thai (from EmuFramework), both OFL 1.1, compiled into the binary |

`plan` splits the body into pages by declared heights. `layout` places shaped text. `render`
writes the PDF. Values arrive already formatted. The crate reads nothing at run time.

The crate is not yet a workspace member. Adding it takes `members` in the root `Cargo.toml`
and grows `Cargo.lock` from 111 to 189 packages. No runtime dependency is a `-sys` crate.

## Method

The reference is EmuFramework 1.4.8 (commit `767906e`) running under Node 24.23.0. It was only
read. `tests/reference/generate.mts` runs its `planReportPages` and `buildDocDefinition`,
captures the pages pdfmake lays out and writes them as expected data. The Rust tests compare:

- planned pages: header, footer, body and used height, and unit count;
- printed page count;
- every line: text, x, baseline, width and height, within 0.002 pt;
- horizontal and vertical table border positions.

Toolchain: rustc 1.100.1.

## Results

### Committed tests

24 tests pass, on the host target and on `x86_64-unknown-linux-musl`. `cargo fmt --check` and
`cargo clippy --all-targets -- -D warnings` are clean. These were run on a copy of the
committed tree with the crate added as a workspace member.

| File | Tests | Covers |
| --- | --- | --- |
| `tests/parity.rs` | 9 | reference comparison on the fixtures below |
| `tests/planner.rs` | 8 | planner cases, with numbers taken from the reference's `reports.test.ts` |
| `tests/pdf.rs` | 5 | page boxes, embedded subsets, `ActualText`, deterministic bytes, refused content |
| `tests/wrap.rs` | 2 | the two word-splitting modes |

The reference's own test suite was not run.

| Fixture | Planned pages | Printed pages | Text lines |
| --- | --- | --- | --- |
| thai-wrap | 1 | 1 | 34 |
| sales-order | 2 | 4 | 150 |
| page-bands | 5 | 9 | 255 |
| master-detail | 6 | 8 | 112 |
| word-edges | 1 | 1 | 16 |
| after-table | 2 | 3 | 23 |
| empty-text | 3 | 6 | 8 |
| clipped-margins | 1 | 1 | 7 |
| missing-glyphs | 1 | 1 | 26 |

15 deliberate faults were put into the layout and shaping code one at a time. The tests caught
all of them.

### Random reports compared with the reference

Both engines ran the same generated reports. The generators are not committed.

| Run | Reports | Identical | Different | Not comparable |
| --- | --- | --- | --- | --- |
| Thai and Latin text, tables, bands, paper sizes | 2000 | 1961 (8,821 pages, 396,946 lines) | 0 | 39 |
| Same, joined by invisible characters and unusual spaces | 800 | 788 (3,414 pages, 156,109 lines) | 0 | 12 |

"Not comparable": 50 reports have a table row taller than a page, which the reference drops
without a message and the port refuses. In one report the reference itself raised an error.

### Thai shaping

Measured on the four bundled faces, comparing HarfBuzz with fontkit and the two line breakers:

- UAX #14 break positions were identical on 4,075 strings.
- Widths of 227 Thai-only strings were identical in regular and bold.
- Of 168 Thai words compared glyph by glyph, 27 differ in glyph ids or offsets and none in
  advances. In 22, HarfBuzz splits SARA AM into two glyphs where fontkit keeps one. In 5, a
  tone mark over a tall consonant that also has a vowel below uses another variant.
- In a 48 pt sample rendered at 200 dpi, 550 of 291,819 pixels differ, all in tone marks over
  tall consonants. The two images look the same.

The tests use the bundled fonts, so they do not depend on the machine. The system Noto Sans
Thai was only inspected. It has the same version (2.000) and metrics but is not byte-identical.

### Page images

Both PDFs of each fixture were rendered with Ghostscript at 400 dpi. Page counts and paper
sizes are equal. Differing dark pixels:

- eight fixtures: 0% to 0.44%, at glyph and border edges;
- `missing-glyphs`: 9.7%, caused by a reference defect (below).

PDF sizes are within 17% of the reference's.

### Speed and size

Release builds, a four-column table with a long Thai column, on a shared 4-core machine:

| Rows | Printed pages | Layout | Render | PDF |
| --- | --- | --- | --- | --- |
| 1,000 (glibc) | 77 | 0.09 to 0.10 s | 0.15 s | 315 KB |
| 1,000 (static musl) | 77 | 0.13 to 0.14 s | 0.19 s | 315 KB |
| 5,000 (glibc) | 385 | 0.45 s | 0.73 s | 1.5 MB |

Under heavy load one musl run took 0.50 s for layout. A static musl binary that does nothing
but this is 4.7 MB.

## Reference behaviour that is reproduced

These are needed for matching output. Several look like defects.

Page layout:

- Each planned page starts a new printed page and can overflow onto more. Table rows print
  taller than planned because padding is added to the declared height.
- Table rows are not split. The header repeats, and can be left alone at the foot of a page.
- All table padding, including the header's, comes from `rowStyle.padding`, default 4.
- Custom paper is rotated to suit the orientation (portrait by default), while the planner
  uses it as declared.
- Header and footer text that does not fit in its margin is dropped.

Text placement:

- A freeform element's declared width is ignored. Text wraps at the right edge of the page
  content, or of the paper in headers and footers, so it can run off the page.
- **Right and center alignment also ignore the element width.** Right-aligned text at `x: 300`
  on A4 is placed past the right edge of the paper and does not print.

Word splitting and characters:

- A word wider than its line is cut between any two characters, which can separate a Thai
  mark from its consonant.
- There is no Thai dictionary, so Thai text without spaces has no break opportunity.
- A tab prints as four spaces.
- A character the font lacks prints the missing-glyph box at its width. This includes
  invisible ones: a zero width joiner or word joiner inside Latin text prints a box.
- A soft hyphen is invisible but keeps a hyphen's kerning with the glyph before it.

## Reference behaviour that is not reproduced

| Reference | Port |
| --- | --- |
| pdfkit records the missing glyph's width unscaled, so in Roboto the rest of the word shifts right by about 0.46 em and can overlap the next text | draws it at the measured width |
| a table row taller than a page disappears | returns `Error::CannotFit` |

`Wrap::Grapheme` is an opt-in mode that keeps Thai marks with their consonants. The default,
`Wrap::Emu`, matches the reference.

## Gaps

Not implemented. The first group returns `Error::Unsupported`:

- images, including attachment images;
- lines and rectangles;
- italics and borders on text elements;
- table columns without a width.

The second group is silently left out of the output:

- colours and backgrounds, including the grey table header fill;
- any other report field the model does not declare.

The third group is outside the crate so far:

- layout validation;
- value formatting (number, date, choice and reference fields);
- report parameters, the row limit and its truncation note;
- installed or custom fonts. Characters that neither Roboto nor Noto Sans Thai covers print as
  missing-glyph boxes.

Not verified:

- copy and search in PDF viewers. The `ActualText` entries were parsed and are correct.
  Ghostscript's text extraction ignores them and returns garbled Thai.
- words holding characters outside the Basic Multilingual Plane that need splitting. The
  reference splits UTF-16 units and the port splits characters.
- a CI run, and a build inside the final workspace.

## Decisions needed

1. Default word splitting: match the reference, or keep Thai marks with their consonants.
2. Element width and alignment: keep the reference's placement, or honour the declared width.
   Honouring it changes where existing reports wrap.
3. Planned pages differ from printed pages. Keep the reference's padding rules, or make the
   planner count padding.
4. Invisible characters that print a box: keep, or hide them.
5. Too-tall rows: keep the error, or split the row.

## Reproducing

```sh
cargo test -p formalys-report

# Regenerate expected data from an installed EmuFramework 1.4.8.
EMU_ROOT=/path/to/emu-framework \
  node --import "$EMU_ROOT/node_modules/tsx/dist/esm/index.mjs" \
  crates/formalys-report/tests/reference/generate.mts
```
