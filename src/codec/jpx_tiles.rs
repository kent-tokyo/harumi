//! Splits a tiled JPEG 2000 image into one image per tile, so the tiles can
//! be decoded on several threads.
//!
//! Every tile is coded on its own. A copy of the image whose area is one
//! tile, at the same place on the reference grid, decodes to exactly the
//! pixels of that tile.

/// One tile of a tiled image, as an image of its own.
pub(super) struct TileImage {
    /// The tile as a complete JP2 file or raw codestream.
    pub(super) data: Vec<u8>,
    /// Where the tile lies in the full image.
    pub(super) x: usize,
    pub(super) y: usize,
    pub(super) width: usize,
    pub(super) height: usize,
}

const SOC_SIZ: &[u8] = &[0xFF, 0x4F, 0xFF, 0x51];
const PPM: u16 = 0xFF60;
const SOT: u16 = 0xFF90;
const EOC: [u8; 2] = [0xFF, 0xD9];
/// More tiles than this are decoded as one image.
const MAX_TILES: u64 = 1024;
/// Every tile gets a copy of the headers and boxes around the tile data; an
/// image whose copies would add up to more than this is decoded as one.
const MAX_HEADER_COPIES: usize = 16 << 20;

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        data.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        data.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// The `[start, payload, end)` offsets of the codestream box of a JP2 file.
fn codestream_box(data: &[u8]) -> Option<[usize; 3]> {
    let mut at = 0usize;
    while at < data.len() {
        let short = u64::from(be32(data, at)?);
        let kind = data.get(at + 4..at + 8)?;
        let (len, header) = match short {
            0 => ((data.len() - at) as u64, 8),
            1 => (
                u64::from(be32(data, at + 8)?) << 32 | u64::from(be32(data, at + 12)?),
                16,
            ),
            n => (n, 8),
        };
        let end = at.checked_add(usize::try_from(len).ok()?)?;
        if len < header as u64 || end > data.len() {
            return None;
        }
        if kind == b"jp2c" {
            return Some([at, at + header, end]);
        }
        at = end;
    }
    None
}

