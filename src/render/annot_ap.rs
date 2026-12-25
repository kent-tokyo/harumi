//! Appearances for annotations that carry no `/AP` stream (or form fields
//! that ask the viewer to build one with `/NeedAppearances`).
//!
//! Like Pdfium and pdf.js, the common kinds are drawn from their
//! dictionary: shapes (`Square`, `Circle`, `Line`, `Polygon`, `PolyLine`,
//! `Ink`), text markup (`Highlight`, `Underline`, `StrikeOut`, `Squiggly`),
//! the `Text` note icon, `FreeText` and the values of text, choice and
//! check box fields. The result is a content stream in default user space.

use std::fmt::Write;
use std::sync::OnceLock;

use lopdf::{Dictionary, Object};
use tiny_skia::BlendMode;

use super::obj::{Res, num, num_array};

/// A generated appearance.
pub(crate) struct Generated<'a> {
    pub(crate) content: String,
    /// Resources the content refers to (`/DR` of the form, or the built-in
    /// set with `/Helv` and `/ZaDb`).
    pub(crate) resources: &'a Dictionary,
    pub(crate) alpha: f32,
    pub(crate) blend: BlendMode,
}

/// Most points read from `/InkList`, `/Vertices` or `/QuadPoints`.
const MAX_POINTS: usize = 100_000;

/// Field flag: radio button (`/Ff` bit 16).
const FF_RADIO: i64 = 1 << 15;
/// Field flag: push button (`/Ff` bit 17).
const FF_PUSH: i64 = 1 << 16;
/// Field flag: multiline text (`/Ff` bit 13).
const FF_MULTILINE: i64 = 1 << 12;
/// Field flag: password text (`/Ff` bit 14).
const FF_PASSWORD: i64 = 1 << 13;

/// Built-in resources: Helvetica and ZapfDingbats.
fn builtin() -> &'static Dictionary {
    static RES: OnceLock<Dictionary> = OnceLock::new();
    RES.get_or_init(|| {
        let font = |base: &str, enc: Option<&str>| {
            let mut d = Dictionary::new();
            d.set("Type", Object::Name(b"Font".to_vec()));
            d.set("Subtype", Object::Name(b"Type1".to_vec()));
            d.set("BaseFont", Object::Name(base.as_bytes().to_vec()));
            if let Some(e) = enc {
                d.set("Encoding", Object::Name(e.as_bytes().to_vec()));
            }
            Object::Dictionary(d)
        };
        let mut fonts = Dictionary::new();
        fonts.set("Helv", font("Helvetica", Some("WinAnsiEncoding")));
        fonts.set("ZaDb", font("ZapfDingbats", None));
        let mut res = Dictionary::new();
        res.set("Font", Object::Dictionary(fonts));
        res
    })
}

