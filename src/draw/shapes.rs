use super::num::Fixed4;
use crate::Color;

/// Returns the fill color operator for a Color (rg for RGB, k for CMYK).
fn color_fill(color: Color) -> String {
    match color {
        Color::Rgb([r, g, b]) => format!("{} {} {} rg", Fixed4(r), Fixed4(g), Fixed4(b)),
        Color::Cmyk([c, m, y, k]) => {
            format!("{} {} {} {} k", Fixed4(c), Fixed4(m), Fixed4(y), Fixed4(k))
        }
    }
}

/// Returns the stroke color operator for a Color (RG for RGB, K for CMYK).
fn color_stroke(color: Color) -> String {
    match color {
        Color::Rgb([r, g, b]) => format!("{} {} {} RG", Fixed4(r), Fixed4(g), Fixed4(b)),
        Color::Cmyk([c, m, y, k]) => {
            format!("{} {} {} {} K", Fixed4(c), Fixed4(m), Fixed4(y), Fixed4(k))
        }
    }
}

/// Filled rectangle content stream fragment.
///
/// `rect` = `[x, y, width, height]` in PDF points, origin bottom-left.
/// `gs_name` = the `/ExtGState` resource name to set opacity (e.g. `"GS0"`).
pub(crate) fn rect_stream(rect: &[f32; 4], color: Color, gs_name: &str) -> Vec<u8> {
    let fill = color_fill(color);
    format!(
        "q\n/{gs} gs\n{fill}\n{x} {y} {w} {h} re\nf\nQ\n",
        gs = gs_name,
        x = Fixed4(rect[0]),
        y = Fixed4(rect[1]),
        w = Fixed4(rect[2]),
        h = Fixed4(rect[3]),
    )
    .into_bytes()
}

/// Stroked line content stream fragment.
///
/// `from` / `to` = endpoints in PDF points.
/// `width` = stroke width in PDF points.
pub(crate) fn line_stream(
    from: &[f32; 2],
    to: &[f32; 2],
    color: Color,
    width: f32,
    gs_name: &str,
    dash: Option<(&[f32], f32)>,
) -> Vec<u8> {
    let stroke = color_stroke(color);
    let mut stream = format!(
        "q\n/{gs} gs\n{stroke}\n{lw} w\n",
        gs = gs_name,
        lw = Fixed4(width),
    );
    append_dash_operator(&mut stream, dash);
    stream.push_str(&format!(
        "{x1} {y1} m\n{x2} {y2} l\nS\nQ\n",
        x1 = Fixed4(from[0]),
        y1 = Fixed4(from[1]),
        x2 = Fixed4(to[0]),
        y2 = Fixed4(to[1]),
    ));
    stream.into_bytes()
}

fn append_dash_operator(stream: &mut String, dash: Option<(&[f32], f32)>) {
    if let Some((array, phase)) = dash {
        stream.push('[');
        for (index, value) in array.iter().enumerate() {
            if index > 0 {
                stream.push(' ');
            }
            stream.push_str(&format!("{}", Fixed4(*value)));
        }
        stream.push_str(&format!("] {} d\n", Fixed4(phase)));
    }
}

/// Stroked rectangle content stream fragment (border only, no fill).
pub(crate) fn rect_stroke_stream(
    rect: &[f32; 4],
    color: Color,
    line_width: f32,
    gs_name: &str,
) -> Vec<u8> {
    let stroke = color_stroke(color);
    format!(
        "q\n/{gs} gs\n{stroke}\n{lw} w\n{x} {y} {w} {h} re\nS\nQ\n",
        gs = gs_name,
        lw = Fixed4(line_width),
        x = Fixed4(rect[0]),
        y = Fixed4(rect[1]),
        w = Fixed4(rect[2]),
        h = Fixed4(rect[3]),
    )
    .into_bytes()
}

