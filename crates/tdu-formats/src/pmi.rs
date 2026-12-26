use std::error::Error;
use std::fmt;

const HEADER_LEN: usize = 0x1d0;
const TYPE_HEADER_LEN: usize = 0x20;
const INSTANCE_BASE_LEN: usize = 0x20;
const MAGIC: &[u8; 4] = b".PMI";
const VERSION: u16 = 6;
const SCALE_FACTOR: f32 = 1.0 / 16_384.0;
const ROTATION_FACTOR: f32 = std::f32::consts::TAU / 65_536.0;
const POSITION_FACTOR: f32 = 1.0 / 64.0;
const POSITION_OFFSET: f32 = 128.0;
const Y_CELL_FACTOR: f32 = 1.0 / 65_536.0;

#[derive(Debug, Clone, PartialEq)]
pub struct PmiFile {
    pub origin_y: f32,
    pub max_y: f32,
    pub types: Vec<PmiType>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PmiType {
    pub template_hash: u64,
    pub kind: u8,
    pub extra_size: u16,
    pub instances: Vec<PmiInstance>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PmiInstance {
    pub position: [f32; 3],
    pub scale: [f32; 3],
    pub rotation_radians: [f32; 3],
    pub tile_index: u16,
}

impl PmiFile {
    pub fn parse(bytes: &[u8]) -> Result<Self, PmiError> {
        if bytes.len() < HEADER_LEN {
            return Err(PmiError::TooSmall {
                expected: HEADER_LEN,
                actual: bytes.len(),
            });
        }
        if read_u16(bytes, 0) != 0 {
            return Err(PmiError::InvalidTag(read_u16(bytes, 0)));
        }
        let version = read_u16(bytes, 2);
        if version != VERSION {
            return Err(PmiError::UnsupportedVersion(version));
        }
        let actual_magic: [u8; 4] = bytes[0x0c..0x10].try_into().unwrap();
        if &actual_magic != MAGIC {
            return Err(PmiError::InvalidMagic(actual_magic));
        }

        let origin_y = read_f32(bytes, 0x24);
        let max_y = read_f32(bytes, 0x28);
        if !origin_y.is_finite() || !max_y.is_finite() {
            return Err(PmiError::NonFiniteYRange { origin_y, max_y });
        }
        let y_cell_size = (max_y - origin_y) * Y_CELL_FACTOR;
        if !y_cell_size.is_finite() {
            return Err(PmiError::NonFiniteYRange { origin_y, max_y });
        }

        let type_count =
            usize::try_from(read_u32(bytes, 0x20)).map_err(|_| PmiError::TypeCountOverflow)?;
        let max_type_count = (bytes.len() - HEADER_LEN) / TYPE_HEADER_LEN;
        if type_count > max_type_count {
            return Err(PmiError::TypeCountOutOfBounds {
                count: type_count,
                maximum: max_type_count,
            });
        }
        let mut types = Vec::new();
        types.try_reserve_exact(type_count).map_err(|_| PmiError::TypeCountOverflow)?;
        let mut type_offset = HEADER_LEN;

        for type_index in 0..type_count {
            let header_end = type_offset
                .checked_add(TYPE_HEADER_LEN)
                .ok_or(PmiError::OffsetOverflow)?;
            if header_end > bytes.len() {
                return Err(PmiError::TruncatedType {
                    type_index,
                    offset: type_offset,
                    file_len: bytes.len(),
                });
            }

            let template_hash = read_u64(bytes, type_offset + 0x10);
            let instance_count = usize::from(read_u16(bytes, type_offset + 0x18));
            let extra_size = read_u16(bytes, type_offset + 0x1a);
            let kind = bytes[type_offset + 0x1e];
            let instance_stride = align_16(
                INSTANCE_BASE_LEN
                    .checked_add(usize::from(extra_size))
                    .ok_or(PmiError::OffsetOverflow)?,
            )
            .ok_or(PmiError::OffsetOverflow)?;
            let instances_len = instance_stride
                .checked_mul(instance_count)
                .ok_or(PmiError::OffsetOverflow)?;
            let type_end = header_end
                .checked_add(instances_len)
                .ok_or(PmiError::OffsetOverflow)?;
            if type_end > bytes.len() {
                return Err(PmiError::TruncatedInstances {
                    type_index,
                    instance_count,
                    stride: instance_stride,
                    end: type_end,
                    file_len: bytes.len(),
                });
            }

            let mut instances = Vec::with_capacity(instance_count);
            for instance_index in 0..instance_count {
                let offset = header_end + instance_index * instance_stride;
                let position = [
                    f32::from(read_u16(bytes, offset)) * POSITION_FACTOR - POSITION_OFFSET,
                    f32::from(read_u16(bytes, offset + 2)) * y_cell_size + origin_y,
                    f32::from(read_u16(bytes, offset + 4)) * POSITION_FACTOR - POSITION_OFFSET,
                ];
                let scale = [
                    f32::from(read_u16(bytes, offset + 6)) * SCALE_FACTOR,
                    f32::from(read_u16(bytes, offset + 8)) * SCALE_FACTOR,
                    f32::from(read_u16(bytes, offset + 10)) * SCALE_FACTOR,
                ];
                let rotation_radians = [
                    f32::from(read_u16(bytes, offset + 12)) * ROTATION_FACTOR,
                    f32::from(read_u16(bytes, offset + 14)) * ROTATION_FACTOR,
                    f32::from(read_u16(bytes, offset + 16)) * ROTATION_FACTOR,
                ];
                if position
                    .iter()
                    .chain(scale.iter())
                    .chain(rotation_radians.iter())
                    .any(|value| !value.is_finite())
                {
                    return Err(PmiError::NonFiniteInstance {
                        type_index,
                        instance_index,
                    });
                }
                instances.push(PmiInstance {
                    position,
                    scale,
                    rotation_radians,
                    tile_index: read_u16(bytes, offset + 18),
                });
            }

            types.push(PmiType {
                template_hash,
                kind,
                extra_size,
                instances,
            });
            type_offset = type_end;
        }

        Ok(Self {
            origin_y,
            max_y,
            types,
        })
    }

    pub fn instance_count(&self) -> usize {
        self.types.iter().map(|kind| kind.instances.len()).sum()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PmiError {
    TooSmall {
        expected: usize,
        actual: usize,
    },
    InvalidTag(u16),
    UnsupportedVersion(u16),
    InvalidMagic([u8; 4]),
    NonFiniteYRange {
        origin_y: f32,
        max_y: f32,
    },
    TypeCountOverflow,
    TypeCountOutOfBounds { count: usize, maximum: usize },
    OffsetOverflow,
    TruncatedType {
        type_index: usize,
        offset: usize,
        file_len: usize,
    },
    TruncatedInstances {
        type_index: usize,
        instance_count: usize,
        stride: usize,
        end: usize,
        file_len: usize,
    },
    NonFiniteInstance {
        type_index: usize,
        instance_index: usize,
    },
}

impl fmt::Display for PmiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooSmall { expected, actual } => {
                write!(f, "PMI needs at least {expected} bytes, got {actual}")
            }
            Self::InvalidTag(tag) => write!(f, "invalid PMI tag {tag}; expected 0"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported PMI version {version}; expected {VERSION}")
            }
            Self::InvalidMagic(actual) => {
                write!(f, "invalid PMI magic {:02x?}; expected .PMI", actual)
            }
            Self::NonFiniteYRange { origin_y, max_y } => {
                write!(f, "PMI has non-finite Y range {origin_y}..{max_y}")
            }
            Self::TypeCountOverflow => f.write_str("PMI type count cannot be represented or allocated on this platform"),
            Self::TypeCountOutOfBounds { count, maximum } => write!(
                f, "PMI declares {count} types, but at most {maximum} type headers fit"
            ),
            Self::OffsetOverflow => f.write_str("PMI offset arithmetic overflowed"),
            Self::TruncatedType {
                type_index,
                offset,
                file_len,
            } => write!(
                f,
                "PMI type {type_index} header at 0x{offset:x} exceeds {file_len}-byte file"
            ),
            Self::TruncatedInstances {
                type_index,
                instance_count,
                stride,
                end,
                file_len,
            } => write!(
                f,
                "PMI type {type_index} has {instance_count} instances with stride {stride}, ending at 0x{end:x} beyond {file_len}-byte file"
            ),
            Self::NonFiniteInstance {
                type_index,
                instance_index,
            } => write!(
                f,
                "PMI type {type_index} instance {instance_index} decodes to non-finite transform values"
            ),
        }
    }
}

impl Error for PmiError {}

fn align_16(value: usize) -> Option<usize> {
    value.checked_add(15).map(|value| value & !15)
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

fn read_f32(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_one_packed_instance() {
        let mut bytes = vec![0u8; HEADER_LEN + TYPE_HEADER_LEN + 0x20];
        bytes[2..4].copy_from_slice(&VERSION.to_le_bytes());
        bytes[0x0c..0x10].copy_from_slice(MAGIC);
        bytes[0x20..0x24].copy_from_slice(&1u32.to_le_bytes());
        bytes[0x24..0x28].copy_from_slice(&10.0f32.to_le_bytes());
        bytes[0x28..0x2c].copy_from_slice(&20.0f32.to_le_bytes());

        let type_offset = HEADER_LEN;
        bytes[type_offset + 0x10..type_offset + 0x18]
            .copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        bytes[type_offset + 0x18..type_offset + 0x1a].copy_from_slice(&1u16.to_le_bytes());
        bytes[type_offset + 0x1e] = 3;

        let instance = type_offset + TYPE_HEADER_LEN;
        for (index, value) in [
            8192u16, 32768, 16_384, 16_384, 8192, 32_768, 0, 16_384, 32_768, 42,
        ]
        .into_iter()
        .enumerate()
        {
            let offset = instance + index * 2;
            bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }

        let parsed = PmiFile::parse(&bytes).unwrap();
        assert_eq!(parsed.types.len(), 1);
        assert_eq!(parsed.instance_count(), 1);
        let kind = &parsed.types[0];
        assert_eq!(kind.template_hash, 0x1122_3344_5566_7788);
        assert_eq!(kind.kind, 3);
        let instance = kind.instances[0];
        assert_eq!(instance.position[0], 0.0);
        assert_eq!(instance.position[2], 128.0);
        assert!((instance.position[1] - 15.0).abs() < 0.001);
        assert_eq!(instance.scale, [1.0, 0.5, 2.0]);
        assert_eq!(instance.tile_index, 42);
    }

    #[test]
    fn rejects_truncated_type_instances() {
        let mut bytes = vec![0u8; HEADER_LEN + TYPE_HEADER_LEN];
        bytes[2..4].copy_from_slice(&VERSION.to_le_bytes());
        bytes[0x0c..0x10].copy_from_slice(MAGIC);
        bytes[0x20..0x24].copy_from_slice(&1u32.to_le_bytes());
        bytes[HEADER_LEN + 0x18..HEADER_LEN + 0x1a].copy_from_slice(&1u16.to_le_bytes());

        assert!(matches!(
            PmiFile::parse(&bytes),
            Err(PmiError::TruncatedInstances { .. })
        ));
    }

    #[test]
    fn rejects_oversized_type_count_before_allocating() {
        let mut bytes = vec![0u8; HEADER_LEN];
        bytes[2..4].copy_from_slice(&VERSION.to_le_bytes());
        bytes[0x0c..0x10].copy_from_slice(MAGIC);
        bytes[0x20..0x24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            PmiFile::parse(&bytes),
            Err(PmiError::TypeCountOutOfBounds { .. })
        ));
    }
}