/// Build an appearance for `annot`, or `None` when its kind is not one
/// that viewers generate (or it would draw nothing).
pub(crate) fn generate<'a>(
    res: &Res<'a>,
    annot: &'a Dictionary,
    acroform: Option<&'a Dictionary>,
) -> Option<Generated<'a>> {
    let subtype = annot.get(b"Subtype").ok().and_then(|o| res.name(o))?;
    let rect = rect(res, annot)?;
    let alpha = annot
        .get(b"CA")
        .ok()
        .and_then(|o| num(res, o))
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    let mut g = Generated {
        content: String::new(),
        resources: builtin(),
        alpha,
        blend: BlendMode::SourceOver,
    };
    let stroke = color(res, annot, b"C");
    let fill = color(res, annot, b"IC");
    let width = border_width(res, annot);
    let out = &mut g.content;
    match subtype {
        b"Square" | b"Circle" => {
            if stroke.is_none() && fill.is_none() {
                return None;
            }
            let mut r = rect;
            // /RD insets the drawn shape from /Rect.
            if let Some(rd) = annot
                .get(b"RD")
                .ok()
                .and_then(|o| num_array(res, o))
                .filter(|v| v.len() >= 4)
            {
                r = [r[0] + rd[0], r[1] + rd[3], r[2] - rd[2], r[3] - rd[1]];
            }
            let stroked = stroke.is_some() && width > 0.0;
            let h = if stroked { width / 2.0 } else { 0.0 };
            let r = [r[0] + h, r[1] + h, r[2] - h, r[3] - h];
            if r[2] <= r[0] || r[3] <= r[1] {
                return None;
            }
            set_colors(out, stroke, fill, width);
            dash(out, res, annot);
            if subtype == b"Square" {
                let _ = writeln!(out, "{} {} {} {} re", r[0], r[1], r[2] - r[0], r[3] - r[1]);
            } else {
                ellipse(out, r);
            }
            paint(out, stroked, fill.is_some(), true);
        }
        b"Line" => {
            let l = annot
                .get(b"L")
                .ok()
                .and_then(|o| num_array(res, o))
                .filter(|v| v.len() >= 4)?;
            stroke?;
            set_colors(out, stroke, None, width);
            dash(out, res, annot);
            let _ = writeln!(out, "{} {} m {} {} l S", l[0], l[1], l[2], l[3]);
        }
        b"Polygon" | b"PolyLine" => {
            let v = points(res, annot, b"Vertices")?;
            if v.len() < 4 {
                return None;
            }
            let closed = subtype == b"Polygon";
            let filled = closed && fill.is_some();
            if stroke.is_none() && !filled {
                return None;
            }
            set_colors(out, stroke, fill.filter(|_| closed), width);
            dash(out, res, annot);
            polyline(out, &v);
            paint(out, stroke.is_some() && width > 0.0, filled, closed);
        }
        b"Ink" => {
            let lists = annot
                .get(b"InkList")
                .ok()
                .and_then(|o| res.resolve(o))
                .and_then(|o| o.as_array().ok())?;
            stroke?;
            set_colors(out, stroke, None, width.max(0.0));
            out.push_str("1 J 1 j\n");
            let mut total = 0;
            for list in lists {
                let Some(v) = num_array(res, list) else {
                    continue;
                };
                total += v.len();
                if total > MAX_POINTS || v.len() < 2 {
                    continue;
                }
                polyline(out, &v);
                if v.len() == 2 {
                    let _ = writeln!(out, "{} {} l", v[0], v[1]);
                }
                out.push_str("S\n");
            }
        }
        b"Highlight" | b"Underline" | b"StrikeOut" | b"Squiggly" => {
            let q = points(res, annot, b"QuadPoints")?;
            let c = stroke?;
            for quad in q.as_chunks::<8>().0 {
                markup(out, subtype, quad, c);
            }
            if subtype == b"Highlight" {
                g.blend = BlendMode::Multiply;
            }
        }
        b"Text" => note_icon(out, rect, stroke.unwrap_or([1.0, 1.0, 0.0])),
        b"FreeText" => free_text(res, annot, rect, acroform, &mut g)?,
        b"Widget" => widget(res, annot, rect, acroform, &mut g)?,
        _ => return None,
    }
    (!g.content.is_empty()).then_some(g)
}

/// Whether a widget with an appearance should still be rebuilt (the form
/// asks for it with `/NeedAppearances`). Only text and choice values are,
/// since their appearance is what goes stale.
pub(crate) fn needs_rebuild(res: &Res, annot: &Dictionary, acroform: Option<&Dictionary>) -> bool {
    let Some(form) = acroform else {
        return false;
    };
    let need = form
        .get(b"NeedAppearances")
        .ok()
        .and_then(|o| res.resolve(o))
        .and_then(|o| o.as_bool().ok())
        .unwrap_or(false);
    // Appearances harumi made for filled fields are already current.
    let own = annot
        .get(b"AP")
        .ok()
        .and_then(|o| res.dict(o))
        .and_then(|ap| ap.get(b"N").ok())
        .and_then(|o| res.resolve(o))
        .and_then(|o| o.as_stream().ok())
        .is_some_and(|s| {
            s.dict
                .has(crate::document::form_appearance::MARKER.as_bytes())
        });
    need && !own
        && annot.get(b"Subtype").ok().and_then(|o| res.name(o)) == Some(b"Widget")
        && matches!(
            inherited(res, annot, b"FT").and_then(|o| res.name(o)),
            Some(b"Tx" | b"Ch")
        )
}

