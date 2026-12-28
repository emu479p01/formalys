//! Places the planned body, then the page bands, following how pdfmake places the reference's
//! document definition:
//!
//! * a planned page starts a new printed page, and may continue onto more of them;
//! * text in header, footer and detail bands runs from its start to the right page margin, not
//!   to the element's width (the reference gives page bands the whole paper, and detail bands the
//!   whole content width from any start);
//! * every tablix padding, the header's included, comes from the row style;
//! * a tablix row is at least its declared height *plus* padding, which the planner ignores.

use std::sync::Arc;

use crate::fonts::Family;
use crate::model::{
    Align, Element, ElementKind, Fit, Images, Orientation, PaperSize, Picture, Record, Report, Row,
    Style, Tablix, VerticalAlign,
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
    pub italic: bool,
    pub color: Rgb,
    pub size: f64,
}

pub type Rgb = [u8; 3];

const BLACK: Rgb = [0, 0, 0];
const BORDER_GREY: Rgb = [0x99, 0x99, 0x99];
const HEADER_FILL: &str = "#eeeeee";

/// `#rgb` or `#rrggbb`; anything else is no colour.
fn rgb(text: Option<&str>) -> Option<Rgb> {
    let hex = text?.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |part: &str| u8::from_str_radix(part, 16).ok();
    match hex.len() {
        3 => {
            let mut out = [0; 3];
            for (index, value) in out.iter_mut().enumerate() {
                *value = channel(&hex[index..=index])? * 17;
            }
            Some(out)
        }
        6 => Some([
            channel(&hex[..2])?,
            channel(&hex[2..4])?,
            channel(&hex[4..])?,
        ]),
        _ => None,
    }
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
    pub color: Rgb,
    /// Dash length of a dashed or dotted line.
    pub dash: Option<f64>,
}

/// A filled area behind text.
#[derive(Clone, Debug)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub color: Rgb,
}

