//! The part of an EmuFramework report artifact that decides layout, with its JSON names.

use std::collections::BTreeMap;

use serde::Deserialize;

/// Field values of one record, already formatted as the text to print.
pub type Row = BTreeMap<String, String>;

/// One main record with its child rows.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub values: Row,
    /// `lines[i]` holds the child rows of `Report::line_sources[i]`.
    #[serde(default)]
    pub lines: Vec<Vec<Row>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    #[serde(default)]
    pub name: String,
    pub page: Option<PageSetup>,
    pub default_font: Option<String>,
    pub bands: Vec<Band>,
    #[serde(default)]
    pub line_sources: Vec<LineSource>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PageSetup {
    pub size: Option<PaperSize>,
    pub orientation: Option<Orientation>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// Top, right, bottom, left, in points.
    pub margins: Option<[f64; 4]>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub enum PaperSize {
    A3,
    A4,
    A5,
    Letter,
    Legal,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Orientation {
    Portrait,
    Landscape,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LineSource {
    pub bands: Vec<Band>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Band {
    pub kind: BandKind,
    pub display_on: Option<Display>,
    pub height: f64,
    pub layout: Option<BandLayout>,
    #[serde(default)]
    pub elements: Vec<Element>,
    pub tablix: Option<Tablix>,
}

impl Band {
    /// The table drawn by this band, if it is a tablix band.
    pub(crate) fn table(&self) -> Option<&Tablix> {
        match self.layout {
            Some(BandLayout::Tablix) => self.tablix.as_ref(),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BandKind {
    PageHeader,
    Header,
    Detail,
    Footer,
    PageFooter,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Display {
    FirstPage,
    EveryPage,
    LastPage,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BandLayout {
    Freeform,
    Tablix,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Element {
    #[serde(rename = "type")]
    pub kind: ElementKind,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub text: Option<String>,
    pub field: Option<String>,
    pub style: Option<Style>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ElementKind {
    Text,
    Field,
    Image,
    Line,
    Rect,
}

/// Text style of an element or a tablix cell. Colours and borders are not drawn yet.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Style {
    pub font_family: Option<String>,
    pub font_size: Option<f64>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub border_style: Option<String>,
    pub border_width: Option<f64>,
    pub align: Option<Align>,
    pub padding: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tablix {
    pub columns: Vec<Column>,
    pub header_height: Option<f64>,
    pub row_height: Option<f64>,
    pub header_style: Option<Style>,
    pub row_style: Option<Style>,
    pub border: Option<Border>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Column {
    pub field: String,
    pub label: Option<String>,
    pub width: Option<f64>,
    pub align: Option<Align>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Border {
    pub width: Option<f64>,
}
