//! Reading of PDF objects, content streams, colour spaces and image data,
//! shared by rendering and image extraction.
#![cfg_attr(not(feature = "render"), allow(dead_code))]

pub(crate) mod builtin_enc;
pub(crate) mod cmap;
#[cfg(any(feature = "render", feature = "image"))]
pub(crate) mod color;
#[cfg(any(feature = "render", feature = "image"))]
pub(crate) mod content;
#[cfg(any(feature = "render", feature = "image"))]
pub(crate) mod function;
#[cfg(feature = "jpx")]
mod jpx_tiles;
#[cfg(any(feature = "render", feature = "image"))]
pub(crate) mod obj;
#[cfg(any(feature = "render", feature = "image"))]
pub(crate) mod samples;
pub(crate) mod std_glyph_map;
