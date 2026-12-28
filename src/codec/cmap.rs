//! CMaps: splitting byte strings into character codes, codes → CIDs
//! (encoding CMaps) and codes → Unicode (ToUnicode CMaps).

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CodespaceRange {
    len: usize,
    lo: u32,
    hi: u32,
}

/// A parsed CMap. Unset tables mean "identity".
#[derive(Debug, Clone, Default)]
pub(crate) struct CMap {
    codespace: Vec<CodespaceRange>,
    /// `(lo, hi, first_cid)` ranges, plus single codes.
    cid_ranges: Vec<(u32, u32, u32)>,
    cid_chars: HashMap<u32, u32>,
    unicode_cids: Option<crate::cjk_cid::UnicodeCids>,
    /// Code → Unicode text.
    unicode: HashMap<u32, String>,
    pub(crate) vertical: bool,
}

#[derive(Debug)]
enum Tok {
    Hex(Vec<u8>),
    Int(i64),
    Name(Vec<u8>),
    Word(Vec<u8>),
    Open,
    Close,
}

fn tokenize(data: &[u8]) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let c = data[i];
        match c {
            b'%' => {
                while i < data.len() && data[i] != b'\n' && data[i] != b'\r' {
                    i += 1;
                }
            }
            b'<' if data.get(i + 1) == Some(&b'<') => i += 2,
            b'>' if data.get(i + 1) == Some(&b'>') => i += 2,
            b'<' => {
                i += 1;
                let mut digits = Vec::new();
                while i < data.len() && data[i] != b'>' {
                    if data[i].is_ascii_hexdigit() {
                        digits.push(data[i]);
                    }
                    i += 1;
                }
                i += 1;
                if digits.len() % 2 == 1 {
                    digits.push(b'0');
                }
                let bytes = digits
                    .chunks(2)
                    .map(|p| {
                        let h = |d: u8| (d as char).to_digit(16).unwrap_or(0) as u8;
                        h(p[0]) << 4 | h(p[1])
                    })
                    .collect();
                out.push(Tok::Hex(bytes));
            }
            b'[' => {
                out.push(Tok::Open);
                i += 1;
            }
            b']' => {
                out.push(Tok::Close);
                i += 1;
            }
            b'(' => {
                // Literal strings only appear in metadata; skip them.
                let mut depth = 0;
                while i < data.len() {
                    match data[i] {
                        b'\\' => i += 1,
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            b'/' => {
                let start = i + 1;
                i += 1;
                while i < data.len() && !is_delim(data[i]) {
                    i += 1;
                }
                out.push(Tok::Name(data[start..i].to_vec()));
            }
            _ if c.is_ascii_whitespace() => i += 1,
            _ => {
                let start = i;
                while i < data.len() && !is_delim(data[i]) {
                    i += 1;
                }
                if i == start {
                    i += 1;
                    continue;
                }
                let word = &data[start..i];
                match std::str::from_utf8(word)
                    .ok()
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    Some(n) => out.push(Tok::Int(n)),
                    None => out.push(Tok::Word(word.to_vec())),
                }
            }
        }
    }
    out
}

fn is_delim(c: u8) -> bool {
    c.is_ascii_whitespace() || matches!(c, b'/' | b'[' | b']' | b'<' | b'>' | b'(' | b')' | b'%')
}

fn be(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .take(4)
        .fold(0u32, |acc, &b| acc << 8 | b as u32)
}

