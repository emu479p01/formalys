//! Port of `planReportPages` from EmuFramework 1.4.8. Planning uses the declared band and row
//! heights only; text is not measured here.

use crate::Error;
use crate::model::{Band, BandKind, Display, Orientation, PageSetup, PaperSize, Record, Report};

/// One planned body item: a freeform band for one row, or one tablix row.
#[derive(Clone, Debug)]
pub struct Unit {
    /// `None` for the report's own detail bands, otherwise the line source.
    pub source: Option<usize>,
    /// Index into the bands of that source.
    pub band: usize,
    pub record: usize,
    /// Child row, when the unit comes from a line source.
    pub line: Option<usize>,
    /// Rows of one tablix share a group and, on one page, one header.
    pub group: Option<usize>,
    pub height: f64,
    pub header_height: f64,
}

#[derive(Clone, Debug)]
pub struct PagePlan {
    pub header_height: f64,
    pub footer_height: f64,
    pub body_height: f64,
    pub used_height: f64,
    pub units: Vec<Unit>,
}

pub(crate) const DEFAULT_MARGINS: [f64; 4] = [40.0; 4];

/// Paper size the planner uses. The printed page uses pdfmake's more precise sizes.
fn planning_height(page: Option<&PageSetup>) -> f64 {
    let size = page.and_then(|p| p.size).unwrap_or(PaperSize::A4);
    let (width, height) = match size {
        PaperSize::A3 => (842.0, 1191.0),
        PaperSize::A4 => (595.0, 842.0),
        PaperSize::A5 => (420.0, 595.0),
        PaperSize::Letter => (612.0, 792.0),
        PaperSize::Legal => (612.0, 1008.0),
        PaperSize::Custom => (
            page.and_then(|p| p.width).unwrap_or(595.0),
            page.and_then(|p| p.height).unwrap_or(842.0),
        ),
    };
    match page.and_then(|p| p.orientation) {
        Some(Orientation::Landscape) => width,
        _ => height,
    }
}

pub(crate) fn header_bands(report: &Report) -> impl Iterator<Item = &Band> {
    let kinds = [BandKind::Header, BandKind::PageHeader];
    report.bands.iter().filter(move |b| kinds.contains(&b.kind))
}

pub(crate) fn footer_bands(report: &Report) -> impl Iterator<Item = &Band> {
    let kinds = [BandKind::Footer, BandKind::PageFooter];
    report.bands.iter().filter(move |b| kinds.contains(&b.kind))
}

pub(crate) fn displays_on(band: &Band, page: usize, pages: usize) -> bool {
    let policy = match band.kind {
        BandKind::PageHeader | BandKind::PageFooter => Display::EveryPage,
        BandKind::Header => band.display_on.unwrap_or(Display::FirstPage),
        _ => band.display_on.unwrap_or(Display::LastPage),
    };
    match policy {
        Display::EveryPage => true,
        Display::FirstPage => page == 1,
        Display::LastPage => page == pages,
    }
}

fn visible_height<'a>(bands: impl Iterator<Item = &'a Band>, page: usize, pages: usize) -> f64 {
    bands
        .filter(|b| displays_on(b, page, pages))
        .map(|b| b.height)
        .sum()
}

fn body_units(report: &Report, records: &[Record]) -> Vec<Unit> {
    let mut units = Vec::new();
    let mut groups = 0;
    let mut append = |source, band_index, band: &Band, record, lines: Option<usize>| {
        let count = lines.unwrap_or(1);
        let table = band.table();
        if count == 0 {
            return;
        }
        let group = table.map(|_| {
            groups += 1;
            groups - 1
        });
        for line in 0..count {
            units.push(Unit {
                source,
                band: band_index,
                record,
                line: lines.map(|_| line),
                group,
                height: table.map_or(band.height, |t| t.row_height.unwrap_or(18.0)),
                header_height: table.map_or(0.0, |t| t.header_height.unwrap_or(20.0)),
            });
        }
    };
    for (record, data) in records.iter().enumerate() {
        for (index, band) in report.bands.iter().enumerate() {
            if band.kind == BandKind::Detail {
                append(None, index, band, record, None);
            }
        }
        for (source, line_source) in report.line_sources.iter().enumerate() {
            let rows = data.lines.get(source).map_or(0, Vec::len);
            for (index, band) in line_source.bands.iter().enumerate() {
                append(Some(source), index, band, record, Some(rows));
            }
        }
    }
    units
}

