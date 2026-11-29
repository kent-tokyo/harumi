//! Render one PDF page to a binary PPM (P6) image, optionally comparing it
//! with a reference PPM (for example Poppler's `pdftoppm` output).
//!
//! Usage:
//!   cargo run --example render_page --features render -- \
//!       <input.pdf> <page> <dpi> <output.ppm> [<reference.ppm> <max-mean-diff>]
//!
//! With a reference, prints a JSON line with the mean absolute channel
//! difference (0–255) and the share of pixels differing by more than 64 in
//! any channel, and exits with status 1 when the mean exceeds the limit.

#[cfg(feature = "render")]
fn read_ppm(path: &str) -> Result<(u32, u32, Vec<u8>), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 && i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        fields.push(String::from_utf8_lossy(&bytes[start..i]).into_owned());
    }
    i += 1;
    if fields.len() < 4 || fields[0] != "P6" || fields[3] != "255" {
        return Err(format!("{path}: not an 8-bit P6 PPM"));
    }
    let w: u32 = fields[1].parse().map_err(|_| "bad width")?;
    let h: u32 = fields[2].parse().map_err(|_| "bad height")?;
    let data = bytes.get(i..i + (w * h * 3) as usize).ok_or("short PPM")?;
    Ok((w, h, data.to_vec()))
}

#[cfg(feature = "render")]
fn main() {
    use harumi::{Document, FontFallbacks, RenderOptions};

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 {
        eprintln!(
            "usage: render_page <input.pdf> <page> <dpi> <output.ppm> [<reference.ppm> <max-mean-diff>]"
        );
        std::process::exit(2);
    }
    let doc = Document::from_file(&args[1]).expect("open PDF");
    let page: u32 = args[2].parse().expect("page number");
    let dpi: f32 = args[3].parse().expect("dpi");
    let opts = RenderOptions::new()
        .with_scale(dpi / 72.0)
        .with_fallback_fonts(FontFallbacks::from_system());
    let started = std::time::Instant::now();
    let out = doc.render_page(page, &opts).expect("render");
    let elapsed = started.elapsed();
    if std::env::var_os("HARUMI_RENDER_REPEAT").is_some() {
        // Time a second render with a warm cache (fonts, images, parsing).
        let cache = std::sync::Arc::new(harumi::RenderCache::new());
        let cached = opts.clone().with_cache(cache);
        doc.render_page(page, &cached).expect("render");
        let t = std::time::Instant::now();
        doc.render_page(page, &cached).expect("render");
        eprintln!(
            "cached render: {:.1} ms",
            t.elapsed().as_secs_f64() * 1000.0
        );
    }
    let mut rgb = Vec::with_capacity(out.data.len() / 4 * 3);
    for px in out.data.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    let mut ppm = format!("P6\n{} {}\n255\n", out.width, out.height).into_bytes();
    ppm.extend_from_slice(&rgb);
    std::fs::write(&args[4], ppm).expect("write PPM");
    for w in &out.warnings {
        eprintln!(
            "warning: {}{}",
            w.operator
                .as_deref()
                .map(|o| format!("[{o}] "))
                .unwrap_or_default(),
            w.message
        );
    }

    if args.len() >= 7 {
        let limit: f64 = args[6].parse().expect("max mean diff");
        let (rw, rh, reference) = read_ppm(&args[5]).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(2);
        });
        // Rasterisers may round the page size differently by a pixel.
        let w = rw.min(out.width) as usize;
        let h = rh.min(out.height) as usize;
        if (rw as i64 - out.width as i64).abs() > 1 || (rh as i64 - out.height as i64).abs() > 1 {
            eprintln!(
                "size mismatch: harumi {}x{}, reference {rw}x{rh}",
                out.width, out.height
            );
            std::process::exit(1);
        }
        let mut sum = 0u64;
        let mut bad = 0u64;
        for y in 0..h {
            for x in 0..w {
                let a = &rgb[(y * out.width as usize + x) * 3..][..3];
                let b = &reference[(y * rw as usize + x) * 3..][..3];
                let mut worst = 0u8;
                for c in 0..3 {
                    let d = a[c].abs_diff(b[c]);
                    sum += d as u64;
                    worst = worst.max(d);
                }
                if worst > 64 {
                    bad += 1;
                }
            }
        }
        let n = (w * h) as f64;
        let mean = sum as f64 / (n * 3.0);
        let bad_ratio = bad as f64 / n;
        println!(
            "{{\"input\":{:?},\"page\":{page},\"width\":{},\"height\":{},\"mean_abs_diff\":{mean:.3},\"bad_pixel_ratio\":{bad_ratio:.5},\"limit\":{limit},\"render_ms\":{:.1},\"warnings\":{}}}",
            args[1],
            out.width,
            out.height,
            elapsed.as_secs_f64() * 1000.0,
            out.warnings.len()
        );
        if mean > limit {
            std::process::exit(1);
        }
    }
}

#[cfg(not(feature = "render"))]
fn main() {
    eprintln!("this example needs `--features render`");
}
