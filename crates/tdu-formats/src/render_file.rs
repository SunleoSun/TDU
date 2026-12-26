use std::error::Error;
use std::fmt;

const HEADER_LEN: usize = 16;
const SECTION_HEADER_LEN: usize = 16;
const MAX_SECTION_DEPTH: usize = 64;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FourCc([u8; 4]);

impl FourCc {
    pub const fn from_bytes(bytes: [u8; 4]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 4] {
        &self.0
    }
}

impl fmt::Display for FourCc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            if byte.is_ascii_graphic() || byte == b' ' {
                write!(f, "{}", byte as char)?;
            } else {
                write!(f, "\\x{byte:02x}")?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderFileHeader {
    pub version_major: u16,
    pub version_minor: u16,
    pub flags: u32,
    pub declared_size: u32,
    pub kind: FourCc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderFileError {
    TooSmall {
        actual: usize,
    },
    DeclaredSizeOutOfBounds {
        declared: usize,
        actual: usize,
    },
    SectionHeaderOutOfBounds {
        offset: usize,
        limit: usize,
    },
    SectionNestingTooDeep {
        offset: usize,
        max_depth: usize,
    },
    InvalidSectionSize {
        offset: usize,
        size: usize,
    },
    InvalidSectionDataSize {
        offset: usize,
        data_size: usize,
        size: usize,
    },
    SectionOutOfBounds {
        offset: usize,
        size: usize,
        limit: usize,
    },
}

impl fmt::Display for RenderFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooSmall { actual } => {
                write!(f, "render file is too small: {actual} bytes")
            }
            Self::DeclaredSizeOutOfBounds { declared, actual } => write!(
                f,
                "render file declares {declared} bytes, but input contains {actual}"
            ),
            Self::SectionHeaderOutOfBounds { offset, limit } => write!(
                f,
                "render section header at 0x{offset:x} exceeds parent limit 0x{limit:x}"
            ),
            Self::SectionNestingTooDeep { offset, max_depth } => write!(
                f, "render section at 0x{offset:x} exceeds maximum nesting depth {max_depth}"
            ),
            Self::InvalidSectionSize { offset, size } => {
                write!(f, "render section at 0x{offset:x} has invalid size {size}")
            }
            Self::InvalidSectionDataSize {
                offset,
                data_size,
                size,
            } => write!(
                f,
                "render section at 0x{offset:x} has data size {data_size}, outside section size {size}"
            ),
            Self::SectionOutOfBounds {
                offset,
                size,
                limit,
            } => write!(
                f,
                "render section range 0x{offset:x}..0x{:x} exceeds parent limit 0x{limit:x}",
                offset.saturating_add(*size)
            ),
        }
    }
}

impl Error for RenderFileError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderSection<'a> {
    pub kind: FourCc,
    pub version_major: u16,
    pub version_minor: u16,
    pub offset: u32,
    pub size: u32,
    pub data_size: u32,
    direct_data: &'a [u8],
    raw: &'a [u8],
    children: Vec<RenderSection<'a>>,
}

impl<'a> RenderSection<'a> {
    pub fn direct_data(&self) -> &'a [u8] {
        self.direct_data
    }

    pub fn raw(&self) -> &'a [u8] {
        self.raw
    }

    pub fn children(&self) -> &[RenderSection<'a>] {
        &self.children
    }

    pub fn find_first(&self, kind: FourCc) -> Option<&RenderSection<'a>> {
        if self.kind == kind {
            return Some(self);
        }
        self.children
            .iter()
            .find_map(|child| child.find_first(kind))
    }

    pub fn section_at_offset(&self, offset: u32) -> Option<&RenderSection<'a>> {
        if self.offset == offset {
            return Some(self);
        }
        self.children
            .iter()
            .find_map(|child| child.section_at_offset(offset))
    }
}

#[derive(Debug)]
pub struct RenderFile<'a> {
    header: RenderFileHeader,
    bytes: &'a [u8],
    sections: Vec<RenderSection<'a>>,
}

impl<'a> RenderFile<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, RenderFileError> {
        if bytes.len() < HEADER_LEN {
            return Err(RenderFileError::TooSmall {
                actual: bytes.len(),
            });
        }

        let declared_size = read_u32(bytes, 8);
        let declared_len = declared_size as usize;
        if declared_len < HEADER_LEN || declared_len > bytes.len() {
            return Err(RenderFileError::DeclaredSizeOutOfBounds {
                declared: declared_len,
                actual: bytes.len(),
            });
        }

        let file_bytes = &bytes[..declared_len];
        let header = RenderFileHeader {
            version_major: read_u16(file_bytes, 0),
            version_minor: read_u16(file_bytes, 2),
            flags: read_u32(file_bytes, 4),
            declared_size,
            kind: FourCc(file_bytes[12..16].try_into().unwrap()),
        };

        let mut sections = Vec::new();
        let mut offset = HEADER_LEN;
        while offset < file_bytes.len() {
            let (section, next) = parse_section(file_bytes, offset, file_bytes.len(), 0)?;
            sections.push(section);
            offset = next;
        }

        Ok(Self {
            header,
            bytes: file_bytes,
            sections,
        })
    }

    pub fn header(&self) -> &RenderFileHeader {
        &self.header
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    pub fn sections(&self) -> &[RenderSection<'a>] {
        &self.sections
    }

    pub fn find_first(&self, kind: FourCc) -> Option<&RenderSection<'a>> {
        self.sections
            .iter()
            .find_map(|section| section.find_first(kind))
    }

    pub fn section_at_offset(&self, offset: u32) -> Option<&RenderSection<'a>> {
        self.sections
            .iter()
            .find_map(|section| section.section_at_offset(offset))
    }
}