fn utf16_text(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks(2)
        .map(|p| u16::from_be_bytes([p[0], *p.get(1).unwrap_or(&0)]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Increment the last UTF-16 unit of a bfrange destination.
fn offset_text(base: &[u8], offset: u32) -> String {
    let mut units: Vec<u16> = base
        .chunks(2)
        .map(|p| u16::from_be_bytes([p[0], *p.get(1).unwrap_or(&0)]))
        .collect();
    if let Some(last) = units.last_mut() {
        *last = last.wrapping_add(offset as u16);
    }
    String::from_utf16_lossy(&units)
}

/// Cap on codes expanded from one range, against hostile CMaps.
const MAX_RANGE: u32 = 0x1_0000;

/// Lowest two-byte code of a predefined CMap whose lead bytes start at 0x81.
fn wide_lead_cmap(name: &[u8]) -> Option<u32> {
    let has = |p: &[u8]| name.windows(p.len()).any(|w| w == p);
    if has(b"GBK") || has(b"B5") {
        Some(0x8140)
    } else if has(b"UHC") {
        Some(0x8141)
    } else {
        None
    }
}

impl CMap {
    /// A named predefined CMap.
    pub(crate) fn predefined(name: &[u8]) -> CMap {
        // The bare `V` is the Adobe-Japan1 JIS X 0208 vertical CMap.
        let vertical = name == b"V" || name.ends_with(b"-V");
        let two = CodespaceRange {
            len: 2,
            lo: 0,
            hi: 0xFFFF,
        };
        let mut cmap = CMap {
            vertical,
            unicode_cids: crate::cjk_cid::UnicodeCids::from_cmap_name(name),
            ..CMap::default()
        };
        let unicode = crate::cjk_cid::UnicodeForm::from_cmap_name(name);
        if unicode == Some(crate::cjk_cid::UnicodeForm::Utf32) {
            cmap.codespace = vec![CodespaceRange {
                len: 4,
                lo: 0,
                hi: 0x0010_FFFF,
            }];
        } else if unicode == Some(crate::cjk_cid::UnicodeForm::Utf8) {
            cmap.codespace = [
                (1, 0x00, 0x7F),
                (2, 0xC080, 0xDFBF),
                (3, 0xE0_8080, 0xEF_BFBF),
                (4, 0xF080_8080, 0xF7BF_BFBF),
            ]
            .into_iter()
            .map(|(len, lo, hi)| CodespaceRange { len, lo, hi })
            .collect();
        } else if unicode == Some(crate::cjk_cid::UnicodeForm::Utf16) {
            cmap.codespace = [
                (2, 0x0000, 0xD7FF),
                (2, 0xE000, 0xFFFF),
                (4, 0xD800DC00, 0xDBFFDFFF),
            ]
            .into_iter()
            .map(|(len, lo, hi)| CodespaceRange { len, lo, hi })
            .collect();
        } else if name.starts_with(b"Identity") || name.starts_with(b"Uni") {
            cmap.codespace = vec![two];
        } else if name.windows(4).any(|w| w == b"RKSJ") {
            // Shift-JIS: single bytes plus two-byte codes with lead bytes
            // 0x81–0x9F and 0xE0–0xFC.
            cmap.codespace = vec![
                CodespaceRange {
                    len: 1,
                    lo: 0x00,
                    hi: 0x80,
                },
                CodespaceRange {
                    len: 2,
                    lo: 0x8140,
                    hi: 0x9FFC,
                },
                CodespaceRange {
                    len: 1,
                    lo: 0xA0,
                    hi: 0xDF,
                },
                CodespaceRange {
                    len: 2,
                    lo: 0xE040,
                    hi: 0xFCFC,
                },
            ];
        } else if let Some(lo) = wide_lead_cmap(name) {
            // GBK, Big Five and Unified Hangul: single bytes below 0x80,
            // two-byte codes from `lo`.
            cmap.codespace = vec![
                CodespaceRange {
                    len: 1,
                    lo: 0x00,
                    hi: 0x80,
                },
                CodespaceRange {
                    len: 2,
                    lo,
                    hi: 0xFEFE,
                },
            ];
        } else if name.windows(3).any(|w| w == b"EUC") {
            cmap.codespace = vec![
                CodespaceRange {
                    len: 1,
                    lo: 0x00,
                    hi: 0x80,
                },
                CodespaceRange {
                    len: 2,
                    lo: 0x8EA0,
                    hi: 0x8EFE,
                },
                CodespaceRange {
                    len: 2,
                    lo: 0xA1A1,
                    hi: 0xFEFE,
                },
            ];
        } else {
            cmap.codespace = vec![two];
        }
        cmap
    }

    /// Parse an embedded CMap stream (encoding or ToUnicode).
    pub(crate) fn parse(data: &[u8]) -> CMap {
        let toks = tokenize(data);
        let mut cmap = CMap::default();
        let mut i = 0;
        let mut last_name: Option<&[u8]> = None;
        // Bounds the codes expanded from all `bfrange` entries together.
        let mut budget = crate::limits::MAX_EXPANDED_ENTRIES;
        while i < toks.len() {
            match &toks[i] {
                Tok::Name(n) => {
                    if n.as_slice() == b"WMode"
                        && let Some(Tok::Int(v)) = toks.get(i + 1)
                    {
                        cmap.vertical = *v == 1;
                    }
                    last_name = Some(n);
                }
                Tok::Word(w) => match w.as_slice() {
                    b"usecmap" => {
                        if let Some(n) = last_name {
                            let base = CMap::predefined(n);
                            if cmap.codespace.is_empty() {
                                cmap.codespace = base.codespace;
                            }
                            cmap.vertical |= base.vertical;
                            cmap.unicode_cids = base.unicode_cids;
                        }
                    }
                    b"begincodespacerange" => {
                        i += 1;
                        while let (Some(Tok::Hex(lo)), Some(Tok::Hex(hi))) =
                            (toks.get(i), toks.get(i + 1))
                        {
                            cmap.codespace.push(CodespaceRange {
                                len: lo.len().clamp(1, 4),
                                lo: be(lo),
                                hi: be(hi),
                            });
                            i += 2;
                        }
                        continue;
                    }
                    b"begincidrange" => {
                        i += 1;
                        while let (Some(Tok::Hex(lo)), Some(Tok::Hex(hi)), Some(Tok::Int(cid))) =
                            (toks.get(i), toks.get(i + 1), toks.get(i + 2))
                        {
                            cmap.cid_ranges.push((be(lo), be(hi), *cid as u32));
                            i += 3;
                        }
                        continue;
                    }
                    b"begincidchar" => {
                        i += 1;
                        while let (Some(Tok::Hex(code)), Some(Tok::Int(cid))) =
                            (toks.get(i), toks.get(i + 1))
                        {
                            cmap.cid_chars.insert(be(code), *cid as u32);
                            i += 2;
                        }
                        continue;
                    }
                    b"beginbfchar" => {
                        i += 1;
                        while let (Some(Tok::Hex(code)), Some(dst)) = (toks.get(i), toks.get(i + 1))
                        {
                            match dst {
                                Tok::Hex(d) => {
                                    cmap.unicode.insert(be(code), utf16_text(d));
                                }
                                Tok::Name(n) => {
                                    if let Some(ch) = crate::extract::glyph_name_to_char(n) {
                                        cmap.unicode.insert(be(code), ch.to_string());
                                    }
                                }
                                _ => break,
                            }
                            i += 2;
                        }
                        continue;
                    }
                    b"beginbfrange" => {
                        i += 1;
                        while let (Some(Tok::Hex(lo)), Some(Tok::Hex(hi))) =
                            (toks.get(i), toks.get(i + 1))
                        {
                            let (lo, hi) = (be(lo), be(hi));
                            let hi = hi.min(lo.saturating_add(MAX_RANGE));
                            i += 2;
                            match toks.get(i) {
                                Some(Tok::Hex(dst)) => {
                                    for code in (lo..=hi).take(budget) {
                                        cmap.unicode.insert(code, offset_text(dst, code - lo));
                                        budget -= 1;
                                    }
                                    i += 1;
                                }
                                Some(Tok::Open) => {
                                    i += 1;
                                    let mut code = lo;
                                    while let Some(Tok::Hex(dst)) = toks.get(i) {
                                        if code <= hi {
                                            cmap.unicode.insert(code, utf16_text(dst));
                                        }
                                        code = code.saturating_add(1);
                                        i += 1;
                                    }
                                    if matches!(toks.get(i), Some(Tok::Close)) {
                                        i += 1;
                                    }
                                }
                                _ => break,
                            }
                        }
                        continue;
                    }
                    _ => {}
                },
                _ => {}
            }
            i += 1;
        }
        cmap
    }

    /// Whether the codespace holds codes of more than one length.
    pub(crate) fn has_mixed_lengths(&self) -> bool {
        self.codespace
            .windows(2)
            .any(|pair| pair[0].len != pair[1].len)
    }

    /// Split `bytes` into `(code, byte_length)` pairs.
    pub(crate) fn codes(&self, bytes: &[u8]) -> Vec<(u32, usize)> {
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        if self.codespace.is_empty() {
            // ToUnicode-only CMaps of a Type0 font: two-byte codes.
            while i < bytes.len() {
                let n = (bytes.len() - i).min(2);
                out.push((be(&bytes[i..i + n]), n));
                i += n;
            }
            return out;
        }
        while i < bytes.len() {
            let mut matched = None;
            for len in 1..=4 {
                if i + len > bytes.len() {
                    break;
                }
                let code = be(&bytes[i..i + len]);
                if self
                    .codespace
                    .iter()
                    .any(|r| r.len == len && in_range(code, r.lo, r.hi, len))
                {
                    matched = Some((code, len));
                    break;
                }
            }
            let (code, len) = matched.unwrap_or_else(|| {
                // Not in any codespace: consume the shortest code length.
                let len = self
                    .codespace
                    .iter()
                    .map(|r| r.len)
                    .min()
                    .unwrap_or(1)
                    .min(bytes.len() - i);
                (be(&bytes[i..i + len]), len)
            });
            out.push((code, len));
            i += len;
        }
        out
    }

    pub(crate) fn cid(&self, code: u32) -> u32 {
        if let Some(&cid) = self.cid_chars.get(&code) {
            return cid;
        }
        for &(lo, hi, first) in &self.cid_ranges {
            if code >= lo && code <= hi {
                return first + (code - lo);
            }
        }
        if let Some(map) = self.unicode_cids {
            u32::from(map.cid(code))
        } else if self.cid_ranges.is_empty() && self.cid_chars.is_empty() {
            code
        } else {
            0
        }
    }

    pub(crate) fn unicode(&self, code: u32) -> Option<&str> {
        self.unicode.get(&code).map(String::as_str)
    }

    pub(crate) fn has_unicode(&self) -> bool {
        !self.unicode.is_empty()
    }
}

/// Codespace ranges compare byte by byte (each byte within its bounds).
fn in_range(code: u32, lo: u32, hi: u32, len: usize) -> bool {
    (0..len).all(|k| {
        let shift = 8 * (len - 1 - k);
        let (c, l, h) = (code >> shift & 0xFF, lo >> shift & 0xFF, hi >> shift & 0xFF);
        c >= l && c <= h
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codespace_cid_and_unicode() {
        let data = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap
            /WMode 1 def
            2 begincodespacerange <00> <80> <8140> <9FFC> endcodespacerange
            1 begincidrange <8140> <817E> 633 endcidrange
            1 begincidchar <41> 34 endcidchar
            2 beginbfchar <41> <0041> <8140> <3000> endbfchar
            1 beginbfrange <8141> <8142> [<3001> <3002>] endbfrange
            endcmap";
        let cmap = CMap::parse(data);
        assert!(cmap.vertical);
        assert_eq!(
            cmap.codes(&[0x41, 0x81, 0x41]),
            vec![(0x41, 1), (0x8141, 2)]
        );
        assert_eq!(cmap.cid(0x8141), 634);
        assert_eq!(cmap.cid(0x41), 34);
        assert_eq!(cmap.unicode(0x8142), Some("\u{3002}"));
    }

    #[test]
    fn identity_and_shift_jis() {
        let id = CMap::predefined(b"Identity-V");
        assert!(id.vertical);
        assert_eq!(id.codes(&[0, 5, 1, 2]), vec![(5, 2), (0x102, 2)]);
        let sj = CMap::predefined(b"90ms-RKSJ-H");
        assert_eq!(sj.codes(&[0x41, 0x82, 0xA0]), vec![(0x41, 1), (0x82A0, 2)]);
    }

    #[test]
    fn bare_v_is_vertical() {
        assert!(CMap::predefined(b"V").vertical);
        assert!(!CMap::predefined(b"H").vertical);
        assert!(CMap::predefined(b"UniJIS-UCS2-V").vertical);
        assert!(!CMap::predefined(b"UniJIS-UCS2-H").vertical);
    }
}
