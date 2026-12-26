use std::error::Error;
use std::fmt;

const HEADER_LEN: usize = 0x30;
const ITEM_LEN: usize = 0x50;
const MAGIC_SPRP: u32 = 0x5052_5053;
const MAGIC_ROPA: u32 = 0x4150_4f52;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoadPatchItem {
    pub corners: [[f32; 3]; 4],
    pub atlas_index: u16,
    pub bucket: u8,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoadPatchFile {
    pub items: Vec<RoadPatchItem>,
}

impl RoadPatchFile {
    pub fn parse(bytes: &[u8]) -> Result<Self, RoadPatchError> {
        if bytes.len() < HEADER_LEN {
            return Err(RoadPatchError::TooSmall {
                actual: bytes.len(),
            });
        }
        if read_u16(bytes, 0) != 1 || read_u16(bytes, 2) != 1 {
            return Err(RoadPatchError::UnsupportedVersion {
                major: read_u16(bytes, 0),
                minor: read_u16(bytes, 2),
            });
        }
        if read_u32(bytes, 0x0c) != MAGIC_SPRP || read_u32(bytes, 0x10) != MAGIC_ROPA {
            return Err(RoadPatchError::InvalidMagic);
        }

        let item_count = read_i32(bytes, 0x20);
        if item_count < 0 {
            return Err(RoadPatchError::InvalidItemCount(item_count));
        }
        let item_count = usize::try_from(item_count)
            .map_err(|_| RoadPatchError::InvalidItemCount(item_count))?;
        let required = item_count
            .checked_mul(ITEM_LEN)
            .and_then(|len| HEADER_LEN.checked_add(len))
            .ok_or(RoadPatchError::ItemCountOverflow)?;
        if required > bytes.len() {
            return Err(RoadPatchError::TruncatedItems {
                expected: required,
                actual: bytes.len(),
            });
        }

        let mut items = Vec::with_capacity(item_count);
        for index in 0..item_count {
            let offset = HEADER_LEN + index * ITEM_LEN;
            let item = &bytes[offset..offset + ITEM_LEN];
            let mut corners = [[0.0; 3]; 4];
            for (corner_index, corner) in corners.iter_mut().enumerate() {
                let base = corner_index * 12;
                *corner = [
                    read_f32(item, base),
                    read_f32(item, base + 4),
                    read_f32(item, base + 8),
                ];
                if corner.iter().any(|value| !value.is_finite()) {
                    return Err(RoadPatchError::NonFiniteCorner {
                        item_index: index,
                        corner_index,
                    });
                }
            }
            items.push(RoadPatchItem {
                corners,
                atlas_index: read_u16(item, 0x4a),
                bucket: item[0x4c].min(1),
            });
        }

        Ok(Self { items })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoadPatchError {
    TooSmall {
        actual: usize,
    },
    UnsupportedVersion {
        major: u16,
        minor: u16,
    },
    InvalidMagic,
    InvalidItemCount(i32),
    ItemCountOverflow,
    TruncatedItems {
        expected: usize,
        actual: usize,
    },
    NonFiniteCorner {
        item_index: usize,
        corner_index: usize,
    },
}

impl fmt::Display for RoadPatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooSmall { actual } => {
                write!(f, "road patch stream is too small: {actual} bytes")
            }
            Self::UnsupportedVersion { major, minor } => {
                write!(f, "unsupported road patch version {major}.{minor}")
            }
            Self::InvalidMagic => write!(f, "invalid road patch magic"),
            Self::InvalidItemCount(count) => write!(f, "invalid road patch item count {count}"),
            Self::ItemCountOverflow => write!(f, "road patch item count overflows address space"),
            Self::TruncatedItems { expected, actual } => write!(
                f,
                "road patch items are truncated: need {expected} bytes, have {actual}"
            ),
            Self::NonFiniteCorner {
                item_index,
                corner_index,
            } => write!(
                f,
                "road patch item {item_index} corner {corner_index} has a non-finite coordinate"
            ),
        }
    }
}

impl Error for RoadPatchError {}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn read_i32(bytes: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn read_f32(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_one_road_patch_item() {
        let mut bytes = vec![0u8; HEADER_LEN + ITEM_LEN];
        bytes[0..2].copy_from_slice(&1u16.to_le_bytes());
        bytes[2..4].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x0c..0x10].copy_from_slice(&MAGIC_SPRP.to_le_bytes());
        bytes[0x10..0x14].copy_from_slice(&MAGIC_ROPA.to_le_bytes());
        bytes[0x20..0x24].copy_from_slice(&1i32.to_le_bytes());

        for corner in 0..4 {
            for axis in 0..3 {
                let value = (corner * 10 + axis) as f32;
                let offset = HEADER_LEN + corner * 12 + axis * 4;
                bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        bytes[HEADER_LEN + 0x4a..HEADER_LEN + 0x4c].copy_from_slice(&7u16.to_le_bytes());
        bytes[HEADER_LEN + 0x4c] = 3;

        let patch = RoadPatchFile::parse(&bytes).unwrap();
        assert_eq!(patch.items.len(), 1);
        assert_eq!(patch.items[0].corners[2], [20.0, 21.0, 22.0]);
        assert_eq!(patch.items[0].atlas_index, 7);
        assert_eq!(patch.items[0].bucket, 1);
    }

    #[test]
    fn rejects_truncated_items() {
        let mut bytes = vec![0u8; HEADER_LEN];
        bytes[0..2].copy_from_slice(&1u16.to_le_bytes());
        bytes[2..4].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x0c..0x10].copy_from_slice(&MAGIC_SPRP.to_le_bytes());
        bytes[0x10..0x14].copy_from_slice(&MAGIC_ROPA.to_le_bytes());
        bytes[0x20..0x24].copy_from_slice(&1i32.to_le_bytes());

        assert!(matches!(
            RoadPatchFile::parse(&bytes),
            Err(RoadPatchError::TruncatedItems { .. })
        ));
    }
}
