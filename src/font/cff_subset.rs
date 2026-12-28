//! CFF (OpenType with PostScript outlines) subsetter.
//!
//! Writes a CID-keyed bare CFF (`/FontFile3 /Subtype /CIDFontType0C`) holding
//! only the requested glyphs, renumbered from 0, with CID == new glyph ID.
//! Charstrings are copied unchanged; subroutines that none of them call are
//! emptied, which keeps the subroutine numbering (and so every call) valid.

use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, String>;

/// Deepest subroutine nesting the Type 2 format allows.
const MAX_SUBR_DEPTH: usize = 10;
/// Bytes interpreted per glyph before the font is rejected as hostile.
const MAX_CHARSTRING_WORK: usize = 1 << 20;

/// Returns the `CFF ` table of the first face, `None` for a font without one.
pub(super) fn cff_table(data: &[u8]) -> Option<&[u8]> {
    find_table(data, b"CFF ")
}

/// Whether the first face has the table `tag`.
pub(super) fn find_table<'a>(data: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let face = if data.starts_with(b"ttcf") {
        u32_at(data, 12)? as usize
    } else {
        0
    };
    let count = u16_at(data, face.checked_add(4)?)? as usize;
    (0..count).find_map(|i| {
        let record = face + 12 + i * 16;
        if data.get(record..record + 4)? != tag {
            return None;
        }
        let start = u32_at(data, record + 8)? as usize;
        let len = u32_at(data, record + 12)? as usize;
        data.get(start..start.checked_add(len)?)
    })
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn truncated() -> String {
    "truncated CFF table".to_owned()
}

/// Reads the INDEX at `at`; returns its entries and the offset just past it.
fn read_index(cff: &[u8], at: usize) -> Result<(Vec<&[u8]>, usize)> {
    let count = u16_at(cff, at).ok_or_else(truncated)? as usize;
    if count == 0 {
        return Ok((Vec::new(), at + 2));
    }
    let off_size = *cff.get(at + 2).ok_or_else(truncated)? as usize;
    if !(1..=4).contains(&off_size) {
        return Err("invalid CFF INDEX offset size".into());
    }
    let offset = |i: usize| -> Result<usize> {
        let start = at + 3 + i * off_size;
        let bytes = cff.get(start..start + off_size).ok_or_else(truncated)?;
        Ok(bytes.iter().fold(0usize, |v, &b| (v << 8) | b as usize))
    };
    // Offsets are relative to the byte before the object data.
    let base = at + 3 + (count + 1) * off_size - 1;
    let mut entries = Vec::with_capacity(count);
    let mut previous = offset(0)?;
    for i in 1..=count {
        let next = offset(i)?;
        if previous == 0 || next < previous {
            return Err("invalid CFF INDEX offsets".into());
        }
        entries.push(
            cff.get(base + previous..base + next)
                .ok_or_else(truncated)?,
        );
        previous = next;
    }
    Ok((entries, base + previous))
}

/// One DICT entry: operator (`12 x` is `0x0c00 | x`) and its raw operands.
struct Entry<'a> {
    op: u16,
    operands: &'a [u8],
}

fn read_dict(data: &[u8]) -> Result<Vec<Entry<'_>>> {
    let mut entries = Vec::new();
    let (mut start, mut at) = (0, 0);
    while at < data.len() {
        match data[at] {
            12 => {
                let second = *data.get(at + 1).ok_or_else(truncated)?;
                entries.push(Entry {
                    op: 0x0c00 | second as u16,
                    operands: &data[start..at],
                });
                at += 2;
                start = at;
            }
            b @ 0..=21 => {
                entries.push(Entry {
                    op: b as u16,
                    operands: &data[start..at],
                });
                at += 1;
                start = at;
            }
            28 => at += 3,
            29 => at += 5,
            30 => {
                // Real number: nibbles up to a terminating 0xf.
                at += 1;
                while let Some(&b) = data.get(at) {
                    at += 1;
                    if b >> 4 == 0xf || b & 0xf == 0xf {
                        break;
                    }
                }
            }
            247..=254 => at += 2,
            _ => at += 1,
        }
    }
    Ok(entries)
}

