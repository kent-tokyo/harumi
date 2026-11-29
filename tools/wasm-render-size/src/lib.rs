//! A minimal WASM module that opens a PDF and, with the `render` feature,
//! rasterises a page, so that the size difference between the two builds is
//! what `render` costs an application.

use std::alloc::{Layout, alloc as raw_alloc};

/// Allocate `len` bytes for the host to write a PDF into.
#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    match Layout::array::<u8>(len.max(1)) {
        // SAFETY: the layout has a non-zero size.
        Ok(layout) => unsafe { raw_alloc(layout) },
        Err(_) => std::ptr::null_mut(),
    }
}

fn input<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() {
        return &[];
    }
    // SAFETY: the host passes a buffer it obtained from `alloc(len)`.
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// Number of pages, or 0 when the PDF cannot be opened.
#[unsafe(no_mangle)]
pub extern "C" fn page_count(ptr: *const u8, len: usize) -> u32 {
    harumi::Document::from_bytes(input(ptr, len))
        .map(|d| d.page_count() as u32)
        .unwrap_or(0)
}

/// Render `page` at `scale` and return the sum of its bytes (so the work is
/// not optimised away), or 0 on error.
#[cfg(feature = "render")]
#[unsafe(no_mangle)]
pub extern "C" fn render(ptr: *const u8, len: usize, page: u32, scale: f32) -> u32 {
    let Ok(doc) = harumi::Document::from_bytes(input(ptr, len)) else {
        return 0;
    };
    let opts = harumi::RenderOptions::new().with_scale(scale);
    match doc.render_page(page, &opts) {
        Ok(out) => out.data.iter().map(|&b| b as u32).sum(),
        Err(_) => 0,
    }
}
