//! Small helpers for reading the lopdf object graph while rendering.

use lopdf::{Dictionary, Object, Stream};

/// Upper bound for one decoded stream (content, image or function data).
pub(crate) const MAX_STREAM_BYTES: usize = 256 * 1024 * 1024;

/// Read access to the document's objects.
#[derive(Clone, Copy)]
pub(crate) struct Res<'a> {
    pub(crate) doc: &'a lopdf::Document,
}

impl<'a> Res<'a> {
    pub(crate) fn new(doc: &'a lopdf::Document) -> Self {
        Self { doc }
    }

    /// Follow references (bounded, to survive cycles).
    pub(crate) fn resolve<'b>(&self, mut obj: &'b Object) -> Option<&'b Object>
    where
        'a: 'b,
    {
        for _ in 0..16 {
            match obj {
                Object::Reference(id) => obj = self.doc.get_object(*id).ok()?,
                other => return Some(other),
            }
        }
        None
    }

    pub(crate) fn dict<'b>(&self, obj: &'b Object) -> Option<&'b Dictionary>
    where
        'a: 'b,
    {
        match self.resolve(obj)? {
            Object::Dictionary(d) => Some(d),
            Object::Stream(s) => Some(&s.dict),
            _ => None,
        }
    }

    pub(crate) fn stream<'b>(&self, obj: &'b Object) -> Option<&'b Stream>
    where
        'a: 'b,
    {
        match self.resolve(obj)? {
            Object::Stream(s) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn int(&self, obj: &Object) -> Option<i64> {
        match self.resolve(obj)? {
            Object::Integer(i) => Some(*i),
            Object::Real(r) => Some(*r as i64),
            _ => None,
        }
    }

    pub(crate) fn name<'b>(&self, obj: &'b Object) -> Option<&'b [u8]>
    where
        'a: 'b,
    {
        match self.resolve(obj)? {
            Object::Name(n) => Some(n),
            _ => None,
        }
    }

    /// Decoded data of a stream with non-image filters applied.
    pub(crate) fn stream_data(&self, stream: &Stream) -> Option<Vec<u8>> {
        match stream.filters() {
            Ok(f) if !f.is_empty() => decompress(stream)
                // lopdf may already have decoded the stream (for example
                // while decrypting); fall back to the raw bytes.
                .or_else(|| Some(stream.content.clone())),
            _ => Some(stream.content.clone()),
        }
    }
}

/// Decode a stream's filters. A plain FlateDecode stream is inflated here,
/// tolerating damage the way viewers do: a bad Adler-32 checksum or a
/// truncated tail keeps every byte inflated so far (lopdf may stop short
/// on such streams without reporting an error).
pub(crate) fn decompress(stream: &Stream) -> Option<Vec<u8>> {
    lenient_flate(stream).or_else(|| {
        stream
            .decompressed_content_with_limit(MAX_STREAM_BYTES)
            .ok()
    })
}

fn lenient_flate(stream: &Stream) -> Option<Vec<u8>> {
    let filters = stream.filters().ok()?;
    if filters.len() != 1 || filters[0] != b"FlateDecode" {
        return None;
    }
    let predictor = match stream.dict.get(b"DecodeParms") {
        Ok(Object::Dictionary(d)) => d.get(b"Predictor").ok().and_then(|o| o.as_i64().ok()),
        Ok(Object::Array(a)) => a
            .first()
            .and_then(|o| o.as_dict().ok())
            .and_then(|d| d.get(b"Predictor").ok())
            .and_then(|o| o.as_i64().ok()),
        _ => None,
    };
    if predictor.is_some_and(|p| p > 1) {
        return None;
    }
    let data: &[u8] = &stream.content;
    // Skip the two-byte zlib header when there is one.
    let body = match data {
        [cmf, flg, rest @ ..]
            if cmf & 0x0F == 8 && (u16::from(*cmf) << 8 | u16::from(*flg)) % 31 == 0 =>
        {
            rest
        }
        _ => data,
    };
    let out = match miniz_oxide::inflate::decompress_to_vec_with_limit(body, MAX_STREAM_BYTES) {
        Ok(v) => v,
        Err(e) => e.output,
    };
    (!out.is_empty()).then_some(out)
}

pub(crate) fn num(res: &Res, obj: &Object) -> Option<f32> {
    match res.resolve(obj)? {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(r) => Some(*r),
        _ => None,
    }
}

pub(crate) fn num_array(res: &Res, obj: &Object) -> Option<Vec<f32>> {
    res.resolve(obj)?
        .as_array()
        .ok()?
        .iter()
        .map(|o| num(res, o))
        .collect()
}

/// Operand helper: a number from a content-stream operand.
pub(crate) fn op_num(obj: &Object) -> Option<f32> {
    match obj {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(r) => Some(*r),
        _ => None,
    }
}

/// The page's (or form's) resource dictionary chain: lookups try each in turn.
#[derive(Clone, Copy)]
pub(crate) struct Resources<'a> {
    pub(crate) dict: Option<&'a Dictionary>,
}

impl<'a> Resources<'a> {
    /// Find `name` inside the resource category `category` (e.g. `XObject`).
    pub(crate) fn lookup(&self, res: &Res<'a>, category: &[u8], name: &[u8]) -> Option<&'a Object> {
        let dict = self.dict?;
        let cat = res.dict(dict.get(category).ok()?)?;
        let obj = cat.get(name).ok()?;
        Some(obj)
    }
}
