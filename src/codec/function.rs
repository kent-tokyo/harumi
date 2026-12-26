//! PDF functions (ISO 32000-1 §7.10): sampled (Type 0), exponential
//! (Type 2), stitching (Type 3) and PostScript calculator (Type 4).

use lopdf::Object;

use super::obj::{Res, num, num_array};

/// Maximum nesting of stitching functions, to stop reference cycles.
const MAX_DEPTH: u32 = 8;
/// Cap on the decoded sample table of a sampled function.
const MAX_SAMPLES: usize = 1 << 22;

#[derive(Debug, Clone)]
pub(crate) enum Function {
    Sampled {
        domain: Vec<[f32; 2]>,
        range: Vec<[f32; 2]>,
        size: Vec<usize>,
        encode: Vec<[f32; 2]>,
        decode: Vec<[f32; 2]>,
        /// Samples normalised to 0..=1, `n_out` values per grid point.
        samples: Vec<f32>,
    },
    Exponential {
        domain: [f32; 2],
        c0: Vec<f32>,
        c1: Vec<f32>,
        n: f32,
    },
    Stitching {
        domain: [f32; 2],
        functions: Vec<Function>,
        bounds: Vec<f32>,
        encode: Vec<[f32; 2]>,
    },
    PostScript {
        domain: Vec<[f32; 2]>,
        range: Vec<[f32; 2]>,
        ops: Vec<PsOp>,
    },
    /// An array of single-output functions (allowed for shadings).
    Array(Vec<Function>),
}

/// The `total` big-endian `bps`-bit values packed in `data`, scaled to
/// 0..=1; bytes past the end read as zero.
fn unpack_samples(data: &[u8], bps: u32, total: usize) -> Vec<f32> {
    let max = ((1u64 << bps) - 1) as f32;
    let byte = |i: usize| u64::from(data.get(i).copied().unwrap_or(0));
    if bps.is_multiple_of(8) {
        let width = (bps / 8) as usize;
        return (0..total)
            .map(|i| (0..width).fold(0, |v, k| v << 8 | byte(i * width + k)) as f32 / max)
            .collect();
    }
    let mut at = 0usize;
    // Bits read but not yet used, in the low `held` bits of `window`.
    let (mut window, mut held) = (0u64, 0u32);
    (0..total)
        .map(|_| {
            while held < bps {
                window = window << 8 | byte(at);
                at += 1;
                held += 8;
            }
            held -= bps;
            ((window >> held) & ((1 << bps) - 1)) as f32 / max
        })
        .collect()
}

fn pairs(values: &[f32]) -> Vec<[f32; 2]> {
    values.as_chunks::<2>().0.to_vec()
}

fn clamp(x: f32, r: [f32; 2]) -> f32 {
    let (lo, hi) = if r[0] <= r[1] {
        (r[0], r[1])
    } else {
        (r[1], r[0])
    };
    if x.is_nan() { lo } else { x.clamp(lo, hi) }
}

fn interp(x: f32, x0: f32, x1: f32, y0: f32, y1: f32) -> f32 {
    if (x1 - x0).abs() < f32::EPSILON {
        y0
    } else {
        y0 + (x - x0) * (y1 - y0) / (x1 - x0)
    }
}

impl Function {
    /// Number of input values the function takes.
    pub(crate) fn inputs(&self) -> usize {
        match self {
            Function::Sampled { domain, .. } | Function::PostScript { domain, .. } => domain.len(),
            Function::Exponential { .. } | Function::Stitching { .. } => 1,
            Function::Array(fs) => fs.first().map_or(1, Function::inputs),
        }
    }

    pub(crate) fn parse(res: &Res, obj: &Object) -> Option<Function> {
        Self::parse_depth(res, obj, 0)
    }

