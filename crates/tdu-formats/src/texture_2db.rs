use std::error::Error;
use std::fmt;

const HEADER_LEN: usize = 80;
const FOOTER_LEN: usize = 16;
const MAGIC_OFFSET: usize = 12;
const VIEW_FORMAT_OFFSET: usize = 60;
const MAGIC: &[u8; 8] = b".2DBBMAP";
const VIEW_FORMAT_R8G8B8A8: u32 = 1;
const VIEW_FORMAT_DXT1: u32 = 23;
const VIEW_FORMAT_DXT5: u32 = 27;
const VIEW_FORMAT_SRGB_R8G8B8A8: u32 = 29;
const VIEW_FORMAT_SRGB_DXT1: u32 = 51;
const VIEW_FORMAT_SRGB_DXT5: u32 = 55;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockCompression {
    Bc1,
    Bc3,
    Rgba8,
}

impl fmt::Display for BlockCompression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bc1 => f.write_str("BC1/DXT1"),
            Self::Bc3 => f.write_str("BC3/DXT5"),
            Self::Rgba8 => f.write_str("RGBA8"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Texture2DbError {
    TooSmall {
        actual: usize,
    },
    InvalidMagic,
    InvalidDimensions {
        width: u16,
        height: u16,
    },
    InvalidMipCount(u8),
    UnsupportedFormat(u32),
    SizeOverflow,
    AllocationFailed { bytes: usize },
    UnsupportedPayload {
        width: u16,
        height: u16,
        mip_count: u8,
        payload_len: usize,
    },
    TruncatedBaseMip {
        expected: usize,
        actual: usize,
    },
}

impl fmt::Display for Texture2DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooSmall { actual } => write!(f, "2DB file is too small: {actual} bytes"),
            Self::InvalidMagic => f.write_str("not a supported TDU .2DB BMAP texture"),
            Self::InvalidDimensions { width, height } => {
                write!(f, "invalid texture dimensions {width}x{height}")
            }
            Self::InvalidMipCount(count) => write!(f, "invalid mip count {count}"),
            Self::UnsupportedFormat(format) => {
                write!(f, "unsupported TDU 2DB view format {format}")
            }
            Self::SizeOverflow => f.write_str("2DB texture size overflows the platform"),
            Self::AllocationFailed { bytes } => write!(f, "cannot allocate {bytes} bytes for decoded 2DB texture"),
            Self::UnsupportedPayload {
                width,
                height,
                mip_count,
                payload_len,
            } => write!(
                f,
                "unsupported 2DB payload: {width}x{height}, {mip_count} mips, {payload_len} bytes"
            ),
            Self::TruncatedBaseMip { expected, actual } => write!(
                f,
                "texture payload is truncated: need {expected} bytes for base mip, got {actual}"
            ),
        }
    }
}

impl Error for Texture2DbError {}

#[derive(Debug)]
pub struct Texture2Db<'a> {
    pub declared_file_size: u32,
    pub bitmap_hash: u64,
    pub name: String,
    pub width: u16,
    pub height: u16,
    pub depth: u16,
    pub flags: u32,
    pub array_length: u16,
    pub mip_count: u8,
    pub header_mip_count: u8,
    pub header_mip_shadow: u8,
    pub view_format: u32,
    pub compression: BlockCompression,
    payload: &'a [u8],
    base_mip_len: usize,
}

