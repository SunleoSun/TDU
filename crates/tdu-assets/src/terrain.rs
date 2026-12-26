use std::error::Error;
use std::fmt;
use std::sync::Arc;

use tdu_formats::bnk::{Bnk, BnkEntry, BnkEntryType, BnkError};
use tdu_formats::geometry_3dg::{Geometry3Dg, Geometry3DgError};
use tdu_formats::material_2dm::{Material2Dm, Material2DmError, TerrainMaterialLayer};
use tdu_formats::scene_3dd::{Scene3Dd, Scene3DdError};
use tdu_formats::texture_2db::{BlockCompression, Texture2Db, Texture2DbError};

const GROUP_RENDER: u16 = 4;
const SUBTYPE_3DD: u16 = 0;
const SUBTYPE_3DG: u16 = 1;
const SUBTYPE_2DM: u16 = 2;
const SUBTYPE_2DB: u16 = 3;
const TERRAIN_DETAIL_UV_SCALE: f32 = 96.0;
const TERRAIN_NEAR_SHADE_DISTANCE: f32 = 768.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainShaderState {
    pub terrain_color: [f32; 3],
    pub terrain_contrast: f32,
    pub fog_enabled: bool,
    pub fog_start: f32,
    pub fog_end: f32,
    pub fog_max_intensity: f32,
    pub fog_color: [f32; 3],
}

impl Default for TerrainShaderState {
    fn default() -> Self {
        Self {
            terrain_color: [1.0, 1.0, 1.0],
            terrain_contrast: 1.0,
            fog_enabled: true,
            fog_start: 0.0,
            fog_end: 12_500.0,
            fog_max_intensity: 1.0,
            fog_color: [0.39, 0.58, 0.79],
        }
    }
}

impl TerrainShaderState {
    pub fn is_valid(self) -> bool {
        self.terrain_color.iter().all(|value| value.is_finite())
            && self.terrain_contrast.is_finite()
            && self.terrain_contrast >= 0.0
            && self.fog_start.is_finite()
            && self.fog_end.is_finite()
            && self.fog_end > self.fog_start
            && (self.fog_end - self.fog_start).is_finite()
            && self.fog_max_intensity.is_finite()
            && (0.0..=1.0).contains(&self.fog_max_intensity)
            && self.fog_color.iter().all(|value| value.is_finite())
    }