/// Integer operands of a DICT entry (reals are not offsets and are skipped).
fn integers(operands: &[u8]) -> Vec<i64> {
    let mut values = Vec::new();
    let mut at = 0;
    while at < operands.len() {
        let byte = |i: usize| operands.get(at + i).copied().unwrap_or(0);
        let (value, len) = match operands[at] {
            28 => (i16::from_be_bytes([byte(1), byte(2)]) as i64, 3),
            29 => (
                i32::from_be_bytes([byte(1), byte(2), byte(3), byte(4)]) as i64,
                5,
            ),
            30 => break,
            b @ 32..=246 => (b as i64 - 139, 1),
            b @ 247..=250 => ((b as i64 - 247) * 256 + byte(1) as i64 + 108, 2),
            b @ 251..=254 => (-(b as i64 - 251) * 256 - byte(1) as i64 - 108, 2),
            _ => (0, 1),
        };
        values.push(value);
        at += len;
    }
    values
}

fn lookup(dict: &[Entry<'_>], op: u16) -> Option<Vec<i64>> {
    dict.iter()
        .find(|e| e.op == op)
        .map(|e| integers(e.operands))
}

/// A Private DICT and its local subroutines.
struct Private<'a> {
    dict: Vec<Entry<'a>>,
    subrs: Vec<&'a [u8]>,
}

fn read_private<'a>(cff: &'a [u8], font_dict: &[Entry<'_>]) -> Result<Private<'a>> {
    let Some(values) = lookup(font_dict, 18) else {
        return Ok(Private {
            dict: Vec::new(),
            subrs: Vec::new(),
        });
    };
    let [size, offset] = values[..] else {
        return Err("invalid CFF Private entry".into());
    };
    let (size, offset) = (to_offset(size)?, to_offset(offset)?);
    let bytes = cff.get(offset..offset + size).ok_or_else(truncated)?;
    let dict = read_dict(bytes)?;
    let subrs = match lookup(&dict, 19).and_then(|v| v.first().copied()) {
        Some(relative) => read_index(cff, offset + to_offset(relative)?)?.0,
        None => Vec::new(),
    };
    Ok(Private { dict, subrs })
}

fn to_offset(value: i64) -> Result<usize> {
    u32::try_from(value)
        .map(|v| v as usize)
        .map_err(|_| "negative CFF offset".to_owned())
}

/// Finds the subroutines a charstring calls.
struct Tracer<'a, 'b> {
    global: &'b [&'a [u8]],
    local: &'b [&'a [u8]],
    used_global: &'b mut BTreeSet<usize>,
    used_local: &'b mut BTreeSet<usize>,
    stack: Vec<i32>,
    stems: usize,
    work: usize,
}

