use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use tdu_formats::bnk::{Bnk, BnkEntryType, BnkError};
use tdu_formats::geometry_3dg::{
    Geometry3Dg, Geometry3DgError, NativeDrawRange, TriangleMesh, TrianglePrimitive,
};
use tdu_formats::material_2dm::{
    ObjectMaterial2DmError, ObjectMaterialBank2Dm, ROAD_DETAIL_TEXTURE_TYPE, ROAD_PARAMETER_HASH,
    SHADOW_TEXTURE_TYPE,
};
use tdu_formats::pmi::{PmiError, PmiFile};
use tdu_formats::road_patch::{RoadPatchError, RoadPatchFile};
use tdu_formats::road_sr20::{RoadSr20, RoadSr20Error, RoadSr20Record};
use tdu_formats::scene_3dd::{Scene3Dd, Scene3DdError};
use tdu_formats::texture_2db::{Texture2Db, Texture2DbError};

use crate::world::HawaiiSectorCell;

const GROUP_WORLD: u16 = 5;
const GROUP_COMMON_WORLD: u16 = 14;
const GROUP_ROAD_PATCH: u16 = 20;
const SUBTYPE_RENDER_3DD: u16 = 0;
const SUBTYPE_RENDER_3DG: u16 = 1;
const SUBTYPE_RENDER_2DM: u16 = 2;
const SUBTYPE_TEXTURE_2DB: u16 = 3;
const SUBTYPE_ROAD_SR20: u16 = 5;
const SUBTYPE_ROAD_PATCH: u16 = 0x19;
const SUBTYPE_IMPOSTOR_PMI: u16 = 0x0a;
const SUBTYPE_DYNAMIC_PMI: u16 = 0x0d;
const SUBTYPE_STATIC_PMI: u16 = 0x0e;
const ROAD_LONG_STEPS: usize = 10;
const ROAD_PATCH_UVS: [[f32; 4]; 11] = [
    [0.0, 0.0, 0.49902, 0.99805],
    [0.5, 0.0, 0.74902, 0.49805],
    [0.5, 0.5, 0.74902, 0.99805],
    [0.75, 0.0, 0.87402, 0.24805],
    [0.75, 0.25, 0.87402, 0.49805],
    [0.75, 0.5, 0.87402, 0.74805],
    [0.75, 0.75, 0.87402, 0.99805],
    [0.875, 0.0, 0.99902, 0.24805],
    [0.875, 0.25, 0.99902, 0.49805],
    [0.875, 0.5, 0.99902, 0.74805],
    [0.875, 0.75, 0.99902, 0.99805],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldPlacementClass {
    StaticProp,
    Impostor,
    DynamicProp,
}

impl WorldPlacementClass {
    pub const fn label(self) -> &'static str {
        match self {
            Self::StaticProp => "static prop",
            Self::Impostor => "impostor / vegetation",
            Self::DynamicProp => "dynamic prop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldObjectPlacement {
    pub class: WorldPlacementClass,
    pub template_hash: u64,
    pub pmi_kind: u8,
    pub position: [f32; 3],
    pub scale: [f32; 3],
    pub rotation_radians: [f32; 3],
    pub tile_index: u16,
}

impl WorldObjectPlacement {
    pub fn is_retail_render_candidate(self) -> bool {
        self.class == WorldPlacementClass::StaticProp || !matches!(self.pmi_kind, 0 | 2)
    }

    pub fn transform_point(self, local: [f32; 3]) -> [f32; 3] {
        let [mut x, mut y, mut z] = [
            local[0] * self.scale[0],
            local[1] * self.scale[1],
            local[2] * self.scale[2],
        ];

        let (sin_x, cos_x) = self.rotation_radians[0].sin_cos();
        (y, z) = (y * cos_x - z * sin_x, y * sin_x + z * cos_x);

        let (sin_z, cos_z) = self.rotation_radians[2].sin_cos();
        (x, y) = (x * cos_z - y * sin_z, x * sin_z + y * cos_z);

        let (sin_y, cos_y) = self.rotation_radians[1].sin_cos();
        (x, z) = (x * cos_y + z * sin_y, -x * sin_y + z * cos_y);

        [
            x + self.position[0],
            y + self.position[1],
            z + self.position[2],
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldModelTexture {
    pub bitmap_hash: u64,
    pub width: u16,
    pub height: u16,
    pub srgb: bool,
    pub rgba8: Arc<[u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldModelMaterial {
    pub material_hash: u64,
    pub parameter_hash: u64,
    pub custom_flags: [u8; 8],
    pub texture_hash: Option<u64>,
    pub texture_type_hash: Option<u64>,
    /// A distinct, uniquely identified native SHADOW role, for spatial diagnostics.
    pub road_shadow_hash: Option<u64>,
    pub uv_map_index: usize,
    pub alpha_test: u8,
    pub alpha_ref: u8,
    pub blend_enabled: bool,
    pub sampler_address: [u8; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorldModelPrimitive {
    pub material_id: u16,
    pub native_draw: NativeDrawRange,
    pub primitive_section_offset: u32,
    pub vertex_start: u32,
    pub vertex_count: u32,
    pub index_start: u32,
    pub index_count: u32,
    pub uv_sets: Vec<Vec<[f32; 2]>>,
    pub billboard_offsets: Option<Vec<[f32; 2]>>,
    pub material: Option<WorldModelMaterial>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorldModelMesh {
    pub template_hash: u64,
    pub object_hash: u64,
    pub vertices: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub skipped_primitives: usize,
    pub primitives: Vec<WorldModelPrimitive>,
    pub textures: Vec<WorldModelTexture>,
}

#[derive(Debug)]
pub struct WorldModelSet<'a> {
    scene: Scene3Dd,
    geometry: Geometry3Dg<'a>,
    materials: Option<ObjectMaterialBank2Dm>,
    texture_payloads: HashMap<u64, &'a [u8]>,
}

impl<'a> WorldModelSet<'a> {
    pub fn from_common_world_bank(bytes: &'a [u8]) -> Result<Option<Self>, WorldModelSetError> {
        Self::from_bank_group(bytes, GROUP_COMMON_WORLD)
    }

    pub fn from_sector_bank(bytes: &'a [u8]) -> Result<Option<Self>, WorldModelSetError> {
        Self::from_bank_group(bytes, GROUP_WORLD)
    }

    fn from_bank_group(bytes: &'a [u8], group: u16) -> Result<Option<Self>, WorldModelSetError> {
        let bank = Bnk::parse(bytes).map_err(WorldModelSetError::Bank)?;
        let scene_entry = bank
            .entries_of_type(BnkEntryType {
                group,
                subtype: SUBTYPE_RENDER_3DD,
            })
            .next();
        let geometry_entry = bank
            .entries_of_type(BnkEntryType {
                group,
                subtype: SUBTYPE_RENDER_3DG,
            })
            .next();

        match (scene_entry, geometry_entry) {
            (None, None) => Ok(None),
            (Some(_), None) | (None, Some(_)) => {
                Err(WorldModelSetError::IncompleteRenderSet { group })
            }
            (Some(scene_entry), Some(geometry_entry)) => {
                let scene =
                    Scene3Dd::parse(scene_entry.payload()).map_err(WorldModelSetError::Scene)?;
                let geometry = Geometry3Dg::parse(geometry_entry.payload())
                    .map_err(WorldModelSetError::Geometry)?;
                let materials = bank
                    .entries_of_type(BnkEntryType {
                        group,
                        subtype: SUBTYPE_RENDER_2DM,
                    })
                    .next()
                    .map(|entry| ObjectMaterialBank2Dm::parse(entry.payload()))
                    .transpose()
                    .map_err(WorldModelSetError::Material)?;
                let mut texture_payloads = HashMap::new();
                for entry in bank.entries_of_type(BnkEntryType {
                    group,
                    subtype: SUBTYPE_TEXTURE_2DB,
                }) {
                    let texture =
                        Texture2Db::parse(entry.payload()).map_err(WorldModelSetError::Texture)?;
                    texture_payloads.insert(texture.bitmap_hash, entry.payload());
                }
                Ok(Some(Self {
                    scene,
                    geometry,
                    materials,
                    texture_payloads,
                }))
            }
        }
    }

    pub fn contains_instance(&self, template_hash: u64) -> bool {
        self.scene.instance_for_hash(template_hash).is_some()
    }

    pub fn texture_for_hash(
        &self,
        bitmap_hash: u64,
    ) -> Result<Option<WorldModelTexture>, WorldModelSetError> {
        let Some(payload) = self.texture_payloads.get(&bitmap_hash) else {
            return Ok(None);
        };
        let texture = Texture2Db::parse(payload).map_err(WorldModelSetError::Texture)?;
        Ok(Some(WorldModelTexture {
            bitmap_hash,
            width: texture.width,
            height: texture.height,
            srgb: texture.is_srgb(),
            rgba8: texture
                .decode_base_rgba8()
                .map_err(WorldModelSetError::Texture)?
                .into(),
        }))
    }

    pub fn scene_instance_meshes(
        &self,
        cell: HawaiiSectorCell,
    ) -> Result<Vec<WorldModelMesh>, WorldModelSetError> {
        let (origin_x, origin_z) = cell.world_origin();
        let origin_x = origin_x as f32;
        let origin_z = origin_z as f32;
        let mut meshes = Vec::new();

        for instance in self.scene.instances() {
            let Some(mut mesh) = self.mesh_for_instance(instance.hashcode)? else {
                continue;
            };
            for vertex in &mut mesh.vertices {
                let mut position = instance.transform_point(*vertex);
                position[0] += origin_x;
                position[2] += origin_z;
                *vertex = position;
            }
            meshes.push(mesh);
        }

        Ok(meshes)
    }

    pub fn mesh_for_instance(
        &self,
        template_hash: u64,
    ) -> Result<Option<WorldModelMesh>, WorldModelSetError> {
        let Some(instance) = self.scene.instance_for_hash(template_hash) else {
            return Ok(None);
        };
        let Some(object_hash) = instance.lods.iter().find_map(|lod| lod.object_hash) else {
            return Ok(None);
        };
        let Some(object) = self.scene.object_for_hash(object_hash) else {
            return Ok(None);
        };
        if object.is_heightmap {
            return Ok(None);
        }
        let Some(mesh) = self
            .geometry
            .triangle_mesh_for_hash(object.hashcode, object.num_primitives)
            .map_err(WorldModelSetError::Geometry)?
        else {
            return Ok(None);
        };
        if mesh.vertices.is_empty() || mesh.indices.is_empty() {
            return Ok(None);
        }

        let mut used_texture_hashes = HashSet::new();
        let primitives = mesh
            .primitives
            .iter()
            .map(|primitive| {
                let material = if primitive.material_id == u16::MAX {
                    None
                } else {
                    instance
                        .material_hashes
                        .get(usize::from(primitive.material_id))
                        .and_then(|material_hash| {
                            self.materials
                                .as_ref()?
                                .material_for_hash(*material_hash)
                                .map(|material| {
                                    let default_uv_map =
                                        usize::try_from(material.layer.uv_map_index).unwrap_or(0);
                                    let road_detail_uv_map =
                                        usize::from(material.num_uv_maps.saturating_sub(1));
                                    let road_detail = if material.parameter_hash
                                        == ROAD_PARAMETER_HASH
                                    {
                                        material
                                            .layer
                                            .textures
                                            .iter()
                                            .find(|texture| {
                                                texture.texture_type_hash
                                                    == ROAD_DETAIL_TEXTURE_TYPE
                                            })
                                            .filter(|_| {
                                                primitive.uv_sets.get(road_detail_uv_map).is_some()
                                            })
                                    } else {
                                        None
                                    };
                                    let texture =
                                        road_detail.or_else(|| material.layer.textures.first());
                                    let uv_map_index = if road_detail.is_some() {
                                        road_detail_uv_map
                                    } else {
                                        default_uv_map
                                    };
                                    if let Some(texture) = texture {
                                        used_texture_hashes.insert(texture.bitmap_hash);
                                    }
                                    let road_shadow_hash = if material.parameter_hash == ROAD_PARAMETER_HASH {
                                        let mut shadows = material.layer.textures.iter()
                                            .filter(|t| t.texture_type_hash == SHADOW_TEXTURE_TYPE);
                                        let first = shadows.next();
                                        if shadows.next().is_none() {
                                            first.map(|t| t.bitmap_hash)
                                        } else {
                                            None
                                        }
                                    } else {
                                        None
                                    };
                                    WorldModelMaterial {
                                        material_hash: *material_hash,
                                        parameter_hash: material.parameter_hash,
                                        custom_flags: material.custom_flags,
                                        texture_hash: texture.map(|texture| texture.bitmap_hash),
                                        texture_type_hash: texture.map(|texture| texture.texture_type_hash),
                                        road_shadow_hash,
                                        uv_map_index,
                                        alpha_test: material.alpha_test,
                                        alpha_ref: material.alpha_ref,
                                        blend_enabled: material.blend_op != 6,
                                        sampler_address: texture
                                            .map(|texture| texture.sampler_address)
                                            .unwrap_or([0; 3]),
                                    }
                                })
                        })
                };
                WorldModelPrimitive {
                    material_id: primitive.material_id,
                    native_draw: primitive.native_draw,
                    primitive_section_offset: primitive.primitive_section_offset,
                    vertex_start: primitive.vertex_start,
                    vertex_count: primitive.vertex_count,
                    index_start: primitive.index_start,
                    index_count: primitive.index_count,
                    uv_sets: primitive.uv_sets.clone(),
                    billboard_offsets: billboard_offsets_for_primitive(&mesh, primitive),
                    material,
                }
            })
            .collect();

        let mut textures = Vec::new();
        for bitmap_hash in used_texture_hashes {
            let Some(payload) = self.texture_payloads.get(&bitmap_hash) else {
                continue;
            };
            let texture = Texture2Db::parse(payload).map_err(WorldModelSetError::Texture)?;
            textures.push(WorldModelTexture {
                bitmap_hash,
                width: texture.width,
                height: texture.height,
                srgb: texture.is_srgb(),
                rgba8: texture
                    .decode_base_rgba8()
                    .map_err(WorldModelSetError::Texture)?
                    .into(),
            });
        }

        // Retail BuildImpostorGrid overwrites the serialized InstanceEntry matrix
        // with the PMI placement matrix. PMI template geometry therefore stays in
        // object-local 3DG space here and is transformed exactly once by the
        // placement consumer.
        let vertices = mesh.vertices;

        Ok(Some(WorldModelMesh {
            template_hash,
            object_hash: object.hashcode,
            vertices,
            indices: mesh.indices,
            skipped_primitives: mesh.skipped_primitives,
            primitives,
            textures,
        }))
    }
}

#[derive(Debug)]
pub enum WorldModelSetError {
    Bank(BnkError),
    IncompleteRenderSet { group: u16 },
    Scene(Scene3DdError),
    Geometry(Geometry3DgError),
    Material(ObjectMaterial2DmError),
    Texture(Texture2DbError),
}

impl fmt::Display for WorldModelSetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bank(error) => write!(f, "world model BNK: {error}"),
            Self::IncompleteRenderSet { group } => {
                write!(
                    f,
                    "world render group {group} is missing its 3DD or 3DG pair"
                )
            }
            Self::Scene(error) => write!(f, "world model 3DD: {error}"),
            Self::Geometry(error) => write!(f, "world model 3DG: {error}"),
            Self::Material(error) => write!(f, "world model 2DM: {error}"),
            Self::Texture(error) => write!(f, "world model 2DB: {error}"),
        }
    }
}

fn billboard_offsets_for_primitive(
    mesh: &TriangleMesh,
    primitive: &TrianglePrimitive,
) -> Option<Vec<[f32; 2]>> {
    let vertex_count = primitive.vertex_count as usize;
    if vertex_count == 0 || primitive.normals.len() != vertex_count {
        return None;
    }

    let index_start = primitive.index_start as usize;
    let index_end = index_start.checked_add(primitive.index_count as usize)?;
    let indices = mesh.indices.get(index_start..index_end)?;
    if indices.len() < 3 {
        return None;
    }

    let mut saw_triangle = false;
    for triangle in indices.chunks_exact(3) {
        saw_triangle = true;
        let a = *mesh.vertices.get(triangle[0] as usize)?;
        let b = *mesh.vertices.get(triangle[1] as usize)?;
        let c = *mesh.vertices.get(triangle[2] as usize)?;
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cross = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let area_squared = cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2];
        if area_squared > 1.0e-8 {
            return None;
        }
    }
    if !saw_triangle {
        return None;
    }

    let mut has_extent = false;
    let offsets = primitive
        .normals
        .iter()
        .map(|normal| {
            has_extent |= normal[0].abs() > 1.0e-5 || normal[1].abs() > 1.0e-5;
            [normal[0], normal[1]]
        })
        .collect::<Vec<_>>();
    (has_extent
        && primitive
            .normals
            .iter()
            .all(|normal| normal[2].abs() <= 1.0e-5))
    .then_some(offsets)
}

impl Error for WorldModelSetError {}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorldRoadMesh {
    pub record_count: usize,
    pub vertices: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorldRoadPatchMesh {
    pub item_count: usize,
    pub vertices: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldRoadPatchResources {
    pub texture: WorldModelTexture,
    pub sampler_address: [u8; 3],
    pub alpha_test: u8,
    pub alpha_ref: u8,
    pub blend_enabled: bool,
}

impl WorldRoadPatchResources {
    pub fn from_bank(bytes: &[u8]) -> Result<Self, WorldRoadPatchResourceError> {
        let bank = Bnk::parse(bytes).map_err(WorldRoadPatchResourceError::Bank)?;
        let material_entry = bank
            .entries_of_type(BnkEntryType {
                group: GROUP_ROAD_PATCH,
                subtype: SUBTYPE_RENDER_2DM,
            })
            .next()
            .ok_or(WorldRoadPatchResourceError::MissingMaterial)?;
        let materials = ObjectMaterialBank2Dm::parse(material_entry.payload())
            .map_err(WorldRoadPatchResourceError::Material)?;
        let material = materials
            .materials()
            .first()
            .ok_or(WorldRoadPatchResourceError::MissingMaterial)?;
        let texture_ref = material
            .layer
            .textures
            .first()
            .ok_or(WorldRoadPatchResourceError::MissingTextureReference)?;

        for entry in bank.entries_of_type(BnkEntryType {
            group: GROUP_ROAD_PATCH,
            subtype: SUBTYPE_TEXTURE_2DB,
        }) {
            let texture =
                Texture2Db::parse(entry.payload()).map_err(WorldRoadPatchResourceError::Texture)?;
            if texture.bitmap_hash != texture_ref.bitmap_hash {
                continue;
            }
            return Ok(Self {
                texture: WorldModelTexture {
                    bitmap_hash: texture.bitmap_hash,
                    width: texture.width,
                    height: texture.height,
                    srgb: texture.is_srgb(),
                    rgba8: texture
                        .decode_base_rgba8()
                        .map_err(WorldRoadPatchResourceError::Texture)?
                        .into(),
                },
                sampler_address: texture_ref.sampler_address,
                alpha_test: material.alpha_test,
                alpha_ref: material.alpha_ref,
                blend_enabled: material.blend_op != 6,
            });
        }

        Err(WorldRoadPatchResourceError::MissingTexture(
            texture_ref.bitmap_hash,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldTallGrassResources {
    pub texture: WorldModelTexture,
}

impl WorldTallGrassResources {
    pub fn from_texture(bytes: &[u8]) -> Result<Self, Texture2DbError> {
        let texture = Texture2Db::parse(bytes)?;
        Ok(Self {
            texture: WorldModelTexture {
                bitmap_hash: texture.bitmap_hash,
                width: texture.width,
                height: texture.height,
                srgb: texture.is_srgb(),
                rgba8: texture.decode_base_rgba8()?.into(),
            },
        })
    }
}

#[derive(Debug)]
pub enum WorldRoadPatchResourceError {
    Bank(BnkError),
    MissingMaterial,
    Material(ObjectMaterial2DmError),
    MissingTextureReference,
    MissingTexture(u64),
    Texture(Texture2DbError),
}

impl fmt::Display for WorldRoadPatchResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bank(error) => write!(f, "road patch BNK: {error}"),
            Self::MissingMaterial => f.write_str("road patch bank has no material"),
            Self::Material(error) => write!(f, "road patch 2DM: {error}"),
            Self::MissingTextureReference => {
                f.write_str("road patch material has no texture reference")
            }
            Self::MissingTexture(hash) => {
                write!(
                    f,
                    "road patch texture 0x{hash:016x} is missing from its bank"
                )
            }
            Self::Texture(error) => write!(f, "road patch 2DB: {error}"),
        }
    }
}

impl Error for WorldRoadPatchResourceError {}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SectorWorldOverlay {
    pub placements: Vec<WorldObjectPlacement>,
    pub road: WorldRoadMesh,
    pub road_patches: WorldRoadPatchMesh,
    pub static_models: Vec<WorldModelMesh>,
}

impl SectorWorldOverlay {
    pub fn parse_bank(
        cell: HawaiiSectorCell,
        bytes: &[u8],
    ) -> Result<Self, SectorWorldOverlayError> {
        let bank = Bnk::parse(bytes).map_err(SectorWorldOverlayError::Bank)?;
        let mut placements = Vec::new();
        let (origin_x, origin_z) = cell.world_origin();

        for (subtype, class) in [
            (SUBTYPE_STATIC_PMI, WorldPlacementClass::StaticProp),
            (SUBTYPE_IMPOSTOR_PMI, WorldPlacementClass::Impostor),
            (SUBTYPE_DYNAMIC_PMI, WorldPlacementClass::DynamicProp),
        ] {
            for entry in bank.entries_of_type(BnkEntryType {
                group: GROUP_WORLD,
                subtype,
            }) {
                let pmi = PmiFile::parse(entry.payload()).map_err(|source| {
                    SectorWorldOverlayError::Pmi {
                        entry_index: entry.index,
                        subtype,
                        source,
                    }
                })?;
                for kind in pmi.types {
                    for instance in kind.instances {
                        let scale = if class == WorldPlacementClass::Impostor {
                            [instance.scale[1]; 3]
                        } else {
                            instance.scale
                        };
                        placements.push(WorldObjectPlacement {
                            class,
                            template_hash: kind.template_hash,
                            pmi_kind: kind.kind,
                            position: [
                                origin_x as f32 + instance.position[0],
                                instance.position[1],
                                origin_z as f32 + instance.position[2],
                            ],
                            scale,
                            rotation_radians: instance.rotation_radians,
                            tile_index: instance.tile_index,
                        });
                    }
                }
            }
        }

        let mut road = WorldRoadMesh::default();
        let mut previous_lateral = [0.0, 0.0, 1.0];
        for entry in bank.entries_of_type(BnkEntryType {
            group: GROUP_WORLD,
            subtype: SUBTYPE_ROAD_SR20,
        }) {
            let stream = RoadSr20::parse(entry.payload()).map_err(|source| {
                SectorWorldOverlayError::Road {
                    entry_index: entry.index,
                    source,
                }
            })?;
            road.record_count += stream.records.len();
            for record in &stream.records {
                append_road_record(record, &mut previous_lateral, &mut road)?;
            }
        }

        let mut road_patches = WorldRoadPatchMesh::default();
        for entry in bank.entries_of_type(BnkEntryType {
            group: GROUP_WORLD,
            subtype: SUBTYPE_ROAD_PATCH,
        }) {
            let patch = RoadPatchFile::parse(entry.payload()).map_err(|source| {
                SectorWorldOverlayError::RoadPatch {
                    entry_index: entry.index,
                    source,
                }
            })?;
            append_road_patches(&patch, origin_x as f32, origin_z as f32, &mut road_patches)?;
        }

        let static_models = WorldModelSet::from_sector_bank(bytes)
            .map_err(SectorWorldOverlayError::RenderSet)?
            .map(|set| set.scene_instance_meshes(cell))
            .transpose()
            .map_err(SectorWorldOverlayError::RenderSet)?
            .unwrap_or_default();

        Ok(Self {
            placements,
            road,
            road_patches,
            static_models,
        })
    }

    pub fn count_placements(&self, class: WorldPlacementClass) -> usize {
        self.placements
            .iter()
            .filter(|placement| placement.class == class)
            .count()
    }
}

#[derive(Debug)]
pub enum SectorWorldOverlayError {
    Bank(BnkError),
    Pmi {
        entry_index: usize,
        subtype: u16,
        source: PmiError,
    },
    Road {
        entry_index: usize,
        source: RoadSr20Error,
    },
    RoadPatch {
        entry_index: usize,
        source: RoadPatchError,
    },
    RenderSet(WorldModelSetError),
    RoadVertexOverflow,
    InvalidRoadPatchAtlasIndex(u16),
}

impl fmt::Display for SectorWorldOverlayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bank(error) => write!(f, "world overlay BNK: {error}"),
            Self::Pmi {
                entry_index,
                subtype,
                source,
            } => write!(
                f,
                "world overlay PMI entry {entry_index} subtype 0x{subtype:x}: {source}"
            ),
            Self::Road {
                entry_index,
                source,
            } => write!(f, "world overlay SR20 entry {entry_index}: {source}"),
            Self::RoadPatch {
                entry_index,
                source,
            } => write!(f, "world overlay road-patch entry {entry_index}: {source}"),
            Self::RenderSet(source) => write!(f, "world overlay render set: {source}"),
            Self::RoadVertexOverflow => {
                f.write_str("world overlay road vertex count exceeds u32 index range")
            }
            Self::InvalidRoadPatchAtlasIndex(index) => write!(f, "world road patch atlas index {index} is outside the native atlas"),
        }
    }
}

impl Error for SectorWorldOverlayError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Bank(error) => Some(error),
            Self::Pmi { source, .. } => Some(source),
            Self::Road { source, .. } => Some(source),
            Self::RoadPatch { source, .. } => Some(source),
            Self::RenderSet(source) => Some(source),
            Self::RoadVertexOverflow | Self::InvalidRoadPatchAtlasIndex(_) => None,
        }
    }
}

fn append_road_patches(
    patch: &RoadPatchFile,
    origin_x: f32,
    origin_z: f32,
    mesh: &mut WorldRoadPatchMesh,
) -> Result<(), SectorWorldOverlayError> {
    for item in &patch.items {
        let base = u32::try_from(mesh.vertices.len())
            .map_err(|_| SectorWorldOverlayError::RoadVertexOverflow)?;
        base.checked_add(3).ok_or(SectorWorldOverlayError::RoadVertexOverflow)?;
        let uv = ROAD_PATCH_UVS
            .get(usize::from(item.atlas_index))
            .copied()
            .ok_or(SectorWorldOverlayError::InvalidRoadPatchAtlasIndex(item.atlas_index))?;
        let order = [3usize, 0, 2, 1];
        let texcoords = [
            [uv[0], uv[1]],
            [uv[0], uv[3]],
            [uv[2], uv[1]],
            [uv[2], uv[3]],
        ];
        for (corner_index, texcoord) in order.into_iter().zip(texcoords) {
            let corner = item.corners[corner_index];
            mesh.vertices
                .push([corner[0] + origin_x, corner[1], corner[2] + origin_z]);
            mesh.uvs.push(texcoord);
        }
        mesh.indices
            .extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 1, base + 3]);
        mesh.item_count += 1;
    }
    Ok(())
}