fn rect(res: &Res, annot: &Dictionary) -> Option<[f32; 4]> {
    let r = annot
        .get(b"Rect")
        .ok()
        .and_then(|o| num_array(res, o))
        .filter(|v| v.len() >= 4)?;
    let r = [
        r[0].min(r[2]),
        r[1].min(r[3]),
        r[0].max(r[2]),
        r[1].max(r[3]),
    ];
    r.iter().all(|v| v.is_finite()).then_some(r)
}

/// An RGB colour from a `/C`-style array (empty array → none).
fn color(res: &Res, dict: &Dictionary, key: &[u8]) -> Option<[f32; 3]> {
    let v = num_array(res, dict.get(key).ok()?)?;
    let c = |x: f32| x.clamp(0.0, 1.0);
    match v.len() {
        1 => Some([c(v[0]); 3]),
        3 => Some([c(v[0]), c(v[1]), c(v[2])]),
        4 => {
            let k = c(v[3]);
            Some([
                (1.0 - c(v[0])) * (1.0 - k),
                (1.0 - c(v[1])) * (1.0 - k),
                (1.0 - c(v[2])) * (1.0 - k),
            ])
        }
        _ => None,
    }
}

/// Border width: `/BS /W`, else `/Border [h v w]`, else 1.
fn border_width(res: &Res, annot: &Dictionary) -> f32 {
    if let Some(bs) = annot.get(b"BS").ok().and_then(|o| res.dict(o)) {
        if let Some(w) = bs.get(b"W").ok().and_then(|o| num(res, o)) {
            return w.max(0.0);
        }
        return 1.0;
    }
    if let Some(b) = annot
        .get(b"Border")
        .ok()
        .and_then(|o| num_array(res, o))
        .filter(|v| v.len() >= 3)
    {
        return b[2].max(0.0);
    }
    1.0
}

/// A dashed border (`/BS << /S /D /D [...] >>`).
fn dash(out: &mut String, res: &Res, annot: &Dictionary) {
    let Some(bs) = annot.get(b"BS").ok().and_then(|o| res.dict(o)) else {
        return;
    };
    if bs.get(b"S").ok().and_then(|o| res.name(o)) != Some(b"D") {
        return;
    }
    let d = bs
        .get(b"D")
        .ok()
        .and_then(|o| num_array(res, o))
        .filter(|v| !v.is_empty() && v.iter().all(|x| *x >= 0.0) && v.iter().any(|x| *x > 0.0))
        .unwrap_or_else(|| vec![3.0]);
    out.push('[');
    for x in d.iter().take(16) {
        let _ = write!(out, "{x} ");
    }
    out.push_str("] 0 d\n");
}

fn set_colors(out: &mut String, stroke: Option<[f32; 3]>, fill: Option<[f32; 3]>, width: f32) {
    if let Some(c) = stroke {
        let _ = writeln!(out, "{} {} {} RG {width} w", c[0], c[1], c[2]);
    }
    if let Some(c) = fill {
        let _ = writeln!(out, "{} {} {} rg", c[0], c[1], c[2]);
    }
}

fn paint(out: &mut String, stroke: bool, fill: bool, closed: bool) {
    out.push_str(match (stroke, fill) {
        (true, true) => "b\n",
        (false, true) => "f\n",
        (true, false) if closed => "s\n",
        (true, false) => "S\n",
        (false, false) => "n\n",
    });
}

fn points(res: &Res, annot: &Dictionary, key: &[u8]) -> Option<Vec<f32>> {
    let v = num_array(res, annot.get(key).ok()?)?;
    (v.len() <= MAX_POINTS && v.iter().all(|x| x.is_finite())).then_some(v)
}