/// Closed polygon content stream fragment.
///
/// `filled = true` → fill; `stroke_width > 0` → stroke; both → fill-then-stroke (`B`).
/// Returns an empty Vec if fewer than 2 points are given.
pub(crate) fn polygon_stream(
    points: &[[f32; 2]],
    color: Color,
    gs_name: &str,
    filled: bool,
    stroke_width: f32,
) -> Vec<u8> {
    if points.len() < 2 {
        return Vec::new();
    }
    let stroke = stroke_width > 0.0;
    let mut s = format!("q\n/{gs} gs\n", gs = gs_name);
    if filled {
        s.push_str(&format!("{}\n", color_fill(color)));
    }
    if stroke {
        s.push_str(&format!(
            "{}\n{} w\n",
            color_stroke(color),
            Fixed4(stroke_width)
        ));
    }
    s.push_str(&format!(
        "{} {} m\n",
        Fixed4(points[0][0]),
        Fixed4(points[0][1])
    ));
    for pt in &points[1..] {
        s.push_str(&format!("{} {} l\n", Fixed4(pt[0]), Fixed4(pt[1])));
    }
    let paint_op = match (filled, stroke) {
        (true, true) => "B",
        (true, false) => "f",
        (false, true) => "S",
        (false, false) => return Vec::new(),
    };
    s.push_str(&format!("h\n{}\nQ\n", paint_op));
    s.into_bytes()
}

/// Returns a PDF content stream fragment that strokes an open polyline.
///
/// Unlike `polygon_stream`, the path is not closed (`h` is omitted). Returns an
/// empty Vec if fewer than 2 points are given.
pub(crate) fn polyline_stream(
    points: &[[f32; 2]],
    color: Color,
    width: f32,
    gs_name: &str,
    dash: Option<(&[f32], f32)>,
) -> Vec<u8> {
    if points.len() < 2 {
        return Vec::new();
    }
    let stroke = color_stroke(color);
    let mut s = format!(
        "q\n/{gs} gs\n{stroke}\n{lw} w\n{x0} {y0} m\n",
        gs = gs_name,
        lw = Fixed4(width),
        x0 = Fixed4(points[0][0]),
        y0 = Fixed4(points[0][1]),
    );
    for pt in &points[1..] {
        s.push_str(&format!("{} {} l\n", Fixed4(pt[0]), Fixed4(pt[1])));
    }
    append_dash_operator(&mut s, dash);
    s.push_str("S\nQ\n");
    s.into_bytes()
}

/// Ellipse (or circle) content stream fragment, approximated with 4 cubic Bézier curves.
///
/// `rect` = `[x, y, width, height]` — the bounding box of the ellipse.
/// `filled = true` → fill; `stroke_width > 0` → stroke; both → fill-then-stroke (`B`).
pub(crate) fn ellipse_stream(
    rect: &[f32; 4],
    color: Color,
    gs_name: &str,
    filled: bool,
    stroke_width: f32,
) -> Vec<u8> {
    let stroke = stroke_width > 0.0;
    // k = 4*(sqrt(2)-1)/3 ≈ 0.5523 — standard cubic Bézier approximation for a quarter-arc
    const K: f32 = 0.552_285; // 4*(√2-1)/3, cubic Bézier quarter-arc approximation
    let (x, y, w, h) = (rect[0], rect[1], rect[2], rect[3]);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let rx = w / 2.0;
    let ry = h / 2.0;
    let kx = K * rx;
    let ky = K * ry;

    let paint_op = match (filled, stroke) {
        (true, true) => "B",
        (true, false) => "f",
        (false, true) => "S",
        (false, false) => return Vec::new(),
    };

    let mut s = format!("q\n/{gs} gs\n", gs = gs_name);
    if filled {
        s.push_str(&format!("{}\n", color_fill(color)));
    }
    if stroke {
        s.push_str(&format!(
            "{}\n{} w\n",
            color_stroke(color),
            Fixed4(stroke_width)
        ));
    }
    // Move to top-center
    s.push_str(&format!("{} {} m\n", Fixed4(cx), Fixed4(cy + ry)));
    // 4 quadrants (counter-clockwise)
    s.push_str(&format!(
        "{} {} {} {} {} {} c\n",
        Fixed4(cx + kx),
        Fixed4(cy + ry),
        Fixed4(cx + rx),
        Fixed4(cy + ky),
        Fixed4(cx + rx),
        Fixed4(cy),
    ));
    s.push_str(&format!(
        "{} {} {} {} {} {} c\n",
        Fixed4(cx + rx),
        Fixed4(cy - ky),
        Fixed4(cx + kx),
        Fixed4(cy - ry),
        Fixed4(cx),
        Fixed4(cy - ry),
    ));
    s.push_str(&format!(
        "{} {} {} {} {} {} c\n",
        Fixed4(cx - kx),
        Fixed4(cy - ry),
        Fixed4(cx - rx),
        Fixed4(cy - ky),
        Fixed4(cx - rx),
        Fixed4(cy),
    ));
    s.push_str(&format!(
        "{} {} {} {} {} {} c\n",
        Fixed4(cx - rx),
        Fixed4(cy + ky),
        Fixed4(cx - kx),
        Fixed4(cy + ry),
        Fixed4(cx),
        Fixed4(cy + ry),
    ));
    s.push_str(&format!("h\n{}\nQ\n", paint_op));
    s.into_bytes()
}

