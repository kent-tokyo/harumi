//! Private font metadata adapter.

use std::fmt;

use skrifa::{
    MetadataProvider,
    charmap::Charmap,
    instance::{LocationRef, Size},
    metrics::GlyphMetrics,
    raw::FontRef,
};

/// A parsed font. The character map and the advance table are located once, so
/// that measuring text does not search the table directory for every glyph.
#[derive(Clone)]
pub struct Face<'a> {
    inner: FontRef<'a>,
    charmap: Charmap<'a>,
    glyph_metrics: GlyphMetrics<'a>,
    units_per_em: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlyphId(pub(crate) u16);

#[derive(Debug, Clone, Copy)]
pub struct ParseError;

impl std::error::Error for ParseError {}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid or unsupported OpenType font")
    }
}

impl Face<'_> {
    pub fn parse<'a>(data: &'a [u8], face_index: u32) -> Result<Face<'a>, ParseError> {
        let inner = FontRef::from_index(data, face_index).map_err(|_| ParseError)?;
        Ok(Face {
            charmap: inner.charmap(),
            glyph_metrics: inner.glyph_metrics(Size::unscaled(), LocationRef::default()),
            units_per_em: inner
                .metrics(Size::unscaled(), LocationRef::default())
                .units_per_em,
            inner,
        })
    }

    pub fn glyph_index(&self, character: char) -> Option<GlyphId> {
        self.charmap
            .map(character)
            .and_then(|gid| u16::try_from(gid.to_u32()).ok())
            .map(GlyphId)
    }

    pub fn units_per_em(&self) -> u16 {
        self.units_per_em
    }

    pub fn glyph_hor_advance(&self, glyph: GlyphId) -> Option<u16> {
        self.glyph_metrics
            .advance_width(skrifa::GlyphId::new(glyph.0 as u32))
            .and_then(|width| u16::try_from(width.round() as i32).ok())
    }

    pub fn ascender(&self) -> i16 {
        self.inner
            .metrics(Size::unscaled(), LocationRef::default())
            .ascent
            .round() as i16
    }

    pub fn descender(&self) -> i16 {
        self.inner
            .metrics(Size::unscaled(), LocationRef::default())
            .descent
            .round() as i16
    }

    pub fn capital_height(&self) -> Option<i16> {
        self.inner
            .metrics(Size::unscaled(), LocationRef::default())
            .cap_height
            .map(|height| height.round() as i16)
    }

    #[allow(dead_code)]
    pub(crate) fn global_bounding_box(&self) -> BoundingBox {
        let bounds = self
            .inner
            .metrics(Size::unscaled(), LocationRef::default())
            .bounds
            .unwrap_or_default();
        BoundingBox {
            x_min: bounds.x_min.round() as i16,
            y_min: bounds.y_min.round() as i16,
            x_max: bounds.x_max.round() as i16,
            y_max: bounds.y_max.round() as i16,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BoundingBox {
    pub(crate) x_min: i16,
    pub(crate) y_min: i16,
    pub(crate) x_max: i16,
    pub(crate) y_max: i16,
}
