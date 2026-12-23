//! Font loading for rendering: embedded TrueType/OpenType (glyf and CFF),
//! bare CFF (Type1C / CIDFontType0C), Type1, Type3, and substitution of
//! non-embedded fonts with caller-supplied fallback fonts.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use lopdf::{Dictionary, Object};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, Engine, HintingInstance, OutlinePen, Target};
use skrifa::raw::TableProvider;
use skrifa::raw::ps::Sid;
use skrifa::raw::ps::cff::CffFontRef;
use skrifa::raw::ps::type1::Type1Font;
use skrifa::{FontRef, GlyphId, MetadataProvider};
use tiny_skia::{Path, PathBuilder, Transform};

use super::cmap::CMap;
use super::obj::{Res, num, num_array};
use super::{FallbackFamily, FontFallbacks};

/// Largest CID / code range expanded from a `/W` or `/W2` entry.
const MAX_WIDTH_RANGE: i64 = 0x1_0000;

/// A font program able to draw glyph outlines.
pub(crate) enum Program {
    Sfnt { data: Arc<[u8]>, index: u32 },
    Cff { data: Arc<[u8]> },
    Type1(Box<Type1Font>),
}

impl Program {
    /// Units per em of the outlines this program draws.
    fn upem(&self) -> f32 {
        match self {
            Program::Sfnt { data, index } => FontRef::from_index(data, *index)
                .ok()
                .and_then(|f| f.head().ok().map(|h| h.units_per_em() as f32))
                .filter(|u| *u > 0.0)
                .unwrap_or(1000.0),
            Program::Cff { data } => CffFontRef::new(data, 0, None)
                .map(|c| c.upem() as f32)
                .unwrap_or(1000.0),
            Program::Type1(t) => t.upem() as f32,
        }
    }

    fn draw(&self, gid: u32, pen: &mut Pen, hinter: Option<&HintingInstance>) -> bool {
        match self {
            Program::Sfnt { data, index } => {
                let Ok(font) = FontRef::from_index(data, *index) else {
                    return false;
                };
                let Some(glyph) = font.outline_glyphs().get(GlyphId::new(gid)) else {
                    return false;
                };
                if let Some(hinter) = hinter {
                    if glyph.draw(DrawSettings::hinted(hinter, true), pen).is_ok() {
                        return true;
                    }
                    pen.0 = PathBuilder::new();
                }
                glyph
                    .draw(
                        DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
                        pen,
                    )
                    .is_ok()
            }
            Program::Cff { data } => {
                let Ok(cff) = CffFontRef::new(data, 0, None) else {
                    return false;
                };
                let gid = GlyphId::new(gid);
                let Some(sub) = cff
                    .subfont_index(gid)
                    .and_then(|i| cff.subfont(i, &[]).ok())
                else {
                    return false;
                };
                cff.draw(&sub, gid, &[], None, pen).is_ok()
            }
            Program::Type1(t) => t.draw(GlyphId::new(gid), None, pen).is_ok(),
        }
    }

    fn bytecode_hinter(&self, name: &str) -> Option<HintingInstance> {
        let Program::Sfnt { data, index } = self else {
            return None;
        };
        let font = FontRef::from_index(data, *index).ok()?;
        let outlines = font.outline_glyphs();
        if font.glyf().is_err() {
            return None;
        }
        let needs_bytecode = |name: &str| {
            let name = name.to_ascii_lowercase();
            [
                "mingliu",
                "mingli43",
                "mingmedium",
                "ming(for iso10646)",
                "dfkai",
                "dfming",
                "dfhei",
                "dfgirl",
                "dfgothic-eb",
                "dfgyosho",
                "dfhsgothic",
                "dfhsmincho",
                "huatiankaiti",
                "huatiansongti",
                "cpop",
            ]
            .iter()
            .any(|family| name.contains(family))
        };
        if !needs_bytecode(name)
            && !font
                .localized_strings(skrifa::string::StringId::FAMILY_NAME)
                .any(|record| needs_bytecode(&record.to_string()))
        {
            return None;
        }
        // Some TrueType composites rely on instructions for their component offsets.
        // Use one pixel per font unit so the path is still in glyph space and can
        // be cached independently of page scale. The PDF supplies the advances.
        HintingInstance::new(
            &outlines,
            Size::new(self.upem()),
            LocationRef::default(),
            skrifa::outline::HintingOptions {
                engine: Engine::Interpreter,
                target: Target::Mono,
            },
        )
        .ok()
    }

    /// Advance width in em units, when the program knows it.
    fn advance(&self, gid: u32) -> Option<f32> {
        match self {
            Program::Sfnt { data, index } => {
                let font = FontRef::from_index(data, *index).ok()?;
                let upem = self.upem();
                font.glyph_metrics(Size::unscaled(), LocationRef::default())
                    .advance_width(GlyphId::new(gid))
                    .map(|w| w / upem)
            }
            Program::Type1(t) => t
                .advance(GlyphId::new(gid), None)
                .ok()
                .flatten()
                .map(|w| w / t.upem() as f32),
            Program::Cff { data } => {
                let cff = CffFontRef::new(data, 0, None).ok()?;
                let gid = GlyphId::new(gid);
                let sub = cff.subfont(cff.subfont_index(gid)?, &[]).ok()?;
                let upem = cff.upem() as f32;
                cff.advance(&sub, gid, &[], None)
                    .ok()
                    .flatten()
                    .map(|w| w / upem)
            }
        }
    }

    /// Glyph name → glyph id table (Type1 and CFF programs).
    fn name_map(&self) -> HashMap<String, u32> {
        let mut map = HashMap::new();
        match self {
            Program::Type1(t) => {
                for (gid, name) in t.glyph_names() {
                    map.insert(name.to_owned(), gid.to_u32());
                }
            }
            Program::Cff { data } => {
                if let Ok(cff) = CffFontRef::new(data, 0, None)
                    && !cff.is_cid()
                    && let Some(cs) = cff.charset()
                {
                    for (gid, sid) in cs.iter() {
                        if let Some(name) =
                            cff.string(sid).and_then(|s| std::str::from_utf8(s).ok())
                        {
                            map.insert(name.to_owned(), gid.to_u32());
                        }
                    }
                }
            }
            Program::Sfnt { data, index } => {
                if let Ok(font) = FontRef::from_index(data, *index) {
                    for (gid, name) in font.glyph_names().iter() {
                        if !name.is_synthesized() {
                            map.insert(name.as_str().to_owned(), gid.to_u32());
                        }
                    }
                }
            }
        }
        map
    }

    /// Number of glyphs (sfnt only; otherwise unbounded).
    fn glyph_count(&self) -> u32 {
        match self {
            Program::Sfnt { data, index } => FontRef::from_index(data, *index)
                .ok()
                .and_then(|f| f.maxp().ok())
                .map_or(u32::MAX, |m| u32::from(m.num_glyphs())),
            _ => u32::MAX,
        }
    }

    /// The program's own code → glyph mapping (Type1 / CFF built-in
    /// encodings).
    fn builtin_code(&self, code: u8) -> Option<u32> {
        match self {
            Program::Type1(t) => t.encoding()?.map(code).map(|g| g.to_u32()),
            Program::Cff { data } => CffFontRef::new(data, 0, None)
                .ok()?
                .encoding()?
                .map(code)
                .map(|g| g.to_u32()),
            Program::Sfnt { .. } => None,
        }
    }

