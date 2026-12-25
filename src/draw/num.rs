use std::fmt::{self, Write as _};

/// A content-stream number with four decimals: the text of `{:.4}`, written without the
/// general float formatter, which was close to half the time of converting a large SVG.
#[derive(Clone, Copy)]
pub(crate) struct Fixed4(pub(crate) f32);

impl Fixed4 {
    /// Appends the number to `out` without going through `fmt::Formatter`.
    pub(crate) fn push_to(self, out: &mut String) {
        let v = self.0;
        if !v.is_finite() || v.abs() >= 1e9 {
            // Writing to a `String` cannot fail.
            let _ = write!(out, "{v:.4}");
            return;
        }
        // `f32 * 10_000` is exact in `f64` (24 + 10 mantissa bits), so this rounds the
        // exact value, ties to even, as `{:.4}` does.
        let mut rest = (f64::from(v) * 10_000.0).round_ties_even().abs() as u64;
        let mut buf = [0u8; 24];
        let mut at = buf.len();
        let mut digits = 0;
        while rest > 0 || digits < 5 {
            if digits == 4 {
                at -= 1;
                buf[at] = b'.';
            }
            at -= 1;
            buf[at] = b'0' + (rest % 10) as u8;
            rest /= 10;
            digits += 1;
        }
        if v.is_sign_negative() {
            out.push('-');
        }
        out.extend(buf[at..].iter().map(|&b| char::from(b)));
    }
}

impl fmt::Display for Fixed4 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = String::with_capacity(24);
        self.push_to(&mut text);
        f.write_str(&text)
    }
}

/// Appends `x y op`, a path operator taking one point, on its own line.
pub(crate) fn push_point(out: &mut String, x: f32, y: f32, op: char) {
    Fixed4(x).push_to(out);
    out.push(' ');
    Fixed4(y).push_to(out);
    out.push(' ');
    out.push(op);
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::Fixed4;

    fn check(v: f32) {
        assert_eq!(
            Fixed4(v).to_string(),
            format!("{v:.4}"),
            "{:#010x}",
            v.to_bits()
        );
    }

    #[test]
    fn writes_what_the_float_formatter_writes() {
        // A stride through every bit pattern, which covers all exponents and both signs.
        for bits in (0..=u32::MAX).step_by(9_973) {
            check(f32::from_bits(bits));
        }
        // Exact ties and values at the edges of the fast path.
        for k in -200_000_i32..200_000 {
            check(k as f32 / 32.0 / 10_000.0);
            check(k as f32 * 0.000_05);
            check(k as f32 / 16_384.0);
        }
        for v in [
            0.0,
            -0.0,
            -0.000_01,
            1e9,
            -1e9,
            999_999_940.0,
            f32::MAX,
            f32::MIN_POSITIVE,
        ] {
            check(v);
        }
    }
}