fn polyline(out: &mut String, v: &[f32]) {
    for (i, p) in v.as_chunks::<2>().0.iter().enumerate() {
        let _ = writeln!(out, "{} {} {}", p[0], p[1], if i == 0 { "m" } else { "l" });
    }
}

/// An ellipse inscribed in `r`, from four Bézier quarter arcs.
fn ellipse(out: &mut String, r: [f32; 4]) {
    const K: f32 = 0.552_284_8;
    let (cx, cy) = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
    let (rx, ry) = ((r[2] - r[0]) / 2.0, (r[3] - r[1]) / 2.0);
    let (kx, ky) = (rx * K, ry * K);
    let _ = writeln!(out, "{} {cy} m", cx + rx);
    let _ = writeln!(
        out,
        "{} {} {} {} {cx} {} c",
        cx + rx,
        cy + ky,
        cx + kx,
        cy + ry,
        cy + ry
    );
    let _ = writeln!(
        out,
        "{} {} {} {} {} {cy} c",
        cx - kx,
        cy + ry,
        cx - rx,
        cy + ky,
        cx - rx
    );
    let _ = writeln!(
        out,
        "{} {} {} {} {cx} {} c",
        cx - rx,
        cy - ky,
        cx - kx,
        cy - ry,
        cy - ry
    );
    let _ = writeln!(
        out,
        "{} {} {} {} {} {cy} c h",
        cx + kx,
        cy - ry,
        cx + rx,
        cy - ky,
        cx + rx
    );
}

/// One quadrilateral of a text markup annotation. `QuadPoints` lists the
/// top edge first (x1 y1 x2 y2), then the bottom edge (x3 y3 x4 y4).
fn markup(out: &mut String, kind: &[u8], q: &[f32], c: [f32; 3]) {
    let (tl, tr, bl, br) = ((q[0], q[1]), (q[2], q[3]), (q[4], q[5]), (q[6], q[7]));
    let height = ((tl.0 - bl.0).powi(2) + (tl.1 - bl.1).powi(2)).sqrt();
    if !(height.is_finite() && height > 0.0) {
        return;
    }
    let lerp =
        |a: (f32, f32), b: (f32, f32), t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
    match kind {
        b"Highlight" => {
            let _ = writeln!(
                out,
                "{} {} {} rg {} {} m {} {} l {} {} l {} {} l f",
                c[0], c[1], c[2], tl.0, tl.1, tr.0, tr.1, br.0, br.1, bl.0, bl.1
            );
        }
        b"Underline" | b"StrikeOut" => {
            let t = if kind == b"Underline" {
                1.0 / 14.0
            } else {
                0.5
            };
            let (a, b) = (lerp(bl, tl, t), lerp(br, tr, t));
            let _ = writeln!(
                out,
                "{} {} {} RG {} w {} {} m {} {} l S",
                c[0],
                c[1],
                c[2],
                height / 14.0,
                a.0,
                a.1,
                b.0,
                b.1
            );
        }
        _ => {
            // Squiggly: a zigzag along the bottom sixth.
            let len = ((br.0 - bl.0).powi(2) + (br.1 - bl.1).powi(2)).sqrt();
            let step = height / 6.0;
            let n = ((len / step).ceil() as usize).clamp(1, 10_000);
            let _ = writeln!(out, "{} {} {} RG {} w", c[0], c[1], c[2], height / 24.0);
            for i in 0..=n {
                let base = lerp(bl, br, i as f32 / n as f32);
                let up = if i % 2 == 0 { 0.0 } else { 1.0 / 6.0 };
                let p = (base.0 + (tl.0 - bl.0) * up, base.1 + (tl.1 - bl.1) * up);
                let _ = writeln!(out, "{} {} {}", p.0, p.1, if i == 0 { "m" } else { "l" });
            }
            out.push_str("S\n");
        }
    }
}

