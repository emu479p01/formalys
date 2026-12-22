//! The part of an EmuFramework report artifact that decides layout, with its JSON names.

use std::collections::BTreeMap;
use std::sync::Arc;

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
    /// Pictures of this record's image elements, by element id.
    #[serde(skip)]
    pub images: Images,
    /// `line_images[i][j]` holds the pictures of child row `lines[i][j]`.
    #[serde(skip)]
    pub line_images: Vec<Vec<Images>>,
}

/// Each entry is a picture, or the reason it cannot be shown.
pub type Images = BTreeMap<String, Result<Arc<Picture>, String>>;

/// A PNG or JPEG ready to be placed.
#[derive(Clone)]
pub struct Picture {
    pub(crate) image: krilla::image::Image,
    /// Pixels.
    pub width: u32,
    pub height: u32,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.width, self.height)
    }
}

impl Picture {
    /// Accepts only PNG and JPEG data that decodes, of at most `max_pixels`.
    pub fn new(data: Vec<u8>, max_pixels: u64) -> Result<Self, String> {
        let data: krilla::Data = Arc::new(data).into();
        let broken = || "image is corrupt or not PNG/JPEG".to_string();
        let bytes: &[u8] = data.as_ref();
        let png = bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]);
        let pixels = declared_pixels(bytes).ok_or_else(broken)?;
        // Checked before decoding, so a small file cannot claim a huge surface.
        if pixels > max_pixels {
            return Err("image has too many pixels".to_string());
        }
        let image = if png {
            krilla::image::Image::from_png(data, true)
        } else {
            krilla::image::Image::from_jpeg(data, true)
        }
        .map_err(|_| broken())?;
        let (width, height) = image.size();
        if width == 0 || height == 0 {
            return Err(broken());
        }
        Ok(Self {
            image,
            width,
            height,
        })
    }
}

fn declared_pixels(bytes: &[u8]) -> Option<u64> {
    let be32 = |at: usize| {
        let part = bytes.get(at..at + 4)?;
        Some(u64::from(u32::from_be_bytes(part.try_into().ok()?)))
    };
    let be16 = |at: usize| {
        let part = bytes.get(at..at + 2)?;
        Some(u64::from(u16::from_be_bytes(part.try_into().ok()?)))
    };
    let header = bytes.get(12..16) == Some(&b"IHDR"[..]);
    if bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) && header {
        return be32(16)?.checked_mul(be32(20)?);
    }
    if !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return None;
    }
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xff {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        match marker {
            0xff => at += 1,
            0x01 | 0xd0..=0xd8 => at += 2,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return be16(at + 5)?.checked_mul(be16(at + 7)?);
            }
            _ => at += 2 + usize::try_from(be16(at + 2)?).ok()?,
        }
    }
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
    /// Installed families by the name layouts use; see [`crate::install_face`].
    #[serde(skip)]
    pub fonts: std::collections::BTreeMap<String, crate::Family>,
    /// Printed after the last body item, such as the notice that rows were cut.
    #[serde(skip)]
    pub note: Option<String>,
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
    #[serde(default)]
    pub id: String,
    pub image: Option<ImageLayout>,
    /// Write page numbers into this element's value even though it is a field.
    #[serde(default)]
    pub numbered: bool,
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

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ElementKind {
    Text,
    Field,
    Image,
    Line,
    Rect,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageLayout {
    pub fit: Option<Fit>,
    pub horizontal_align: Option<Align>,
    pub vertical_align: Option<VerticalAlign>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fit {
    Stretch,
    Contain,
    Cover,
    Original,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VerticalAlign {
    Top,
    Middle,
    Bottom,
}

/// Style of an element or a tablix cell. Colours are `#rgb` or `#rrggbb`.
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
    pub color: Option<String>,
    pub border_color: Option<String>,
    pub background_color: Option<String>,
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
    pub color: Option<String>,
}