fn append_road_record(
    record: &RoadSr20Record,
    previous_lateral: &mut [f32; 3],
    mesh: &mut WorldRoadMesh,
) -> Result<(), SectorWorldOverlayError> {
    let width = record.heights.len();
    if width < 2 || width != record.lateral_offsets.len() {
        return Ok(());
    }

    let base = u32::try_from(mesh.vertices.len())
        .map_err(|_| SectorWorldOverlayError::RoadVertexOverflow)?;
    let vertex_count = width.checked_mul(ROAD_LONG_STEPS + 1)
        .and_then(|count| u32::try_from(count).ok())
        .ok_or(SectorWorldOverlayError::RoadVertexOverflow)?;
    base.checked_add(vertex_count - 1).ok_or(SectorWorldOverlayError::RoadVertexOverflow)?;
    mesh.vertices.try_reserve(vertex_count as usize)
        .map_err(|_| SectorWorldOverlayError::RoadVertexOverflow)?;
    let [p0, p1, p2, p3] = record.control_points;

    for step in 0..=ROAD_LONG_STEPS {
        let u = step as f32 / ROAD_LONG_STEPS as f32;
        let inverse = 1.0 - u;
        let center = [
            p0[0] * inverse * inverse * inverse
                + p1[0] * 3.0 * u * inverse * inverse
                + p2[0] * 3.0 * u * u * inverse
                + p3[0] * u * u * u,
            p0[1] * inverse * inverse * inverse
                + p1[1] * 3.0 * u * inverse * inverse
                + p2[1] * 3.0 * u * u * inverse
                + p3[1] * u * u * u,
            p0[2] * inverse * inverse * inverse
                + p1[2] * 3.0 * u * inverse * inverse
                + p2[2] * 3.0 * u * u * inverse
                + p3[2] * u * u * u,
        ];
        let tangent = [
            (p1[0] - p0[0]) * 3.0 * inverse * inverse
                + (p2[0] - p1[0]) * 6.0 * u * inverse
                + (p3[0] - p2[0]) * 3.0 * u * u,
            (p1[1] - p0[1]) * 3.0 * inverse * inverse
                + (p2[1] - p1[1]) * 6.0 * u * inverse
                + (p3[1] - p2[1]) * 3.0 * u * u,
            (p1[2] - p0[2]) * 3.0 * inverse * inverse
                + (p2[2] - p1[2]) * 6.0 * u * inverse
                + (p3[2] - p2[2]) * 3.0 * u * u,
        ];
        let lateral = [-tangent[2], 0.0, tangent[0]];
        let lateral_len = lateral[0].hypot(lateral[2]);
        if lateral_len > 1.0e-4 {
            *previous_lateral = [lateral[0] / lateral_len, 0.0, lateral[2] / lateral_len];
        }

        for index in 0..width {
            let offset = record.lateral_offsets[index];
            mesh.vertices.push([
                center[0] + previous_lateral[0] * offset,
                center[1] + record.heights[index],
                center[2] + previous_lateral[2] * offset,
            ]);
        }
    }

    for step in 0..ROAD_LONG_STEPS {
        for column in 0..width - 1 {
            let a = base
                + u32::try_from(step * width + column)
                    .map_err(|_| SectorWorldOverlayError::RoadVertexOverflow)?;
            let b = base
                + u32::try_from((step + 1) * width + column)
                    .map_err(|_| SectorWorldOverlayError::RoadVertexOverflow)?;
            let c = base
                + u32::try_from((step + 1) * width + column + 1)
                    .map_err(|_| SectorWorldOverlayError::RoadVertexOverflow)?;
            let d = base
                + u32::try_from(step * width + column + 1)
                    .map_err(|_| SectorWorldOverlayError::RoadVertexOverflow)?;
            push_upward_triangle(mesh, a, b, c);
            push_upward_triangle(mesh, a, c, d);
        }
    }

    Ok(())
}