/// The default `Note` icon of a `Text` annotation: a 20 × 20 speech bubble
/// standing on the bottom-left corner of `/Rect` (as Pdfium places it),
/// filled with `/C`.
fn note_icon(out: &mut String, r: [f32; 4], c: [f32; 3]) {
    let (x, y) = (r[0], r[1]);
    let p = |px: f32, py: f32| format!("{} {}", x + px, y + py);
    let _ = writeln!(
        out,
        "0.8 w 0 G {} {} {} rg\n{} m {} l {} l {} l {} l {} l {} l h b",
        c[0],
        c[1],
        c[2],
        p(0.5, 19.5),
        p(19.5, 19.5),
        p(19.5, 5.0),
        p(12.0, 5.0),
        p(9.0, 0.5),
        p(9.0, 5.0),
        p(0.5, 5.0),
    );
    for (i, end) in [16.5f32, 16.5, 16.5, 12.5].iter().enumerate() {
        let ly = 16.0 - 3.2 * i as f32;
        let _ = writeln!(out, "{} m {} l S", p(3.5, ly), p(*end, ly));
    }
}

/// A field attribute, looked up through `/Parent`.
fn inherited<'a>(res: &Res<'a>, mut dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    for _ in 0..32 {
        if let Ok(v) = dict.get(key) {
            return Some(v);
        }
        dict = res.dict(dict.get(b"Parent").ok()?)?;
    }
    None
}

/// Decode a PDF text string (UTF-16BE with BOM, UTF-8 with BOM, else
/// PDFDocEncoding read as Latin-1).
fn text_string(res: &Res, obj: &Object) -> Option<String> {
    let bytes = match res.resolve(obj)? {
        Object::String(b, _) => b,
        Object::Name(b) => b,
        _ => return None,
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return Some(String::from_utf16_lossy(&units));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some(String::from_utf8_lossy(rest).into_owned());
    }
    Some(bytes.iter().map(|&b| char::from(b)).collect())
}

/// `/DA` split into the font name, size, and the remaining operators
/// (colour), e.g. `/Helv 12 Tf 0 g` → (`Helv`, 12, `0 g`).
fn parse_da(da: &str) -> (Option<String>, f32, String) {
    let tokens: Vec<&str> = da.split_whitespace().collect();
    let mut font = None;
    let mut size = 0.0;
    let mut rest = String::new();
    let mut operands: Vec<&str> = Vec::new();
    for t in tokens {
        let is_op = t
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '\'' || c == '"');
        if !is_op {
            operands.push(t);
            continue;
        }
        match t {
            "Tf" if operands.len() >= 2 => {
                font = operands[operands.len() - 2]
                    .strip_prefix('/')
                    .map(str::to_owned);
                size = operands[operands.len() - 1].parse().unwrap_or(0.0);
            }
            "g" | "rg" | "k" | "G" | "RG" | "K" => {
                for o in &operands {
                    rest.push_str(o);
                    rest.push(' ');
                }
                rest.push_str(t);
                rest.push('\n');
            }
            _ => {}
        }
        operands.clear();
    }
    (font, size, rest)
}

/// Pick resources holding `font` (the form's `/DR`, else the built-in set
/// under `/Helv`) and return the font name to use.
fn font_resources<'a>(
    res: &Res<'a>,
    acroform: Option<&'a Dictionary>,
    font: Option<&str>,
    g: &mut Generated<'a>,
) -> String {
    if let (Some(name), Some(dr)) = (
        font,
        acroform
            .and_then(|f| f.get(b"DR").ok())
            .and_then(|o| res.dict(o)),
    ) && dr
        .get(b"Font")
        .ok()
        .and_then(|o| res.dict(o))
        .is_some_and(|f| f.has(name.as_bytes()))
    {
        g.resources = dr;
        return name.to_owned();
    }
    "Helv".to_owned()
}

/// A content-stream hex string of `text` as single bytes (Latin-1;
/// characters outside it become `?`).
fn hex(text: &str) -> String {
    let mut s = String::from("<");
    for ch in text.chars() {
        let b = u32::from(ch);
        let _ = write!(s, "{:02X}", if b < 256 { b } else { u32::from(b'?') });
    }
    s.push('>');
    s
}

