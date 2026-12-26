use std::collections::HashMap;
use std::error::Error;
use std::fmt;

use crate::render_file::{FourCc, RenderFile, RenderFileError};

const KIND_3DD: FourCc = FourCc::from_bytes(*b".3DD");
const KIND_OBJECT_ARRAY: FourCc = FourCc::from_bytes(*b"OBJA");
const KIND_INSTANCE_ARRAY: FourCc = FourCc::from_bytes(*b"INSA");
const KIND_HASH: FourCc = FourCc::from_bytes(*b"HASH");
const KIND_OBJECT: FourCc = FourCc::from_bytes(*b"OBJ.");
const KIND_HEIGHTMAP: FourCc = FourCc::from_bytes(*b"HMAP");
const KIND_INSTANCE: FourCc = FourCc::from_bytes(*b"INS.");
const KIND_MATERIAL_BANK: FourCc = FourCc::from_bytes(*b"MBNK");
const HASH_ENTRY_LEN: usize = 16;
const SECTION_HEADER_LEN: usize = 16;
const HEIGHTMAP_FIXED_LEN: usize = 0x30;
const HEIGHTMAP_ERROR_VALUES_PER_TILE: usize = 5;
const INSTANCE_FIXED_LEN: usize = 0xa0;
const INSTANCE_LOD_COUNT: usize = 4;
const INSTANCE_LOD_OFFSET: usize = 0x50;
const INSTANCE_LOD_LEN: usize = 0x14;

#[derive(Debug, Clone, PartialEq)]
pub struct HeightmapObject {
    pub hashcode: u64,
    pub section_offset: u32,
    pub flags: u32,
    pub num_primitives: u32,
    pub bounding_sphere: [f32; 4],
    pub num_tiles: u32,
    pub num_tile_x: u32,
    pub num_tile_z: u32,
    pub tile_size: f32,
}

impl HeightmapObject {
    pub fn grid_width(&self) -> Option<usize> {
        usize::try_from(self.num_tile_x)
            .ok()?
            .checked_mul(usize::try_from(self.num_tiles).ok()?)?
            .checked_add(1)
    }

    pub fn grid_height(&self) -> Option<usize> {
        usize::try_from(self.num_tile_z)
            .ok()?
            .checked_mul(usize::try_from(self.num_tiles).ok()?)?
            .checked_add(1)
    }

    pub fn world_width(&self) -> f32 {
        self.num_tile_x as f32 * self.num_tiles as f32 * self.tile_size
    }