    fn parse_depth(res: &Res, obj: &Object, depth: u32) -> Option<Function> {
        if depth > MAX_DEPTH {
            return None;
        }
        let obj = res.resolve(obj)?;
        if let Object::Array(items) = obj {
            let fs: Option<Vec<_>> = items
                .iter()
                .map(|o| Self::parse_depth(res, o, depth + 1))
                .collect();
            return fs.map(Function::Array);
        }
        let (dict, stream) = match obj {
            Object::Dictionary(d) => (d, None),
            Object::Stream(s) => (&s.dict, Some(s)),
            _ => return None,
        };
        let kind = res.int(dict.get(b"FunctionType").ok()?)?;
        let domain = pairs(&num_array(res, dict.get(b"Domain").ok()?)?);
        let range = dict
            .get(b"Range")
            .ok()
            .and_then(|o| num_array(res, o))
            .map(|v| pairs(&v))
            .unwrap_or_default();
        match kind {
            0 => {
                let stream = stream?;
                let size: Vec<usize> = num_array(res, dict.get(b"Size").ok()?)?
                    .into_iter()
                    .map(|v| v.max(1.0) as usize)
                    .collect();
                if size.len() != domain.len() || range.is_empty() || size.len() > 8 {
                    return None;
                }
                let bps = res.int(dict.get(b"BitsPerSample").ok()?)? as u32;
                if !matches!(bps, 1 | 2 | 4 | 8 | 12 | 16 | 24 | 32) {
                    return None;
                }
                let encode = dict
                    .get(b"Encode")
                    .ok()
                    .and_then(|o| num_array(res, o))
                    .map(|v| pairs(&v))
                    .unwrap_or_else(|| size.iter().map(|&s| [0.0, (s - 1) as f32]).collect());
                let decode = dict
                    .get(b"Decode")
                    .ok()
                    .and_then(|o| num_array(res, o))
                    .map(|v| pairs(&v))
                    .unwrap_or_else(|| range.clone());
                let n_out = range.len();
                let total = size.iter().try_fold(n_out, |acc, &s| acc.checked_mul(s))?;
                if total > MAX_SAMPLES {
                    return None;
                }
                let data = res.stream_data(stream)?;
                let samples = unpack_samples(&data, bps, total);
                Some(Function::Sampled {
                    domain,
                    range,
                    size,
                    encode,
                    decode,
                    samples,
                })
            }
            2 => {
                let c0 = dict
                    .get(b"C0")
                    .ok()
                    .and_then(|o| num_array(res, o))
                    .unwrap_or_else(|| vec![0.0]);
                let c1 = dict
                    .get(b"C1")
                    .ok()
                    .and_then(|o| num_array(res, o))
                    .unwrap_or_else(|| vec![1.0]);
                let n = num(res, dict.get(b"N").ok()?)?;
                Some(Function::Exponential {
                    domain: *domain.first()?,
                    c0,
                    c1,
                    n,
                })
            }
            3 => {
                let functions: Option<Vec<_>> = res
                    .resolve(dict.get(b"Functions").ok()?)?
                    .as_array()
                    .ok()?
                    .iter()
                    .map(|o| Self::parse_depth(res, o, depth + 1))
                    .collect();
                let functions = functions?;
                let bounds = dict
                    .get(b"Bounds")
                    .ok()
                    .and_then(|o| num_array(res, o))
                    .unwrap_or_default();
                let encode = pairs(
                    &dict
                        .get(b"Encode")
                        .ok()
                        .and_then(|o| num_array(res, o))
                        .unwrap_or_default(),
                );
                if functions.is_empty()
                    || bounds.len() + 1 != functions.len()
                    || encode.len() != functions.len()
                {
                    return None;
                }
                Some(Function::Stitching {
                    domain: *domain.first()?,
                    functions,
                    bounds,
                    encode,
                })
            }
            4 => {
                let data = res.stream_data(stream?)?;
                let ops = parse_ps(&data)?;
                Some(Function::PostScript { domain, range, ops })
            }
            _ => None,
        }
    }

    /// Evaluate the function. The output length is the function's output
    /// dimension (it may be empty for a malformed function).
    pub(crate) fn eval(&self, input: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        self.eval_into(input, &mut out);
        out
    }