fn push_upward_triangle(mesh: &mut WorldRoadMesh, a: u32, b: u32, c: u32) {
    let va = mesh.vertices[a as usize];
    let vb = mesh.vertices[b as usize];
    let vc = mesh.vertices[c as usize];
    let ab = [vb[0] - va[0], vb[1] - va[1], vb[2] - va[2]];
    let ac = [vc[0] - va[0], vc[1] - va[1], vc[2] - va[2]];
    let normal_y = ab[2] * ac[0] - ab[0] * ac[2];
    if normal_y < 0.0 {
        mesh.indices.extend_from_slice(&[a, c, b]);
    } else {
        mesh.indices.extend_from_slice(&[a, b, c]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_road_patch_atlas_index_without_substituting_another_texture() {
        let patch = RoadPatchFile { items: vec![tdu_formats::road_patch::RoadPatchItem {
            corners: [[0.0; 3]; 4], atlas_index: 11, bucket: 0,
        }] };
        let mut mesh = WorldRoadPatchMesh::default();
        assert!(matches!(append_road_patches(&patch, 0.0, 0.0, &mut mesh),
            Err(SectorWorldOverlayError::InvalidRoadPatchAtlasIndex(11))));
        assert_eq!(mesh, WorldRoadPatchMesh::default());
    }
    #[test]
    fn placement_render_candidate_matches_retail_pmi_kind_filter() {
        let base = WorldObjectPlacement {
            class: WorldPlacementClass::Impostor,
            template_hash: 1,
            pmi_kind: 1,
            position: [0.0; 3],
            scale: [1.0; 3],
            rotation_radians: [0.0; 3],
            tile_index: 0,
        };
        assert!(base.is_retail_render_candidate());
        assert!(
            !WorldObjectPlacement {
                pmi_kind: 0,
                ..base
            }
            .is_retail_render_candidate()
        );
        assert!(
            !WorldObjectPlacement {
                pmi_kind: 2,
                ..base
            }
            .is_retail_render_candidate()
        );
        assert!(
            WorldObjectPlacement {
                class: WorldPlacementClass::StaticProp,
                pmi_kind: 0,
                ..base
            }
            .is_retail_render_candidate()
        );
    }

    #[test]
    fn placement_transform_matches_retail_scale_rotx_rotz_roty_order() {
        let placement = WorldObjectPlacement {
            class: WorldPlacementClass::Impostor,
            template_hash: 1,
            pmi_kind: 1,
            position: [10.0, 20.0, 30.0],
            scale: [2.0, 3.0, 4.0],
            rotation_radians: [std::f32::consts::FRAC_PI_2; 3],
            tile_index: 0,
        };

        let transformed = placement.transform_point([1.0, 2.0, 3.0]);
        assert!((transformed[0] - 16.0).abs() < 1.0e-5);
        assert!((transformed[1] - 22.0).abs() < 1.0e-5);
        assert!((transformed[2] - 18.0).abs() < 1.0e-5);
    }
    #[test]
    fn road_record_builds_expected_strip_topology() {
        let record = RoadSr20Record {
            control_points: [
                [0.0, 10.0, 0.0],
                [10.0, 10.0, 0.0],
                [20.0, 10.0, 0.0],
                [30.0, 10.0, 0.0],
            ],
            heights: vec![0.0, 0.5, 0.0],
            lateral_offsets: vec![-4.0, 0.0, 4.0],
        };
        let mut mesh = WorldRoadMesh::default();
        append_road_record(&record, &mut [0.0, 0.0, 1.0], &mut mesh).unwrap();

        assert_eq!(mesh.vertices.len(), 11 * 3);
        assert_eq!(mesh.indices.len(), 10 * 2 * 6);
        assert_eq!(mesh.vertices[0], [0.0, 10.0, -4.0]);
        assert_eq!(mesh.vertices[2], [0.0, 10.0, 4.0]);
    }

    #[test]
    #[ignore = "requires local retail Test Drive Unlimited data"]
    fn road_patch_real_resources_and_sector_stream_resolve() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../game/Euro/Bnk");
        let resources = std::fs::read(root.join("Details/RoadPatch.bnk")).unwrap();
        let resources = WorldRoadPatchResources::from_bank(&resources).unwrap();
        println!(
            "road patch texture hash=0x{:016x} {}x{} srgb={} alpha_test={} alpha_ref={}",
            resources.texture.bitmap_hash,
            resources.texture.width,
            resources.texture.height,
            resources.texture.srgb,
            resources.alpha_test,
            resources.alpha_ref
        );

        let cell = HawaiiSectorCell::new(3, 2, 5, 7).unwrap();
        let path = root.join("Level/Hawai").join(cell.bank_relative_path());
        let bytes = std::fs::read(path).unwrap();
        let overlay = SectorWorldOverlay::parse_bank(cell, &bytes).unwrap();
        println!(
            "road patch items={} vertices={} indices={}",
            overlay.road_patches.item_count,
            overlay.road_patches.vertices.len(),
            overlay.road_patches.indices.len()
        );
        assert!(overlay.road_patches.item_count > 0);
        assert_eq!(
            overlay.road_patches.vertices.len(),
            overlay.road_patches.item_count * 4
        );
        assert_eq!(
            overlay.road_patches.uvs.len(),
            overlay.road_patches.vertices.len()
        );
        assert_eq!(
            overlay.road_patches.indices.len(),
            overlay.road_patches.item_count * 6
        );
    }
    #[test]
    #[ignore = "requires local retail Test Drive Unlimited data"]
    fn common_world_real_material_bindings_resolve() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../game/Euro/Bnk/Level/Hawai/CommonWorld.bnk");
        let bytes = std::fs::read(&path).unwrap();
        let set = WorldModelSet::from_common_world_bank(&bytes)
            .unwrap()
            .expect("CommonWorld render set");

        let mut resolved_models = 0usize;
        let mut material_primitives = 0usize;
        let mut textured_primitives = 0usize;
        let mut billboard_primitives = 0usize;
        let mut decoded_textures = HashSet::new();
        for instance in set.scene.instances() {
            let Some(mesh) = set.mesh_for_instance(instance.hashcode).unwrap() else {
                continue;
            };
            resolved_models += 1;
            material_primitives += mesh
                .primitives
                .iter()
                .filter(|primitive| primitive.material.is_some())
                .count();
            textured_primitives += mesh
                .primitives
                .iter()
                .filter(|primitive| {
                    primitive
                        .material
                        .as_ref()
                        .and_then(|material| material.texture_hash)
                        .is_some()
                })
                .count();
            billboard_primitives += mesh
                .primitives
                .iter()
                .filter(|primitive| primitive.billboard_offsets.is_some())
                .count();
            decoded_textures.extend(mesh.textures.iter().map(|texture| texture.bitmap_hash));
        }

        println!(
            "CommonWorld material probe: models={resolved_models} material_primitives={material_primitives} textured_primitives={textured_primitives} billboard_primitives={billboard_primitives} decoded_textures={}",
            decoded_textures.len()
        );
        assert!(resolved_models > 0);
        assert!(material_primitives > 0);
        assert!(textured_primitives > 0);
        assert!(billboard_primitives > 0);
        assert!(!decoded_textures.is_empty());
    }

    #[test]
    #[ignore = "requires local retail Test Drive Unlimited data"]
    fn selected_sector_direct_render_instances_resolve() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../game/Euro/Bnk/Level/Hawai");
        let cell = HawaiiSectorCell::new(3, 2, 6, 7).unwrap();
        let bytes = std::fs::read(root.join(cell.bank_relative_path())).unwrap();
        let overlay = SectorWorldOverlay::parse_bank(cell, &bytes).unwrap();
        let textured = overlay
            .static_models
            .iter()
            .flat_map(|model| &model.primitives)
            .filter(|primitive| {
                primitive
                    .material
                    .as_ref()
                    .and_then(|material| material.texture_hash)
                    .is_some()
            })
            .count();
        let common_bytes = std::fs::read(root.join("CommonWorld.bnk")).unwrap();
        let common = WorldModelSet::from_common_world_bank(&common_bytes)
            .unwrap()
            .unwrap();
        let external_textures = overlay
            .static_models
            .iter()
            .flat_map(|model| &model.primitives)
            .filter_map(|primitive| primitive.material.as_ref())
            .filter_map(|material| material.texture_hash)
            .filter(|&hash| common.texture_for_hash(hash).unwrap().is_some())
            .count();
        let road_material = overlay
            .static_models
            .iter()
            .flat_map(|model| &model.primitives)
            .filter_map(|primitive| primitive.material.as_ref())
            .next()
            .unwrap();
        println!(
            "direct sector models={} vertices={} textured_primitives={} common_textures={}",
            overlay.static_models.len(),
            overlay
                .static_models
                .iter()
                .map(|model| model.vertices.len())
                .sum::<usize>(),
            textured,
            external_textures
        );
        assert!(!overlay.static_models.is_empty());
        assert!(textured > 0);
        assert!(external_textures > 0);
        assert_eq!(road_material.texture_hash, Some(0x0030_305f_445f_3552));
        assert_eq!(road_material.uv_map_index, 2);
    }

    #[test]
    #[ignore = "requires local retail Test Drive Unlimited data"]
    fn sector_world_real_material_bindings_resolve() {
        use crate::world::{
            HAWAII_AREA_COLUMNS, HAWAII_AREA_ROWS, HAWAII_SECTOR_COLUMNS, HAWAII_SECTOR_ROWS,
        };

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../game/Euro/Bnk/Level/Hawai");
        let mut model_sets = 0usize;
        let mut resolved_models = 0usize;
        let mut textured_primitives = 0usize;

        'areas: for area_y in 0..HAWAII_AREA_ROWS {
            for area_x in 0..HAWAII_AREA_COLUMNS {
                for sector_y in 0..HAWAII_SECTOR_ROWS {
                    for sector_x in 0..HAWAII_SECTOR_COLUMNS {
                        let Some(cell) = HawaiiSectorCell::new(area_x, area_y, sector_x, sector_y)
                        else {
                            continue;
                        };
                        let path = root.join(cell.bank_relative_path());
                        let Ok(bytes) = std::fs::read(&path) else {
                            continue;
                        };
                        let Some(set) = WorldModelSet::from_sector_bank(&bytes).unwrap() else {
                            continue;
                        };
                        model_sets += 1;
                        for instance in set.scene.instances() {
                            let Some(mesh) = set.mesh_for_instance(instance.hashcode).unwrap()
                            else {
                                continue;
                            };
                            resolved_models += 1;
                            textured_primitives += mesh
                                .primitives
                                .iter()
                                .filter(|primitive| {
                                    primitive
                                        .material
                                        .as_ref()
                                        .and_then(|material| material.texture_hash)
                                        .is_some()
                                })
                                .count();
                        }
                        if model_sets >= 32 {
                            break 'areas;
                        }
                    }
                }
            }
        }

        println!(
            "sector material probe: model_sets={model_sets} resolved_models={resolved_models} textured_primitives={textured_primitives}"
        );
        assert!(model_sets > 0);
        assert!(resolved_models > 0);
        assert!(textured_primitives > 0);
    }
}
