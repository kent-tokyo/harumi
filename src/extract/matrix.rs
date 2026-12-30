//! Transformation matrix helpers.

pub(super) const IDENTITY_CTM: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Compose two 2-D affine transforms: result = a × b.
/// The algebra is proved in `formal/lean/Matrix.lean` (exact numbers, not
/// `f32` rounding).
/// Matrix layout: [a, b, c, d, e, f] represents the column-major form
/// | a  c  e |
/// | b  d  f |
/// | 0  0  1 |
pub(super) fn multiply_ctm(a: [f32; 6], b: [f32; 6]) -> [f32; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

/// Transform a point from local space to page space under a CTM.
pub(super) fn apply_ctm(m: [f32; 6], x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// Uniform scale factor for lengths (width, font_size) under a CTM.
/// Uses the X-column norm sqrt(a² + b²).
pub(super) fn ctm_scale(m: [f32; 6]) -> f32 {
    (m[0] * m[0] + m[1] * m[1]).sqrt()
}

/// Read a /Matrix array from an XObject or Form dict; returns identity if absent or malformed.
pub(super) fn read_matrix(dict: &lopdf::Dictionary) -> [f32; 6] {
    dict.get(b"Matrix")
        .ok()
        .and_then(|o| o.as_array().ok())
        .and_then(|arr| {
            if arr.len() < 6 {
                return None;
            }
            let mut m = [0f32; 6];
            for (i, v) in arr[..6].iter().enumerate() {
                m[i] = v.as_float().ok()?;
            }
            Some(m)
        })
        .unwrap_or(IDENTITY_CTM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrices_match_the_lean_model() {
        // Small integers, so f32 arithmetic is exact.
        for case in crate::formal_cases("matrix.txt") {
            let v: Vec<f32> = case.iter().map(|&n| n as f32).collect();
            let a: [f32; 6] = v[0..6].try_into().unwrap();
            let b: [f32; 6] = v[6..12].try_into().unwrap();
            assert_eq!(multiply_ctm(a, b)[..], v[12..18], "{case:?}");
            let (x, y) = apply_ctm(a, v[18], v[19]);
            assert_eq!([x, y][..], v[20..22], "{case:?}");
        }
    }
}
