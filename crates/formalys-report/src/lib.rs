//! Report pagination and PDF output compatible with EmuFramework 1.4.8.
//!
//! [`plan`] splits the body by declared heights, [`layout`] places shaped text the way the
//! reference renderer does, and [`render`] writes the PDF. Fonts are bundled, so nothing is
//! read at run time. Values and pictures arrive already loaded and formatted. Italic text
//! is the upright face slanted.

mod fonts;
mod layout;
mod model;
mod pdf;
mod plan;
mod text;

pub use fonts::{FaceId, Family, bundled_face, install_face, usable_face};
pub use layout::{Area, Layout, Page, PlacedPicture, Rgb, Rule, Span, TextLine, layout};
pub use model::*;
pub use pdf::render;
pub use plan::{PagePlan, Unit, plan};

/// Where to cut a run that is wider than its line and has no break opportunity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wrap {
    /// As the reference does, between any two characters. This can separate a Thai vowel or
    /// tone mark from its consonant.
    #[default]
    Emu,
    /// Between grapheme clusters only, so a mark stays with its consonant.
    Grapheme,
}

#[derive(Debug)]
pub enum Error {
    /// Something is taller than the space the page leaves for it.
    CannotFit {
        report: String,
        item: &'static str,
        required: f64,
        available: f64,
    },
    /// Part of the report that this crate does not draw yet.
    Unsupported(&'static str),
    Pdf(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CannotFit {
                report,
                item,
                required,
                available,
            } => write!(
                f,
                "Report '{report}' cannot fit {item} (requires {required}pt, available {available}pt)"
            ),
            Self::Unsupported(what) => write!(f, "Unsupported report content: {what}"),
            Self::Pdf(message) => write!(f, "PDF output failed: {message}"),
        }
    }
}

impl std::error::Error for Error {}
