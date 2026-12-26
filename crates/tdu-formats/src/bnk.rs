use std::error::Error;
use std::fmt;

const SECTION_HEADER_LEN: usize = 8;
const BANK_HEADER_LEN: usize = 64;
const ENTRY_RECORD_LEN: usize = 16;
const TYPE_RECORD_LEN: usize = 4;
const MAGIC: &[u8; 4] = b"KNAB";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BnkSection {
    Header,
    EntryTable,
    TypeTable,
    Data,
}

impl fmt::Display for BnkSection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header => f.write_str("header"),
            Self::EntryTable => f.write_str("entry table"),
            Self::TypeTable => f.write_str("type table"),
            Self::Data => f.write_str("data"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BnkEntryType {
    pub group: u16,
    pub subtype: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BnkError {
    TooSmall {
        actual: usize,
    },
    TruncatedSection {
        section: BnkSection,
        offset: usize,
        declared_len: usize,
        actual_available: usize,
    },
    SectionTooSmall {
        section: BnkSection,
        expected: usize,
        actual: usize,
    },
    InvalidMagic([u8; 4]),
    UnsupportedVersion(u32),
    DeclaredSizeOutOfBounds {
        declared: usize,
        actual: usize,
    },
    DeclaredContentSizeOutOfBounds {
        content: usize,
        declared: usize,
    },
    EntryCountTooLarge(u32),
    InvalidSectionOffset {
        section: BnkSection,
        offset: usize,
        bank_len: usize,
    },
    OverlappingSections { first: BnkSection, second: BnkSection },
    EntryBeforeData {
        index: usize,
        offset: usize,
        data_offset: usize,
    },
    EntryOutOfBounds {
        index: usize,
        offset: usize,
        size: usize,
        bank_len: usize,
    },
}

impl fmt::Display for BnkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooSmall { actual } => write!(f, "BNK file is too small: {actual} bytes"),
            Self::TruncatedSection {
                section,
                offset,
                declared_len,
                actual_available,
            } => write!(
                f,
                "BNK {section} section at 0x{offset:x} declares {declared_len} bytes, but only {actual_available} are available"
            ),
            Self::SectionTooSmall {
                section,
                expected,
                actual,
            } => write!(
                f,
                "BNK {section} section is too small: need {expected} bytes, got {actual}"
            ),
            Self::InvalidMagic(actual) => {
                write!(f, "invalid BNK magic {:02x?}; expected KNAB", actual)
            }
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported BNK version {version}; expected 0")
            }
            Self::DeclaredSizeOutOfBounds { declared, actual } => write!(
                f,
                "BNK declares {declared} bytes, but input contains only {actual}"
            ),
            Self::DeclaredContentSizeOutOfBounds { content, declared } => write!(
                f,
                "BNK content size {content} exceeds declared file size {declared}"
            ),
            Self::EntryCountTooLarge(count) => {
                write!(
                    f,
                    "BNK entry count {count} cannot be represented on this platform"
                )
            }
            Self::InvalidSectionOffset {
                section,
                offset,
                bank_len,
            } => write!(
                f,
                "BNK {section} offset 0x{offset:x} is outside the {bank_len}-byte bank"
            ),
            Self::OverlappingSections { first, second } => write!(f, "BNK {first} overlaps {second}"),
            Self::EntryBeforeData {
                index,
                offset,
                data_offset,
            } => write!(
                f,
                "BNK entry {index} starts at 0x{offset:x}, before packed data offset 0x{data_offset:x}"
            ),
            Self::EntryOutOfBounds {
                index,
                offset,
                size,
                bank_len,
            } => write!(
                f,
                "BNK entry {index} range 0x{offset:x}..0x{:x} exceeds the {bank_len}-byte bank",
                offset.saturating_add(*size)
            ),
        }
    }
}