    /// [`Function::eval`], appending to `out` so that per-pixel callers can
    /// reuse one buffer.
    pub(crate) fn eval_into(&self, input: &[f32], out: &mut Vec<f32>) {
        match self {
            Function::Array(fs) => {
                for f in fs {
                    f.eval_into(input, out);
                }
            }
            Function::Exponential { domain, c0, c1, n } => {
                let x = clamp(input.first().copied().unwrap_or(0.0), *domain);
                let xn = x.powf(*n);
                let len = c0.len().max(c1.len());
                out.extend((0..len).map(|i| {
                    let a = c0.get(i).copied().unwrap_or(0.0);
                    let b = c1.get(i).copied().unwrap_or(1.0);
                    a + xn * (b - a)
                }));
            }
            Function::Stitching {
                domain,
                functions,
                bounds,
                encode,
            } => {
                let x = clamp(input.first().copied().unwrap_or(0.0), *domain);
                let mut k = bounds.iter().take_while(|&&b| x >= b).count();
                k = k.min(functions.len() - 1);
                let lo = if k == 0 { domain[0] } else { bounds[k - 1] };
                let hi = if k == bounds.len() {
                    domain[1]
                } else {
                    bounds[k]
                };
                let e = encode[k];
                functions[k].eval_into(&[interp(x, lo, hi, e[0], e[1])], out);
            }
            Function::Sampled {
                domain,
                range,
                size,
                encode,
                decode,
                samples,
            } => {
                let m = size.len();
                let n_out = range.len();
                // Fractional sample coordinates per input dimension.
                // On the stack for the usual few inputs: this runs per pixel.
                let mut few = [0.0f32; 8];
                let mut many = Vec::new();
                let idx: &mut [f32] = if m <= few.len() {
                    &mut few[..m]
                } else {
                    many.resize(m, 0.0);
                    &mut many
                };
                for (i, slot) in idx.iter_mut().enumerate() {
                    let x = clamp(input.get(i).copied().unwrap_or(0.0), domain[i]);
                    let e = interp(x, domain[i][0], domain[i][1], encode[i][0], encode[i][1]);
                    *slot = e.clamp(0.0, (size[i] - 1) as f32);
                }
                let start = out.len();
                out.resize(start + n_out, 0.0);
                let out = &mut out[start..];
                // Each axis' lower grid point, its weights and the offsets of
                // the two points, once for all corners.
                let mut axes = [([0usize; 2], [0.0f32; 2]); 8];
                let mut stride = 1usize;
                for (axis, (&at, &len)) in axes.iter_mut().zip(idx.iter().zip(size)) {
                    // `at` is not negative, so truncation is the floor.
                    let lo = at as usize;
                    let frac = at - lo as f32;
                    *axis = (
                        [lo * stride, (lo + 1).min(len - 1) * stride],
                        [1.0 - frac, frac],
                    );
                    stride *= len;
                }
                // Multilinear interpolation over the 2^m surrounding corners.
                for corner in 0..(1usize << m) {
                    let mut weight = 1.0f32;
                    let mut offset = 0usize;
                    for (i, (offsets, weights)) in axes[..m].iter().enumerate() {
                        let side = (corner >> i) & 1;
                        weight *= weights[side];
                        offset += offsets[side];
                    }
                    if weight == 0.0 {
                        continue;
                    }
                    let first = offset * n_out;
                    match samples.get(first..first + n_out) {
                        Some(values) => {
                            for (o, &v) in out.iter_mut().zip(values) {
                                *o += weight * v;
                            }
                        }
                        None => {
                            for (j, o) in out.iter_mut().enumerate() {
                                *o += weight * samples.get(first + j).copied().unwrap_or(0.0);
                            }
                        }
                    }
                }
                for (j, v) in out.iter_mut().enumerate() {
                    let d = decode.get(j).copied().unwrap_or([0.0, 1.0]);
                    *v = clamp(d[0] + *v * (d[1] - d[0]), range[j]);
                }
            }
            Function::PostScript { domain, range, ops } => {
                // Room for a typical program: growing the stack reallocates,
                // and this runs per pixel.
                let mut stack = Vec::with_capacity(input.len() + 24);
                stack.extend(input.iter().enumerate().map(|(i, &x)| {
                    PsVal::Num(clamp(x, domain.get(i).copied().unwrap_or([0.0, 1.0])) as f64)
                }));
                let mut budget = 100_000u32;
                let n = range.len();
                let at = out.len();
                if run_ps(ops, &mut stack, &mut budget).is_none() {
                    out.resize(at + n, 0.0);
                    return;
                }
                let start = stack.len().saturating_sub(n);
                out.extend(stack[start..].iter().map(|v| v.num() as f32));
                out.resize(at + n, 0.0);
                for (v, &r) in out[at..].iter_mut().zip(range) {
                    *v = clamp(*v, r);
                }
            }
        }
    }
}

// --- PostScript calculator -------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) enum PsOp {
    Num(f64),
    Bool(bool),
    Op(Vec<u8>),
    If(Vec<PsOp>),
    IfElse(Vec<PsOp>, Vec<PsOp>),
}

#[derive(Debug, Clone, Copy)]
enum PsVal {
    Num(f64),
    Bool(bool),
}

impl PsVal {
    fn num(self) -> f64 {
        match self {
            PsVal::Num(n) => n,
            PsVal::Bool(b) => b as i32 as f64,
        }
    }
    fn truthy(self) -> bool {
        match self {
            PsVal::Bool(b) => b,
            PsVal::Num(n) => n != 0.0,
        }
    }
}

