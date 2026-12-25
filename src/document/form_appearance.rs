//! Appearance streams (`/AP /N`) for filled form fields, so that viewers
//! and printers show the value without rebuilding it themselves.

use std::collections::BTreeMap;
use std::fmt::Write;

use lopdf::{Dictionary, Object, ObjectId, Stream};

use super::form_tree::{inherited, resolve};
use super::helpers::{acroform_dict, lopdf_string_to_rust};

/// Marks a stream made here: the renderer keeps it even when the form asks
/// for appearances to be rebuilt.
pub(crate) const MARKER: &str = "HarumiAP";

/// Field flag: multiline text (`/Ff` bit 13).
const FF_MULTILINE: i64 = 1 << 12;
/// Field flag: password text (`/Ff` bit 14).
const FF_PASSWORD: i64 = 1 << 13;
/// Field flag: combo box (`/Ff` bit 18).
const FF_COMBO: i64 = 1 << 17;
/// Field flag: comb text (`/Ff` bit 25).
const FF_COMB: i64 = 1 << 24;

const MAX_CHARS: usize = 32_768;
const MAX_LINES: usize = 1_000;
const MAX_OPTIONS: usize = 10_000;
/// Most bytes of option text read from one `/Opt`: every entry may refer to
/// the same large string.
const MAX_OPTION_BYTES: usize = 1 << 20;
/// Longest `/DA` read.
const MAX_DA: usize = 4096;
const MIN_AUTO_SIZE: f32 = 4.0;
const LINE_HEIGHT: f32 = 1.15;

/// A font an appearance can write text with.
pub(super) struct TextFont {
    pub(super) name: Vec<u8>,
    pub(super) id: ObjectId,
    /// Character → (code, advance in 1/1000 em).
    pub(super) glyphs: BTreeMap<char, (u16, f32)>,
    /// Whether codes are two bytes (composite font).
    pub(super) two_byte: bool,
}

impl TextFont {
    pub(super) fn covers(&self, text: &str) -> bool {
        text.chars()
            .all(|c| c.is_control() || self.glyphs.contains_key(&c))
    }

    fn width(&self, text: &str) -> f32 {
        text.chars()
            .filter_map(|c| self.glyphs.get(&c))
            .map(|g| g.1)
            .sum::<f32>()
            / 1000.0
    }

    fn hex(&self, text: &str) -> String {
        let mut s = String::from("<");
        for (code, _) in text.chars().filter_map(|c| self.glyphs.get(&c)) {
            let _ = if self.two_byte {
                write!(s, "{code:04X}")
            } else {
                write!(s, "{code:02X}")
            };
        }
        s.push('>');
        s
    }
}

/// What a text or choice field shows.
pub(super) enum Shown {
    Text(String),
    /// Every option of a list box, and which ones are selected.
    List {
        options: Vec<String>,
        selected: Vec<usize>,
    },
}

impl Shown {
    pub(super) fn texts(&self) -> Vec<&str> {
        match self {
            Shown::Text(t) => vec![t],
            Shown::List { options, .. } => options.iter().map(String::as_str).collect(),
        }
    }
}

/// The options of a choice field as (export value, display value).
pub(super) fn options(doc: &lopdf::Document, field: &Dictionary) -> Vec<(String, String)> {
    let Some(Object::Array(opt)) = inherited(doc, field, b"Opt") else {
        return Vec::new();
    };
    let mut left = MAX_OPTION_BYTES;
    let mut text = |o: &Object| {
        let o = resolve(doc, o)?;
        left = left.checked_sub(o.as_str().ok()?.len())?;
        lopdf_string_to_rust(o)
    };
    let mut out = Vec::new();
    for o in opt.iter().take(MAX_OPTIONS) {
        let entry = match resolve(doc, o) {
            Some(Object::Array(pair)) if pair.len() >= 2 => text(&pair[0]).zip(text(&pair[1])),
            _ => text(o).map(|t| (t.clone(), t)),
        };
        // Stop at the first unreadable entry, so that indices stay true.
        let Some(entry) = entry else {
            break;
        };
        out.push(entry);
    }
    out
}