impl Tracer<'_, '_> {
    /// Returns `true` once `endchar` has been reached.
    fn run(&mut self, code: &[u8], depth: usize) -> Result<bool> {
        if depth > MAX_SUBR_DEPTH {
            return Err("CFF subroutines nest too deeply".into());
        }
        let mut at = 0;
        while at < code.len() {
            self.work += 1;
            if self.work > MAX_CHARSTRING_WORK {
                return Err("CFF charstring is too long".into());
            }
            let b0 = code[at];
            let byte = |i: usize| code.get(at + i).copied().unwrap_or(0);
            match b0 {
                28 => {
                    self.push(i16::from_be_bytes([byte(1), byte(2)]) as i32)?;
                    at += 3;
                    continue;
                }
                32..=246 => self.push(b0 as i32 - 139)?,
                247..=250 => {
                    self.push((b0 as i32 - 247) * 256 + byte(1) as i32 + 108)?;
                    at += 1;
                }
                251..=254 => {
                    self.push(-(b0 as i32 - 251) * 256 - byte(1) as i32 - 108)?;
                    at += 1;
                }
                255 => {
                    self.push(i16::from_be_bytes([byte(1), byte(2)]) as i32)?;
                    at += 4;
                }
                // hstem, vstem, hstemhm, vstemhm
                1 | 3 | 18 | 23 => {
                    self.stems += self.stack.len() / 2;
                    self.stack.clear();
                }
                // hintmask, cntrmask: followed by one bit per stem
                19 | 20 => {
                    self.stems += self.stack.len() / 2;
                    self.stack.clear();
                    at += self.stems.div_ceil(8);
                }
                10 | 29 => {
                    let global = b0 == 29;
                    let subrs = if global { self.global } else { self.local };
                    let bias = match subrs.len() {
                        0..1240 => 107,
                        1240..33900 => 1131,
                        _ => 32768,
                    };
                    let index = self
                        .stack
                        .pop()
                        .and_then(|n| usize::try_from(n + bias).ok())
                        .filter(|&i| i < subrs.len())
                        .ok_or("invalid CFF subroutine number")?;
                    let code = subrs[index];
                    if global {
                        self.used_global.insert(index);
                    } else {
                        self.used_local.insert(index);
                    }
                    if self.run(code, depth + 1)? {
                        return Ok(true);
                    }
                }
                11 => return Ok(false),
                14 => {
                    if self.stack.len() >= 4 {
                        return Err("CFF accented-character (seac) glyphs are not supported".into());
                    }
                    return Ok(true);
                }
                12 => {
                    at += 1;
                    self.stack.clear();
                }
                _ => self.stack.clear(),
            }
            at += 1;
        }
        Ok(false)
    }

    fn push(&mut self, value: i32) -> Result<()> {
        if self.stack.len() >= 513 {
            return Err("CFF charstring stack overflow".into());
        }
        self.stack.push(value);
        Ok(())
    }
}

/// Glyph ID → Font DICT index, for CID-keyed fonts.
fn read_fd_select(cff: &[u8], at: usize, glyphs: usize) -> Result<Vec<u8>> {
    match cff.get(at) {
        Some(0) => Ok(cff
            .get(at + 1..at + 1 + glyphs)
            .ok_or_else(truncated)?
            .to_vec()),
        Some(3) => {
            let ranges = u16_at(cff, at + 1).ok_or_else(truncated)? as usize;
            let mut fds = vec![0u8; glyphs];
            for i in 0..ranges {
                let record = at + 3 + i * 3;
                let first = u16_at(cff, record).ok_or_else(truncated)? as usize;
                let fd = *cff.get(record + 2).ok_or_else(truncated)?;
                let next = u16_at(cff, record + 3).ok_or_else(truncated)? as usize;
                if first > next || next > glyphs {
                    return Err("invalid CFF FDSelect range".into());
                }
                fds[first..next].fill(fd);
            }
            Ok(fds)
        }
        _ => Err("unsupported CFF FDSelect format".into()),
    }
}

fn write_index<T: AsRef<[u8]>>(out: &mut Vec<u8>, entries: &[T]) {
    out.extend_from_slice(&(entries.len() as u16).to_be_bytes());
    if entries.is_empty() {
        return;
    }
    let total: usize = entries.iter().map(|e| e.as_ref().len()).sum::<usize>() + 1;
    let off_size = match total {
        0..=0xff => 1,
        0x100..=0xffff => 2,
        0x1_0000..=0xff_ffff => 3,
        _ => 4,
    };
    out.push(off_size as u8);
    let mut offset = 1u32;
    out.extend_from_slice(&offset.to_be_bytes()[4 - off_size..]);
    for entry in entries {
        offset += entry.as_ref().len() as u32;
        out.extend_from_slice(&offset.to_be_bytes()[4 - off_size..]);
    }
    for entry in entries {
        out.extend_from_slice(entry.as_ref());
    }
}

/// Integer in the fixed-width form, so offsets can be patched later.
fn put_int(out: &mut Vec<u8>, value: usize) {
    out.push(29);
    out.extend_from_slice(&(value as i32).to_be_bytes());
}

