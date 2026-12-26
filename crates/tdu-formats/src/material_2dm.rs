use std::error::Error;
use std::fmt;

use crate::render_file::{FourCc, RenderFile, RenderFileError};

const KIND_2DM: FourCc = FourCc::from_bytes(*b".2DM");
const KIND_LAYER_ARRAY: FourCc = FourCc::from_bytes(*b"LAYA");
const KIND_LAYER: FourCc = FourCc::from_bytes(*b"LAY.");
const KIND_PARAMETER_ARRAY: FourCc = FourCc::from_bytes(*b"PARA");
const KIND_PARAMETER: FourCc = FourCc::from_bytes(*b"PAR.");
const KIND_MATERIAL_ARRAY: FourCc = FourCc::from_bytes(*b"MATA");
const KIND_MATERIAL: FourCc = FourCc::from_bytes(*b"MAT.");
const KIND_HASH: FourCc = FourCc::from_bytes(*b"HASH");
const MATERIAL_PARAMETER_GENERIC: u32 = 2;
const MATERIAL_DISK_LEN: usize = 0xd0;
const GENERIC_PARAMETER_LEN: usize = 0x50;
const HASH_ENTRY_LEN: usize = 16;
const MATERIAL_PARAMETER_TERRAIN: u32 = 1;
const MATERIAL_LAYER_LEN: usize = 0x110;
const MATERIAL_TEXTURE_LEN: usize = 0x20;
const MATERIAL_TEXTURES_OFFSET: usize = 0x10;
const MAX_TEXTURES_PER_LAYER: usize = 8;
const TERRAIN_PARAMETER_LEN: usize = 0x80;
const TERRAIN_LAYER_OFFSETS_OFFSET: usize = 0x60;
const MAX_TERRAIN_LAYERS: usize = 8;

pub const ROAD_PARAMETER_HASH: u64 = 0xc8ad_93c9_5455_291b;
pub const ROAD_DETAIL_TEXTURE_TYPE: u64 = u64::from_le_bytes(*b"DETAIL\0\0");
pub const SHADOW_TEXTURE_TYPE: u64 = u64::from_le_bytes(*b"SHADOW\0\0");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialTextureRef {
    pub texture_type_hash: u64,
    pub bitmap_hash: u64,
    pub min_mag_filter: u8,
    pub mip_filter: u8,
    pub sampler_address: [u8; 3],
}

impl MaterialTextureRef {
    pub const ENTRY_LEN: usize = MATERIAL_TEXTURE_LEN;

