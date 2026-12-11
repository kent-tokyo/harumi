//! Predefined CMaps whose character codes can be read as text without a
//! CID → Unicode table: the Unicode CMaps (`Uni…-UCS2-*`, `-UTF16-*`,
//! `-UTF8-*`, `-UTF32-*`) and the legacy Chinese / Korean CMaps
//! (`GBK-EUC-*`, `ETen-B5-*`, `KSCms-UHC-*`, …).
//!
//! Code splitting follows the codespace ranges that
//! `render::cmap::CMap::predefined` gives the same names, so extracted
//! characters line up with drawn glyphs.

use encoding_rs::Encoding;

fn contains(name: &[u8], part: &[u8]) -> bool {
    name.windows(part.len()).any(|w| w == part)
}

/// The Unicode encoding form of a predefined `Uni…` CMap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnicodeForm {
    /// `-UCS2-` and `-UTF16-`: two-byte UTF-16BE code units.
    Utf16,
    /// `-UTF8-`: one to four bytes.
    Utf8,
    /// `-UTF32-`: four bytes.
    Utf32,
}

impl UnicodeForm {
    pub(crate) fn from_cmap_name(name: &[u8]) -> Option<Self> {
        if !name.starts_with(b"Uni") {
            return None;
        }
        if contains(name, b"UTF32") {
            Some(UnicodeForm::Utf32)
        } else if contains(name, b"UTF8") {
            Some(UnicodeForm::Utf8)
        } else if contains(name, b"UCS2") || contains(name, b"UTF16") {
            Some(UnicodeForm::Utf16)
        } else {
            None
        }
    }

    /// Byte length of the code that starts with `lead`.
    fn code_len(self, lead: u8) -> usize {
        match self {
            UnicodeForm::Utf16 => 2,
            UnicodeForm::Utf32 => 4,
            UnicodeForm::Utf8 => match lead {
                0xC0..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF7 => 4,
                _ => 1,
            },
        }
    }

    /// The character a single code stands for (a lone UTF-16 surrogate
    /// gives `None`).
    pub(crate) fn to_char(self, code: u32, len: usize) -> Option<char> {
        match self {
            UnicodeForm::Utf16 | UnicodeForm::Utf32 => char::from_u32(code),
            UnicodeForm::Utf8 => {
                let bytes = code.to_be_bytes();
                let s = std::str::from_utf8(&bytes[4 - len.clamp(1, 4)..]).ok()?;
                let mut chars = s.chars();
                let c = chars.next()?;
                chars.next().is_none().then_some(c)
            }
        }
    }
}

/// How the codes of a legacy Chinese / Korean CMap are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LegacyForm {
    /// GBK, Big Five, Unified Hangul: one byte up to 0x80, else two bytes.
    Wide,
    /// EUC: one byte up to 0x80, else two bytes.
    Euc,
    /// `GB-H`, `GBT-H`, `KSC-H` (and `-V`): two-byte ISO-2022 row/cell
    /// codes, EUC minus 0x8080.
    Iso,
}

/// A legacy Chinese / Korean predefined CMap, decoded through its encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LegacyCodes {
    encoding: &'static Encoding,
    form: LegacyForm,
}

impl LegacyCodes {
    pub(crate) fn from_cmap_name(name: &[u8]) -> Option<Self> {
        let has = |p: &[u8]| contains(name, p);
        // GB 18030 (`GBK2K`) has four-byte codes this layout cannot split.
        if has(b"GBK2K") {
            return None;
        }
        let encoding = if has(b"GB") {
            encoding_rs::GBK
        } else if has(b"B5") || has(b"Big5") {
            encoding_rs::BIG5
        } else if has(b"KSC") || has(b"UHC") {
            encoding_rs::EUC_KR
        } else {
            return None;
        };
        let base = name
            .strip_suffix(b"-H")
            .or_else(|| name.strip_suffix(b"-V"))
            .unwrap_or(name);
        let form = if matches!(base, b"GB" | b"GBT" | b"KSC") {
            LegacyForm::Iso
        } else if has(b"GBK") || has(b"B5") || has(b"Big5") || has(b"UHC") {
            LegacyForm::Wide
        } else if has(b"EUC") {
            LegacyForm::Euc
        } else {
            return None;
        };
        Some(LegacyCodes { encoding, form })
    }

    fn code_len(self, lead: u8) -> usize {
        match self.form {
            LegacyForm::Iso => 2,
            LegacyForm::Wide | LegacyForm::Euc => {
                if lead <= 0x80 {
                    1
                } else {
                    2
                }
            }
        }
    }

    /// The character a code of `len` bytes stands for.
    pub(crate) fn to_char(self, code: u32, len: usize) -> Option<char> {
        let code = if self.form == LegacyForm::Iso && len == 2 {
            code | 0x8080
        } else {
            code
        };
        let bytes = code.to_be_bytes();
        let text = self
            .encoding
            .decode_without_bom_handling_and_without_replacement(&bytes[4 - len.clamp(1, 4)..])?;
        let mut chars = text.chars();
        let c = chars.next()?;
        chars.next().is_none().then_some(c)
    }
}