/// What the field shows once `value` is its `/V`.
pub(super) fn shown_value(
    doc: &lopdf::Document,
    field: &Dictionary,
    choice: bool,
    flags: i64,
    value: &str,
) -> Shown {
    let value: String = value.chars().take(MAX_CHARS).collect();
    if choice {
        let opts = options(doc, field);
        let selected = opts.iter().position(|(export, _)| *export == value);
        if flags & FF_COMBO == 0 && !opts.is_empty() {
            return Shown::List {
                options: opts.into_iter().map(|(_, display)| display).collect(),
                selected: selected.into_iter().collect(),
            };
        }
        return Shown::Text(selected.map_or(value, |i| opts[i].1.clone()));
    }
    if flags & FF_PASSWORD != 0 {
        return Shown::Text("*".repeat(value.chars().count()));
    }
    Shown::Text(value)
}

fn number(doc: &lopdf::Document, obj: &Object) -> Option<f32> {
    let n = resolve(doc, obj)?.as_float().ok()?;
    n.is_finite().then_some(n)
}

fn numbers(doc: &lopdf::Document, obj: &Object) -> Option<Vec<f32>> {
    resolve(doc, obj)?
        .as_array()
        .ok()?
        .iter()
        .map(|o| number(doc, o))
        .collect()
}

fn sub_dict<'a>(doc: &'a lopdf::Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> {
    resolve(doc, d.get(key).ok()?)?.as_dict().ok()
}

/// A colour operator for a 1, 3 or 4 component `/MK` colour.
fn colour(doc: &lopdf::Document, mk: &Dictionary, key: &[u8], stroke: bool) -> Option<String> {
    let c = numbers(doc, mk.get(key).ok()?)?;
    let op = match c.len() {
        1 => "g",
        3 => "rg",
        4 => "k",
        _ => return None,
    };
    let mut s = String::new();
    for v in &c {
        let _ = write!(s, "{v} ");
    }
    s.push_str(&if stroke {
        op.to_uppercase()
    } else {
        op.to_owned()
    });
    Some(s)
}

/// The widget's own coordinate space and frame.
struct Frame {
    w: f32,
    h: f32,
    matrix: [f32; 4],
    /// Background and border drawing.
    content: String,
    border: f32,
}

fn frame(doc: &lopdf::Document, widget: &Dictionary, round: bool) -> Option<Frame> {
    let r = numbers(doc, widget.get(b"Rect").ok()?).filter(|r| r.len() >= 4)?;
    let (mut w, mut h) = ((r[2] - r[0]).abs(), (r[3] - r[1]).abs());
    if !(w > 0.0 && h > 0.0 && w < 1e5 && h < 1e5) {
        return None;
    }
    let mk = sub_dict(doc, widget, b"MK");
    let turn = mk
        .and_then(|m| m.get(b"R").ok())
        .and_then(|o| number(doc, o))
        .map_or(0, |r| (r as i64).rem_euclid(360));
    let matrix = match turn {
        90 => [0.0, 1.0, -1.0, 0.0],
        180 => [-1.0, 0.0, 0.0, -1.0],
        270 => [0.0, -1.0, 1.0, 0.0],
        _ => [1.0, 0.0, 0.0, 1.0],
    };
    if turn == 90 || turn == 270 {
        std::mem::swap(&mut w, &mut h);
    }
    let mut content = String::new();
    let background = mk.and_then(|m| colour(doc, m, b"BG", false));
    let border_colour = mk.and_then(|m| colour(doc, m, b"BC", true));
    let border = if border_colour.is_some() {
        sub_dict(doc, widget, b"BS")
            .and_then(|bs| bs.get(b"W").ok())
            .and_then(|o| number(doc, o))
            .or_else(|| numbers(doc, widget.get(b"Border").ok()?)?.get(2).copied())
            .unwrap_or(1.0)
            .clamp(0.0, w.min(h) / 2.0)
    } else {
        0.0
    };
    let shape = |content: &mut String, inset: f32, op: &str| {
        if round {
            circle(
                content,
                w / 2.0,
                h / 2.0,
                (w.min(h) / 2.0 - inset).max(0.0),
                op,
            );
        } else {
            let _ = writeln!(
                content,
                "{inset} {inset} {} {} re {op}",
                w - 2.0 * inset,
                h - 2.0 * inset
            );
        }
    };
    if let Some(c) = background {
        let _ = writeln!(content, "{c}");
        shape(&mut content, 0.0, "f");
    }
    if let Some(c) = border_colour
        && border > 0.0
    {
        let _ = writeln!(content, "{c} {border} w");
        shape(&mut content, border / 2.0, "S");
    }
    Some(Frame {
        w,
        h,
        matrix,
        content,
        border,
    })
}

