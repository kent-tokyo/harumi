//! Font information gathered from `/Resources/Font`.

use super::cmap::{normalize_cmap_lines, parse_normalized_cmap, parse_normalized_cmap_text};
use super::encoding::{build_encoding_map, ligature_texts};
use super::page::{object_number, width_number};
use super::types::{ExtractionWarning, WarningKind};
use crate::codec::cmap::CMap;
use lopdf::{Dictionary, Object, ObjectId};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

/// The fonts of one resource dictionary, by name.
pub(crate) type FontMap = HashMap<Vec<u8>, Rc<FontInfo>>;

/// Fonts already read, by object, for resource dictionaries that share them
/// (a page and its Form XObjects). Only valid while the document is unchanged.
pub(crate) type FontCache = HashMap<ObjectId, Rc<FontInfo>>;

pub(crate) struct FontInfo {
    pub(crate) to_unicode: BTreeMap<u16, char>,
    /// Full ToUnicode output, including mappings containing multiple UTF-16
    /// code units. `to_unicode` is retained for legacy single-char consumers.
    pub(crate) to_unicode_text: BTreeMap<u16, String>,
    pub(crate) dw: u32,
    pub(crate) w_runs: Vec<WidthRun>,
    /// 1 for simple fonts (Type1, TrueType), 2 for CID fonts (Type0).
    pub(crate) bytes_per_char: u8,
    /// For Type0 fonts with Identity-H/V encoding and no ToUnicode: treat the 2-byte GID
    /// directly as a Unicode scalar value (char::from_u32). Best-effort heuristic.
    pub(crate) identity_fallback: bool,
    pub(crate) base_font: String,
    pub(crate) is_bold: bool,
    pub(crate) is_italic: bool,
    pub(crate) font_family: String,
    /// True for Type0 fonts using the PDF vertical-writing encoding.
    pub(crate) vertical: bool,
    pub(crate) vertical_default: i32,
    pub(crate) vertical_runs: Vec<VerticalWidthRun>,
    /// Vertical origin height `vy` from `/DW2`, in 1/1000 em (default 880).
    pub(crate) vertical_origin: i32,
    /// Font ascent in em (from `/FontDescriptor`, or a default).
    pub(crate) ascent: f32,
    /// Font descent in em, negative (from `/FontDescriptor`, or a default).
    pub(crate) descent: f32,
    /// Maps character codes to CIDs before width lookup when the encoding is
    /// a predefined non-identity CMap (Adobe-Japan1 `H`/`V`).
    pub(crate) code_to_cid: Option<crate::cjk_cid::Japan1Codes>,
    /// Predefined Unicode or legacy Chinese/Korean CMap whose codes are
    /// decoded directly when the font has no `/ToUnicode`.
    pub(crate) predefined: Option<crate::cjk_cid::PredefinedCodes>,
    /// Maps codes of a legacy Chinese / Korean predefined CMap (GBK, Big
    /// Five, UHC, …) to CIDs before width lookup.
    pub(crate) legacy_cids: Option<crate::cjk_cid::LegacyCids>,
    /// Maps Unicode CMap codes (including four-byte codes) to width CIDs.
    pub(crate) unicode_cids: Option<crate::cjk_cid::UnicodeCids>,
    /// Explicit ToUnicode entries for longer codes of a named Unicode CMap.
    pub(crate) wide_to_unicode: BTreeMap<u32, String>,
    /// Embedded `/Encoding` CMap with codes of several lengths.
    pub(crate) embedded_cmap: Option<CMap>,
    /// CJK collection whose CID → Unicode table was needed but is not
    /// compiled in (its cargo feature is off).
    pub(crate) missing_table: Option<crate::cjk_cid::Collection>,
    /// The code that shows a space, looked up once per font.
    pub(crate) space_code: std::sync::OnceLock<Option<u16>>,
}

pub(crate) struct WidthRun {
    pub(crate) start_gid: u16,
    pub(crate) widths: Vec<u32>,
}

pub(crate) struct VerticalWidthRun {
    pub(crate) start_gid: u16,
    pub(crate) widths: Vec<i32>,
}

impl FontInfo {
    /// Mixed one/two-byte predefined CMap, when the font uses one.
    pub(crate) fn mixed_cmap(&self) -> Option<crate::cjk_cid::MixedCMap> {
        match self.code_to_cid {
            Some(crate::cjk_cid::Japan1Codes::Mixed(m)) => Some(m),
            _ => None,
        }
    }

    pub(super) fn space_code(&self) -> Option<u16> {
        *self.space_code.get_or_init(|| {
            if self.to_unicode_text.is_empty() {
                return self
                    .to_unicode
                    .iter()
                    .find(|&(_, &ch)| ch == ' ')
                    .map(|(&gid, _)| gid);
            }
            self.to_unicode_text
                .iter()
                .find(|&(gid, text)| text == " " || self.to_unicode.get(gid) == Some(&' '))
                .map(|(&gid, _)| gid)
                .or_else(|| {
                    // Ligature texts alone do not name the space.
                    self.to_unicode
                        .iter()
                        .find(|&(_, &ch)| ch == ' ')
                        .map(|(&gid, _)| gid)
                })
        })
    }

    /// The codes of a shown string, for fonts whose codes are read by their
    /// encoding CMap; `None` for fixed one- or two-byte fonts.
    pub(super) fn coded(&self, bytes: &[u8]) -> Option<Vec<crate::cjk_cid::PredefinedCode>> {
        if let Some(cmap) = &self.embedded_cmap {
            let codes =
                cmap.codes(bytes)
                    .into_iter()
                    .map(|(code, len)| crate::cjk_cid::PredefinedCode {
                        code,
                        len,
                        ch: None,
                    });
            return Some(codes.collect());
        }
        Some(self.predefined?.decode(bytes))
    }