/// Approximate advance of `text` in Helvetica-like widths (em units).
fn approx_width(text: &str) -> f32 {
    text.chars()
        .map(|c| match c {
            'i' | 'j' | 'l' | '.' | ',' | '\'' | '|' | '!' | ':' | ';' => 0.25,
            ' ' | 'f' | 't' | 'r' | 'I' => 0.3,
            'm' | 'w' | 'M' | 'W' => 0.85,
            c if c.is_ascii_uppercase() => 0.68,
            _ => 0.55,
        })
        .sum()
}

fn free_text<'a>(
    res: &Res<'a>,
    annot: &'a Dictionary,
    r: [f32; 4],
    acroform: Option<&'a Dictionary>,
    g: &mut Generated<'a>,
) -> Option<()> {
    let width = border_width(res, annot);
    let out = &mut g.content;
    if let Some(c) = color(res, annot, b"IC").or_else(|| color(res, annot, b"C")) {
        let _ = writeln!(
            out,
            "{} {} {} rg {} {} {} {} re f",
            c[0],
            c[1],
            c[2],
            r[0],
            r[1],
            r[2] - r[0],
            r[3] - r[1]
        );
    }
    if width > 0.0 {
        let h = width / 2.0;
        let _ = writeln!(
            out,
            "0 G {width} w {} {} {} {} re S",
            r[0] + h,
            r[1] + h,
            r[2] - r[0] - width,
            r[3] - r[1] - width
        );
    }
    let text = annot
        .get(b"Contents")
        .ok()
        .and_then(|o| text_string(res, o))
        .unwrap_or_default();
    let da = annot
        .get(b"DA")
        .ok()
        .and_then(|o| text_string(res, o))
        .unwrap_or_default();
    let (font, size, colour) = parse_da(&da);
    let size = if size > 0.0 { size } else { 12.0 };
    let name = font_resources(res, acroform, font.as_deref(), g);
    let out = &mut g.content;
    let _ = writeln!(
        out,
        "q {} {} {} {} re W n BT /{name} {size} Tf 0 g {colour} {} {} Td {} TL",
        r[0],
        r[1],
        r[2] - r[0],
        r[3] - r[1],
        r[0] + width + 2.0,
        r[3] - width - 2.0 - size,
        size * 1.15
    );
    for line in text.split(['\r', '\n']).take(1000) {
        let _ = writeln!(out, "{} Tj T*", hex(line));
    }
    out.push_str("ET Q\n");
    Some(())
}