    /// Map a CID through a CID-keyed CFF charset (identity otherwise).
    fn cid_to_gid(&self, cid: u32) -> u32 {
        match self {
            Program::Cff { data } => CffFontRef::new(data, 0, None)
                .ok()
                .filter(|c| c.is_cid())
                .and_then(|c| c.charset())
                .and_then(|cs| cs.glyph_id(Sid::new(cid.min(u16::MAX as u32) as u16)))
                .map(|g| g.to_u32())
                .unwrap_or(cid),
            Program::Sfnt { data, index } => {
                // OpenType-wrapped CID-keyed CFF.
                let font = FontRef::from_index(data, *index).ok();
                font.and_then(|f| f.table_data(skrifa::Tag::new(b"CFF ")))
                    .and_then(|t| {
                        let c = CffFontRef::new(t.as_bytes(), 0, None).ok()?;
                        if !c.is_cid() {
                            return None;
                        }
                        c.charset()?
                            .glyph_id(Sid::new(cid.min(u16::MAX as u32) as u16))
                            .map(|g| g.to_u32())
                    })
                    .unwrap_or(cid)
            }
            Program::Type1(_) => cid,
        }
    }

    /// Map a Unicode scalar through an sfnt cmap.
    fn unicode_gid(&self, ch: char) -> Option<u32> {
        match self {
            Program::Sfnt { data, index } => {
                let font = FontRef::from_index(data, *index).ok()?;
                font.charmap()
                    .map(ch)
                    .map(|g| g.to_u32())
                    .filter(|g| *g != 0)
            }
            _ => None,
        }
    }

    /// Whether an sfnt program has a usable `cmap` table.
    fn has_cmap(&self) -> bool {
        match self {
            Program::Sfnt { data, index } => FontRef::from_index(data, *index)
                .ok()
                .and_then(|f| f.cmap().ok())
                .is_some_and(|c| !c.encoding_records().is_empty()),
            _ => true,
        }
    }

    /// Look up a raw code in any Unicode sfnt cmap subtable (3,1), (3,10)
    /// or (0,*): fonts that misdeclare their codes as Unicode.
    fn any_cmap(&self, code: u32) -> Option<u32> {
        let Program::Sfnt { data, index } = self else {
            return None;
        };
        let font = FontRef::from_index(data, *index).ok()?;
        let cmap = font.cmap().ok()?;
        cmap.encoding_records().iter().find_map(|rec| {
            let (p, e) = (rec.platform_id() as u16, rec.encoding_id());
            if !(p == 0 || p == 3 && (e == 1 || e == 10)) {
                return None;
            }
            let sub = rec.subtable(cmap.offset_data()).ok()?;
            sub.map_codepoint(code)
                .map(|g| g.to_u32())
                .filter(|g| *g != 0)
        })
    }

    /// Look up a code in a specific sfnt cmap subtable (platform, encoding).
    fn raw_cmap(&self, platform: u16, encoding: u16, code: u32) -> Option<u32> {
        let Program::Sfnt { data, index } = self else {
            return None;
        };
        let font = FontRef::from_index(data, *index).ok()?;
        let cmap = font.cmap().ok()?;
        for rec in cmap.encoding_records() {
            if rec.platform_id() as u16 == platform && rec.encoding_id() == encoding {
                let sub = rec.subtable(cmap.offset_data()).ok()?;
                if let Some(g) = sub.map_codepoint(code)
                    && g.to_u32() != 0
                {
                    return Some(g.to_u32());
                }
            }
        }
        None
    }
}

/// Collects outline commands into a tiny-skia path.
pub(crate) struct Pen(pub(crate) PathBuilder);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

pub(crate) enum FontKind {
    Simple {
        gids: Vec<Option<u32>>,
        widths: Vec<f32>,
    },
    Type0 {
        cmap: Box<CMap>,
        cid_to_gid: Option<Vec<u8>>,
        default_width: f32,
        widths: HashMap<u32, f32>,
        /// Default vertical metrics `(vy, w1y)` in 1/1000 em.
        dw2: (f32, f32),
        /// Per-CID `(w1y, vx, vy)`.
        w2: HashMap<u32, (f32, f32, f32)>,
        /// Fallback fonts are reached through Unicode, not CIDs.
        via_unicode: bool,
        /// Codes are Unicode (a predefined `Uni…` CMap) in this form.
        unicode: Option<crate::cjk_cid::UnicodeForm>,
        /// Codes are glyph ids of a well-known Windows font whose glyph
        /// order is known (read when ToUnicode gives nothing).
        std_order: Option<StdOrder>,
        /// Codes of a non-embedded Adobe-Japan1 font, read through the
        /// collection's CID → Unicode table when ToUnicode gives nothing.
        japan1: Option<crate::cjk_cid::Japan1Codes>,
        /// Codes of a non-embedded Chinese or Korean font under a legacy
        /// predefined CMap, read as text in that encoding.
        legacy: Option<crate::cjk_cid::LegacyCodes>,
        /// Code → CID mapping of a legacy Chinese / Korean predefined CMap
        /// (`GBK-EUC-H`, `ETen-B5-H`, …), embedded font or not.
        legacy_cids: Option<crate::cjk_cid::LegacyCids>,
        /// CIDs of a non-embedded Adobe-GB1 / CNS1 / Korea1 font under
        /// `Identity-H/V`, read through the collection's CID → Unicode table.
        collection: Option<crate::cjk_cid::Collection>,
    },
    Type3 {
        names: Vec<Option<Vec<u8>>>,
        widths: Vec<f32>,
    },
}

/// One decoded character of a text string.
pub(crate) struct Glyph {
    pub(crate) gid: Option<u32>,
    /// Type3 glyph procedure name.
    pub(crate) proc_name: Option<Vec<u8>>,
    /// Horizontal advance in text space units per unit font size.
    pub(crate) width: f32,
    /// Single-byte code 32 (word spacing applies).
    pub(crate) is_space: bool,
    /// Vertical writing metrics `(w1y, vx, vy)` in text space units.
    pub(crate) vertical: Option<(f32, f32, f32)>,
}

pub(crate) struct LoadedFont {
    pub(crate) kind: FontKind,
    program: Option<Program>,
    hinter: Option<HintingInstance>,
    /// Glyph space → text space.
    pub(crate) font_matrix: Transform,
    pub(crate) to_unicode: Option<CMap>,
    paths: Mutex<HashMap<u32, Option<Arc<Path>>>>,
    /// Set when no usable program was found (nothing is drawn).
    pub(crate) missing: bool,
    pub(crate) substituted: bool,
    /// Draw a fallback font emboldened (the PDF asked for a bold face).
    pub(crate) synthetic_bold: bool,
    /// Unicode → glyph for a Type1 substitute of a Type0 font.
    uni_map: HashMap<char, u32>,
}

impl LoadedFont {
    /// Rough memory held by this font for cache accounting. Fallback
    /// programs are shared with [`FontFallbacks`] and not counted.
    pub(crate) fn program_len(&self) -> usize {
        let program = match &self.program {
            _ if self.substituted => 0,
            Some(Program::Sfnt { data, .. }) | Some(Program::Cff { data }) => data.len(),
            Some(Program::Type1(_)) => 64 << 10,
            None => 0,
        };
        program + 4096
    }
}

/// `(bold, italic)` requested by a font's name and descriptor flags.
fn style_of(name: &str, flags: i64) -> (bool, bool) {
    let lower = name.to_ascii_lowercase();
    let bold = flags & (1 << 18) != 0
        || ["bold", "black", "heavy", "semibold", "demi", ",bold"]
            .iter()
            .any(|k| lower.contains(k));
    let italic = flags & (1 << 6) != 0 || lower.contains("italic") || lower.contains("oblique");
    (bold, italic)
}

fn flags_of(res: &Res, descriptor: Option<&Dictionary>) -> i64 {
    descriptor
        .and_then(|d| d.get(b"Flags").ok())
        .and_then(|o| res.int(o))
        .unwrap_or(0)
}