    pub(super) fn is_coded(&self) -> bool {
        self.predefined.is_some() || self.embedded_cmap.is_some()
    }

    pub(super) fn cid_for_code(&self, code: u32) -> Option<u16> {
        if let Some(cmap) = &self.embedded_cmap {
            return u16::try_from(cmap.cid(code)).ok();
        }
        if let Some(map) = self.unicode_cids {
            return Some(map.cid(code));
        }
        if let Some(legacy) = self.legacy_cids {
            return Some(legacy.cid(code).unwrap_or(0));
        }
        let code = u16::try_from(code).ok()?;
        Some(
            self.code_to_cid
                .and_then(|map| map.cid(code))
                .unwrap_or(code),
        )
    }

    pub(crate) fn advance_width(&self, code: u16) -> u32 {
        self.advance_for_code(u32::from(code))
    }

    pub(crate) fn advance_for_code(&self, code: u32) -> u32 {
        if let Some(cid) = self.cid_for_code(code) {
            for run in &self.w_runs {
                if let Some(width) = cid
                    .checked_sub(run.start_gid)
                    .and_then(|index| run.widths.get(usize::from(index)))
                {
                    return *width;
                }
            }
        }
        self.dw
    }

    pub(crate) fn vertical_advance(&self, code: u16) -> i32 {
        self.vertical_advance_for_code(u32::from(code))
    }

    pub(crate) fn vertical_advance_for_code(&self, code: u32) -> i32 {
        if let Some(cid) = self.cid_for_code(code) {
            for run in &self.vertical_runs {
                if let Some(width) = cid
                    .checked_sub(run.start_gid)
                    .and_then(|index| run.widths.get(usize::from(index)))
                {
                    return *width;
                }
            }
        }
        self.vertical_default
    }

    pub(super) fn predefined_text(
        &self,
        code: crate::cjk_cid::PredefinedCode,
    ) -> Option<std::borrow::Cow<'_, str>> {
        if let Ok(raw) = u16::try_from(code.code)
            && let Some(text) = self.to_unicode_text.get(&raw)
        {
            return Some(std::borrow::Cow::Borrowed(text));
        }
        if let Some(text) = self.wide_to_unicode.get(&code.code) {
            return Some(std::borrow::Cow::Borrowed(text));
        }
        code.ch.map(|ch| std::borrow::Cow::Owned(ch.to_string()))
    }
}

pub(crate) fn resolve_dict<'a>(
    doc: &'a lopdf::Document,
    obj: &'a Object,
) -> Option<&'a Dictionary> {
    match obj {
        Object::Dictionary(d) => Some(d),
        Object::Reference(id) => doc.get_object(*id).ok()?.as_dict().ok(),
        _ => None,
    }
}