fn parse_section<'a>(
    bytes: &'a [u8],
    offset: usize,
    limit: usize,
    depth: usize,
) -> Result<(RenderSection<'a>, usize), RenderFileError> {
    if depth >= MAX_SECTION_DEPTH {
        return Err(RenderFileError::SectionNestingTooDeep { offset, max_depth: MAX_SECTION_DEPTH });
    }
    let header_end = offset
        .checked_add(SECTION_HEADER_LEN)
        .ok_or(RenderFileError::SectionHeaderOutOfBounds { offset, limit })?;
    if header_end > limit || header_end > bytes.len() {
        return Err(RenderFileError::SectionHeaderOutOfBounds { offset, limit });
    }

    let size = read_u32(bytes, offset + 8) as usize;
    let data_size = read_u32(bytes, offset + 12) as usize;
    if size < SECTION_HEADER_LEN {
        return Err(RenderFileError::InvalidSectionSize { offset, size });
    }
    if !(SECTION_HEADER_LEN..=size).contains(&data_size) {
        return Err(RenderFileError::InvalidSectionDataSize {
            offset,
            data_size,
            size,
        });
    }

    let end = offset
        .checked_add(size)
        .ok_or(RenderFileError::SectionOutOfBounds {
            offset,
            size,
            limit,
        })?;
    if end > limit || end > bytes.len() {
        return Err(RenderFileError::SectionOutOfBounds {
            offset,
            size,
            limit,
        });
    }

    let data_end = offset + data_size;
    let mut children = Vec::new();
    let mut child_offset = data_end;
    while child_offset < end {
        let (child, next) = parse_section(bytes, child_offset, end, depth + 1)?;
        children.push(child);
        child_offset = next;
    }

    let section = RenderSection {
        kind: FourCc(bytes[offset..offset + 4].try_into().unwrap()),
        version_major: read_u16(bytes, offset + 4),
        version_minor: read_u16(bytes, offset + 6),
        offset: offset as u32,
        size: size as u32,
        data_size: data_size as u32,
        direct_data: &bytes[header_end..data_end],
        raw: &bytes[offset..end],
        children,
    };
    Ok((section, end))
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

    fn nested_render_file() -> Vec<u8> {
        let mut bytes = vec![0u8; 64];
        write_u16(&mut bytes, 0, 2);
        write_u16(&mut bytes, 2, 0);
        let declared_size = bytes.len() as u32;
        write_u32(&mut bytes, 8, declared_size);
        bytes[12..16].copy_from_slice(b".3DD");

        bytes[16..20].copy_from_slice(b"OBJA");
        write_u32(&mut bytes, 24, 48);
        write_u32(&mut bytes, 28, 16);

        bytes[32..36].copy_from_slice(b"HASH");
        write_u32(&mut bytes, 40, 32);
        write_u32(&mut bytes, 44, 32);
        bytes[48..64].copy_from_slice(b"0123456789abcdef");
        bytes
    }

    #[test]
    fn parses_nested_sections_without_relocating_offsets() {
        let bytes = nested_render_file();
        let file = RenderFile::parse(&bytes).unwrap();

        assert_eq!(file.header().kind, FourCc::from_bytes(*b".3DD"));
        assert_eq!(file.header().version_major, 2);
        assert_eq!(file.sections().len(), 1);
        let objects = &file.sections()[0];
        assert_eq!(objects.kind, FourCc::from_bytes(*b"OBJA"));
        assert!(objects.direct_data().is_empty());
        assert_eq!(objects.children().len(), 1);
        let hashes = &objects.children()[0];
        assert_eq!(hashes.kind, FourCc::from_bytes(*b"HASH"));
        assert_eq!(hashes.direct_data(), b"0123456789abcdef");
        assert_eq!(file.find_first(FourCc::from_bytes(*b"HASH")), Some(hashes));
    }

    #[test]
    fn respects_declared_file_size_when_input_has_trailing_bytes() {
        let mut bytes = nested_render_file();
        bytes.extend_from_slice(b"trailing");
        let file = RenderFile::parse(&bytes).unwrap();

        assert_eq!(file.bytes().len(), 64);
    }

    #[test]
    fn rejects_section_with_invalid_child_boundary() {
        let mut bytes = nested_render_file();
        write_u32(&mut bytes, 28, 15);

        assert!(matches!(
            RenderFile::parse(&bytes),
            Err(RenderFileError::InvalidSectionDataSize { offset: 16, .. })
        ));
    }

    #[test]
    fn rejects_excessively_nested_section_headers() {
        fn nested(count: usize) -> Vec<u8> {
            let mut bytes = vec![0u8; HEADER_LEN + count * SECTION_HEADER_LEN];
            let len = bytes.len() as u32;
            write_u32(&mut bytes, 8, len);
            bytes[12..16].copy_from_slice(b".3DD");
            for depth in 0..count {
                let offset = HEADER_LEN + depth * SECTION_HEADER_LEN;
                bytes[offset..offset + 4].copy_from_slice(b"OBJA");
                write_u32(&mut bytes, offset + 8, ((count - depth) * SECTION_HEADER_LEN) as u32);
                write_u32(&mut bytes, offset + 12, SECTION_HEADER_LEN as u32);
            }
            bytes
        }
        assert!(RenderFile::parse(&nested(MAX_SECTION_DEPTH)).is_ok());
        assert!(matches!(
            RenderFile::parse(&nested(MAX_SECTION_DEPTH + 1)),
            Err(RenderFileError::SectionNestingTooDeep { .. })
        ));
    }
}
