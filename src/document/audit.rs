//! Structure inspection and repair.

use std::collections::HashSet;

use crate::{
    error::{Error, Result},
    extract::resolve_dict,
};
use lopdf::{Dictionary, Object, ObjectId, Stream};

use super::helpers::inherited_resources;
use super::types::Document;

fn count_content_streams(doc: &lopdf::Document, object: Option<&Object>) -> usize {
    let Some(object) = object else { return 0 };
    match object {
        Object::Array(items) => items
            .iter()
            .map(|item| count_content_streams(doc, Some(item)))
            .sum(),
        Object::Reference(id) => count_content_streams(doc, doc.get_object(*id).ok()),
        Object::Stream(_) => 1,
        _ => 0,
    }
}

fn collect_page_resource_ids(
    doc: &lopdf::Document,
    resources: Option<&Dictionary>,
    font_ids: &mut HashSet<ObjectId>,
    image_ids: &mut HashSet<ObjectId>,
) {
    let Some(resources) = resources else { return };
    if let Ok(fonts) = resources.get(b"Font")
        && let Some(fonts) = resolve_dict(doc, fonts)
    {
        for (_, object) in fonts.iter() {
            if let Object::Reference(id) = object {
                font_ids.insert(*id);
            }
        }
    }
    if let Ok(xobjects) = resources.get(b"XObject")
        && let Some(xobjects) = resolve_dict(doc, xobjects)
    {
        for (_, object) in xobjects.iter() {
            let Ok(id) = object.as_reference() else {
                continue;
            };
            let Some(Object::Stream(stream)) = doc.get_object(id).ok() else {
                continue;
            };
            if stream
                .dict
                .get(b"Subtype")
                .ok()
                .and_then(|value| value.as_name().ok())
                == Some(b"Image")
            {
                image_ids.insert(id);
            }
        }
    }
}

fn page_parent_depth(doc: &lopdf::Document, page: &Dictionary) -> Result<usize> {
    let mut depth = 0;
    let mut parent = page.get(b"Parent").ok();
    while let Some(Object::Reference(id)) = parent
        && depth < 64
    {
        depth += 1;
        let parent_dict = doc.get_object(*id)?.as_dict()?;
        parent = parent_dict.get(b"Parent").ok();
    }
    Ok(depth)
}

fn count_outline_items(doc: &lopdf::Document, object: &Object) -> usize {
    let Some(dict) = resolve_dict(doc, object) else {
        return 0;
    };
    // Iterative, visiting each item once: hostile outlines can loop or nest
    // without end.
    let mut pending: Vec<&Object> = dict.get(b"First").ok().into_iter().collect();
    let mut seen = std::collections::HashSet::new();
    let mut count = 0;
    while let Some(next) = pending.pop() {
        let Object::Reference(id) = next else {
            continue;
        };
        if !seen.insert(*id) {
            continue;
        }
        count += 1;
        let Ok(item) = doc.get_object(*id).and_then(|object| object.as_dict()) else {
            continue;
        };
        pending.extend(item.get(b"First").ok());
        pending.extend(item.get(b"Next").ok());
    }
    count
}

impl Document {
    /// Captures a bounded summary of the document's common object-graph areas.
    ///
    /// The result is intended for before/after preservation checks around
    /// high-level mutations. It does not claim byte-for-byte equivalence or
    /// expose arbitrary `lopdf` objects.
    pub fn structure_audit(&self) -> Result<crate::document::StructureAudit> {
        let mut stream_count = 0;
        let mut annotation_count = 0;
        let mut xobject_count = 0;
        let mut form_field_count = 0;

        for object in self.inner.objects.values() {
            let dict = match object {
                Object::Dictionary(dict) => Some(dict),
                Object::Stream(stream) => {
                    stream_count += 1;
                    Some(&stream.dict)
                }
                _ => None,
            };
            let Some(dict) = dict else { continue };

            if matches!(dict.get(b"Type").ok(), Some(Object::Name(name)) if name == b"Annot") {
                annotation_count += 1;
            }
            if matches!(dict.get(b"Type").ok(), Some(Object::Name(name)) if name == b"XObject")
                || matches!(dict.get(b"Subtype").ok(), Some(Object::Name(name)) if name == b"Form" || name == b"Image")
            {
                xobject_count += 1;
            }
            if dict.has(b"FT") {
                form_field_count += 1;
            }
        }

        let root = self.inner.trailer.get(b"Root")?.as_reference()?;
        let catalog = self.inner.get_object(root)?.as_dict()?;
        let attachment_count = self.list_attachments()?.len();

        Ok(crate::document::StructureAudit {
            object_count: self.inner.objects.len(),
            page_count: self.page_count(),
            stream_count,
            annotation_count,
            xobject_count,
            form_field_count,
            attachment_count,
            has_metadata: self.inner.trailer.get(b"Info").is_ok(),
            has_outline: catalog.get(b"Outlines").is_ok(),
            has_names: catalog.get(b"Names").is_ok(),
        })
    }

