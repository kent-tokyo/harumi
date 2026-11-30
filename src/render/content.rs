//! Lenient content-stream parser.
//!
//! Viewers draw what they can of a damaged content stream: a stray `-`
//! read as a number, an unknown token skipped, an unbalanced `]` ignored.
//! lopdf's parser stops at the first such error, dropping the rest of the
//! page, so the renderer parses operations here and only hands inline
//! images (`BI … ID … EI`) to lopdf.

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Object, StringFormat};

/// Deepest array / dictionary nesting accepted in an operand.
const MAX_DEPTH: usize = 32;
/// Operands kept for one operator; extra ones are dropped (oldest first).
const MAX_OPERANDS: usize = 4096;

/// Parse `data` into operations. The flag is true when something had to
/// be skipped or repaired.
pub(crate) fn parse(data: &[u8]) -> (Vec<Operation>, bool) {
    let mut p = Parser {
        data,
        pos: 0,
        repaired: false,
    };
    let mut ops = Vec::new();
    let mut operands: Vec<Object> = Vec::new();
    loop {
        p.skip_space();
        let Some(&b) = data.get(p.pos) else {
            break;
        };
        if b == b']' || b == b')' || b == b'}' || b == b'{' {
            // Stray delimiters: skip.
            p.pos += 1;
            p.repaired = true;
            continue;
        }
        if b == b'>' {
            p.pos += if data.get(p.pos + 1) == Some(&b'>') {
                2
            } else {
                1
            };
            p.repaired = true;
            continue;
        }
        if is_regular(b) && !is_number_start(b) {
            let word = p.word();
            match word {
                b"true" => operands.push(Object::Boolean(true)),
                b"false" => operands.push(Object::Boolean(false)),
                b"null" => operands.push(Object::Null),
                b"BI" => {
                    operands.clear();
                    if let Some(op) = p.inline_image() {
                        ops.push(op);
                    }
                }
                _ => match std::str::from_utf8(word) {
                    Ok(op) => ops.push(Operation::new(op, std::mem::take(&mut operands))),
                    Err(_) => {
                        operands.clear();
                        p.repaired = true;
                    }
                },
            }
            continue;
        }
        match p.object(0) {
            Some(obj) => {
                if operands.len() >= MAX_OPERANDS {
                    operands.remove(0);
                }
                operands.push(obj);
            }
            None => {
                // Nothing parseable here: skip one byte.
                p.pos += 1;
                p.repaired = true;
            }
        }
    }
    (ops, p.repaired)
}

fn is_whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0C' | b'\0')
}

fn is_delimiter(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn is_regular(b: u8) -> bool {
    !is_whitespace(b) && !is_delimiter(b)
}

fn is_number_start(b: u8) -> bool {
    b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.')
}

struct Parser<'d> {
    data: &'d [u8],
    pos: usize,
    repaired: bool,
}