fn circle(out: &mut String, cx: f32, cy: f32, r: f32, op: &str) {
    let k = r * 0.5523;
    let _ = writeln!(
        out,
        "{} {cy} m {} {} {} {} {cx} {} c {} {} {} {} {} {cy} c {} {} {} {} {cx} {} c {} {} {} {} {} {cy} c h {op}",
        cx + r,
        cx + r,
        cy + k,
        cx + k,
        cy + r,
        cy + r,
        cx - k,
        cy + r,
        cx - r,
        cy + k,
        cx - r,
        cx - r,
        cy - k,
        cx - k,
        cy - r,
        cy - r,
        cx + k,
        cy - r,
        cx + r,
        cy - k,
        cx + r,
    );
}

fn form_xobject(frame: &Frame, content: String, resources: Dictionary) -> Stream {
    let mut d = Dictionary::new();
    d.set("Type", Object::Name(b"XObject".to_vec()));
    d.set("Subtype", Object::Name(b"Form".to_vec()));
    d.set(
        "BBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            crate::pdf_real(frame.w),
            crate::pdf_real(frame.h),
        ]),
    );
    let [a, b, c, e] = frame.matrix;
    if a != 1.0 {
        d.set(
            "Matrix",
            Object::Array(
                [a, b, c, e, 0.0, 0.0]
                    .into_iter()
                    .map(crate::pdf_real)
                    .collect(),
            ),
        );
    }
    d.set("Resources", Object::Dictionary(resources));
    d.set(MARKER, Object::Boolean(true));
    Stream::new(d, content.into_bytes())
}

/// The font name, size and colour operator of the field's `/DA`.
pub(super) fn default_appearance(
    doc: &lopdf::Document,
    widget: &Dictionary,
) -> (Option<Vec<u8>>, f32, String) {
    let da = inherited(doc, widget, b"DA")
        .or_else(|| {
            acroform_dict(doc)
                .and_then(|f| f.get(b"DA").ok())
                .and_then(|o| resolve(doc, o))
        })
        .filter(|o| o.as_str().is_ok_and(|s| s.len() <= MAX_DA))
        .and_then(lopdf_string_to_rust)
        .unwrap_or_default();
    let tokens: Vec<&str> = da.split_ascii_whitespace().take(64).collect();
    let (mut font, mut size, mut colour) = (None, 0.0, String::from("0 g"));
    for (i, token) in tokens.iter().enumerate() {
        let args = match *token {
            "Tf" if i >= 2 => {
                font = tokens[i - 2]
                    .strip_prefix('/')
                    .map(|n| n.as_bytes().to_vec());
                size = tokens[i - 1]
                    .parse::<f32>()
                    .ok()
                    .filter(|s| s.is_finite() && *s > 0.0)
                    .map_or(0.0, |s| s.min(1000.0));
                continue;
            }
            "g" => 1,
            "rg" => 3,
            "k" => 4,
            _ => continue,
        };
        let Some(start) = i.checked_sub(args) else {
            continue;
        };
        if tokens[start..i]
            .iter()
            .all(|t| t.parse::<f32>().is_ok_and(f32::is_finite))
        {
            colour = tokens[start..=i].join(" ");
        }
    }
    (font, size, colour)
}

