//! Writes a `Layout` as a PDF with subset fonts and the original text behind each cluster.

use std::collections::HashMap;

use krilla::geom::{PathBuilder, Point};
use krilla::page::PageSettings;
use krilla::paint::{Fill, Stroke};
use krilla::text::{Font, GlyphId, KrillaGlyph};

use crate::fonts::{chunks, face};
use crate::{Error, Layout, Span};

fn failed(what: impl std::fmt::Debug) -> Error {
    Error::Pdf(format!("{what:?}"))
}

fn glyphs(span: &Span) -> Vec<KrillaGlyph> {
    let face = face(span.family, span.bold);
    let em = |units: i32| (f64::from(units) / face.units_per_em) as f32;
    let mut glyphs = Vec::new();
    let mut start = 0;
    for chunk in chunks(&span.text) {
        let shaped = face.shape(chunk);
        for glyph in &shaped {
            // A cluster ends where the next one, in text order, begins.
            let end = shaped
                .iter()
                .map(|g| g.cluster)
                .filter(|&c| c > glyph.cluster)
                .min()
                .unwrap_or(chunk.len());
            glyphs.push(KrillaGlyph::new(
                GlyphId::new(glyph.id),
                em(glyph.x_advance),
                em(glyph.x_offset),
                em(glyph.y_offset),
                0.0,
                start + glyph.cluster..start + end,
                None,
            ));
        }
        start += chunk.len();
    }
    glyphs
}

/// Renders the laid out pages. The same layout always gives the same bytes.
pub fn render(layout: &Layout) -> Result<Vec<u8>, Error> {
    let mut document = krilla::Document::new();
    let mut fonts: HashMap<*const u8, Font> = HashMap::new();
    for page in &layout.pages {
        let settings = PageSettings::from_wh(page.width as f32, page.height as f32)
            .ok_or_else(|| failed("page size"))?;
        let mut pdf_page = document.start_page_with(settings);
        let mut surface = pdf_page.surface();
        for rule in &page.rules {
            surface.set_fill(None);
            surface.set_stroke(Some(Stroke {
                width: rule.width as f32,
                paint: krilla::color::rgb::Color::new(0x99, 0x99, 0x99).into(),
                ..Default::default()
            }));
            let mut path = PathBuilder::new();
            path.move_to(rule.x1 as f32, rule.y1 as f32);
            path.line_to(rule.x2 as f32, rule.y2 as f32);
            if let Some(path) = path.finish() {
                surface.draw_path(&path);
            }
        }
        surface.set_stroke(None);
        surface.set_fill(Some(Fill::default()));
        for line in &page.lines {
            for span in &line.spans {
                let data = face(span.family, span.bold).data;
                let font = match fonts.get(&data.as_ptr()) {
                    Some(font) => font.clone(),
                    None => {
                        let font = Font::new(data.to_vec().into(), 0)
                            .ok_or_else(|| failed("bundled font"))?;
                        fonts.insert(data.as_ptr(), font.clone());
                        font
                    }
                };
                surface.draw_glyphs(
                    Point::from_xy(span.x as f32, line.baseline as f32),
                    &glyphs(span),
                    font,
                    &span.text,
                    span.size as f32,
                    false,
                );
            }
        }
        surface.finish();
        pdf_page.finish();
    }
    document.finish().map_err(failed)
}
