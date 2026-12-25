//! `/ToUnicode` CMap parser.

use std::borrow::Cow;
use std::collections::BTreeMap;

/// Re-flow a ToUnicode CMap so that every `bfchar` pair and `bfrange` entry
/// sits on its own line, as the line-based parsers below expect.
///
/// Producers differ in layout: some put several entries on one line, others
/// write tokens with no whitespace between them (`<21><21><0054>`).
pub(super) fn normalize_cmap_lines(text: &str) -> String {
    #[derive(PartialEq)]
    enum Tok<'a> {
        Hex(Cow<'a, str>),
        Open,
        Close,
        Word(&'a str),
    }
    let bytes = text.as_bytes();
    let mut i = 0;
    // Read one at a time: a list of all of them takes several times the memory
    // of the CMap itself.
    let toks = std::iter::from_fn(move || {
        while i < bytes.len() {
            let c = bytes[i];
            match c {
                b'%' => {
                    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                        i += 1;
                    }
                }
                b'<' if bytes.get(i + 1) == Some(&b'<') => {
                    i += 2;
                    return Some(Tok::Word("<<"));
                }
                b'>' if bytes.get(i + 1) == Some(&b'>') => {
                    i += 2;
                    return Some(Tok::Word(">>"));
                }
                b'<' => {
                    let start = i + 1;
                    let end = text[start..].find('>').map_or(bytes.len(), |e| start + e);
                    let raw = &text[start..end];
                    let hex = if raw.bytes().any(|b| b.is_ascii_whitespace()) {
                        Cow::Owned(raw.chars().filter(|c| !c.is_ascii_whitespace()).collect())
                    } else {
                        Cow::Borrowed(raw)
                    };
                    i = end + 1;
                    return Some(Tok::Hex(hex));
                }
                b'[' => {
                    i += 1;
                    return Some(Tok::Open);
                }
                b']' => {
                    i += 1;
                    return Some(Tok::Close);
                }
                _ if c.is_ascii_whitespace() => i += 1,
                _ => {
                    let start = i;
                    while i < bytes.len()
                        && !bytes[i].is_ascii_whitespace()
                        && !matches!(bytes[i], b'<' | b'>' | b'[' | b']' | b'%')
                    {
                        i += 1;
                    }
                    if i == start {
                        i += 1;
                        continue;
                    }
                    return Some(Tok::Word(&text[start..i]));
                }
            }
        }
        None
    });

    let mut out = String::with_capacity(text.len());
    let mut section: Option<&str> = None;
    let mut entry: Vec<Cow<str>> = Vec::new();
    let mut in_array = false;
    for tok in toks {
        match tok {
            Tok::Word(w) if w == "beginbfchar" || w == "beginbfrange" => {
                section = Some(if w == "beginbfchar" { "char" } else { "range" });
                entry.clear();
                in_array = false;
                out.push_str(w);
                out.push('\n');
            }
            Tok::Word(w) if w == "endbfchar" || w == "endbfrange" => {
                section = None;
                entry.clear();
                in_array = false;
                out.push_str(w);
                out.push('\n');
            }
            Tok::Word(w) => {
                if section.is_none() {
                    out.push_str(w);
                    out.push('\n');
                }
            }
            Tok::Hex(h) => {
                if section.is_none() {
                    continue;
                }
                entry.push(h);
                let done = match section {
                    Some("char") => entry.len() == 2,
                    _ => !in_array && entry.len() == 3,
                };
                if done {
                    for (k, h) in entry.iter().enumerate() {
                        out.push_str(if k == 0 { "<" } else { " <" });
                        out.push_str(h);
                        out.push('>');
                    }
                    out.push('\n');
                    entry.clear();
                }
            }
            Tok::Open => {
                if section == Some("range") && entry.len() == 2 {
                    in_array = true;
                    entry.push(Cow::Borrowed("["));
                }
            }
            Tok::Close => {
                if in_array {
                    let (lo, hi) = (&entry[0], &entry[1]);
                    out.extend(["<", lo, "> <", hi, "> [ "]);
                    for (k, h) in entry[3..].iter().enumerate() {
                        out.extend([if k == 0 { "<" } else { " <" }, h, ">"]);
                    }
                    out.push_str(" ]\n");
                    entry.clear();
                    in_array = false;
                }
            }
        }
    }
    out
}

#[cfg(test)]
pub(super) fn parse_to_unicode_cmap(bytes: &[u8]) -> BTreeMap<u16, char> {
    std::str::from_utf8(bytes).map_or_else(
        |_| BTreeMap::new(),
        |text| parse_normalized_cmap(&normalize_cmap_lines(text)),
    )
}

