//! The bundled faces and HarfBuzz shaping (through `harfrust`).

use std::sync::{LazyLock, RwLock};

use harfrust::{Buffer, Font, ShapeOptions, ShaperFont};

/// A face the caller installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaceId(u16);

/// Faces live as long as the process, so there is a limit.
const MAX_INSTALLED: usize = 128;

type Registry = RwLock<Vec<(String, &'static Face)>>;
static INSTALLED: LazyLock<Registry> = LazyLock::new(Registry::default);

/// Whether the data can be read and embedded as a font. Keeps nothing.
pub fn usable_face(data: &[u8]) -> bool {
    krilla::text::Font::new(data.to_vec().into(), 0).is_some()
}

/// The bytes of a bundled face.
pub fn bundled_face(family: Family, bold: bool) -> Option<&'static [u8]> {
    (!matches!(family, Family::Installed { .. })).then(|| face(family, bold).data)
}

/// Adds a TrueType or OpenType face. `key` names the content (its hash), so the
/// same face is kept once. `None` when the data is not a usable font.
pub fn install_face(key: &str, data: Vec<u8>) -> Option<FaceId> {
    let find = |list: &[(String, &'static Face)]| {
        let index = list.iter().position(|(name, _)| name == key)?;
        u16::try_from(index).ok().map(FaceId)
    };
    if let Some(found) = find(&INSTALLED.read().ok()?) {
        return Some(found);
    }
    // Checked on a copy before anything is kept.
    if !usable_face(&data) {
        return None;
    }
    let mut list = INSTALLED.write().ok()?;
    if let Some(found) = find(&list) {
        return Some(found);
    }
    if list.len() >= MAX_INSTALLED {
        return None;
    }
    let face = Face::try_load(Box::leak(data.into_boxed_slice()))?;
    list.push((key.to_string(), Box::leak(Box::new(face))));
    u16::try_from(list.len() - 1).ok().map(FaceId)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Roboto,
    NotoSansThai,
    /// Faces added with [`install_face`]; italics are drawn slanted.
    Installed {
        regular: FaceId,
        bold: FaceId,
    },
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
        Self::try_load(data).expect("bundled font")
    }

    fn try_load(data: &'static [u8]) -> Option<Self> {
        let font = Font::new(data, 0)?;
        let metrics = font.metrics();
        let units_per_em = f64::from(metrics.units_per_em);
        let line = metrics.hhea_line?;
        if units_per_em <= 0.0 {
            return None;
        }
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
        Some(face)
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
        // A face that cannot shape prints nothing; it must not stop the process.
        if harfrust::shape(&shaper, &mut buffer, ShapeOptions::new()).is_err() {
            return;
        }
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
        (
            Family::Installed {
                regular,
                bold: heavy,
            },
            _,
        ) => {
            let FaceId(index) = if bold { heavy } else { regular };
            INSTALLED
                .read()
                .ok()
                .and_then(|list| list.get(usize::from(index)).map(|(_, face)| *face))
                .unwrap_or_else(|| face!("Roboto-Regular.ttf"))
        }
    }
}