/// General open or closed path content stream fragment.
///
/// `closed = true` → closepath (`h`); `filled = true` → fill; `stroke_width > 0` → stroke.
/// Returns an empty Vec if fewer than 2 points are given or neither fill nor stroke is active.
pub(crate) fn path_stream(
    points: &[[f32; 2]],
    closed: bool,
    color: Color,
    gs_name: &str,
    filled: bool,
    stroke_width: f32,
) -> Vec<u8> {
    if points.len() < 2 {
        return Vec::new();
    }
    let stroke = stroke_width > 0.0;
    let paint_op = match (filled, stroke) {
        (true, true) => "B",
        (true, false) => "f",
        (false, true) => "S",
        (false, false) => return Vec::new(),
    };
    let mut s = format!("q\n/{gs} gs\n", gs = gs_name);
    if filled {
        s.push_str(&format!("{}\n", color_fill(color)));
    }
    if stroke {
        s.push_str(&format!(
            "{}\n{} w\n",
            color_stroke(color),
            Fixed4(stroke_width)
        ));
    }
    s.push_str(&format!(
        "{} {} m\n",
        Fixed4(points[0][0]),
        Fixed4(points[0][1])
    ));
    for pt in &points[1..] {
        s.push_str(&format!("{} {} l\n", Fixed4(pt[0]), Fixed4(pt[1])));
    }
    if closed {
        s.push_str("h\n");
    }
    s.push_str(&format!("{}\nQ\n", paint_op));
    s.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_stream_contains_operators() {
        let bytes = rect_stream(
            &[10.0, 20.0, 100.0, 50.0],
            Color::Rgb([1.0, 0.0, 0.0]),
            "GS0",
        );
        let s = String::from_utf8(bytes).unwrap();
        assert!(s.contains("/GS0 gs"), "should set ExtGState");
        assert!(s.contains("re\nf"), "should fill rectangle");
        assert!(
            s.contains("1.0000 0.0000 0.0000 rg"),
            "should set fill color"
        );
    }

    #[test]
    fn rect_stroke_stream_uses_capital_rg() {
        let bytes = rect_stroke_stream(
            &[10.0, 20.0, 100.0, 50.0],
            Color::Rgb([1.0, 0.0, 0.0]),
            2.0,
            "GS0",
        );
        let s = String::from_utf8(bytes).unwrap();
        assert!(s.contains("/GS0 gs"));
        assert!(s.contains("re\nS"), "should stroke rectangle");
        assert!(
            s.contains("1.0000 0.0000 0.0000 RG"),
            "should use stroke color (RG)"
        );
        assert!(s.contains("2.0000 w"), "should set line width");
        assert!(!s.contains(" rg"), "should NOT set fill color");
    }

    #[test]
    fn polygon_stream_filled_contains_rg_and_f() {
        let pts = [[0.0_f32, 0.0], [10.0, 0.0], [5.0, 10.0]];
        let bytes = polygon_stream(&pts, Color::Rgb([0.0, 1.0, 0.0]), "GS1", true, 0.0);
        let s = String::from_utf8(bytes).unwrap();
        assert!(s.contains("0.0000 1.0000 0.0000 rg"), "fill color rg");
        assert!(s.contains(" m\n"), "moveto");
        assert!(s.contains(" l\n"), "lineto");
        assert!(s.contains("h\n"), "close path");
        assert!(s.contains("\nf\n"), "fill operator");
        assert!(!s.contains("\nS\n"), "no stroke");
    }

    #[test]
    fn polygon_stream_stroked_contains_rg_and_s() {
        let pts = [[0.0_f32, 0.0], [10.0, 0.0], [5.0, 10.0]];
        let bytes = polygon_stream(&pts, Color::Rgb([1.0, 0.0, 0.0]), "GS2", false, 1.5);
        let s = String::from_utf8(bytes).unwrap();
        assert!(s.contains("1.0000 0.0000 0.0000 RG"), "stroke color RG");
        assert!(s.contains("\nS\n"), "stroke operator");
        assert!(!s.contains("\nf\n"), "no fill");
    }

    #[test]
    fn polygon_stream_fill_and_stroke() {
        let pts = [[0.0_f32, 0.0], [10.0, 0.0], [5.0, 10.0]];
        let bytes = polygon_stream(&pts, Color::Rgb([0.0, 0.5, 1.0]), "GS3", true, 2.0);
        let s = String::from_utf8(bytes).unwrap();
        assert!(s.contains("rg"), "fill color");
        assert!(s.contains("RG"), "stroke color");
        assert!(s.contains("2.0000 w"), "stroke width");
        assert!(s.contains("\nB\n"), "fill-then-stroke operator");
    }

    #[test]
    fn polygon_stream_empty_returns_empty() {
        assert!(polygon_stream(&[], Color::Rgb([0.0; 3]), "GS0", true, 0.0).is_empty());
        assert!(polygon_stream(&[[0.0, 0.0]], Color::Rgb([0.0; 3]), "GS0", true, 0.0).is_empty());
        // neither fill nor stroke → empty
        assert!(
            polygon_stream(
                &[[0.0, 0.0], [10.0, 0.0]],
                Color::Rgb([0.0; 3]),
                "GS0",
                false,
                0.0
            )
            .is_empty()
        );
    }

    #[test]
    fn line_stream_contains_operators() {
        let bytes = line_stream(
            &[0.0, 0.0],
            &[100.0, 0.0],
            Color::Rgb([0.0, 0.0, 1.0]),
            2.0,
            "GS1",
            None,
        );
        let s = String::from_utf8(bytes).unwrap();
        assert!(s.contains("/GS1 gs"), "should set ExtGState");
        assert!(s.contains("m\n"), "should have moveto");
        assert!(s.contains("l\nS"), "should stroke line");
        assert!(s.contains("2.0000 w"), "should set line width");
    }

    #[test]
    fn polyline_no_closepath() {
        let pts = [[0.0_f32, 0.0], [50.0, 0.0], [50.0, 50.0]];
        let bytes = polyline_stream(&pts, Color::Rgb([1.0, 0.0, 0.0]), 1.5, "GS0", None);
        let s = String::from_utf8(bytes).unwrap();
        assert!(s.contains("/GS0 gs"));
        assert!(s.contains("m\n"), "moveto");
        // two lineto operators
        assert_eq!(s.matches(" l\n").count(), 2);
        assert!(s.contains("\nS\n"), "stroke without close");
        assert!(!s.contains("\nh\n"), "must NOT close path");
    }

    #[test]
    fn polyline_fewer_than_2_points_is_empty() {
        assert!(polyline_stream(&[], Color::Rgb([0.0; 3]), 1.0, "GS0", None).is_empty());
        assert!(polyline_stream(&[[0.0, 0.0]], Color::Rgb([0.0; 3]), 1.0, "GS0", None).is_empty());
    }

    #[test]
    fn dashed_strokes_emit_pdf_dash_operator() {
        let line = String::from_utf8(line_stream(
            &[0.0, 0.0],
            &[100.0, 0.0],
            Color::Rgb([0.0; 3]),
            1.0,
            "GS0",
            Some((&[2.0, 2.0], 1.0)),
        ))
        .unwrap();
        assert!(line.contains("[2.0000 2.0000] 1.0000 d"));
    }
}