    /// Captures the legacy structural report retained for patch-version compatibility.
    pub fn audit_structure(&self) -> Result<crate::document::StructureReport> {
        let pages = self.inner.get_pages();
        let mut content_stream_count = 0;
        let mut font_ids = HashSet::new();
        let mut image_ids = HashSet::new();
        let mut page_tree_depth = 0;

        for page_id in pages.values() {
            let page = self.inner.get_object(*page_id)?.as_dict()?;
            content_stream_count += count_content_streams(&self.inner, page.get(b"Contents").ok());
            let resources = inherited_resources(&self.inner, *page_id);
            collect_page_resource_ids(
                &self.inner,
                resources.as_ref(),
                &mut font_ids,
                &mut image_ids,
            );
            page_tree_depth = page_tree_depth.max(page_parent_depth(&self.inner, page)?);
        }

        let outline_count = self
            .inner
            .catalog()
            .ok()
            .and_then(|catalog| catalog.get(b"Outlines").ok())
            .map(|object| count_outline_items(&self.inner, object))
            .unwrap_or(0);

        Ok(crate::document::StructureReport {
            page_count: pages.len() as u32,
            object_count: self.inner.objects.len(),
            page_tree_depth,
            content_stream_count,
            font_count: font_ids.len(),
            image_count: image_ids.len(),
            outline_count,
        })
    }

    /// Compares the current structure with a previously captured audit.
    pub fn mutation_report(
        &self,
        before: &crate::document::StructureReport,
    ) -> Result<crate::document::MutationReport> {
        let after = self.audit_structure()?;
        Ok(crate::document::MutationReport {
            before: *before,
            after,
            page_count_delta: after.page_count as i64 - before.page_count as i64,
            object_count_delta: after.object_count as i64 - before.object_count as i64,
            content_stream_count_delta: after.content_stream_count as i64
                - before.content_stream_count as i64,
            font_count_delta: after.font_count as i64 - before.font_count as i64,
            image_count_delta: after.image_count as i64 - before.image_count as i64,
            outline_count_delta: after.outline_count as i64 - before.outline_count as i64,
        })
    }