/// [`parse_to_unicode_cmap`] of text already through [`normalize_cmap_lines`].
pub(super) fn parse_normalized_cmap(text: &str) -> BTreeMap<u16, char> {
    // Collected first and built in one pass; a repeated code keeps its last
    // value, as inserting one by one would.
    let mut map = Vec::new();

    enum Section {
        None,
        BfChar,
        BfRange,
    }
    let mut section = Section::None;
    // Bounds the codes expanded from all `bfrange` entries together.
    let mut budget = crate::limits::MAX_EXPANDED_ENTRIES;

    for line in text.lines() {
        let line = line.trim();
        if line.ends_with("beginbfchar") {
            section = Section::BfChar;
            continue;
        }
        if line == "endbfchar" {
            section = Section::None;
            continue;
        }
        if line.ends_with("beginbfrange") {
            section = Section::BfRange;
            continue;
        }
        if line == "endbfrange" {
            section = Section::None;
            continue;
        }
        match section {
            Section::BfChar => parse_bfchar_line(line, &mut map),
            Section::BfRange => parse_bfrange_line(line, &mut map, &mut budget),
            Section::None => {}
        }
        drop_repeats(&mut map);
    }
    map.into_iter().collect()
}

#[cfg(test)]
pub(super) fn parse_to_unicode_cmap_text<K: Ord + TryFrom<u32>>(
    bytes: &[u8],
) -> BTreeMap<K, String> {
    std::str::from_utf8(bytes).map_or_else(
        |_| BTreeMap::new(),
        |text| parse_normalized_cmap_text(&normalize_cmap_lines(text)),
    )
}