fn put_op(out: &mut Vec<u8>, op: u16) {
    if op > 0xff {
        out.push(12);
    }
    out.push(op as u8);
}

/// Copies the entries of `dict` whose operator is in `keep`.
fn copy_entries(out: &mut Vec<u8>, dict: &[Entry<'_>], keep: impl Fn(u16) -> bool) {
    for entry in dict.iter().filter(|e| keep(e.op)) {
        out.extend_from_slice(entry.operands);
        put_op(out, entry.op);
    }
}

/// Keeps the subroutines in `used` and empties the others.
fn prune<'a>(subrs: &[&'a [u8]], used: &BTreeSet<usize>) -> Vec<&'a [u8]> {
    subrs
        .iter()
        .enumerate()
        .map(|(i, code)| if used.contains(&i) { *code } else { &[][..] })
        .collect()
}

/// Subsets the bare CFF table `cff` to `gids` (which must contain 0).
/// The glyph at position `n` of the sorted set becomes glyph and CID `n`.
pub(super) fn subset(cff: &[u8], gids: &BTreeSet<u16>) -> Result<Vec<u8>> {
    if cff.first() != Some(&1) {
        return Err("unsupported CFF version".into());
    }
    let header = *cff.get(2).ok_or_else(truncated)? as usize;
    let (names, at) = read_index(cff, header)?;
    let (top_dicts, at) = read_index(cff, at)?;
    let (_strings, at) = read_index(cff, at)?;
    let (global, _) = read_index(cff, at)?;
    let top = read_dict(top_dicts.first().ok_or("CFF has no Top DICT")?)?;
    if lookup(&top, 0x0c06).is_some_and(|v| v.first() != Some(&2)) {
        return Err("only Type 2 charstrings are supported".into());
    }
    let offset_of = |op: u16| -> Result<Option<usize>> {
        lookup(&top, op)
            .and_then(|v| v.first().copied())
            .map(to_offset)
            .transpose()
    };
    let char_strings = read_index(cff, offset_of(17)?.ok_or("CFF has no CharStrings")?)?.0;

    // A name-keyed font is treated as a CID font with a single Font DICT.
    let cid_keyed = lookup(&top, 0x0c1e).is_some();
    let (font_dicts, fd_select) = if cid_keyed {
        let at = offset_of(0x0c24)?.ok_or("CID-keyed CFF has no FDArray")?;
        let font_dicts = read_index(cff, at)?
            .0
            .into_iter()
            .map(read_dict)
            .collect::<Result<Vec<_>>>()?;
        let at = offset_of(0x0c25)?.ok_or("CID-keyed CFF has no FDSelect")?;
        (font_dicts, read_fd_select(cff, at, char_strings.len())?)
    } else {
        (Vec::new(), vec![0u8; char_strings.len()])
    };

    // Trace the kept glyphs and collect the Font DICTs and subroutines in use.
    let mut privates: BTreeMap<u8, (Private<'_>, BTreeSet<usize>)> = BTreeMap::new();
    let mut used_global = BTreeSet::new();
    let mut glyphs = Vec::with_capacity(gids.len());
    let mut glyph_fds = Vec::with_capacity(gids.len());
    for &gid in gids {
        let code = *char_strings
            .get(gid as usize)
            .ok_or("glyph ID is outside the CFF CharStrings")?;
        let fd = fd_select[gid as usize];
        if let std::collections::btree_map::Entry::Vacant(slot) = privates.entry(fd) {
            let font_dict = if cid_keyed {
                font_dicts.get(fd as usize).ok_or("invalid CFF FD index")?
            } else {
                &top
            };
            slot.insert((read_private(cff, font_dict)?, BTreeSet::new()));
        }
        let (private, used_local) = privates.get_mut(&fd).ok_or("invalid CFF FD index")?;
        Tracer {
            global: &global,
            local: &private.subrs,
            used_global: &mut used_global,
            used_local,
            stack: Vec::new(),
            stems: 0,
            work: 0,
        }
        .run(code, 0)?;
        glyphs.push(code);
        glyph_fds.push(fd);
    }
    let new_fd: BTreeMap<u8, u8> = privates
        .keys()
        .enumerate()
        .map(|(new, &old)| (old, new as u8))
        .collect();

    // Sections after the global subroutines, with offsets relative to them.
    let mut body = Vec::new();
    write_index(&mut body, &prune(&global, &used_global));
    let charset_at = body.len();
    if glyphs.len() > 1 {
        // Format 2: one range, CID == glyph ID.
        body.push(2);
        body.extend_from_slice(&1u16.to_be_bytes());
        body.extend_from_slice(&((glyphs.len() - 2) as u16).to_be_bytes());
    } else {
        body.push(0);
    }
    let fd_select_at = body.len();
    body.push(0);
    body.extend(glyph_fds.iter().map(|fd| new_fd[fd]));
    let char_strings_at = body.len();
    write_index(&mut body, &glyphs);

    // Private DICTs, each followed by its local subroutines.
    let mut private_spans = Vec::with_capacity(privates.len());
    for (private, used_local) in privates.values() {
        let start = body.len();
        copy_entries(&mut body, &private.dict, |op| op != 19);
        let size;
        if private.subrs.is_empty() {
            size = body.len() - start;
        } else {
            // The Subrs offset is relative to the DICT and follows it.
            size = body.len() - start + 6;
            put_int(&mut body, size);
            put_op(&mut body, 19);
            write_index(&mut body, &prune(&private.subrs, used_local));
        }
        private_spans.push((start, size));
    }

    // FontMatrix, FontBBox, PaintType, StrokeWidth; other entries name strings.
    let keep_top = |op: u16| matches!(op, 0x0c07 | 5 | 0x0c05 | 0x0c08);
    let top_dict = |base: usize, fd_array_at: usize| {
        let mut dict = Vec::new();
        // ROS: Adobe-Identity-0, strings 391 and 392.
        put_int(&mut dict, 391);
        put_int(&mut dict, 392);
        put_int(&mut dict, 0);
        put_op(&mut dict, 0x0c1e);
        copy_entries(&mut dict, &top, keep_top);
        put_int(&mut dict, glyphs.len());
        put_op(&mut dict, 0x0c22);
        for (offset, op) in [
            (charset_at, 15),
            (char_strings_at, 17),
            (fd_array_at, 0x0c24),
            (fd_select_at, 0x0c25),
        ] {
            put_int(&mut dict, base + offset);
            put_op(&mut dict, op);
        }
        dict
    };

    let mut head = vec![1, 0, 4, 4];
    let name = names.first().copied().unwrap_or(b"HarumiSubset");
    write_index(&mut head, &[name]);
    let strings: [&[u8]; 2] = [b"Adobe", b"Identity"];
    let mut string_index = Vec::new();
    write_index(&mut string_index, &strings);

    // Offsets have a fixed width, so the sizes do not depend on their values.
    let mut measured = Vec::new();
    write_index(&mut measured, &[top_dict(0, 0)]);
    let base = head.len() + measured.len() + string_index.len();

    let fd_array_at = body.len();
    let font_dict_entries: Vec<Vec<u8>> = privates
        .keys()
        .zip(&private_spans)
        .map(|(&fd, &(start, size))| {
            let mut dict = Vec::new();
            if cid_keyed {
                // FontMatrix of the source Font DICT, if it has one.
                copy_entries(&mut dict, &font_dicts[fd as usize], |op| op == 0x0c07);
            }
            put_int(&mut dict, size);
            put_int(&mut dict, base + start);
            put_op(&mut dict, 18);
            dict
        })
        .collect();
    write_index(&mut body, &font_dict_entries);

    write_index(&mut head, &[top_dict(base, fd_array_at)]);
    head.extend_from_slice(&string_index);
    debug_assert_eq!(head.len(), base);
    head.extend_from_slice(&body);
    Ok(head)
}