fn widget<'a>(
    res: &Res<'a>,
    annot: &'a Dictionary,
    r: [f32; 4],
    acroform: Option<&'a Dictionary>,
    g: &mut Generated<'a>,
) -> Option<()> {
    let ft = inherited(res, annot, b"FT").and_then(|o| res.name(o))?;
    let flags = inherited(res, annot, b"Ff")
        .and_then(|o| res.int(o))
        .unwrap_or(0);
    let mk = annot.get(b"MK").ok().and_then(|o| res.dict(o));
    let (w, h) = (r[2] - r[0], r[3] - r[1]);
    // Background and border from /MK.
    let border = mk.and_then(|m| color(res, m, b"BC"));
    let bw = if border.is_some() {
        border_width(res, annot)
    } else {
        0.0
    };
    if let Some(c) = mk.and_then(|m| color(res, m, b"BG")) {
        let _ = writeln!(
            g.content,
            "{} {} {} rg {} {} {w} {h} re f",
            c[0], c[1], c[2], r[0], r[1]
        );
    }
    if let Some(c) = border
        && bw > 0.0
    {
        let _ = writeln!(
            g.content,
            "{} {} {} RG {bw} w {} {} {} {} re S",
            c[0],
            c[1],
            c[2],
            r[0] + bw / 2.0,
            r[1] + bw / 2.0,
            w - bw,
            h - bw
        );
    }
    let da = inherited(res, annot, b"DA")
        .or_else(|| acroform.and_then(|f| f.get(b"DA").ok()))
        .and_then(|o| text_string(res, o))
        .unwrap_or_default();
    let (font, size, colour) = parse_da(&da);
    match ft {
        b"Btn" => {
            if flags & FF_PUSH != 0 {
                return Some(());
            }
            let state = annot
                .get(b"AS")
                .ok()
                .or_else(|| inherited(res, annot, b"V"))
                .and_then(|o| res.name(o));
            if matches!(state, None | Some(b"Off")) {
                return Some(());
            }
            let ca = mk
                .and_then(|m| m.get(b"CA").ok())
                .and_then(|o| text_string(res, o))
                .and_then(|s| s.chars().next())
                .unwrap_or(if flags & FF_RADIO != 0 { 'l' } else { '4' });
            let inner = (w.min(h) - 2.0 * bw).max(0.0);
            let size = if size > 0.0 { size } else { inner * 0.64 };
            // ZapfDingbats check marks and dots are about 0.75 em wide
            // and 0.7 em tall.
            let (gw, gh) = (0.76 * size, 0.7 * size);
            let _ = writeln!(
                g.content,
                "BT /ZaDb {size} Tf 0 g {colour} {} {} Td {} Tj ET",
                r[0] + (w - gw) / 2.0,
                r[1] + (h - gh) / 2.0,
                hex(&ca.to_string())
            );
        }
        b"Tx" | b"Ch" => {
            let value = inherited(res, annot, b"V").and_then(|o| {
                // A list box value can be an array; show its first entry.
                match res.resolve(o)? {
                    Object::Array(a) => a.first().and_then(|o| text_string(res, o)),
                    other => text_string(res, other),
                }
            })?;
            if value.is_empty() {
                return Some(());
            }
            let value = if flags & FF_PASSWORD != 0 {
                "*".repeat(value.chars().count())
            } else {
                value
            };
            let name = font_resources(res, acroform, font.as_deref(), g);
            let pad = bw.max(1.0) + 1.0;
            let multiline = ft == b"Tx" && flags & FF_MULTILINE != 0;
            let size = if size > 0.0 {
                size
            } else if multiline {
                12.0
            } else {
                ((h - 2.0 * pad) * 0.7).clamp(1.0, 12.0)
            };
            let q = inherited(res, annot, b"Q")
                .and_then(|o| res.int(o))
                .unwrap_or(0);
            let out = &mut g.content;
            let _ = writeln!(
                out,
                "/Tx BMC q {} {} {} {} re W n BT /{name} {size} Tf 0 g {colour}",
                r[0] + bw,
                r[1] + bw,
                w - 2.0 * bw,
                h - 2.0 * bw
            );
            let lines: Vec<&str> = if multiline {
                value.split(['\r', '\n']).take(1000).collect()
            } else {
                vec![value.lines().next().unwrap_or("")]
            };
            let mut y = if multiline {
                r[3] - pad - size * 0.9
            } else {
                r[1] + (h - size) / 2.0 + size * 0.22
            };
            for line in lines {
                let tw = approx_width(line) * size;
                let x = match q {
                    1 => r[0] + (w - tw) / 2.0,
                    2 => r[2] - pad - tw,
                    _ => r[0] + pad,
                };
                let _ = writeln!(out, "1 0 0 1 {x} {y} Tm {} Tj", hex(line));
                y -= size * 1.15;
            }
            out.push_str("ET Q EMC\n");
        }
        _ => {}
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_appearance() {
        let (font, size, rest) = parse_da("/Helv 12 Tf 0 g");
        assert_eq!(font.as_deref(), Some("Helv"));
        assert_eq!(size, 12.0);
        assert_eq!(rest.trim(), "0 g");
        let (font, size, rest) = parse_da("0 0 1 rg /F1 0 Tf");
        assert_eq!(font.as_deref(), Some("F1"));
        assert_eq!(size, 0.0);
        assert_eq!(rest.trim(), "0 0 1 rg");
    }

    #[test]
    fn hex_strings_are_latin1() {
        assert_eq!(hex("A\u{e9}\u{3042}"), "<41E93F>");
    }
}