/// Why `count` pages were not enough: the unit left over and the space it had.
struct Misfit {
    unit: usize,
    available: f64,
}

fn try_page_count(
    report: &Report,
    units: &[Unit],
    count: usize,
    page_height: f64,
) -> Result<Vec<PagePlan>, Misfit> {
    let margins = report.page.as_ref().and_then(|p| p.margins);
    let [top, _, bottom, _] = margins.unwrap_or(DEFAULT_MARGINS);
    let mut pages: Vec<PagePlan> = Vec::new();
    let mut next = 0;
    for number in 1..=count {
        let header_height = visible_height(header_bands(report), number, count);
        let footer_height = visible_height(footer_bands(report), number, count);
        let body_height = page_height - top - bottom - header_height - footer_height;
        let misfit = |unit: usize| Misfit {
            unit: unit.min(units.len() - 1),
            available: body_height,
        };
        if body_height < 0.0 {
            return Err(misfit(next));
        }
        let start = next;
        let mut used_height = 0.0;
        let remaining = count - number;
        while next < units.len() {
            // Every planned page keeps a body unit, so that "last page" really is the last.
            if units.len() - (next + 1) < remaining {
                break;
            }
            let unit = &units[next];
            let continues =
                next > start && unit.group.is_some() && units[next - 1].group == unit.group;
            let added = unit.height + if continues { 0.0 } else { unit.header_height };
            if used_height + added > body_height {
                break;
            }
            used_height += added;
            next += 1;
        }
        if next == start {
            return Err(misfit(next));
        }
        pages.push(PagePlan {
            header_height,
            footer_height,
            body_height,
            used_height,
            units: units[start..next].to_vec(),
        });
    }
    if next == units.len() {
        Ok(pages)
    } else {
        Err(Misfit {
            unit: next,
            available: pages.last().map_or(0.0, |p| p.body_height),
        })
    }
}

/// Splits the report body into pages by declared heights.
pub fn plan(report: &Report, records: &[Record]) -> Result<Vec<PagePlan>, Error> {
    let page_height = planning_height(report.page.as_ref());
    let units = body_units(report, records);
    if units.is_empty() {
        let margins = report.page.as_ref().and_then(|p| p.margins);
        let [top, _, bottom, _] = margins.unwrap_or(DEFAULT_MARGINS);
        let header_height = visible_height(header_bands(report), 1, 1);
        let footer_height = visible_height(footer_bands(report), 1, 1);
        let body_height = page_height - top - bottom - header_height - footer_height;
        if body_height < 0.0 {
            return Err(Error::CannotFit {
                report: report.name.clone(),
                item: "header and footer",
                required: header_height + footer_height,
                available: page_height - top - bottom,
            });
        }
        return Ok(vec![PagePlan {
            header_height,
            footer_height,
            body_height,
            used_height: 0.0,
            units,
        }]);
    }
    let mut last = Misfit {
        unit: units.len() - 1,
        available: 0.0,
    };
    for count in 1..=units.len() {
        match try_page_count(report, &units, count, page_height) {
            Ok(pages) => return Ok(pages),
            Err(misfit) => last = misfit,
        }
    }
    let unit = &units[last.unit];
    Err(Error::CannotFit {
        report: report.name.clone(),
        item: if unit.source.is_some() {
            "a line detail band"
        } else {
            "a detail band"
        },
        required: unit.height + unit.header_height,
        available: last.available,
    })
}
