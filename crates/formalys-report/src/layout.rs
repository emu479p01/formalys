//! Places the planned body, then the page bands, following how pdfmake places the reference's
//! document definition:
//!
//! * a planned page starts a new printed page, and may continue onto more of them;
//! * freeform text wraps at the right page margin, not at the element's width;
//! * every tablix padding, the header's included, comes from the row style;
//! * a tablix row is at least its declared height *plus* padding, which the planner ignores.

use crate::fonts::Family;
use crate::model::{
    Align, BandKind, Element, ElementKind, Orientation, PaperSize, Record, Report, Row, Style,
    Tablix,
};
use crate::plan::{DEFAULT_MARGINS, PagePlan, Unit, displays_on, footer_bands, header_bands, plan};
use crate::text::{Packed, TextStyle, wrap_text};
use crate::{Error, Wrap};

/// Comparisons of summed heights must not fail by rounding.
const EPSILON: f64 = 1e-9;

#[derive(Clone, Debug)]
pub struct Span {
    pub x: f64,
    pub text: String,
    pub family: Family,
    pub bold: bool,
    pub size: f64,
}

#[derive(Clone, Debug)]
pub struct TextLine {
    pub x: f64,
    pub baseline: f64,
    /// Width without the leading and trailing spaces.
    pub width: f64,
    pub height: f64,
    pub spans: Vec<Span>,
}

impl TextLine {
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

/// A straight table border.
#[derive(Clone, Debug)]
pub struct Rule {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub width: f64,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub width: f64,
    pub height: f64,
    pub lines: Vec<TextLine>,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug)]
pub struct Layout {
    pub planned: Vec<PagePlan>,
    pub pages: Vec<Page>,
}

fn paper(report: &Report) -> (f64, f64) {
    let page = report.page.as_ref();
    let (width, height) = match page.and_then(|p| p.size).unwrap_or(PaperSize::A4) {
        PaperSize::A3 => (841.89, 1190.55),
        PaperSize::A4 => (595.28, 841.89),
        PaperSize::A5 => (419.53, 595.28),
        PaperSize::Letter => (612.0, 792.0),
        PaperSize::Legal => (612.0, 1008.0),
        PaperSize::Custom => (
            page.and_then(|p| p.width).unwrap_or(595.0),
            page.and_then(|p| p.height).unwrap_or(842.0),
        ),
    };
    // The reference always names an orientation (portrait by default) and pdfmake turns the
    // paper to suit it, even a custom size. The planner does not do this.
    let (short, long) = (f64::min(width, height), f64::max(width, height));
    match page.and_then(|p| p.orientation) {
        Some(Orientation::Landscape) => (long, short),
        _ => (short, long),
    }
}

fn check_supported(report: &Report) -> Result<(), Error> {
    let italic = |style: Option<&Style>| style.is_some_and(|s| s.italic == Some(true));
    // The reference moves boxed text, so leaving the box out would also misplace the text.
    let boxed = |style: Option<&Style>| {
        style.is_some_and(|s| {
            s.border_style.as_deref() != Some("none") && s.border_width.is_some_and(|w| w != 0.0)
        })
    };
    let own = report.bands.iter().map(|b| (b.kind == BandKind::Detail, b));
    let lines = report.line_sources.iter().flat_map(|s| &s.bands);
    for (body, band) in own.chain(lines.map(|b| (true, b))) {
        // Page bands draw their elements even when marked as a tablix.
        if let Some(table) = band.table().filter(|_| body) {
            if table.columns.is_empty() || table.columns.iter().any(|c| c.width.is_none()) {
                return Err(Error::Unsupported("a tablix column without a width"));
            }
            if italic(table.header_style.as_ref()) || italic(table.row_style.as_ref()) {
                return Err(Error::Unsupported("italic text"));
            }
            continue;
        }
        for element in &band.elements {
            match element.kind {
                ElementKind::Image => return Err(Error::Unsupported("an image element")),
                ElementKind::Line => return Err(Error::Unsupported("a line element")),
                ElementKind::Rect => return Err(Error::Unsupported("a rect element")),
                ElementKind::Text | ElementKind::Field => {}
            }
            if italic(element.style.as_ref()) {
                return Err(Error::Unsupported("italic text"));
            }
            if boxed(element.style.as_ref()) {
                return Err(Error::Unsupported("a border around text"));
            }
        }
    }
    Ok(())
}