impl Error for BnkError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BnkHeader {
    pub flags: u32,
    pub version: u32,
    pub default_entry_type: BnkEntryType,
    pub declared_size: u32,
    pub declared_content_size: u32,
    pub section_alignment: u32,
    pub data_alignment: u32,
    pub entry_count: u32,
    pub creation_year: u32,
    pub data_offset: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BnkEntry<'a> {
    pub index: usize,
    pub kind: BnkEntryType,
    pub offset: u32,
    pub size: u32,
    pub packed_timestamp: u32,
    pub crc: u32,
    payload: &'a [u8],
}

impl<'a> BnkEntry<'a> {
    pub fn payload(&self) -> &'a [u8] {
        self.payload
    }
}

#[derive(Debug)]
pub struct Bnk<'a> {
    header: BnkHeader,
    entries: Vec<BnkEntry<'a>>,
}

impl<'a> Bnk<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, BnkError> {
        if bytes.len() < SECTION_HEADER_LEN + BANK_HEADER_LEN {
            return Err(BnkError::TooSmall {
                actual: bytes.len(),
            });
        }

        let header_section = root_header_content(bytes)?;
        if header_section.len() < BANK_HEADER_LEN {
            return Err(BnkError::SectionTooSmall {
                section: BnkSection::Header,
                expected: BANK_HEADER_LEN,
                actual: header_section.len(),
            });
        }
        let raw_header = &header_section[..BANK_HEADER_LEN];

        let actual_magic: [u8; 4] = raw_header[0..4].try_into().unwrap();
        if &actual_magic != MAGIC {
            return Err(BnkError::InvalidMagic(actual_magic));
        }

        let version = read_u32(raw_header, 8);
        if version != 0 {
            return Err(BnkError::UnsupportedVersion(version));
        }

        let declared_size = read_u32(raw_header, 16);
        let declared_content_size = read_u32(raw_header, 20);
        let declared_len =
            usize::try_from(declared_size).map_err(|_| BnkError::DeclaredSizeOutOfBounds {
                declared: usize::MAX,
                actual: bytes.len(),
            })?;
        if declared_len > bytes.len() || declared_len < SECTION_HEADER_LEN + BANK_HEADER_LEN {
            return Err(BnkError::DeclaredSizeOutOfBounds {
                declared: declared_len,
                actual: bytes.len(),
            });
        }
        if declared_content_size > declared_size {
            return Err(BnkError::DeclaredContentSizeOutOfBounds {
                content: declared_content_size as usize,
                declared: declared_len,
            });
        }

        let bank_bytes = &bytes[..declared_len];
        let entry_count_u32 = read_u32(raw_header, 32);
        let entry_count = usize::try_from(entry_count_u32)
            .map_err(|_| BnkError::EntryCountTooLarge(entry_count_u32))?;
        let entry_table_offset = read_u32(raw_header, 40) as usize;
        let type_table_offset = read_u32(raw_header, 44) as usize;
        let data_offset = read_u32(raw_header, 60) as usize;

        if data_offset > bank_bytes.len() {
            return Err(BnkError::InvalidSectionOffset {
                section: BnkSection::Data,
                offset: data_offset,
                bank_len: bank_bytes.len(),
            });
        }
        if entry_table_offset == 0 {
            return Err(BnkError::InvalidSectionOffset {
                section: BnkSection::EntryTable,
                offset: entry_table_offset,
                bank_len: bank_bytes.len(),
            });
        }

        let entry_table = section_content(bank_bytes, entry_table_offset, BnkSection::EntryTable)?;
        let expected_entry_table_len = entry_count
            .checked_mul(ENTRY_RECORD_LEN)
            .ok_or(BnkError::EntryCountTooLarge(entry_count_u32))?;
        if entry_table.len() < expected_entry_table_len {
            return Err(BnkError::SectionTooSmall {
                section: BnkSection::EntryTable,
                expected: expected_entry_table_len,
                actual: entry_table.len(),
            });
        }

        let type_table = if type_table_offset == 0 {
            None
        } else {
            let table = section_content(bank_bytes, type_table_offset, BnkSection::TypeTable)?;
            let expected_type_table_len = entry_count
                .checked_mul(TYPE_RECORD_LEN)
                .ok_or(BnkError::EntryCountTooLarge(entry_count_u32))?;
            if table.len() < expected_type_table_len {
                return Err(BnkError::SectionTooSmall {
                    section: BnkSection::TypeTable,
                    expected: expected_type_table_len,
                    actual: table.len(),
                });
            }
            Some(table)
        };

        if entry_count != 0 {
            // Section data ranges have already been bounded by section_content.
            // In every populated retail bank examined, metadata precedes packed data.
            let header_end = SECTION_HEADER_LEN + header_section.len();
            let entry_end = entry_table_offset + SECTION_HEADER_LEN + entry_table.len();
            let overlap = |first, second| BnkError::OverlappingSections { first, second };
            if data_offset < header_end {
                return Err(overlap(BnkSection::Header, BnkSection::Data));
            }
            if entry_table_offset < header_end {
                return Err(overlap(BnkSection::Header, BnkSection::EntryTable));
            }
            if entry_end > data_offset {
                return Err(overlap(BnkSection::EntryTable, BnkSection::Data));
            }
            if let Some(table) = type_table {
                let type_end = type_table_offset + SECTION_HEADER_LEN + table.len();
                if type_table_offset < header_end {
                    return Err(overlap(BnkSection::Header, BnkSection::TypeTable));
                }
                if type_end > data_offset {
                    return Err(overlap(BnkSection::TypeTable, BnkSection::Data));
                }
                if entry_table_offset < type_end && type_table_offset < entry_end {
                    return Err(overlap(BnkSection::EntryTable, BnkSection::TypeTable));
                }
            }
        }
        let default_entry_type = BnkEntryType {
            subtype: read_u16(raw_header, 12),
            group: read_u16(raw_header, 14),
        };
        let header = BnkHeader {
            flags: read_u32(raw_header, 4),
            version,
            default_entry_type,
            declared_size,
            declared_content_size,
            section_alignment: read_u32(raw_header, 24),
            data_alignment: read_u32(raw_header, 28),
            entry_count: entry_count_u32,
            creation_year: read_u32(raw_header, 36),
            data_offset: data_offset as u32,
        };

        let mut entries = Vec::new();
        entries.try_reserve_exact(entry_count).map_err(|_| BnkError::EntryCountTooLarge(entry_count_u32))?;
        for index in 0..entry_count {
            let record = &entry_table[index * ENTRY_RECORD_LEN..][..ENTRY_RECORD_LEN];
            let offset_u32 = read_u32(record, 0);
            let size_u32 = read_u32(record, 4);
            let offset = offset_u32 as usize;
            let size = size_u32 as usize;

            if offset < data_offset {
                return Err(BnkError::EntryBeforeData {
                    index,
                    offset,
                    data_offset,
                });
            }
            let end = offset.checked_add(size).ok_or(BnkError::EntryOutOfBounds {
                index,
                offset,
                size,
                bank_len: bank_bytes.len(),
            })?;
            if end > bank_bytes.len() {
                return Err(BnkError::EntryOutOfBounds {
                    index,
                    offset,
                    size,
                    bank_len: bank_bytes.len(),
                });
            }

            let kind = if let Some(type_table) = type_table {
                let type_record = &type_table[index * TYPE_RECORD_LEN..][..TYPE_RECORD_LEN];
                BnkEntryType {
                    subtype: read_u16(type_record, 0),
                    group: read_u16(type_record, 2),
                }
            } else {
                default_entry_type
            };

            entries.push(BnkEntry {
                index,
                kind,
                offset: offset_u32,
                size: size_u32,
                packed_timestamp: read_u32(record, 8),
                crc: read_u32(record, 12),
                payload: &bank_bytes[offset..end],
            });
        }

        Ok(Self { header, entries })
    }

    pub fn header(&self) -> &BnkHeader {
        &self.header
    }

    pub fn entries(&self) -> &[BnkEntry<'a>] {
        &self.entries
    }

    pub fn entries_of_type(&self, kind: BnkEntryType) -> impl Iterator<Item = &BnkEntry<'a>> {
        self.entries.iter().filter(move |entry| entry.kind == kind)
    }

    pub fn first_entry_of_type(&self, kind: BnkEntryType) -> Option<&BnkEntry<'a>> {
        self.entries.iter().find(|entry| entry.kind == kind)
    }
}