/// Embedded program from a font descriptor.
fn embedded_program(res: &Res, descriptor: Option<&Dictionary>) -> Option<Program> {
    let d = descriptor?;
    // The key names the intended format, but producers mix them up
    // (e.g. bare CFF under /FontFile); viewers sniff the data, so try the
    // named format first and then the others.
    for key in [&b"FontFile2"[..], b"FontFile3", b"FontFile"] {
        let Some(s) = d.get(key).ok().and_then(|o| res.stream(o)) else {
            continue;
        };
        let raw = res.stream_data(s)?;
        let type1 = || {
            Type1Font::new(&raw)
                .ok()
                .map(|t| Program::Type1(Box::new(t)))
        };
        if key == b"FontFile"
            && let Some(p) = type1()
        {
            return Some(p);
        }
        // A TrueType too damaged to draw is substituted by name.
        let data: Arc<[u8]> = repair_sfnt(raw.clone())?.into();
        if FontRef::from_index(&data, 0).is_ok() {
            return Some(Program::Sfnt { data, index: 0 });
        }
        let data: Arc<[u8]> = raw.as_slice().into();
        if CffFontRef::new(&data, 0, None).is_ok() {
            return Some(Program::Cff { data });
        }
        return type1();
    }
    None
}

/// A stand-in character for one a substitute font may lack (no-break
/// space and soft hyphen draw as their plain forms).
fn alias(c: char) -> Option<char> {
    match c {
        '\u{a0}' => Some(' '),
        '\u{ad}' => Some('-'),
        _ => None,
    }
}

/// Fix header fields that FreeType (and so Pdfium) tolerates but that
/// would make every glyph lookup wrong: an `indexToLocFormat` other than
/// 0 or 1 is set from the actual `loca` length.
/// Fix an out-of-range `head.indexToLocFormat` from the `loca` length;
/// `None` when the tables are too inconsistent to trust (for example
/// byte-swapped `head`/`maxp`/`loca`), so the font is substituted instead.
fn repair_sfnt(mut data: Vec<u8>) -> Option<Vec<u8>> {
    let table = |data: &[u8], tag: &[u8; 4]| -> Option<(usize, usize)> {
        let n = u16::from_be_bytes([*data.get(4)?, *data.get(5)?]) as usize;
        (0..n).find_map(|i| {
            let rec = data.get(12 + 16 * i..28 + 16 * i)?;
            (&rec[..4] == tag).then(|| {
                let off = u32::from_be_bytes([rec[8], rec[9], rec[10], rec[11]]) as usize;
                let len = u32::from_be_bytes([rec[12], rec[13], rec[14], rec[15]]) as usize;
                (off, len)
            })
        })
    };
    let (Some((head, head_len)), Some((_, loca_len)), Some((maxp, _))) = (
        table(&data, b"head"),
        table(&data, b"loca"),
        table(&data, b"maxp"),
    ) else {
        return Some(data);
    };
    if head_len < 54 || head + 52 > data.len() || maxp + 6 > data.len() {
        return Some(data);
    }
    let format = i16::from_be_bytes([data[head + 50], data[head + 51]]);
    if format == 0 || format == 1 {
        return Some(data);
    }
    let glyphs = u16::from_be_bytes([data[maxp + 4], data[maxp + 5]]) as usize;
    if loca_len < (glyphs + 1) * 2 {
        return None;
    }
    let long = loca_len >= (glyphs + 1) * 4;
    data[head + 50] = 0;
    data[head + 51] = u8::from(long);
    Some(data)
}

fn is_cjk_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "mincho",
        "gothic",
        "ming",
        "song",
        "hei",
        "kaku",
        "maru",
        "batang",
        "gulim",
        "dotum",
        "kozmin",
        "kozgo",
        "heisei",
        "ryumin",
        "hiragino",
        "msmincho",
        "msgothic",
        "yu",
        "meiryo",
        "simsun",
        "simhei",
        "noto sans cjk",
        "notosanscjk",
        "notoserifcjk",
        "sourcehan",
    ]
    .iter()
    .any(|k| lower.contains(k))
        || !name.is_ascii()
}

/// The CJK script of a non-embedded font, which picks its fallback family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CjkScript {
    Japanese,
    Simplified,
    Traditional,
    Korean,
}

/// Script implied by a font name (SimSun, MingLiU, Batang…), if any.
fn script_from_name(name: &str) -> Option<CjkScript> {
    let lower = name.to_ascii_lowercase().replace([' ', '-', '_'], "");
    let any = |keys: &[&str]| keys.iter().any(|k| lower.contains(k));
    if any(&[
        "batang",
        "gulim",
        "dotum",
        "gungsuh",
        "malgun",
        "myeongjo",
        "hygothic",
        "hymyeongjo",
        "nanum",
        "applegothic",
        "applemyungjo",
        "sdgothic",
        "kr",
        "korea",
    ]) {
        Some(CjkScript::Korean)
    } else if lower.starts_with("msung")
        || lower.starts_with("mhei")
        || any(&[
            "mingliu", "pmingliu", "jhenghei", "dfkai", "biaukai", "heititc", "songtitc", "tc",
            "hk", "taiwan", "細明", "宋體", "標楷",
        ])
    {
        Some(CjkScript::Traditional)
    } else if any(&[
        "simsun",
        "simhei",
        "nsimsun",
        "fangsong",
        "simkai",
        "kaiti",
        "yahei",
        "stsong",
        "stheiti",
        "stkaiti",
        "stfangsong",
        "songti",
        "dengxian",
        "宋体",
        "sc",
        "gb",
    ]) {
        Some(CjkScript::Simplified)
    } else if any(&[
        "mincho", "gothic", "ryumin", "kozmin", "kozgo", "heisei", "hiragino", "meiryo", "yugoth",
        "yumin", "jp",
    ]) {
        Some(CjkScript::Japanese)
    } else {
        None
    }
}

/// CJK script of a Type0 font, from its descendant's CIDSystemInfo
/// ordering, then the CMap name, then the font name; `None` when the font
/// is not CJK.
fn cjk_script(
    res: &Res,
    desc: &Dictionary,
    encoding_name: &[u8],
    base_font: &str,
) -> Option<CjkScript> {
    let ordering = desc
        .get(b"CIDSystemInfo")
        .ok()
        .and_then(|o| res.dict(o))
        .and_then(|d| d.get(b"Ordering").ok())
        .and_then(|o| res.resolve(o))
        .and_then(|o| o.as_str().ok())
        .unwrap_or(b"");
    match ordering {
        b"Japan1" => return Some(CjkScript::Japanese),
        b"GB1" => return Some(CjkScript::Simplified),
        b"CNS1" => return Some(CjkScript::Traditional),
        b"Korea1" => return Some(CjkScript::Korean),
        _ => {}
    }
    let has = |p: &[u8]| encoding_name.windows(p.len()).any(|w| w == p);
    if has(b"UniGB") || has(b"GBK") || has(b"GB-") || has(b"GBT-") || has(b"GBpc") {
        return Some(CjkScript::Simplified);
    }
    if has(b"UniCNS") || has(b"B5") || has(b"CNS") {
        return Some(CjkScript::Traditional);
    }
    if has(b"UniKS") || has(b"KSC") || has(b"UHC") {
        return Some(CjkScript::Korean);
    }
    if has(b"UniJIS") || has(b"RKSJ") || has(b"EUC-") || matches!(encoding_name, b"H" | b"V") {
        return Some(CjkScript::Japanese);
    }
    if encoding_name.starts_with(b"Uni") || is_cjk_name(base_font) {
        return Some(script_from_name(base_font).unwrap_or(CjkScript::Japanese));
    }
    None
}