    pub fn fog_factor(self, distance: f32) -> Option<f32> {
        if !self.is_valid() || !distance.is_finite() || distance < 0.0 {
            return None;
        }
        if !self.fog_enabled {
            return Some(1.0);
        }

        let fade = ((self.fog_end - distance) / (self.fog_end - self.fog_start)).clamp(0.0, 1.0);
        Some(fade.max(1.0 - self.fog_max_intensity))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerrainTextureLocation {
    SectorBank { entry_index: usize },
    GroundBank { entry_index: usize },
}

#[derive(Debug)]
pub struct SectorTerrainTexture {
    pub location: TerrainTextureLocation,
    pub bitmap_hash: u64,
    pub width: u16,
    pub height: u16,
    pub mip_count: u8,
    pub compression: BlockCompression,
    pub srgb: bool,
    pub rgba: Arc<[u8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainLayerRole {
    GroundColor,
    ShadowAo,
    WrappedDetail0,
    GroundType,
    WrappedDetail1,
    Other,
}

impl TerrainLayerRole {
    pub const fn label(self) -> &'static str {
        match self {
            Self::GroundColor => "ground colour",
            Self::ShadowAo => "shadow / AO",
            Self::WrappedDetail0 => "wrapped detail 0",
            Self::GroundType => "ground type",
            Self::WrappedDetail1 => "wrapped detail 1",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainLayerTextureBinding {
    pub texture_type_hash: u64,
    pub bitmap_hash: u64,
    pub location: Option<TerrainTextureLocation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainLayerBinding {
    pub layer_index: usize,
    pub role: TerrainLayerRole,
    pub blend_mode_test: u32,
    pub uv_map_index: u32,
    pub alpha_value: u8,
    pub textures: Vec<TerrainLayerTextureBinding>,
}

#[derive(Debug)]
pub struct SectorTerrain {
    pub bank_entry_count: usize,
    pub render_counts: [usize; 4],
    pub terrain_custom_flags: [u8; 8],
    pub object_hash: u64,
    pub bounding_sphere: [f32; 4],
    pub grid_width: usize,
    pub grid_height: usize,
    pub quad_size: f32,
    pub world_width: f32,
    pub world_depth: f32,
    pub min_height: f32,
    pub max_height: f32,
    pub heights: Vec<f32>,
    pub layers: Vec<TerrainLayerBinding>,
    pub textures: Vec<SectorTerrainTexture>,
}

impl SectorTerrain {
    pub fn parse_bank(bytes: &[u8]) -> Result<Self, SectorTerrainError> {
        Self::parse_bank_internal(bytes, None)
    }

    pub fn parse_bank_with_ground_bank(
        bytes: &[u8],
        ground_bank_bytes: &[u8],
    ) -> Result<Self, SectorTerrainError> {
        Self::parse_bank_internal(bytes, Some(ground_bank_bytes))
    }

    fn parse_bank_internal(
        bytes: &[u8],
        ground_bank_bytes: Option<&[u8]>,
    ) -> Result<Self, SectorTerrainError> {
        let bank = Bnk::parse(bytes).map_err(SectorTerrainError::Bank)?;
        let scene_entry = require_single_render_entry(&bank, SUBTYPE_3DD)?;
        let geometry_entry = require_single_render_entry(&bank, SUBTYPE_3DG)?;
        let material_entry = require_single_render_entry(&bank, SUBTYPE_2DM)?;

        let scene = Scene3Dd::parse(scene_entry.payload()).map_err(SectorTerrainError::Scene)?;
        let heightmap = match scene.heightmaps() {
            [heightmap] => heightmap,
            heightmaps => {
                return Err(SectorTerrainError::UnexpectedHeightmapCount(
                    heightmaps.len(),
                ));
            }
        };

        let geometry =
            Geometry3Dg::parse(geometry_entry.payload()).map_err(SectorTerrainError::Geometry)?;
        let height_geometry = geometry.heightmap_for_hash(heightmap.hashcode).ok_or(
            SectorTerrainError::MissingGeometryForHeightmap(heightmap.hashcode),
        )?;

        let grid_width = heightmap
            .grid_width()
            .ok_or(SectorTerrainError::GridDimensionOverflow)?;
        let grid_height = heightmap
            .grid_height()
            .ok_or(SectorTerrainError::GridDimensionOverflow)?;
        let expected_vertices = grid_width
            .checked_mul(grid_height)
            .ok_or(SectorTerrainError::GridDimensionOverflow)?;
        if usize::try_from(height_geometry.num_vertices).ok() != Some(expected_vertices) {
            return Err(SectorTerrainError::VertexCountMismatch {
                scene_vertices: expected_vertices,
                geometry_vertices: height_geometry.num_vertices,
            });
        }

        let heights: Vec<f32> = height_geometry.heights().collect();
        let (min_height, max_height) =
            min_max(&heights).ok_or_else(|| if heights.is_empty() { SectorTerrainError::EmptyHeightmap } else { SectorTerrainError::NonFiniteHeightmap })?;
        let material =
            Material2Dm::parse(material_entry.payload()).map_err(SectorTerrainError::Material)?;
        let mut textures = Vec::new();
        for entry in bank.entries_of_type(BnkEntryType {
            group: GROUP_RENDER,
            subtype: SUBTYPE_2DB,
        }) {
            let location = TerrainTextureLocation::SectorBank {
                entry_index: entry.index,
            };
            let texture = Texture2Db::parse(entry.payload())
                .map_err(|source| SectorTerrainError::Texture { location, source })?;
            let rgba = texture
                .decode_base_rgba8()
                .map_err(|source| SectorTerrainError::Texture { location, source })?;
            textures.push(SectorTerrainTexture {
                location: TerrainTextureLocation::SectorBank {
                    entry_index: entry.index,
                },
                bitmap_hash: texture.bitmap_hash,
                width: texture.width,
                height: texture.height,
                mip_count: texture.mip_count,
                compression: texture.compression,
                srgb: texture.is_srgb(),
                rgba: rgba.into(),
            });
        }

        if let Some(ground_bank_bytes) = ground_bank_bytes {
            let ground_bank =
                Bnk::parse(ground_bank_bytes).map_err(SectorTerrainError::GroundBank)?;
            for entry in ground_bank.entries_of_type(BnkEntryType {
                group: 13,
                subtype: SUBTYPE_2DB,
            }) {
                let payload = entry.payload();
                if payload.len() < 40 {
                    continue;
                }
                let bitmap_hash = u64::from_le_bytes(payload[32..40].try_into().unwrap());
                let referenced = material
                    .layers()
                    .iter()
                    .flat_map(|layer| &layer.textures)
                    .any(|texture| texture.bitmap_hash == bitmap_hash);
                if !referenced
                    || textures
                        .iter()
                        .any(|texture| texture.bitmap_hash == bitmap_hash)
                {
                    continue;
                }

                let texture =
                    Texture2Db::parse(payload).map_err(|source| SectorTerrainError::Texture {
                        location: TerrainTextureLocation::GroundBank {
                            entry_index: entry.index,
                        },
                        source,
                    })?;
                let rgba =
                    texture
                        .decode_base_rgba8()
                        .map_err(|source| SectorTerrainError::Texture {
                            location: TerrainTextureLocation::GroundBank {
                                entry_index: entry.index,
                            },
                            source,
                        })?;
                textures.push(SectorTerrainTexture {
                    location: TerrainTextureLocation::GroundBank {
                        entry_index: entry.index,
                    },
                    bitmap_hash: texture.bitmap_hash,
                    width: texture.width,
                    height: texture.height,
                    mip_count: texture.mip_count,
                    compression: texture.compression,
                    srgb: texture.is_srgb(),
                    rgba: rgba.into(),
                });
            }
        }

        let layers = bind_material_layers(material.layers(), &textures);
        if ground_bank_bytes.is_some() {
            for layer in &layers {
                for texture in &layer.textures {
                    if texture.location.is_none() {
                        return Err(SectorTerrainError::UnresolvedGroundTexture {
                            layer_index: layer.layer_index,
                            bitmap_hash: texture.bitmap_hash,
                        });
                    }
                }
            }
        }
        let mut render_counts = [0usize; 4];
        for entry in bank.entries() {
            if entry.kind.group == GROUP_RENDER && entry.kind.subtype < 4 {
                render_counts[entry.kind.subtype as usize] += 1;
            }
        }

        Ok(Self {
            bank_entry_count: bank.entries().len(),
            render_counts,
            terrain_custom_flags: material.custom_flags,
            object_hash: heightmap.hashcode,
            bounding_sphere: heightmap.bounding_sphere,
            grid_width,
            grid_height,
            quad_size: heightmap.tile_size,
            world_width: heightmap.world_width(),
            world_depth: heightmap.world_depth(),
            min_height,
            max_height,
            heights,
            layers,
            textures,
        })
    }

    pub fn height(&self, x: usize, z: usize) -> Option<f32> {
        if x >= self.grid_width || z >= self.grid_height {
            return None;
        }
        self.heights.get(z.checked_mul(self.grid_width)?.checked_add(x)?).copied().filter(|v| v.is_finite())
    }

    pub fn sample_height_uv(&self, u: f32, v: f32) -> Option<f32> {
        if self.grid_width < 2 || self.grid_height < 2 || !u.is_finite() || !v.is_finite() {
            return None;
        }
        let x = u.clamp(0.0, 1.0) * (self.grid_width - 1) as f32;
        let z = v.clamp(0.0, 1.0) * (self.grid_height - 1) as f32;
        let x0 = x.floor() as usize;
        let z0 = z.floor() as usize;
        let x1 = x0.saturating_add(1).min(self.grid_width - 1);
        let z1 = z0.saturating_add(1).min(self.grid_height - 1);
        let tx = x - x0 as f32;
        let tz = z - z0 as f32;
        let h00 = self.height(x0, z0)?;
        let h10 = self.height(x1, z0)?;
        let h01 = self.height(x0, z1)?;
        let h11 = self.height(x1, z1)?;
        let top = h00 + (h10 - h00) * tx;
        let bottom = h01 + (h11 - h01) * tx;
        let height = top + (bottom - top) * tz;
        height.is_finite().then_some(height)
    }

    pub fn sample_grass_type(&self, u: f32, v: f32) -> Option<u8> {
        let ground_type = sample_texture_rgba_clamp(self.ground_type_texture()?, u, v)?;
        (ground_type[1] > 0x95).then_some(ground_type[2])
    }

    pub fn texture_for_role(&self, role: TerrainLayerRole) -> Option<&SectorTerrainTexture> {
        let location = self
            .layers
            .iter()
            .find(|layer| layer.role == role)?
            .textures
            .first()?
            .location?;
        self.textures
            .iter()
            .find(|texture| texture.location == location)
    }

    pub fn ground_color_texture(&self) -> Option<&SectorTerrainTexture> {
        self.texture_for_role(TerrainLayerRole::GroundColor)
    }

    pub fn shadow_texture(&self) -> Option<&SectorTerrainTexture> {
        self.texture_for_role(TerrainLayerRole::ShadowAo)
    }

    pub fn ground_type_texture(&self) -> Option<&SectorTerrainTexture> {
        self.texture_for_role(TerrainLayerRole::GroundType)
    }

    pub fn wrapped_detail_0_texture(&self) -> Option<&SectorTerrainTexture> {
        self.texture_for_role(TerrainLayerRole::WrappedDetail0)
    }

    pub fn wrapped_detail_1_texture(&self) -> Option<&SectorTerrainTexture> {
        self.texture_for_role(TerrainLayerRole::WrappedDetail1)
    }

    /// Samples the same colour × shade composition used by TDU's
    /// computeGroundColor path. The sector colour map is sampled in X/Z
    /// normalized coordinates and the red channel of the shadow/AO map
    /// modulates all three colour channels.
    pub fn sample_ground_color(&self, u: f32, v: f32) -> Option<[u8; 4]> {
        let color = sample_texture_rgba_clamp(self.ground_color_texture()?, u, v)?;
        let shade = self
            .shadow_texture()
            .and_then(|texture| sample_texture_rgba_clamp(texture, u, v))
            .unwrap_or([255, 255, 255, 255]);
        let shade = u16::from(shade[0]);

        Some([
            (u16::from(color[0]) * shade / 255) as u8,
            (u16::from(color[1]) * shade / 255) as u8,
            (u16::from(color[2]) * shade / 255) as u8,
            255,
        ])
    }

    /// Reconstructs the view-independent core of the retail five-layer
    /// terrain pixel shader. Layer 0 is the clamped base colour, layer 1
    /// supplies the red-channel shade, layer 3 red blends the two wrapped
    /// detail maps from layers 2 and 4, and those details repeat 96 times
    /// across a sector. Dynamic gColorContrast, distance shade lift and fog
    /// are intentionally not applied here because they are frame/view state.
    pub fn sample_material_color(&self, u: f32, v: f32) -> Option<[u8; 4]> {
        let color = sample_texture_rgba_clamp(self.ground_color_texture()?, u, v)?;
        let shade = self
            .shadow_texture()
            .and_then(|texture| sample_texture_rgba_clamp(texture, u, v))
            .unwrap_or([255, 255, 255, 255]);
        let ground_type = sample_texture_rgba_clamp(self.ground_type_texture()?, u, v)?;
        let detail_u = u * TERRAIN_DETAIL_UV_SCALE;
        let detail_v = v * TERRAIN_DETAIL_UV_SCALE;
        let detail_0 =
            sample_texture_rgba_wrap(self.wrapped_detail_0_texture()?, detail_u, detail_v)?;
        let detail_1 =
            sample_texture_rgba_wrap(self.wrapped_detail_1_texture()?, detail_u, detail_v)?;
        let detail = lerp_rgba(detail_0, detail_1, ground_type[0]);

        let shade = u32::from(shade[0]);
        Some([
            (u32::from(color[0]) * shade * u32::from(detail[0]) / (255 * 255)) as u8,
            (u32::from(color[1]) * shade * u32::from(detail[1]) / (255 * 255)) as u8,
            (u32::from(color[2]) * shade * u32::from(detail[2]) / (255 * 255)) as u8,
            (u32::from(color[3]) * u32::from(detail[3]) / 255) as u8,
        ])
    }

    pub fn sample_retail_material_color(
        &self,
        u: f32,
        v: f32,
        distance: f32,
        state: TerrainShaderState,
    ) -> Option<[u8; 4]> {
        if !state.is_valid() || !distance.is_finite() || distance < 0.0 {
            return None;
        }

        let color = sample_texture_rgba_clamp(self.ground_color_texture()?, u, v)?;
        let shade = self
            .shadow_texture()
            .and_then(|texture| sample_texture_rgba_clamp(texture, u, v))
            .unwrap_or([255, 255, 255, 255]);
        let ground_type = sample_texture_rgba_clamp(self.ground_type_texture()?, u, v)?;
        let detail_u = u * TERRAIN_DETAIL_UV_SCALE;
        let detail_v = v * TERRAIN_DETAIL_UV_SCALE;
        let detail_0 =
            sample_texture_rgba_wrap(self.wrapped_detail_0_texture()?, detail_u, detail_v)?;
        let detail_1 =
            sample_texture_rgba_wrap(self.wrapped_detail_1_texture()?, detail_u, detail_v)?;
        let detail = lerp_rgba(detail_0, detail_1, ground_type[0]);

        let near_lift =
            state.terrain_contrast * (1.0 - distance / TERRAIN_NEAR_SHADE_DISTANCE).max(0.0);
        let shade_factor = (f32::from(shade[0]) / 255.0 + near_lift).min(1.0);
        let fog_factor = state.fog_factor(distance)?;

        let mut output = [0u8; 4];
        for channel in 0..3 {
            let base = f32::from(color[channel]) / 255.0;
            let detail = f32::from(detail[channel]) / 255.0;
            let lit = base * shade_factor * state.terrain_color[channel] * detail;
            let fogged = state.fog_color[channel] + fog_factor * (lit - state.fog_color[channel]);
            output[channel] = float_channel_to_u8(fogged);
        }
        output[3] = ((u32::from(color[3]) * u32::from(detail[3])) / 255) as u8;
        Some(output)
    }
}

#[derive(Debug)]
pub enum SectorTerrainError {
    Bank(BnkError),
    GroundBank(BnkError),
    MissingRenderEntry {
        subtype: u16,
    },
    DuplicateRenderEntry {
        subtype: u16,
        count: usize,
    },
    Scene(Scene3DdError),
    Geometry(Geometry3DgError),
    Material(Material2DmError),
    Texture {
        location: TerrainTextureLocation,
        source: Texture2DbError,
    },
    UnresolvedGroundTexture {
        layer_index: usize,
        bitmap_hash: u64,
    },
    UnexpectedHeightmapCount(usize),
    MissingGeometryForHeightmap(u64),
    GridDimensionOverflow,
    VertexCountMismatch {
        scene_vertices: usize,
        geometry_vertices: u32,
    },
    EmptyHeightmap,
    NonFiniteHeightmap,
}

impl fmt::Display for SectorTerrainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bank(error) => write!(f, "sector BNK: {error}"),
            Self::GroundBank(error) => write!(f, "ground texture BNK: {error}"),
            Self::MissingRenderEntry { subtype } => {
                write!(f, "sector BNK has no group-4 subtype-{subtype} entry")
            }
            Self::DuplicateRenderEntry { subtype, count } => write!(
                f,
                "sector BNK has {count} group-4 subtype-{subtype} entries; expected one"
            ),
            Self::Scene(error) => write!(f, "sector 3DD: {error}"),
            Self::Geometry(error) => write!(f, "sector 3DG: {error}"),
            Self::Material(error) => write!(f, "sector 2DM: {error}"),
            Self::Texture { location, source } => {
                write!(f, "terrain texture {location:?}: {source}")
            }
            Self::UnresolvedGroundTexture {
                layer_index,
                bitmap_hash,
            } => write!(
                f,
                "terrain layer {layer_index} texture 0x{bitmap_hash:016x} is unresolved after ground-bank binding"
            ),
            Self::UnexpectedHeightmapCount(count) => {
                write!(f, "sector 3DD exposes {count} heightmaps; expected one")
            }
            Self::MissingGeometryForHeightmap(hashcode) => write!(
                f,
                "sector 3DG has no heightmap geometry for 3DD hash 0x{hashcode:016x}"
            ),
            Self::GridDimensionOverflow => f.write_str("sector heightmap grid dimensions overflow"),
            Self::VertexCountMismatch {
                scene_vertices,
                geometry_vertices,
            } => write!(
                f,
                "sector heightmap grid needs {scene_vertices} vertices, but 3DG declares {geometry_vertices}"
            ),
            Self::NonFiniteHeightmap => f.write_str("terrain heightmap contains non-finite samples"),
            Self::EmptyHeightmap => f.write_str("sector heightmap contains no vertices"),
        }
    }
}

impl Error for SectorTerrainError {}

fn require_single_render_entry<'a>(
    bank: &'a Bnk<'a>,
    subtype: u16,
) -> Result<&'a BnkEntry<'a>, SectorTerrainError> {
    let mut entries = bank.entries_of_type(BnkEntryType {
        group: GROUP_RENDER,
        subtype,
    });
    let Some(first) = entries.next() else {
        return Err(SectorTerrainError::MissingRenderEntry { subtype });
    };
    let count = 1 + entries.count();
    if count != 1 {
        return Err(SectorTerrainError::DuplicateRenderEntry { subtype, count });
    }
    Ok(first)
}

fn bind_material_layers(
    material_layers: &[TerrainMaterialLayer],
    textures: &[SectorTerrainTexture],
) -> Vec<TerrainLayerBinding> {
    let layer_count = material_layers.len();
    material_layers
        .iter()
        .enumerate()
        .map(|(layer_index, layer)| TerrainLayerBinding {
            layer_index,
            role: terrain_layer_role(layer_index, layer_count),
            blend_mode_test: layer.blend_mode_test,
            uv_map_index: layer.uv_map_index,
            alpha_value: layer.alpha_value,
            textures: layer
                .textures
                .iter()
                .map(|texture| TerrainLayerTextureBinding {
                    texture_type_hash: texture.texture_type_hash,
                    bitmap_hash: texture.bitmap_hash,
                    location: textures
                        .iter()
                        .find(|candidate| candidate.bitmap_hash == texture.bitmap_hash)
                        .map(|candidate| candidate.location),
                })
                .collect(),
        })
        .collect()
}

fn terrain_layer_role(layer_index: usize, layer_count: usize) -> TerrainLayerRole {
    if layer_count >= 5 {
        match layer_index {
            0 => TerrainLayerRole::GroundColor,
            1 => TerrainLayerRole::ShadowAo,
            2 => TerrainLayerRole::WrappedDetail0,
            3 => TerrainLayerRole::GroundType,
            4 => TerrainLayerRole::WrappedDetail1,
            _ => TerrainLayerRole::Other,
        }
    } else if layer_index == 0 {
        TerrainLayerRole::GroundColor
    } else {
        TerrainLayerRole::Other
    }
}

fn float_channel_to_u8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn sample_texture_rgba_clamp(texture: &SectorTerrainTexture, u: f32, v: f32) -> Option<[u8; 4]> {
    if !u.is_finite() || !v.is_finite() || !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }

    let width = usize::from(texture.width);
    let height = usize::from(texture.height);
    if width == 0 || height == 0 {
        return None;
    }

    let x = ((width as f32 * u) as usize).min(width - 1);
    let y = ((height as f32 * v) as usize).min(height - 1);
    sample_texture_texel(texture, x, y)
}

fn sample_texture_rgba_wrap(texture: &SectorTerrainTexture, u: f32, v: f32) -> Option<[u8; 4]> {
    if !u.is_finite() || !v.is_finite() {
        return None;
    }

    let width = usize::from(texture.width);
    let height = usize::from(texture.height);
    if width == 0 || height == 0 {
        return None;
    }

    let u = u.rem_euclid(1.0);
    let v = v.rem_euclid(1.0);
    let x = ((width as f32 * u) as usize).min(width - 1);
    let y = ((height as f32 * v) as usize).min(height - 1);
    sample_texture_texel(texture, x, y)
}

fn sample_texture_texel(texture: &SectorTerrainTexture, x: usize, y: usize) -> Option<[u8; 4]> {
    let width = usize::from(texture.width);
    let offset = y.checked_mul(width)?.checked_add(x)?.checked_mul(4)?;
    let rgba = texture.rgba.get(offset..offset.checked_add(4)?)?;
    Some(rgba.try_into().unwrap())
}

fn lerp_rgba(from: [u8; 4], to: [u8; 4], weight: u8) -> [u8; 4] {
    let weight = u32::from(weight);
    let inverse = 255 - weight;
    std::array::from_fn(|index| {
        ((u32::from(from[index]) * inverse + u32::from(to[index]) * weight + 127) / 255) as u8
    })
}

fn min_max(values: &[f32]) -> Option<(f32, f32)> {
    if values.iter().any(|value| !value.is_finite()) { return None; }
    let mut values = values.iter().copied();
    let first = values.next()?;
    Some(values.fold((first, first), |(min, max), value| {
        (min.min(value), max.max(value))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tdu_formats::material_2dm::MaterialTextureRef;

    #[test]
    fn min_max_and_height_lookup_use_row_major_grid() {
        assert_eq!(min_max(&[4.0, -2.0, 8.0]), Some((-2.0, 8.0)));

        let terrain = SectorTerrain {
            bank_entry_count: 0,
            render_counts: [0; 4],
            terrain_custom_flags: [0; 8],
            object_hash: 0,
            bounding_sphere: [0.0; 4],
            grid_width: 3,
            grid_height: 2,
            quad_size: 1.0,
            world_width: 2.0,
            world_depth: 1.0,
            min_height: 0.0,
            max_height: 5.0,
            heights: vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
            layers: Vec::new(),
            textures: Vec::new(),
        };
        assert_eq!(terrain.height(2, 1), Some(5.0));
        assert_eq!(terrain.height(3, 1), None);
        assert_eq!(terrain.sample_height_uv(0.5, 0.5), Some(2.5));
    }

    #[test]
    fn grass_type_uses_retail_green_gate_and_blue_variant_byte() {
        let type_entry = 7;
        let terrain = SectorTerrain {
            bank_entry_count: 0,
            render_counts: [0; 4],
            terrain_custom_flags: [0; 8],
            object_hash: 0,
            bounding_sphere: [0.0; 4],
            grid_width: 2,
            grid_height: 2,
            quad_size: 1.0,
            world_width: 1.0,
            world_depth: 1.0,
            min_height: 0.0,
            max_height: 0.0,
            heights: vec![0.0; 4],
            layers: vec![TerrainLayerBinding {
                layer_index: 3,
                role: TerrainLayerRole::GroundType,
                blend_mode_test: 0,
                uv_map_index: 0,
                alpha_value: 0,
                textures: vec![TerrainLayerTextureBinding {
                    texture_type_hash: 0,
                    bitmap_hash: 12,
                    location: Some(TerrainTextureLocation::SectorBank {
                        entry_index: type_entry,
                    }),
                }],
            }],
            textures: vec![SectorTerrainTexture {
                location: TerrainTextureLocation::SectorBank {
                    entry_index: type_entry,
                },
                bitmap_hash: 12,
                width: 2,
                height: 1,
                mip_count: 1,
                compression: BlockCompression::Bc1,
                srgb: false,
                rgba: vec![0, 0x96, 0x72, 255, 0, 0x95, 0xff, 255].into(),
            }],
        };

        assert_eq!(terrain.sample_grass_type(0.0, 0.0), Some(0x72));
        assert_eq!(terrain.sample_grass_type(0.75, 0.0), None);
    }

    #[test]
    fn sector_layer_roles_match_confirmed_terrain_contract() {
        assert_eq!(terrain_layer_role(0, 5), TerrainLayerRole::GroundColor);
        assert_eq!(terrain_layer_role(1, 5), TerrainLayerRole::ShadowAo);
        assert_eq!(terrain_layer_role(2, 5), TerrainLayerRole::WrappedDetail0);
        assert_eq!(terrain_layer_role(3, 5), TerrainLayerRole::GroundType);
        assert_eq!(terrain_layer_role(4, 5), TerrainLayerRole::WrappedDetail1);
        assert_eq!(terrain_layer_role(5, 6), TerrainLayerRole::Other);
        assert_eq!(terrain_layer_role(0, 2), TerrainLayerRole::GroundColor);
        assert_eq!(terrain_layer_role(1, 2), TerrainLayerRole::Other);
    }

    #[test]
    fn ground_color_sampling_multiplies_colour_by_shadow_red() {
        let color_entry = 2;
        let shadow_entry = 3;
        let terrain = SectorTerrain {
            bank_entry_count: 0,
            render_counts: [0; 4],
            terrain_custom_flags: [0; 8],
            object_hash: 0,
            bounding_sphere: [0.0; 4],
            grid_width: 1,
            grid_height: 1,
            quad_size: 1.0,
            world_width: 0.0,
            world_depth: 0.0,
            min_height: 0.0,
            max_height: 0.0,
            heights: vec![0.0],
            layers: vec![
                TerrainLayerBinding {
                    layer_index: 0,
                    role: TerrainLayerRole::GroundColor,
                    blend_mode_test: 0,
                    uv_map_index: 0,
                    alpha_value: 0,
                    textures: vec![TerrainLayerTextureBinding {
                        texture_type_hash: 0,
                        bitmap_hash: 10,
                        location: Some(TerrainTextureLocation::SectorBank {
                            entry_index: color_entry,
                        }),
                    }],
                },
                TerrainLayerBinding {
                    layer_index: 1,
                    role: TerrainLayerRole::ShadowAo,
                    blend_mode_test: 0,
                    uv_map_index: 0,
                    alpha_value: 0,
                    textures: vec![TerrainLayerTextureBinding {
                        texture_type_hash: 0,
                        bitmap_hash: 11,
                        location: Some(TerrainTextureLocation::SectorBank {
                            entry_index: shadow_entry,
                        }),
                    }],
                },
            ],
            textures: vec![
                SectorTerrainTexture {
                    location: TerrainTextureLocation::SectorBank {
                        entry_index: color_entry,
                    },
                    bitmap_hash: 10,
                    width: 1,
                    height: 1,
                    mip_count: 1,
                    compression: BlockCompression::Bc1,
                    srgb: false,
                    rgba: vec![100, 200, 50, 77].into(),
                },
                SectorTerrainTexture {
                    location: TerrainTextureLocation::SectorBank {
                        entry_index: shadow_entry,
                    },
                    bitmap_hash: 11,
                    width: 1,
                    height: 1,
                    mip_count: 1,
                    compression: BlockCompression::Bc1,
                    srgb: false,
                    rgba: vec![128, 1, 250, 255].into(),
                },
            ],
        };

        assert_eq!(
            terrain.sample_ground_color(0.5, 0.5),
            Some([50, 100, 25, 255])
        );
        assert_eq!(terrain.sample_ground_color(-0.1, 0.5), None);
        assert_eq!(terrain.sample_ground_color(0.5, 1.1), None);
    }

    #[test]
    fn material_color_matches_recovered_five_layer_shader_core() {
        fn binding(
            layer_index: usize,
            role: TerrainLayerRole,
            hash: u64,
            location: TerrainTextureLocation,
        ) -> TerrainLayerBinding {
            TerrainLayerBinding {
                layer_index,
                role,
                blend_mode_test: 0,
                uv_map_index: 0,
                alpha_value: 0,
                textures: vec![TerrainLayerTextureBinding {
                    texture_type_hash: 0,
                    bitmap_hash: hash,
                    location: Some(location),
                }],
            }
        }

        fn texture(
            location: TerrainTextureLocation,
            hash: u64,
            rgba: [u8; 4],
        ) -> SectorTerrainTexture {
            SectorTerrainTexture {
                location,
                bitmap_hash: hash,
                width: 1,
                height: 1,
                mip_count: 1,
                compression: BlockCompression::Bc1,
                srgb: false,
                rgba: rgba.to_vec().into(),
            }
        }

        let locations = [
            TerrainTextureLocation::SectorBank { entry_index: 0 },
            TerrainTextureLocation::SectorBank { entry_index: 1 },
            TerrainTextureLocation::GroundBank { entry_index: 5 },
            TerrainTextureLocation::SectorBank { entry_index: 3 },
            TerrainTextureLocation::GroundBank { entry_index: 6 },
        ];
        let roles = [
            TerrainLayerRole::GroundColor,
            TerrainLayerRole::ShadowAo,
            TerrainLayerRole::WrappedDetail0,
            TerrainLayerRole::GroundType,
            TerrainLayerRole::WrappedDetail1,
        ];

        let terrain = SectorTerrain {
            bank_entry_count: 0,
            render_counts: [0; 4],
            terrain_custom_flags: [0; 8],
            object_hash: 0,
            bounding_sphere: [0.0; 4],
            grid_width: 1,
            grid_height: 1,
            quad_size: 1.0,
            world_width: 0.0,
            world_depth: 0.0,
            min_height: 0.0,
            max_height: 0.0,
            heights: vec![0.0],
            layers: roles
                .into_iter()
                .enumerate()
                .map(|(index, role)| binding(index, role, index as u64 + 10, locations[index]))
                .collect(),
            textures: vec![
                texture(locations[0], 10, [100, 200, 50, 128]),
                texture(locations[1], 11, [128, 0, 0, 255]),
                texture(locations[2], 12, [200, 200, 200, 255]),
                texture(locations[3], 13, [255, 0, 0, 255]),
                texture(locations[4], 14, [128, 64, 255, 128]),
            ],
        };

        assert_eq!(
            terrain.sample_material_color(0.25, 0.75),
            Some([25, 25, 25, 64])
        );

        let no_fog = TerrainShaderState {
            terrain_color: [1.0, 1.0, 1.0],
            terrain_contrast: 1.0,
            fog_enabled: false,
            fog_start: 0.0,
            fog_end: 1_000.0,
            fog_max_intensity: 1.0,
            fog_color: [1.0, 0.0, 0.0],
        };
        assert_eq!(
            terrain.sample_retail_material_color(0.25, 0.75, 0.0, no_fog),
            Some([50, 50, 50, 64])
        );
        assert_eq!(
            terrain.sample_retail_material_color(0.25, 0.75, 768.0, no_fog),
            Some([25, 25, 25, 64])
        );

        let full_fog = TerrainShaderState {
            fog_enabled: true,
            fog_start: 0.0,
            fog_end: 100.0,
            fog_max_intensity: 1.0,
            ..no_fog
        };
        assert_eq!(
            terrain.sample_retail_material_color(0.25, 0.75, 200.0, full_fog),
            Some([255, 0, 0, 64])
        );
    }

    #[test]
    fn retail_fog_factor_matches_recovered_vertex_shader_floor() {
        let state = TerrainShaderState {
            terrain_color: [1.0; 3],
            terrain_contrast: 0.0,
            fog_enabled: true,
            fog_start: 100.0,
            fog_end: 500.0,
            fog_max_intensity: 0.5,
            fog_color: [0.0; 3],
        };

        assert_eq!(state.fog_factor(100.0), Some(1.0));
        assert_eq!(state.fog_factor(300.0), Some(0.5));
        assert_eq!(state.fog_factor(500.0), Some(0.5));
        assert_eq!(state.fog_factor(5_000.0), Some(0.5));

        let disabled = TerrainShaderState {
            fog_enabled: false,
            ..state
        };
        assert_eq!(disabled.fog_factor(5_000.0), Some(1.0));

        let invalid = TerrainShaderState {
            fog_end: 100.0,
            ..state
        };
        assert_eq!(invalid.fog_factor(100.0), None);
    }

    #[test]
    fn material_binding_distinguishes_local_and_external_textures() {
        let local_hash = 0x1122_3344_5566_7788;
        let external_hash = 0x0031_305f_4252_4548;
        let material_layers = vec![
            TerrainMaterialLayer {
                section_offset: 0x20,
                blend_mode_test: 0,
                flags: 0,
                flags2: 0,
                uv_map_index: 0,
                alpha_value: 0,
                textures: vec![MaterialTextureRef {
                    texture_type_hash: 0,
                    bitmap_hash: local_hash,
                    min_mag_filter: 0,
                    mip_filter: 0,
                    sampler_address: [2, 2, 1],
                }],
            },
            TerrainMaterialLayer {
                section_offset: 0x140,
                blend_mode_test: 0,
                flags: 0,
                flags2: 0,
                uv_map_index: 0,
                alpha_value: 0,
                textures: vec![MaterialTextureRef {
                    texture_type_hash: 0,
                    bitmap_hash: external_hash,
                    min_mag_filter: 0,
                    mip_filter: 0,
                    sampler_address: [2, 2, 1],
                }],
            },
        ];
        let textures = vec![SectorTerrainTexture {
            location: TerrainTextureLocation::SectorBank { entry_index: 4 },
            bitmap_hash: local_hash,
            width: 4,
            height: 4,
            mip_count: 1,
            compression: BlockCompression::Bc1,
            srgb: false,
            rgba: Vec::new().into(),
        }];

        let bindings = bind_material_layers(&material_layers, &textures);
        assert_eq!(bindings[0].role, TerrainLayerRole::GroundColor);
        assert_eq!(bindings[1].role, TerrainLayerRole::Other);
        assert_eq!(
            bindings[0].textures[0].location,
            Some(TerrainTextureLocation::SectorBank { entry_index: 4 })
        );
        assert_eq!(bindings[1].textures[0].location, None);
    }
}
