//! Content stream tokenizer.

#[derive(Debug)]
pub(super) enum Token<'a> {
    HexStr(Vec<u8>),
    LitStr(Vec<u8>),
    Name(Vec<u8>),
    Number(f32),
    Keyword(&'a [u8]),
    Array(Vec<Token<'a>>),
}

/// Tokenize a PDF content stream.  Returns `(token, byte_offset)` pairs where
/// `byte_offset` is the index of the first byte of that token in `input`.
/// Keyword offsets are used by `parse_content_stream` to populate
/// `TextFragment::source_op_start` / `source_op_end`.
pub(super) fn tokenize(input: &[u8]) -> Vec<(Token<'_>, usize)> {
    // Roughly one token per five bytes in real content streams.
    let mut tokens = Vec::with_capacity(input.len() / 5);
    let mut i = 0;

    while i < input.len() {
        let b = input[i];

        if is_pdf_whitespace(b) {
            i += 1;
            continue;
        }
        if b == b'%' {
            while i < input.len() && input[i] != b'\r' && input[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'<' {
            let tok_start = i;
            if i + 1 < input.len() && input[i + 1] == b'<' {
                // Dictionary literal — skip until >>
                i += 2;
                while i + 1 < input.len() && !(input[i] == b'>' && input[i + 1] == b'>') {
                    i += 1;
                }
                if i + 1 < input.len() {
                    i += 2;
                }
                continue;
            }
            // Hex string
            i += 1;
            let start = i;
            while i < input.len() && input[i] != b'>' {
                i += 1;
            }
            let hex = &input[start..i];
            if i < input.len() {
                i += 1;
            }
            tokens.push((Token::HexStr(decode_hex_bytes(hex)), tok_start));
            continue;
        }
        if b == b'/' {
            let tok_start = i;
            i += 1;
            let start = i;
            while i < input.len() && !is_pdf_whitespace(input[i]) && !is_pdf_delimiter(input[i]) {
                i += 1;
            }
            tokens.push((Token::Name(input[start..i].to_vec()), tok_start));
            continue;
        }
        if b == b'[' {
            let tok_start = i;
            i += 1;
            let (arr, consumed) = parse_array_tokens(&input[i..]);
            i += consumed;
            tokens.push((Token::Array(arr), tok_start));
            continue;
        }
        if b == b']' {
            i += 1;
            continue;
        }
        if b == b'(' {
            let tok_start = i;
            let (bytes, end_i) = parse_literal_string(input, i + 1);
            i = end_i;
            tokens.push((Token::LitStr(bytes), tok_start));
            continue;
        }

        // Number or keyword
        let start = i;
        while i < input.len() && !is_pdf_whitespace(input[i]) && !is_pdf_delimiter(input[i]) {
            i += 1;
        }
        let word = &input[start..i];
        if word.is_empty() {
            i += 1;
            continue;
        }
        if let Some(n) = parse_number(word)
            && n.is_finite()
        {
            tokens.push((Token::Number(n), start));
            continue;
        }
        tokens.push((Token::Keyword(word), start));
        if word == b"ID" {
            // The bytes of an inline image are not content: read as tokens,
            // a `(` among them would swallow the operators that follow.
            i = inline_image_end(input, i + 1);
        }
    }

    tokens
}

/// Where the `EI` that closes inline image data begins: the first one set off
/// by white space and followed by text rather than more image bytes.
fn inline_image_end(input: &[u8], start: usize) -> usize {
    (start..input.len().saturating_sub(1))
        .find(|&i| {
            input[i..].starts_with(b"EI")
                && is_pdf_whitespace(input[i - 1])
                && input.get(i + 2).is_none_or(|&b| is_pdf_whitespace(b))
                && input[i + 2..]
                    .iter()
                    .take(32)
                    .all(|&b| b.is_ascii_graphic() || is_pdf_whitespace(b))
        })
        .unwrap_or(input.len())
}

/// `word` as an `f32`. Operators are rejected on their first byte, without
/// running the float parser; the words it accepts that start otherwise
/// (`inf`, `nan`) are not finite and no operand.
fn parse_number(word: &[u8]) -> Option<f32> {
    if !matches!(word.first(), Some(b'0'..=b'9' | b'+' | b'-' | b'.')) {
        return None;
    }
    std::str::from_utf8(word).ok()?.parse().ok()
}

/// Expand PDF shorthand text-showing operators into the existing text path.
/// `\'` is `T*` + `Tj`; `\"` sets `Tw`/`Tc`, then performs `T*` + `Tj`.
pub(super) fn expand_quote_operators(tokens: Vec<(Token<'_>, usize)>) -> Vec<(Token<'_>, usize)> {
    let has_quote = tokens
        .iter()
        .any(|(t, _)| matches!(t, Token::Keyword(b"'" | b"\"")));
    if !has_quote {
        return tokens;
    }
    let mut expanded = Vec::with_capacity(tokens.len());
    for (token, position) in tokens {
        let Token::Keyword(keyword) = &token else {
            expanded.push((token, position));
            continue;
        };
        if *keyword == b"'" {
            if let Some((string, string_position)) = expanded.pop() {
                expanded.push((Token::Keyword(b"T*"), position));
                expanded.push((string, string_position));
                expanded.push((Token::Keyword(b"Tj"), position));
            } else {
                expanded.push((token, position));
            }
        } else if *keyword == b"\"" {
            let Some((string, string_position)) = expanded.pop() else {
                expanded.push((token, position));
                continue;
            };
            let Some((character_spacing, character_position)) = expanded.pop() else {
                expanded.push((string, string_position));
                expanded.push((token, position));
                continue;
            };
            let Some((word_spacing, word_position)) = expanded.pop() else {
                expanded.push((character_spacing, character_position));
                expanded.push((string, string_position));
                expanded.push((token, position));
                continue;
            };
            expanded.push((word_spacing, word_position));
            expanded.push((Token::Keyword(b"Tw"), position));
            expanded.push((character_spacing, character_position));
            expanded.push((Token::Keyword(b"Tc"), position));
            expanded.push((Token::Keyword(b"T*"), position));
            expanded.push((string, string_position));
            expanded.push((Token::Keyword(b"Tj"), position));
        } else {
            expanded.push((token, position));
        }
    }
    expanded
}

pub(super) fn parse_array_tokens(input: &[u8]) -> (Vec<Token<'_>>, usize) {
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < input.len() {
        let b = input[i];
        if is_pdf_whitespace(b) {
            i += 1;
            continue;
        }
        if b == b']' {
            i += 1;
            return (tokens, i);
        }
        if b == b'<' && (i + 1 >= input.len() || input[i + 1] != b'<') {
            i += 1;
            let start = i;
            while i < input.len() && input[i] != b'>' {
                i += 1;
            }
            let hex = &input[start..i];
            if i < input.len() {
                i += 1;
            }
            tokens.push(Token::HexStr(decode_hex_bytes(hex)));
            continue;
        }
        if b == b'(' {
            let (bytes, end_i) = parse_literal_string(input, i + 1);
            i = end_i;
            tokens.push(Token::LitStr(bytes));
            continue;
        }
        // Number or other
        let start = i;
        while i < input.len() && !is_pdf_whitespace(input[i]) && !is_pdf_delimiter(input[i]) {
            i += 1;
        }
        let word = &input[start..i];
        if word.is_empty() {
            i += 1;
            continue;
        }
        if let Some(n) = parse_number(word) {
            tokens.push(Token::Number(n));
        }
        // Non-numeric token in array — skip
    }

    (tokens, i)
}

/// Parse a PDF literal string starting at `i` (the character after the opening `(`).
/// Returns (decoded_bytes, new_i) where new_i points past the closing `)`.
pub(crate) fn parse_literal_string(input: &[u8], mut i: usize) -> (Vec<u8>, usize) {
    let mut depth = 1i32;
    let mut out = Vec::new();

    while i < input.len() && depth > 0 {
        match input[i] {
            b'\\' => {
                i += 1;
                if i >= input.len() {
                    break;
                }
                match input[i] {
                    b'n' => {
                        out.push(b'\n');
                        i += 1;
                    }
                    b'r' => {
                        out.push(b'\r');
                        i += 1;
                    }
                    b't' => {
                        out.push(b'\t');
                        i += 1;
                    }
                    b'b' => {
                        out.push(0x08);
                        i += 1;
                    }
                    b'f' => {
                        out.push(0x0C);
                        i += 1;
                    }
                    b'\\' => {
                        out.push(b'\\');
                        i += 1;
                    }
                    b'(' => {
                        out.push(b'(');
                        i += 1;
                    }
                    b')' => {
                        out.push(b')');
                        i += 1;
                    }
                    b'\r' => {
                        // Line continuation: \<CR> or \<CR><LF>
                        i += 1;
                        if i < input.len() && input[i] == b'\n' {
                            i += 1;
                        }
                    }
                    b'\n' => {
                        i += 1;
                    } // \<LF> line continuation
                    d @ b'0'..=b'7' => {
                        // Octal escape: 1–3 digits
                        let mut val = (d - b'0') as u16;
                        i += 1;
                        let mut count = 1;
                        while count < 3 && i < input.len() && (b'0'..=b'7').contains(&input[i]) {
                            val = val * 8 + (input[i] - b'0') as u16;
                            i += 1;
                            count += 1;
                        }
                        out.push((val & 0xFF) as u8);
                    }
                    _ => {
                        out.push(input[i]);
                        i += 1;
                    }
                }
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
                i += 1;
            }
            b')' => {
                depth -= 1;
                if depth > 0 {
                    out.push(b')');
                }
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    (out, i)
}

pub(crate) fn decode_hex_bytes(hex: &[u8]) -> Vec<u8> {
    fn digit(b: u8) -> Option<u8> {
        (b as char).to_digit(16).map(|d| d as u8)
    }
    // A pair that is not two hex digits is dropped; "+F" reads as 0x0F, as
    // `u8::from_str_radix` does.
    fn pair(high: u8, low: u8) -> Option<u8> {
        let low = digit(low)?;
        match digit(high) {
            Some(high) => Some(high << 4 | low),
            None => (high == b'+').then_some(low),
        }
    }
    let mut out = Vec::with_capacity(hex.len().div_ceil(2));
    let mut digits = hex.iter().copied().filter(|&b| !is_pdf_whitespace(b));
    while let Some(high) = digits.next() {
        out.extend(pair(high, digits.next().unwrap_or(b'0')));
    }
    out
}

pub(crate) fn is_pdf_whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0C | 0x00)
}

pub(crate) fn is_pdf_delimiter(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}
