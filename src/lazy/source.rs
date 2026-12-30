//! Byte sources for [`LazyDocument`](super::LazyDocument).

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use crate::error::{Error, Result};

/// Random-access bytes that a [`LazyDocument`](super::LazyDocument) reads
/// on demand: an in-memory buffer, a file, or a buffer filled as HTTP range
/// requests complete ([`ChunkedSource`]).
pub trait RangeSource {
    /// Total length in bytes.
    fn byte_len(&self) -> u64;

    /// Read `len` bytes at `offset` (`offset + len <= self.byte_len()`).
    ///
    /// A source that does not hold those bytes yet returns
    /// [`Error::RangeNotLoaded`], naming the ranges the caller should fetch
    /// before retrying.
    fn read_range(&self, offset: u64, len: usize) -> Result<Vec<u8>>;
}

fn slice_range(data: &[u8], offset: u64, len: usize) -> Result<Vec<u8>> {
    let start = usize::try_from(offset).map_err(|_| out_of_bounds(offset, len))?;
    data.get(start..start.saturating_add(len))
        .map(<[u8]>::to_vec)
        .ok_or_else(|| out_of_bounds(offset, len))
}

fn out_of_bounds(offset: u64, len: usize) -> Error {
    Error::InvalidInput(format!(
        "read of {len} bytes at {offset} is past the end of the source"
    ))
}

impl RangeSource for [u8] {
    fn byte_len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }
    fn read_range(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        slice_range(self, offset, len)
    }
}

impl RangeSource for Vec<u8> {
    fn byte_len(&self) -> u64 {
        Vec::len(self) as u64
    }
    fn read_range(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        slice_range(self, offset, len)
    }
}

impl RangeSource for Arc<[u8]> {
    fn byte_len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }
    fn read_range(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        slice_range(self, offset, len)
    }
}

impl<S: RangeSource + ?Sized> RangeSource for &S {
    fn byte_len(&self) -> u64 {
        (**self).byte_len()
    }
    fn read_range(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        (**self).read_range(offset, len)
    }
}

/// A file read with positioned reads (not available on WASM).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct FileSource {
    file: Mutex<std::fs::File>,
    len: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileSource {
    /// Open `path` for range reads.
    ///
    /// # Errors
    /// [`Error::Io`] if the file cannot be opened.
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self {
            file: Mutex::new(file),
            len,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl RangeSource for FileSource {
    fn byte_len(&self) -> u64 {
        self.len
    }
    fn read_range(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        if offset.saturating_add(len as u64) > self.len {
            return Err(out_of_bounds(offset, len));
        }
        let mut file = self
            .file
            .lock()
            .map_err(|_| Error::InvalidInput("file source lock poisoned".into()))?;
        file.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0; len];
        file.read_exact(&mut buf)?;
        Ok(buf)
    }
}

/// A source whose bytes arrive in pieces, for loading over HTTP range
/// requests (for example with `fetch` on WASM).
///
/// Reads of bytes not yet added fail with [`Error::RangeNotLoaded`], which
/// lists the missing ranges rounded out to whole chunks. Fetch them, pass
/// them to [`add_range`](Self::add_range), and repeat the call that failed:
/// a [`LazyDocument`](super::LazyDocument) keeps what it already parsed.
///
/// ```
/// use harumi::{ChunkedSource, Error, LazyDocument};
///
/// # fn main() -> harumi::Result<()> {
/// # let file = harumi::Document::new((595.0, 842.0))?.save_to_bytes()?;
/// // Stand-in for HTTP: `fetch(range)` returns those bytes of the file.
/// let fetch = |r: std::ops::Range<u64>| file[r.start as usize..r.end as usize].to_vec();
///
/// let source = ChunkedSource::new(file.len() as u64, 16 * 1024);
/// let mut doc = loop {
///     match LazyDocument::open(&source) {
///         Ok(doc) => break doc,
///         Err(Error::RangeNotLoaded(ranges)) => {
///             for r in ranges {
///                 source.add_range(r.start, fetch(r.clone()));
///             }
///         }
///         Err(e) => return Err(e),
///     }
/// };
/// assert_eq!(doc.page_count(), 1);
/// # let _ = &mut doc;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct ChunkedSource {
    len: u64,
    chunk: u64,
    /// Loaded spans, keyed by start offset; never overlapping.
    spans: Mutex<BTreeMap<u64, Vec<u8>>>,
}

impl ChunkedSource {
    /// An empty source for a file of `len` bytes. Missing ranges are
    /// reported rounded to multiples of `chunk_size` bytes (at least 1).
    pub fn new(len: u64, chunk_size: usize) -> Self {
        Self {
            len,
            chunk: chunk_size.max(1) as u64,
            spans: Mutex::new(BTreeMap::new()),
        }
    }