impl<'a> Texture2Db<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Texture2DbError> {
        if bytes.len() < HEADER_LEN + FOOTER_LEN {
            return Err(Texture2DbError::TooSmall {
                actual: bytes.len(),
            });
        }

        if bytes.get(MAGIC_OFFSET..MAGIC_OFFSET + MAGIC.len()) != Some(MAGIC.as_slice()) {
            return Err(Texture2DbError::InvalidMagic);
        }

        let declared_file_size = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let bitmap_hash = u64::from_le_bytes(bytes[32..40].try_into().unwrap());
        let name = String::from_utf8_lossy(&bytes[32..40])
            .trim_end_matches('\0')
            .to_owned();
        let width = u16::from_le_bytes(bytes[40..42].try_into().unwrap());
        let height = u16::from_le_bytes(bytes[42..44].try_into().unwrap());
        let depth = u16::from_le_bytes(bytes[44..46].try_into().unwrap());
        let header_mip_count = bytes[46];
        let header_mip_shadow = bytes[47];
        let flags = u32::from_le_bytes(bytes[48..52].try_into().unwrap());
        let array_length = if flags & 0x40 != 0 {
            6
        } else if flags & 0x800 != 0 {
            depth.max(1)
        } else {
            1
        };
        let view_format = u32::from_le_bytes(
            bytes[VIEW_FORMAT_OFFSET..VIEW_FORMAT_OFFSET + 4]
                .try_into()
                .unwrap(),
        );

        if width == 0 || height == 0 {
            return Err(Texture2DbError::InvalidDimensions { width, height });
        }
        if header_mip_count == 0 || header_mip_count > max_mip_count(width, height) {
            return Err(Texture2DbError::InvalidMipCount(header_mip_count));
        }

        let compression = match view_format {
            VIEW_FORMAT_DXT1 | VIEW_FORMAT_SRGB_DXT1 => BlockCompression::Bc1,
            VIEW_FORMAT_DXT5 | VIEW_FORMAT_SRGB_DXT5 => BlockCompression::Bc3,
            VIEW_FORMAT_R8G8B8A8 | VIEW_FORMAT_SRGB_R8G8B8A8 => BlockCompression::Rgba8,
            _ => return Err(Texture2DbError::UnsupportedFormat(view_format)),
        };
        let base_mip_len = mip_level_len(width, height, compression)
            .ok_or(Texture2DbError::SizeOverflow)?;
        let payload = &bytes[HEADER_LEN..bytes.len() - FOOTER_LEN];
        let mip_count = infer_mip_count(
            width,
            height,
            header_mip_count,
            payload.len(),
            compression,
            array_length,
        )
        .ok_or(Texture2DbError::UnsupportedPayload {
            width,
            height,
            mip_count: header_mip_count,
            payload_len: payload.len(),
        })?;

        Ok(Self {
            declared_file_size,
            bitmap_hash,
            name,
            width,
            height,
            depth,
            flags,
            array_length,
            mip_count,
            header_mip_count,
            header_mip_shadow,
            view_format,
            compression,
            payload,
            base_mip_len,
        })
    }

    pub fn payload(&self) -> &'a [u8] {
        self.payload
    }

    pub fn is_srgb(&self) -> bool {
        matches!(
            self.view_format,
            VIEW_FORMAT_SRGB_R8G8B8A8 | VIEW_FORMAT_SRGB_DXT1 | VIEW_FORMAT_SRGB_DXT5
        )
    }

    pub fn base_mip_len(&self) -> usize {
        self.base_mip_len
    }

    pub fn decode_base_rgba8(&self) -> Result<Vec<u8>, Texture2DbError> {
        let expected = mip_level_len(self.width, self.height, self.compression)
            .ok_or(Texture2DbError::SizeOverflow)?;
        if expected != self.base_mip_len {
            return Err(Texture2DbError::UnsupportedPayload {
                width: self.width,
                height: self.height,
                mip_count: self.mip_count,
                payload_len: self.payload.len(),
            });
        }
        if self.payload.len() < expected {
            return Err(Texture2DbError::TruncatedBaseMip {
                expected,
                actual: self.payload.len(),
            });
        }

        let output_len = rgba_level_len(self.width, self.height)
            .ok_or(Texture2DbError::SizeOverflow)?;
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(output_len)
            .map_err(|_| Texture2DbError::AllocationFailed { bytes: output_len })?;
        if self.compression == BlockCompression::Rgba8 {
            rgba.extend_from_slice(&self.payload[..expected]);
            return Ok(rgba);
        }
        rgba.resize(output_len, 0);
        let block_bytes = match self.compression {
            BlockCompression::Bc1 => 8,
            BlockCompression::Bc3 => 16,
            BlockCompression::Rgba8 => unreachable!(),
        };
        let blocks_x = (self.width as usize).div_ceil(4);
        let blocks_y = (self.height as usize).div_ceil(4);

        for by in 0..blocks_y {
            for bx in 0..blocks_x {
                let block_index = by * blocks_x + bx;
                let start = block_index * block_bytes;
                let block = &self.payload[start..start + block_bytes];

                let pixels = match self.compression {
                    BlockCompression::Bc1 => decode_bc1_block(block),
                    BlockCompression::Bc3 => decode_bc3_block(block),
                    BlockCompression::Rgba8 => unreachable!(),
                };

                copy_block(
                    &mut rgba,
                    self.width as usize,
                    self.height as usize,
                    bx,
                    by,
                    &pixels,
                );
            }
        }

        Ok(rgba)
    }
}

