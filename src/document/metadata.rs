//! The document information dictionary and file attachments.

use crate::error::{Error, Result};
use lopdf::{Dictionary, Object, ObjectId, Stream, StringFormat};

use super::helpers::{lopdf_string_to_rust, pdf_text_string};
use super::types::Document;
use super::*;

impl Document {
    /// Returns the document's `/Info` metadata fields.
    ///
    /// All fields are `None` if the document has no `/Info` dictionary.
    pub fn metadata(&self) -> Result<PdfMetadata> {
        use lopdf::Object;

        let info_dict: Option<lopdf::Dictionary> = match self.inner.trailer.get(b"Info").ok() {
            Some(Object::Reference(id)) => self.inner.get_object(*id).ok().and_then(|o| {
                if let Object::Dictionary(d) = o {
                    Some(d.clone())
                } else {
                    None
                }
            }),
            Some(Object::Dictionary(d)) => Some(d.clone()),
            _ => None,
        };

        let field =
            |d: &lopdf::Dictionary, key: &[u8]| d.get(key).ok().and_then(lopdf_string_to_rust);

        Ok(match info_dict {
            Some(d) => PdfMetadata {
                title: field(&d, b"Title"),
                author: field(&d, b"Author"),
                subject: field(&d, b"Subject"),
                keywords: field(&d, b"Keywords"),
                creator: field(&d, b"Creator"),
            },
            None => PdfMetadata::default(),
        })
    }

