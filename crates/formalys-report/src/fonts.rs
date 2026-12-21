//! The bundled faces and HarfBuzz shaping (through `harfrust`).

use std::sync::LazyLock;

use harfrust::{Buffer, Font, ShapeOptions, ShaperFont};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Roboto,
    NotoSansThai,
}

impl Family {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "Roboto" => Some(Self::Roboto),
            "Noto Sans Thai" => Some(Self::NotoSansThai),
            _ => None,
        }
    }
}

pub(crate) struct Face {
    pub data: &'static [u8],
    font: Font,
    pub units_per_em: f64,
    /// Line metrics from `hhea`, as fractions of the font size.
    pub ascender: f64,
    descender: f64,
    line_gap: f64,
    /// Advance of glyph 0, printed for a character the face lacks.
    missing_advance: i32,
    space: u32,
}

pub(crate) struct Glyph {
    pub id: u32,
    /// Byte offset of the glyph's cluster in the shaped text.
    pub cluster: usize,
    pub x_advance: i32,
    pub x_offset: i32,
    pub y_offset: i32,
}

impl Face {
    fn load(data: &'static [u8]) -> Self {
        let font = Font::new(data, 0).expect("bundled font");
        let metrics = font.metrics();
        let units_per_em = f64::from(metrics.units_per_em);
        let line = metrics.hhea_line.expect("bundled font has hhea");
        let mut face = Self {
            data,
            units_per_em,
            ascender: line.ascender.to_f64() / units_per_em,
            descender: line.descender.to_f64() / units_per_em,
            line_gap: line.line_gap.to_f64() / units_per_em,
            missing_advance: 0,
            space: 0,
            font,
        };
        // U+FFFF is a noncharacter, so no face maps it and HarfBuzz answers with glyph 0.
        let mut missing = Vec::new();
        face.shape_piece("\u{ffff}", 0, &mut missing);
        face.missing_advance = missing.iter().map(|glyph| glyph.x_advance).sum();
        let mut space = Vec::new();
        face.shape_piece(" ", 0, &mut space);
        face.space = space.first().map_or(0, |glyph| glyph.id);
        face
    }

    pub fn line_height(&self, size: f64) -> f64 {
        (self.ascender + self.line_gap - self.descender) * size
    }

    pub fn has(&self, c: char) -> bool {
        self.font.charmap().map_unicode(c).is_some()
    }

    /// Shapes like fontkit, which differs from HarfBuzz around characters that print nothing:
    ///
    /// - a character the face lacks, visible or not, prints glyph 0 at its own advance;
    /// - an invisible character the face has takes no width and nothing kerns across it;
    /// - except that a soft hyphen is positioned as a hyphen first, so the glyph before it
    ///   keeps the hyphen's kerning.
    pub fn shape(&self, text: &str) -> Vec<Glyph> {
        let mut glyphs = Vec::new();
        let mut start = 0;
        for (index, c) in text.char_indices() {
            // The invisible characters that at least one bundled face maps.
            let invisible = matches!(c, '\u{ad}' | '\u{200b}'..='\u{200d}' | '\u{feff}');
            let present = self.font.charmap().map_unicode(c);
            if present.is_some() && !invisible {
                continue;
            }
            if present.is_some() && c == '\u{ad}' {
                let mut hyphenated = text[start..index].to_string();
                hyphenated.push('-');
                self.shape_piece(&hyphenated, start, &mut glyphs);
                glyphs.pop();
            } else {
                self.shape_piece(&text[start..index], start, &mut glyphs);
            }
            let (id, x_advance) = match present {
                Some(_) => (self.space, 0),
                None => (0, self.missing_advance),
            };
            glyphs.push(Glyph {
                id,
                cluster: index,
                x_advance,
                x_offset: 0,
                y_offset: 0,
            });
            start = index + c.len_utf8();
        }
        self.shape_piece(&text[start..], start, &mut glyphs);
        glyphs
    }

    /// Shapes `text`, which starts at byte `start` of the string being shaped.
    fn shape_piece(&self, text: &str, start: usize, glyphs: &mut Vec<Glyph>) {
        if text.is_empty() {
            return;
        }
        let shaper = ShaperFont::new(&self.font);
        let mut buffer = Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        harfrust::shape(&shaper, &mut buffer, ShapeOptions::new())
            .expect("OpenType shaping of a bundled font");
        let shaped = buffer
            .glyph_infos()
            .iter()
            .zip(buffer.glyph_positions())
            .map(|(info, position)| Glyph {
                id: info.glyph_id,
                cluster: start + info.cluster as usize,
                x_advance: position.x_advance,
                x_offset: position.x_offset,
                y_offset: position.y_offset,
            });
        glyphs.extend(shaped);
    }

    /// Advance width, shaped piece by piece like the reference; see [`chunks`].
    pub fn width(&self, text: &str, size: f64) -> f64 {
        let units: i64 = chunks(text)
            .flat_map(|chunk| self.shape(chunk))
            .map(|glyph| i64::from(glyph.x_advance))
            .sum();
        units as f64 / self.units_per_em * size
    }
}

/// The pieces that are shaped on their own: pdfkit shapes word by word.
pub(crate) fn chunks(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive([' ', '\t'])
}

macro_rules! face {
    ($file:literal) => {{
        static FACE: LazyLock<Face> =
            LazyLock::new(|| Face::load(include_bytes!(concat!("../assets/fonts/", $file))));
        &FACE
    }};
}

pub(crate) fn face(family: Family, bold: bool) -> &'static Face {
    match (family, bold) {
        (Family::Roboto, false) => face!("Roboto-Regular.ttf"),
        (Family::Roboto, true) => face!("Roboto-Medium.ttf"),
        (Family::NotoSansThai, false) => face!("NotoSansThai-Regular.ttf"),
        (Family::NotoSansThai, true) => face!("NotoSansThai-Bold.ttf"),
    }
}