fn parse_ps(data: &[u8]) -> Option<Vec<PsOp>> {
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let c = data[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'%' {
            while i < data.len() && data[i] != b'\n' && data[i] != b'\r' {
                i += 1;
            }
        } else if c == b'{' || c == b'}' {
            tokens.push(vec![c]);
            i += 1;
        } else {
            let start = i;
            while i < data.len()
                && !data[i].is_ascii_whitespace()
                && data[i] != b'{'
                && data[i] != b'}'
            {
                i += 1;
            }
            tokens.push(data[start..i].to_vec());
        }
    }
    let mut pos = 0;
    // The program is a single outer procedure.
    if tokens.first().map(|t| t.as_slice()) != Some(b"{") {
        return None;
    }
    pos += 1;
    parse_proc(&tokens, &mut pos, 0)
}

fn parse_proc(tokens: &[Vec<u8>], pos: &mut usize, depth: u32) -> Option<Vec<PsOp>> {
    if depth > 32 {
        return None;
    }
    let mut ops = Vec::new();
    let mut pending: Vec<Vec<PsOp>> = Vec::new();
    while *pos < tokens.len() {
        let t = &tokens[*pos];
        *pos += 1;
        match t.as_slice() {
            b"}" => return Some(ops),
            b"{" => pending.push(parse_proc(tokens, pos, depth + 1)?),
            b"if" => {
                let p = pending.pop()?;
                ops.push(PsOp::If(p));
            }
            b"ifelse" => {
                let b = pending.pop()?;
                let a = pending.pop()?;
                ops.push(PsOp::IfElse(a, b));
            }
            b"true" => ops.push(PsOp::Bool(true)),
            b"false" => ops.push(PsOp::Bool(false)),
            _ => {
                if let Some(n) = std::str::from_utf8(t)
                    .ok()
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    ops.push(PsOp::Num(n));
                } else {
                    ops.push(PsOp::Op(t.clone()));
                }
            }
        }
    }
    Some(ops)
}

fn run_ps(ops: &[PsOp], st: &mut Vec<PsVal>, budget: &mut u32) -> Option<()> {
    for op in ops {
        *budget = budget.checked_sub(1)?;
        if st.len() > 1000 {
            return None;
        }
        match op {
            PsOp::Num(n) => st.push(PsVal::Num(*n)),
            PsOp::Bool(b) => st.push(PsVal::Bool(*b)),
            PsOp::If(p) => {
                if st.pop()?.truthy() {
                    run_ps(p, st, budget)?;
                }
            }
            PsOp::IfElse(a, b) => {
                if st.pop()?.truthy() {
                    run_ps(a, st, budget)?;
                } else {
                    run_ps(b, st, budget)?;
                }
            }
            PsOp::Op(name) => ps_operator(name, st)?,
        }
    }
    Some(())
}