/// The tiles of `data`, or `None` when it has a single tile or a layout that
/// is left to the decoder as a whole (subsampled components, packet headers
/// in the main header, anything malformed).
pub(super) fn split(data: &[u8]) -> Option<Vec<TileImage>> {
    let boxed = if data.starts_with(SOC_SIZ) {
        None
    } else {
        Some(codestream_box(data)?)
    };
    let cs = match boxed {
        Some([_, payload, end]) => &data[payload..end],
        None => data,
    };
    if !cs.starts_with(SOC_SIZ) {
        return None;
    }
    let [x1, y1, x0, y0, tw, th, tx0, ty0] = {
        let mut v = [0u32; 8];
        for (i, slot) in v.iter_mut().enumerate() {
            *slot = be32(cs, 8 + 4 * i)?;
        }
        v
    };
    if x0 >= x1 || y0 >= y1 || tw == 0 || th == 0 || tx0 > x0 || ty0 > y0 {
        return None;
    }
    let components = usize::from(be16(cs, 40)?);
    let sizes = cs.get(42..42 + 3 * components)?;
    if sizes
        .as_chunks::<3>()
        .0
        .iter()
        .any(|c| c[1] != 1 || c[2] != 1)
    {
        return None;
    }
    let across = u64::from(x1 - tx0).div_ceil(u64::from(tw));
    let down = u64::from(y1 - ty0).div_ceil(u64::from(th));
    let count = across.checked_mul(down)?;
    if !(2..=MAX_TILES).contains(&count) {
        return None;
    }

    // Marker segments of the main header, up to the first tile-part.
    let mut at = 2usize;
    loop {
        match be16(cs, at)? {
            SOT => break,
            PPM => return None,
            0xFF30..=0xFF3F => at += 2,
            _ => at += 2 + usize::from(be16(cs, at + 2)?),
        }
    }
    let main_header = &cs[..at];
    let around = main_header.len() + (data.len() - cs.len());
    if around.saturating_mul(count as usize) > MAX_HEADER_COPIES {
        return None;
    }

    // Each tile's tile-parts, renumbered to tile 0.
    let mut tiles: Vec<Vec<u8>> = vec![Vec::new(); count as usize];
    while at < cs.len() && cs[at..] != EOC {
        if be16(cs, at)? != SOT {
            return None;
        }
        let index = usize::from(be16(cs, at + 4)?);
        let len = match be32(cs, at + 6)? as usize {
            0 => cs.len() - at - if cs.ends_with(&EOC) { 2 } else { 0 },
            n => n,
        };
        let part = cs.get(at..at.checked_add(len)?)?;
        if part.len() < 12 {
            return None;
        }
        let tile = tiles.get_mut(index)?;
        let start = tile.len();
        tile.extend_from_slice(part);
        tile[start + 4..start + 6].fill(0);
        at += len;
    }

    tiles
        .into_iter()
        .enumerate()
        .map(|(i, parts)| {
            if parts.is_empty() {
                return None;
            }
            let (col, row) = (i as u64 % across, i as u64 / across);
            let left = u64::from(tx0) + col * u64::from(tw);
            let top = u64::from(ty0) + row * u64::from(th);
            let ax0 = left.max(u64::from(x0)) as u32;
            let ay0 = top.max(u64::from(y0)) as u32;
            let ax1 = (left + u64::from(tw)).min(u64::from(x1)) as u32;
            let ay1 = (top + u64::from(th)).min(u64::from(y1)) as u32;
            if ax0 >= ax1 || ay0 >= ay1 {
                return None;
            }
            let mut stream = main_header.to_vec();
            for (at, value) in [
                (8, ax1),
                (12, ay1),
                (16, ax0),
                (20, ay0),
                (32, left as u32),
                (36, top as u32),
            ] {
                stream[at..at + 4].copy_from_slice(&value.to_be_bytes());
            }
            stream.extend_from_slice(&parts);
            stream.extend_from_slice(&EOC);
            let file = match boxed {
                None => stream,
                Some([start, _, end]) => {
                    let mut file = data[..start].to_vec();
                    file.extend_from_slice(&u32::try_from(stream.len() + 8).ok()?.to_be_bytes());
                    file.extend_from_slice(b"jp2c");
                    file.extend_from_slice(&stream);
                    file.extend_from_slice(&data[end..]);
                    file
                }
            };
            Some(TileImage {
                data: file,
                x: (ax0 - x0) as usize,
                y: (ay0 - y0) as usize,
                width: (ax1 - ax0) as usize,
                height: (ay1 - ay0) as usize,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::split;
    use hayro_jpeg2000::{DecodeSettings, DecoderContext, Image};

    fn decode(data: &[u8]) -> (usize, usize, Vec<u8>) {
        let image = Image::new(data, &DecodeSettings::default()).unwrap();
        let mut ctx = DecoderContext::default();
        let samples = image.decode(&mut ctx).unwrap().data_u8();
        (image.width() as usize, image.height() as usize, samples)
    }

    /// Every tile decodes to the pixels it covers in the whole image, for a
    /// JP2 file and for a codestream whose grid and image are offset.
    #[test]
    fn tiles_decode_like_the_whole_image() {
        for (data, count) in [
            (&include_bytes!("../../tests/fixtures/tiled.jp2")[..], 4),
            (&include_bytes!("../../tests/fixtures/tiled.j2k")[..], 8),
        ] {
            let (width, height, whole) = decode(data);
            let tiles = split(data).expect("tiled image");
            assert!(tiles.len() >= count.min(4), "{}", tiles.len());
            let mut covered = 0;
            for tile in &tiles {
                let (w, h, samples) = decode(&tile.data);
                assert_eq!((w, h), (tile.width, tile.height));
                for (y, row) in samples.chunks_exact(w * 3).enumerate() {
                    let at = ((tile.y + y) * width + tile.x) * 3;
                    assert_eq!(row, &whole[at..at + w * 3], "tile at {},{}", tile.x, tile.y);
                }
                covered += w * h;
            }
            assert_eq!(covered, width * height);
        }
    }

    /// Large boxes around the codestream would be copied once per tile.
    #[test]
    fn large_surroundings_are_not_copied_per_tile() {
        let mut data = include_bytes!("../../tests/fixtures/tiled.jp2").to_vec();
        assert!(split(&data).is_some());
        let len = 5u32 << 20;
        data.extend_from_slice(&len.to_be_bytes());
        data.extend_from_slice(b"free");
        data.resize(data.len() + len as usize - 8, 0);
        assert!(split(&data).is_none());
    }

    #[test]
    fn untiled_and_damaged_input_is_not_split() {
        assert!(split(b"").is_none());
        assert!(split(b"not a JPEG 2000 image").is_none());
        let data = include_bytes!("../../tests/fixtures/tiled.j2k");
        for len in [3, 40, 60, data.len() / 2] {
            assert!(split(&data[..len]).is_none(), "length {len}");
        }
    }
}