    /// Decode the role, bitmap identity and sampler contract of one LAY. entry.
    /// A native relocated entry has the same fields; its pointer is not a hash.
    pub fn from_layer_entry(entry: &[u8]) -> Option<Self> {
        if entry.len() < Self::ENTRY_LEN {
            return None;
        }
        Some(Self {
            texture_type_hash: read_u64(entry, 0),
            bitmap_hash: read_u64(entry, 8),
            min_mag_filter: entry[22],
            mip_filter: entry[23],
            sampler_address: [entry[24], entry[25], entry[26]],
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainMaterialLayer {
    pub section_offset: u32,
    pub blend_mode_test: u32,
    pub flags: u32,
    pub flags2: u32,
    pub uv_map_index: u32,
    pub alpha_value: u8,
    pub textures: Vec<MaterialTextureRef>,
}

#[derive(Debug)]
pub struct Material2Dm {
    pub terrain_parameter_hash: u64,
    pub custom_flags: [u8; 8],
    layers: Vec<TerrainMaterialLayer>,
}

impl Material2Dm {
    pub fn parse(bytes: &[u8]) -> Result<Self, Material2DmError> {
        let file = RenderFile::parse(bytes).map_err(Material2DmError::RenderFile)?;
        if file.header().kind != KIND_2DM {
            return Err(Material2DmError::InvalidKind(file.header().kind));
        }

        let layer_array = file
            .find_first(KIND_LAYER_ARRAY)
            .ok_or(Material2DmError::MissingLayerArray)?;
        let parameter_array = file
            .find_first(KIND_PARAMETER_ARRAY)
            .ok_or(Material2DmError::MissingParameterArray)?;
        let parameter = parameter_array
            .children()
            .iter()
            .find(|section| section.kind == KIND_PARAMETER)
            .ok_or(Material2DmError::MissingTerrainParameter)?;
        let parameter_bytes = parameter.direct_data();
        if parameter_bytes.len() < TERRAIN_PARAMETER_LEN {
            return Err(Material2DmError::TerrainParameterTooSmall(
                parameter_bytes.len(),
            ));
        }

        let parameter_type = read_u32(parameter_bytes, 0);
        if parameter_type != MATERIAL_PARAMETER_TERRAIN {
            return Err(Material2DmError::UnexpectedParameterType(parameter_type));
        }
        let num_layers = read_u32(parameter_bytes, 4) as usize;
        if num_layers > MAX_TERRAIN_LAYERS {
            return Err(Material2DmError::TooManyLayers(num_layers));
        }
        let terrain_parameter_hash = read_u64(parameter_bytes, 8);
        let custom_flags: [u8; 8] = parameter_bytes[0x38..0x40].try_into().unwrap();

        let mut layers = Vec::with_capacity(num_layers);
        for layer_index in 0..num_layers {
            let blend_mode_test = read_u32(parameter_bytes, 0x40 + layer_index * 4);
            let pointer_offset = TERRAIN_LAYER_OFFSETS_OFFSET + layer_index * 4;
            let layer_offset = read_u32(parameter_bytes, pointer_offset);
            let layer =
                file.section_at_offset(layer_offset)
                    .ok_or(Material2DmError::MissingLayer {
                        index: layer_index,
                        offset: layer_offset,
                    })?;
            if layer.kind != KIND_LAYER
                || !layer_array
                    .children()
                    .iter()
                    .any(|candidate| candidate.offset == layer_offset)
            {
                return Err(Material2DmError::UnexpectedLayerTarget {
                    index: layer_index,
                    offset: layer_offset,
                    kind: layer.kind,
                });
            }

            let payload = layer.direct_data();
            if payload.len() < MATERIAL_LAYER_LEN {
                return Err(Material2DmError::LayerTooSmall {
                    index: layer_index,
                    offset: layer_offset,
                    actual: payload.len(),
                });
            }
            let num_textures = payload[12] as usize;
            if num_textures > MAX_TEXTURES_PER_LAYER {
                return Err(Material2DmError::TooManyTextures {
                    index: layer_index,
                    count: num_textures,
                });
            }

            let mut textures = Vec::new();
            for texture_index in 0..num_textures {
                let texture_offset =
                    MATERIAL_TEXTURES_OFFSET + texture_index * MATERIAL_TEXTURE_LEN;
                let texture = MaterialTextureRef::from_layer_entry(&payload[texture_offset..])
                    .ok_or(Material2DmError::LayerTooSmall {
                        index: layer_index,
                        offset: layer_offset,
                        actual: payload.len(),
                    })?;
                if texture.bitmap_hash != 0 {
                    textures.push(texture);
                }
            }

            layers.push(TerrainMaterialLayer {
                section_offset: layer_offset,
                blend_mode_test,
                flags: read_u32(payload, 0),
                flags2: read_u32(payload, 4),
                uv_map_index: read_u32(payload, 8),
                alpha_value: payload[13],
                textures,
            });
        }

        Ok(Self {
            terrain_parameter_hash,
            custom_flags,
            layers,
        })
    }

    pub fn layers(&self) -> &[TerrainMaterialLayer] {
        &self.layers
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectMaterialLayer {
    pub flags: u32,
    pub flags2: u32,
    pub uv_map_index: u32,
    pub alpha_value: u8,
    pub textures: Vec<MaterialTextureRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectMaterialDefinition {
    pub hashcode: u64,
    pub fx_flags: u32,
    pub alpha_test: u8,
    pub alpha_ref: u8,
    pub src_blend: u8,
    pub dst_blend: u8,
    pub blend_op: u8,
    pub parameter_hash: u64,
    pub num_uv_maps: u8,
    pub custom_flags: [u8; 8],
    pub layer: ObjectMaterialLayer,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ObjectMaterialBank2Dm {
    materials: Vec<ObjectMaterialDefinition>,
}

impl ObjectMaterialBank2Dm {
    pub fn parse(bytes: &[u8]) -> Result<Self, ObjectMaterial2DmError> {
        let file = RenderFile::parse(bytes).map_err(ObjectMaterial2DmError::RenderFile)?;
        if file.header().kind != KIND_2DM {
            return Err(ObjectMaterial2DmError::InvalidKind(file.header().kind));
        }
        let material_array = file
            .find_first(KIND_MATERIAL_ARRAY)
            .ok_or(ObjectMaterial2DmError::MissingMaterialArray)?;
        let hashes = material_array
            .children()
            .iter()
            .find(|section| section.kind == KIND_HASH)
            .ok_or(ObjectMaterial2DmError::MissingMaterialHashTable)?;
        let hash_bytes = hashes.direct_data();
        if !hash_bytes.len().is_multiple_of(HASH_ENTRY_LEN) {
            return Err(ObjectMaterial2DmError::InvalidMaterialHashTableSize(
                hash_bytes.len(),
            ));
        }

        let mut materials = Vec::new();
        for record in hash_bytes.chunks_exact(HASH_ENTRY_LEN) {
            let hashcode = read_u64(record, 0);
            let material_offset = read_u32(record, 8);
            let material = file.section_at_offset(material_offset).ok_or(
                ObjectMaterial2DmError::MissingMaterial {
                    hashcode,
                    offset: material_offset,
                },
            )?;
            if material.kind != KIND_MATERIAL {
                return Err(ObjectMaterial2DmError::UnexpectedMaterialKind {
                    hashcode,
                    offset: material_offset,
                    kind: material.kind,
                });
            }
            let material_bytes = material.direct_data();
            if material_bytes.len() < MATERIAL_DISK_LEN + 4 {
                return Err(ObjectMaterial2DmError::MaterialTooSmall {
                    hashcode,
                    actual: material_bytes.len(),
                });
            }
            if read_u16(material_bytes, 2) == 0 {
                continue;
            }
            let parameter_offset = read_u32(material_bytes, MATERIAL_DISK_LEN);
            let parameter = file.section_at_offset(parameter_offset).ok_or(
                ObjectMaterial2DmError::MissingParameter {
                    hashcode,
                    offset: parameter_offset,
                },
            )?;
            if parameter.kind != KIND_PARAMETER {
                return Err(ObjectMaterial2DmError::UnexpectedParameterKind {
                    hashcode,
                    offset: parameter_offset,
                    kind: parameter.kind,
                });
            }
            let parameter_bytes = parameter.direct_data();
            if parameter_bytes.len() < GENERIC_PARAMETER_LEN {
                return Err(ObjectMaterial2DmError::ParameterTooSmall {
                    hashcode,
                    actual: parameter_bytes.len(),
                });
            }
            if read_u32(parameter_bytes, 0) != MATERIAL_PARAMETER_GENERIC
                || read_u32(parameter_bytes, 4) == 0
            {
                continue;
            }

            let layer_offset = read_u32(parameter_bytes, 0x44);
            let layer = file.section_at_offset(layer_offset).ok_or(
                ObjectMaterial2DmError::MissingLayer {
                    hashcode,
                    offset: layer_offset,
                },
            )?;
            if layer.kind != KIND_LAYER {
                return Err(ObjectMaterial2DmError::UnexpectedLayerKind {
                    hashcode,
                    offset: layer_offset,
                    kind: layer.kind,
                });
            }
            let payload = layer.direct_data();
            if payload.len() < MATERIAL_LAYER_LEN {
                return Err(ObjectMaterial2DmError::LayerTooSmall {
                    hashcode,
                    actual: payload.len(),
                });
            }
            let num_textures = payload[12] as usize;
            if num_textures > MAX_TEXTURES_PER_LAYER {
                return Err(ObjectMaterial2DmError::TooManyTextures {
                    hashcode,
                    count: num_textures,
                });
            }
            let mut textures = Vec::new();
            for texture_index in 0..num_textures {
                let texture_offset =
                    MATERIAL_TEXTURES_OFFSET + texture_index * MATERIAL_TEXTURE_LEN;
                let texture = MaterialTextureRef::from_layer_entry(&payload[texture_offset..])
                    .ok_or(ObjectMaterial2DmError::LayerTooSmall {
                        hashcode,
                        actual: payload.len(),
                    })?;
                if texture.bitmap_hash != 0 {
                    textures.push(texture);
                }
            }

            materials.push(ObjectMaterialDefinition {
                hashcode,
                fx_flags: read_u32(material_bytes, 4),
                alpha_test: material_bytes[21],
                alpha_ref: material_bytes[23],
                src_blend: material_bytes[24],
                dst_blend: material_bytes[25],
                blend_op: material_bytes[26],
                parameter_hash: read_u64(parameter_bytes, 8),
                num_uv_maps: parameter_bytes[0x24],
                custom_flags: parameter_bytes[0x38..0x40].try_into().unwrap(),
                layer: ObjectMaterialLayer {
                    flags: read_u32(payload, 0),
                    flags2: read_u32(payload, 4),
                    uv_map_index: read_u32(payload, 8),
                    alpha_value: payload[13],
                    textures,
                },
            });
        }
        Ok(Self { materials })
    }

    pub fn materials(&self) -> &[ObjectMaterialDefinition] {
        &self.materials
    }

    pub fn material_for_hash(&self, hashcode: u64) -> Option<&ObjectMaterialDefinition> {
        self.materials
            .iter()
            .find(|material| material.hashcode == hashcode)
    }
}

#[derive(Debug)]
pub enum ObjectMaterial2DmError {
    RenderFile(RenderFileError),
    InvalidKind(FourCc),
    MissingMaterialArray,
    MissingMaterialHashTable,
    InvalidMaterialHashTableSize(usize),
    MissingMaterial {
        hashcode: u64,
        offset: u32,
    },
    UnexpectedMaterialKind {
        hashcode: u64,
        offset: u32,
        kind: FourCc,
    },
    MaterialTooSmall {
        hashcode: u64,
        actual: usize,
    },
    MissingParameter {
        hashcode: u64,
        offset: u32,
    },
    UnexpectedParameterKind {
        hashcode: u64,
        offset: u32,
        kind: FourCc,
    },
    ParameterTooSmall {
        hashcode: u64,
        actual: usize,
    },
    MissingLayer {
        hashcode: u64,
        offset: u32,
    },
    UnexpectedLayerKind {
        hashcode: u64,
        offset: u32,
        kind: FourCc,
    },
    LayerTooSmall {
        hashcode: u64,
        actual: usize,
    },
    TooManyTextures {
        hashcode: u64,
        count: usize,
    },
}

impl fmt::Display for ObjectMaterial2DmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RenderFile(error) => write!(f, "object 2DM render file: {error}"),
            Self::InvalidKind(kind) => write!(f, "expected .2DM object material bank, got {kind}"),
            Self::MissingMaterialArray => f.write_str("object 2DM has no MATA section"),
            Self::MissingMaterialHashTable => f.write_str("object 2DM MATA has no HASH section"),
            Self::InvalidMaterialHashTableSize(size) => write!(
                f,
                "object 2DM material HASH payload has invalid size {size}"
            ),
            Self::MissingMaterial { hashcode, offset } => write!(
                f,
                "object 2DM material 0x{hashcode:016x} points to missing section 0x{offset:x}"
            ),
            Self::UnexpectedMaterialKind {
                hashcode,
                offset,
                kind,
            } => write!(
                f,
                "object 2DM material 0x{hashcode:016x} at 0x{offset:x} is {kind}, expected MAT."
            ),
            Self::MaterialTooSmall { hashcode, actual } => write!(
                f,
                "object 2DM material 0x{hashcode:016x} is too small: {actual} bytes"
            ),
            Self::MissingParameter { hashcode, offset } => write!(
                f,
                "object 2DM material 0x{hashcode:016x} parameter points to missing section 0x{offset:x}"
            ),
            Self::UnexpectedParameterKind {
                hashcode,
                offset,
                kind,
            } => write!(
                f,
                "object 2DM material 0x{hashcode:016x} parameter at 0x{offset:x} is {kind}, expected PAR."
            ),
            Self::ParameterTooSmall { hashcode, actual } => write!(
                f,
                "object 2DM material 0x{hashcode:016x} generic parameter is too small: {actual} bytes"
            ),
            Self::MissingLayer { hashcode, offset } => write!(
                f,
                "object 2DM material 0x{hashcode:016x} layer points to missing section 0x{offset:x}"
            ),
            Self::UnexpectedLayerKind {
                hashcode,
                offset,
                kind,
            } => write!(
                f,
                "object 2DM material 0x{hashcode:016x} layer at 0x{offset:x} is {kind}, expected LAY."
            ),
            Self::LayerTooSmall { hashcode, actual } => write!(
                f,
                "object 2DM material 0x{hashcode:016x} layer is too small: {actual} bytes"
            ),
            Self::TooManyTextures { hashcode, count } => write!(
                f,
                "object 2DM material 0x{hashcode:016x} layer declares {count} textures; max is {MAX_TEXTURES_PER_LAYER}"
            ),
        }
    }
}

impl Error for ObjectMaterial2DmError {}

#[derive(Debug)]
pub enum Material2DmError {
    RenderFile(RenderFileError),
    InvalidKind(FourCc),
    MissingLayerArray,
    MissingParameterArray,
    MissingTerrainParameter,
    TerrainParameterTooSmall(usize),
    UnexpectedParameterType(u32),
    TooManyLayers(usize),
    MissingLayer {
        index: usize,
        offset: u32,
    },
    UnexpectedLayerTarget {
        index: usize,
        offset: u32,
        kind: FourCc,
    },
    LayerTooSmall {
        index: usize,
        offset: u32,
        actual: usize,
    },
    TooManyTextures {
        index: usize,
        count: usize,
    },
}

impl fmt::Display for Material2DmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RenderFile(error) => write!(f, "2DM render file: {error}"),
            Self::InvalidKind(kind) => write!(f, "expected .2DM render file, got {kind}"),
            Self::MissingLayerArray => f.write_str("2DM has no LAYA section"),
            Self::MissingParameterArray => f.write_str("2DM has no PARA section"),
            Self::MissingTerrainParameter => f.write_str("2DM PARA has no PAR. section"),
            Self::TerrainParameterTooSmall(actual) => {
                write!(f, "2DM terrain parameter is too small: {actual} bytes")
            }
            Self::UnexpectedParameterType(kind) => {
                write!(f, "2DM parameter type {kind} is not terrain")
            }
            Self::TooManyLayers(count) => {
                write!(f, "2DM terrain parameter declares {count} layers")
            }
            Self::MissingLayer { index, offset } => write!(
                f,
                "2DM terrain layer {index} points to missing section 0x{offset:x}"
            ),
            Self::UnexpectedLayerTarget {
                index,
                offset,
                kind,
            } => write!(
                f,
                "2DM terrain layer {index} points to {kind} at 0x{offset:x}, not a LAYA child"
            ),
            Self::LayerTooSmall {
                index,
                offset,
                actual,
            } => write!(
                f,
                "2DM terrain layer {index} at 0x{offset:x} is too small: {actual} bytes"
            ),
            Self::TooManyTextures { index, count } => {
                write!(f, "2DM terrain layer {index} declares {count} textures")
            }
        }
    }
}

impl Error for Material2DmError {}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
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

    #[test]
    fn resolves_terrain_parameter_layer_order_and_texture_hashes() {
        let layer_array_offset = 16usize;
        let first_layer_offset = 32usize;
        let second_layer_offset = first_layer_offset + 288;
        let parameter_array_offset = layer_array_offset + 16 + 288 * 2;
        let parameter_offset = parameter_array_offset + 16;
        let file_size = parameter_offset + 144;
        let mut bytes = vec![0u8; file_size];

        write_u32(&mut bytes, 8, file_size as u32);
        bytes[12..16].copy_from_slice(b".2DM");

        bytes[layer_array_offset..layer_array_offset + 4].copy_from_slice(b"LAYA");
        write_u32(&mut bytes, layer_array_offset + 8, (16 + 288 * 2) as u32);
        write_u32(&mut bytes, layer_array_offset + 12, 16);

        for (offset, hash) in [
            (first_layer_offset, 0x1111_2222_3333_4444u64),
            (second_layer_offset, 0x5555_6666_7777_8888u64),
        ] {
            bytes[offset..offset + 4].copy_from_slice(b"LAY.");
            write_u32(&mut bytes, offset + 8, 288);
            write_u32(&mut bytes, offset + 12, 288);
            let payload = offset + 16;
            bytes[payload + 12] = 1;
            write_u64(&mut bytes, payload + 24, hash);
        }

        bytes[parameter_array_offset..parameter_array_offset + 4].copy_from_slice(b"PARA");
        write_u32(&mut bytes, parameter_array_offset + 8, 160);
        write_u32(&mut bytes, parameter_array_offset + 12, 16);

        bytes[parameter_offset..parameter_offset + 4].copy_from_slice(b"PAR.");
        write_u32(&mut bytes, parameter_offset + 8, 144);
        write_u32(&mut bytes, parameter_offset + 12, 144);
        let parameter = parameter_offset + 16;
        write_u32(&mut bytes, parameter, MATERIAL_PARAMETER_TERRAIN);
        write_u32(&mut bytes, parameter + 4, 2);
        write_u64(&mut bytes, parameter + 8, 0xdead_beef);
        bytes[parameter + 0x38..parameter + 0x40].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        write_u32(&mut bytes, parameter + 0x40, 0x1122_3344);
        write_u32(&mut bytes, parameter + 0x44, 0x5566_7788);
        write_u32(
            &mut bytes,
            parameter + TERRAIN_LAYER_OFFSETS_OFFSET,
            first_layer_offset as u32,
        );
        write_u32(
            &mut bytes,
            parameter + TERRAIN_LAYER_OFFSETS_OFFSET + 4,
            second_layer_offset as u32,
        );

        let material = Material2Dm::parse(&bytes).unwrap();
        assert_eq!(material.terrain_parameter_hash, 0xdead_beef);
        assert_eq!(material.custom_flags, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(material.layers().len(), 2);
        assert_eq!(material.layers()[0].blend_mode_test, 0x1122_3344);
        assert_eq!(material.layers()[1].blend_mode_test, 0x5566_7788);
        assert_eq!(
            material.layers()[0].textures[0].bitmap_hash,
            0x1111_2222_3333_4444
        );
        assert_eq!(
            material.layers()[1].textures[0].bitmap_hash,
            0x5555_6666_7777_8888
        );
    }

    #[test]
    fn resolves_generic_material_texture_binding() {
        let layer_array = 16usize;
        let layer = 32usize;
        let parameter_array = 320usize;
        let parameter = 336usize;
        let material_array = 432usize;
        let hash_section = 448usize;
        let material = 480usize;
        let file_size = 708usize;
        let mut bytes = vec![0u8; file_size];

        write_u32(&mut bytes, 8, file_size as u32);
        bytes[12..16].copy_from_slice(b".2DM");

        bytes[layer_array..layer_array + 4].copy_from_slice(b"LAYA");
        write_u32(&mut bytes, layer_array + 8, 304);
        write_u32(&mut bytes, layer_array + 12, 16);
        bytes[layer..layer + 4].copy_from_slice(b"LAY.");
        write_u32(&mut bytes, layer + 8, 288);
        write_u32(&mut bytes, layer + 12, 288);
        let layer_payload = layer + 16;
        write_u32(&mut bytes, layer_payload, 5);
        write_u32(&mut bytes, layer_payload + 4, 6);
        write_u32(&mut bytes, layer_payload + 8, 2);
        bytes[layer_payload + 12] = 1;
        bytes[layer_payload + 13] = 200;
        let texture = layer_payload + MATERIAL_TEXTURES_OFFSET;
        write_u64(&mut bytes, texture, 51);
        write_u64(&mut bytes, texture + 8, 34);
        bytes[texture + 22] = 1;
        bytes[texture + 23] = 2;
        bytes[texture + 24..texture + 27].copy_from_slice(&[2, 3, 4]);

        bytes[parameter_array..parameter_array + 4].copy_from_slice(b"PARA");
        write_u32(&mut bytes, parameter_array + 8, 112);
        write_u32(&mut bytes, parameter_array + 12, 16);
        bytes[parameter..parameter + 4].copy_from_slice(b"PAR.");
        write_u32(&mut bytes, parameter + 8, 96);
        write_u32(&mut bytes, parameter + 12, 96);
        let parameter_payload = parameter + 16;
        write_u32(&mut bytes, parameter_payload, MATERIAL_PARAMETER_GENERIC);
        write_u32(&mut bytes, parameter_payload + 4, 1);
        write_u64(&mut bytes, parameter_payload + 8, 68);
        bytes[parameter_payload + 0x24] = 3;
        bytes[parameter_payload + 0x38..parameter_payload + 0x40]
            .copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        write_u32(&mut bytes, parameter_payload + 0x44, layer as u32);

        bytes[material_array..material_array + 4].copy_from_slice(b"MATA");
        write_u32(&mut bytes, material_array + 8, 276);
        write_u32(&mut bytes, material_array + 12, 16);
        bytes[hash_section..hash_section + 4].copy_from_slice(b"HASH");
        write_u32(&mut bytes, hash_section + 8, 32);
        write_u32(&mut bytes, hash_section + 12, 32);
        write_u64(&mut bytes, hash_section + 16, 17);
        write_u32(&mut bytes, hash_section + 24, material as u32);

        bytes[material..material + 4].copy_from_slice(b"MAT.");
        write_u32(&mut bytes, material + 8, 228);
        write_u32(&mut bytes, material + 12, 228);
        let material_payload = material + 16;
        bytes[material_payload + 2..material_payload + 4].copy_from_slice(&1u16.to_le_bytes());
        write_u32(&mut bytes, material_payload + 4, 9);
        bytes[material_payload + 21] = 1;
        bytes[material_payload + 23] = 128;
        bytes[material_payload + 24] = 2;
        bytes[material_payload + 25] = 3;
        bytes[material_payload + 26] = 4;
        write_u32(
            &mut bytes,
            material_payload + MATERIAL_DISK_LEN,
            parameter as u32,
        );

        let bank = ObjectMaterialBank2Dm::parse(&bytes).unwrap();
        let material = bank.material_for_hash(17).unwrap();
        assert_eq!(material.fx_flags, 9);
        assert_eq!(material.parameter_hash, 68);
        assert_eq!(material.num_uv_maps, 3);
        assert_eq!(material.layer.uv_map_index, 2);
        assert_eq!(material.layer.textures[0].bitmap_hash, 34);
        assert_eq!(material.layer.textures[0].sampler_address, [2, 3, 4]);
        assert_eq!(material.alpha_test, 1);
        assert_eq!(material.alpha_ref, 128);
    }
}