/// A predefined CMap whose codes are read as text directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PredefinedCodes {
    Unicode(UnicodeForm),
    Legacy(LegacyCodes),
}

/// One code of a shown string under a [`PredefinedCodes`] CMap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PredefinedCode {
    pub(crate) code: u32,
    /// Byte length of the code in the content stream.
    pub(crate) len: usize,
    /// The character it stands for.  The low half of a UTF-16 surrogate
    /// pair gives `None`; the pair's character is on the high half.
    pub(crate) ch: Option<char>,
}

impl PredefinedCodes {
    pub(crate) fn from_cmap_name(name: &[u8]) -> Option<Self> {
        UnicodeForm::from_cmap_name(name)
            .map(PredefinedCodes::Unicode)
            .or_else(|| LegacyCodes::from_cmap_name(name).map(PredefinedCodes::Legacy))
    }

    /// Splits a shown string into codes and decodes them.  A trailing
    /// incomplete code is dropped.
    pub(crate) fn decode(self, bytes: &[u8]) -> Vec<PredefinedCode> {
        let mut out: Vec<PredefinedCode> = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            let len = match self {
                PredefinedCodes::Unicode(f) => f.code_len(bytes[i]),
                PredefinedCodes::Legacy(l) => l.code_len(bytes[i]),
            };
            let Some(raw) = bytes.get(i..i + len) else {
                break;
            };
            let code = raw.iter().fold(0u32, |acc, &b| (acc << 8) | u32::from(b));
            let mut ch = match self {
                PredefinedCodes::Unicode(f) => f.to_char(code, len),
                PredefinedCodes::Legacy(l) => l.to_char(code, len),
            };
            if self == PredefinedCodes::Unicode(UnicodeForm::Utf16)
                && (0xDC00..=0xDFFF).contains(&code)
                && let Some(prev) = out.last_mut()
                && (0xD800..=0xDBFF).contains(&prev.code)
                && prev.ch.is_none()
            {
                let scalar = 0x10000 + ((prev.code - 0xD800) << 10) + (code - 0xDC00);
                prev.ch = char::from_u32(scalar);
                ch = None;
            }
            out.push(PredefinedCode { code, len, ch });
            i += len;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(name: &[u8], bytes: &[u8]) -> String {
        PredefinedCodes::from_cmap_name(name)
            .unwrap()
            .decode(bytes)
            .into_iter()
            .filter_map(|c| c.ch)
            .collect()
    }

    #[test]
    fn unicode_cmaps() {
        assert_eq!(text(b"UniGB-UCS2-H", &[0x4E, 0x2D, 0x65, 0x87]), "中文");
        assert_eq!(text(b"UniKS-UCS2-V", &[0xD5, 0x5C]), "한");
        // U+20BB7 as a surrogate pair, then 'A'.
        let codes = PredefinedCodes::from_cmap_name(b"UniJIS-UTF16-H")
            .unwrap()
            .decode(&[0xD8, 0x42, 0xDF, 0xB7, 0x00, 0x41]);
        assert_eq!(codes.len(), 3);
        assert_eq!(codes[0].ch, Some('\u{20BB7}'));
        assert_eq!(codes[1].ch, None);
        assert_eq!(codes[2].ch, Some('A'));
        assert_eq!(
            text(b"UniCNS-UTF32-H", &[0, 0, 0x4E, 0x00, 0, 0x02, 0x0B, 0xB7]),
            "一\u{20BB7}"
        );
        assert_eq!(text(b"UniJIS-UTF8-H", "A縦".as_bytes()), "A縦");
    }

    #[test]
    fn legacy_cmaps() {
        // 中文 in GBK, Big Five and 한글 in UHC / EUC-KR.
        assert_eq!(text(b"GBK-EUC-H", b"A\xD6\xD0\xCE\xC4"), "A中文");
        assert_eq!(text(b"GB-EUC-H", b"\xD6\xD0"), "中");
        assert_eq!(text(b"GB-H", b"\x56\x50"), "中");
        assert_eq!(text(b"ETen-B5-H", b"\xA4\xA4\xA4\xE5"), "中文");
        assert_eq!(text(b"KSCms-UHC-H", b"\xC7\xD1\xB1\xDB"), "한글");
        assert_eq!(text(b"KSC-EUC-V", b"\xC7\xD1"), "한");
        assert_eq!(PredefinedCodes::from_cmap_name(b"GBK2K-H"), None);
        assert_eq!(PredefinedCodes::from_cmap_name(b"Identity-H"), None);
        assert_eq!(PredefinedCodes::from_cmap_name(b"90ms-RKSJ-H"), None);
    }
}
