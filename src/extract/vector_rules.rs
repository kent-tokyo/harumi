//! Ruled lines drawn by path operators.

use super::collision::VectorRule;
use super::matrix::{apply_ctm, ctm_scale, multiply_ctm};
use super::tokenizer::{Token, tokenize};

/// Extract ruling lines and table/box borders from a raw PDF content stream.
///
/// The function recognises:
/// - Stroked line segments (`m`/`l` + `S`/`s`/`B`/`b` operators)
/// - Thin filled rectangles (`re` + `f`/`F`/`B`/`b` where `min(w,h) ≤ 3 pt`) — these are
///   the most common form for table rules in SDS/GHS and other business PDFs.
///
/// The current transformation matrix (`cm`, `q`/`Q`) is tracked so that rules drawn in a
/// scaled or translated coordinate space are returned in page coordinates.
///
/// **Limitation**: Form XObject content is not descended into.  Rules painted exclusively
/// inside XObjects are not returned.
///
/// # Arguments
/// - `content` — raw (decompressed) page content stream bytes.
/// - `page_height` — height of the MediaBox in PDF points; used to preserve the
///   bottom-left coordinate origin.
pub fn extract_vector_rules(content: &[u8], page_height: f32) -> Vec<VectorRule> {
    let tokens = tokenize(content);
    let identity: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut ctm = identity;
    let mut ctm_stack: Vec<[f32; 6]> = Vec::new();

    // Graphics state parameters
    let mut line_width = 1.0_f32;
    let mut gs_stack: Vec<f32> = Vec::new(); // saved line_width values

    // Current path
    let mut path_points: Vec<(f32, f32)> = Vec::new();
    let mut path_rects: Vec<[f32; 4]> = Vec::new(); // rectangles from `re`
    let mut subpaths: Vec<usize> = Vec::new(); // where each `m` starts in `path_points`

    let mut rules: Vec<VectorRule> = Vec::new();
    let _ = page_height; // reserved for future use (coordinates already in page space)

    let mut stack: Vec<Token> = Vec::new();

    let emit_stroked = |pts: &[(f32, f32)],
                        rects: &[[f32; 4]],
                        lw: f32,
                        ctm: [f32; 6],
                        rules: &mut Vec<VectorRule>| {
        // Emit line-segment pairs as rules
        for chunk in pts.windows(2) {
            let (ax, ay) = apply_ctm(ctm, chunk[0].0, chunk[0].1);
            let (bx, by) = apply_ctm(ctm, chunk[1].0, chunk[1].1);
            let effective_w = lw * ctm_scale(ctm);
            rules.push(VectorRule {
                x1: ax,
                y1: ay,
                x2: bx,
                y2: by,
                line_width: effective_w,
            });
        }
        // Stroked rectangles: emit all four edges if the rectangle is thin
        for &[rx, ry, rw, rh] in rects {
            let (ax, ay) = apply_ctm(ctm, rx, ry);
            let (bx, by) = apply_ctm(ctm, rx + rw, ry + rh);
            let effective_w = lw * ctm_scale(ctm);
            let w = (bx - ax).abs();
            let h = (by - ay).abs();
            if rw.min(rh).abs() <= 3.0 || w.min(h) <= 3.0 {
                // Thin rectangle — treat as a single rule
                rules.push(VectorRule {
                    x1: ax,
                    y1: ay,
                    x2: bx,
                    y2: by,
                    line_width: effective_w,
                });
            } else {
                // Thick rectangle — emit four border lines
                let (c1x, c1y) = apply_ctm(ctm, rx + rw, ry);
                let (c2x, c2y) = apply_ctm(ctm, rx, ry + rh);
                rules.push(VectorRule {
                    x1: ax,
                    y1: ay,
                    x2: c1x,
                    y2: c1y,
                    line_width: effective_w,
                });
                rules.push(VectorRule {
                    x1: c1x,
                    y1: c1y,
                    x2: bx,
                    y2: by,
                    line_width: effective_w,
                });
                rules.push(VectorRule {
                    x1: bx,
                    y1: by,
                    x2: c2x,
                    y2: c2y,
                    line_width: effective_w,
                });
                rules.push(VectorRule {
                    x1: c2x,
                    y1: c2y,
                    x2: ax,
                    y2: ay,
                    line_width: effective_w,
                });
            }
        }
    };

    let emit_filled = |rects: &[[f32; 4]], lw: f32, ctm: [f32; 6], rules: &mut Vec<VectorRule>| {
        for &[rx, ry, rw, rh] in rects {
            let (ax, ay) = apply_ctm(ctm, rx, ry);
            let (bx, by) = apply_ctm(ctm, rx + rw, ry + rh);
            let effective_w = lw * ctm_scale(ctm);
            let w = (bx - ax).abs();
            let h = (by - ay).abs();
            // Only emit filled rects when they are thin (≤ 3 pt in the narrow dimension)
            if rw.min(rh).abs() <= 3.0 || w.min(h) <= 3.0 {
                rules.push(VectorRule {
                    x1: ax,
                    y1: ay,
                    x2: bx,
                    y2: by,
                    line_width: effective_w,
                });
            }
        }
    };

    // Borders are also filled as slivers drawn with lines rather than `re`.
    let emit_thin =
        |pts: &[(f32, f32)], starts: &[usize], ctm: [f32; 6], rules: &mut Vec<VectorRule>| {
            for (i, &from) in starts.iter().enumerate() {
                let to = starts.get(i + 1).copied().unwrap_or(pts.len());
                let corners: Vec<(f32, f32)> = pts[from..to]
                    .iter()
                    .map(|&(x, y)| apply_ctm(ctm, x, y))
                    .collect();
                if corners.len() < 3 {
                    continue;
                }
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for (x, y) in corners {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                }
                let (w, h) = (x1 - x0, y1 - y0);
                if w.min(h) > 2.0 || w.max(h) <= 8.0 {
                    continue;
                }
                let ((ax, ay), (bx, by)) = if w > h {
                    ((x0, (y0 + y1) / 2.0), (x1, (y0 + y1) / 2.0))
                } else {
                    (((x0 + x1) / 2.0, y0), ((x0 + x1) / 2.0, y1))
                };
                rules.push(VectorRule {
                    x1: ax,
                    y1: ay,
                    x2: bx,
                    y2: by,
                    line_width: w.min(h),
                });
            }
        };

    for (token, _) in tokens {
        match token {
            Token::Keyword(kw) => {
                match kw {
                    b"q" => {
                        ctm_stack.push(ctm);
                        gs_stack.push(line_width);
                    }
                    b"Q" => {
                        if let Some(saved) = ctm_stack.pop() {
                            ctm = saved;
                        }
                        if let Some(saved) = gs_stack.pop() {
                            line_width = saved;
                        }
                        stack.clear();
                        continue;
                    }
                    b"cm" => {
                        // Expect 6 numbers on stack
                        if stack.len() >= 6 {
                            let mut ns = [0.0f32; 6];
                            let len = stack.len();
                            for (i, slot) in ns.iter_mut().enumerate() {
                                if let Token::Number(v) = stack[len - 6 + i] {
                                    *slot = v;
                                }
                            }
                            ctm = multiply_ctm(ctm, ns);
                        }
                        stack.clear();
                        continue;
                    }
                    b"w" => {
                        if let Some(Token::Number(v)) = stack.last() {
                            line_width = *v;
                        }
                        stack.clear();
                        continue;
                    }
                    // Path construction operators
                    b"m" => {
                        if stack.len() >= 2 {
                            let len = stack.len();
                            if let (Token::Number(y), Token::Number(x)) =
                                (&stack[len - 1], &stack[len - 2])
                            {
                                subpaths.push(path_points.len());
                                path_points.push((*x, *y));
                            }
                        }
                        stack.clear();
                        continue;
                    }
                    b"l" => {
                        if stack.len() >= 2 {
                            let len = stack.len();
                            if let (Token::Number(y), Token::Number(x)) =
                                (&stack[len - 1], &stack[len - 2])
                            {
                                path_points.push((*x, *y));
                            }
                        }
                        stack.clear();
                        continue;
                    }
                    b"re" => {
                        if stack.len() >= 4 {
                            let len = stack.len();
                            if let (
                                Token::Number(h),
                                Token::Number(w),
                                Token::Number(y),
                                Token::Number(x),
                            ) = (
                                &stack[len - 1],
                                &stack[len - 2],
                                &stack[len - 3],
                                &stack[len - 4],
                            ) {
                                path_rects.push([*x, *y, *w, *h]);
                            }
                        }
                        stack.clear();
                        continue;
                    }
                    b"h" | b"v" | b"y" | b"c" => {
                        // Close/curve — just clear the operand stack; don't track curves as rules.
                        stack.clear();
                        continue;
                    }
                    // Path painting operators — stroke
                    b"S" | b"s" => {
                        let pts = path_points.clone();
                        let rects = path_rects.clone();
                        emit_stroked(&pts, &rects, line_width, ctm, &mut rules);
                        subpaths.clear();
                        path_points.clear();
                        path_rects.clear();
                        stack.clear();
                        continue;
                    }
                    // Path painting operators — fill only
                    b"f" | b"F" | b"f*" => {
                        let rects = path_rects.clone();
                        emit_filled(&rects, line_width, ctm, &mut rules);
                        emit_thin(&path_points, &subpaths, ctm, &mut rules);
                        subpaths.clear();
                        path_points.clear();
                        path_rects.clear();
                        stack.clear();
                        continue;
                    }
                    // Path painting operators — fill + stroke
                    b"B" | b"b" | b"B*" | b"b*" => {
                        let pts = path_points.clone();
                        let rects = path_rects.clone();
                        emit_stroked(&pts, &rects, line_width, ctm, &mut rules);
                        emit_filled(&rects, line_width, ctm, &mut rules);
                        subpaths.clear();
                        path_points.clear();
                        path_rects.clear();
                        stack.clear();
                        continue;
                    }
                    // No-op path operators
                    b"n" => {
                        subpaths.clear();
                        path_points.clear();
                        path_rects.clear();
                        stack.clear();
                        continue;
                    }
                    // Text block markers: skip everything inside BT..ET
                    b"BT" | b"ET" => {
                        stack.clear();
                        continue;
                    }
                    _ => {
                        stack.clear();
                        continue;
                    }
                }
            }
            other => stack.push(other),
        }
    }

    rules
}
