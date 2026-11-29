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
            Ok(f) if !f.is_empty() => stream
                .decompressed_content_with_limit(MAX_STREAM_BYTES)
                .ok()
                // lopdf may already have decoded the stream (for example
                // while decrypting); fall back to the raw bytes.
                .or_else(|| Some(stream.content.clone())),
            _ => Some(stream.content.clone()),
        }
    }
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
