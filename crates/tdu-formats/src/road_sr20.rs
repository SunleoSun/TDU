use std::error::Error;
use std::fmt;

// Retail sector corpus: first height sample begins at 0x120.
const RECORD_HEADER_LEN: usize = 0x120;
const START_MAGIC: &[u8; 4] = b"SR20";
const END_MAGIC: &[u8; 4] = b"ER20";

#[derive(Debug, Clone, PartialEq)]
pub struct RoadSr20 {
    pub records: Vec<RoadSr20Record>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoadSr20Record {
    pub control_points: [[f32; 3]; 4],
    pub heights: Vec<f32>,
    pub lateral_offsets: Vec<f32>,
}

impl RoadSr20 {
    pub fn parse(bytes: &[u8]) -> Result<Self, RoadSr20Error> {
        if bytes.len() < RECORD_HEADER_LEN {
            return Err(RoadSr20Error::TooSmall {
                expected: RECORD_HEADER_LEN,
                actual: bytes.len(),
            });
        }

        let mut records = Vec::new();
        let mut offset = 0usize;
        while bytes.len().saturating_sub(offset) >= RECORD_HEADER_LEN {
            let magic: [u8; 4] = bytes[offset..offset + 4].try_into().unwrap();
            if &magic != START_MAGIC {
                return Err(RoadSr20Error::InvalidRecordMagic {
                    offset,
                    actual: magic,
                });
            }

            let sample_count = read_u32(bytes, offset + 0xac);
            if !(2..=256).contains(&sample_count) {
                return Err(RoadSr20Error::InvalidSampleCount {
                    offset,
                    count: sample_count,
                });
            }
            let sample_count =
                usize::try_from(sample_count).map_err(|_| RoadSr20Error::OffsetOverflow)?;
            let heights_offset = usize::try_from(read_u32(bytes, offset + 0xe0))
                .map_err(|_| RoadSr20Error::OffsetOverflow)?;
            let lateral_offset = usize::try_from(read_u32(bytes, offset + 0xe4))
                .map_err(|_| RoadSr20Error::OffsetOverflow)?;
            // The record footer follows the lateral array; height samples must
            // reside after the fixed header and before that array, not overlap it.
            if heights_offset < RECORD_HEADER_LEN || lateral_offset < RECORD_HEADER_LEN {
                return Err(RoadSr20Error::InvalidSampleOffsets { offset });
            }
            let sample_bytes = sample_count
                .checked_mul(4)
                .ok_or(RoadSr20Error::OffsetOverflow)?;

            let heights_start = offset
                .checked_add(heights_offset)
                .ok_or(RoadSr20Error::OffsetOverflow)?;
            let heights_end = heights_start
                .checked_add(sample_bytes)
                .ok_or(RoadSr20Error::OffsetOverflow)?;
            let lateral_start = offset
                .checked_add(lateral_offset)
                .ok_or(RoadSr20Error::OffsetOverflow)?;
            let lateral_end = lateral_start
                .checked_add(sample_bytes)
                .ok_or(RoadSr20Error::OffsetOverflow)?;
            let footer_end = lateral_end
                .checked_add(4)
                .ok_or(RoadSr20Error::OffsetOverflow)?;
            if heights_end > lateral_start {
                return Err(RoadSr20Error::InvalidSampleOffsets { offset });
            }
            let next_offset = align_16(footer_end).ok_or(RoadSr20Error::OffsetOverflow)?;
            if heights_end > bytes.len() || next_offset > bytes.len() {
                return Err(RoadSr20Error::RecordOutOfBounds {
                    offset,
                    end: heights_end.max(next_offset),
                    file_len: bytes.len(),
                });
            }

            let footer_magic: [u8; 4] = bytes[lateral_end..footer_end].try_into().unwrap();
            if &footer_magic != END_MAGIC {
                return Err(RoadSr20Error::InvalidFooterMagic {
                    offset: lateral_end,
                    actual: footer_magic,
                });
            }

            let control_points = [
                read_vec3(bytes, offset + 0x10),
                read_vec3(bytes, offset + 0x20),
                read_vec3(bytes, offset + 0x30),
                read_vec3(bytes, offset + 0x40),
            ];
            let heights = read_f32_array(bytes, heights_start, sample_count);
            let lateral_offsets = read_f32_array(bytes, lateral_start, sample_count);
            if control_points
                .iter()
                .flatten()
                .chain(heights.iter())
                .chain(lateral_offsets.iter())
                .any(|value| !value.is_finite())
            {
                return Err(RoadSr20Error::NonFiniteRecord { offset });
            }

            records.push(RoadSr20Record {
                control_points,
                heights,
                lateral_offsets,
            });
            offset = next_offset;
        }

        if records.is_empty() {
            return Err(RoadSr20Error::NoRecords);
        }
        if bytes[offset..].iter().any(|byte| *byte != 0) {
            return Err(RoadSr20Error::NonZeroTrailingBytes {
                offset,
                file_len: bytes.len(),
            });
        }

        Ok(Self { records })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RoadSr20Error {
    TooSmall {
        expected: usize,
        actual: usize,
    },
    InvalidRecordMagic {
        offset: usize,
        actual: [u8; 4],
    },
    InvalidSampleCount {
        offset: usize,
        count: u32,
    },
    OffsetOverflow,
    InvalidSampleOffsets { offset: usize },
    RecordOutOfBounds {
        offset: usize,
        end: usize,
        file_len: usize,
    },
    InvalidFooterMagic {
        offset: usize,
        actual: [u8; 4],
    },
    NonFiniteRecord {
        offset: usize,
    },
    NoRecords,
    NonZeroTrailingBytes {
        offset: usize,
        file_len: usize,
    },
}

impl fmt::Display for RoadSr20Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooSmall { expected, actual } => {
                write!(
                    f,
                    "SR20 road stream needs at least {expected} bytes, got {actual}"
                )
            }
            Self::InvalidRecordMagic { offset, actual } => {
                write!(f, "SR20 record at 0x{offset:x} has magic {:02x?}", actual)
            }
            Self::InvalidSampleCount { offset, count } => {
                write!(
                    f,
                    "SR20 record at 0x{offset:x} has invalid sample count {count}"
                )
            }
            Self::OffsetOverflow => f.write_str("SR20 offset arithmetic overflowed"),
            Self::InvalidSampleOffsets { offset } => write!(
                f, "SR20 record at 0x{offset:x} has sample arrays inside its header or overlapping"
            ),
            Self::RecordOutOfBounds {
                offset,
                end,
                file_len,
            } => write!(
                f,
                "SR20 record at 0x{offset:x} reaches 0x{end:x} beyond {file_len}-byte stream"
            ),
            Self::InvalidFooterMagic { offset, actual } => {
                write!(f, "SR20 footer at 0x{offset:x} has magic {:02x?}", actual)
            }
            Self::NonFiniteRecord { offset } => {
                write!(f, "SR20 record at 0x{offset:x} contains non-finite values")
            }
            Self::NoRecords => f.write_str("SR20 stream contains no records"),
            Self::NonZeroTrailingBytes { offset, file_len } => write!(
                f,
                "SR20 stream has non-zero trailing bytes at 0x{offset:x}..0x{file_len:x}"
            ),
        }
    }
}

