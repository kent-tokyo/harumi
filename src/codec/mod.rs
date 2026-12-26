//! Reading of PDF objects, content streams, colour spaces and image data,
//! shared by rendering and image extraction.
#![cfg_attr(not(feature = "render"), allow(dead_code))]

pub(crate) mod color;
pub(crate) mod content;
pub(crate) mod function;
#[cfg(feature = "jpx")]
mod jpx_tiles;
pub(crate) mod obj;
pub(crate) mod samples;