/// The packed text of one table cell.
struct Cell {
    lines: Vec<Packed>,
    style: TextStyle,
    align: Align,
}

/// A table row ready to draw: its cells and the height of its content.
struct TableRow {
    cells: Vec<Cell>,
    content: f64,
}

struct Engine<'a> {
    report: &'a Report,
    records: &'a [Record],
    wrap: Wrap,
    width: f64,
    height: f64,
    margins: [f64; 4],
    pages: Vec<Page>,
    /// The planned page each printed page belongs to.
    sections: Vec<usize>,
}

/// Body limits and write position on the printed pages of one planned page.
struct Cursor {
    section: usize,
    top: f64,
    bottom: f64,
    page: usize,
    y: f64,
}

impl Engine<'_> {
    fn style(&self, style: Option<&Style>, default_size: f64, bold: bool) -> TextStyle {
        let default = self
            .report
            .default_font
            .as_deref()
            .and_then(Family::from_name)
            .unwrap_or(Family::Roboto);
        TextStyle {
            family: style
                .and_then(|s| s.font_family.as_deref())
                .and_then(Family::from_name)
                .unwrap_or(default),
            size: style.and_then(|s| s.font_size).unwrap_or(default_size),
            bold: style.and_then(|s| s.bold).unwrap_or(bold),
        }
    }

    /// Makes sure `cursor.page + 1` exists, then moves to its top.
    fn next_page(&mut self, cursor: &mut Cursor) {
        cursor.page += 1;
        cursor.y = cursor.top;
        if cursor.page == self.pages.len() {
            self.add_page(cursor.section);
        }
    }

    fn add_page(&mut self, section: usize) {
        self.pages.push(Page {
            width: self.width,
            height: self.height,
            lines: Vec::new(),
            rules: Vec::new(),
        });
        self.sections.push(section);
    }

    /// Records a packed line whose top left corner is `(x, y)` in a box `room` wide.
    fn place(
        &mut self,
        page: usize,
        line: &Packed,
        (x, y): (f64, f64),
        room: f64,
        align: Align,
        style: &TextStyle,
    ) {
        let x = x + match align {
            Align::Left => 0.0,
            Align::Center => (room - line.width) / 2.0,
            Align::Right => room - line.width,
        };
        let spans: Vec<Span> = line
            .inlines
            .iter()
            .filter(|(_, inline)| !inline.text.is_empty())
            .map(|(offset, inline)| Span {
                x: x + offset,
                text: inline.text.clone(),
                family: inline.family,
                bold: style.bold,
                size: style.size,
            })
            .collect();
        if !spans.is_empty() {
            self.pages[page].lines.push(TextLine {
                x,
                baseline: y + line.ascender,
                width: line.width,
                height: line.height,
                spans,
            });
        }
    }

    fn element_text<'t>(element: &'t Element, row: Option<&'t Row>) -> &'t str {
        match (element.kind, &element.field) {
            (ElementKind::Field, Some(field)) => {
                row.and_then(|r| r.get(field)).map_or("", String::as_str)
            }
            _ => element.text.as_deref().unwrap_or(""),
        }
    }

    fn freeform(&mut self, unit: &Unit, cursor: &mut Cursor) {
        let band = match unit.source {
            None => &self.report.bands[unit.band],
            Some(source) => &self.report.line_sources[source].bands[unit.band],
        };
        let data = &self.records[unit.record];
        let row = match (unit.source, unit.line) {
            (Some(source), Some(line)) => &data.lines[source][line],
            _ => &data.values,
        };
        let [_, right, _, left] = self.margins;
        let room = self.width - left - right;
        for element in &band.elements {
            let style = self.style(element.style.as_ref(), 10.0, false);
            let align = element.style.as_ref().and_then(|s| s.align);
            let text = Self::element_text(element, Some(row));
            // Each element is a detached block: it starts from the band's position and leaves
            // the cursor alone. The element's own y does not reduce the space left.
            let (mut page, mut y) = (cursor.page, cursor.y + element.y);
            let mut used = cursor.y;
            for line in wrap_text(text, &style, room, self.wrap) {
                if line.height > cursor.bottom - used + EPSILON {
                    let mut moved = Cursor { page, ..*cursor };
                    self.next_page(&mut moved);
                    (page, y, used) = (moved.page, moved.y, moved.y);
                }
                let at = (left + element.x, y);
                self.place(page, &line, at, room, align.unwrap_or_default(), &style);
                y += line.height;
                used += line.height;
            }
        }
        if band.height > cursor.bottom - cursor.y + EPSILON {
            self.next_page(cursor);
        }
        cursor.y += band.height;
    }

    /// Packs the text of each cell. `row` is `None` for the header.
    fn table_cells(&self, table: &Tablix, row: Option<&Row>) -> TableRow {
        let header = row.is_none();
        let style = if header {
            table.header_style.as_ref()
        } else {
            table.row_style.as_ref()
        };
        let declared = if header {
            table.header_height.unwrap_or(20.0)
        } else {
            table.row_height.unwrap_or(18.0)
        };
        let mut height = declared;
        let cells = table
            .columns
            .iter()
            .map(|column| {
                let text = match row {
                    Some(row) => row.get(&column.field).map_or("", String::as_str),
                    None => column.label.as_deref().unwrap_or(&column.field),
                };
                let style_of = self.style(style, 9.0, header);
                let lines = wrap_text(text, &style_of, column.width.unwrap_or(0.0), self.wrap);
                height = f64::max(height, lines.iter().map(|l| l.height).sum());
                let align = column.align.or(style.and_then(|s| s.align));
                Cell {
                    lines,
                    style: style_of,
                    align: align.unwrap_or_default(),
                }
            })
            .collect();
        TableRow {
            cells,
            content: height,
        }
    }

    /// Draws one row at the cursor. `top_border` is set for the header row.
    fn table_row(&mut self, table: &Tablix, row: &TableRow, top_border: bool, cursor: &mut Cursor) {
        let padding = table
            .row_style
            .as_ref()
            .and_then(|s| s.padding)
            .unwrap_or(4.0);
        let border = table.border.as_ref().and_then(|b| b.width).unwrap_or(0.5);
        let left = self.margins[3];
        let end = left
            + border
            + table
                .columns
                .iter()
                .map(|c| c.width.unwrap_or(0.0) + 2.0 * padding + border)
                .sum::<f64>();
        let top = cursor.y;
        let content_top = top + if top_border { border } else { 0.0 } + padding;
        let bottom = content_top + row.content + padding + border;
        let page = cursor.page;
        let rule = |x1, y1, x2, y2| Rule {
            x1,
            y1,
            x2,
            y2,
            width: border,
        };
        if border > 0.0 {
            if top_border {
                let y = top + border / 2.0;
                self.pages[page].rules.push(rule(left, y, end, y));
            }
            let y = bottom - border / 2.0;
            self.pages[page].rules.push(rule(left, y, end, y));
        }
        let mut x = left;
        for (column, cell) in table.columns.iter().zip(&row.cells) {
            let width = column.width.unwrap_or(0.0);
            if border > 0.0 {
                let at = x + border / 2.0;
                self.pages[page].rules.push(rule(at, top, at, bottom));
            }
            let mut y = content_top;
            for line in &cell.lines {
                let at = (x + border + padding, y);
                self.place(page, line, at, width, cell.align, &cell.style);
                y += line.height;
            }
            x += border + 2.0 * padding + width;
        }
        if border > 0.0 {
            let at = x + border / 2.0;
            self.pages[page].rules.push(rule(at, top, at, bottom));
        }
        cursor.y = bottom;
    }

    /// The consecutive rows of one tablix on one planned page, with its header repeated on
    /// every printed page they reach.
    fn table(&mut self, units: &[Unit], cursor: &mut Cursor) -> Result<(), Error> {
        let first = &units[0];
        let report = self.report;
        let band = match first.source {
            None => &report.bands[first.band],
            Some(source) => &report.line_sources[source].bands[first.band],
        };
        let Some(table) = band.table() else {
            return Ok(());
        };
        let padding = table
            .row_style
            .as_ref()
            .and_then(|s| s.padding)
            .unwrap_or(4.0);
        let border = table.border.as_ref().and_then(|b| b.width).unwrap_or(0.5);
        let header = self.table_cells(table, None);
        let header_block = border + padding + header.content + padding + border;
        let too_tall = |required, available| Error::CannotFit {
            report: report.name.clone(),
            item: "a tablix row",
            required,
            available,
        };
        let body = cursor.bottom - cursor.top;
        if header_block > body + EPSILON {
            return Err(too_tall(header_block, body));
        }
        if header_block > cursor.bottom - cursor.y + EPSILON {
            self.next_page(cursor);
        }
        self.table_row(table, &header, true, cursor);
        for unit in units {
            let data = &self.records[unit.record];
            let row = match (unit.source, unit.line) {
                (Some(source), Some(line)) => &data.lines[source][line],
                _ => &data.values,
            };
            let cells = self.table_cells(table, Some(row));
            let block = padding + cells.content + padding + border;
            if block > cursor.bottom - cursor.y + EPSILON {
                if block > body - header_block + EPSILON {
                    return Err(too_tall(block, body - header_block));
                }
                self.next_page(cursor);
                self.table_row(table, &header, true, cursor);
            }
            self.table_row(table, &cells, false, cursor);
        }
        Ok(())
    }

    /// Header and footer bands, once the number of printed pages is known. Their text wraps at
    /// the right edge of the paper. Each block is only as tall as the margin it sits in, and
    /// from the first line of an element that does not fit, the rest of it is dropped.
    fn page_bands(&mut self, planned: &[PagePlan]) {
        let [top, _, bottom, left] = self.margins;
        let count = self.pages.len();
        let report = self.report;
        let headers = header_bands(report).collect::<Vec<_>>();
        let footers = footer_bands(report).collect::<Vec<_>>();
        for index in 0..count {
            let number = index + 1;
            let section = &planned[self.sections[index]];
            let header_area = top + section.header_height;
            let footer_area = bottom + section.footer_height;
            // Bands, where the area starts and ends on the page, where the first band starts
            // inside it, and the record whose values they print.
            for (bands, area_top, area_height, mut y, record) in [
                (&headers, 0.0, header_area, top, self.records.first()),
                (
                    &footers,
                    self.height - footer_area,
                    footer_area,
                    0.0,
                    self.records.last(),
                ),
            ] {
                for band in bands.iter().filter(|b| displays_on(b, number, count)) {
                    for element in &band.elements {
                        let style = self.style(element.style.as_ref(), 10.0, false);
                        let align = element.style.as_ref().and_then(|s| s.align);
                        let text = Self::element_text(element, record.map(|r| &r.values));
                        let x = left + element.x;
                        let room = self.width - x;
                        let mut line_top = y + element.y;
                        for line in wrap_text(text, &style, room, self.wrap) {
                            if line.height > area_height - line_top + EPSILON {
                                break;
                            }
                            let at = (x, area_top + line_top);
                            self.place(index, &line, at, room, align.unwrap_or_default(), &style);
                            line_top += line.height;
                        }
                    }
                    y += band.height;
                }
            }
        }
    }
}