    /// Add `bytes` found at `offset` in the file. Overlaps with bytes
    /// already added are fine.
    pub fn add_range(&self, offset: u64, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let Ok(mut spans) = self.spans.lock() else {
            return;
        };
        // Merge with every span that touches [offset, end).
        let mut start = offset;
        let mut end = offset + bytes.len() as u64;
        let touching: Vec<u64> = spans
            .range(..=end)
            .filter(|(s, v)| **s + v.len() as u64 >= start)
            .map(|(s, _)| *s)
            .collect();
        let mut pieces = vec![(offset, bytes)];
        for s in touching {
            if let Some(v) = spans.remove(&s) {
                start = start.min(s);
                end = end.max(s + v.len() as u64);
                pieces.push((s, v));
            }
        }
        let mut merged = vec![0u8; (end - start) as usize];
        // Older spans first, so the newly added bytes win.
        pieces.reverse();
        for (s, v) in pieces {
            let at = (s - start) as usize;
            merged[at..at + v.len()].copy_from_slice(&v);
        }
        spans.insert(start, merged);
    }

    /// Ranges of `[offset, offset + len)` not yet added, rounded to chunks.
    fn missing(&self, spans: &BTreeMap<u64, Vec<u8>>, offset: u64, len: u64) -> Vec<Range<u64>> {
        let mut out: Vec<Range<u64>> = Vec::new();
        let mut at = offset;
        let end = offset + len;
        while at < end {
            // The span covering `at`, if any.
            if let Some((s, v)) = spans.range(..=at).next_back()
                && s + v.len() as u64 > at
            {
                at = s + v.len() as u64;
                continue;
            }
            let gap_end = spans.range(at..).next().map_or(end, |(s, _)| (*s).min(end));
            let Range { start: lo, end: hi } = round_to_chunks(at, gap_end, self.chunk, self.len);
            match out.last_mut() {
                Some(last) if last.end >= lo => last.end = last.end.max(hi),
                _ => out.push(lo..hi),
            }
            at = gap_end;
        }
        out
    }
}

/// `[at, gap_end)` widened to multiples of `chunk`, cut off at `len`.
///
/// Proved in `formal/lean/Chunks.lean`.
fn round_to_chunks(at: u64, gap_end: u64, chunk: u64, len: u64) -> Range<u64> {
    let lo = at / chunk * chunk;
    let hi = gap_end.div_ceil(chunk).saturating_mul(chunk).min(len);
    lo..hi
}

impl RangeSource for ChunkedSource {
    fn byte_len(&self) -> u64 {
        self.len
    }
    fn read_range(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        if offset.saturating_add(len as u64) > self.len {
            return Err(out_of_bounds(offset, len));
        }
        let spans = self
            .spans
            .lock()
            .map_err(|_| Error::InvalidInput("chunked source lock poisoned".into()))?;
        if let Some((s, v)) = spans.range(..=offset).next_back()
            && s + v.len() as u64 >= offset + len as u64
        {
            let at = (offset - s) as usize;
            return Ok(v[at..at + len].to_vec());
        }
        Err(Error::RangeNotLoaded(
            self.missing(&spans, offset, len as u64),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_rounding_matches_the_lean_model() {
        for case in crate::formal_cases("chunks.txt") {
            let [at, gap_end, chunk, len, lo, hi] = case[..] else {
                panic!("bad case {case:?}");
            };
            assert_eq!(
                round_to_chunks(at as u64, gap_end as u64, chunk as u64, len as u64),
                lo as u64..hi as u64,
                "{case:?}"
            );
        }
    }

    #[test]
    fn chunked_source_reports_and_merges_ranges() {
        let data: Vec<u8> = (0..=255).cycle().take(1000).collect();
        let src = ChunkedSource::new(1000, 100);
        match src.read_range(150, 100) {
            Err(Error::RangeNotLoaded(r)) => assert_eq!(r, vec![100..300]),
            other => panic!("{other:?}"),
        }
        src.add_range(100, data[100..200].to_vec());
        match src.read_range(150, 100) {
            Err(Error::RangeNotLoaded(r)) => assert_eq!(r, vec![200..300]),
            other => panic!("{other:?}"),
        }
        src.add_range(180, data[180..300].to_vec());
        assert_eq!(src.read_range(150, 100).unwrap(), data[150..250]);
        match src.read_range(950, 50) {
            Err(Error::RangeNotLoaded(r)) => assert_eq!(r, vec![900..1000]),
            other => panic!("{other:?}"),
        }
        assert!(src.read_range(990, 20).is_err());
    }
}
