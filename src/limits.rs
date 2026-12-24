//! Resource limits applied to untrusted input.

/// Most bytes one stream, or all content streams of one page, may decode to.
pub(crate) const MAX_DECODED_BYTES: usize = 256 * 1024 * 1024;

/// Most entries expanded from the ranges of one CMap or width array.
pub(crate) const MAX_EXPANDED_ENTRIES: usize = 1 << 18;

/// Most Form XObject invocations followed on one page.
pub(crate) const MAX_FORM_INVOCATIONS: usize = 10_000;

/// Decodes a stream in place like [`lopdf::Stream::decompress`], but rejects
/// output larger than [`MAX_DECODED_BYTES`] (decompression bombs).
pub(crate) fn decompress(stream: &mut lopdf::Stream) -> lopdf::Result<()> {
    stream.decompress_with_limit(MAX_DECODED_BYTES)
}

/// The decoded bytes of a stream under the same limit, without copying the
/// stream first.
pub(crate) fn decompressed(stream: &lopdf::Stream) -> lopdf::Result<Vec<u8>> {
    stream.decompressed_content_with_limit(MAX_DECODED_BYTES)
}
