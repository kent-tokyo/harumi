//! Unicode code → CID for named Adobe CMaps. A vertical or UCS2 map can
//! override its collection's common table, including mapping a code to CID 0.

use std::sync::OnceLock;

use super::UnicodeForm;
use super::unicode_cid_data::{OFFSETS, tables};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnicodeCids {
    form: UnicodeForm,
    local: usize,
    base: Option<usize>,
}

impl UnicodeCids {
    pub(crate) fn from_cmap_name(name: &[u8]) -> Option<Self> {
        let (local, base) = tables(name)?;
        let form = UnicodeForm::from_cmap_name(name)?;
        Some(Self { form, local, base })
    }

    /// Decode the raw code and resolve its CID, or CID 0 for .notdef.
    pub(crate) fn cid(self, code: u32) -> u16 {
        let len = match self.form {
            UnicodeForm::Ucs2 => 2,
            UnicodeForm::Utf16 => {
                if code > 0xFFFF {
                    4
                } else {
                    2
                }
            }
            UnicodeForm::Utf32 => 4,
            UnicodeForm::Utf8 => (u32::BITS - code.leading_zeros()).div_ceil(8).max(1) as usize,
        };
        let Some(ch) = self.form.to_char(code, len) else {
            return 0;
        };
        let scalar = u32::from(ch);
        lookup(ranges(self.local), scalar)
            .or_else(|| self.base.and_then(|index| lookup(ranges(index), scalar)))
            .unwrap_or(0)
    }
}

type CidRange = (u32, u32, u16);

fn ranges(index: usize) -> &'static [CidRange] {
    static TABLES: [OnceLock<Vec<CidRange>>; OFFSETS.len() - 1] =
        [const { OnceLock::new() }; OFFSETS.len() - 1];
    static DATA: &[u8] = include_bytes!("unicode_cid.bin");
    TABLES[index].get_or_init(|| {
        let bytes =
            miniz_oxide::inflate::decompress_to_vec(&DATA[OFFSETS[index]..OFFSETS[index + 1]])
                .expect("generated Unicode CMap");
        let mut bytes = bytes.into_iter();
        let mut out = Vec::new();
        let (mut prev_end, mut prev_cid) = (0, 0);
        while let Some(gap) = varint(&mut bytes) {
            let lo = prev_end + gap;
            let hi = lo + varint(&mut bytes).expect("generated CMap range length");
            let delta = varint(&mut bytes).expect("generated CMap CID delta");
            let cid = prev_cid + ((delta >> 1) as i32 ^ -((delta & 1) as i32));
            out.push((lo, hi, cid as u16));
            prev_end = hi;
            prev_cid = cid + (hi - lo) as i32;
        }
        out
    })
}

fn varint(bytes: &mut impl Iterator<Item = u8>) -> Option<u32> {
    let mut val = 0;
    for shift in (0..32).step_by(7) {
        let next = bytes.next()?;
        val |= u32::from(next & 0x7F) << shift;
        if next < 0x80 {
            return Some(val);
        }
    }
    None
}

fn lookup(ranges: &[CidRange], code: u32) -> Option<u16> {
    let index = ranges
        .partition_point(|&(lo, _, _)| lo <= code)
        .checked_sub(1)?;
    let (lo, hi, cid) = ranges[index];
    (code <= hi).then(|| cid + (code - lo) as u16)
}