    /// Repairs only a page's top-level `/Contents` value.
    ///
    /// Valid single-stream, direct-array, and indirect-array representations
    /// are preserved. A missing entry or an invalid/dangling value is replaced
    /// with a new empty stream and reported; nested stream contents are never
    /// guessed at or rewritten.
    pub fn repair_page_contents(&mut self, page: u32) -> Result<crate::document::RepairReport> {
        self.ensure_not_finalized(
            "cannot repair page contents after save(); create a new Document",
        )?;
        let page_id = self
            .inner
            .get_pages()
            .get(&page)
            .copied()
            .ok_or(Error::PageNotFound(page))?;
        let contents = self
            .inner
            .get_object(page_id)?
            .as_dict()?
            .get(b"Contents")
            .ok()
            .cloned();

        let warning = match contents {
            None => Some(crate::document::RepairWarning {
                kind: crate::document::RepairWarningKind::MissingContents,
                message: "page has no /Contents entry; created an empty stream".into(),
            }),
            Some(Object::Reference(reference)) => {
                let valid = self
                    .inner
                    .get_object(reference)
                    .map(|object| matches!(object, Object::Stream(_) | Object::Array(_)))
                    .unwrap_or(false);
                if valid {
                    None
                } else {
                    Some(crate::document::RepairWarning {
                        kind: crate::document::RepairWarningKind::DanglingContentsReference,
                        message: format!(
                            "page /Contents reference {} {} does not resolve to a stream or array",
                            reference.0, reference.1
                        ),
                    })
                }
            }
            Some(Object::Array(_)) | Some(Object::Stream(_)) => None,
            Some(_) => Some(crate::document::RepairWarning {
                kind: crate::document::RepairWarningKind::InvalidContentsValue,
                message: "page /Contents has an unsupported direct value; created an empty stream"
                    .into(),
            }),
        };

        let Some(warning) = warning else {
            return Ok(crate::document::RepairReport {
                page,
                changed: false,
                warnings: Vec::new(),
            });
        };

        let stream_id = self
            .inner
            .add_object(Object::Stream(Stream::new(Dictionary::new(), Vec::new())));
        self.inner
            .get_object_mut(page_id)?
            .as_dict_mut()?
            .set("Contents", Object::Reference(stream_id));
        Ok(crate::document::RepairReport {
            page,
            changed: true,
            warnings: vec![warning],
        })
    }

    /// Repairs only a page's top-level `/Resources` value.
    ///
    /// Valid direct and indirect resource dictionaries are preserved. A
    /// missing entry is materialized from the page-tree inheritance chain when
    /// possible; only when no valid inherited dictionary exists is an empty
    /// dictionary created and reported. Invalid/dangling explicit values are
    /// replaced with an empty dictionary and reported; nested resource entries
    /// are never guessed at.
    pub fn repair_page_resources(&mut self, page: u32) -> Result<crate::document::RepairReport> {
        self.ensure_not_finalized(
            "cannot repair page resources after save(); create a new Document",
        )?;
        let page_id = self
            .inner
            .get_pages()
            .get(&page)
            .copied()
            .ok_or(Error::PageNotFound(page))?;
        let resources = self
            .inner
            .get_object(page_id)?
            .as_dict()?
            .get(b"Resources")
            .ok()
            .cloned();

        let inherited = resources
            .is_none()
            .then(|| inherited_resources(&self.inner, page_id));
        let (replacement, warning) = match resources {
            None => match inherited.flatten() {
                Some(resources) => (resources, None),
                None => (
                    Dictionary::new(),
                    Some(crate::document::RepairWarning {
                        kind: crate::document::RepairWarningKind::MissingResources,
                        message: "page has no /Resources entry and no valid inherited resources; created an empty dictionary".into(),
                    }),
                ),
            },
            Some(Object::Reference(reference)) => {
                let valid = self
                    .inner
                    .get_object(reference)
                    .map(|object| matches!(object, Object::Dictionary(_)))
                    .unwrap_or(false);
                if valid {
                    return Ok(crate::document::RepairReport {
                        page,
                        changed: false,
                        warnings: Vec::new(),
                    });
                } else {
                    (
                        Dictionary::new(),
                        Some(crate::document::RepairWarning {
                            kind: crate::document::RepairWarningKind::DanglingResourcesReference,
                            message: format!(
                                "page /Resources reference {} {} does not resolve to a dictionary",
                                reference.0, reference.1
                            ),
                        }),
                    )
                }
            }
            Some(Object::Dictionary(_)) => {
                return Ok(crate::document::RepairReport {
                    page,
                    changed: false,
                    warnings: Vec::new(),
                });
            }
            Some(_) => (
                Dictionary::new(),
                Some(crate::document::RepairWarning {
                    kind: crate::document::RepairWarningKind::InvalidResourcesValue,
                    message:
                        "page /Resources has an unsupported direct value; created an empty dictionary"
                            .into(),
                }),
            ),
        };

        self.inner
            .get_object_mut(page_id)?
            .as_dict_mut()?
            .set("Resources", Object::Dictionary(replacement));
        Ok(crate::document::RepairReport {
            page,
            changed: true,
            warnings: warning.into_iter().collect(),
        })
    }
}