impl<'d> Parser<'d> {
    fn skip_space(&mut self) {
        while let Some(&b) = self.data.get(self.pos) {
            if is_whitespace(b) {
                self.pos += 1;
            } else if b == b'%' {
                while let Some(&c) = self.data.get(self.pos) {
                    if c == b'\r' || c == b'\n' {
                        break;
                    }
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn word(&mut self) -> &'d [u8] {
        let start = self.pos;
        while self.data.get(self.pos).is_some_and(|&b| is_regular(b)) {
            self.pos += 1;
        }
        &self.data[start..self.pos]
    }

    fn object(&mut self, depth: usize) -> Option<Object> {
        self.skip_space();
        let b = *self.data.get(self.pos)?;
        match b {
            b'/' => {
                self.pos += 1;
                Some(Object::Name(self.name()))
            }
            b'(' => {
                self.pos += 1;
                Some(Object::String(self.literal(), StringFormat::Literal))
            }
            b'<' if self.data.get(self.pos + 1) == Some(&b'<') => {
                self.pos += 2;
                (depth < MAX_DEPTH).then(|| Object::Dictionary(self.dict(depth + 1)))
            }
            b'<' => {
                self.pos += 1;
                Some(Object::String(self.hex(), StringFormat::Hexadecimal))
            }
            b'[' => {
                self.pos += 1;
                if depth >= MAX_DEPTH {
                    return None;
                }
                let mut items = Vec::new();
                loop {
                    self.skip_space();
                    match self.data.get(self.pos) {
                        None => break,
                        Some(b']') => {
                            self.pos += 1;
                            break;
                        }
                        Some(&c) if is_regular(c) && !is_number_start(c) => {
                            // A keyword inside an array: booleans and null
                            // are values; anything else ends the array
                            // (the operator is read next).
                            let start = self.pos;
                            match self.word() {
                                b"true" => items.push(Object::Boolean(true)),
                                b"false" => items.push(Object::Boolean(false)),
                                b"null" => items.push(Object::Null),
                                _ => {
                                    self.pos = start;
                                    self.repaired = true;
                                    break;
                                }
                            }
                        }
                        Some(_) => match self.object(depth + 1) {
                            Some(o) => items.push(o),
                            None => {
                                self.pos += 1;
                                self.repaired = true;
                            }
                        },
                    }
                }
                Some(Object::Array(items))
            }
            _ if is_number_start(b) => Some(self.number()),
            _ => None,
        }
    }

    /// A number, read leniently: `-` or `.` alone is 0, repeated signs and
    /// a second decimal point end the number.
    fn number(&mut self) -> Object {
        let start = self.pos;
        while self
            .data
            .get(self.pos)
            .is_some_and(|&b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.'))
        {
            self.pos += 1;
        }
        let raw = &self.data[start..self.pos];
        let mut negative = false;
        let mut i = 0;
        while i < raw.len() && matches!(raw[i], b'+' | b'-') {
            negative ^= raw[i] == b'-';
            i += 1;
        }
        let mut int: i64 = 0;
        let mut frac = 0f64;
        let mut scale = 1f64;
        let mut real = false;
        let mut ok = true;
        let mut digits = 0;
        while i < raw.len() {
            if raw[i].is_ascii_digit() {
                digits += 1;
            }
            match raw[i] {
                d @ b'0'..=b'9' if !real => {
                    int = int.saturating_mul(10).saturating_add(i64::from(d - b'0'));
                }
                d @ b'0'..=b'9' => {
                    scale /= 10.0;
                    frac += f64::from(d - b'0') * scale;
                }
                b'.' if !real => real = true,
                _ => {
                    ok = false;
                    break;
                }
            }
            i += 1;
        }
        if !ok || digits == 0 {
            self.repaired = true;
        }
        let sign = if negative { -1 } else { 1 };
        if real {
            Object::Real(((int as f64 + frac) * sign as f64) as f32)
        } else {
            Object::Integer(int * sign)
        }
    }

    fn name(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(&b) = self.data.get(self.pos) {
            if !is_regular(b) {
                break;
            }
            if b == b'#'
                && let (Some(h), Some(l)) = (
                    self.data
                        .get(self.pos + 1)
                        .and_then(|c| (*c as char).to_digit(16)),
                    self.data
                        .get(self.pos + 2)
                        .and_then(|c| (*c as char).to_digit(16)),
                )
            {
                out.push((h * 16 + l) as u8);
                self.pos += 3;
                continue;
            }
            out.push(b);
            self.pos += 1;
        }
        out
    }

    fn literal(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut depth = 1usize;
        while let Some(&b) = self.data.get(self.pos) {
            self.pos += 1;
            match b {
                b'(' => {
                    depth += 1;
                    out.push(b);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return out;
                    }
                    out.push(b);
                }
                b'\\' => {
                    let Some(&e) = self.data.get(self.pos) else {
                        break;
                    };
                    self.pos += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\r' => {
                            if self.data.get(self.pos) == Some(&b'\n') {
                                self.pos += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut v = u32::from(e - b'0');
                            for _ in 0..2 {
                                match self.data.get(self.pos) {
                                    Some(&d @ b'0'..=b'7') => {
                                        v = v * 8 + u32::from(d - b'0');
                                        self.pos += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(v as u8);
                        }
                        other => out.push(other),
                    }
                }
                _ => out.push(b),
            }
        }
        self.repaired = true;
        out
    }

    fn hex(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut hi: Option<u8> = None;
        while let Some(&b) = self.data.get(self.pos) {
            self.pos += 1;
            if b == b'>' {
                break;
            }
            let Some(v) = (b as char).to_digit(16) else {
                if !is_whitespace(b) {
                    self.repaired = true;
                }
                continue;
            };
            match hi.take() {
                Some(h) => out.push(h << 4 | v as u8),
                None => hi = Some(v as u8),
            }
        }
        if let Some(h) = hi {
            out.push(h << 4);
        }
        out
    }

    fn dict(&mut self, depth: usize) -> Dictionary {
        let mut dict = Dictionary::new();
        loop {
            self.skip_space();
            match self.data.get(self.pos) {
                None => break,
                Some(b'>') => {
                    self.pos += if self.data.get(self.pos + 1) == Some(&b'>') {
                        2
                    } else {
                        1
                    };
                    break;
                }
                Some(b'/') => {
                    self.pos += 1;
                    let key = self.name();
                    self.skip_space();
                    let value = match self.data.get(self.pos) {
                        Some(&c) if is_regular(c) && !is_number_start(c) => match self.word() {
                            b"true" => Object::Boolean(true),
                            b"false" => Object::Boolean(false),
                            _ => Object::Null,
                        },
                        _ => self.object(depth).unwrap_or(Object::Null),
                    };
                    dict.set(key, value);
                }
                Some(_) => {
                    // Not a key: skip a token.
                    self.repaired = true;
                    if self.object(depth).is_none() {
                        let before = self.pos;
                        self.word();
                        if self.pos == before {
                            self.pos += 1;
                        }
                    }
                }
            }
        }
        dict
    }

    /// `BI` was read: hand `BI … EI` to lopdf, which knows the inline image
    /// abbreviations and data length rules.
    fn inline_image(&mut self) -> Option<Operation> {
        let start = self.pos;
        let data = self.data;
        // Find `ID` (as a keyword) after the image dictionary.
        let mut i = start;
        let id = loop {
            if i + 2 > data.len() {
                self.pos = data.len();
                self.repaired = true;
                return None;
            }
            if &data[i..i + 2] == b"ID"
                && data.get(i.wrapping_sub(1)).is_none_or(|&b| !is_regular(b))
                && data.get(i + 2).is_none_or(|&b| is_whitespace(b))
            {
                break i;
            }
            i += 1;
        };
        // Candidate `EI` ends: after white space, followed by white space or
        // the end. Try each until lopdf accepts the slice.
        let mut j = id + 3;
        while j + 2 <= data.len() {
            if &data[j..j + 2] == b"EI"
                && is_whitespace(data[j - 1])
                && data.get(j + 2).is_none_or(|&b| is_whitespace(b))
            {
                let mut slice = b"BI ".to_vec();
                slice.extend_from_slice(&data[start..j + 2]);
                slice.push(b'\n');
                if let Ok(content) = Content::decode(&slice)
                    && let Some(op) = content.operations.into_iter().next()
                    && op.operator == "BI"
                {
                    self.pos = j + 2;
                    return Some(op);
                }
            }
            j += 1;
        }
        self.pos = data.len();
        self.repaired = true;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(s: &str) -> Vec<(String, Vec<Object>)> {
        parse(s.as_bytes())
            .0
            .into_iter()
            .map(|o| (o.operator, o.operands))
            .collect()
    }

    #[test]
    fn stray_minus_is_zero() {
        let o = ops("BT [(v)-(e)-4(l)]TJ ET");
        assert_eq!(o.len(), 3);
        assert_eq!(o[1].0, "TJ");
        let Object::Array(a) = &o[1].1[0] else {
            panic!()
        };
        assert_eq!(a.len(), 5);
        assert_eq!(a[1], Object::Integer(0));
    }

    #[test]
    fn matches_plain_syntax() {
        let o =
            ops("q 1 0 0 1 10.5 -2 cm /F1 12 Tf (a\\(b\\)) Tj <414> Tj /P <</MCID 3>> BDC EMC Q");
        let names: Vec<&str> = o.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["q", "cm", "Tf", "Tj", "Tj", "BDC", "EMC", "Q"]);
        assert_eq!(o[1].1[4], Object::Real(10.5));
        assert_eq!(
            o[3].1[0],
            Object::String(b"a(b)".to_vec(), StringFormat::Literal)
        );
        assert_eq!(
            o[4].1[0],
            Object::String(vec![0x41, 0x40], StringFormat::Hexadecimal)
        );
    }

    #[test]
    fn garbage_is_skipped() {
        let o = ops("0 0 m ] 10 10 l } S");
        let names: Vec<&str> = o.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["m", "l", "S"]);
    }

    #[test]
    fn inline_image_goes_through_lopdf() {
        let o = ops("q BI /W 1 /H 1 /BPC 8 /CS /G ID A EI Q");
        let names: Vec<&str> = o.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["q", "BI", "Q"]);
        assert!(matches!(o[1].1.first(), Some(Object::Stream(_))));
    }
}