    /// Writes (or replaces) the document's `/Info` metadata dictionary.
    ///
    /// Only `Some` fields are written; `None` fields are omitted.
    /// Can be called before or after adding text/shapes — metadata is independent of font subsetting.
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] if the document has already been saved.
    pub fn set_metadata(&mut self, meta: &PdfMetadata) -> Result<()> {
        self.ensure_not_finalized("set_metadata() called after save(); create a new Document")?;
        use lopdf::{Object, StringFormat};

        let mut dict = lopdf::Dictionary::new();
        let mut set = |key: &[u8], val: &Option<String>| {
            if let Some(s) = val {
                dict.set(
                    key,
                    Object::String(s.as_bytes().to_vec(), StringFormat::Literal),
                );
            }
        };
        set(b"Title", &meta.title);
        set(b"Author", &meta.author);
        set(b"Subject", &meta.subject);
        set(b"Keywords", &meta.keywords);
        set(b"Creator", &meta.creator);

        let info_id = self.inner.add_object(Object::Dictionary(dict));
        self.inner.trailer.set("Info", Object::Reference(info_id));
        Ok(())
    }

    /// Embeds a file as a PDF attachment.
    ///
    /// The attachment is stored in the document's `/Names /EmbeddedFiles` name tree
    /// and is visible in PDF viewers that support attachments (Adobe Acrobat, Preview, etc.).
    /// The data is compressed with FlateDecode before embedding.
    ///
    /// `mime_type` is stored as the `/Subtype` of the embedded stream (e.g. `"text/plain"`,
    /// `"image/png"`). Pass an empty string to omit it.
    ///
    /// # Errors
    /// Returns [`Error::InvalidInput`] if called after [`save`](Document::save) or if
    /// `filename` is empty.
    pub fn attach_file(&mut self, filename: &str, data: &[u8], mime_type: &str) -> Result<()> {
        self.ensure_not_finalized("attach_file after save() is not supported")?;
        if filename.is_empty() {
            return Err(Error::InvalidInput("filename must not be empty".into()));
        }

        // Build the EmbeddedFile stream.
        let mut ef_dict = Dictionary::new();
        ef_dict.set("Type", Object::Name(b"EmbeddedFile".to_vec()));
        if !mime_type.is_empty() {
            ef_dict.set("Subtype", Object::Name(mime_type.as_bytes().to_vec()));
        }
        let mut params = Dictionary::new();
        params.set("Size", Object::Integer(data.len() as i64));
        ef_dict.set("Params", Object::Dictionary(params));
        let mut ef_stream = Stream::new(ef_dict, data.to_vec());
        let _ = ef_stream.compress();
        let ef_id = self.inner.add_object(Object::Stream(ef_stream));

        // Build the Filespec dictionary.
        let mut fs_dict = Dictionary::new();
        fs_dict.set("Type", Object::Name(b"Filespec".to_vec()));
        fs_dict.set(
            "F",
            Object::String(filename.as_bytes().to_vec(), StringFormat::Literal),
        );
        fs_dict.set("UF", pdf_text_string(filename));
        let mut ef_ref_dict = Dictionary::new();
        ef_ref_dict.set("F", Object::Reference(ef_id));
        fs_dict.set("EF", Object::Dictionary(ef_ref_dict));
        let fs_id = self.inner.add_object(Object::Dictionary(fs_dict));

        // Insert into /Catalog /Names /EmbeddedFiles /Names array (sorted by filename).
        let root_ref = self.inner.trailer.get(b"Root")?.as_reference()?;

        // Get or create /Names dict in catalog.
        let names_id: ObjectId = {
            let catalog = self.inner.get_object(root_ref)?.as_dict()?;
            match catalog.get(b"Names").ok() {
                Some(Object::Reference(r)) => *r,
                Some(Object::Dictionary(_)) => {
                    // Inline dict — upgrade to indirect reference.
                    let d = catalog.get(b"Names")?.as_dict()?.clone();
                    let id = self.inner.add_object(Object::Dictionary(d));
                    self.inner
                        .get_object_mut(root_ref)?
                        .as_dict_mut()?
                        .set("Names", Object::Reference(id));
                    id
                }
                _ => {
                    let id = self.inner.add_object(Object::Dictionary(Dictionary::new()));
                    self.inner
                        .get_object_mut(root_ref)?
                        .as_dict_mut()?
                        .set("Names", Object::Reference(id));
                    id
                }
            }
        };

        // Get or create /EmbeddedFiles entry in /Names dict.
        let ef_names_id: ObjectId = {
            let names_dict = self.inner.get_object(names_id)?.as_dict()?;
            match names_dict.get(b"EmbeddedFiles").ok() {
                Some(Object::Reference(r)) => *r,
                Some(Object::Dictionary(_)) => {
                    let d = names_dict.get(b"EmbeddedFiles")?.as_dict()?.clone();
                    let id = self.inner.add_object(Object::Dictionary(d));
                    self.inner
                        .get_object_mut(names_id)?
                        .as_dict_mut()?
                        .set("EmbeddedFiles", Object::Reference(id));
                    id
                }
                _ => {
                    let mut d = Dictionary::new();
                    d.set("Names", Object::Array(vec![]));
                    let id = self.inner.add_object(Object::Dictionary(d));
                    self.inner
                        .get_object_mut(names_id)?
                        .as_dict_mut()?
                        .set("EmbeddedFiles", Object::Reference(id));
                    id
                }
            }
        };

        // Append [filename_string, filespec_ref] to the /Names array.
        let ef_names_dict = self.inner.get_object_mut(ef_names_id)?.as_dict_mut()?;
        let names_arr = match ef_names_dict.get_mut(b"Names") {
            Ok(obj) => obj.as_array_mut()?,
            Err(_) => {
                ef_names_dict.set("Names", Object::Array(vec![]));
                ef_names_dict.get_mut(b"Names")?.as_array_mut()?
            }
        };
        names_arr.push(Object::String(
            filename.as_bytes().to_vec(),
            StringFormat::Literal,
        ));
        names_arr.push(Object::Reference(fs_id));

        // PDF spec §7.9.6 requires /Names entries to be sorted ascending by key.
        // Sort in-place, treating the flat array as (key, value) pairs.
        let n = names_arr.len();
        if n >= 4 {
            let mut pairs: Vec<(Vec<u8>, Object)> = Vec::with_capacity(n / 2);
            let mut iter = std::mem::take(names_arr).into_iter();
            while let (Some(k), Some(v)) = (iter.next(), iter.next()) {
                let key_bytes = match &k {
                    Object::String(b, _) => b.clone(),
                    _ => vec![],
                };
                pairs.push((key_bytes, v));
            }
            pairs.sort_by(|a, b| a.0.cmp(&b.0));
            for (key_bytes, val) in pairs {
                names_arr.push(Object::String(key_bytes, StringFormat::Literal));
                names_arr.push(val);
            }
        }

        Ok(())
    }

    /// Returns information about all files attached to this document.
    ///
    /// Reads the `/Names /EmbeddedFiles` name tree. Only flat (non-nested) `/Names`
    /// arrays are currently traversed; hierarchical name trees with `/Kids` nodes are
    /// skipped.
    ///
    /// # Errors
    /// Returns [`Error::Pdf`] only on structurally malformed catalog data.
    pub fn list_attachments(&self) -> Result<Vec<AttachmentInfo>> {
        let root_ref = self.inner.trailer.get(b"Root")?.as_reference()?;
        let catalog = self.inner.get_object(root_ref)?.as_dict()?;

        let names_dict = match catalog.get(b"Names").ok() {
            Some(Object::Reference(r)) => self.inner.get_object(*r)?.as_dict()?.clone(),
            Some(Object::Dictionary(d)) => d.clone(),
            _ => return Ok(vec![]),
        };

        let ef_dict = match names_dict.get(b"EmbeddedFiles").ok() {
            Some(Object::Reference(r)) => self.inner.get_object(*r)?.as_dict()?.clone(),
            Some(Object::Dictionary(d)) => d.clone(),
            _ => return Ok(vec![]),
        };

        let names_arr = match ef_dict.get(b"Names").ok() {
            Some(Object::Array(a)) => a.clone(),
            _ => return Ok(vec![]),
        };

        let mut results = Vec::new();
        let mut iter = names_arr.iter();
        while let (Some(_key), Some(val)) = (iter.next(), iter.next()) {
            let fs_dict = match val {
                Object::Reference(r) => match self.inner.get_object(*r).ok() {
                    Some(o) => match o.as_dict().ok() {
                        Some(d) => d.clone(),
                        None => continue,
                    },
                    None => continue,
                },
                Object::Dictionary(d) => d.clone(),
                _ => continue,
            };

            // Resolve filename from /F entry.
            let filename = match fs_dict.get(b"F").ok() {
                Some(Object::String(bytes, _)) => String::from_utf8_lossy(bytes).into_owned(),
                _ => continue,
            };

            // Resolve the EmbeddedFile stream for size and MIME type.
            let (size, mime_type) = match fs_dict.get(b"EF").ok() {
                Some(ef_obj) => {
                    let ef_ref_dict = match ef_obj {
                        Object::Dictionary(d) => Some(d.clone()),
                        Object::Reference(r) => self
                            .inner
                            .get_object(*r)
                            .ok()
                            .and_then(|o| o.as_dict().ok().cloned()),
                        _ => None,
                    };
                    if let Some(efd) = ef_ref_dict {
                        let ef_stream_obj = match efd.get(b"F").ok() {
                            Some(Object::Reference(r)) => self.inner.get_object(*r).ok().cloned(),
                            _ => None,
                        };
                        if let Some(Object::Stream(s)) = ef_stream_obj {
                            let size = match s.dict.get(b"Params").ok() {
                                Some(Object::Dictionary(p)) => match p.get(b"Size").ok() {
                                    Some(Object::Integer(n)) => *n as usize,
                                    _ => 0,
                                },
                                _ => 0,
                            };
                            let mime = match s.dict.get(b"Subtype").ok() {
                                Some(Object::Name(n)) => {
                                    Some(String::from_utf8_lossy(n).into_owned())
                                }
                                _ => None,
                            };
                            (size, mime)
                        } else {
                            (0, None)
                        }
                    } else {
                        (0, None)
                    }
                }
                _ => (0, None),
            };

            results.push(AttachmentInfo {
                filename,
                size,
                mime_type,
            });
        }

        Ok(results)
    }
}