fn ps_operator(name: &[u8], st: &mut Vec<PsVal>) -> Option<()> {
    use PsVal::{Bool, Num};
    macro_rules! pop {
        () => {
            st.pop()?.num()
        };
    }
    macro_rules! unary {
        ($f:expr) => {{
            let a = pop!();
            st.push(Num($f(a)));
        }};
    }
    macro_rules! binary {
        ($f:expr) => {{
            let b = pop!();
            let a = pop!();
            st.push(Num($f(a, b)));
        }};
    }
    macro_rules! cmp {
        ($f:expr) => {{
            let b = pop!();
            let a = pop!();
            st.push(Bool($f(a, b)));
        }};
    }
    match name {
        b"abs" => unary!(f64::abs),
        b"add" => binary!(|a, b| a + b),
        b"sub" => binary!(|a, b| a - b),
        b"mul" => binary!(|a, b| a * b),
        b"div" => binary!(|a: f64, b: f64| if b == 0.0 { 0.0 } else { a / b }),
        b"idiv" => binary!(|a: f64, b: f64| {
            let b = b.trunc();
            if b == 0.0 {
                0.0
            } else {
                (a.trunc() / b).trunc()
            }
        }),
        b"mod" => binary!(|a: f64, b: f64| {
            let b = b.trunc();
            if b == 0.0 { 0.0 } else { a.trunc() % b }
        }),
        b"neg" => unary!(|a: f64| -a),
        b"ceiling" => unary!(f64::ceil),
        b"floor" => unary!(f64::floor),
        b"round" => unary!(|a: f64| (a + 0.5).floor()),
        b"truncate" | b"cvi" => unary!(f64::trunc),
        b"cvr" => {}
        b"sqrt" => unary!(|a: f64| a.max(0.0).sqrt()),
        b"sin" => unary!(|a: f64| a.to_radians().sin()),
        b"cos" => unary!(|a: f64| a.to_radians().cos()),
        b"atan" => binary!(|num: f64, den: f64| {
            let d = num.atan2(den).to_degrees();
            if d < 0.0 { d + 360.0 } else { d }
        }),
        b"exp" => binary!(f64::powf),
        b"ln" => unary!(|a: f64| if a > 0.0 { a.ln() } else { 0.0 }),
        b"log" => unary!(|a: f64| if a > 0.0 { a.log10() } else { 0.0 }),
        b"eq" => cmp!(|a, b| a == b),
        b"ne" => cmp!(|a, b| a != b),
        b"gt" => cmp!(|a, b| a > b),
        b"ge" => cmp!(|a, b| a >= b),
        b"lt" => cmp!(|a, b| a < b),
        b"le" => cmp!(|a, b| a <= b),
        b"and" | b"or" | b"xor" => {
            let b = st.pop()?;
            let a = st.pop()?;
            let v = match (a, b) {
                (Bool(x), Bool(y)) => Bool(match name {
                    b"and" => x && y,
                    b"or" => x || y,
                    _ => x ^ y,
                }),
                _ => {
                    let (x, y) = (a.num() as i64, b.num() as i64);
                    Num(match name {
                        b"and" => x & y,
                        b"or" => x | y,
                        _ => x ^ y,
                    } as f64)
                }
            };
            st.push(v);
        }
        b"not" => {
            let v = match st.pop()? {
                Bool(b) => Bool(!b),
                Num(n) => Num(!(n as i64) as f64),
            };
            st.push(v);
        }
        b"bitshift" => {
            let s = pop!() as i64;
            let a = pop!() as i64;
            let v = if s >= 0 {
                a.checked_shl(s as u32).unwrap_or(0)
            } else {
                a.checked_shr((-s) as u32).unwrap_or(0)
            };
            st.push(Num(v as f64));
        }
        b"pop" => {
            st.pop()?;
        }
        b"dup" => {
            let v = *st.last()?;
            st.push(v);
        }
        b"exch" => {
            let n = st.len();
            if n < 2 {
                return None;
            }
            st.swap(n - 1, n - 2);
        }
        b"copy" => {
            let n = pop!() as usize;
            let len = st.len();
            if n > len {
                return None;
            }
            for i in len - n..len {
                st.push(st[i]);
            }
        }
        b"index" => {
            let n = pop!() as usize;
            let len = st.len();
            if n >= len {
                return None;
            }
            st.push(st[len - 1 - n]);
        }
        b"roll" => {
            let j = pop!() as i64;
            let n = pop!() as usize;
            let len = st.len();
            if n > len {
                return None;
            }
            if n > 0 {
                let slice = &mut st[len - n..];
                let j = j.rem_euclid(n as i64) as usize;
                slice.rotate_right(j);
            }
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postscript_calculator() {
        let ops = parse_ps(b"{ 2 mul dup 1 gt { pop 1 } if }").unwrap();
        let f = Function::PostScript {
            domain: vec![[0.0, 1.0]],
            range: vec![[0.0, 1.0]],
            ops,
        };
        assert_eq!(f.eval(&[0.25]), vec![0.5]);
        assert_eq!(f.eval(&[0.75]), vec![1.0]);
    }

    #[test]
    fn stitching_and_exponential() {
        let a = Function::Exponential {
            domain: [0.0, 1.0],
            c0: vec![0.0],
            c1: vec![1.0],
            n: 1.0,
        };
        let f = Function::Stitching {
            domain: [0.0, 1.0],
            functions: vec![a.clone(), a],
            bounds: vec![0.5],
            encode: vec![[0.0, 1.0], [1.0, 0.0]],
        };
        assert!((f.eval(&[0.25])[0] - 0.5).abs() < 1e-5);
        assert!((f.eval(&[0.75])[0] - 0.5).abs() < 1e-5);
        assert!((f.eval(&[1.0])[0] - 0.0).abs() < 1e-5);
    }

    #[test]
    fn unpacks_samples_of_every_width() {
        let data: Vec<u8> = (0..40u32).map(|i| (i * 89 + 7) as u8).collect();
        for bps in [1, 2, 4, 8, 12, 16, 24, 32] {
            let total = 400 / bps as usize; // Runs past the end of the data.
            let max = ((1u64 << bps) - 1) as f32;
            let bit = |i: usize| data.get(i / 8).map_or(0, |b| (b >> (7 - i % 8)) & 1);
            let expected: Vec<f32> = (0..total)
                .map(|n| {
                    (0..bps as usize)
                        .fold(0u64, |v, k| v << 1 | u64::from(bit(n * bps as usize + k)))
                        as f32
                        / max
                })
                .collect();
            assert_eq!(
                super::unpack_samples(&data, bps, total),
                expected,
                "{bps} bits"
            );
        }
    }
}