/// The dictionary of the font the widget's `/DA` names, from the widget's,
/// the field's or the form's `/DR`.
pub(super) fn resource_font<'a>(
    doc: &'a lopdf::Document,
    widget: &'a Dictionary,
    name: &[u8],
) -> Option<&'a Object> {
    let find = |dr: &'a Object| -> Option<&'a Object> {
        let dr = resolve(doc, dr)?.as_dict().ok()?;
        sub_dict(doc, dr, b"Font")?.get(name).ok()
    };
    inherited(doc, widget, b"DR")
        .and_then(find)
        .or_else(|| find(acroform_dict(doc)?.get(b"DR").ok()?))
}

/// The characters a simple font can show, or `None` when its codes cannot
/// be relied on (subset, symbolic or composite fonts).
pub(super) fn simple_font_glyphs(
    doc: &lopdf::Document,
    font: &Dictionary,
) -> Option<BTreeMap<char, (u16, f32)>> {
    if !matches!(
        font.get(b"Subtype").and_then(Object::as_name),
        Ok(b"Type1" | b"MMType1" | b"TrueType")
    ) {
        return None;
    }
    let base = font.get(b"BaseFont").and_then(Object::as_name).ok()?;
    // A subset may lack any glyph the old value did not use.
    if base.get(6) == Some(&b'+') {
        return None;
    }
    let std = std::str::from_utf8(base)
        .ok()
        .and_then(crate::std_metrics::StdFont::from_base_font);
    if std.is_some_and(|s| s.is_symbolic()) {
        return None;
    }
    let encoding = font.get(b"Encoding").ok().and_then(|o| resolve(doc, o));
    let mut differences: BTreeMap<u8, &[u8]> = BTreeMap::new();
    let base_encoding = match encoding {
        Some(Object::Name(n)) => Some(n.as_slice()),
        Some(Object::Dictionary(d)) => {
            if let Some(Object::Array(diffs)) =
                d.get(b"Differences").ok().and_then(|o| resolve(doc, o))
            {
                let mut code = 0i64;
                for obj in diffs {
                    match obj {
                        Object::Integer(n) => code = (*n).clamp(0, 256),
                        Object::Name(n) => {
                            if let Ok(c) = u8::try_from(code) {
                                differences.insert(c, n);
                            }
                            code = (code + 1).min(256);
                        }
                        _ => {}
                    }
                }
            }
            d.get(b"BaseEncoding").and_then(Object::as_name).ok()
        }
        _ => None,
    };
    let win_ansi = base_encoding == Some(b"WinAnsiEncoding");
    let first = font
        .get(b"FirstChar")
        .ok()
        .and_then(|o| number(doc, o))
        .unwrap_or(0.0) as i64;
    let widths = font
        .get(b"Widths")
        .ok()
        .and_then(|o| resolve(doc, o))
        .and_then(|o| o.as_array().ok());
    if widths.is_none() && std.is_none() {
        return None;
    }
    let mut glyphs = BTreeMap::new();
    for code in 32..=255u8 {
        let ch = match differences.get(&code) {
            Some(name) => crate::extract::glyph_name_to_char(name),
            None if win_ansi => crate::extract::WIN_ANSI_ENCODING[usize::from(code)],
            None => (code < 127).then(|| char::from(code)),
        };
        let Some(ch) = ch else {
            continue;
        };
        let width = widths
            .and_then(|w| w.get(usize::try_from(i64::from(code) - first).ok()?))
            .and_then(|o| number(doc, o))
            .or_else(|| std?.width_for_char(ch).map(f32::from))
            .unwrap_or(500.0);
        glyphs.entry(ch).or_insert((u16::from(code), width));
    }
    Some(glyphs)
}