/// The fallback family the renderer would reach for first when drawing
/// the font `dict`, or `None` when the font is embedded (or Type3).
///
/// Embedding is judged by the presence of a `FontFile*` stream, without
/// decoding it.
pub(crate) fn needed_fallback(res: &Res, dict: &Dictionary) -> Option<FallbackFamily> {
    let subtype = dict
        .get(b"Subtype")
        .ok()
        .and_then(|o| res.name(o))
        .unwrap_or(b"");
    let has_program = |descriptor: Option<&Dictionary>| {
        descriptor.is_some_and(|d| {
            [&b"FontFile"[..], b"FontFile2", b"FontFile3"]
                .iter()
                .any(|k| d.get(k).ok().and_then(|o| res.stream(o)).is_some())
        })
    };
    let name = base_font_name(res, dict);
    match subtype {
        b"Type3" => None,
        b"Type0" => {
            let encoding_name = dict
                .get(b"Encoding")
                .ok()
                .and_then(|o| res.name(o))
                .unwrap_or(b"");
            let empty = Dictionary::new();
            let desc = dict
                .get(b"DescendantFonts")
                .ok()
                .and_then(|o| res.resolve(o))
                .and_then(|o| o.as_array().ok())
                .and_then(|a| a.first())
                .and_then(|o| res.dict(o))
                .unwrap_or(&empty);
            let descriptor = desc.get(b"FontDescriptor").ok().and_then(|o| res.dict(o));
            if has_program(descriptor) {
                return None;
            }
            let cjk = cjk_script(res, desc, encoding_name, &name);
            fallback_order(&name, flags_of(res, descriptor), cjk)
                .first()
                .copied()
        }
        _ => {
            let descriptor = dict.get(b"FontDescriptor").ok().and_then(|o| res.dict(o));
            if has_program(descriptor) {
                return None;
            }
            fallback_order(&name, flags_of(res, descriptor), None)
                .first()
                .copied()
        }
    }
}

/// Preferred fallback families for a non-embedded font.  `cjk` is the
/// script of a CJK CID font; a simple font with a CJK name is treated as
/// CJK too.
fn fallback_order(base_font: &str, flags: i64, cjk: Option<CjkScript>) -> Vec<FallbackFamily> {
    let lower = base_font.to_ascii_lowercase();
    let script = cjk.or_else(|| {
        is_cjk_name(base_font).then(|| script_from_name(base_font).unwrap_or(CjkScript::Japanese))
    });
    if let Some(script) = script {
        let serif_name = [
            "mincho", "ming", "song", "simsun", "batang", "ryumin", "kozmin", "kai", "gungsuh",
            "myeongjo", "myungjo", "宋", "明",
        ]
        .iter()
        .any(|k| lower.contains(k));
        let sans_name = ["sans", "gothic", "hei", "kozgo", "gulim", "dotum", "黑"]
            .iter()
            .any(|k| lower.contains(k));
        let serif = serif_name || !sans_name && (flags & 2 != 0 || lower.contains("serif"));
        let (own_serif, own_sans) = match script {
            CjkScript::Japanese => (None, None),
            CjkScript::Simplified => (Some(FallbackFamily::SongSC), Some(FallbackFamily::HeiSC)),
            CjkScript::Traditional => (Some(FallbackFamily::MingTC), Some(FallbackFamily::HeiTC)),
            CjkScript::Korean => (
                Some(FallbackFamily::BatangKR),
                Some(FallbackFamily::GothicKR),
            ),
        };
        let order = if serif {
            [
                own_serif,
                own_sans,
                Some(FallbackFamily::Mincho),
                Some(FallbackFamily::Gothic),
            ]
        } else {
            [
                own_sans,
                own_serif,
                Some(FallbackFamily::Gothic),
                Some(FallbackFamily::Mincho),
            ]
        };
        return order.into_iter().flatten().collect();
    }
    let mono = flags & 1 != 0 || lower.contains("courier") || lower.contains("mono");
    let serif = flags & 2 != 0
        || lower.contains("times")
        || lower.contains("serif") && !lower.contains("sans")
        || lower.contains("roman")
        || lower.contains("georgia")
        || lower.contains("garamond");
    let mut order = Vec::with_capacity(3);
    if mono {
        order.push(FallbackFamily::Monospace);
    }
    if serif {
        order.push(FallbackFamily::Serif);
    }
    order.push(FallbackFamily::SansSerif);
    order.push(FallbackFamily::Serif);
    order
}

/// A program for a non-embedded font: a configured fallback of a preferred
/// family, then (with the `standard-fonts` feature, for Latin fonts) the
/// built-in standard 14 substitute, then any configured fallback. The flag
/// is true when the program already has the requested bold / italic face.
fn substitute_program(
    fallbacks: &FontFallbacks,
    base_font: &str,
    flags: i64,
    cjk: Option<CjkScript>,
) -> Option<(Program, bool)> {
    let order = fallback_order(base_font, flags, cjk);
    if let Some(p) = sfnt_fallback(fallbacks, order.iter()) {
        return Some((p, false));
    }
    #[cfg(feature = "standard-fonts")]
    if cjk.is_none() && !is_cjk_name(base_font) {
        let (bold, italic) = style_of(base_font, flags);
        if let Some(p) = super::std_fonts::program(base_font, flags, bold, italic) {
            return Some((p, true));
        }
    }
    sfnt_fallback(fallbacks, FallbackFamily::ALL.iter()).map(|p| (p, false))
}

fn sfnt_fallback<'f>(
    fallbacks: &FontFallbacks,
    mut families: impl Iterator<Item = &'f FallbackFamily>,
) -> Option<Program> {
    families
        .find_map(|f| fallbacks.get(*f))
        .and_then(|(data, index)| {
            FontRef::from_index(&data, index)
                .is_ok()
                .then_some(Program::Sfnt { data, index })
        })
}

fn base_table(name: &[u8]) -> Option<&'static [Option<char>; 256]> {
    match name {
        b"WinAnsiEncoding" => Some(&crate::extract::WIN_ANSI_ENCODING),
        b"MacRomanEncoding" => Some(&crate::extract::MAC_ROMAN_ENCODING),
        b"StandardEncoding" => Some(&crate::extract::STANDARD_ENCODING),
        _ => None,
    }
}

/// `(base table, per-code names from /Differences)` of a simple font.
type BaseTable = &'static [Option<char>; 256];

