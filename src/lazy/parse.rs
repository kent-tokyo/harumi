//! A small PDF object parser for reading objects out of byte ranges.
//!
//! lopdf's own parser is private, so incremental loading parses indirect
//! objects, cross-reference tables and trailers itself. Every routine
//! reports [`Parse::Incomplete`] when it runs off the end of the buffer, so
//! the caller can read a larger range and try again.

use lopdf::{Dictionary, Object, ObjectId, StringFormat};

/// Deepest array / dictionary nesting accepted.
const MAX_NESTING: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Parse {
    /// The buffer ended before the object did.
    Incomplete,
    /// The bytes are not a valid object.
    Invalid,
}

pub(crate) type PResult<T> = std::result::Result<T, Parse>;

pub(crate) struct Parser<'a> {
    pub(crate) buf: &'a [u8],
    pub(crate) pos: usize,
}

fn is_white(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\0')
}

fn is_delim(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

impl<'a> Parser<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn peek(&self) -> PResult<u8> {
        self.buf.get(self.pos).copied().ok_or(Parse::Incomplete)
    }

    /// Skip whitespace and comments.
    pub(crate) fn skip_ws(&mut self) {
        while let Some(&b) = self.buf.get(self.pos) {
            if is_white(b) {
                self.pos += 1;
            } else if b == b'%' {
                while let Some(&c) = self.buf.get(self.pos) {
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

    /// A bare keyword or number token (regular characters up to a delimiter).
    pub(crate) fn token(&mut self) -> PResult<&'a [u8]> {
        self.skip_ws();
        let start = self.pos;
        while let Some(&b) = self.buf.get(self.pos) {
            if is_white(b) || is_delim(b) {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return Err(if self.pos >= self.buf.len() {
                Parse::Incomplete
            } else {
                Parse::Invalid
            });
        }
        // A token touching the end of the buffer may continue past it.
        if self.pos >= self.buf.len() {
            return Err(Parse::Incomplete);
        }
        Ok(&self.buf[start..self.pos])
    }

    /// The next regular-character token, possibly empty, and whether it
    /// reaches the end of the buffer (so it may continue past it).
    fn raw_token(&mut self) -> (&'a [u8], bool) {
        self.skip_ws();
        let start = self.pos;
        while let Some(&b) = self.buf.get(self.pos) {
            if is_white(b) || is_delim(b) {
                break;
            }
            self.pos += 1;
        }
        (&self.buf[start..self.pos], self.pos >= self.buf.len())
    }

    pub(crate) fn expect_keyword(&mut self, kw: &[u8]) -> PResult<()> {
        if self.token()? == kw {
            Ok(())
        } else {
            Err(Parse::Invalid)
        }
    }

    pub(crate) fn integer(&mut self) -> PResult<i64> {
        let t = self.token()?;
        std::str::from_utf8(t)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(Parse::Invalid)
    }

    /// Whether the next token is `kw`, without consuming anything.
    pub(crate) fn at_keyword(&mut self, kw: &[u8]) -> bool {
        let save = self.pos;
        let hit = self.token().is_ok_and(|t| t == kw);
        self.pos = save;
        hit
    }

    pub(crate) fn object(&mut self) -> PResult<Object> {
        self.object_at(0)
    }

    fn object_at(&mut self, depth: usize) -> PResult<Object> {
        if depth > MAX_NESTING {
            return Err(Parse::Invalid);
        }
        self.skip_ws();
        match self.peek()? {
            b'/' => Ok(Object::Name(self.name()?)),
            b'(' => self.literal_string(),
            b'<' => {
                if self.buf.get(self.pos + 1) == Some(&b'<') {
                    Ok(Object::Dictionary(self.dictionary_at(depth)?))
                } else if self.pos + 1 >= self.buf.len() {
                    Err(Parse::Incomplete)
                } else {
                    self.hex_string()
                }
            }
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_ws();
                    if self.peek()? == b']' {
                        self.pos += 1;
                        return Ok(Object::Array(items));
                    }
                    items.push(self.object_at(depth + 1)?);
                }
            }
            _ => self.number_or_keyword(),
        }
    }

    pub(crate) fn dictionary(&mut self) -> PResult<Dictionary> {
        self.skip_ws();
        if self.peek()? != b'<' || self.buf.get(self.pos + 1) != Some(&b'<') {
            return Err(if self.pos + 1 >= self.buf.len() {
                Parse::Incomplete
            } else {
                Parse::Invalid
            });
        }
        self.dictionary_at(0)
    }

    fn dictionary_at(&mut self, depth: usize) -> PResult<Dictionary> {
        self.pos += 2;
        let mut dict = Dictionary::new();
        loop {
            self.skip_ws();
            match self.peek()? {
                b'>' => {
                    if self.buf.get(self.pos + 1).ok_or(Parse::Incomplete)? == &b'>' {
                        self.pos += 2;
                        return Ok(dict);
                    }
                    return Err(Parse::Invalid);
                }
                b'/' => {
                    let key = self.name()?;
                    let value = self.object_at(depth + 1)?;
                    dict.set(key, value);
                }
                _ => return Err(Parse::Invalid),
            }
        }
    }

    fn name(&mut self) -> PResult<Vec<u8>> {
        self.pos += 1; // '/'
        let mut out = Vec::new();
        loop {
            let Some(&b) = self.buf.get(self.pos) else {
                return Err(Parse::Incomplete);
            };
            if is_white(b) || is_delim(b) {
                return Ok(out);
            }
            if b == b'#' {
                let hex = self
                    .buf
                    .get(self.pos + 1..self.pos + 3)
                    .ok_or(Parse::Incomplete)?;
                match std::str::from_utf8(hex)
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                {
                    Some(v) => {
                        out.push(v);
                        self.pos += 3;
                        continue;
                    }
                    None => out.push(b),
                }
            } else {
                out.push(b);
            }
            self.pos += 1;
        }
    }

    fn literal_string(&mut self) -> PResult<Object> {
        self.pos += 1; // '('
        let mut out = Vec::new();
        let mut level = 1usize;
        loop {
            let b = self.peek()?;
            self.pos += 1;
            match b {
                b'(' => {
                    level += 1;
                    out.push(b);
                }
                b')' => {
                    level -= 1;
                    if level == 0 {
                        return Ok(Object::String(out, StringFormat::Literal));
                    }
                    out.push(b);
                }
                b'\\' => {
                    let e = self.peek()?;
                    self.pos += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\r' => {
                            if self.buf.get(self.pos) == Some(&b'\n') {
                                self.pos += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut v = (e - b'0') as u32;
                            for _ in 0..2 {
                                match self.buf.get(self.pos) {
                                    Some(&d @ b'0'..=b'7') => {
                                        v = v * 8 + (d - b'0') as u32;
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
    }

    fn hex_string(&mut self) -> PResult<Object> {
        self.pos += 1; // '<'
        let mut digits = Vec::new();
        loop {
            let b = self.peek()?;
            self.pos += 1;
            match b {
                b'>' => break,
                b if is_white(b) => {}
                b if b.is_ascii_hexdigit() => digits.push(b),
                _ => return Err(Parse::Invalid),
            }
        }
        if digits.len() % 2 == 1 {
            digits.push(b'0');
        }
        let bytes = digits
            .chunks(2)
            .map(|c| {
                let h = |d: u8| (d as char).to_digit(16).unwrap_or(0) as u8;
                h(c[0]) << 4 | h(c[1])
            })
            .collect();
        Ok(Object::String(bytes, StringFormat::Hexadecimal))
    }

    fn number_or_keyword(&mut self) -> PResult<Object> {
        let t = self.token()?;
        match t {
            b"true" => return Ok(Object::Boolean(true)),
            b"false" => return Ok(Object::Boolean(false)),
            b"null" => return Ok(Object::Null),
            _ => {}
        }
        let s = std::str::from_utf8(t).map_err(|_| Parse::Invalid)?;
        if let Ok(i) = s.parse::<i64>() {
            // `n g R` is a reference.
            let save = self.pos;
            if (0..=u32::MAX as i64).contains(&i) {
                let (g_tok, g_end) = self.raw_token();
                let g = std::str::from_utf8(g_tok)
                    .ok()
                    .and_then(|g| g.parse::<i64>().ok());
                match g {
                    // A number cut off by the buffer end may be a generation.
                    Some(_) if g_end => return Err(Parse::Incomplete),
                    Some(g) if (0..=65535).contains(&g) => {
                        let (r, r_end) = self.raw_token();
                        if r == b"R" && !r_end {
                            return Ok(Object::Reference((i as u32, g as u16)));
                        }
                        if r_end && (r.is_empty() || b"R".starts_with(r)) {
                            return Err(Parse::Incomplete);
                        }
                    }
                    None if g_end && g_tok.is_empty() => {
                        // Nothing but whitespace after the number so far.
                        return Err(Parse::Incomplete);
                    }
                    _ => {}
                }
            }
            self.pos = save;
            return Ok(Object::Integer(i));
        }
        // Reals, including forms like `.5`, `-.5` and `4.`.
        s.parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Object::Real)
            .ok_or(Parse::Invalid)
    }
}

/// Header of an indirect object, `n g obj`, and its value. For a stream,
/// `stream_data` is where the data starts.
pub(crate) struct IndirectHead {
    pub(crate) id: ObjectId,
    pub(crate) value: Object,
    pub(crate) stream_data: Option<usize>,
}

/// Parse `n g obj <value>` and, when a dictionary is followed by `stream`,
/// locate the stream data (the caller reads `/Length` bytes from there).
pub(crate) fn indirect_head(buf: &[u8]) -> PResult<IndirectHead> {
    let mut p = Parser::new(buf);
    let num = p.integer()?;
    let gen_ = p.integer()?;
    p.expect_keyword(b"obj")?;
    let value = p.object()?;
    let id = (
        u32::try_from(num).map_err(|_| Parse::Invalid)?,
        u16::try_from(gen_).map_err(|_| Parse::Invalid)?,
    );
    let mut stream_data = None;
    if matches!(value, Object::Dictionary(_)) {
        p.skip_ws();
        if p.at_keyword(b"stream") {
            p.token()?;
            // The keyword is followed by CRLF or LF (a lone CR is tolerated).
            match buf.get(p.pos) {
                Some(b'\r') => {
                    p.pos += 1;
                    if buf.get(p.pos) == Some(&b'\n') {
                        p.pos += 1;
                    }
                }
                Some(b'\n') => p.pos += 1,
                Some(_) => {}
                None => return Err(Parse::Incomplete),
            }
            stream_data = Some(p.pos);
        }
    }
    Ok(IndirectHead {
        id,
        value,
        stream_data,
    })
}

/// Offset of the last `startxref` value in a file tail.
pub(crate) fn startxref(tail: &[u8]) -> Option<u64> {
    let at = tail.windows(9).rposition(|w| w == b"startxref")?;
    let mut p = Parser::new(&tail[at + 9..]);
    let v = p.integer().ok().or_else(|| {
        // The number may be the last token of the file.
        let s = std::str::from_utf8(&tail[at + 9..]).ok()?;
        s.split_whitespace().next()?.parse().ok()
    })?;
    u64::try_from(v).ok()
}

/// One cross-reference entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum XrefEntry {
    Free,
    InFile { offset: u64, generation: u16 },
    InStream { stream: u32, index: u32 },
}

/// A classic `xref` table followed by `trailer << … >>`.
pub(crate) fn xref_table(buf: &[u8]) -> PResult<(Vec<(u32, XrefEntry)>, Dictionary)> {
    let mut p = Parser::new(buf);
    p.expect_keyword(b"xref")?;
    let mut entries = Vec::new();
    loop {
        if p.at_keyword(b"trailer") {
            p.token()?;
            let trailer = p.dictionary()?;
            return Ok((entries, trailer));
        }
        let start = p.integer()?;
        let count = p.integer()?;
        if start < 0 || !(0..=10_000_000).contains(&count) {
            return Err(Parse::Invalid);
        }
        for i in 0..count {
            let offset = p.integer()?;
            let generation = p.integer()?;
            let kind = p.token()?;
            let num = u32::try_from(start + i).map_err(|_| Parse::Invalid)?;
            let entry = match kind {
                b"n" if offset > 0 => XrefEntry::InFile {
                    offset: offset as u64,
                    generation: generation.clamp(0, 65535) as u16,
                },
                b"n" | b"f" => XrefEntry::Free,
                _ => return Err(Parse::Invalid),
            };
            entries.push((num, entry));
        }
    }
}

/// Entries of a decoded cross-reference stream.
pub(crate) fn xref_stream_entries(dict: &Dictionary, data: &[u8]) -> Option<Vec<(u32, XrefEntry)>> {
    let ints = |key: &[u8]| -> Option<Vec<i64>> {
        dict.get(key)
            .ok()?
            .as_array()
            .ok()?
            .iter()
            .map(|o| o.as_i64().ok())
            .collect()
    };
    let w = ints(b"W").filter(|w| w.len() == 3 && w.iter().all(|v| (0..=8).contains(v)))?;
    let size = dict.get(b"Size").ok()?.as_i64().ok()?;
    let index = ints(b"Index").unwrap_or_else(|| vec![0, size]);
    let row = (w[0] + w[1] + w[2]) as usize;
    if row == 0 {
        return None;
    }
    let field = |bytes: &[u8]| bytes.iter().fold(0u64, |acc, &b| acc << 8 | b as u64);
    let mut out = Vec::new();
    let mut rows = data.chunks_exact(row);
    for pair in index.chunks(2) {
        let [start, count] = pair else { break };
        for i in 0..*count {
            let Some(r) = rows.next() else {
                return Some(out);
            };
            let (a, rest) = r.split_at(w[0] as usize);
            let (b, c) = rest.split_at(w[1] as usize);
            let kind = if w[0] == 0 { 1 } else { field(a) };
            let num = u32::try_from(start + i).ok()?;
            let entry = match kind {
                0 => XrefEntry::Free,
                1 => XrefEntry::InFile {
                    offset: field(b),
                    generation: field(c).min(65535) as u16,
                },
                2 => XrefEntry::InStream {
                    stream: u32::try_from(field(b)).ok()?,
                    index: u32::try_from(field(c)).ok()?,
                },
                _ => continue,
            };
            out.push((num, entry));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(s: &str) -> Object {
        // Objects in a file are always followed by more tokens (`endobj`).
        let s = format!("{s} endobj");
        let mut p = Parser::new(s.as_bytes());
        p.object().unwrap()
    }

    #[test]
    fn parses_objects() {
        assert_eq!(obj("42 "), Object::Integer(42));
        assert_eq!(obj("-.5 "), Object::Real(-0.5));
        assert_eq!(obj("12 0 R "), Object::Reference((12, 0)));
        assert_eq!(obj("/A#20B "), Object::Name(b"A B".to_vec()));
        assert_eq!(
            obj("(a\\(b\\) \\101\\\nc) "),
            Object::String(b"a(b) Ac".to_vec(), StringFormat::Literal)
        );
        assert_eq!(
            obj("<48 6> "),
            Object::String(b"H`".to_vec(), StringFormat::Hexadecimal)
        );
        let d = obj("<</Type/Page/Kids[1 0 R 2 0 R]/N null/B true>> ");
        let d = d.as_dict().unwrap();
        assert_eq!(d.get(b"Type").unwrap(), &Object::Name(b"Page".to_vec()));
        assert_eq!(d.get(b"Kids").unwrap().as_array().unwrap().len(), 2);
        assert_eq!(d.get(b"B").unwrap(), &Object::Boolean(true));
    }

    #[test]
    fn reports_incomplete_input() {
        let mut p = Parser::new(b"<</Type/Pa");
        assert_eq!(p.object().unwrap_err(), Parse::Incomplete);
        let mut p = Parser::new(b"[1 2");
        assert_eq!(p.object().unwrap_err(), Parse::Incomplete);
        assert!(matches!(indirect_head(b"3 0 obj"), Err(Parse::Incomplete)));
    }

    #[test]
    fn parses_indirect_streams_and_xref() {
        let h = indirect_head(b"7 0 obj\n<</Length 3>>\nstream\r\nabc\nendstream endobj").unwrap();
        assert_eq!(h.id, (7, 0));
        assert_eq!(h.stream_data, Some(30));
        let table = b"xref\n0 2\n0000000000 65535 f \n0000000017 00000 n \ntrailer\n<</Size 2/Root 1 0 R>>\nstartxref";
        let (entries, trailer) = xref_table(table).unwrap();
        assert_eq!(
            entries[1].1,
            XrefEntry::InFile {
                offset: 17,
                generation: 0
            }
        );
        assert!(trailer.get(b"Root").is_ok());
        assert_eq!(startxref(b"...startxref\n1234\n%%EOF\n"), Some(1234));
    }
}
