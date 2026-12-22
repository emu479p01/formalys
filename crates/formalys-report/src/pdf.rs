//! Writes a `Layout` as a PDF with subset fonts and the original text behind each cluster.

use std::collections::HashMap;

use krilla::geom::{PathBuilder, Point, Rect, Size, Transform};
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule, Stroke, StrokeDash};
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

fn color([r, g, b]: crate::Rgb) -> krilla::color::rgb::Color {
    krilla::color::rgb::Color::new(r, g, b)
}

fn fill(value: crate::Rgb) -> Fill {
    Fill {
        paint: color(value).into(),
        ..Default::default()
    }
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
        surface.set_stroke(None);
        for area in &page.areas {
            surface.set_fill(Some(fill(area.color)));
            let Some(rect) = Rect::from_xywh(
                area.x as f32,
                area.y as f32,
                area.width as f32,
                area.height as f32,
            ) else {
                continue;
            };
            let mut path = PathBuilder::new();
            path.push_rect(rect);
            if let Some(path) = path.finish() {
                surface.draw_path(&path);
            }
        }
        for rule in &page.rules {
            surface.set_fill(None);
            surface.set_stroke(Some(Stroke {
                width: rule.width as f32,
                paint: color(rule.color).into(),
                dash: rule.dash.map(|length| StrokeDash {
                    array: vec![length as f32, length as f32],
                    offset: 0.0,
                }),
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
        for placed in &page.pictures {
            let clip = placed.clip.and_then(|[x, y, width, height]| {
                let rect = Rect::from_xywh(x as f32, y as f32, width as f32, height as f32)?;
                let mut path = PathBuilder::new();
                path.push_rect(rect);
                path.finish()
            });
            if let Some(clip) = &clip {
                surface.push_clip_path(clip, &FillRule::NonZero);
            }
            if let Some(size) = Size::from_wh(placed.width as f32, placed.height as f32) {
                surface
                    .push_transform(&Transform::from_translate(placed.x as f32, placed.y as f32));
                surface.draw_image(placed.picture.image.clone(), size);
                surface.pop();
            }
            if clip.is_some() {
                surface.pop();
            }
        }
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
                surface.set_fill(Some(fill(span.color)));
                // No italic faces are bundled: the upright face is slanted on its baseline.
                if span.italic {
                    let slant = 0.21;
                    surface.push_transform(&Transform::from_row(
                        1.0,
                        0.0,
                        -slant,
                        1.0,
                        slant * line.baseline as f32,
                        0.0,
                    ));
                }
                surface.draw_glyphs(
                    Point::from_xy(span.x as f32, line.baseline as f32),
                    &glyphs(span),
                    font,
                    &span.text,
                    span.size as f32,
                    false,
                );
                if span.italic {
                    surface.pop();
                }
            }
        }
        surface.finish();
        pdf_page.finish();
    }
    document.finish().map_err(failed)
}