fn simple_encoding(res: &Res, dict: &Dictionary) -> (Option<BaseTable>, Vec<Option<Vec<u8>>>) {
    let mut names = vec![None; 256];
    let mut base = None;
    match dict.get(b"Encoding").ok().and_then(|o| res.resolve(o)) {
        Some(Object::Name(n)) => base = base_table(n),
        Some(Object::Dictionary(enc)) => {
            base = enc
                .get(b"BaseEncoding")
                .ok()
                .and_then(|o| res.name(o))
                .and_then(base_table);
            if let Some(diffs) = enc
                .get(b"Differences")
                .ok()
                .and_then(|o| res.resolve(o))
                .and_then(|o| o.as_array().ok())
            {
                let mut code = 0usize;
                for item in diffs {
                    match res.resolve(item) {
                        Some(Object::Integer(n)) => code = (*n).clamp(0, 255) as usize,
                        Some(Object::Name(name)) => {
                            if code < 256 {
                                names[code] = Some(name.clone());
                            }
                            code += 1;
                        }
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
    (base, names)
}

fn simple_widths(
    res: &Res,
    dict: &Dictionary,
    descriptor: Option<&Dictionary>,
) -> (Vec<Option<f32>>, f32) {
    let mut out = vec![None; 256];
    let first = dict
        .get(b"FirstChar")
        .ok()
        .and_then(|o| res.int(o))
        .unwrap_or(0)
        .clamp(0, 255) as usize;
    if let Some(ws) = dict.get(b"Widths").ok().and_then(|o| num_array(res, o)) {
        for (i, w) in ws.into_iter().enumerate() {
            if let Some(slot) = out.get_mut(first + i) {
                *slot = Some(w);
            }
        }
    }
    let missing = descriptor
        .and_then(|d| d.get(b"MissingWidth").ok())
        .and_then(|o| num(res, o))
        .unwrap_or(0.0);
    (out, missing)
}

/// Parse `/W` (CID → width).
fn cid_widths(res: &Res, obj: Option<&Object>) -> HashMap<u32, f32> {
    let mut map = HashMap::new();
    let Some(arr) = obj
        .and_then(|o| res.resolve(o))
        .and_then(|o| o.as_array().ok())
    else {
        return map;
    };
    let mut i = 0;
    // Bounds the total expanded from all ranges, repeats included.
    let mut budget = crate::limits::MAX_EXPANDED_ENTRIES;
    while i < arr.len() && budget > 0 {
        let Some(start) = res.int(&arr[i]) else {
            i += 1;
            continue;
        };
        // CIDs are far below this; keeps the arithmetic from overflowing.
        let start = start.clamp(0, i64::from(u32::MAX));
        match arr.get(i + 1).and_then(|o| res.resolve(o)) {
            Some(Object::Array(ws)) => {
                for (k, w) in ws
                    .iter()
                    .enumerate()
                    .take(budget.min(MAX_WIDTH_RANGE as usize))
                {
                    if let Some(w) = num(res, w) {
                        map.insert((start + k as i64) as u32, w);
                    }
                }
                budget = budget.saturating_sub(ws.len());
                i += 2;
            }
            Some(_) => {
                let end = arr.get(i + 1).and_then(|o| res.int(o)).unwrap_or(start);
                let w = arr.get(i + 2).and_then(|o| num(res, o)).unwrap_or(0.0);
                let end = end.min(start + MAX_WIDTH_RANGE);
                for c in (start..=end).take(budget) {
                    map.insert(c as u32, w);
                    budget -= 1;
                }
                i += 3;
            }
            None => break,
        }
    }
    map
}

/// Parse `/W2` (CID → (w1y, vx, vy)).
fn cid_vertical(res: &Res, obj: Option<&Object>) -> HashMap<u32, (f32, f32, f32)> {
    let mut map = HashMap::new();
    let Some(arr) = obj
        .and_then(|o| res.resolve(o))
        .and_then(|o| o.as_array().ok())
    else {
        return map;
    };
    let mut i = 0;
    // Bounds the total expanded from all ranges, repeats included.
    let mut budget = crate::limits::MAX_EXPANDED_ENTRIES;
    while i < arr.len() && budget > 0 {
        let Some(start) = res.int(&arr[i]) else {
            i += 1;
            continue;
        };
        // CIDs are far below this; keeps the arithmetic from overflowing.
        let start = start.clamp(0, i64::from(u32::MAX));
        match arr.get(i + 1).and_then(|o| res.resolve(o)) {
            Some(Object::Array(vs)) => {
                for (k, t) in vs
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .enumerate()
                    .take(budget.min(MAX_WIDTH_RANGE as usize))
                {
                    if let (Some(a), Some(b), Some(c)) =
                        (num(res, &t[0]), num(res, &t[1]), num(res, &t[2]))
                    {
                        map.insert((start + k as i64) as u32, (a, b, c));
                    }
                }
                budget = budget.saturating_sub(vs.len() / 3);
                i += 2;
            }
            Some(_) => {
                let end = arr.get(i + 1).and_then(|o| res.int(o)).unwrap_or(start);
                let v: Vec<f32> = (2..5)
                    .filter_map(|k| arr.get(i + k).and_then(|o| num(res, o)))
                    .collect();
                if v.len() == 3 {
                    for c in (start..=end.min(start + MAX_WIDTH_RANGE)).take(budget) {
                        map.insert(c as u32, (v[0], v[1], v[2]));
                        budget -= 1;
                    }
                }
                i += 5;
            }
            None => break,
        }
    }
    map
}

/// Which glyph order table applies to a non-embedded Identity CID TrueType.
#[derive(Clone, Copy)]
pub(crate) enum StdOrder {
    Standard,
    Calibri,
    ArialBlack,
}

impl StdOrder {
    /// The glyph order for a font name, as pdf.js recognises it: the
    /// Windows core fonts share one order for their first few thousand
    /// glyphs.
    fn for_name(name: &str) -> Option<Self> {
        let n: String = name
            .chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, ',' | '-' | '_'))
            .collect::<String>()
            .to_ascii_lowercase();
        if n.starts_with("arialblack") {
            return Some(Self::ArialBlack);
        }
        if n.starts_with("calibri") {
            return Some(Self::Calibri);
        }
        const FAMILIES: [&str; 12] = [
            "arial",
            "helvetica",
            "times",
            "courier",
            "verdana",
            "tahoma",
            "centurygothic",
            "comicsans",
            "gillsans",
            "impact",
            "lucidaconsole",
            "georgia",
        ];
        FAMILIES
            .iter()
            .any(|f| n.starts_with(f))
            .then_some(Self::Standard)
    }

    fn unicode(self, gid: u32) -> Option<char> {
        let gid = u16::try_from(gid).ok()?;
        let find = |t: &[(u16, u16)]| {
            t.binary_search_by_key(&gid, |e| e.0)
                .ok()
                .map(|i| t[i].1 as u32)
        };
        let extra = match self {
            Self::Standard => None,
            Self::Calibri => find(super::std_glyph_map::CALIBRI),
            Self::ArialBlack => find(super::std_glyph_map::ARIAL_BLACK),
        };
        char::from_u32(extra.or_else(|| find(super::std_glyph_map::STANDARD))?)
    }
}

/// `/CIDSystemInfo /Ordering` of a CIDFont.
fn ordering(res: &Res, desc: &Dictionary) -> Option<Vec<u8>> {
    let info = desc.get(b"CIDSystemInfo").ok().and_then(|o| res.dict(o))?;
    match info.get(b"Ordering").ok().and_then(|o| res.resolve(o))? {
        Object::String(s, _) => Some(s.clone()),
        Object::Name(n) => Some(n.clone()),
        _ => None,
    }
}

fn base_font_name(res: &Res, dict: &Dictionary) -> String {
    dict.get(b"BaseFont")
        .ok()
        .and_then(|o| res.name(o))
        .map(|n| {
            let s = String::from_utf8_lossy(n).into_owned();
            // Drop a subset tag ("ABCDEF+Name").
            match s.split_once('+') {
                Some((tag, rest)) if tag.len() == 6 => rest.to_owned(),
                _ => s,
            }
        })
        .unwrap_or_default()
}

impl LoadedFont {
    pub(crate) fn load(res: &Res, dict: &Dictionary, fallbacks: &FontFallbacks) -> LoadedFont {
        let subtype = dict
            .get(b"Subtype")
            .ok()
            .and_then(|o| res.name(o))
            .unwrap_or(b"");
        let to_unicode = dict
            .get(b"ToUnicode")
            .ok()
            .and_then(|o| res.stream(o))
            .and_then(|s| res.stream_data(s))
            .map(|d| CMap::parse(&d))
            .filter(CMap::has_unicode);
        let mut font = match subtype {
            b"Type0" => Self::load_type0(res, dict, fallbacks, to_unicode),
            b"Type3" => Self::load_type3(res, dict, to_unicode),
            _ => Self::load_simple(res, dict, fallbacks, to_unicode),
        };
        if !font.substituted {
            font.hinter = font
                .program
                .as_ref()
                .and_then(|program| program.bytecode_hinter(&base_font_name(res, dict)));
        }
        font
    }

    fn finish(
        kind: FontKind,
        program: Option<Program>,
        to_unicode: Option<CMap>,
        substituted: bool,
    ) -> LoadedFont {
        let upem = program.as_ref().map_or(1000.0, Program::upem);
        LoadedFont {
            kind,
            missing: program.is_none(),
            program,
            font_matrix: Transform::from_scale(1.0 / upem, 1.0 / upem),
            to_unicode,
            hinter: None,
            paths: Mutex::new(HashMap::new()),
            substituted,
            synthetic_bold: false,
            uni_map: HashMap::new(),
        }
    }

    /// Apply synthetic bold / oblique to a substituted font.
    fn styled(mut self, name: &str, flags: i64) -> Self {
        if self.substituted && !self.missing {
            let (bold, italic) = style_of(name, flags);
            self.synthetic_bold = bold;
            if italic {
                // 12° slant.
                self.font_matrix = Transform::from_row(1.0, 0.0, 0.2126, 1.0, 0.0, 0.0)
                    .pre_concat(self.font_matrix);
            }
        }
        self
    }

    fn load_simple(
        res: &Res,
        dict: &Dictionary,
        fallbacks: &FontFallbacks,
        to_unicode: Option<CMap>,
    ) -> LoadedFont {
        let descriptor = dict.get(b"FontDescriptor").ok().and_then(|o| res.dict(o));
        let flags = flags_of(res, descriptor);
        let symbolic = flags & 4 != 0;
        let (base, mut names) = simple_encoding(res, dict);
        let (pdf_widths, missing_width) = simple_widths(res, dict, descriptor);
        let mut program = embedded_program(res, descriptor);
        let substituted = program.is_none();
        let mut styled_face = false;
        if program.is_none() {
            let name = base_font_name(res, dict);
            if let Some((p, styled)) = substitute_program(fallbacks, &name, flags, None) {
                program = Some(p);
                styled_face = styled;
            }
        }
        // A non-embedded Symbol or ZapfDingbats without a base encoding
        // uses that font's built-in encoding; the substitute's own CFF
        // encoding is StandardEncoding, so name the glyphs explicitly.
        if substituted && base.is_none() {
            let lower = base_font_name(res, dict).to_ascii_lowercase();
            let table = if lower.contains("dingbat") {
                Some(&super::builtin_enc::ZAPF_DINGBATS)
            } else if lower == "symbol"
                || lower.starts_with("symbol,")
                || lower.starts_with("symbolmt")
            {
                Some(&super::builtin_enc::SYMBOL)
            } else {
                None
            };
            if let Some(table) = table {
                for (slot, name) in names.iter_mut().zip(table.iter()) {
                    if slot.is_none() && !name.is_empty() {
                        *slot = Some(name.as_bytes().to_vec());
                    }
                }
            }
        }
        // A non-embedded standard 14 font (or an alias such as Arial)
        // without a /Widths entry for a code advances by Adobe's AFM
        // metrics, the same widths text extraction uses.
        let std_widths: Option<Vec<Option<f32>>> = substituted
            .then(|| crate::std_metrics::StdFont::from_base_font(&base_font_name(res, dict)))
            .flatten()
            .map(|std| {
                let base_table = base.unwrap_or(&crate::extract::STANDARD_ENCODING);
                (0..256usize)
                    .map(|code| {
                        let name = names[code].as_deref();
                        let ch = name
                            .and_then(crate::extract::glyph_name_to_char)
                            .or(base_table[code]);
                        std.width_for_code(code as u8, name, ch, base.is_some())
                            .map(f32::from)
                    })
                    .collect()
            });
        let std_width = |code: usize| std_widths.as_ref().and_then(|w| w[code]);
        let Some(prog) = program else {
            return Self::finish(
                FontKind::Simple {
                    gids: vec![None; 256],
                    widths: pdf_widths
                        .iter()
                        .enumerate()
                        .map(|(c, w)| w.or_else(|| std_width(c)).unwrap_or(missing_width) / 1000.0)
                        .collect(),
                },
                None,
                to_unicode,
                true,
            );
        };

        let is_sfnt = matches!(prog, Program::Sfnt { .. });
        let has_cmap = prog.has_cmap();
        let name_map = if !is_sfnt || !substituted || names.iter().any(Option::is_some) {
            prog.name_map()
        } else {
            HashMap::new()
        };
        // Unicode → gid for Type1/CFF programs, from their glyph names.
        // (Also for an embedded sfnt, from its `post` names, for codes its
        // cmap does not reach.)
        let uni_map: HashMap<char, u32> = if is_sfnt && substituted {
            HashMap::new()
        } else {
            name_map
                .iter()
                .filter_map(|(n, &g)| {
                    crate::extract::glyph_name_to_char(n.as_bytes()).map(|c| (c, g))
                })
                .collect()
        };
        let effective_base = base.or(if substituted || (is_sfnt && !symbolic) {
            Some(&crate::extract::STANDARD_ENCODING)
        } else {
            None
        });
        let mut gids = vec![None; 256];
        for code in 0..256usize {
            let name = names[code].as_deref();
            let ch = name
                .and_then(crate::extract::glyph_name_to_char)
                .or_else(|| effective_base.and_then(|t| t[code]))
                .or_else(|| {
                    substituted
                        .then(|| to_unicode.as_ref()?.unicode(code as u32)?.chars().next())
                        .flatten()
                });
            let gid = if is_sfnt {
                let by_symbol = || {
                    prog.raw_cmap(3, 0, code as u32)
                        .or_else(|| prog.raw_cmap(3, 0, 0xF000 + code as u32))
                        .or_else(|| prog.raw_cmap(3, 0, 0xF100 + code as u32))
                        .or_else(|| prog.raw_cmap(3, 0, 0xF200 + code as u32))
                };
                let by_name = || {
                    name.and_then(|n| std::str::from_utf8(n).ok())
                        .and_then(|n| name_map.get(n).copied())
                };
                let by_unicode = || {
                    ch.and_then(|c| {
                        prog.unicode_gid(c)
                            .or_else(|| substituted.then(|| prog.unicode_gid(alias(c)?)).flatten())
                    })
                };
                let by_mac = || prog.raw_cmap(1, 0, code as u32);
                let by_raw = || prog.any_cmap(code as u32);
                let by_post = || ch.and_then(|c| uni_map.get(&c).copied());
                // Names like `g123`, `gid123` or `glyph123` that the font
                // does not define name glyph ids (as Pdfium reads them).
                let by_gid_name = || {
                    let n = std::str::from_utf8(name?).ok()?;
                    let digits = n
                        .strip_prefix("glyph")
                        .or_else(|| n.strip_prefix("gid"))
                        .or_else(|| n.strip_prefix('g'))?;
                    // `g` + four zero-padded or lettered hex digits
                    // (`g0024`, `g003a`) is hexadecimal; other all-digit
                    // forms (`g5167`, `g20383`) are decimal.
                    let hex4 = n.starts_with('g')
                        && !n.starts_with("gid")
                        && digits.len() == 4
                        && digits.bytes().all(|b| b.is_ascii_hexdigit())
                        && (digits.starts_with('0')
                            || digits.bytes().any(|b| b.is_ascii_alphabetic()));
                    let gid = if hex4 {
                        u32::from_str_radix(digits, 16).ok()
                    } else if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                        digits.parse::<u32>().ok()
                    } else {
                        None
                    };
                    gid.filter(|&g| g < prog.glyph_count())
                };
                let found = if substituted {
                    by_unicode()
                } else if symbolic && names.iter().all(Option::is_none) {
                    by_symbol()
                        .or_else(by_mac)
                        .or_else(by_unicode)
                        .or_else(by_raw)
                } else {
                    by_name()
                        .or_else(by_gid_name)
                        .or_else(by_unicode)
                        .or_else(by_symbol)
                        .or_else(by_mac)
                        .or_else(by_raw)
                };
                // Without a cmap, viewers use the post names, then the code
                // as the glyph id.
                found
                    .or_else(|| (!substituted).then(by_post).flatten())
                    .or_else(|| (!substituted && !has_cmap).then_some(code as u32))
            } else {
                let by_name = name
                    .and_then(|n| std::str::from_utf8(n).ok())
                    .and_then(|n| name_map.get(n).copied());
                by_name
                    .or_else(|| {
                        if base.is_some() {
                            ch.and_then(|c| uni_map.get(&c).copied())
                        } else {
                            prog.builtin_code(code as u8)
                        }
                    })
                    .or_else(|| ch.and_then(|c| uni_map.get(&c).copied()))
                    .or_else(|| {
                        substituted
                            .then(|| uni_map.get(&alias(ch?)?).copied())
                            .flatten()
                    })
            };
            gids[code] = gid;
        }
        // An embedded TrueType whose cmap and post names reach nothing
        // (damaged tables): viewers fall back to the code as glyph id.
        if is_sfnt && !substituted && gids.iter().all(Option::is_none) {
            for (code, gid) in gids.iter_mut().enumerate() {
                *gid = Some(code as u32);
            }
        }
        // Codes outside /FirstChar../LastChar of a /Widths array take
        // /MissingWidth (0 by default), as in Pdfium; without /Widths the
        // program's own advances apply.
        let has_widths = dict.has(b"Widths");
        let widths = (0..256)
            .map(|c| {
                pdf_widths[c].map(|w| w / 1000.0).unwrap_or_else(|| {
                    if let Some(w) = std_width(c) {
                        return w / 1000.0;
                    }
                    if has_widths && !substituted {
                        return missing_width / 1000.0;
                    }
                    gids[c]
                        .and_then(|g| prog.advance(g))
                        .unwrap_or(missing_width / 1000.0)
                })
            })
            .collect();
        let name = base_font_name(res, dict);
        let font = Self::finish(
            FontKind::Simple { gids, widths },
            Some(prog),
            to_unicode,
            substituted,
        );
        if styled_face {
            font
        } else {
            font.styled(&name, flags)
        }
    }

    fn load_type0(
        res: &Res,
        dict: &Dictionary,
        fallbacks: &FontFallbacks,
        to_unicode: Option<CMap>,
    ) -> LoadedFont {
        let cmap = match dict.get(b"Encoding").ok().and_then(|o| res.resolve(o)) {
            Some(Object::Name(n)) => CMap::predefined(n),
            Some(Object::Stream(s)) => {
                let mut c = res
                    .stream_data(s)
                    .map(|d| CMap::parse(&d))
                    .unwrap_or_default();
                if let Ok(Object::Name(n)) = s.dict.get(b"UseCMap") {
                    let base = CMap::predefined(n);
                    c.vertical |= base.vertical;
                }
                if s.dict.get(b"WMode").ok().and_then(|o| res.int(o)) == Some(1) {
                    c.vertical = true;
                }
                c
            }
            _ => CMap::predefined(b"Identity-H"),
        };
        let encoding_name = dict
            .get(b"Encoding")
            .ok()
            .and_then(|o| res.name(o))
            .unwrap_or(b"")
            .to_vec();
        let desc = dict
            .get(b"DescendantFonts")
            .ok()
            .and_then(|o| res.resolve(o))
            .and_then(|o| o.as_array().ok())
            .and_then(|a| a.first())
            .and_then(|o| res.dict(o));
        let empty = Dictionary::new();
        let desc = desc.unwrap_or(&empty);
        let descriptor = desc.get(b"FontDescriptor").ok().and_then(|o| res.dict(o));
        let flags = flags_of(res, descriptor);
        let cjk = cjk_script(res, desc, &encoding_name, &base_font_name(res, dict));
        let cid_to_gid = match desc.get(b"CIDToGIDMap").ok().and_then(|o| res.resolve(o)) {
            Some(Object::Stream(s)) => res.stream_data(s),
            _ => None,
        };
        let default_width = desc
            .get(b"DW")
            .ok()
            .and_then(|o| num(res, o))
            .unwrap_or(1000.0);
        let widths = cid_widths(res, desc.get(b"W").ok());
        let dw2 = desc
            .get(b"DW2")
            .ok()
            .and_then(|o| num_array(res, o))
            .filter(|v| v.len() == 2)
            .map(|v| (v[0], v[1]))
            .unwrap_or((880.0, -1000.0));
        let w2 = cid_vertical(res, desc.get(b"W2").ok());
        let mut program = embedded_program(res, descriptor);
        let substituted = program.is_none();
        let mut styled_face = false;
        if program.is_none() {
            let name = base_font_name(res, dict);
            if let Some((p, styled)) = substitute_program(fallbacks, &name, flags, cjk) {
                program = Some(p);
                styled_face = styled;
            }
        }
        // Unicode → gid for a Type1 / CFF substitute, from its glyph names.
        let uni_map = match &program {
            Some(p) if substituted && !matches!(p, Program::Sfnt { .. }) => p
                .name_map()
                .iter()
                .filter_map(|(n, &g)| {
                    crate::extract::glyph_name_to_char(n.as_bytes()).map(|c| (c, g))
                })
                .collect(),
            _ => HashMap::new(),
        };
        // Fallback fonts are reached through Unicode: from ToUnicode, or the
        // codes themselves under a Unicode CMap.
        let via_unicode = substituted;
        let truetype = desc.get(b"Subtype").ok().and_then(|o| res.name(o)) == Some(b"CIDFontType2");
        let std_order = (substituted && truetype && encoding_name.starts_with(b"Identity"))
            .then(|| StdOrder::for_name(&base_font_name(res, dict)))
            .flatten();
        let japan1 = if substituted && ordering(res, desc).as_deref() == Some(b"Japan1".as_slice())
        {
            use crate::cjk_cid::{Japan1Codes, MixedCMap};
            match encoding_name.as_slice() {
                b"" | b"Identity-H" | b"Identity-V" => Some(Japan1Codes::Identity),
                b"H" | b"V" => Some(Japan1Codes::Jis),
                name => MixedCMap::from_encoding_name(name).map(Japan1Codes::Mixed),
            }
        } else {
            None
        };
        let legacy = (substituted
            && matches!(
                ordering(res, desc).as_deref(),
                Some(b"GB1" | b"CNS1" | b"Korea1")
            ))
        .then(|| crate::cjk_cid::LegacyCodes::from_cmap_name(&encoding_name))
        .flatten();
        let collection = ordering(res, desc)
            .and_then(|o| crate::cjk_cid::Collection::from_ordering(&o))
            .filter(|c| {
                substituted
                    && *c != crate::cjk_cid::Collection::Japan1
                    && matches!(
                        encoding_name.as_slice(),
                        b"" | b"Identity-H" | b"Identity-V"
                    )
            });
        let kind = FontKind::Type0 {
            cmap: Box::new(cmap),
            cid_to_gid,
            default_width,
            widths,
            dw2,
            w2,
            via_unicode,
            unicode: crate::cjk_cid::UnicodeForm::from_cmap_name(&encoding_name),
            std_order,
            japan1,
            legacy,
            legacy_cids: crate::cjk_cid::LegacyCids::from_cmap_name(&encoding_name),
            collection,
        };
        let name = base_font_name(res, dict);
        let mut font = Self::finish(kind, program, to_unicode, substituted);
        font.uni_map = uni_map;
        if styled_face {
            font
        } else {
            font.styled(&name, flags)
        }
    }

    fn load_type3(res: &Res, dict: &Dictionary, to_unicode: Option<CMap>) -> LoadedFont {
        let (_, names) = simple_encoding(res, dict);
        let (pdf_widths, _) = simple_widths(res, dict, None);
        let fm = dict
            .get(b"FontMatrix")
            .ok()
            .and_then(|o| num_array(res, o))
            .filter(|v| v.len() == 6)
            .map(|v| Transform::from_row(v[0], v[1], v[2], v[3], v[4], v[5]))
            .unwrap_or(Transform::from_scale(0.001, 0.001));
        // Widths are in glyph space; map them through the font matrix.
        let widths = pdf_widths
            .iter()
            .map(|w| w.unwrap_or(0.0) * fm.sx)
            .collect();
        LoadedFont {
            kind: FontKind::Type3 { names, widths },
            program: None,
            font_matrix: fm,
            to_unicode,
            hinter: None,
            paths: Mutex::new(HashMap::new()),
            missing: false,
            substituted: false,
            synthetic_bold: false,
            uni_map: HashMap::new(),
        }
    }

    pub(crate) fn is_type3(&self) -> bool {
        matches!(self.kind, FontKind::Type3 { .. })
    }

    pub(crate) fn is_vertical(&self) -> bool {
        matches!(&self.kind, FontKind::Type0 { cmap, .. } if cmap.vertical)
    }

    /// Split a string into glyphs.
    pub(crate) fn decode(&self, bytes: &[u8]) -> Vec<Glyph> {
        match &self.kind {
            FontKind::Simple { gids, widths } => bytes
                .iter()
                .map(|&b| Glyph {
                    gid: gids[b as usize],
                    proc_name: None,
                    width: widths[b as usize],
                    is_space: b == 32,
                    vertical: None,
                })
                .collect(),
            FontKind::Type3 { names, widths } => bytes
                .iter()
                .map(|&b| Glyph {
                    gid: None,
                    proc_name: names[b as usize].clone(),
                    width: widths[b as usize],
                    is_space: b == 32,
                    vertical: None,
                })
                .collect(),
            FontKind::Type0 {
                cmap,
                cid_to_gid,
                default_width,
                widths,
                dw2,
                w2,
                via_unicode,
                unicode,
                std_order,
                japan1,
                legacy,
                legacy_cids,
                collection,
            } => cmap
                .codes(bytes)
                .into_iter()
                .map(|(code, len)| {
                    // A predefined Japanese CMap is only split into codes
                    // here; its CIDs come from the Adobe-Japan1 tables.
                    // So is a legacy Chinese / Korean one (codes it leaves
                    // out show `.notdef`).
                    let cid = match legacy_cids {
                        Some(l) => u32::from(l.cid(code).unwrap_or(0)),
                        None => japan1
                            .and_then(|j| j.cid(u16::try_from(code).ok()?))
                            .map_or_else(|| cmap.cid(code), u32::from),
                    };
                    let gid = if *via_unicode {
                        let text = self
                            .to_unicode
                            .as_ref()
                            .and_then(|t| t.unicode(code))
                            .and_then(|s| s.chars().next())
                            .or_else(|| unicode.and_then(|f| f.to_char(code, len)))
                            .or_else(|| std_order.and_then(|o| o.unicode(cid)))
                            .or_else(|| legacy.and_then(|l| l.to_char(code, len)))
                            .or_else(|| {
                                collection
                                    .and_then(|c| c.cid_to_display_char(u16::try_from(cid).ok()?))
                            })
                            .or_else(|| {
                                (*japan1)?;
                                crate::cjk_cid::Collection::Japan1
                                    .cid_to_display_char(u16::try_from(cid).ok()?)
                            });
                        text.and_then(|c| {
                            self.program
                                .as_ref()?
                                .unicode_gid(c)
                                .or_else(|| self.uni_map.get(&c).copied())
                        })
                    } else if let Some(map) = cid_to_gid {
                        let i = cid as usize * 2;
                        map.get(i..i + 2)
                            .map(|b| u16::from_be_bytes([b[0], b[1]]) as u32)
                    } else {
                        Some(self.program.as_ref().map_or(cid, |p| p.cid_to_gid(cid)))
                    };
                    let w0 = widths.get(&cid).copied().unwrap_or(*default_width);
                    let vertical = cmap.vertical.then(|| {
                        let (w1y, vx, vy) =
                            w2.get(&cid).copied().unwrap_or((dw2.1, w0 / 2.0, dw2.0));
                        (w1y / 1000.0, vx / 1000.0, vy / 1000.0)
                    });
                    Glyph {
                        gid,
                        proc_name: None,
                        width: w0 / 1000.0,
                        is_space: len == 1 && code == 32,
                        vertical,
                    }
                })
                .collect(),
        }
    }

    /// The outline of `gid` in glyph space (cached).
    pub(crate) fn glyph_path(&self, gid: u32) -> Option<Arc<Path>> {
        if let Ok(cache) = self.paths.lock()
            && let Some(p) = cache.get(&gid)
        {
            return p.clone();
        }
        let path = self.program.as_ref().and_then(|prog| {
            let mut pen = Pen(PathBuilder::new());
            if !prog.draw(gid, &mut pen, self.hinter.as_ref()) {
                return None;
            }
            pen.0.finish().map(Arc::new)
        });
        if let Ok(mut cache) = self.paths.lock() {
            if cache.len() > 65_536 {
                cache.clear();
            }
            cache.insert(gid, path.clone());
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simsun_and_serif_flag_prefer_song() {
        for name in ["SimSun", "NSimSun", "ABCDEF+SimSun", "宋体"] {
            assert_eq!(fallback_order(name, 0, None)[0], FallbackFamily::SongSC);
        }
        assert_eq!(
            fallback_order("Unknown", 2, Some(CjkScript::Simplified))[0],
            FallbackFamily::SongSC,
        );
        assert_eq!(
            fallback_order("SimHei", 2, Some(CjkScript::Simplified))[0],
            FallbackFamily::HeiSC,
        );
        assert_eq!(fallback_order("細明體", 0, None)[0], FallbackFamily::MingTC);
    }

    /// An sfnt with `head`, `loca` (`loca_len` bytes) and `maxp` tables.
    fn sfnt(format: i16, glyphs: u16, loca_len: usize) -> Vec<u8> {
        let tables: [(&[u8; 4], usize); 3] = [(b"head", 54), (b"loca", loca_len), (b"maxp", 6)];
        let mut out = vec![0, 1, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0];
        let mut off = 12 + 16 * tables.len();
        for (tag, len) in tables {
            out.extend_from_slice(tag);
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&(off as u32).to_be_bytes());
            out.extend_from_slice(&(len as u32).to_be_bytes());
            off += len;
        }
        let mut head = vec![0; 54];
        head[50..52].copy_from_slice(&format.to_be_bytes());
        out.extend_from_slice(&head);
        out.extend(std::iter::repeat_n(0, loca_len));
        out.extend_from_slice(&[0, 0, 0x50, 0, 0, 0]);
        let n = out.len();
        out[n - 2..].copy_from_slice(&glyphs.to_be_bytes());
        out
    }

    /// A non-embedded standard 14 font without /Widths advances by the
    /// AFM metrics, as text extraction does (issue #166).
    #[test]
    fn standard14_without_widths_uses_afm_advances() {
        let doc = lopdf::Document::with_version("1.7");
        let res = Res::new(&doc);
        let mut dict = Dictionary::new();
        dict.set("Type", "Font");
        dict.set("Subtype", "Type1");
        dict.set("BaseFont", "Helvetica");
        let font = LoadedFont::load(&res, &dict, &FontFallbacks::default());
        let widths: Vec<f32> = font
            .decode(b"Hello")
            .iter()
            .map(|g| (g.width * 1000.0).round())
            .collect();
        assert_eq!(widths, [722.0, 556.0, 222.0, 222.0, 556.0]);
    }

    #[test]
    fn index_to_loc_format_is_repaired_or_rejected() {
        let format = |d: &[u8]| i16::from_be_bytes([d[12 + 48 + 50], d[12 + 48 + 51]]);
        // Valid: untouched.
        assert_eq!(format(&repair_sfnt(sfnt(1, 10, 44)).unwrap()), 1);
        // Out of range, but the loca length tells the format.
        assert_eq!(format(&repair_sfnt(sfnt(256, 10, 44)).unwrap()), 1);
        assert_eq!(format(&repair_sfnt(sfnt(256, 10, 22)).unwrap()), 0);
        // Byte-swapped tables: the glyph count does not fit the loca table.
        assert!(repair_sfnt(sfnt(256, 10240, 5284)).is_none());
    }
}