/// Lays the report out with the bundled fonts.
pub fn layout(report: &Report, records: &[Record], wrap: Wrap) -> Result<Layout, Error> {
    check_supported(report)?;
    let planned = plan(report, records)?;
    let (width, height) = paper(report);
    let mut engine = Engine {
        report,
        records,
        wrap,
        width,
        height,
        margins: report
            .page
            .as_ref()
            .and_then(|p| p.margins)
            .unwrap_or(DEFAULT_MARGINS),
        pages: Vec::new(),
        sections: Vec::new(),
    };
    for (section, page) in planned.iter().enumerate() {
        let top = engine.margins[0] + page.header_height;
        let mut cursor = Cursor {
            section,
            top,
            bottom: height - engine.margins[2] - page.footer_height,
            page: engine.pages.len(),
            y: top,
        };
        engine.add_page(section);
        let mut units = page.units.as_slice();
        while let Some(first) = units.first() {
            match first.group {
                None => {
                    engine.freeform(first, &mut cursor);
                    units = &units[1..];
                }
                Some(group) => {
                    let count = units.iter().take_while(|u| u.group == Some(group)).count();
                    engine.table(&units[..count], &mut cursor)?;
                    units = &units[count..];
                }
            }
        }
    }
    engine.page_bands(&planned);
    Ok(Layout {
        planned,
        pages: engine.pages,
    })
}