fn infer_mip_count(
    width: u16,
    height: u16,
    header_mip_count: u8,
    payload_len: usize,
    compression: BlockCompression,
    array_length: u16,
) -> Option<u8> {
    let array_length = usize::from(array_length.max(1));
    if expected_payload_len(width, height, header_mip_count, compression)
        .and_then(|len| len.checked_mul(array_length)) == Some(payload_len)
    {
        return Some(header_mip_count);
    }

    let extended_mip_count = header_mip_count.checked_add(1)?;
    if expected_payload_len(width, height, extended_mip_count, compression)
        .and_then(|len| len.checked_mul(array_length)) == Some(payload_len)
    {
        return Some(extended_mip_count);
    }

    None
}

fn expected_payload_len(
    width: u16,
    height: u16,
    mip_count: u8,
    compression: BlockCompression,
) -> Option<usize> {
    if width == 0 || height == 0 || mip_count == 0 || mip_count > max_mip_count(width, height) {
        return None;
    }
    let mut width = width;
    let mut height = height;
    let mut total = 0usize;

    for _ in 0..mip_count {
        total = total.checked_add(mip_level_len(width, height, compression)?)?;
        width = (width / 2).max(1);
        height = (height / 2).max(1);
    }

    Some(total)
}

fn max_mip_count(width: u16, height: u16) -> u8 {
    (u16::BITS - width.max(height).leading_zeros()) as u8
}

fn mip_level_len(width: u16, height: u16, compression: BlockCompression) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    match compression {
        BlockCompression::Bc1 => block_level_len(width, height, 8),
        BlockCompression::Bc3 => block_level_len(width, height, 16),
        BlockCompression::Rgba8 => rgba_level_len(width, height),
    }
}

fn rgba_level_len(width: u16, height: u16) -> Option<usize> {
    let len = usize::from(width).checked_mul(usize::from(height))?.checked_mul(4)?;
    (len <= isize::MAX as usize).then_some(len)
}

fn block_level_len(width: u16, height: u16, block_bytes: usize) -> Option<usize> {
    let blocks_x = usize::from(width).div_ceil(4);
    let blocks_y = usize::from(height).div_ceil(4);
    let len = blocks_x.max(1).checked_mul(blocks_y.max(1))?.checked_mul(block_bytes)?;
    (len <= isize::MAX as usize).then_some(len)
}

fn copy_block(
    out: &mut [u8],
    width: usize,
    height: usize,
    block_x: usize,
    block_y: usize,
    pixels: &[[u8; 4]; 16],
) {
    for py in 0..4 {
        for px in 0..4 {
            let x = block_x * 4 + px;
            let y = block_y * 4 + py;
            if x >= width || y >= height {
                continue;
            }

            let src = pixels[py * 4 + px];
            let dst = (y * width + x) * 4;
            out[dst..dst + 4].copy_from_slice(&src);
        }
    }
}

fn decode_bc1_block(block: &[u8]) -> [[u8; 4]; 16] {
    let color0 = u16::from_le_bytes([block[0], block[1]]);
    let color1 = u16::from_le_bytes([block[2], block[3]]);
    let mut palette = [[0u8; 4]; 4];
    palette[0] = rgb565(color0);
    palette[1] = rgb565(color1);

    if color0 > color1 {
        palette[2] = interpolate_rgba(palette[0], palette[1], 2, 1, 3);
        palette[3] = interpolate_rgba(palette[0], palette[1], 1, 2, 3);
    } else {
        palette[2] = interpolate_rgba(palette[0], palette[1], 1, 1, 2);
        palette[3] = [0, 0, 0, 0];
    }

    let indices = u32::from_le_bytes(block[4..8].try_into().unwrap());
    let mut out = [[0u8; 4]; 16];
    for (i, pixel) in out.iter_mut().enumerate() {
        let index = ((indices >> (2 * i)) & 0x3) as usize;
        *pixel = palette[index];
    }
    out
}

fn decode_bc3_block(block: &[u8]) -> [[u8; 4]; 16] {
    let alpha0 = block[0];
    let alpha1 = block[1];
    let alpha_palette = bc3_alpha_palette(alpha0, alpha1);

    let mut alpha_bits = 0u64;
    for i in 0..6 {
        alpha_bits |= (block[2 + i] as u64) << (8 * i);
    }

    let color0 = u16::from_le_bytes([block[8], block[9]]);
    let color1 = u16::from_le_bytes([block[10], block[11]]);
    let mut colors = [[0u8; 4]; 4];
    colors[0] = rgb565(color0);
    colors[1] = rgb565(color1);
    colors[2] = interpolate_rgba(colors[0], colors[1], 2, 1, 3);
    colors[3] = interpolate_rgba(colors[0], colors[1], 1, 2, 3);

    let color_bits = u32::from_le_bytes(block[12..16].try_into().unwrap());
    let mut out = [[0u8; 4]; 16];

    for (i, pixel) in out.iter_mut().enumerate() {
        let color_index = ((color_bits >> (2 * i)) & 0x3) as usize;
        let alpha_index = ((alpha_bits >> (3 * i)) & 0x7) as usize;
        *pixel = colors[color_index];
        pixel[3] = alpha_palette[alpha_index];
    }

    out
}

