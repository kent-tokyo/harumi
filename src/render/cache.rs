//! Caches shared between renders of one document.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use lopdf::ObjectId;
use tiny_skia::Pixmap;

use super::content::Operations;
use super::font::LoadedFont;

/// Default memory budget of a [`RenderCache`]: 256 MiB.
const DEFAULT_LIMIT: usize = 256 << 20;

/// Parsed content streams, loaded fonts and decoded images, shared between
/// renders of the same document.
///
/// Rendering parses each page and Form XObject, loads each font and decodes
/// each image. Pass one cache to every render of a document with
/// [`RenderOptions::with_cache`](crate::RenderOptions::with_cache) so that
/// re-rendering a page at another scale, rendering it tile by tile, or
/// rendering pages that share fonts and images reuses that work. The cache
/// is `Send + Sync`: renders on several threads may share it.
///
/// Entries are keyed by object number, so a cache belongs to one unchanged
/// document and one set of fallback fonts. Call [`clear`](Self::clear)
/// after editing the document. When the estimated size exceeds the limit,
/// the cache is emptied before the next entry is added.
pub struct RenderCache {
    inner: Mutex<Inner>,
    limit: usize,
}

#[derive(Default)]
struct Inner {
    /// Content stream operations (and whether parsing stopped at an error).
    ops: HashMap<ObjectId, (Arc<Operations>, bool)>,
    fonts: HashMap<ObjectId, Arc<LoadedFont>>,
    /// Decoded images by object and JPEG reduction factor.
    images: HashMap<(ObjectId, u32), Arc<Pixmap>>,
    bytes: usize,
}

impl RenderCache {
    /// An empty cache with a 256 MiB budget.
    pub fn new() -> Self {
        Self::with_limit(DEFAULT_LIMIT)
    }

    /// An empty cache that holds about `bytes` of data at most.
    pub fn with_limit(bytes: usize) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            limit: bytes,
        }
    }

    /// Drop every entry.
    pub fn clear(&self) {
        *self.lock() = Inner::default();
    }

    /// Estimated size of the cached data in bytes.
    pub fn memory_bytes(&self) -> usize {
        self.lock().bytes
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding the lock leaves only complete entries.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn make_room(&self, inner: &mut Inner, bytes: usize) {
        if inner.bytes + bytes > self.limit {
            *inner = Inner::default();
        }
        inner.bytes += bytes;
    }

    pub(crate) fn ops(&self, id: ObjectId) -> Option<(Arc<Operations>, bool)> {
        self.lock().ops.get(&id).cloned()
    }

    pub(crate) fn insert_ops(
        &self,
        id: ObjectId,
        ops: Arc<Operations>,
        error: bool,
        source_len: usize,
    ) {
        let mut inner = self.lock();
        // Another thread may have parsed the same stream meanwhile; counting
        // it twice would empty the cache early (formal/tla/RenderCache.tla).
        if inner.ops.contains_key(&id) {
            return;
        }
        // Parsed operations take a few times the size of their source.
        self.make_room(&mut inner, source_len.saturating_mul(4));
        inner.ops.insert(id, (ops, error));
    }

    pub(crate) fn font(&self, id: ObjectId) -> Option<Arc<LoadedFont>> {
        self.lock().fonts.get(&id).cloned()
    }

    pub(crate) fn insert_font(&self, id: ObjectId, font: Arc<LoadedFont>, source_len: usize) {
        let mut inner = self.lock();
        if inner.fonts.contains_key(&id) {
            return;
        }
        self.make_room(&mut inner, source_len.saturating_mul(2));
        inner.fonts.insert(id, font);
    }

    pub(crate) fn image(&self, key: (ObjectId, u32)) -> Option<Arc<Pixmap>> {
        self.lock().images.get(&key).cloned()
    }

    pub(crate) fn insert_image(&self, key: (ObjectId, u32), image: Arc<Pixmap>) {
        let mut inner = self.lock();
        if inner.images.contains_key(&key) {
            return;
        }
        self.make_room(&mut inner, image.data().len());
        inner.images.insert(key, image);
    }
}

impl Default for RenderCache {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for RenderCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.lock();
        f.debug_struct("RenderCache")
            .field("operations", &inner.ops.len())
            .field("fonts", &inner.fonts.len())
            .field("images", &inner.images.len())
            .field("bytes", &inner.bytes)
            .field("limit", &self.limit)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserting_an_entry_twice_counts_it_once() {
        let cache = RenderCache::new();
        let image = Arc::new(Pixmap::new(4, 4).unwrap());
        cache.insert_image(((1, 0), 1), image.clone());
        cache.insert_image(((1, 0), 1), image);
        assert_eq!(cache.memory_bytes(), 64);
    }
}