#[derive(Clone, Debug)]
pub struct PlacedPicture {
    pub picture: Arc<Picture>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// The box a covering picture is cut to: x, y, width, height.
    pub clip: Option<[f64; 4]>,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub width: f64,
    pub height: f64,
    pub lines: Vec<TextLine>,
    pub rules: Vec<Rule>,
    pub areas: Vec<Area>,
    pub pictures: Vec<PlacedPicture>,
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

/// The packed text of one table cell.
struct Cell {
    lines: Vec<Packed>,
    style: TextStyle,
    align: Align,
    paint: Paint,
    fill: Option<Rgb>,
}

/// How glyphs are drawn, apart from their shape.
#[derive(Clone, Copy)]
struct Paint {
    color: Rgb,
    italic: bool,
}

impl Paint {
    fn of(style: Option<&Style>) -> Self {
        Self {
            color: style.and_then(|s| rgb(s.color.as_deref())).unwrap_or(BLACK),
            italic: style.and_then(|s| s.italic) == Some(true),
        }
    }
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
        let named =
            |name: &str| Family::from_name(name).or_else(|| self.report.fonts.get(name).copied());
        let default = self
            .report
            .default_font
            .as_deref()
            .and_then(named)
            .unwrap_or(Family::Roboto);
        TextStyle {
            family: style
                .and_then(|s| s.font_family.as_deref())
                .and_then(named)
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
            areas: Vec::new(),
            pictures: Vec::new(),
        });
        self.sections.push(section);
    }

    /// The room and alignment of band text whose element starts at `x` on the page: up to the
    /// right page margin, less a border inset on both sides. Text that starts at the margin or
    /// past it has no room to keep, so it prints whole from its start, unwrapped and on the left.
    fn text_room(&self, x: f64, inset: f64, align: Align) -> (f64, Align) {
        let room = self.width - self.margins[1] - x - 2.0 * inset;
        if room > EPSILON {
            (room, align)
        } else {
            (f64::INFINITY, Align::Left)
        }
    }

    /// Records a packed line whose top left corner is `(x, y)` in a box `room` wide.
    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self,
        page: usize,
        line: &Packed,
        (x, y): (f64, f64),
        room: f64,
        align: Align,
        style: &TextStyle,
        paint: Paint,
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
                italic: paint.italic,
                color: paint.color,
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

    /// Draws a line or a rectangle at `(x, y)`.
    fn shape(&mut self, page: usize, element: &Element, (x, y): (f64, f64)) {
        let style = element.style.as_ref();
        let width = style.and_then(|s| s.border_width).unwrap_or(1.0);
        if width <= 0.0 {
            return;
        }
        let color = style
            .and_then(|s| rgb(s.border_color.as_deref()))
            .unwrap_or(BLACK);
        let dash = match style.and_then(|s| s.border_style.as_deref()) {
            Some("dashed") => Some(5.0),
            Some("dotted") => Some(1.0),
            _ => None,
        };
        let (right, bottom) = (x + element.width, y + element.height);
        let mut rule = |x1, y1, x2, y2| {
            self.pages[page].rules.push(Rule {
                x1,
                y1,
                x2,
                y2,
                width,
                color,
                dash,
            });
        };
        if element.kind == ElementKind::Line {
            rule(x, y, right, bottom);
        } else {
            rule(x, y, right, y);
            rule(right, y, right, bottom);
            rule(right, bottom, x, bottom);
            rule(x, bottom, x, y);
        }
    }

    /// Places an image element in its box. A picture that cannot be shown
    /// prints the reason, as the reference does.
    fn picture(
        &mut self,
        page: usize,
        element: &Element,
        (x, y): (f64, f64),
        images: Option<&Images>,
    ) {
        let found = images.and_then(|list| list.get(&element.id));
        let picture = match found {
            Some(Ok(picture)) => picture.clone(),
            other => {
                let reason = match other {
                    Some(Err(reason)) => reason.as_str(),
                    _ => "image source is not configured",
                };
                let style = TextStyle {
                    size: 8.0,
                    ..self.style(None, 8.0, false)
                };
                let paint = Paint {
                    color: [0xb4, 0x23, 0x18],
                    italic: false,
                };
                let mut top = y;
                // One line at least; further lines only inside the element's box,
                // so the notice never runs over what follows.
                let room = element.width.max(220.0);
                let text = format!("[Image unavailable: {reason}]");
                for line in wrap_text(&text, &style, room, self.wrap) {
                    if top > y && top + line.height > y + element.height {
                        break;
                    }
                    self.place(page, &line, (x, top), room, Align::Left, &style, paint);
                    top += line.height;
                }
                return;
            }
        };
        let layout = element.image.clone().unwrap_or_default();
        let (natural_w, natural_h) = (f64::from(picture.width), f64::from(picture.height));
        let (box_w, box_h) = (element.width, element.height);
        let fit = layout.fit.unwrap_or(Fit::Contain);
        let (width, height) = match fit {
            Fit::Stretch => (box_w, box_h),
            Fit::Original => (natural_w, natural_h),
            Fit::Contain => {
                let scale = f64::min(box_w / natural_w, box_h / natural_h);
                (natural_w * scale, natural_h * scale)
            }
            Fit::Cover => {
                let scale = f64::max(box_w / natural_w, box_h / natural_h);
                (natural_w * scale, natural_h * scale)
            }
        };
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let default_across = if fit == Fit::Cover {
            Align::Center
        } else {
            Align::Left
        };
        let across = match layout.horizontal_align.unwrap_or(default_across) {
            Align::Left => 0.0,
            Align::Center => 0.5,
            Align::Right => 1.0,
        };
        let default_down = if fit == Fit::Cover {
            VerticalAlign::Middle
        } else {
            VerticalAlign::Top
        };
        let down = match layout.vertical_align.unwrap_or(default_down) {
            VerticalAlign::Top => 0.0,
            VerticalAlign::Middle => 0.5,
            VerticalAlign::Bottom => 1.0,
        };
        self.pages[page].pictures.push(PlacedPicture {
            picture,
            x: x + (box_w - width) * across,
            y: y + if fit == Fit::Original {
                0.0
            } else {
                (box_h - height) * down
            },
            width,
            height,
            clip: (fit == Fit::Cover).then_some([x, y, box_w, box_h]),
        });
    }

    /// The border drawn around a text element, and how far its text moves in.
    fn text_box(&mut self, page: usize, element: &Element, at: (f64, f64)) -> f64 {
        let boxed = element.style.as_ref().is_some_and(|s| {
            s.border_style.as_deref() != Some("none") && s.border_width.is_some_and(|w| w > 0.0)
        });
        if !boxed {
            return 0.0;
        }
        let mut frame = element.clone();
        frame.kind = ElementKind::Rect;
        self.shape(page, &frame, at);
        2.0
    }

    fn freeform(&mut self, unit: &Unit, cursor: &mut Cursor) {
        let report = self.report;
        let band = match unit.source {
            None => &report.bands[unit.band],
            Some(source) => &report.line_sources[source].bands[unit.band],
        };
        let records = self.records;
        let data = &records[unit.record];
        let (row, images) = match (unit.source, unit.line) {
            (Some(source), Some(line)) => (
                &data.lines[source][line],
                data.line_images.get(source).and_then(|list| list.get(line)),
            ),
            _ => (&data.values, Some(&data.images)),
        };
        let left = self.margins[3];
        for element in &band.elements {
            let at = (left + element.x, cursor.y + element.y);
            match element.kind {
                ElementKind::Line | ElementKind::Rect => {
                    self.shape(cursor.page, element, at);
                    continue;
                }
                ElementKind::Image => {
                    self.picture(cursor.page, element, at, images);
                    continue;
                }
                ElementKind::Text | ElementKind::Field => {}
            }
            let style = self.style(element.style.as_ref(), 10.0, false);
            let paint = Paint::of(element.style.as_ref());
            let align = element.style.as_ref().and_then(|s| s.align);
            let text = Self::element_text(element, Some(row));
            let inset = self.text_box(cursor.page, element, at);
            // Each element is a detached block: it starts from the band's position and leaves
            // the cursor alone. The element's own y does not reduce the space left.
            let (mut page, mut y) = (cursor.page, cursor.y + element.y + inset);
            let mut used = cursor.y;
            let align = align.unwrap_or_default();
            let (room, align) = self.text_room(left + element.x, inset, align);
            for line in wrap_text(text, &style, room, self.wrap) {
                if line.height > cursor.bottom - used + EPSILON {
                    let mut moved = Cursor { page, ..*cursor };
                    self.next_page(&mut moved);
                    (page, y, used) = (moved.page, moved.y, moved.y);
                }
                let at = (left + element.x + inset, y);
                self.place(page, &line, at, room, align, &style, paint);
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
    fn table_cells(&self, table: &Tablix, widths: &[f64], row: Option<&Row>) -> TableRow {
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
            .zip(widths)
            .map(|(column, width)| {
                let text = match row {
                    Some(row) => row.get(&column.field).map_or("", String::as_str),
                    None => column.label.as_deref().unwrap_or(&column.field),
                };
                let style_of = self.style(style, 9.0, header);
                let lines = wrap_text(text, &style_of, *width, self.wrap);
                height = f64::max(height, lines.iter().map(|l| l.height).sum());
                let align = column.align.or(style.and_then(|s| s.align));
                Cell {
                    lines,
                    style: style_of,
                    align: align.unwrap_or_default(),
                    paint: Paint::of(style),
                    fill: rgb(style
                        .and_then(|s| s.background_color.as_deref())
                        .or(header.then_some(HEADER_FILL))),
                }
            })
            .collect();
        TableRow {
            cells,
            content: height,
        }
    }

    /// Draws one row at the cursor. `top_border` is set for the header row.
    fn table_row(
        &mut self,
        table: &Tablix,
        widths: &[f64],
        row: &TableRow,
        top_border: bool,
        cursor: &mut Cursor,
    ) {
        let padding = table
            .row_style
            .as_ref()
            .and_then(|s| s.padding)
            .unwrap_or(4.0);
        let border = table.border.as_ref().and_then(|b| b.width).unwrap_or(0.5);
        let left = self.margins[3];
        let end = left
            + border
            + widths
                .iter()
                .map(|width| width + 2.0 * padding + border)
                .sum::<f64>();
        let top = cursor.y;
        let content_top = top + if top_border { border } else { 0.0 } + padding;
        let bottom = content_top + row.content + padding + border;
        let page = cursor.page;
        let color = table
            .border
            .as_ref()
            .and_then(|b| rgb(b.color.as_deref()))
            .unwrap_or(BORDER_GREY);
        let rule = |x1, y1, x2, y2| Rule {
            x1,
            y1,
            x2,
            y2,
            width: border,
            color,
            dash: None,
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
        for (&width, cell) in widths.iter().zip(&row.cells) {
            if let Some(color) = cell.fill {
                self.pages[page].areas.push(Area {
                    x: x + border,
                    y: top + if top_border { border } else { 0.0 },
                    width: width + 2.0 * padding,
                    height: bottom - border - top - if top_border { border } else { 0.0 },
                    color,
                });
            }
            if border > 0.0 {
                let at = x + border / 2.0;
                self.pages[page].rules.push(rule(at, top, at, bottom));
            }
            let mut y = content_top;
            for line in &cell.lines {
                let at = (x + border + padding, y);
                self.place(page, line, at, width, cell.align, &cell.style, cell.paint);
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

    /// Columns without a width share what the others leave of the page.
    fn column_widths(&self, table: &Tablix, padding: f64, border: f64) -> Vec<f64> {
        let [_, right, _, left] = self.margins;
        let open = table.columns.iter().filter(|c| c.width.is_none()).count();
        let taken: f64 = table
            .columns
            .iter()
            .map(|c| c.width.unwrap_or(0.0) + 2.0 * padding + border)
            .sum::<f64>()
            + border;
        let share = ((self.width - left - right - taken) / open.max(1) as f64).max(10.0);
        table
            .columns
            .iter()
            .map(|c| c.width.unwrap_or(share))
            .collect()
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
        let widths = self.column_widths(table, padding, border);
        let header = self.table_cells(table, &widths, None);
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
        self.table_row(table, &widths, &header, true, cursor);
        for unit in units {
            let data = &self.records[unit.record];
            let row = match (unit.source, unit.line) {
                (Some(source), Some(line)) => &data.lines[source][line],
                _ => &data.values,
            };
            let cells = self.table_cells(table, &widths, Some(row));
            let block = padding + cells.content + padding + border;
            if block > cursor.bottom - cursor.y + EPSILON {
                if block > body - header_block + EPSILON {
                    return Err(too_tall(block, body - header_block));
                }
                self.next_page(cursor);
                self.table_row(table, &widths, &header, true, cursor);
            }
            self.table_row(table, &widths, &cells, false, cursor);
        }
        Ok(())
    }

    /// Header and footer bands, once the number of printed pages is known. Each block is only as
    /// tall as the margin it sits in, and from the first line of an element that does not fit,
    /// the rest of it is dropped.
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
                        let x = left + element.x;
                        let at = (x, area_top + y + element.y);
                        match element.kind {
                            ElementKind::Line | ElementKind::Rect => {
                                self.shape(index, element, at);
                                continue;
                            }
                            ElementKind::Image => {
                                self.picture(index, element, at, record.map(|r| &r.images));
                                continue;
                            }
                            ElementKind::Text | ElementKind::Field => {}
                        }
                        let style = self.style(element.style.as_ref(), 10.0, false);
                        let paint = Paint::of(element.style.as_ref());
                        let align = element.style.as_ref().and_then(|s| s.align);
                        let text = Self::element_text(element, record.map(|r| &r.values));
                        // Page numbers are written into literal text only, never into data.
                        let numbered;
                        let text = if element.kind == ElementKind::Text || element.numbered {
                            numbered = text
                                .replace("{page}", &number.to_string())
                                .replace("{pages}", &count.to_string());
                            numbered.as_str()
                        } else {
                            text
                        };
                        let inset = self.text_box(index, element, at);
                        let (room, align) = self.text_room(x, inset, align.unwrap_or_default());
                        let mut line_top = y + element.y + inset;
                        for line in wrap_text(text, &style, room, self.wrap) {
                            if line.height > area_height - line_top + EPSILON {
                                break;
                            }
                            let at = (x + inset, area_top + line_top);
                            self.place(index, &line, at, room, align, &style, paint);
                            line_top += line.height;
                        }
                    }
                    y += band.height;
                }
            }
        }
    }

    /// The note after the last body item, on a further page if it does not fit.
    fn note(&mut self, text: &str, cursor: &mut Cursor) {
        let [_, right, _, left] = self.margins;
        let room = self.width - left - right;
        let style = self.style(None, 10.0, false);
        let paint = Paint {
            color: BLACK,
            italic: true,
        };
        cursor.y += 8.0;
        for line in wrap_text(text, &style, room, self.wrap) {
            if line.height > cursor.bottom - cursor.y + EPSILON {
                self.next_page(cursor);
            }
            let at = (left, cursor.y);
            self.place(cursor.page, &line, at, room, Align::Left, &style, paint);
            cursor.y += line.height;
        }
    }
}

/// Lays the report out with the bundled fonts.
pub fn layout(report: &Report, records: &[Record], wrap: Wrap) -> Result<Layout, Error> {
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
        if section + 1 == planned.len()
            && let Some(note) = &report.note
        {
            engine.note(note, &mut cursor);
        }
    }
    engine.page_bands(&planned);
    Ok(Layout {
        planned,
        pages: engine.pages,
    })
}