/// [`parse_to_unicode_cmap_text`] of text already through
/// [`normalize_cmap_lines`].
pub(super) fn parse_normalized_cmap_text<K: Ord + TryFrom<u32>>(text: &str) -> BTreeMap<K, String> {
    let mut map: Vec<(K, String)> = Vec::new();
    let mut section = None;
    let mut budget = crate::limits::MAX_EXPANDED_ENTRIES;
    for line in text.lines().map(str::trim) {
        if line.ends_with("beginbfchar") {
            section = Some("char");
        } else if line == "endbfchar" {
            section = None;
        } else if line.ends_with("beginbfrange") {
            section = Some("range");
        } else if line == "endbfrange" {
            section = None;
        } else if section == Some("char") {
            let mut parts = line.split_ascii_whitespace();
            let Some(gid_hex) = parts.next() else {
                continue;
            };
            let Some(dst_hex) = parts.next() else {
                continue;
            };
            let gid_hex = gid_hex.trim_matches(['<', '>']);
            let dst_hex = dst_hex.trim_matches(['<', '>']);
            let Some(gid) = u32::from_str_radix(gid_hex, 16)
                .ok()
                .and_then(|code| K::try_from(code).ok())
            else {
                continue;
            };
            if let Some(value) = hex_to_unicode_string(dst_hex) {
                map.push((gid, value));
            }
        } else if section == Some("range") {
            let mut parts = line.split_ascii_whitespace();
            let (Some(lo_hex), Some(hi_hex), Some(dst)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let Ok(lo) = u32::from_str_radix(lo_hex.trim_matches(['<', '>']), 16) else {
                continue;
            };
            let Ok(hi) = u32::from_str_radix(hi_hex.trim_matches(['<', '>']), 16) else {
                continue;
            };
            let Some(span) = hi.checked_sub(lo) else {
                continue;
            };
            // Limit expansion to the maximum size of a two-byte codespace.
            if span >= 0x1_0000 || K::try_from(lo).is_err() || K::try_from(hi).is_err() {
                continue;
            }
            if dst == "[" {
                let values = line
                    .split(['<', '>', '[', ']', ' ', '\t'])
                    .filter(|part| !part.is_empty())
                    .skip(2);
                for (code, value) in (lo..=hi).zip(values) {
                    if let (Ok(key), Some(decoded)) =
                        (K::try_from(code), hex_to_unicode_string(value))
                    {
                        map.push((key, decoded));
                    }
                }
            } else {
                let dst_hex = dst.trim_matches(['<', '>']);
                let Ok(start) = u32::from_str_radix(dst_hex, 16) else {
                    continue;
                };
                for offset in (0..=span).take(budget) {
                    budget -= 1;
                    let Some(value) = start.checked_add(offset) else {
                        break;
                    };
                    // The usual four-digit destination is one UTF-16 unit.
                    let text = if dst_hex.len() == 4 {
                        (value <= 0xFFFF)
                            .then(|| char::from_u32(value))
                            .flatten()
                            .map(String::from)
                    } else {
                        hex_to_unicode_string(&format!("{value:0width$X}", width = dst_hex.len()))
                    };
                    if let (Ok(key), Some(decoded)) = (K::try_from(lo + offset), text) {
                        map.push((key, decoded));
                    }
                }
            }
        }
        drop_repeats(&mut map);
    }
    map.into_iter().collect()
}

/// Drops overwritten entries once the list grows long, so that a CMap
/// repeating the same codes cannot take memory out of proportion to them.
fn drop_repeats<K: Ord, V>(map: &mut Vec<(K, V)>) {
    if map.len() >= 2 * crate::limits::MAX_EXPANDED_ENTRIES {
        let unique: BTreeMap<K, V> = std::mem::take(map).into_iter().collect();
        map.extend(unique);
    }
}

pub(super) fn parse_bfchar_line(line: &str, map: &mut Vec<(u16, char)>) {
    let mut parts = line.split_ascii_whitespace();
    let gid_tok = match parts.next() {
        Some(s) => s,
        None => return,
    };
    let uni_tok = match parts.next() {
        Some(s) => s,
        None => return,
    };

    let gid_hex = gid_tok.trim_start_matches('<').trim_end_matches('>');
    let uni_hex = uni_tok.trim_start_matches('<').trim_end_matches('>');

    let Ok(gid) = u16::from_str_radix(gid_hex, 16) else {
        return;
    };

    let ch = hex_to_char(uni_hex);
    if let Some(ch) = ch {
        map.push((gid, ch));
    }
}

pub(super) fn parse_bfrange_line(line: &str, map: &mut Vec<(u16, char)>, budget: &mut usize) {
    // <lo> <hi> <dst>  or  <lo> <hi> [<u1> <u2> ...]
    // Use split_ascii_whitespace so tabs / multiple spaces between tokens are handled.
    let mut toks = line.split_ascii_whitespace();
    let lo_tok = match toks.next() {
        Some(s) => s,
        None => return,
    };
    let hi_tok = match toks.next() {
        Some(s) => s,
        None => return,
    };
    // Reconstruct rest from the original line starting at the third non-whitespace span.
    let rest = {
        let skip2 = line
            .trim_start()
            .trim_start_matches(|c: char| !c.is_ascii_whitespace()) // skip lo_tok
            .trim_start_matches(|c: char| c.is_ascii_whitespace()) // skip ws
            .trim_start_matches(|c: char| !c.is_ascii_whitespace()) // skip hi_tok
            .trim_start();
        if skip2.is_empty() {
            return;
        }
        skip2
    };

    let lo_hex = lo_tok.trim_start_matches('<').trim_end_matches('>');
    let hi_hex = hi_tok.trim_start_matches('<').trim_end_matches('>');
    let Ok(lo) = u16::from_str_radix(lo_hex, 16) else {
        return;
    };
    let Ok(hi) = u16::from_str_radix(hi_hex, 16) else {
        return;
    };
    if lo > hi {
        return;
    }

    if rest.starts_with('[') {
        // Explicit array form: [<u1> <u2> ...]
        let inner = rest.trim_start_matches('[').trim_end_matches(']');
        let mut code = lo;
        for tok in inner.split_whitespace() {
            if code > hi {
                break;
            }
            let hex = tok.trim_start_matches('<').trim_end_matches('>');
            if let Some(ch) = hex_to_char(hex) {
                map.push((code, ch));
            }
            code = code.saturating_add(1);
        }
    } else {
        // Contiguous range: <dst_start>
        let dst_hex = rest.trim_start_matches('<').trim_end_matches('>');
        let Ok(dst_start) = u32::from_str_radix(dst_hex, 16) else {
            return;
        };
        for i in (0..=(hi as u32).saturating_sub(lo as u32)).take(*budget) {
            *budget -= 1;
            let code = lo + i as u16;
            // Guard against adversarially crafted CMaps with dst_start near u32::MAX.
            let Some(cp) = dst_start.checked_add(i) else {
                break;
            };
            if let Some(ch) = char::from_u32(cp) {
                map.push((code, ch));
            }
        }
    }
}

/// Decode a hex string from a CMap entry to a char.
/// Handles 2-byte (BMP) and 4-byte (surrogate pair) forms.
pub(super) fn hex_to_char(hex: &str) -> Option<char> {
    if !hex.is_ascii() {
        return None;
    }
    match hex.len() {
        1 | 2 => {
            let cp = u32::from_str_radix(hex, 16).ok()?;
            char::from_u32(cp)
        }
        3 | 4 => {
            let cp = u32::from_str_radix(hex, 16).ok()?;
            char::from_u32(cp)
        }
        8 => {
            // UTF-16BE surrogate pair
            let hi = u16::from_str_radix(&hex[0..4], 16).ok()?;
            let lo = u16::from_str_radix(&hex[4..8], 16).ok()?;
            if (0xD800..=0xDBFF).contains(&hi) && (0xDC00..=0xDFFF).contains(&lo) {
                let cp = 0x10000u32 + ((hi as u32 - 0xD800) << 10) + (lo as u32 - 0xDC00);
                char::from_u32(cp)
            } else {
                // Treat as plain 32-bit codepoint
                let cp = u32::from_str_radix(hex, 16).ok()?;
                char::from_u32(cp)
            }
        }
        _ => None,
    }
}

pub(super) fn hex_to_unicode_string(hex: &str) -> Option<String> {
    // One UTF-16 unit, the usual entry: no unit list to build.
    if hex.len() == 4 {
        let unit = u16::from_str_radix(hex, 16).ok()?;
        return char::from_u32(u32::from(unit)).map(String::from);
    }
    if hex.is_empty() || !hex.len().is_multiple_of(4) {
        return hex_to_char(hex).map(|ch| ch.to_string());
    }
    let units = hex
        .as_bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| u16::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok())
        .collect::<Option<Vec<_>>>()?;
    String::from_utf16(&units).ok()
}