/// Parse PostScript font name into (base_font, is_bold, is_italic, font_family).
///
/// Strips subset prefixes like "ABCDEF+" before analysis.
/// Family is extracted as the portion before the first "-" or ",".
pub(super) fn parse_font_attributes(raw: &str) -> (String, bool, bool, String) {
    let name = raw.split('+').next_back().unwrap_or(raw);
    let lower = name.to_lowercase();
    let is_bold = [
        "bold",
        "heavy",
        "black",
        "semibold",
        "demibold",
        "extrabold",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    let is_italic = ["italic", "oblique", "slanted"]
        .iter()
        .any(|kw| lower.contains(kw));
    let family = name.split(['-', ',']).next().unwrap_or(name).to_string();
    (name.to_string(), is_bold, is_italic, family)
}

/// The `/Resources` of the page or of its closest ancestor that has one
/// (PDF spec §7.7.3 inheritance).
fn inherited_resources(doc: &lopdf::Document, page_id: ObjectId) -> Option<&Dictionary> {
    let mut current_id = page_id;
    for _ in 0..64 {
        let dict = doc.get_object(current_id).ok()?.as_dict().ok()?;
        if let Ok(resources) = dict.get(b"Resources") {
            return resolve_dict(doc, resources);
        }
        current_id = dict.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

/// Names and ids of the XObjects in the inherited page resources.
fn inherited_xobjects(doc: &lopdf::Document, page_id: ObjectId) -> Vec<(&Vec<u8>, ObjectId)> {
    inherited_resources(doc, page_id)
        .and_then(|res| resolve_dict(doc, res.get(b"XObject").ok()?))
        .map(|xobjects| {
            xobjects
                .iter()
                .filter_map(|(name, value)| Some((name, value.as_reference().ok()?)))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn collect_fonts(doc: &lopdf::Document, page_id: ObjectId) -> FontMap {
    collect_fonts_verbose(doc, page_id, &mut Vec::new(), &mut FontCache::new())
}

/// Collect non-stroking opacity values from the inherited page `/ExtGState`
/// resources. Values outside the PDF alpha range are ignored defensively.
pub(super) fn collect_extgstates(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> HashMap<Vec<u8>, f32> {
    inherited_resources(doc, page_id)
        .map(|res| collect_extgstates_from_resources(doc, res))
        .unwrap_or_default()
}

pub(super) fn collect_extgstates_from_resources(
    doc: &lopdf::Document,
    resources_dict: &Dictionary,
) -> HashMap<Vec<u8>, f32> {
    let mut result = HashMap::new();
    let Ok(ext_obj) = resources_dict.get(b"ExtGState") else {
        return result;
    };
    let Some(ext_dict) = resolve_dict(doc, ext_obj) else {
        return result;
    };
    for (name, value) in ext_dict.iter() {
        let Some(gs) = resolve_dict(doc, value) else {
            continue;
        };
        let Some(opacity) = gs
            .get(b"ca")
            .ok()
            .and_then(object_number)
            .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        else {
            continue;
        };
        result.insert(name.to_vec(), opacity);
    }
    result
}

pub(super) fn collect_fonts_verbose(
    doc: &lopdf::Document,
    page_id: ObjectId,
    warnings: &mut Vec<ExtractionWarning>,
    cache: &mut FontCache,
) -> FontMap {
    inherited_resources(doc, page_id)
        .map(|res| collect_fonts_from_resources_verbose(doc, res, warnings, cache))
        .unwrap_or_default()
}

/// [`collect_fonts`] sharing `cache` with other calls on the same document.
pub(crate) fn collect_fonts_cached(
    doc: &lopdf::Document,
    page_id: ObjectId,
    cache: &mut FontCache,
) -> FontMap {
    collect_fonts_verbose(doc, page_id, &mut Vec::new(), cache)
}

/// [`collect_fonts_from_resources`] sharing `cache` with other calls on the same
/// document.
pub(crate) fn collect_fonts_from_resources_cached(
    doc: &lopdf::Document,
    resources_dict: &Dictionary,
    cache: &mut FontCache,
) -> FontMap {
    collect_fonts_from_resources_verbose(doc, resources_dict, &mut Vec::new(), cache)
}

/// Collect fonts from a resources dictionary directly.
/// Used by both page-level and Form-XObject font collection.
pub(crate) fn collect_fonts_from_resources(
    doc: &lopdf::Document,
    resources_dict: &Dictionary,
) -> FontMap {
    collect_fonts_from_resources_verbose(
        doc,
        resources_dict,
        &mut Vec::new(),
        &mut FontCache::new(),
    )
}

pub(super) fn collect_fonts_from_resources_verbose(
    doc: &lopdf::Document,
    resources_dict: &Dictionary,
    warnings: &mut Vec<ExtractionWarning>,
    cache: &mut FontCache,
) -> FontMap {
    let mut fonts = HashMap::new();
    let Ok(font_obj) = resources_dict.get(b"Font") else {
        return fonts;
    };
    let Some(font_dict) = resolve_dict(doc, font_obj) else {
        return fonts;
    };
    collect_font_dict_entries_verbose(doc, font_dict, &mut fonts, warnings, cache);
    fonts
}

/// Walk up /Parent chain and return XObject IDs from the first
/// /Resources/XObject dict found (PDF spec §7.7.3 inheritance).
pub(crate) fn collect_inherited_xobject_ids(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> Vec<ObjectId> {
    inherited_xobjects(doc, page_id)
        .into_iter()
        .map(|(_, id)| id)
        .collect()
}

/// Like `collect_inherited_xobject_ids` but returns a `name → ObjectId` map so that
/// `extract_text_from_xobjects` can look up XObjects by the name used in a `Do` operator.
pub(super) fn collect_inherited_xobject_name_map(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> HashMap<Vec<u8>, ObjectId> {
    inherited_xobjects(doc, page_id)
        .into_iter()
        .map(|(name, id)| (name.clone(), id))
        .collect()
}

pub(super) fn collect_font_dict_entries_verbose(
    doc: &lopdf::Document,
    font_dict: &Dictionary,
    fonts: &mut FontMap,
    warnings: &mut Vec<ExtractionWarning>,
    cache: &mut FontCache,
) {
    for (name, font_ref) in font_dict.iter() {
        let font_dict = resolve_dict(doc, font_ref);
        let subtype = font_dict
            .and_then(|dict| dict.get(b"Subtype").ok())
            .and_then(|object| match object {
                Object::Name(value) => Some(String::from_utf8_lossy(value).into_owned()),
                _ => None,
            });
        let supported = subtype.as_deref().is_some_and(|value| {
            matches!(value, "Type0" | "Type1" | "MMType1" | "TrueType" | "Type3")
        });
        if !supported {
            let detail = subtype
                .as_deref()
                .map_or_else(|| "missing or malformed".to_owned(), str::to_owned);
            warnings.push(ExtractionWarning {
                kind: WarningKind::UnsupportedFontSubtype,
                stream_id: None,
                message: format!(
                    "font /{} has unsupported {} /Subtype; referenced text was skipped",
                    String::from_utf8_lossy(name),
                    detail
                ),
            });
        }
        let identity_v = font_dict.is_some_and(|dict| {
            dict.get(b"Encoding").ok() == Some(&Object::Name(b"Identity-V".to_vec()))
        });
        if subtype.as_deref() == Some("Type0") && identity_v {
            warnings.push(ExtractionWarning {
                kind: WarningKind::UnsupportedVerticalWriting,
                stream_id: None,
                message: format!(
                    "font /{} uses /Identity-V; vertical writing metrics and reflow remain best-effort",
                    String::from_utf8_lossy(name)
                ),
            });
        }
    }
    insert_font_infos(doc, font_dict, fonts, cache);
    for (name, font_info) in fonts.iter() {
        if let Some(collection) = font_info.missing_table {
            warnings.push(ExtractionWarning {
                kind: WarningKind::MissingToUnicodeCMap,
                stream_id: None,
                message: format!(
                    "font /{} has no /ToUnicode and uses Adobe-{:?}; enable the `{}` feature to decode its text",
                    String::from_utf8_lossy(name),
                    collection,
                    collection.feature()
                ),
            });
        }
        if font_info.identity_fallback {
            warnings.push(ExtractionWarning {
                kind: WarningKind::MissingToUnicodeCMap,
                stream_id: None,
                message: format!(
                    "font /{} has no usable /ToUnicode CMap; Identity fallback was used",
                    String::from_utf8_lossy(name)
                ),
            });
        }
    }
}

pub(super) fn collect_type0_font(
    fd: &Dictionary,
    doc: &lopdf::Document,
    base_font: String,
    is_bold: bool,
    is_italic: bool,
    font_family: String,
) -> Option<FontInfo> {
    let cmap = to_unicode_cmap(fd, doc);
    let cmap = cmap.as_deref();
    let to_unicode = cmap.map(parse_normalized_cmap).unwrap_or_default();
    let to_unicode_text = cmap
        .and_then(|c| non_empty(parse_normalized_cmap_text(c)))
        .unwrap_or_else(|| {
            to_unicode
                .iter()
                .map(|(&gid, &ch)| (gid, ch.to_string()))
                .collect()
        });
    let mut to_unicode = to_unicode;
    let mut to_unicode_text = to_unicode_text;

    let desc_obj = resolve_object(doc, fd.get(b"DescendantFonts").ok()?)?;
    let Object::Array(desc_arr) = desc_obj else {
        return None;
    };
    let cid_obj = resolve_object(doc, desc_arr.first()?)?;
    let Ok(cid_dict) = cid_obj.as_dict() else {
        return None;
    };

    // Without ToUnicode, an Adobe-Japan1 font (typically non-embedded
    // MS-Gothic/Ryumin) can still be decoded through the collection's
    // CID -> Unicode table.
    let encoding_name = fd
        .get(b"Encoding")
        .ok()
        .and_then(|object| resolve_object(doc, object))
        .and_then(|object| object.as_name().ok());
    let mut code_to_cid = None;
    let mut predefined = None;
    let mut missing_table = None;
    let collection = cid_ordering(doc, cid_dict)
        .and_then(|o| crate::cjk_cid::Collection::from_ordering(o.as_bytes()));
    let predefined_codes = encoding_name.and_then(crate::cjk_cid::PredefinedCodes::from_cmap_name);
    let embedded_cmap = variable_length_cmap(doc, fd);
    let wide_to_unicode = if embedded_cmap.is_some()
        || matches!(
            predefined_codes,
            Some(crate::cjk_cid::PredefinedCodes::Unicode(
                crate::cjk_cid::UnicodeForm::Utf8
                    | crate::cjk_cid::UnicodeForm::Utf16
                    | crate::cjk_cid::UnicodeForm::Utf32
            ))
        ) {
        cmap.map(parse_normalized_cmap_text::<u32>)
            .unwrap_or_default()
            .into_iter()
            .filter(|&(code, _)| code > u32::from(u16::MAX))
            .collect()
    } else {
        BTreeMap::new()
    };
    let has_to_unicode = !to_unicode.is_empty() || !to_unicode_text.is_empty();
    if matches!(
        predefined_codes,
        Some(crate::cjk_cid::PredefinedCodes::Unicode(_))
    ) || !has_to_unicode && predefined_codes.is_some()
    {
        // Unicode and legacy Chinese/Korean CMaps: the codes are the text.
        predefined = predefined_codes;
    } else if !has_to_unicode && collection == Some(crate::cjk_cid::Collection::Japan1) {
        use crate::cjk_cid::{Japan1Codes, MixedCMap};
        let codes = match encoding_name {
            None | Some(b"Identity-H" | b"Identity-V") => Some(Japan1Codes::Identity),
            Some(b"H" | b"V") => Some(Japan1Codes::Jis),
            Some(name) => MixedCMap::from_encoding_name(name).map(Japan1Codes::Mixed),
        };
        if let Some(codes) = codes {
            let collection = crate::cjk_cid::Collection::Japan1;
            let mut insert = |code, cid| {
                insert_cid_text(collection, code, cid, &mut to_unicode, &mut to_unicode_text)
            };
            match codes {
                Japan1Codes::Mixed(mixed) => {
                    for (code, cid) in mixed.codes() {
                        insert(code, cid);
                    }
                }
                Japan1Codes::Identity => {
                    for cid in 1..collection.cid_count() {
                        insert(cid, cid);
                    }
                }
                Japan1Codes::Jis => {
                    for hi in 0x21u16..=0x7E {
                        for lo in 0x21u16..=0x7E {
                            let code = (hi << 8) | lo;
                            if let Some(cid) = codes.cid(code) {
                                insert(code, cid);
                            }
                        }
                    }
                }
            }
            code_to_cid = Some(codes);
        }
    } else if !has_to_unicode
        && let Some(collection) = collection
        && is_identity_cmap(fd)
    {
        if collection.has_table() {
            for cid in 1..collection.cid_count() {
                insert_cid_text(collection, cid, cid, &mut to_unicode, &mut to_unicode_text);
            }
        } else {
            missing_table = Some(collection);
        }
    }

    // A non-embedded Windows font under an Identity CMap: its glyph ids are
    // those of the installed font, whose order the renderer already knows.
    if !has_to_unicode
        && to_unicode_text.is_empty()
        && is_identity_cmap(fd)
        && is_identity_gid_map(doc, cid_dict)
        && !is_embedded(doc, cid_dict)
        && let Some(order) = crate::codec::std_glyph_map::StdOrder::for_name(&base_font)
    {
        for gid in 0..=u16::MAX {
            if let Some(ch) = order.unicode(u32::from(gid)) {
                to_unicode.insert(gid, ch);
                to_unicode_text.insert(gid, ch.to_string());
            }
        }
    }
    let has_to_unicode = !to_unicode.is_empty() || !to_unicode_text.is_empty();

    // When ToUnicode is absent and the encoding is Identity-H/V, fall back to treating
    // the 2-byte character code directly as a Unicode scalar (best-effort).  CIDs of
    // a known CJK collection are never Unicode, so they stay unmapped instead.
    let identity_fallback = !has_to_unicode && is_identity_cmap(fd) && collection.is_none();

    let dw = cid_dict
        .get(b"DW")
        .ok()
        .and_then(|o| width_number(doc, o))
        .unwrap_or(1000);

    let w_runs = cid_dict
        .get(b"W")
        .ok()
        .and_then(|o| resolve_object(doc, o))
        .and_then(|o| o.as_array().ok())
        .map(|a| parse_w_array(doc, a))
        .unwrap_or_default();
    let vertical = encoding_name.is_some_and(|n| n.ends_with(b"-V") || n == b"V");
    // /DW2 is [vy w1y]: vertical origin height, then vertical advance.
    let dw2 = cid_dict
        .get(b"DW2")
        .ok()
        .and_then(|object| resolve_object(doc, object))
        .and_then(|object| object.as_array().ok())
        .filter(|array| array.len() >= 2)
        .and_then(|array| Some((object_number(&array[0])?, object_number(&array[1])?)));
    let vertical_origin = dw2.map_or(880, |(vy, _)| vy.round() as i32);
    let vertical_default = dw2.map_or(-1000, |(_, w1y)| w1y.round() as i32);
    let (ascent, descent) = font_ascent_descent(doc, cid_dict);
    let vertical_runs = cid_dict
        .get(b"W2")
        .ok()
        .and_then(|object| resolve_object(doc, object))
        .and_then(|object| object.as_array().ok())
        .map(|array| parse_w2_array(array))
        .unwrap_or_default();

    Some(FontInfo {
        to_unicode,
        to_unicode_text,
        dw,
        w_runs,
        bytes_per_char: if is_single_byte_cmap(doc, fd) { 1 } else { 2 },
        identity_fallback,
        base_font,
        is_bold,
        is_italic,
        font_family,
        vertical,
        vertical_default,
        vertical_runs,
        vertical_origin,
        ascent,
        descent,
        code_to_cid,
        predefined,
        legacy_cids: encoding_name.and_then(crate::cjk_cid::LegacyCids::from_cmap_name),
        unicode_cids: encoding_name.and_then(crate::cjk_cid::UnicodeCids::from_cmap_name),
        wide_to_unicode,
        embedded_cmap,
        missing_table,
        space_code: Default::default(),
    })
}

/// Whether a font dictionary's descriptor carries a font program.
fn is_embedded(doc: &lopdf::Document, font: &Dictionary) -> bool {
    font.get(b"FontDescriptor")
        .ok()
        .and_then(|o| resolve_dict(doc, o))
        .is_some_and(|d| d.has(b"FontFile") || d.has(b"FontFile2") || d.has(b"FontFile3"))
}

/// Whether a CIDFont's `/CIDToGIDMap` is absent or `/Identity`.
fn is_identity_gid_map(doc: &lopdf::Document, cid_dict: &Dictionary) -> bool {
    match cid_dict
        .get(b"CIDToGIDMap")
        .ok()
        .and_then(|o| resolve_object(doc, o))
    {
        None => true,
        Some(o) => o.as_name().is_ok_and(|n| n == b"Identity"),
    }
}

/// An embedded `/Encoding` CMap whose codes are not all the same length
/// (UTF-8 and the like), which a fixed two-byte reading would garble.
fn variable_length_cmap(doc: &lopdf::Document, fd: &Dictionary) -> Option<CMap> {
    let stream = resolve_object(doc, fd.get(b"Encoding").ok()?)?
        .as_stream()
        .ok()?;
    let data = if stream.dict.has(b"Filter") {
        crate::limits::decompressed(stream).ok()?
    } else {
        stream.content.clone()
    };
    let cmap = CMap::parse(&data);
    cmap.has_mixed_lengths().then_some(cmap)
}

/// A TrueType font that is not embedded and is named in GBK bytes (宋体,
/// 仿宋_GB2312, …): Chinese producers write its strings in GBK.
fn is_gbk_named(doc: &lopdf::Document, fd: &Dictionary) -> bool {
    if fd.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"TrueType")
        || is_embedded(doc, fd)
    {
        return false;
    }
    let Ok(name) = fd.get(b"BaseFont").and_then(Object::as_name) else {
        return false;
    };
    !name.is_ascii()
        && std::str::from_utf8(name).is_err()
        && encoding_rs::GBK
            .decode_without_bom_handling_and_without_replacement(name)
            .is_some_and(|n| n.contains(['宋', '黑', '楷', '仿', '隶']))
}

/// Ascent used for character boxes when a font has no usable descriptor.
pub(crate) const DEFAULT_ASCENT: f32 = 0.8;

/// Descent used for character boxes when a font has no usable descriptor.
pub(crate) const DEFAULT_DESCENT: f32 = -0.2;

/// `/Ascent` and `/Descent` of a font's `/FontDescriptor`, in em, falling
/// back to [`DEFAULT_ASCENT`] / [`DEFAULT_DESCENT`] when missing or implausible.
pub(super) fn font_ascent_descent(doc: &lopdf::Document, font: &Dictionary) -> (f32, f32) {
    let desc = font
        .get(b"FontDescriptor")
        .ok()
        .and_then(|o| resolve_object(doc, o))
        .and_then(|o| o.as_dict().ok());
    let get = |key: &[u8]| {
        desc.and_then(|d| d.get(key).ok())
            .and_then(|o| resolve_object(doc, o))
            .and_then(object_number)
            .map(|v| v / 1000.0)
    };
    match (get(b"Ascent"), get(b"Descent")) {
        (Some(a), Some(d))
            if a.is_finite()
                && d.is_finite()
                && a > 0.2
                && a <= 2.0
                && (-1.0..=0.0).contains(&d) =>
        {
            (a, d)
        }
        _ => (DEFAULT_ASCENT, DEFAULT_DESCENT),
    }
}

/// `/CIDSystemInfo /Ordering` of a descendant CIDFont.
pub(super) fn cid_ordering(doc: &lopdf::Document, cid_dict: &Dictionary) -> Option<String> {
    let info = resolve_object(doc, cid_dict.get(b"CIDSystemInfo").ok()?)?;
    let ordering = resolve_object(doc, info.as_dict().ok()?.get(b"Ordering").ok()?)?;
    match ordering {
        Object::String(bytes, _) => Some(String::from_utf8_lossy(bytes).into_owned()),
        Object::Name(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        _ => None,
    }
}

pub(super) fn insert_cid_text(
    collection: crate::cjk_cid::Collection,
    code: u16,
    cid: u16,
    to_unicode: &mut BTreeMap<u16, char>,
    to_unicode_text: &mut BTreeMap<u16, String>,
) {
    if let Some(ch) = collection.cid_to_char(cid) {
        to_unicode.insert(code, ch);
        to_unicode_text.insert(code, ch.to_string());
    } else if let Some(text) = collection.cid_to_sequence(cid) {
        to_unicode_text.insert(code, text.to_owned());
    }
}

/// Resolves the indirect-object form accepted for PDF dictionary values while
/// preserving direct values. Several producers serialize Type0 font arrays as
/// an indirect object even though direct arrays are also valid.
pub(super) fn resolve_object<'a>(
    doc: &'a lopdf::Document,
    object: &'a Object,
) -> Option<&'a Object> {
    match object {
        Object::Reference(id) => doc.get_object(*id).ok(),
        _ => Some(object),
    }
}

/// Returns true when the Type0 font's `/Encoding` is an embedded CMap whose
/// codespace ranges are all one byte long (some producers write
/// `/OneByteIdentityH`), so strings must be read a byte at a time.
fn is_single_byte_cmap(doc: &lopdf::Document, fd: &Dictionary) -> bool {
    let Some(stream) = fd
        .get(b"Encoding")
        .ok()
        .and_then(|o| resolve_object(doc, o))
        .and_then(|o| o.as_stream().ok())
    else {
        return false;
    };
    let mut stream = stream.clone();
    // A stream without a filter cannot be decompressed; keep its content.
    let _ = crate::limits::decompress(&mut stream);
    let text = String::from_utf8_lossy(&stream.content);
    let mut ranges = text.split("begincodespacerange").skip(1).peekable();
    ranges.peek().is_some()
        && ranges.all(|section| {
            let section = section.split("endcodespacerange").next().unwrap_or("");
            let mut codes = section.split('<').skip(1).peekable();
            codes.peek().is_some()
                && codes.all(|code| code.split('>').next().is_some_and(|c| c.trim().len() == 2))
        })
}

/// Returns true when the Type0 font's /Encoding is Identity-H or Identity-V (character code =
/// CID directly). No /Encoding entry is also treated as Identity-H per common practice.
pub(super) fn is_identity_cmap(fd: &Dictionary) -> bool {
    match fd.get(b"Encoding").ok() {
        Some(Object::Name(n)) => matches!(n.as_slice(), b"Identity-H" | b"Identity-V"),
        None => true,
        _ => false,
    }
}

pub(super) fn collect_simple_font(
    fd: &Dictionary,
    doc: &lopdf::Document,
    base_font: String,
    is_bold: bool,
    is_italic: bool,
    font_family: String,
) -> FontInfo {
    let cmap = to_unicode_cmap(fd, doc);
    let cmap = cmap.as_deref();
    let to_unicode = if let Some(map) = cmap.and_then(|c| non_empty(parse_normalized_cmap(c))) {
        map
    } else {
        build_encoding_map(fd, doc)
    };
    // Without ToUnicode text the lookups fall back to `to_unicode`, so no
    // string per character is built.
    let to_unicode_text = cmap
        .and_then(|c| non_empty(parse_normalized_cmap_text(c)))
        .unwrap_or_else(|| ligature_texts(fd, doc));

    let (mut w_runs, dw) = collect_simple_font_widths(fd, doc);
    if let Some(widths) = standard_font_widths(fd, doc) {
        w_runs = merge_standard_widths(w_runs, &widths, dw);
    }
    let (ascent, descent) = font_ascent_descent(doc, fd);
    FontInfo {
        to_unicode,
        to_unicode_text,
        dw,
        w_runs,
        bytes_per_char: 1,
        identity_fallback: false,
        predefined: (cmap.is_none() && is_gbk_named(doc, fd))
            .then(|| crate::cjk_cid::PredefinedCodes::from_cmap_name(b"GBK-EUC-H"))
            .flatten(),
        embedded_cmap: None,
        missing_table: None,
        legacy_cids: None,
        unicode_cids: None,
        wide_to_unicode: BTreeMap::new(),
        base_font,
        is_bold,
        is_italic,
        font_family,
        vertical: false,
        vertical_default: -1000,
        vertical_runs: Vec::new(),
        vertical_origin: 880,
        ascent,
        descent,
        code_to_cid: None,
        space_code: Default::default(),
    }
}

/// The `/ToUnicode` CMap of a font, decompressed and re-flowed for the
/// parsers.
fn to_unicode_cmap(fd: &Dictionary, doc: &lopdf::Document) -> Option<String> {
    let id = fd.get(b"ToUnicode").ok()?.as_reference().ok()?;
    let stream = doc.get_object(id).ok()?.as_stream().ok()?;
    let decompressed;
    let cmap_bytes = if stream.dict.get(b"Filter").is_ok() {
        decompressed = crate::limits::decompressed(stream).ok()?;
        &decompressed
    } else {
        &stream.content
    };
    // Some writers put the font's name, in a legacy encoding, into the CMap's
    // name. The mappings are ASCII, so such bytes must not cost the whole map.
    Some(normalize_cmap_lines(&String::from_utf8_lossy(cmap_bytes)))
}

fn non_empty<K, V>(map: BTreeMap<K, V>) -> Option<BTreeMap<K, V>> {
    (!map.is_empty()).then_some(map)
}

pub(super) fn collect_simple_font_widths(
    fd: &Dictionary,
    doc: &lopdf::Document,
) -> (Vec<WidthRun>, u32) {
    // Type3 widths are in the glyph space of /FontMatrix, and a code without
    // one does not advance.
    let type3 = fd.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type3");
    let scale = type3
        .then(|| {
            let matrix = fd.get(b"FontMatrix").ok()?;
            let matrix = resolve_object(doc, matrix)?.as_array().ok()?;
            object_number(matrix.first()?).map(|a| a.abs() * 1000.0)
        })
        .flatten()
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(1.0);
    let dw = if type3 {
        0
    } else {
        missing_width_from_descriptor(fd, doc)
    };

    // Both entries may be indirect, and widths may be reals; a width that is
    // not a number keeps its slot so later codes stay aligned.
    let first_char = match fd
        .get(b"FirstChar")
        .ok()
        .and_then(|o| resolve_object(doc, o))
        .and_then(object_number)
    {
        Some(n) if n >= 0.0 => n as u16,
        _ => return (vec![], dw),
    };
    let widths_arr = match fd.get(b"Widths").ok().and_then(|o| resolve_object(doc, o)) {
        Some(Object::Array(a)) => a,
        _ => return (vec![], dw),
    };
    let widths: Vec<u32> = widths_arr
        .iter()
        .map(|o| {
            resolve_object(doc, o)
                .and_then(object_number)
                .map_or(dw, |w| (w.max(0.0) * scale).round() as u32)
        })
        .collect();
    if widths.is_empty() {
        return (vec![], dw);
    }
    (
        vec![WidthRun {
            start_gid: first_char,
            widths,
        }],
        dw,
    )
}

/// AFM advances of a non-embedded standard 14 font (or a common alias such
/// as Arial), per code, through the font's encoding. `None` when the font
/// is embedded or is not one of them.
pub(super) fn standard_font_widths(
    fd: &Dictionary,
    doc: &lopdf::Document,
) -> Option<[Option<u32>; 256]> {
    if !matches!(
        fd.get(b"Subtype").ok(),
        Some(Object::Name(n)) if matches!(n.as_slice(), b"Type1" | b"MMType1" | b"TrueType")
    ) {
        return None;
    }
    let base_font = match fd
        .get(b"BaseFont")
        .ok()
        .and_then(|o| resolve_object(doc, o))
    {
        Some(Object::Name(n)) => std::str::from_utf8(n).ok()?,
        _ => return None,
    };
    let std = crate::std_metrics::StdFont::from_base_font(base_font)?;
    let descriptor = fd
        .get(b"FontDescriptor")
        .ok()
        .and_then(|o| resolve_dict(doc, o));
    if descriptor.is_some_and(|d| d.has(b"FontFile") || d.has(b"FontFile2") || d.has(b"FontFile3"))
    {
        return None;
    }
    let encoding = fd
        .get(b"Encoding")
        .ok()
        .and_then(|o| resolve_object(doc, o));
    let enc_dict = encoding.and_then(|o| o.as_dict().ok());
    let has_base_encoding = match encoding {
        Some(Object::Name(_)) => true,
        Some(Object::Dictionary(d)) => d.has(b"BaseEncoding"),
        _ => false,
    };
    let mut names: Vec<Option<&[u8]>> = vec![None; 256];
    if let Some(Ok(Object::Array(diffs))) = enc_dict.map(|d| d.get(b"Differences")) {
        let mut code = 0usize;
        for obj in diffs {
            match obj {
                Object::Integer(n) => code = (*n).clamp(0, 256) as usize,
                Object::Name(n) => {
                    if let Some(slot) = names.get_mut(code) {
                        *slot = Some(n.as_slice());
                    }
                    code += 1;
                }
                _ => {}
            }
        }
    }
    let chars = build_encoding_map(fd, doc);
    let mut out = [None; 256];
    for (code, slot) in out.iter_mut().enumerate() {
        *slot = std
            .width_for_code(
                code as u8,
                names[code],
                chars.get(&(code as u16)).copied(),
                has_base_encoding,
            )
            .map(u32::from);
    }
    Some(out)
}

/// One width run over all 256 codes: `/Widths` where it gives a width,
/// the standard font's AFM advance elsewhere, the default width last.
pub(super) fn merge_standard_widths(
    runs: Vec<WidthRun>,
    std: &[Option<u32>; 256],
    dw: u32,
) -> Vec<WidthRun> {
    let widths = (0..256u16)
        .map(|code| {
            runs.iter()
                .find_map(|r| {
                    let idx = usize::from(code.checked_sub(r.start_gid)?);
                    r.widths.get(idx).copied()
                })
                .or(std[usize::from(code)])
                .unwrap_or(dw)
        })
        .collect();
    vec![WidthRun {
        start_gid: 0,
        widths,
    }]
}

pub(super) fn missing_width_from_descriptor(fd: &Dictionary, doc: &lopdf::Document) -> u32 {
    let desc = fd
        .get(b"FontDescriptor")
        .ok()
        .and_then(|o| resolve_dict(doc, o));
    desc.and_then(|d| d.get(b"MissingWidth").ok())
        .and_then(|o| width_number(doc, o))
        .unwrap_or(1000)
}

pub(super) fn parse_w_array(doc: &lopdf::Document, arr: &[Object]) -> Vec<WidthRun> {
    // Entries are `c [w1 w2 ...]` or `c_first c_last w`; numbers may be reals
    // and the inner arrays may be indirect.
    let num = |o: &Object| resolve_object(doc, o).and_then(object_number);
    let mut runs = Vec::new();
    let mut i = 0;
    // Bounds the total expanded from all ranges.
    let mut budget = crate::limits::MAX_EXPANDED_ENTRIES;
    while i + 1 < arr.len() && budget > 0 {
        let Some(start) = num(&arr[i]) else {
            i += 1;
            continue;
        };
        let start_gid = start as u16;
        match resolve_object(doc, &arr[i + 1]) {
            Some(Object::Array(widths_arr)) => {
                let widths = widths_arr
                    .iter()
                    .take(budget)
                    .map(|o| width_number(doc, o).unwrap_or(0))
                    .collect::<Vec<_>>();
                budget -= widths.len();
                runs.push(WidthRun { start_gid, widths });
                i += 2;
            }
            Some(Object::Integer(_) | Object::Real(_)) => {
                let (Some(end), Some(w)) = (num(&arr[i + 1]), arr.get(i + 2).and_then(num)) else {
                    break;
                };
                let count = range_len(start_gid, end as usize).min(budget);
                budget -= count;
                runs.push(WidthRun {
                    start_gid,
                    widths: vec![w.max(0.0).round() as u32; count],
                });
                i += 3;
            }
            _ => i += 1,
        }
    }
    runs
}

/// Number of CIDs in `start..=end`; CIDs are 16-bit.
fn range_len(start: u16, end: usize) -> usize {
    end.min(u16::MAX as usize).saturating_sub(start as usize) + 1
}

/// Parse the vertical CID metrics in `/W2`. Each array entry is a triple
/// `(w1y, v1x, v1y)`; only the vertical displacement is needed for extraction.
pub(super) fn parse_w2_array(arr: &[Object]) -> Vec<VerticalWidthRun> {
    let mut runs = Vec::new();
    let mut i = 0;
    let mut budget = crate::limits::MAX_EXPANDED_ENTRIES;
    while i < arr.len() && budget > 0 {
        let Ok(start) = arr[i].as_i64() else {
            i += 1;
            continue;
        };
        let start_gid = start as u16;
        i += 1;
        if i >= arr.len() {
            break;
        }
        match &arr[i] {
            Object::Array(values) => {
                let widths = values
                    .chunks(3)
                    .filter_map(|triple| triple.first().and_then(|value| value.as_i64().ok()))
                    .map(|value| value as i32)
                    .take(budget)
                    .collect::<Vec<_>>();
                budget -= widths.len();
                runs.push(VerticalWidthRun { start_gid, widths });
                i += 1;
            }
            Object::Integer(_) | Object::Real(_) => {
                let Ok(end) = arr[i].as_i64() else {
                    i += 1;
                    continue;
                };
                i += 1;
                if i + 2 >= arr.len() {
                    break;
                }
                let Some(w1y) = arr[i].as_i64().ok() else {
                    i += 1;
                    continue;
                };
                i += 3;
                let count = range_len(start_gid, end.max(0) as usize).min(budget);
                budget -= count;
                runs.push(VerticalWidthRun {
                    start_gid,
                    widths: vec![w1y as i32; count],
                });
            }
            _ => i += 1,
        }
    }
    runs
}

/// Adds the [`FontInfo`] of every supported font in `font_dict` to `fonts`.
fn insert_font_infos(
    doc: &lopdf::Document,
    font_dict: &Dictionary,
    fonts: &mut FontMap,
    cache: &mut FontCache,
) {
    for (name, font_ref) in font_dict.iter() {
        let id = font_ref.as_reference().ok();
        if let Some(font) = id.and_then(|id| cache.get(&id)) {
            fonts.insert(name.clone(), font.clone());
            continue;
        }
        // Font dictionaries are usually indirect, but may be written inline.
        let Some(fd) = resolve_dict(doc, font_ref) else {
            continue;
        };

        let subtype = fd.get(b"Subtype").ok().and_then(|o| {
            if let Object::Name(n) = o {
                Some(n.as_slice())
            } else {
                None
            }
        });

        let raw_base_font = fd
            .get(b"BaseFont")
            .ok()
            .and_then(|o| match o {
                Object::Name(n) => std::str::from_utf8(n).ok().map(|s| s.to_string()),
                _ => None,
            })
            .unwrap_or_default();
        let (base_font, is_bold, is_italic, font_family) = parse_font_attributes(&raw_base_font);

        let font_info = match subtype {
            Some(b"Type0") => {
                match collect_type0_font(fd, doc, base_font, is_bold, is_italic, font_family) {
                    Some(fi) => fi,
                    None => continue,
                }
            }
            Some(b"Type1") | Some(b"MMType1") | Some(b"TrueType") | Some(b"Type3") => {
                collect_simple_font(fd, doc, base_font, is_bold, is_italic, font_family)
            }
            _ => continue,
        };

        let font_info = Rc::new(font_info);
        if let Some(id) = id {
            cache.insert(id, font_info.clone());
        }
        fonts.insert(name.clone(), font_info);
    }
}

#[cfg(test)]
mod to_unicode_tests {
    use super::*;
    use crate::extract::cmap::parse_to_unicode_cmap;

    #[test]
    fn a_legacy_encoded_cmap_name_keeps_the_mappings() {
        let mut doc = lopdf::Document::new();
        let mut cmap =
            b"/CMapName /\x82l\x82r def\n1 beginbfchar\n<4764> <30d6>\nendbfchar\n".to_vec();
        cmap.push(b'\n');
        let id = doc.add_object(lopdf::Stream::new(Dictionary::new(), cmap));
        let mut font = Dictionary::new();
        font.set("ToUnicode", Object::Reference(id));
        let text = to_unicode_cmap(&font, &doc).unwrap();
        assert_eq!(
            parse_to_unicode_cmap(text.as_bytes()).get(&0x4764),
            Some(&'ブ')
        );
    }
}