fn root_header_content(bytes: &[u8]) -> Result<&[u8], BnkError> {
    let declared_len = read_u32(bytes, 0) as usize;
    let content_start = SECTION_HEADER_LEN;
    let content_end =
        content_start
            .checked_add(declared_len)
            .ok_or(BnkError::TruncatedSection {
                section: BnkSection::Header,
                offset: 0,
                declared_len,
                actual_available: bytes.len().saturating_sub(content_start),
            })?;
    if content_end > bytes.len() {
        return Err(BnkError::TruncatedSection {
            section: BnkSection::Header,
            offset: 0,
            declared_len,
            actual_available: bytes.len().saturating_sub(content_start),
        });
    }
    Ok(&bytes[content_start..content_end])
}

fn section_content(bytes: &[u8], offset: usize, section: BnkSection) -> Result<&[u8], BnkError> {
    let header_end =
        offset
            .checked_add(SECTION_HEADER_LEN)
            .ok_or(BnkError::InvalidSectionOffset {
                section,
                offset,
                bank_len: bytes.len(),
            })?;
    if header_end > bytes.len() {
        return Err(BnkError::InvalidSectionOffset {
            section,
            offset,
            bank_len: bytes.len(),
        });
    }

    let declared_len = read_u32(bytes, offset) as usize;
    let content_end = header_end
        .checked_add(declared_len)
        .ok_or(BnkError::TruncatedSection {
            section,
            offset,
            declared_len,
            actual_available: bytes.len().saturating_sub(header_end),
        })?;
    if content_end > bytes.len() {
        return Err(BnkError::TruncatedSection {
            section,
            offset,
            declared_len,
            actual_available: bytes.len().saturating_sub(header_end),
        });
    }
    Ok(&bytes[header_end..content_end])
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_u16(bytes: &mut [u8], offset: usize, value: u16) {
        bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn synthetic_bank() -> Vec<u8> {
        let entry_table_offset = 72usize;
        let type_table_offset = 112usize;
        let data_offset = 128usize;
        let payload0 = b"abc";
        let payload1 = b"wxyz";
        let total_len = data_offset + payload0.len() + payload1.len();
        let mut bytes = vec![0u8; total_len];

        write_u32(&mut bytes, 0, BANK_HEADER_LEN as u32);
        bytes[8..12].copy_from_slice(MAGIC);
        write_u32(&mut bytes, 16, 0);
        write_u16(&mut bytes, 20, 7);
        write_u16(&mut bytes, 22, 9);
        write_u32(&mut bytes, 24, total_len as u32);
        write_u32(&mut bytes, 28, total_len as u32);
        write_u32(&mut bytes, 32, 32);
        write_u32(&mut bytes, 36, 16);
        write_u32(&mut bytes, 40, 2);
        write_u32(&mut bytes, 44, 2006);
        write_u32(&mut bytes, 48, entry_table_offset as u32);
        write_u32(&mut bytes, 52, type_table_offset as u32);
        write_u32(&mut bytes, 68, data_offset as u32);

        write_u32(&mut bytes, entry_table_offset, 2 * ENTRY_RECORD_LEN as u32);
        let table = entry_table_offset + SECTION_HEADER_LEN;
        write_u32(&mut bytes, table, data_offset as u32);
        write_u32(&mut bytes, table + 4, payload0.len() as u32);
        write_u32(&mut bytes, table + 8, 0x1122_3344);
        write_u32(&mut bytes, table + 12, 0x5566_7788);
        write_u32(
            &mut bytes,
            table + ENTRY_RECORD_LEN,
            (data_offset + payload0.len()) as u32,
        );
        write_u32(
            &mut bytes,
            table + ENTRY_RECORD_LEN + 4,
            payload1.len() as u32,
        );

        write_u32(&mut bytes, type_table_offset, 2 * TYPE_RECORD_LEN as u32);
        let types = type_table_offset + SECTION_HEADER_LEN;
        write_u16(&mut bytes, types, 0);
        write_u16(&mut bytes, types + 2, 4);
        write_u16(&mut bytes, types + 4, 3);
        write_u16(&mut bytes, types + 6, 4);

        bytes[data_offset..data_offset + payload0.len()].copy_from_slice(payload0);
        bytes[data_offset + payload0.len()..].copy_from_slice(payload1);
        bytes
    }

    #[test]
    fn rejects_metadata_as_packed_payload() {
        let mut bytes = synthetic_bank();
        write_u32(&mut bytes, 68, 0);
        write_u32(&mut bytes, 80, 8);
        write_u32(&mut bytes, 84, 4);
        assert!(matches!(Bnk::parse(&bytes), Err(BnkError::OverlappingSections { .. })));
        let mut bytes = synthetic_bank();
        write_u32(&mut bytes, 52, 72);
        assert!(matches!(Bnk::parse(&bytes), Err(BnkError::OverlappingSections { .. })));
    }
    #[test]
    fn parses_typed_entries_and_borrowed_payloads() {
        let bytes = synthetic_bank();
        let bank = Bnk::parse(&bytes).unwrap();

        assert_eq!(bank.header().entry_count, 2);
        assert_eq!(bank.header().creation_year, 2006);
        assert_eq!(
            bank.entries()[0].kind,
            BnkEntryType {
                group: 4,
                subtype: 0
            }
        );
        assert_eq!(bank.entries()[0].payload(), b"abc");
        assert_eq!(
            bank.entries()[1].kind,
            BnkEntryType {
                group: 4,
                subtype: 3
            }
        );
        assert_eq!(bank.entries()[1].payload(), b"wxyz");
        assert_eq!(bank.entries()[0].packed_timestamp, 0x1122_3344);
        assert_eq!(bank.entries()[0].crc, 0x5566_7788);
    }

    #[test]
    fn uses_header_type_when_type_table_is_absent() {
        let mut bytes = synthetic_bank();
        write_u32(&mut bytes, 52, 0);
        let bank = Bnk::parse(&bytes).unwrap();
        let expected = BnkEntryType {
            group: 9,
            subtype: 7,
        };

        assert!(bank.entries().iter().all(|entry| entry.kind == expected));
    }

    #[test]
    fn filters_entries_by_typed_pair() {
        let bytes = synthetic_bank();
        let bank = Bnk::parse(&bytes).unwrap();
        let texture = BnkEntryType {
            group: 4,
            subtype: 3,
        };

        let entries: Vec<_> = bank.entries_of_type(texture).collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].payload(), b"wxyz");
        assert_eq!(bank.first_entry_of_type(texture), Some(entries[0]));
    }

    #[test]
    fn rejects_entry_outside_declared_bank() {
        let mut bytes = synthetic_bank();
        let table = 72 + SECTION_HEADER_LEN;
        write_u32(&mut bytes, table, 0x1000);

        assert!(matches!(
            Bnk::parse(&bytes),
            Err(BnkError::EntryOutOfBounds { index: 0, .. })
        ));
    }

    #[test]
    fn rejects_invalid_magic() {
        let mut bytes = synthetic_bank();
        bytes[8..12].copy_from_slice(b"NOPE");

        assert!(matches!(Bnk::parse(&bytes), Err(BnkError::InvalidMagic(_))));
    }
}