/// Splits `text` into lines no wider than `max` ems. Breaks at spaces, and
/// anywhere inside CJK text or a word longer than a line.
fn wrap(font: &TextFont, text: &str, max: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.replace("\r\n", "\n").split(['\r', '\n']) {
        let mut line = String::new();
        let mut width = 0.0;
        // Byte offset just after the last place the line may break.
        let mut brk = 0;
        for c in paragraph.chars() {
            let w = font.glyphs.get(&c).map_or(0.0, |g| g.1 / 1000.0);
            if c >= '\u{2e80}' {
                brk = line.len();
            }
            if width + w > max && !line.is_empty() && c != ' ' {
                let rest = if brk > 0 {
                    line.split_off(brk)
                } else {
                    String::new()
                };
                lines.push(line.trim_end().to_owned());
                line = rest;
                width = font.width(&line);
                brk = 0;
            }
            line.push(c);
            width += w;
            if c == ' ' || c >= '\u{2e80}' {
                brk = line.len();
            }
            if lines.len() >= MAX_LINES {
                return lines;
            }
        }
        lines.push(line);
    }
    lines
}

/// The appearance of a text or choice widget. `None` when the widget has no
/// area to draw in.
pub(super) fn text_appearance(
    doc: &lopdf::Document,
    widget: &Dictionary,
    font: &TextFont,
    shown: &Shown,
    flags: i64,
    choice: bool,
) -> Option<Stream> {
    let mut frame = frame(doc, widget, false)?;
    let (w, h, border) = (frame.w, frame.h, frame.border);
    let (_, da_size, colour) = default_appearance(doc, widget);
    let q = inherited(doc, widget, b"Q")
        .or_else(|| acroform_dict(doc)?.get(b"Q").ok())
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0);
    let pad = border.max(1.0) + 1.0;
    let avail = (w - 2.0 * pad).max(1.0);
    let align = |text_width: f32| match q {
        1 => (w - text_width) / 2.0,
        2 => w - pad - text_width,
        _ => pad,
    };
    let fit_one_line = |text: &str| {
        if da_size > 0.0 {
            return da_size;
        }
        let size = ((h - 2.0 * border) * 0.66).min(12.0);
        let width = font.width(text);
        size.min(if width > 0.0 { avail / width } else { size })
            .max(MIN_AUTO_SIZE)
    };
    let name = String::from_utf8_lossy(&font.name).into_owned();
    let mut out = std::mem::take(&mut frame.content);
    let _ = writeln!(
        out,
        "/Tx BMC\nq {border} {border} {} {} re W n",
        (w - 2.0 * border).max(0.0),
        (h - 2.0 * border).max(0.0)
    );
    let text_line = |out: &mut String, size: f32, x: f32, y: f32, text: &str| {
        let _ = writeln!(
            out,
            "BT /{name} {size} Tf {colour} {x} {y} Td {} Tj ET",
            font.hex(text)
        );
    };
    let max_len = inherited(doc, widget, b"MaxLen")
        .and_then(|o| o.as_i64().ok())
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| (1..=MAX_CHARS).contains(n));
    match shown {
        Shown::List { options, selected } => {
            let size = if da_size > 0.0 {
                da_size
            } else {
                12.0_f32.min(h * 0.66).max(MIN_AUTO_SIZE)
            };
            let step = size * LINE_HEIGHT;
            let visible = (((h - 2.0 * border) / step).floor() as usize).max(1);
            let top = selected
                .first()
                .map_or(0, |&i| (i + 1).saturating_sub(visible));
            for (row, (i, option)) in options
                .iter()
                .enumerate()
                .skip(top)
                .take(visible)
                .enumerate()
            {
                let y = h - border - step * (row + 1) as f32;
                if selected.contains(&i) {
                    let _ = writeln!(
                        out,
                        "0.6 0.756 0.855 rg {border} {y} {} {step} re f",
                        w - 2.0 * border
                    );
                }
                text_line(&mut out, size, pad, y + size * 0.25, option);
            }
        }
        Shown::Text(value) if !choice && flags & FF_MULTILINE != 0 => {
            let (size, lines) = if da_size > 0.0 {
                (da_size, wrap(font, value, avail / da_size))
            } else {
                let mut size = 12.0;
                loop {
                    let lines = wrap(font, value, avail / size);
                    let fits = lines.len() as f32 * size * LINE_HEIGHT <= h - 2.0 * border;
                    if fits || size <= MIN_AUTO_SIZE {
                        break (size, lines);
                    }
                    size -= 0.5;
                }
            };
            let mut y = h - pad - size * 0.8;
            for line in &lines {
                if y < -size {
                    break;
                }
                text_line(&mut out, size, align(font.width(line) * size), y, line);
                y -= size * LINE_HEIGHT;
            }
        }
        Shown::Text(value) => {
            let value = value.split(['\r', '\n']).next().unwrap_or("");
            let comb = max_len.filter(|_| {
                !choice && flags & FF_COMB != 0 && flags & (FF_MULTILINE | FF_PASSWORD) == 0
            });
            if let Some(cells) = comb {
                let cell = w / cells as f32;
                let size = if da_size > 0.0 {
                    da_size
                } else {
                    (h * 0.66).min(cell * 1.2).clamp(MIN_AUTO_SIZE, 12.0)
                };
                let count = value.chars().count().min(cells);
                let first = match q {
                    1 => (cells - count) / 2,
                    2 => cells - count,
                    _ => 0,
                };
                let y = (h - size) / 2.0 + size * 0.22;
                for (i, c) in value.chars().take(cells).enumerate() {
                    let c = c.to_string();
                    let x = cell * (first + i) as f32 + (cell - font.width(&c) * size) / 2.0;
                    text_line(&mut out, size, x, y, &c);
                }
            } else {
                let size = fit_one_line(value);
                let y = (h - size) / 2.0 + size * 0.22;
                text_line(&mut out, size, align(font.width(value) * size), y, value);
            }
        }
    }
    out.push_str("Q\nEMC\n");
    let mut fonts = Dictionary::new();
    fonts.set(font.name.clone(), Object::Reference(font.id));
    let mut resources = Dictionary::new();
    resources.set("Font", Object::Dictionary(fonts));
    Some(form_xobject(&frame, out, resources))
}

/// The on or off appearance of a check box or radio button that has none.
pub(super) fn button_appearance(
    doc: &lopdf::Document,
    widget: &Dictionary,
    radio: bool,
    on: bool,
) -> Option<Stream> {
    let mut frame = frame(doc, widget, radio)?;
    let (w, h) = (frame.w, frame.h);
    let mut out = std::mem::take(&mut frame.content);
    if on {
        let (_, _, colour) = default_appearance(doc, widget);
        let side = w.min(h);
        let (cx, cy) = (w / 2.0, h / 2.0);
        if radio {
            let _ = writeln!(out, "{colour}");
            circle(&mut out, cx, cy, side * 0.25, "f");
        } else {
            let stroke = colour
                .rsplit_once(' ')
                .map(|(args, op)| format!("{args} {}", op.to_uppercase()))
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "{stroke} {} w {} {} m {} {} l {} {} l S",
                side * 0.12,
                cx - side * 0.3,
                cy,
                cx - side * 0.08,
                cy - side * 0.22,
                cx + side * 0.3,
                cy + side * 0.25,
            );
        }
    }
    Some(form_xobject(&frame, out, Dictionary::new()))
}
