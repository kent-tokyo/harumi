use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::FontKind;
use super::cff_subset;
use super::face::{Face, GlyphId};
use super::ttf_subset::{GlyphRemapper, subset as subsetter_subset};
use crate::error::{Error, Result};

pub struct SubsetResult {
    pub bytes: Vec<u8>,
    /// Maps **new** GID (0..N, post-subset) → Unicode char (one per GID).
    /// Used for the ToUnicode CMap. When multiple chars share a glyph, only the
    /// first char seen is kept here.
    pub gid_to_char: BTreeMap<u16, char>,
    /// Maps every input char → its **new** GID. This is the authoritative mapping
    /// for content stream encoding. Unlike `gid_to_char`, this map includes ALL
    /// requested chars even when two chars share the same underlying glyph (both
    /// map to the same new GID, which is correct for rendering).
    pub char_to_gid: BTreeMap<char, u16>,
    /// Maps **new** GID (0..N, post-subset) → advance width in font design units.
    pub gid_to_advance: BTreeMap<u16, u16>,
    pub units_per_em: u16,
    pub font_kind: FontKind,
}

pub fn subset_font(ttf_bytes: &[u8], chars: &[char]) -> Result<SubsetResult> {
    let font_kind = match FontKind::detect(ttf_bytes) {
        Some(kind) => kind,
        None => return Err(Error::FontParse("unrecognised font magic bytes".into())),
    };

    if cff_subset::find_table(ttf_bytes, b"CFF2").is_some() {
        return Err(Error::FontParse(
            "CFF2 (variable) fonts are not supported; use a static OpenType or TrueType font"
                .into(),
        ));
    }
    let cff = cff_subset::cff_table(ttf_bytes);
    // A collection has the `ttcf` magic whatever its outlines are.
    let font_kind = if cff.is_some() {
        FontKind::Cff
    } else {
        font_kind
    };

    // Use the shared skrifa-backed face adapter for char→GID mapping.
    let face = Face::parse(ttf_bytes, 0).map_err(|e| Error::FontParse(e.to_string()))?;

    let units_per_em = face.units_per_em();
    let mut gids: Vec<u16> = vec![0]; // always include .notdef
    let mut gids_seen: HashSet<u16> = HashSet::new();
    gids_seen.insert(0);
    let mut orig_gid_to_char: BTreeMap<u16, char> = BTreeMap::new();

    for &ch in chars {
        if let Some(glyph_id) = face.glyph_index(ch) {
            let gid = glyph_id.0;
            if gid != 0 {
                orig_gid_to_char.entry(gid).or_insert(ch);
                if gids_seen.insert(gid) {
                    gids.push(gid);
                }
            }
        }
    }

    gids.sort_unstable();

    // Collect advance widths keyed by original GID (before subsetting).
    let mut orig_gid_to_advance: BTreeMap<u16, u16> = BTreeMap::new();
    for &gid in &gids {
        let advance = face.glyph_hor_advance(GlyphId(gid)).unwrap_or(units_per_em);
        orig_gid_to_advance.insert(gid, advance);
    }

    let (subsetted, gids_to_keep) = match cff {
        // CFF charstrings are self-contained: the requested glyphs are the subset.
        Some(table) => {
            let keep: BTreeSet<u16> = gids.iter().copied().collect();
            let bytes = cff_subset::subset(table, &keep)
                .map_err(|e| Error::FontParse(format!("font subsetting failed: {e}")))?;
            (bytes, keep)
        }
        None => {
            let mut remapper = GlyphRemapper::new();
            for &gid in &gids {
                remapper.remap(gid);
            }
            subsetter_subset(ttf_bytes, 0, &remapper)
                .map_err(|e| Error::FontParse(format!("font subsetting failed: {e}")))?
        }
    };

    // gids_to_keep is the final sorted set of original GIDs in the subset
    // (includes composite glyph dependencies beyond what remapper requested).
    // Guard: new GIDs are u16 indices, so the subset cannot exceed 65535 glyphs.
    if gids_to_keep.len() > u16::MAX as usize {
        return Err(Error::FontParse(format!(
            "font has {} glyphs; maximum supported is {}",
            gids_to_keep.len(),
            u16::MAX
        )));
    }

    // Build orig_gid → new_gid from the final kept-glyph order (sorted, including
    // composite deps). This is the authoritative position map for the subset font.
    let orig_to_new_gid: BTreeMap<u16, u16> = gids_to_keep
        .iter()
        .enumerate()
        .map(|(new_idx, &orig_gid)| (orig_gid, new_idx as u16))
        .collect();

    // gid_to_char: one char per new GID (for ToUnicode CMap).
    // When multiple chars share a glyph, only the first char seen is kept here.
    let gid_to_char: BTreeMap<u16, char> = gids_to_keep
        .iter()
        .filter_map(|orig_gid| {
            let new_gid = *orig_to_new_gid.get(orig_gid)?;
            orig_gid_to_char.get(orig_gid).map(|&ch| (new_gid, ch))
        })
        .collect();

    // char_to_gid: all input chars → new GID (for content stream encoding).
    // Built directly from the input chars so that every char gets a mapping,
    // even when two chars share the same underlying glyph (both map to same new GID).
    let char_to_gid: BTreeMap<char, u16> = chars
        .iter()
        .filter_map(|&ch| {
            face.glyph_index(ch)
                .filter(|gid| gid.0 != 0)
                .and_then(|gid| orig_to_new_gid.get(&gid.0))
                .map(|&new_gid| (ch, new_gid))
        })
        .collect();

    let gid_to_advance: BTreeMap<u16, u16> = gids_to_keep
        .iter()
        .filter_map(|orig_gid| {
            let new_gid = *orig_to_new_gid.get(orig_gid)?;
            orig_gid_to_advance.get(orig_gid).map(|&adv| (new_gid, adv))
        })
        .collect();

    Ok(SubsetResult {
        bytes: subsetted,
        gid_to_char,
        char_to_gid,
        gid_to_advance,
        units_per_em,
        font_kind,
    })
}