    pub fn world_depth(&self) -> f32 {
        self.num_tile_z as f32 * self.num_tiles as f32 * self.tile_size
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderObjectDefinition {
    pub hashcode: u64,
    pub section_offset: u32,
    pub flags: u32,
    pub num_primitives: u32,
    pub bounding_sphere: [f32; 4],
    pub is_heightmap: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstanceLodDefinition {
    pub object_hash: Option<u64>,
    pub distances: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstanceDefinition {
    pub hashcode: u64,
    pub section_offset: u32,
    pub matrix: [[f32; 4]; 4],
    pub flags: u32,
    pub color: u32,
    pub material_hashes: Vec<u64>,
    pub lods: Vec<InstanceLodDefinition>,
}

impl InstanceDefinition {
    pub fn transform_point(&self, local: [f32; 3]) -> [f32; 3] {
        let [x, y, z] = local;
        [
            x * self.matrix[0][0]
                + y * self.matrix[1][0]
                + z * self.matrix[2][0]
                + self.matrix[3][0],
            x * self.matrix[0][1]
                + y * self.matrix[1][1]
                + z * self.matrix[2][1]
                + self.matrix[3][1],
            x * self.matrix[0][2]
                + y * self.matrix[1][2]
                + z * self.matrix[2][2]
                + self.matrix[3][2],
        ]
    }
}

#[derive(Debug)]
pub struct Scene3Dd {
    heightmaps: Vec<HeightmapObject>,
    objects: Vec<RenderObjectDefinition>,
    instances: Vec<InstanceDefinition>,
}

impl Scene3Dd {
    pub fn parse(bytes: &[u8]) -> Result<Self, Scene3DdError> {
        let file = RenderFile::parse(bytes).map_err(Scene3DdError::RenderFile)?;
        if file.header().kind != KIND_3DD {
            return Err(Scene3DdError::InvalidKind(file.header().kind));
        }

        let mut object_definitions = Vec::new();
        let mut object_hash_records = HashMap::new();
        let mut heightmaps = Vec::new();

        if let Some(objects) = file.find_first(KIND_OBJECT_ARRAY) {
            let hashes = objects
                .children()
                .iter()
                .find(|section| section.kind == KIND_HASH)
                .ok_or(Scene3DdError::MissingObjectHashTable)?;
            let hash_bytes = hashes.direct_data();
            if !hash_bytes.len().is_multiple_of(HASH_ENTRY_LEN) {
                return Err(Scene3DdError::InvalidHashTableSize(hash_bytes.len()));
            }

            for (record_index, record) in hash_bytes.chunks_exact(HASH_ENTRY_LEN).enumerate() {
                let hashcode = read_u64(record, 0);
                let target_offset = read_u32(record, 8);
                let target = file.section_at_offset(target_offset).ok_or(
                    Scene3DdError::MissingHashTarget {
                        hashcode,
                        offset: target_offset,
                    },
                )?;
                if target.kind != KIND_OBJECT && target.kind != KIND_HEIGHTMAP {
                    continue;
                }

                let payload = target.direct_data();
                if payload.len() < 0x20 {
                    return Err(Scene3DdError::ObjectTooSmall {
                        hashcode,
                        offset: target_offset,
                        actual: payload.len(),
                    });
                }
                let bounding_sphere = [
                    read_f32(payload, 16),
                    read_f32(payload, 20),
                    read_f32(payload, 24),
                    read_f32(payload, 28),
                ];
                if bounding_sphere.iter().any(|value| !value.is_finite()) {
                    return Err(Scene3DdError::NonFiniteObject {
                        hashcode,
                        offset: target_offset,
                    });
                }
                // The HASH payload starts immediately after its section header.
                // Its entire validated range is inside file.bytes().
                let record_offset = hashes.offset as usize + SECTION_HEADER_LEN + record_index * HASH_ENTRY_LEN;
                object_hash_records.insert(record_offset, hashcode);
                object_definitions.push(RenderObjectDefinition {
                    hashcode,
                    section_offset: target_offset,
                    flags: read_u32(payload, 0),
                    num_primitives: read_u32(payload, 12),
                    bounding_sphere,
                    is_heightmap: target.kind == KIND_HEIGHTMAP,
                });

                if target.kind != KIND_HEIGHTMAP {
                    continue;
                }
                if payload.len() < HEIGHTMAP_FIXED_LEN {
                    return Err(Scene3DdError::HeightmapTooSmall {
                        offset: target_offset,
                        actual: payload.len(),
                    });
                }

                let num_tiles = read_u32(payload, 32);
                let num_tile_x = read_u32(payload, 36);
                let num_tile_z = read_u32(payload, 40);
                let tile_size = read_f32(payload, 44);
                if num_tiles == 0
                    || num_tile_x == 0
                    || num_tile_z == 0
                    || !tile_size.is_finite()
                    || tile_size <= 0.0
                    || !(num_tile_x as f32 * num_tiles as f32 * tile_size).is_finite()
                    || !(num_tile_z as f32 * num_tiles as f32 * tile_size).is_finite()
                {
                    return Err(Scene3DdError::InvalidHeightmapGrid {
                        offset: target_offset,
                        num_tiles,
                        num_tile_x,
                        num_tile_z,
                        tile_size,
                    });
                }

                let grid_dimension = |count: u32| {
                    usize::try_from(count).ok()?
                        .checked_mul(usize::try_from(num_tiles).ok()?)?
                        .checked_add(1)
                };
                grid_dimension(num_tile_x)
                    .and_then(|width| width.checked_mul(grid_dimension(num_tile_z)?))
                    .ok_or(Scene3DdError::HeightmapGridOverflow { offset: target_offset })?;
                let error_values = usize::try_from(num_tile_x)
                    .ok()
                    .and_then(|x| x.checked_mul(usize::try_from(num_tile_z).ok()?))
                    .and_then(|tiles| tiles.checked_mul(HEIGHTMAP_ERROR_VALUES_PER_TILE))
                    .ok_or(Scene3DdError::HeightmapGridOverflow {
                        offset: target_offset,
                    })?;
                let expected_len = HEIGHTMAP_FIXED_LEN
                    .checked_add(error_values.checked_mul(4).ok_or(
                        Scene3DdError::HeightmapGridOverflow {
                            offset: target_offset,
                        },
                    )?)
                    .ok_or(Scene3DdError::HeightmapGridOverflow {
                        offset: target_offset,
                    })?;
                if payload.len() < expected_len {
                    return Err(Scene3DdError::HeightmapErrorPyramidTooSmall {
                        offset: target_offset,
                        expected: expected_len,
                        actual: payload.len(),
                    });
                }

                heightmaps.push(HeightmapObject {
                    hashcode,
                    section_offset: target_offset,
                    flags: read_u32(payload, 0),
                    num_primitives: read_u32(payload, 12),
                    bounding_sphere,
                    num_tiles,
                    num_tile_x,
                    num_tile_z,
                    tile_size,
                });
            }
        }

        let mut instances = Vec::new();
        if let Some(instance_array) = file.find_first(KIND_INSTANCE_ARRAY) {
            let instance_hashes = instance_array
                .children()
                .iter()
                .find(|section| section.kind == KIND_HASH)
                .ok_or(Scene3DdError::MissingInstanceHashTable)?;
            let instance_hash_bytes = instance_hashes.direct_data();
            if !instance_hash_bytes.len().is_multiple_of(HASH_ENTRY_LEN) {
                return Err(Scene3DdError::InvalidInstanceHashTableSize(
                    instance_hash_bytes.len(),
                ));
            }

            for record in instance_hash_bytes.chunks_exact(HASH_ENTRY_LEN) {
                let hashcode = read_u64(record, 0);
                let target_offset = read_u32(record, 8);
                let target = file.section_at_offset(target_offset).ok_or(
                    Scene3DdError::MissingInstanceHashTarget {
                        hashcode,
                        offset: target_offset,
                    },
                )?;
                if target.kind != KIND_INSTANCE {
                    return Err(Scene3DdError::UnexpectedInstanceKind {
                        hashcode,
                        offset: target_offset,
                        kind: target.kind,
                    });
                }
                let payload = target.direct_data();
                if payload.len() < INSTANCE_FIXED_LEN {
                    return Err(Scene3DdError::InstanceTooSmall {
                        hashcode,
                        offset: target_offset,
                        actual: payload.len(),
                    });
                }

                let mut matrix = [[0.0f32; 4]; 4];
                for (row, values) in matrix.iter_mut().enumerate() {
                    for (column, value) in values.iter_mut().enumerate() {
                        *value = read_f32(payload, (row * 4 + column) * 4);
                    }
                }
                if matrix.iter().flatten().any(|value| !value.is_finite()) {
                    return Err(Scene3DdError::NonFiniteInstanceMatrix {
                        hashcode,
                        offset: target_offset,
                    });
                }

                let material_bank_offset = read_u32(payload, 0x44);
                let material_hashes = if material_bank_offset == 0 {
                    Vec::new()
                } else {
                    let material_bank = file.section_at_offset(material_bank_offset).ok_or(
                        Scene3DdError::MissingInstanceMaterialBank {
                            hashcode,
                            offset: material_bank_offset,
                        },
                    )?;
                    if material_bank.kind != KIND_MATERIAL_BANK {
                        return Err(Scene3DdError::UnexpectedInstanceMaterialBankKind {
                            hashcode,
                            offset: material_bank_offset,
                            kind: material_bank.kind,
                        });
                    }
                    let material_bytes = material_bank.direct_data();
                    if !material_bytes.len().is_multiple_of(HASH_ENTRY_LEN) {
                        return Err(Scene3DdError::InvalidInstanceMaterialBankSize {
                            hashcode,
                            size: material_bytes.len(),
                        });
                    }
                    material_bytes
                        .chunks_exact(HASH_ENTRY_LEN)
                        .map(|record| read_u64(record, 0))
                        .collect()
                };

                let num_lods = usize::from(read_u16(payload, 0x4e));
                if num_lods > INSTANCE_LOD_COUNT {
                    return Err(Scene3DdError::InvalidInstanceLodCount {
                        hashcode,
                        offset: target_offset,
                        count: num_lods,
                    });
                }

                let mut lods = Vec::with_capacity(num_lods);
                for lod_index in 0..num_lods {
                    let lod_offset = INSTANCE_LOD_OFFSET + lod_index * INSTANCE_LOD_LEN;
                    let hash_record_offset = read_u32(payload, lod_offset) as usize;
                    let object_hash = if hash_record_offset == 0 {
                        None
                    } else {
                        let hash_record_end = hash_record_offset
                            .checked_add(HASH_ENTRY_LEN)
                            .ok_or(Scene3DdError::InstanceLodHashOffsetOverflow {
                                hashcode,
                                lod_index,
                            })?;
                        if hash_record_end > file.bytes().len() {
                            return Err(Scene3DdError::InstanceLodHashOutOfBounds {
                                hashcode,
                                lod_index,
                                offset: hash_record_offset,
                                file_len: file.bytes().len(),
                            });
                        }
                        let object_hash = object_hash_records.get(&hash_record_offset)
                            .copied()
                            .ok_or(Scene3DdError::InvalidInstanceLodHashRecord {
                                hashcode,
                                lod_index,
                                offset: hash_record_offset,
                            })?;
                        Some(object_hash)
                    };
                    let distances = [
                        read_f32(payload, lod_offset + 4),
                        read_f32(payload, lod_offset + 8),
                        read_f32(payload, lod_offset + 12),
                        read_f32(payload, lod_offset + 16),
                    ];
                    if distances.iter().any(|value| !value.is_finite()) {
                        return Err(Scene3DdError::NonFiniteInstanceLod {
                            hashcode,
                            lod_index,
                        });
                    }
                    lods.push(InstanceLodDefinition {
                        object_hash,
                        distances,
                    });
                }

                instances.push(InstanceDefinition {
                    hashcode,
                    section_offset: target_offset,
                    matrix,
                    flags: read_u32(payload, 0x40),
                    color: read_u32(payload, 0x48),
                    material_hashes,
                    lods,
                });
            }
        }

        Ok(Self {
            heightmaps,
            objects: object_definitions,
            instances,
        })
    }

    pub fn heightmaps(&self) -> &[HeightmapObject] {
        &self.heightmaps
    }

    pub fn objects(&self) -> &[RenderObjectDefinition] {
        &self.objects
    }

    pub fn object_for_hash(&self, hashcode: u64) -> Option<&RenderObjectDefinition> {
        self.objects
            .iter()
            .find(|object| object.hashcode == hashcode)
    }

    pub fn instances(&self) -> &[InstanceDefinition] {
        &self.instances
    }

    pub fn instance_for_hash(&self, hashcode: u64) -> Option<&InstanceDefinition> {
        self.instances
            .iter()
            .find(|instance| instance.hashcode == hashcode)
    }
}

#[derive(Debug)]
pub enum Scene3DdError {
    RenderFile(RenderFileError),
    InvalidKind(FourCc),
    MissingObjectArray,
    MissingObjectHashTable,
    InvalidHashTableSize(usize),
    MissingHashTarget {
        hashcode: u64,
        offset: u32,
    },
    ObjectTooSmall {
        hashcode: u64,
        offset: u32,
        actual: usize,
    },
    NonFiniteObject {
        hashcode: u64,
        offset: u32,
    },
    HeightmapTooSmall {
        offset: u32,
        actual: usize,
    },
    InvalidHeightmapGrid {
        offset: u32,
        num_tiles: u32,
        num_tile_x: u32,
        num_tile_z: u32,
        tile_size: f32,
    },
    HeightmapGridOverflow {
        offset: u32,
    },
    HeightmapErrorPyramidTooSmall {
        offset: u32,
        expected: usize,
        actual: usize,
    },
    MissingInstanceHashTable,
    InvalidInstanceHashTableSize(usize),
    MissingInstanceHashTarget {
        hashcode: u64,
        offset: u32,
    },
    UnexpectedInstanceKind {
        hashcode: u64,
        offset: u32,
        kind: FourCc,
    },
    InstanceTooSmall {
        hashcode: u64,
        offset: u32,
        actual: usize,
    },
    NonFiniteInstanceMatrix {
        hashcode: u64,
        offset: u32,
    },
    MissingInstanceMaterialBank {
        hashcode: u64,
        offset: u32,
    },
    UnexpectedInstanceMaterialBankKind {
        hashcode: u64,
        offset: u32,
        kind: FourCc,
    },
    InvalidInstanceMaterialBankSize {
        hashcode: u64,
        size: usize,
    },
    InvalidInstanceLodCount {
        hashcode: u64,
        offset: u32,
        count: usize,
    },
    InstanceLodHashOffsetOverflow {
        hashcode: u64,
        lod_index: usize,
    },
    InstanceLodHashOutOfBounds {
        hashcode: u64,
        lod_index: usize,
        offset: usize,
        file_len: usize,
    },
    InvalidInstanceLodHashRecord { hashcode: u64, lod_index: usize, offset: usize },
    MissingInstanceLodObject {
        hashcode: u64,
        lod_index: usize,
        object_hash: u64,
    },
    NonFiniteInstanceLod {
        hashcode: u64,
        lod_index: usize,
    },
}

impl fmt::Display for Scene3DdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RenderFile(error) => write!(f, "3DD render file: {error}"),
            Self::InvalidKind(kind) => write!(f, "expected .3DD render file, got {kind}"),
            Self::MissingObjectArray => f.write_str("3DD has no OBJA section"),
            Self::MissingObjectHashTable => f.write_str("3DD OBJA has no HASH section"),
            Self::InvalidHashTableSize(size) => {
                write!(f, "3DD object HASH payload has invalid size {size}")
            }
            Self::MissingHashTarget { hashcode, offset } => write!(
                f,
                "3DD object hash 0x{hashcode:016x} points to missing section 0x{offset:x}"
            ),
            Self::ObjectTooSmall {
                hashcode,
                offset,
                actual,
            } => write!(
                f,
                "3DD object 0x{hashcode:016x} at 0x{offset:x} is too small: {actual} bytes"
            ),
            Self::NonFiniteObject { hashcode, offset } => write!(
                f,
                "3DD object 0x{hashcode:016x} at 0x{offset:x} has a non-finite bounding sphere"
            ),
            Self::HeightmapTooSmall { offset, actual } => {
                write!(f, "3DD HMAP at 0x{offset:x} is too small: {actual} bytes")
            }
            Self::InvalidHeightmapGrid {
                offset,
                num_tiles,
                num_tile_x,
                num_tile_z,
                tile_size,
            } => write!(
                f,
                "3DD HMAP at 0x{offset:x} has invalid grid {num_tile_x}x{num_tile_z} tiles, {num_tiles} quads/tile, tile size {tile_size}"
            ),
            Self::HeightmapGridOverflow { offset } => {
                write!(f, "3DD HMAP at 0x{offset:x} grid dimensions overflow")
            }
            Self::HeightmapErrorPyramidTooSmall {
                offset,
                expected,
                actual,
            } => write!(
                f,
                "3DD HMAP at 0x{offset:x} error pyramid is truncated: need {expected} bytes, got {actual}"
            ),
            Self::MissingInstanceHashTable => f.write_str("3DD INSA has no HASH section"),
            Self::InvalidInstanceHashTableSize(size) => {
                write!(f, "3DD instance HASH payload has invalid size {size}")
            }
            Self::MissingInstanceHashTarget { hashcode, offset } => write!(
                f,
                "3DD instance hash 0x{hashcode:016x} points to missing section 0x{offset:x}"
            ),
            Self::UnexpectedInstanceKind {
                hashcode,
                offset,
                kind,
            } => write!(
                f,
                "3DD instance 0x{hashcode:016x} at 0x{offset:x} points to {kind}, expected INS."
            ),
            Self::InstanceTooSmall {
                hashcode,
                offset,
                actual,
            } => write!(
                f,
                "3DD instance 0x{hashcode:016x} at 0x{offset:x} is too small: {actual} bytes"
            ),
            Self::NonFiniteInstanceMatrix { hashcode, offset } => write!(
                f,
                "3DD instance 0x{hashcode:016x} at 0x{offset:x} has a non-finite transform"
            ),
            Self::MissingInstanceMaterialBank { hashcode, offset } => write!(
                f,
                "3DD instance 0x{hashcode:016x} material bank points to missing section 0x{offset:x}"
            ),
            Self::UnexpectedInstanceMaterialBankKind {
                hashcode,
                offset,
                kind,
            } => write!(
                f,
                "3DD instance 0x{hashcode:016x} material bank at 0x{offset:x} is {kind}, expected MBNK"
            ),
            Self::InvalidInstanceMaterialBankSize { hashcode, size } => write!(
                f,
                "3DD instance 0x{hashcode:016x} MBNK payload has invalid size {size}"
            ),
            Self::InvalidInstanceLodCount {
                hashcode,
                offset,
                count,
            } => write!(
                f,
                "3DD instance 0x{hashcode:016x} at 0x{offset:x} declares {count} LODs; max is {INSTANCE_LOD_COUNT}"
            ),
            Self::InstanceLodHashOffsetOverflow {
                hashcode,
                lod_index,
            } => write!(
                f,
                "3DD instance 0x{hashcode:016x} LOD {lod_index} hash pointer overflows"
            ),
            Self::InstanceLodHashOutOfBounds {
                hashcode,
                lod_index,
                offset,
                file_len,
            } => write!(
                f,
                "3DD instance 0x{hashcode:016x} LOD {lod_index} hash record at 0x{offset:x} exceeds {file_len}-byte file"
            ),
            Self::InvalidInstanceLodHashRecord { hashcode, lod_index, offset } => write!(
                f, "3DD instance 0x{hashcode:016x} LOD {lod_index} pointer 0x{offset:x} is not a resolved OBJA HASH record"
            ),
            Self::MissingInstanceLodObject {
                hashcode,
                lod_index,
                object_hash,
            } => write!(
                f,
                "3DD instance 0x{hashcode:016x} LOD {lod_index} references missing object hash 0x{object_hash:016x}"
            ),
            Self::NonFiniteInstanceLod {
                hashcode,
                lod_index,
            } => write!(
                f,
                "3DD instance 0x{hashcode:016x} LOD {lod_index} contains non-finite distances"
            ),
        }
    }
}

impl Error for Scene3DdError {}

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

    fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn write_u64(bytes: &mut [u8], offset: usize, value: u64) {
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn write_f32(bytes: &mut [u8], offset: usize, value: f32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn parses_heightmap_object_from_object_hash() {
        let hmap_payload_len = HEIGHTMAP_FIXED_LEN + 5 * 4;
        let hmap_size = 16 + hmap_payload_len;
        let file_size = 16 + 16 + 32 + hmap_size;
        let mut bytes = vec![0u8; file_size];

        write_u32(&mut bytes, 8, file_size as u32);
        bytes[12..16].copy_from_slice(b".3DD");

        bytes[16..20].copy_from_slice(b"OBJA");
        write_u32(&mut bytes, 24, (file_size - 16) as u32);
        write_u32(&mut bytes, 28, 16);

        bytes[32..36].copy_from_slice(b"HASH");
        write_u32(&mut bytes, 40, 32);
        write_u32(&mut bytes, 44, 32);
        write_u64(&mut bytes, 48, 0x1122_3344_5566_7788);
        write_u32(&mut bytes, 56, 64);

        bytes[64..68].copy_from_slice(b"HMAP");
        write_u32(&mut bytes, 72, hmap_size as u32);
        write_u32(&mut bytes, 76, hmap_size as u32);
        let payload = 80;
        write_u32(&mut bytes, payload + 12, 1);
        write_f32(&mut bytes, payload + 16, 384.0);
        write_f32(&mut bytes, payload + 20, 120.0);
        write_f32(&mut bytes, payload + 24, 384.0);
        write_f32(&mut bytes, payload + 28, 550.0);
        write_u32(&mut bytes, payload + 32, 2);
        write_u32(&mut bytes, payload + 36, 1);
        write_u32(&mut bytes, payload + 40, 1);
        write_f32(&mut bytes, payload + 44, 3.0);

        let scene = Scene3Dd::parse(&bytes).unwrap();
        let hmap = &scene.heightmaps()[0];
        assert_eq!(hmap.hashcode, 0x1122_3344_5566_7788);
        assert_eq!(hmap.grid_width(), Some(3));
        assert_eq!(hmap.grid_height(), Some(3));
        assert_eq!(hmap.world_width(), 6.0);
        assert_eq!(hmap.world_depth(), 6.0);

        write_f32(&mut bytes, payload + 44, f32::MAX);
        assert!(matches!(
            Scene3Dd::parse(&bytes),
            Err(Scene3DdError::InvalidHeightmapGrid { .. })
        ));
    }

    #[test]
    fn accepts_null_lod_hash_pointer_as_empty_lod() {
        let object_hash = 0x1111_2222_3333_4444u64;
        let instance_hash = 0x5555_6666_7777_8888u64;
        let object_array_size = 16 + 32 + 48;
        let instance_array_offset = 16 + object_array_size;
        let instance_array_size = 16 + 32 + 0xb0;
        let material_bank_offset = instance_array_offset + instance_array_size;
        let material_bank_size = 48usize;
        let file_size = material_bank_offset + material_bank_size;
        let mut bytes = vec![0u8; file_size];

        write_u32(&mut bytes, 8, file_size as u32);
        bytes[12..16].copy_from_slice(b".3DD");

        bytes[16..20].copy_from_slice(b"OBJA");
        write_u32(&mut bytes, 24, object_array_size as u32);
        write_u32(&mut bytes, 28, 16);
        bytes[32..36].copy_from_slice(b"HASH");
        write_u32(&mut bytes, 40, 32);
        write_u32(&mut bytes, 44, 32);
        write_u64(&mut bytes, 48, object_hash);
        write_u32(&mut bytes, 56, 64);
        bytes[64..68].copy_from_slice(b"OBJ.");
        write_u32(&mut bytes, 72, 48);
        write_u32(&mut bytes, 76, 48);
        let object_payload = 80;
        write_f32(&mut bytes, object_payload + 28, 1.0);

        let insa = instance_array_offset;
        bytes[insa..insa + 4].copy_from_slice(b"INSA");
        write_u32(&mut bytes, insa + 8, instance_array_size as u32);
        write_u32(&mut bytes, insa + 12, 16);

        let hash = insa + 16;
        bytes[hash..hash + 4].copy_from_slice(b"HASH");
        write_u32(&mut bytes, hash + 8, 32);
        write_u32(&mut bytes, hash + 12, 32);
        write_u64(&mut bytes, hash + 16, instance_hash);

        let ins = hash + 32;
        write_u32(&mut bytes, hash + 24, ins as u32);
        bytes[ins..ins + 4].copy_from_slice(b"INS.");
        write_u32(&mut bytes, ins + 8, 0xb0);
        write_u32(&mut bytes, ins + 12, 0xb0);
        let payload = ins + 16;
        for diagonal in [0usize, 5, 10, 15] {
            write_f32(&mut bytes, payload + diagonal * 4, 1.0);
        }
        write_u32(&mut bytes, payload + 0x44, material_bank_offset as u32);
        bytes[payload + 0x4e..payload + 0x50].copy_from_slice(&1u16.to_le_bytes());
        write_u32(&mut bytes, payload + 0x50, 0);
        write_f32(&mut bytes, payload + 0x54, 100.0);

        bytes[material_bank_offset..material_bank_offset + 4].copy_from_slice(b"MBNK");
        write_u32(
            &mut bytes,
            material_bank_offset + 8,
            material_bank_size as u32,
        );
        write_u32(
            &mut bytes,
            material_bank_offset + 12,
            material_bank_size as u32,
        );
        write_u64(&mut bytes, material_bank_offset + 16, 17);
        write_u64(&mut bytes, material_bank_offset + 32, 34);
        let scene = Scene3Dd::parse(&bytes).unwrap();
        let instance = scene.instance_for_hash(instance_hash).unwrap();
        assert_eq!(instance.lods.len(), 1);
        assert_eq!(instance.lods[0].object_hash, None);
        assert_eq!(instance.material_hashes, vec![17, 34]);

        // Only an actual object HASH record may be used as a non-null LOD reference.
        write_u32(&mut bytes, payload + 0x50, 48);
        let scene = Scene3Dd::parse(&bytes).unwrap();
        assert_eq!(scene.instance_for_hash(instance_hash).unwrap().lods[0].object_hash, Some(object_hash));

        write_u64(&mut bytes, material_bank_offset + 16, object_hash);
        for invalid in [49u32, (material_bank_offset + 16) as u32] {
            write_u32(&mut bytes, payload + 0x50, invalid);
            assert!(matches!(
                Scene3Dd::parse(&bytes),
                Err(Scene3DdError::InvalidInstanceLodHashRecord { .. })
            ));
        }
    }
}