fn rgb565(value: u16) -> [u8; 4] {
    let r5 = ((value >> 11) & 0x1f) as u8;
    let g6 = ((value >> 5) & 0x3f) as u8;
    let b5 = (value & 0x1f) as u8;

    [
        ((r5 as u16 * 255 + 15) / 31) as u8,
        ((g6 as u16 * 255 + 31) / 63) as u8,
        ((b5 as u16 * 255 + 15) / 31) as u8,
        255,
    ]
}

fn interpolate_rgba(a: [u8; 4], b: [u8; 4], wa: u16, wb: u16, denom: u16) -> [u8; 4] {
    let mut out = [0u8; 4];
    for i in 0..4 {
        out[i] = ((a[i] as u16 * wa + b[i] as u16 * wb) / denom) as u8;
    }
    out
}

fn bc3_alpha_palette(a0: u8, a1: u8) -> [u8; 8] {
    let mut values = [0u8; 8];
    values[0] = a0;
    values[1] = a1;

    if a0 > a1 {
        for i in 1..=6 {
            values[i + 1] = (((7 - i) as u16 * a0 as u16 + i as u16 * a1 as u16) / 7) as u8;
        }
    } else {
        for i in 1..=4 {
            values[i + 1] = (((5 - i) as u16 * a0 as u16 + i as u16 * a1 as u16) / 5) as u8;
        }
        values[6] = 0;
        values[7] = 255;
    }

    values
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_bc3_texture() -> Vec<u8> {
        let mut bytes = vec![0u8; HEADER_LEN + 16 + FOOTER_LEN];
        let total_len = bytes.len() as u32;
        bytes[0..4].copy_from_slice(&2u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&total_len.to_le_bytes());
        bytes[12..20].copy_from_slice(MAGIC);
        bytes[32..36].copy_from_slice(b"TEST");
        bytes[40..42].copy_from_slice(&4u16.to_le_bytes());
        bytes[42..44].copy_from_slice(&4u16.to_le_bytes());
        bytes[46] = 1;
        bytes[47] = 1;
        bytes[VIEW_FORMAT_OFFSET..VIEW_FORMAT_OFFSET + 4]
            .copy_from_slice(&VIEW_FORMAT_SRGB_DXT5.to_le_bytes());

        let block = &mut bytes[HEADER_LEN..HEADER_LEN + 16];
        block[0] = 255;
        block[1] = 0;
        block[8..10].copy_from_slice(&0xf800u16.to_le_bytes());
        block[10..12].copy_from_slice(&0u16.to_le_bytes());
        bytes
    }

    #[test]
    fn parses_known_layout_and_infers_bc3() {
        let bytes = synthetic_bc3_texture();
        let texture = Texture2Db::parse(&bytes).unwrap();
        assert_eq!(texture.name, "TEST");
        assert_eq!((texture.width, texture.height), (4, 4));
        assert_eq!(texture.mip_count, 1);
        assert_eq!(texture.compression, BlockCompression::Bc3);
        assert_eq!(texture.base_mip_len(), 16);
        assert!(texture.is_srgb());

        let mut linear_bytes = bytes.clone();
        linear_bytes[VIEW_FORMAT_OFFSET..VIEW_FORMAT_OFFSET + 4]
            .copy_from_slice(&VIEW_FORMAT_DXT5.to_le_bytes());
        assert!(!Texture2Db::parse(&linear_bytes).unwrap().is_srgb());
    }

    #[test]
    fn decodes_simple_bc3_block() {
        let bytes = synthetic_bc3_texture();
        let texture = Texture2Db::parse(&bytes).unwrap();
        let rgba = texture.decode_base_rgba8().unwrap();

        assert_eq!(rgba.len(), 4 * 4 * 4);
        for pixel in rgba.chunks_exact(4) {
            assert_eq!(pixel, [255, 0, 0, 255]);
        }
    }

    #[test]
    fn known_tdu_sizes_match_bc3_mip_chains() {
        assert_eq!(
            expected_payload_len(1024, 256, 7, BlockCompression::Bc3),
            Some(349_504)
        );
        assert_eq!(
            expected_payload_len(1024, 128, 6, BlockCompression::Bc3),
            Some(174_720)
        );
    }

    #[test]
    fn accepts_world_texture_tail_mip_beyond_header_count() {
        let payload_len = expected_payload_len(1024, 1024, 10, BlockCompression::Bc1).unwrap();
        assert_eq!(payload_len, 699_056);

        let mut bytes = vec![0u8; HEADER_LEN + payload_len + FOOTER_LEN];
        let total_len = bytes.len() as u32;
        bytes[0..4].copy_from_slice(&2u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&total_len.to_le_bytes());
        bytes[12..20].copy_from_slice(MAGIC);
        bytes[32..37].copy_from_slice(b"WORLD");
        bytes[40..42].copy_from_slice(&1024u16.to_le_bytes());
        bytes[42..44].copy_from_slice(&1024u16.to_le_bytes());
        bytes[46] = 9;
        bytes[47] = 9;
        bytes[VIEW_FORMAT_OFFSET..VIEW_FORMAT_OFFSET + 4]
            .copy_from_slice(&VIEW_FORMAT_SRGB_DXT1.to_le_bytes());

        let texture = Texture2Db::parse(&bytes).unwrap();
        assert_eq!(texture.header_mip_count, 9);
        assert_eq!(texture.header_mip_shadow, 9);
        assert_eq!(texture.mip_count, 10);
        assert_eq!(texture.compression, BlockCompression::Bc1);
        assert!(texture.is_srgb());
    }

    #[test]
    fn decodes_srgb_rgba8_base_mip() {
        let payload_len = expected_payload_len(4, 4, 1, BlockCompression::Rgba8).unwrap();
        let mut bytes = vec![0u8; HEADER_LEN + payload_len + FOOTER_LEN];
        let total_len = bytes.len() as u32;
        bytes[0..4].copy_from_slice(&2u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&total_len.to_le_bytes());
        bytes[12..20].copy_from_slice(MAGIC);
        bytes[32..36].copy_from_slice(b"RGBA");
        bytes[40..42].copy_from_slice(&4u16.to_le_bytes());
        bytes[42..44].copy_from_slice(&4u16.to_le_bytes());
        bytes[46] = 1;
        bytes[47] = 1;
        bytes[VIEW_FORMAT_OFFSET..VIEW_FORMAT_OFFSET + 4]
            .copy_from_slice(&VIEW_FORMAT_SRGB_R8G8B8A8.to_le_bytes());
        for (index, byte) in bytes[HEADER_LEN..HEADER_LEN + payload_len]
            .iter_mut()
            .enumerate()
        {
            *byte = index as u8;
        }

        let texture = Texture2Db::parse(&bytes).unwrap();
        assert_eq!(texture.view_format, VIEW_FORMAT_SRGB_R8G8B8A8);
        assert_eq!(texture.compression, BlockCompression::Rgba8);
        assert!(texture.is_srgb());
        assert_eq!(
            texture.decode_base_rgba8().unwrap(),
            bytes[HEADER_LEN..HEADER_LEN + payload_len]
        );
    }

    #[test]
    fn rejects_large_texture_dimensions_with_tiny_payload_without_panicking() {
        let mut bytes = synthetic_bc3_texture();
        bytes.truncate(HEADER_LEN + FOOTER_LEN);
        bytes[40..42].copy_from_slice(&u16::MAX.to_le_bytes());
        bytes[42..44].copy_from_slice(&u16::MAX.to_le_bytes());
        for format in [VIEW_FORMAT_DXT5, VIEW_FORMAT_R8G8B8A8] {
            bytes[VIEW_FORMAT_OFFSET..VIEW_FORMAT_OFFSET + 4].copy_from_slice(&format.to_le_bytes());
            assert!(matches!(
                Texture2Db::parse(&bytes),
                Err(Texture2DbError::SizeOverflow | Texture2DbError::UnsupportedPayload { .. })
            ));
        }
    }

    #[test]
    fn rejects_mip_chain_that_repeats_one_by_one_level() {
        let mut bytes = synthetic_bc3_texture();
        bytes[40..42].copy_from_slice(&1u16.to_le_bytes());
        bytes[42..44].copy_from_slice(&1u16.to_le_bytes());
        bytes[46] = 2;
        bytes[VIEW_FORMAT_OFFSET..VIEW_FORMAT_OFFSET + 4].copy_from_slice(&VIEW_FORMAT_DXT1.to_le_bytes());
        assert!(matches!(Texture2Db::parse(&bytes), Err(Texture2DbError::InvalidMipCount(2))));
        bytes[46] = 1;
        assert!(matches!(Texture2Db::parse(&bytes), Err(Texture2DbError::UnsupportedPayload { .. })));
    }
}