impl Error for RoadSr20Error {}

fn align_16(value: usize) -> Option<usize> {
    value.checked_add(15).map(|value| value & !15)
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn read_f32(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn read_vec3(bytes: &[u8], offset: usize) -> [f32; 3] {
    [
        read_f32(bytes, offset),
        read_f32(bytes, offset + 4),
        read_f32(bytes, offset + 8),
    ]
}

fn read_f32_array(bytes: &[u8], offset: usize, count: usize) -> Vec<f32> {
    (0..count)
        .map(|index| read_f32(bytes, offset + index * 4))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_one_record() {
        let mut bytes = vec![0u8; 0x140];
        bytes[0..4].copy_from_slice(START_MAGIC);
        for (index, point) in [
            [1.0f32, 2.0, 3.0],
            [4.0, 5.0, 6.0],
            [7.0, 8.0, 9.0],
            [10.0, 11.0, 12.0],
        ]
        .into_iter()
        .enumerate()
        {
            let offset = 0x10 + index * 0x10;
            for (component, value) in point.into_iter().enumerate() {
                bytes[offset + component * 4..offset + component * 4 + 4]
                    .copy_from_slice(&value.to_le_bytes());
            }
        }
        bytes[0xac..0xb0].copy_from_slice(&2u32.to_le_bytes());
        bytes[0xe0..0xe4].copy_from_slice(&0x124u32.to_le_bytes());
        bytes[0xe4..0xe8].copy_from_slice(&0x12cu32.to_le_bytes());
        for (offset, value) in [(0x124, 0.5f32), (0x128, 1.5), (0x12c, -2.0), (0x130, 2.0)] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[0x134..0x138].copy_from_slice(END_MAGIC);

        let road = RoadSr20::parse(&bytes).unwrap();
        assert_eq!(road.records.len(), 1);
        assert_eq!(road.records[0].control_points[2], [7.0, 8.0, 9.0]);
        assert_eq!(road.records[0].heights, vec![0.5, 1.5]);
        assert_eq!(road.records[0].lateral_offsets, vec![-2.0, 2.0]);
    }

    #[test]
    fn rejects_bad_footer() {
        let mut bytes = vec![0u8; 0x140];
        bytes[0..4].copy_from_slice(START_MAGIC);
        bytes[0xac..0xb0].copy_from_slice(&2u32.to_le_bytes());
        bytes[0xe0..0xe4].copy_from_slice(&0x124u32.to_le_bytes());
        bytes[0xe4..0xe8].copy_from_slice(&0x12cu32.to_le_bytes());
        assert!(matches!(
            RoadSr20::parse(&bytes),
            Err(RoadSr20Error::InvalidFooterMagic { .. })
        ));
    }

    fn record_with_zero_samples() -> Vec<u8> {
        let mut bytes = vec![0u8; 0x140];
        bytes[0..4].copy_from_slice(START_MAGIC);
        bytes[0xac..0xb0].copy_from_slice(&2u32.to_le_bytes());
        bytes[0xe0..0xe4].copy_from_slice(&0x124u32.to_le_bytes());
        bytes[0xe4..0xe8].copy_from_slice(&0x12cu32.to_le_bytes());
        bytes[0x134..0x138].copy_from_slice(END_MAGIC);
        bytes
    }

    #[test]
    fn rejects_truncated_record_alignment_without_panicking() {
        let mut bytes = record_with_zero_samples();
        assert!(RoadSr20::parse(&bytes).is_ok());
        bytes.truncate(0x138);
        assert!(matches!(
            RoadSr20::parse(&bytes),
            Err(RoadSr20Error::RecordOutOfBounds { .. })
        ));
    }

    #[test]
    fn accepts_retail_record_with_height_samples_at_0x120() {
        let mut bytes = vec![0u8; 0x160];
        bytes[0..4].copy_from_slice(START_MAGIC);
        bytes[0xac..0xb0].copy_from_slice(&7u32.to_le_bytes());
        bytes[0xe0..0xe4].copy_from_slice(&0x120u32.to_le_bytes());
        bytes[0xe4..0xe8].copy_from_slice(&0x13cu32.to_le_bytes());
        bytes[0x158..0x15c].copy_from_slice(END_MAGIC);
        let stream = RoadSr20::parse(&bytes).unwrap();
        assert_eq!(stream.records[0].heights.len(), 7);
    }

    #[test]
    fn rejects_samples_in_header_or_overlapping_arrays() {
        for heights_offset in [0u32, 0x128, 0x134] {
            let mut bytes = record_with_zero_samples();
            bytes[0xe0..0xe4].copy_from_slice(&heights_offset.to_le_bytes());
            assert!(matches!(
                RoadSr20::parse(&bytes),
                Err(RoadSr20Error::InvalidSampleOffsets { .. })
            ));
        }
    }
}
