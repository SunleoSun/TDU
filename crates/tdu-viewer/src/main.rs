use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

mod diagnostics;
mod retail_engine;
mod terrain_wgpu;
use retail_engine::{HostRect, RETAIL_WORLD_DEPTH, RETAIL_WORLD_WIDTH, RetailEngineState};
use tdu_assets::procedural::{
    GeneratedTexture, TextureRecipe, WorldChunk, chunk_cache_key, chunk_seed,
    generate_asphalt_region,
};
use tdu_assets::terrain::{
    SectorTerrain, SectorTerrainTexture, TerrainShaderState, TerrainTextureLocation,
};
use tdu_assets::world::{
    HAWAII_AREA_COLUMNS, HAWAII_AREA_ROWS, HAWAII_SECTOR_COLUMNS, HAWAII_SECTOR_ROWS,
    HAWAII_SECTOR_SIZE, HawaiiSectorCell,
};
#[cfg(test)]
use tdu_assets::world_scene::WorldObjectPlacement;
use tdu_assets::world_scene::{
    SectorWorldOverlay, WorldModelMesh, WorldModelSet, WorldPlacementClass,
    WorldRoadPatchResources, WorldTallGrassResources,
};
use tdu_formats::texture_2db::{BlockCompression, Texture2Db};
use terrain_wgpu::{
    TerrainCameraState, TerrainGpuVertex, TerrainMaterialBatch, TerrainMaterialGpuVertex,
    TerrainSceneUpload, TerrainWgpuRenderer, TextureUpload, TexturedGpuVertex, TexturedMeshBatch,
    append_grid_indices,
};

const DEFAULT_TEXTURE: &str = "game/Euro/Bnk/FX/setgrass.2DB";
const HAWAII_ROOT: &str = "game/Euro/Bnk/Level/Hawai";
const ROAD_PATCH_BANK: &str = "game/Euro/Bnk/Details/RoadPatch.bnk";
const TALL_GRASS_TEXTURE: &str = "game/Euro/Bnk/FX/setgrass.2DB";
const PREVIEW_RADIUS: u32 = 1;
const CLOSE_UP_CAMERA_DISTANCE: f32 = 384.0;
const STREAM_RADIUS_ONE_DISTANCE: f32 = 64.0;
const STREAM_RADIUS_TWO_DISTANCE: f32 = 512.0;
const STREAM_EDGE_PADDING: f32 = 24.0;
const MIN_CAMERA_DISTANCE: f32 = 12.0;
const MAX_CAMERA_DISTANCE: f32 = 6000.0;

fn wgpu_configuration() -> egui_wgpu::WgpuConfiguration {
    let mut configuration = egui_wgpu::WgpuConfiguration::default();
    let mut setup = egui_wgpu::WgpuSetupCreateNew::default();
    let default_device_descriptor = Arc::clone(&setup.device_descriptor);

    setup.device_descriptor = Arc::new(move |adapter| {
        let mut descriptor = default_device_descriptor(adapter);
        let info = adapter.get_info();
        let adapter_limits = adapter.limits();
        let default_max_buffer_size = descriptor.required_limits.max_buffer_size;
        descriptor.required_limits.max_buffer_size = adapter_limits.max_buffer_size;

        diagnostics::log(&format!(
            "wgpu adapter='{}' backend={:?} device_type={:?} adapter_max_buffer_size={} requested_max_buffer_size={} default_requested_max_buffer_size={}",
            info.name,
            info.backend,
            info.device_type,
            adapter_limits.max_buffer_size,
            descriptor.required_limits.max_buffer_size,
            default_max_buffer_size,
        ));

        descriptor
    });
    configuration.wgpu_setup = egui_wgpu::WgpuSetup::CreateNew(setup);
    configuration
}

fn main() -> eframe::Result<()> {
    diagnostics::install();
    let initial_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| DEFAULT_TEXTURE.to_owned());

    eframe::run_native(
        "SunTDU Asset Lab",
        eframe::NativeOptions {
            renderer: eframe::Renderer::Wgpu,
            depth_buffer: 24,
            wgpu_options: wgpu_configuration(),
            ..Default::default()
        },
        Box::new(move |cc| Ok(Box::new(TextureViewerApp::new(cc, initial_path.clone())))),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Procedural,
    TduTexture,
    World,
    RetailEngine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextureChannel {
    Color,
    Alpha,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorldDisplayMode {
    Terrain,
    Texture,
}

struct TextureMetadata {
    name: String,
    width: u16,
    height: u16,
    mip_count: u8,
    compression: BlockCompression,
}

struct LoadedTexture {
    rgba: Vec<u8>,
    width: u16,
    height: u16,
}

struct WorldTexturePreview {
    location: TerrainTextureLocation,
    bitmap_hash: u64,
    width: u16,
    height: u16,
    mip_count: u8,
    compression: BlockCompression,
    texture: egui::TextureHandle,
}

struct WorldNeighborTerrain {
    cell: HawaiiSectorCell,
    terrain: SectorTerrain,
    overlay: SectorWorldOverlay,
}

struct WorldStreamPayload {
    center: HawaiiSectorCell,
    desired: Vec<HawaiiSectorCell>,
    loaded: Vec<WorldNeighborTerrain>,
    models: Vec<WorldModelMesh>,
    unresolved_model_hashes: usize,
    replace_existing: bool,
}

struct WorldStreamResult {
    generation: u64,
    result: Result<WorldStreamPayload, String>,
}

struct TerrainPreviewScene<'a> {
    center_cell: HawaiiSectorCell,
    terrain: &'a SectorTerrain,
    overlay: &'a SectorWorldOverlay,
    neighbors: &'a [WorldNeighborTerrain],
    model_meshes: &'a HashMap<u64, WorldModelMesh>,
    road_patch_resources: Option<&'a WorldRoadPatchResources>,
    tall_grass_resources: Option<&'a WorldTallGrassResources>,
}

struct TerrainPreviewSettings {
    yaw: f32,
    pitch: f32,
    vertical_exaggeration: f32,
    mesh_step: u32,
    camera_distance: f32,
    fov_y_radians: f32,
    shader_state: TerrainShaderState,
    focus_world_x: f32,
    focus_world_z: f32,
    show_roads: bool,
    show_road_patches: bool,
    show_tall_grass: bool,
    show_static_props: bool,
    show_impostors: bool,
    show_dynamic_props: bool,
    scene_revision: u64,
}

#[derive(Debug, Clone, Copy)]
struct TerrainCameraInteraction {
    pan_dx: f32,
    pan_dz: f32,
    yaw_delta: f32,
    pitch_delta: f32,
    zoom_factor: f32,
}

impl Default for TerrainCameraInteraction {
    fn default() -> Self {
        Self {
            pan_dx: 0.0,
            pan_dz: 0.0,
            yaw_delta: 0.0,
            pitch_delta: 0.0,
            zoom_factor: 1.0,
        }
    }
}

struct WorldViewerState {
    area_x: u8,
    area_y: u8,
    sector_x: u8,
    sector_y: u8,
    loaded_cell: Option<HawaiiSectorCell>,
    bank_path: Option<PathBuf>,
    terrain: Option<SectorTerrain>,
    overlay: Option<SectorWorldOverlay>,
    neighbors: Vec<WorldNeighborTerrain>,
    model_meshes: HashMap<u64, WorldModelMesh>,
    unresolved_model_hashes: usize,
    stream_radius: u8,
    auto_stream_radius: bool,
    stream_world_x: f32,
    stream_world_z: f32,
    requested_cell: Option<HawaiiSectorCell>,
    requested_radius: u8,
    stream_generation: u64,
    render_revision: u64,
    stream_pending: bool,
    stream_force: bool,
    queued_stream_force: Option<bool>,
    stream_sender: Sender<WorldStreamResult>,
    stream_receiver: Receiver<WorldStreamResult>,
    textures: Vec<WorldTexturePreview>,
    selected_texture: usize,
    display_mode: WorldDisplayMode,
    texture_zoom: f32,
    terrain_yaw: f32,
    terrain_pitch: f32,
    vertical_exaggeration: f32,
    mesh_step: u32,
    terrain_camera_distance: f32,
    terrain_fov_y_degrees: f32,
    terrain_shader_state: TerrainShaderState,
    show_roads: bool,
    show_road_patches: bool,
    show_tall_grass: bool,
    show_static_props: bool,
    show_impostors: bool,
    show_dynamic_props: bool,
    road_patch_resources: Option<WorldRoadPatchResources>,
    tall_grass_resources: Option<WorldTallGrassResources>,
    error: Option<String>,
    status: String,
}

fn automatic_stream_radius(
    camera_distance: f32,
    fov_y_degrees: f32,
    target_world_x: f32,
    target_world_z: f32,
    center: HawaiiSectorCell,
) -> u8 {
    if camera_distance >= STREAM_RADIUS_TWO_DISTANCE {
        return 2;
    }
    if camera_distance >= STREAM_RADIUS_ONE_DISTANCE {
        return 1;
    }

    let (origin_x, origin_z) = center.world_origin();
    let sector_size = HAWAII_SECTOR_SIZE as f32;
    let local_x = target_world_x - origin_x as f32;
    let local_z = target_world_z - origin_z as f32;
    let edge_margin = local_x
        .min(sector_size - local_x)
        .min(local_z)
        .min(sector_size - local_z);
    let half_fov_tangent = (fov_y_degrees.clamp(10.0, 120.0).to_radians() * 0.5).tan();
    let required_margin = camera_distance * half_fov_tangent + STREAM_EDGE_PADDING;

    if edge_margin < required_margin { 1 } else { 0 }
}

impl WorldViewerState {
    fn new() -> Self {
        let initial_cell = HawaiiSectorCell::new(4, 3, 0, 0).expect("default Hawaii cell is valid");
        let (stream_world_x, stream_world_z) = initial_cell.world_center();
        let (stream_sender, stream_receiver) = mpsc::channel();
        let road_patch_resources = fs::read(ROAD_PATCH_BANK)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                WorldRoadPatchResources::from_bank(&bytes).map_err(|error| error.to_string())
            })
            .map_err(|error| {
                diagnostics::log(&format!("native road-patch resources unavailable: {error}"));
                error
            })
            .ok();
        let tall_grass_resources = fs::read(TALL_GRASS_TEXTURE)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                WorldTallGrassResources::from_texture(&bytes).map_err(|error| error.to_string())
            })
            .map_err(|error| {
                diagnostics::log(&format!("native tall-grass texture unavailable: {error}"));
                error
            })
            .ok();

        Self {
            area_x: initial_cell.area.x,
            area_y: initial_cell.area.y,
            sector_x: initial_cell.x,
            sector_y: initial_cell.y,
            loaded_cell: None,
            bank_path: None,
            terrain: None,
            overlay: None,
            neighbors: Vec::new(),
            model_meshes: HashMap::new(),
            unresolved_model_hashes: 0,
            stream_radius: 1,
            auto_stream_radius: true,
            stream_world_x,
            stream_world_z,
            requested_cell: None,
            requested_radius: 1,
            stream_generation: 0,
            render_revision: 0,
            stream_pending: false,
            stream_force: false,
            queued_stream_force: None,
            stream_sender,
            stream_receiver,
            textures: Vec::new(),
            selected_texture: 0,
            display_mode: WorldDisplayMode::Terrain,
            texture_zoom: 0.5,
            terrain_yaw: 0.75,
            terrain_pitch: -0.85,
            vertical_exaggeration: 1.0,
            mesh_step: 4,
            terrain_camera_distance: 2600.0,
            terrain_fov_y_degrees: 60.0,
            terrain_shader_state: default_weather_shader_state(),
            show_roads: false,
            show_road_patches: true,
            show_tall_grass: true,
            show_static_props: true,
            show_impostors: false,
            show_dynamic_props: false,
            road_patch_resources,
            tall_grass_resources,
            error: None,
            status: "Choose a real sector or move the camera target.".to_owned(),
        }
    }

    fn selected_cell(&self) -> HawaiiSectorCell {
        HawaiiSectorCell::new(self.area_x, self.area_y, self.sector_x, self.sector_y)
            .expect("viewer controls keep Hawaii coordinates in range")
    }

    fn bank_path_for(&self, cell: HawaiiSectorCell) -> PathBuf {
        Path::new(HAWAII_ROOT).join(cell.bank_relative_path())
    }

    fn selected_bank_exists(&self, sector_x: u8, sector_y: u8) -> bool {
        HawaiiSectorCell::new(self.area_x, self.area_y, sector_x, sector_y)
            .is_some_and(|cell| self.bank_path_for(cell).is_file())
    }

    fn set_stream_target_to_selected(&mut self) {
        let cell = self.selected_cell();
        (self.stream_world_x, self.stream_world_z) = cell.world_center();
    }

    fn effective_stream_radius(&self) -> u8 {
        if !self.auto_stream_radius {
            return self.stream_radius;
        }
        let Some(center) =
            HawaiiSectorCell::from_world_position(self.stream_world_x, self.stream_world_z)
        else {
            return self.stream_radius;
        };
        automatic_stream_radius(
            self.terrain_camera_distance,
            self.terrain_fov_y_degrees,
            self.stream_world_x,
            self.stream_world_z,
            center,
        )
    }

    fn request_stream(&mut self, ctx: &egui::Context, force: bool) {
        if self.stream_pending {
            let same_target = HawaiiSectorCell::from_world_position(
                self.stream_world_x, self.stream_world_z,
            ) == self.requested_cell && self.effective_stream_radius() == self.requested_radius;
            if force || !same_target || self.queued_stream_force.is_some() {
                self.queued_stream_force = Some(
                    force || self.stream_force || self.queued_stream_force.unwrap_or(false),
                );
            }
            return;
        }
        let Some(center) =
            HawaiiSectorCell::from_world_position(self.stream_world_x, self.stream_world_z)
        else {
            self.stream_generation = self.stream_generation.wrapping_add(1);
            self.requested_cell = None;
            self.stream_pending = false;
            self.error = Some(format!(
                "camera target X {:.1}, Z {:.1} is outside the Hawaii streaming grid",
                self.stream_world_x, self.stream_world_z
            ));
            return;
        };

        let radius = self.effective_stream_radius();

        if !force && self.requested_cell == Some(center) && self.requested_radius == radius {
            return;
        }

        self.area_x = center.area.x;
        self.area_y = center.area.y;
        self.sector_x = center.x;
        self.sector_y = center.y;
        self.error = None;
        self.stream_generation = self.stream_generation.wrapping_add(1);
        self.requested_cell = Some(center);
        self.requested_radius = radius;
        self.stream_pending = true;
        self.stream_force = force;
        let generation = self.stream_generation;
        let desired = center.neighborhood(radius);
        let already_loaded: Vec<_> = if force {
            Vec::new()
        } else {
            self.loaded_cell
                .into_iter()
                .filter(|_| self.terrain.is_some())
                .chain(self.neighbors.iter().map(|entry| entry.cell))
                .collect()
        };
        let known_model_hashes: HashSet<_> = if force { HashSet::new() }
            else { self.model_meshes.keys().copied().collect() };
        let sender = self.stream_sender.clone();
        let repaint = ctx.clone();
        let root = PathBuf::from(HAWAII_ROOT);

        self.status = format!(
            "streaming radius {radius} around area ({}, {}) / sector ({}, {})…",
            center.area.x, center.area.y, center.x, center.y
        );

        thread::spawn(move || {
            let result = (|| -> Result<WorldStreamPayload, String> {
                let ground_path = root.join("CommonWorld.bnk");
                let ground_bytes = fs::read(&ground_path).map_err(|error| error.to_string())?;
                let common_models = WorldModelSet::from_common_world_bank(&ground_bytes)
                    .map_err(|error| format!("{}: {error}", ground_path.display()))?;
                let mut available = Vec::new();
                let mut loaded = Vec::new();
                let mut models = Vec::new();
                let mut resolved_hashes = HashSet::new();
                let mut unresolved_hashes = HashSet::new();

                for cell in desired {
                    let path = root.join(cell.bank_relative_path());
                    if !path.is_file() {
                        continue;
                    }
                    available.push(cell);
                    if already_loaded.contains(&cell) {
                        continue;
                    }

                    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
                    let terrain = SectorTerrain::parse_bank_with_ground_bank(&bytes, &ground_bytes)
                        .map_err(|error| format!("{}: {error}", path.display()))?;
                    let mut overlay = SectorWorldOverlay::parse_bank(cell, &bytes)
                        .map_err(|error| format!("{}: {error}", path.display()))?;
                    let local_models = WorldModelSet::from_sector_bank(&bytes)
                        .map_err(|error| format!("{}: {error}", path.display()))?;

                    if let Some(common_models) = common_models.as_ref() {
                        for model in &mut overlay.static_models {
                            let texture_hashes: HashSet<_> = model
                                .primitives
                                .iter()
                                .filter_map(|primitive| primitive.material.as_ref())
                                .filter_map(|material| material.texture_hash)
                                .collect();
                            for texture_hash in texture_hashes {
                                if model
                                    .textures
                                    .iter()
                                    .any(|texture| texture.bitmap_hash == texture_hash)
                                {
                                    continue;
                                }
                                if let Some(texture) =
                                    common_models.texture_for_hash(texture_hash).map_err(
                                        |error| format!("{}: {error}", ground_path.display()),
                                    )?
                                {
                                    model.textures.push(texture);
                                }
                            }
                        }
                    }

                    for placement in overlay.placements.iter().filter(|placement| {
                        placement.is_retail_render_candidate()
                            && matches!(
                                placement.class,
                                WorldPlacementClass::Impostor | WorldPlacementClass::DynamicProp
                            )
                    }) {
                        let hash = placement.template_hash;
                        if known_model_hashes.contains(&hash) || resolved_hashes.contains(&hash) {
                            continue;
                        }

                        let common_mesh = match common_models.as_ref() {
                            Some(model_set) => model_set
                                .mesh_for_instance(hash)
                                .map_err(|error| format!("{}: {error}", ground_path.display()))?,
                            None => None,
                        };
                        let mesh = match common_mesh {
                            Some(mesh) => Some(mesh),
                            None => match local_models.as_ref() {
                                Some(model_set) => model_set
                                    .mesh_for_instance(hash)
                                    .map_err(|error| format!("{}: {error}", path.display()))?,
                                None => None,
                            },
                        };

                        if let Some(mesh) = mesh {
                            resolved_hashes.insert(hash);
                            unresolved_hashes.remove(&hash);
                            models.push(mesh);
                        } else {
                            unresolved_hashes.insert(hash);
                        }
                    }

                    loaded.push(WorldNeighborTerrain {
                        cell,
                        terrain,
                        overlay,
                    });
                }

                if !available.contains(&center) {
                    return Err(format!(
                        "sector bank does not exist: {}",
                        root.join(center.bank_relative_path()).display()
                    ));
                }

                Ok(WorldStreamPayload {
                    center,
                    desired: available,
                    loaded,
                    models,
                    unresolved_model_hashes: unresolved_hashes.len(),
                    replace_existing: force,
                })
            })();

            diagnostics::log(&format!(
                "stream worker finished generation={generation} success={}",
                result.is_ok()
            ));
            let _ = sender.send(WorldStreamResult { generation, result });
            repaint.request_repaint();
        });
    }

    fn poll_stream(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.stream_receiver.try_recv() {
            if message.generation != self.stream_generation {
                continue;
            }
            self.stream_pending = false;
            self.stream_force = false;
            if let Some(force) = self.queued_stream_force.take() {
                // Coalesce queued changes into the latest target; never overlap workers.
                self.requested_cell = None;
                self.request_stream(ctx, force);
                continue;
            }
            let payload = match message.result {
                Ok(payload) => payload,
                Err(error) => {
                    self.error = Some(error);
                    continue;
                }
            };

            diagnostics::log(&format!(
                "applying stream result generation={} sectors={} templates={} unresolved={}",
                message.generation,
                payload.desired.len(),
                payload.models.len(),
                payload.unresolved_model_hashes
            ));
            let loaded_new = payload.loaded.len();
            let new_models = payload.models.len();
            let center_available = payload.loaded.iter().any(|entry| entry.cell == payload.center)
                || (!payload.replace_existing && (
                    (self.loaded_cell == Some(payload.center) && self.terrain.is_some() && self.overlay.is_some())
                    || self.neighbors.iter().any(|entry| entry.cell == payload.center)
                ));
            if !center_available {
                self.error = Some("stream result is missing its center sector".to_owned());
                continue;
            }
            if payload.replace_existing { self.model_meshes.clear(); }
            for model in payload.models {
                self.model_meshes
                    .entry(model.template_hash)
                    .or_insert(model);
            }

            let mut cache = std::mem::take(&mut self.neighbors);
            if payload.replace_existing {
                self.loaded_cell = None;
                self.terrain = None;
                self.overlay = None;
                cache.clear();
            } else if let (Some(previous_cell), Some(previous_terrain), Some(previous_overlay)) = (
                self.loaded_cell.take(),
                self.terrain.take(),
                self.overlay.take(),
            ) {
                cache.push(WorldNeighborTerrain {
                    cell: previous_cell,
                    terrain: previous_terrain,
                    overlay: previous_overlay,
                });
            }
            cache.extend(payload.loaded);

            let Some(center_index) = cache.iter().position(|entry| entry.cell == payload.center)
            else {
                self.error = Some("stream result is missing its center sector".to_owned());
                continue;
            };
            let center = cache.swap_remove(center_index);
            let terrain = center.terrain;
            let overlay = center.overlay;

            let mut neighbors = Vec::with_capacity(payload.desired.len().saturating_sub(1));
            for target in payload
                .desired
                .iter()
                .copied()
                .filter(|target| *target != payload.center)
            {
                if let Some(index) = cache.iter().position(|entry| entry.cell == target) {
                    neighbors.push(cache.swap_remove(index));
                }
            }

            let evicted = cache.len();
            let reused = payload.desired.len().saturating_sub(loaded_new);
            self.textures = world_texture_previews(ctx, payload.center, &terrain);
            self.selected_texture = 0;
            self.loaded_cell = Some(payload.center);
            self.bank_path = Some(self.bank_path_for(payload.center));
            self.terrain = Some(terrain);
            self.overlay = Some(overlay);
            self.neighbors = neighbors;
            let active_hashes: HashSet<_> = self.overlay.iter()
                .chain(self.neighbors.iter().map(|entry| &entry.overlay))
                .flat_map(|overlay| &overlay.placements)
                .filter(|placement| placement.is_retail_render_candidate()
                    && matches!(placement.class, WorldPlacementClass::Impostor | WorldPlacementClass::DynamicProp))
                .map(|placement| placement.template_hash)
                .collect();
            self.unresolved_model_hashes = active_hashes.iter()
                .filter(|&&hash| !self.model_meshes.contains_key(&hash)).count();
            self.model_meshes.retain(|hash, _| active_hashes.contains(hash));
            self.render_revision = self.render_revision.wrapping_add(1);
            self.status = format!(
                "radius {} · {} streamed sectors · {} reused · {} loaded · {} evicted · async · {} model templates cached (+{}) · {} unresolved",
                self.requested_radius,
                payload.desired.len(),
                reused,
                loaded_new,
                evicted,
                self.model_meshes.len(),
                new_models,
                self.unresolved_model_hashes
            );
        }

        if self.stream_pending {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
}

struct ProceduralPreview {
    recipe: TextureRecipe,
    center: WorldChunk,
    generated: Option<GeneratedTexture>,
    texture: Option<egui::TextureHandle>,
    zoom: f32,
    show_boundaries: bool,
    dirty: bool,
    status: String,
}

impl ProceduralPreview {
    fn new(ctx: &egui::Context) -> Self {
        let recipe = TextureRecipe {
            texels_per_chunk: 256,
            ..TextureRecipe::default()
        };

        let mut state = Self {
            recipe,
            center: WorldChunk { x: 0, y: 0 },
            generated: None,
            texture: None,
            zoom: 1.0,
            show_boundaries: true,
            dirty: false,
            status: String::new(),
        };
        state.regenerate(ctx);
        state
    }

    fn regenerate(&mut self, ctx: &egui::Context) {
        let started = Instant::now();
        let generated = generate_asphalt_region(&self.recipe, self.center, PREVIEW_RADIUS);
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [generated.width as usize, generated.height as usize],
            &generated.rgba,
        );
        self.texture = Some(ctx.load_texture(
            "procedural-asphalt-preview",
            image,
            egui::TextureOptions::LINEAR,
        ));
        self.dirty = false;
        self.status = format!(
            "{}x{} generated in {:.1} ms",
            generated.width,
            generated.height,
            started.elapsed().as_secs_f64() * 1000.0
        );
        self.generated = Some(generated);
    }

    fn save_png(&mut self) -> Result<PathBuf, String> {
        if self.dirty {
            return Err("settings changed; regenerate before saving".to_owned());
        }
        let Some(generated) = &self.generated else {
            return Err("nothing generated yet".to_owned());
        };

        let output_dir = Path::new("assets").join("generated").join("previews");
        fs::create_dir_all(&output_dir).map_err(|error| error.to_string())?;
        let output = output_dir.join(format!(
            "asphalt-v{}-seed{:016x}-x{}-y{}-{}px.png",
            self.recipe.version,
            self.recipe.world_seed,
            self.center.x,
            self.center.y,
            self.recipe.texels_per_chunk
        ));

        let file = fs::File::create(&output).map_err(|error| error.to_string())?;
        let writer = BufWriter::new(file);
        let mut encoder = png::Encoder::new(writer, generated.width, generated.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .and_then(|mut png| png.write_image_data(&generated.rgba))
            .map_err(|error| error.to_string())?;

        Ok(output)
    }
}

struct TextureViewerApp {
    mode: ViewMode,
    path: String,
    loaded_path: Option<String>,
    metadata: Option<TextureMetadata>,
    loaded: Option<LoadedTexture>,
    texture: Option<egui::TextureHandle>,
    channel: TextureChannel,
    zoom: f32,
    checkerboard: bool,
    error: Option<String>,
    procedural: ProceduralPreview,
    world: WorldViewerState,
    retail_engine: RetailEngineState,
    terrain_renderer: Arc<TerrainWgpuRenderer>,
}

impl TextureViewerApp {
    fn new(cc: &eframe::CreationContext<'_>, initial_path: String) -> Self {
        let render_state = cc
            .wgpu_render_state
            .as_ref()
            .expect("SunTDU Asset Lab requires the wgpu renderer");
        let terrain_renderer = Arc::new(TerrainWgpuRenderer::new(render_state));
        let mut app = Self {
            mode: ViewMode::Procedural,
            path: initial_path,
            loaded_path: None,
            metadata: None,
            loaded: None,
            texture: None,
            channel: TextureChannel::Color,
            zoom: 2.0,
            checkerboard: true,
            error: None,
            procedural: ProceduralPreview::new(&cc.egui_ctx),
            world: WorldViewerState::new(),
            retail_engine: RetailEngineState::new(),
            terrain_renderer,
        };

        if Path::new(&app.path).is_file() {
            app.load_tdu_texture(&cc.egui_ctx);
        }
        app
    }

    fn load_tdu_texture(&mut self, ctx: &egui::Context) {
        self.error = None;
        self.texture = None;
        self.metadata = None;
        self.loaded = None;
        self.loaded_path = None;

        let result = (|| -> Result<(), String> {
            let bytes = fs::read(&self.path).map_err(|error| error.to_string())?;
            let texture = Texture2Db::parse(&bytes).map_err(|error| error.to_string())?;
            let rgba = texture
                .decode_base_rgba8()
                .map_err(|error| error.to_string())?;

            self.metadata = Some(TextureMetadata {
                name: texture.name.clone(),
                width: texture.width,
                height: texture.height,
                mip_count: texture.mip_count,
                compression: texture.compression,
            });
            self.loaded = Some(LoadedTexture {
                rgba,
                width: texture.width,
                height: texture.height,
            });
            self.loaded_path = Some(self.path.clone());
            self.refresh_tdu_texture(ctx);
            Ok(())
        })();

        if let Err(error) = result {
            self.error = Some(error);
        }
    }

    fn refresh_tdu_texture(&mut self, ctx: &egui::Context) {
        let Some(loaded) = &self.loaded else {
            return;
        };

        let pixels = match self.channel {
            TextureChannel::Color => loaded.rgba.clone(),
            TextureChannel::Alpha => {
                let mut alpha = Vec::with_capacity(loaded.rgba.len());
                for pixel in loaded.rgba.chunks_exact(4) {
                    alpha.extend_from_slice(&[pixel[3], pixel[3], pixel[3], 255]);
                }
                alpha
            }
        };

        let image = egui::ColorImage::from_rgba_unmultiplied(
            [loaded.width as usize, loaded.height as usize],
            &pixels,
        );
        self.texture =
            Some(ctx.load_texture("tdu-texture-preview", image, egui::TextureOptions::NEAREST));
    }

    fn retail_engine_ui(&mut self, ctx: &egui::Context) {
        if self.retail_engine.is_active() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        egui::SidePanel::left("retail_engine_controls")
            .resizable(true)
            .default_width(330.0)
            .show(ctx, |ui| {
                ui.heading("Retail Engine");
                ui.label("The viewer starts retail TDU in its native Sandbox world mode and composes the real Direct3D9 output here.");
                ui.separator();

                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.retail_engine.is_active(),
                            egui::Button::new("Start TDU"),
                        )
                        .clicked()
                    {
                        self.retail_engine.start();
                    }
                    if ui
                        .add_enabled(
                            self.retail_engine.is_active(),
                            egui::Button::new("Close TDU"),
                        )
                        .clicked()
                    {
                        self.retail_engine.request_close();
                    }
                });

                if self.retail_engine.is_active()
                    && ui.button("Force stop owned process").clicked()
                {
                    self.retail_engine.force_stop();
                }

                ui.separator();
                ui.label(format!("Status: {}", self.retail_engine.status_text()));
                if let Some(pid) = self.retail_engine.pid() {
                    ui.label(format!("PID: {pid}"));
                }
                ui.label(format!(
                    "Composed: {}",
                    if self.retail_engine.is_embedded() {
                        "yes"
                    } else {
                        "no"
                    }
                ));

                if self.retail_engine.is_active() {
                    ui.separator();
                    ui.strong("World camera");
                    let mut speed = self.retail_engine.camera_move_speed();
                    if ui
                        .add(
                            egui::Slider::new(&mut speed, 1.0..=2_000.0)
                                .logarithmic(true)
                                .text("speed"),
                        )
                        .changed()
                    {
                        self.retail_engine.set_camera_move_speed(speed);
                    }
                    let position = self.retail_engine.camera_position();
                    ui.monospace(format!(
                        "X {:.1} Y {:.1} Z {:.1}",
                        position[0], position[1], position[2]
                    ));
                    if ui.button("Reset overlook camera").clicked() {
                        self.retail_engine.reset_camera();
                    }
                    ui.small(
                        "Viewport: RMB-drag look; W/S forward/back; A/D strafe; Q/E down/up; Shift = 4x.",
                    );
                    ui.small("Map: marker = camera, arrow = look direction, LMB = safe teleport.");
                    ui.small(
                        "Terrain guard keeps the retail camera at least 1.5 m above the sector heightmap.",
                    );
                    if let Some(error) = self.retail_engine.ground_safety_error() {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            format!("Ground guard blocked movement: {error}"),
                        );
                    }
                }

                if let Some(error) = self.retail_engine.error_text() {
                    ui.separator();
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }

                ui.separator();
                ui.small("Start TDU builds and installs the temporary x86 SunTDU runtime proxy, requests native Sandbox world mode, and owns only the child process it starts.");
                ui.small("Close TDU posts WM_CLOSE. Force stop is explicit and only targets the owned child process.");
            });

        if self.retail_engine.is_active() {
            egui::SidePanel::right("retail_engine_minimap")
                .resizable(false)
                .default_width(270.0)
                .show(ctx, |ui| {
                    ui.heading("World map");
                    ui.small("LMB anywhere on loaded terrain to teleport.");

                    let map_width = ui.available_width().clamp(160.0, 260.0);
                    let map_height = map_width * RETAIL_WORLD_DEPTH / RETAIL_WORLD_WIDTH;
                    let (minimap_rect, minimap_response) = ui.allocate_exact_size(
                        egui::vec2(map_width, map_height),
                        egui::Sense::click(),
                    );

                    let painter = ui.painter();
                    painter.rect_filled(minimap_rect, 5.0, egui::Color32::from_black_alpha(220));

                    let world_to_map = |world_x: f32, world_z: f32| {
                        egui::pos2(
                            minimap_rect.left()
                                + (world_x / RETAIL_WORLD_WIDTH).clamp(0.0, 1.0)
                                    * minimap_rect.width(),
                            minimap_rect.top()
                                + (world_z / RETAIL_WORLD_DEPTH).clamp(0.0, 1.0)
                                    * minimap_rect.height(),
                        )
                    };

                    for cell in self.retail_engine.minimap_cells() {
                        let (world_x, world_z) = cell.world_origin();
                        let min = world_to_map(world_x as f32, world_z as f32);
                        let max = world_to_map(
                            world_x as f32 + HAWAII_SECTOR_SIZE as f32,
                            world_z as f32 + HAWAII_SECTOR_SIZE as f32,
                        );
                        let cell_rect = egui::Rect::from_min_max(min, max).intersect(minimap_rect);
                        if cell_rect.is_positive() {
                            painter.rect_filled(cell_rect, 0.0, egui::Color32::from_gray(72));
                        }
                    }

                    let area_width = HAWAII_SECTOR_COLUMNS as f32 * HAWAII_SECTOR_SIZE as f32;
                    let area_depth = HAWAII_SECTOR_ROWS as f32 * HAWAII_SECTOR_SIZE as f32;
                    let grid_stroke = egui::Stroke::new(1.0, egui::Color32::from_gray(110));
                    for area_x in 1..HAWAII_AREA_COLUMNS {
                        let x = world_to_map(area_x as f32 * area_width, 0.0).x;
                        painter.line_segment(
                            [
                                egui::pos2(x, minimap_rect.top()),
                                egui::pos2(x, minimap_rect.bottom()),
                            ],
                            grid_stroke,
                        );
                    }
                    for area_y in 1..HAWAII_AREA_ROWS {
                        let y = world_to_map(0.0, area_y as f32 * area_depth).y;
                        painter.line_segment(
                            [
                                egui::pos2(minimap_rect.left(), y),
                                egui::pos2(minimap_rect.right(), y),
                            ],
                            grid_stroke,
                        );
                    }

                    let camera = self.retail_engine.camera_position();
                    let camera_pos = world_to_map(camera[0], camera[2]);
                    painter.circle_filled(camera_pos, 4.5, egui::Color32::from_rgb(255, 220, 70));

                    let yaw = self.retail_engine.camera_yaw();
                    let direction = egui::vec2(yaw.sin(), -yaw.cos());
                    let arrow_tip = camera_pos + direction * 20.0;
                    let arrow_stroke = egui::Stroke::new(2.0, egui::Color32::WHITE);
                    painter.line_segment([camera_pos, arrow_tip], arrow_stroke);
                    let wing = egui::vec2(-direction.y, direction.x) * 5.0;
                    painter.line_segment(
                        [arrow_tip, arrow_tip - direction * 7.0 + wing],
                        arrow_stroke,
                    );
                    painter.line_segment(
                        [arrow_tip, arrow_tip - direction * 7.0 - wing],
                        arrow_stroke,
                    );

                    let border = egui::Stroke::new(1.0, egui::Color32::from_gray(175));
                    painter
                        .line_segment([minimap_rect.left_top(), minimap_rect.right_top()], border);
                    painter.line_segment(
                        [minimap_rect.right_top(), minimap_rect.right_bottom()],
                        border,
                    );
                    painter.line_segment(
                        [minimap_rect.right_bottom(), minimap_rect.left_bottom()],
                        border,
                    );
                    painter.line_segment(
                        [minimap_rect.left_bottom(), minimap_rect.left_top()],
                        border,
                    );

                    if let Some(pointer) = minimap_response.hover_pos() {
                        let u = ((pointer.x - minimap_rect.left()) / minimap_rect.width())
                            .clamp(0.0, 1.0);
                        let v = ((pointer.y - minimap_rect.top()) / minimap_rect.height())
                            .clamp(0.0, 1.0);
                        let world_x = u * RETAIL_WORLD_WIDTH;
                        let world_z = v * RETAIL_WORLD_DEPTH;
                        ui.monospace(format!("Target X {world_x:.0}  Z {world_z:.0}"));

                        if minimap_response.clicked() {
                            let _ = self.retail_engine.teleport_camera(world_x, world_z);
                        }
                    } else {
                        ui.monospace(format!("Camera X {:.0}  Z {:.0}", camera[0], camera[2]));
                    }
                });
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            let rect = ui.max_rect();
            let response = ui.interact(
                rect,
                ui.id().with("retail_world_camera_surface"),
                egui::Sense::click_and_drag(),
            );
            let pixels_per_point = ctx.pixels_per_point();
            let min_x = (rect.min.x * pixels_per_point).round() as i32;
            let min_y = (rect.min.y * pixels_per_point).round() as i32;
            let max_x = (rect.max.x * pixels_per_point).round() as i32;
            let max_y = (rect.max.y * pixels_per_point).round() as i32;
            self.retail_engine.update_host(HostRect::new(
                min_x,
                min_y,
                max_x - min_x,
                max_y - min_y,
            ));

            if self.retail_engine.is_embedded() && response.hovered() {
                let pointer_delta = ui.input(|input| input.pointer.delta());
                let look_delta = if response.dragged_by(egui::PointerButton::Secondary) {
                    [pointer_delta.x, pointer_delta.y]
                } else {
                    [0.0, 0.0]
                };
                let (delta_seconds, strafe, vertical, forward, fast) = ui.input(|input| {
                    (
                        input.stable_dt,
                        (input.key_down(egui::Key::D) as i8 - input.key_down(egui::Key::A) as i8)
                            as f32,
                        (input.key_down(egui::Key::E) as i8 - input.key_down(egui::Key::Q) as i8)
                            as f32,
                        (input.key_down(egui::Key::W) as i8 - input.key_down(egui::Key::S) as i8)
                            as f32,
                        input.modifiers.shift,
                    )
                });
                self.retail_engine.update_camera_input(
                    delta_seconds,
                    strafe,
                    vertical,
                    forward,
                    look_delta,
                    fast,
                );
            }

            if !self.retail_engine.is_embedded() {
                ui.centered_and_justified(|ui| {
                    ui.vertical_centered(|ui| {
                        ui.heading("Retail TDU world view is not attached");
                        ui.label(format!("Status: {}", self.retail_engine.status_text()));

                        if let Some(error) = self.retail_engine.error_text() {
                            ui.add_space(6.0);
                            ui.colored_label(ui.visuals().error_fg_color, error);
                        } else if self.retail_engine.is_active() {
                            ui.label("Waiting for the retail TDU window...");
                        } else {
                            ui.label("Press Start TDU in the left panel.");
                        }
                    });
                });
            }
        });
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.mode, ViewMode::Procedural, "Procedural lab");
                ui.selectable_value(&mut self.mode, ViewMode::TduTexture, "TDU .2DB");
                ui.selectable_value(&mut self.mode, ViewMode::World, "World");
                ui.selectable_value(&mut self.mode, ViewMode::RetailEngine, "Retail Engine");
                ui.separator();
                ui.label("SunTDU Asset Lab");
            });
        });
    }

    fn procedural_ui(&mut self, ctx: &egui::Context) {
        let mut settings_changed = false;
        let mut regenerate_now = false;

        egui::SidePanel::left("procedural_controls")
            .resizable(true)
            .default_width(310.0)
            .show(ctx, |ui| {
                ui.heading("Asphalt recipe");
                ui.label("Continuous world-space fields + scattered stone aggregate + sparse branched cracks.");
                ui.separator();

                ui.label("World seed");
                settings_changed |= ui
                    .add(egui::DragValue::new(&mut self.procedural.recipe.world_seed).speed(1.0))
                    .changed();

                ui.horizontal(|ui| {
                    ui.label("Center chunk");
                    settings_changed |= ui
                        .add(egui::DragValue::new(&mut self.procedural.center.x))
                        .changed();
                    settings_changed |= ui
                        .add(egui::DragValue::new(&mut self.procedural.center.y))
                        .changed();
                });

                ui.horizontal(|ui| {
                    ui.label("Resolution");
                    egui::ComboBox::from_id_salt("proc_resolution")
                        .selected_text(format!(
                            "{} px/chunk",
                            self.procedural.recipe.texels_per_chunk
                        ))
                        .show_ui(ui, |ui| {
                            for size in [128, 256, 512, 1024] {
                                settings_changed |= ui
                                    .selectable_value(
                                        &mut self.procedural.recipe.texels_per_chunk,
                                        size,
                                        format!("{size}"),
                                    )
                                    .changed();
                            }
                        });
                });

                ui.separator();
                settings_changed |= ui
                    .add(
                        egui::Slider::new(
                            &mut self.procedural.recipe.aggregate_strength,
                            0.70..=1.0,
                        )
                        .text("Aggregate grains"),
    )
    .changed();
settings_changed |= ui
    .add(
        egui::Slider::new(&mut self.procedural.recipe.asphalt_tone, 0.0..=1.0)
            .text("Road tone (light to dark)"),
                    )
                    .changed();
                settings_changed |= ui
                    .add(
                        egui::Slider::new(&mut self.procedural.recipe.macro_strength, 0.0..=0.30)
                            .text("Macro variation"),
                    )
                    .changed();
                settings_changed |= ui
                    .add(
                        egui::Slider::new(&mut self.procedural.recipe.dirt_strength, 0.0..=0.40)
                            .text("Dirt"),
                    )
                    .changed();
                settings_changed |= ui
                    .add(
                        egui::Slider::new(&mut self.procedural.recipe.crack_strength, 0.25..=0.50)
                            .text("Crack darkness"),
                    )
                    .changed();
settings_changed |= ui
    .add(
        egui::Slider::new(&mut self.procedural.recipe.crack_coverage, 0.0..=1.0)
            .text("Crack zones"),
    )
    .changed();
settings_changed |= ui
    .add(
        egui::Slider::new(&mut self.procedural.recipe.crack_density, 0.0..=1.0)
            .text("Crack density"),
    )
    .changed();
ui.add_space(0.0);

                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Regenerate").clicked() {
                        regenerate_now = true;
                    }
                    if ui.button("Next seed").clicked() {
                        self.procedural.recipe.world_seed =
                            self.procedural.recipe.world_seed.wrapping_add(1);
                        regenerate_now = true;
                    }
                });

                ui.horizontal(|ui| {
                    ui.label("Zoom");
                    ui.add(egui::Slider::new(&mut self.procedural.zoom, 0.1..=4.0));
                });
                ui.checkbox(
                    &mut self.procedural.show_boundaries,
                    "Show chunk boundaries",
                );

                if ui.button("Save preview PNG").clicked() {
                    self.procedural.status = match self.procedural.save_png() {
                        Ok(path) => format!("saved {}", path.display()),
                        Err(error) => format!("save failed: {error}"),
                    };
                }

                ui.separator();
                ui.label(&self.procedural.status);

                let center_seed = chunk_seed(&self.procedural.recipe, self.procedural.center);
                let cache_key = chunk_cache_key(&self.procedural.recipe, self.procedural.center);
                ui.monospace(format!("center seed: {center_seed:016x}"));
                ui.monospace(format!("cache key:  {cache_key:016x}"));

                ui.collapsing("3x3 chunk seeds", |ui| {
                    egui::Grid::new("chunk_seed_grid").show(ui, |ui| {
                        for dy in -1..=1 {
                            for dx in -1..=1 {
                                let chunk = WorldChunk {
                                    x: self.procedural.center.x + dx,
                                    y: self.procedural.center.y + dy,
                                };
                                ui.monospace(format!(
                                    "({:+},{:+}) {:08x}",
                                    chunk.x,
                                    chunk.y,
                                    chunk_seed(&self.procedural.recipe, chunk) as u32
                                ));
                            }
                            ui.end_row();
                        }
                    });
                });
            });

        if settings_changed {
            self.procedural.dirty = true;
            self.procedural.status = "settings changed; press Regenerate".to_owned();
        }
        if regenerate_now {
            self.procedural.regenerate(ctx);
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.label(
                "The image is one continuous 3x3 region. Grid lines only mark chunk boundaries.",
            );
            ui.separator();

            if let (Some(texture), Some(generated)) =
                (&self.procedural.texture, &self.procedural.generated)
            {
                show_image(
                    ui,
                    texture,
                    generated.width,
                    generated.height,
                    self.procedural.zoom,
                    false,
                    self.procedural
                        .show_boundaries
                        .then_some(self.procedural.recipe.texels_per_chunk),
                );
            }
        });
    }

    fn tdu_texture_ui(&mut self, ctx: &egui::Context) {
        let mut load_requested = false;
        let mut channel_changed = false;

        egui::TopBottomPanel::top("texture_toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("2DB file:");
                let response = ui.text_edit_singleline(&mut self.path);
                if ui.button("Load").clicked()
                    || (response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                {
                    load_requested = true;
                }
            });

            ui.horizontal(|ui| {
                channel_changed |= ui
                    .selectable_value(&mut self.channel, TextureChannel::Color, "RGBA")
                    .changed();
                channel_changed |= ui
                    .selectable_value(&mut self.channel, TextureChannel::Alpha, "Alpha")
                    .changed();
                ui.checkbox(&mut self.checkerboard, "Checkerboard");
                ui.separator();
                if ui.button("100%").clicked() {
                    self.zoom = 1.0;
                }
                if ui.button("200%").clicked() {
                    self.zoom = 2.0;
                }
                if ui.button("400%").clicked() {
                    self.zoom = 4.0;
                }
                ui.add(egui::Slider::new(&mut self.zoom, 0.25..=8.0).text("Zoom"));
            });
        });

        if load_requested {
            self.load_tdu_texture(ctx);
        } else if channel_changed {
            self.refresh_tdu_texture(ctx);
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
                ui.separator();
            }

            if let Some(metadata) = &self.metadata {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&metadata.name);
                    ui.label(format!(
                        "{}x{} · {} mips · {}",
                        metadata.width, metadata.height, metadata.mip_count, metadata.compression
                    ));
                    if let Some(path) = &self.loaded_path {
                        ui.label(path);
                    }
                });
                ui.separator();
            }

            if let (Some(texture), Some(loaded)) = (&self.texture, &self.loaded) {
                show_image(
                    ui,
                    texture,
                    u32::from(loaded.width),
                    u32::from(loaded.height),
                    self.zoom,
                    self.checkerboard,
                    None,
                );
            } else if self.error.is_none() {
                ui.label("Enter a TDU .2DB path and press Load.");
            }
        });
    }

    fn world_ui(&mut self, ctx: &egui::Context) {
        self.world.poll_stream(ctx);
        if self.world.requested_cell.is_none()
            && self.world.loaded_cell.is_none()
            && !self.world.stream_pending
        {
            self.world.request_stream(ctx, false);
        }

        let mut stream_request = false;
        let mut jump_to_selected = false;
        let mut force_reload = false;

        egui::SidePanel::left("world_controls")
        .resizable(true)
        .default_width(340.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.heading("Hawaii world");
            ui.label("Real TDU 1.66A heightmap terrain with camera-driven async streaming.");
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("Browse area");
                ui.add(
                    egui::Slider::new(&mut self.world.area_x, 0..=HAWAII_AREA_COLUMNS - 1)
                        .text("X"),
                );
                ui.add(
                    egui::Slider::new(&mut self.world.area_y, 0..=HAWAII_AREA_ROWS - 1)
                        .text("Y"),
                );
            });

            let selected = self.world.selected_cell();
            let (selected_world_x, selected_world_z) = selected.world_origin();
            ui.label(format!(
                "Selected: area ({}, {}) / sector ({}, {}) · origin X {selected_world_x}, Z {selected_world_z}",
                selected.area.x, selected.area.y, selected.x, selected.y
            ));
            ui.separator();

            ui.label("Camera / streaming target");
            let camera_changed = ui
                .horizontal(|ui| {
                    let x = ui.add(
                        egui::DragValue::new(&mut self.world.stream_world_x)
                            .speed(24.0)
                            .prefix("X "),
                    );
                    let z = ui.add(
                        egui::DragValue::new(&mut self.world.stream_world_z)
                            .speed(24.0)
                            .prefix("Z "),
                    );
                    x.changed() || z.changed()
                })
                .inner;
            if camera_changed {
                stream_request = true;
            }

            if let Some(camera_cell) = HawaiiSectorCell::from_world_position(
                self.world.stream_world_x,
                self.world.stream_world_z,
            ) {
                ui.label(format!(
                    "Stream cell: area ({}, {}) / sector ({}, {})",
                    camera_cell.area.x, camera_cell.area.y, camera_cell.x, camera_cell.y
                ));
            } else {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    "Camera target is outside the Hawaii grid.",
                );
            }

            ui.separator();
            ui.label("Sector banks in browsed area");
            egui::Grid::new("world_sector_grid")
                .spacing([4.0, 4.0])
                .show(ui, |ui| {
                    for sector_y in 0..HAWAII_SECTOR_ROWS {
                        for sector_x in 0..HAWAII_SECTOR_COLUMNS {
                            let exists = self.world.selected_bank_exists(sector_x, sector_y);
                            let selected = self.world.sector_x == sector_x
                                && self.world.sector_y == sector_y;
                            let label = if exists {
                                format!("{sector_x},{sector_y}")
                            } else {
                                "·".to_owned()
                            };
                            let response = ui.add_enabled(
                                exists,
                                egui::Button::new(label).selected(selected),
                            );
                            if response.clicked() {
                                self.world.sector_x = sector_x;
                                self.world.sector_y = sector_y;
                                jump_to_selected = true;
                            }
                        }
                        ui.end_row();
                    }
                });

        ui.add_space(6.0);
        let auto_radius_changed = ui
            .checkbox(
                &mut self.world.auto_stream_radius,
                "Auto stream radius from camera / view",
            )
            .changed();
        let manual_radius_changed = ui
            .add_enabled(
                !self.world.auto_stream_radius,
                egui::Slider::new(&mut self.world.stream_radius, 0..=2)
                    .text("Stream radius"),
            )
            .changed();
        let effective_radius = self.world.effective_stream_radius();
        ui.small(format!(
            "Effective radius {effective_radius} · auto expands with distance and sector-edge proximity"
        ));
        if auto_radius_changed || manual_radius_changed {
            stream_request = true;
        }
            ui.horizontal(|ui| {
                if ui.button("Focus selected").clicked() {
                    jump_to_selected = true;
                }
                if ui.button("Reload stream").clicked() {
                    force_reload = true;
                }
                if self.world.stream_pending {
                    ui.spinner();
                }
            });

            ui.separator();
            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut self.world.display_mode,
                    WorldDisplayMode::Terrain,
                    "Terrain",
                );
                ui.selectable_value(
                    &mut self.world.display_mode,
                    WorldDisplayMode::Texture,
                    "Textures",
                );
            });

            match self.world.display_mode {
                WorldDisplayMode::Terrain => {
                    ui.add(
                        egui::Slider::new(
                            &mut self.world.terrain_yaw,
                            -std::f32::consts::PI..=std::f32::consts::PI,
                        )
                        .text("TDU yaw"),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.world.terrain_pitch, -1.50..=-0.05)
                            .text("TDU pitch (down < 0)"),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.world.vertical_exaggeration, 0.25..=4.0)
                            .text("Vertical"),
                    );
                    ui.add(
                        egui::Slider::new(&mut self.world.mesh_step, 1..=16)
                            .text("Mesh step"),
                    );
                    ui.small("wgpu depth-tested triangle renderer");
                    ui.separator();
                    ui.label("World overlays");
ui.checkbox(&mut self.world.show_road_patches, "Native road detail patches");
ui.checkbox(&mut self.world.show_tall_grass, "Native tall grass");
ui.checkbox(&mut self.world.show_roads, "SR20 physics corridor (debug)");
ui.small("SR20 is physics road-ground data, not the retail visual pavement.");
ui.checkbox(&mut self.world.show_static_props, "Static scenaric markers");
                    ui.checkbox(
                        &mut self.world.show_impostors,
                        "Vegetation / impostor models",
                    );
                    ui.checkbox(
                        &mut self.world.show_dynamic_props,
                        "Dynamic prop models",
                    );
        if ui
            .add(
                egui::Slider::new(&mut self.world.terrain_camera_distance, MIN_CAMERA_DISTANCE..=MAX_CAMERA_DISTANCE)
                    .logarithmic(true)
                    .text("Camera distance"),
            )
            .changed()
            && self.world.auto_stream_radius
        {
            stream_request = true;
        }
        if ui
            .add(
                egui::Slider::new(&mut self.world.terrain_fov_y_degrees, 25.0..=100.0)
                    .text("Vertical FOV"),
            )
            .changed()
            && self.world.auto_stream_radius
        {
            stream_request = true;
        }
        ui.small("Left drag: pan · Right drag: orbit · Mouse wheel: zoom");
        if self.world.terrain_camera_distance < CLOSE_UP_CAMERA_DISTANCE {
            ui.small("Close-up forces terrain mesh step 1; auto streaming expands near sector edges.");
        }

                    ui.collapsing("Retail shader state", |ui| {
                        ui.label("Initialized from the TDU Weather.ini DEFAULT preset.");
                        if ui.button("Reset Weather DEFAULT").clicked() {
                            self.world.terrain_shader_state = default_weather_shader_state();
                        }

                        ui.label("HEIGHTMAPCOLOR");
                        ui.add(
                            egui::Slider::new(
                                &mut self.world.terrain_shader_state.terrain_color[0],
                                0.0..=1.5,
                            )
                            .text("R"),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.world.terrain_shader_state.terrain_color[1],
                                0.0..=1.5,
                            )
                            .text("G"),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.world.terrain_shader_state.terrain_color[2],
                                0.0..=1.5,
                            )
                            .text("B"),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.world.terrain_shader_state.terrain_contrast,
                                0.0..=1.0,
                            )
                            .text("HEIGHTMAPCONTRAST"),
                        );

                        ui.checkbox(
                            &mut self.world.terrain_shader_state.fog_enabled,
                            "Linear fog",
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.world.terrain_shader_state.fog_start,
                                0.0..=20_000.0,
                            )
                            .text("FOGSTART"),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.world.terrain_shader_state.fog_end,
                                1.0..=25_000.0,
                            )
                            .text("FOGEND"),
                        );
                        if self.world.terrain_shader_state.fog_end
                            <= self.world.terrain_shader_state.fog_start
                        {
                            self.world.terrain_shader_state.fog_end =
                                self.world.terrain_shader_state.fog_start + 1.0;
                        }
                        ui.add(
                            egui::Slider::new(
                                &mut self.world.terrain_shader_state.fog_max_intensity,
                                0.0..=1.0,
                            )
                            .text("FOGMAX"),
                        );
                        ui.label("FOGCOLOR");
                        ui.add(
                            egui::Slider::new(
                                &mut self.world.terrain_shader_state.fog_color[0],
                                0.0..=1.0,
                            )
                            .text("R"),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.world.terrain_shader_state.fog_color[1],
                                0.0..=1.0,
                            )
                            .text("G"),
                        );
                        ui.add(
                            egui::Slider::new(
                                &mut self.world.terrain_shader_state.fog_color[2],
                                0.0..=1.0,
                            )
                            .text("B"),
                        );
                    });
                }
                WorldDisplayMode::Texture => {
                    ui.add(
                        egui::Slider::new(&mut self.world.texture_zoom, 0.125..=2.0)
                            .text("Texture zoom"),
                    );
                }
            }

                    ui.separator();
                    ui.label(&self.world.status);
                });
        });

        if jump_to_selected {
            self.world.set_stream_target_to_selected();
            self.world.request_stream(ctx, false);
        } else if force_reload {
            self.world.request_stream(ctx, true);
        } else if stream_request {
            self.world.request_stream(ctx, false);
        }

        egui::CentralPanel::default().show(ctx, |ui| {
        if let Some(error) = &self.world.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            ui.separator();
        }

        let Some(cell) = self.world.loaded_cell else {
            if self.world.stream_pending {
                ui.label("Streaming terrain in the background…");
            } else if self.world.error.is_none() {
                ui.label("Choose a sector or camera target to begin streaming.");
            }
            return;
        };
        let Some(terrain) = &self.world.terrain else {
            return;
        };
        let Some(overlay) = &self.world.overlay else {
            return;
        };

        let (world_x, world_z) = cell.world_origin();
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!(
                "Loaded center: Area ({}, {}) / Sector ({}, {})",
                cell.area.x, cell.area.y, cell.x, cell.y
            ));
            ui.label(format!("origin X {world_x}, Z {world_z}"));
            ui.label(format!(
                "camera target X {:.1}, Z {:.1}",
                self.world.stream_world_x, self.world.stream_world_z
            ));
            if let Some(path) = &self.world.bank_path {
                ui.label(path.display().to_string());
            }
        });
        ui.label(format!(
            "BNK entries {} · 3DD {} · 3DG {} · 2DM {} · 2DB {}",
            terrain.bank_entry_count,
            terrain.render_counts[0],
            terrain.render_counts[1],
            terrain.render_counts[2],
            terrain.render_counts[3]
        ));
        ui.label(format!(
            "Heightmap 0x{:016x} · {}x{} vertices · quad {:.3} · {:.0}x{:.0} world units · height {:.2}..{:.2}",
            terrain.object_hash,
            terrain.grid_width,
            terrain.grid_height,
            terrain.quad_size,
            terrain.world_width,
            terrain.world_depth,
            terrain.min_height,
            terrain.max_height
        ));
        let streamed_road_records = overlay.road.record_count
            + self
                .world
                .neighbors
                .iter()
                .map(|neighbor| neighbor.overlay.road.record_count)
                .sum::<usize>();
        let streamed_static = overlay.count_placements(WorldPlacementClass::StaticProp)
            + self
                .world
                .neighbors
                .iter()
                .map(|neighbor| {
                    neighbor
                        .overlay
                        .count_placements(WorldPlacementClass::StaticProp)
                })
                .sum::<usize>();
        let streamed_impostors = overlay.count_placements(WorldPlacementClass::Impostor)
            + self
                .world
                .neighbors
                .iter()
                .map(|neighbor| {
                    neighbor
                        .overlay
                        .count_placements(WorldPlacementClass::Impostor)
                })
                .sum::<usize>();
        let streamed_dynamic = overlay.count_placements(WorldPlacementClass::DynamicProp)
            + self
                .world
                .neighbors
                .iter()
                .map(|neighbor| {
                    neighbor
                        .overlay
                        .count_placements(WorldPlacementClass::DynamicProp)
                })
                .sum::<usize>();
        ui.label(format!(
            "World streams · SR20 road records {streamed_road_records} · static placements {streamed_static} · vegetation/impostors {streamed_impostors} · dynamic placements {streamed_dynamic}"
        ));

        ui.collapsing("Terrain material bindings", |ui| {
            for layer in &terrain.layers {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!(
                        "Layer {} · {}",
                        layer.layer_index,
                        layer.role.label()
                    ));
                    ui.label(format!(
                        "UV {} · alpha {} · blend 0x{:08x}",
                        layer.uv_map_index, layer.alpha_value, layer.blend_mode_test
                    ));
                    if layer.textures.is_empty() {
                        ui.label("no texture refs");
                    }
                });
                for texture in &layer.textures {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("  ");
                        ui.monospace(format_bitmap_hash(texture.bitmap_hash));
                        match texture.location {
                            Some(entry) => {
                                ui.label(format!("→ {}", texture_location_label(entry)));
                            }
                            None => {
                                ui.label("→ unresolved texture");
                            }
                        }
                    });
                }
            }
        });
        ui.separator();

        match self.world.display_mode {
            WorldDisplayMode::Terrain => {
                ui.label("Real terrain plus world geometry. Direct sector road instances currently use the native high-resolution DETAIL stage and CommonWorld texture while full retail COLOR/MASK/DETAIL/GLOSS/SHADOW composition is still being recovered; native subtype-0x19 RoadPatch decals/details use the retail RoadPatch atlas, and close-up tall grass uses the native SETGRASS atlas gated by the retail ground-type map. SR20 remains a physics/debug overlay. Vegetation/impostor and dynamic PMI templates that resolve through the retail CommonWorld/sector 3DD→3DG chain are drawn as textured meshes when their recovered MBNK/2DM/2DB material and UV bindings resolve, with flat-colored primitive fallback otherwise; unresolved templates and static scenaric entities remain debug markers until their separate entity/material paths are recovered.");
        let interaction = show_terrain_preview(
            ui,
            &self.terrain_renderer,
            TerrainPreviewScene {
                center_cell: cell,
                terrain,
                overlay,
                neighbors: &self.world.neighbors,
                model_meshes: &self.world.model_meshes,
                road_patch_resources: self.world.road_patch_resources.as_ref(),
                tall_grass_resources: self.world.tall_grass_resources.as_ref(),
            },
            TerrainPreviewSettings {
                yaw: self.world.terrain_yaw,
                pitch: self.world.terrain_pitch,
                vertical_exaggeration: self.world.vertical_exaggeration,
                mesh_step: self.world.mesh_step,
                camera_distance: self.world.terrain_camera_distance,
                fov_y_radians: self.world.terrain_fov_y_degrees.to_radians(),
                shader_state: self.world.terrain_shader_state,
                focus_world_x: self.world.stream_world_x,
                focus_world_z: self.world.stream_world_z,
                show_roads: self.world.show_roads,
                show_road_patches: self.world.show_road_patches,
                show_tall_grass: self.world.show_tall_grass,
                show_static_props: self.world.show_static_props,
                show_impostors: self.world.show_impostors,
                                show_dynamic_props: self.world.show_dynamic_props,
                scene_revision: self.world.render_revision,
            },
        );

        let old_effective_radius = self.world.effective_stream_radius();
        self.world.stream_world_x += interaction.pan_dx;
        self.world.stream_world_z += interaction.pan_dz;
        self.world.terrain_yaw = (self.world.terrain_yaw + interaction.yaw_delta
            + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        self.world.terrain_pitch = (self.world.terrain_pitch + interaction.pitch_delta)
            .clamp(-1.50, -0.05);
        self.world.terrain_camera_distance =
            (self.world.terrain_camera_distance * interaction.zoom_factor).clamp(MIN_CAMERA_DISTANCE, MAX_CAMERA_DISTANCE);
        let new_effective_radius = self.world.effective_stream_radius();
        if interaction.pan_dx != 0.0
            || interaction.pan_dz != 0.0
            || old_effective_radius != new_effective_radius
        {
            self.world.request_stream(ctx, false);
        }
            }
            WorldDisplayMode::Texture => {
                let texture_labels: Vec<String> = self
                    .world
                    .textures
                    .iter()
                    .map(|texture| texture_location_label(texture.location))
                    .collect();
                ui.horizontal_wrapped(|ui| {
                    for (index, label) in texture_labels.into_iter().enumerate() {
                        ui.selectable_value(&mut self.world.selected_texture, index, label);
                    }
                });
                ui.separator();

                if let Some(preview) = self.world.textures.get(self.world.selected_texture) {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(format!(
                            "BNK texture entry {}",
                            texture_location_label(preview.location)
                        ));
                        ui.monospace(format_bitmap_hash(preview.bitmap_hash));
                        ui.label(format!(
                            "{}x{} · {} mips · {}",
                            preview.width,
                            preview.height,
                            preview.mip_count,
                            preview.compression
                        ));
                    });
                    show_image(
                        ui,
                        &preview.texture,
                        u32::from(preview.width),
                        u32::from(preview.height),
                        self.world.texture_zoom,
                        true,
                        None,
                    );
                }
            }
        }
    });
    }
}

impl eframe::App for TextureViewerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.top_bar(ctx);
        self.retail_engine
            .set_visible(self.mode == ViewMode::RetailEngine);
        match self.mode {
            ViewMode::Procedural => self.procedural_ui(ctx),
            ViewMode::TduTexture => self.tdu_texture_ui(ctx),
            ViewMode::World => self.world_ui(ctx),
            ViewMode::RetailEngine => self.retail_engine_ui(ctx),
        }
    }
}

fn default_weather_shader_state() -> TerrainShaderState {
    TerrainShaderState {
        terrain_color: [1.0, 1.01954, 1.01961],
        terrain_contrast: 0.00228,
        fog_enabled: true,
        fog_start: 24.0,
        fog_end: 1228.0,
        fog_max_intensity: 0.5,
        fog_color: [0.67156, 0.77696, 0.84926],
    }
}

fn world_texture_previews(
    ctx: &egui::Context,
    cell: HawaiiSectorCell,
    terrain: &SectorTerrain,
) -> Vec<WorldTexturePreview> {
    terrain
        .textures
        .iter()
        .map(|decoded| {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [decoded.width as usize, decoded.height as usize],
                &decoded.rgba,
            );
            let texture = ctx.load_texture(
                format!(
                    "world-{}-{}-{}-{}-{}",
                    cell.area.x,
                    cell.area.y,
                    cell.x,
                    cell.y,
                    texture_location_key(decoded.location)
                ),
                image,
                egui::TextureOptions::NEAREST,
            );
            WorldTexturePreview {
                location: decoded.location,
                bitmap_hash: decoded.bitmap_hash,
                width: decoded.width,
                height: decoded.height,
                mip_count: decoded.mip_count,
                compression: decoded.compression,
                texture,
            }
        })
        .collect()
}

fn texture_location_label(location: TerrainTextureLocation) -> String {
    match location {
        TerrainTextureLocation::SectorBank { entry_index } => {
            format!("sector entry {entry_index}")
        }
        TerrainTextureLocation::GroundBank { entry_index } => {
            format!("CommonWorld ground entry {entry_index}")
        }
    }
}

fn texture_location_key(location: TerrainTextureLocation) -> String {
    match location {
        TerrainTextureLocation::SectorBank { entry_index } => {
            format!("sector-{entry_index}")
        }
        TerrainTextureLocation::GroundBank { entry_index } => {
            format!("ground-{entry_index}")
        }
    }
}

fn format_bitmap_hash(hash: u64) -> String {
    let bytes = hash.to_le_bytes();
    if bytes
        .iter()
        .all(|byte| *byte == 0 || byte.is_ascii_graphic() || *byte == b' ')
    {
        let text = String::from_utf8_lossy(&bytes)
            .trim_end_matches('\0')
            .to_owned();
        if !text.is_empty() {
            return format!("{text} (0x{hash:016x})");
        }
    }
    format!("0x{hash:016x}")
}

#[cfg(test)]
fn project_tdu_camera_relative(x: f32, y: f32, z: f32, yaw: f32, pitch: f32) -> (f32, f32, f32) {
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let (sin_pitch, cos_pitch) = pitch.sin_cos();

    // Recovered TDU convention: +Y is up, yaw 0 looks toward -Z,
    // positive yaw turns toward +X, and positive pitch looks upward.
    let screen_x = cos_yaw * x + sin_yaw * z;
    let screen_y = sin_yaw * sin_pitch * x - cos_pitch * y - cos_yaw * sin_pitch * z;
    let depth = sin_yaw * cos_pitch * x + sin_pitch * y - cos_yaw * cos_pitch * z;
    (screen_x, screen_y, depth)
}

#[cfg(test)]
fn billboard_world_position(
    placement: WorldObjectPlacement,
    anchor_local: [f32; 3],
    offset: [f32; 2],
    yaw: f32,
) -> [f32; 3] {
    let mut position = placement.transform_point(anchor_local);
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let horizontal = offset[0] * placement.scale[0];
    position[0] += cos_yaw * horizontal;
    position[1] += offset[1] * placement.scale[1];
    position[2] += sin_yaw * horizontal;
    position
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct ModelBounds {
    center: [f32; 3],
    radius: f32,
}

#[cfg(test)]
fn model_bounds(model: &WorldModelMesh) -> Option<ModelBounds> {
    let first = *model.vertices.first()?;
    let mut min = first;
    let mut max = first;
    for &vertex in &model.vertices[1..] {
        for axis in 0..3 {
            min[axis] = min[axis].min(vertex[axis]);
            max[axis] = max[axis].max(vertex[axis]);
        }
    }
    let center = [
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    ];
    let radius_squared = model
        .vertices
        .iter()
        .map(|vertex| {
            let dx = vertex[0] - center[0];
            let dy = vertex[1] - center[1];
            let dz = vertex[2] - center[2];
            dx * dx + dy * dy + dz * dz
        })
        .fold(0.0f32, f32::max);
    let billboard_extent = model
        .primitives
        .iter()
        .filter_map(|primitive| primitive.billboard_offsets.as_ref())
        .flat_map(|offsets| offsets.iter())
        .map(|offset| (offset[0] * offset[0] + offset[1] * offset[1]).sqrt())
        .fold(0.0f32, f32::max);
    Some(ModelBounds {
        center,
        radius: radius_squared.sqrt() + billboard_extent,
    })
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn placement_model_is_visible(
    placement: WorldObjectPlacement,
    bounds: ModelBounds,
    focus_world_x: f32,
    focus_world_z: f32,
    center_height: f32,
    vertical_exaggeration: f32,
    yaw: f32,
    pitch: f32,
    camera_distance: f32,
    tan_half_fov_y: f32,
    aspect: f32,
    near_plane: f32,
    far_plane: f32,
) -> bool {
    let center = placement.transform_point(bounds.center);
    let x = center[0] - focus_world_x;
    let z = center[2] - focus_world_z;
    let y = (center[1] - center_height) * vertical_exaggeration;
    let (screen_x, screen_y, relative_depth) = project_tdu_camera_relative(x, y, z, yaw, pitch);
    let depth = relative_depth + camera_distance;
    let placement_scale = placement
        .scale
        .iter()
        .map(|value| value.abs())
        .fold(0.0f32, f32::max);
    let radius = bounds.radius * placement_scale * vertical_exaggeration.abs().max(1.0);

    if depth + radius < near_plane || depth - radius > far_plane {
        return false;
    }

    let projected_depth = depth.max(near_plane);
    let half_height = projected_depth * tan_half_fov_y;
    let half_width = half_height * aspect;
    screen_x.abs() <= half_width + radius && screen_y.abs() <= half_height + radius
}

fn tdu_camera_pan_delta(
    screen_dx: f32,
    screen_dy: f32,
    scale: f32,
    yaw: f32,
    pitch: f32,
) -> Option<(f32, f32)> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }

    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let sin_pitch = pitch.sin();
    if sin_pitch.abs() < 1.0e-4 {
        return None;
    }

    let right_delta = -screen_dx / scale;
    let forward_delta = -screen_dy / (scale * sin_pitch);
    Some((
        cos_yaw * right_delta + sin_yaw * forward_delta,
        sin_yaw * right_delta - cos_yaw * forward_delta,
    ))
}

// Tests are defined after the rendering helpers.
fn show_terrain_preview(
    ui: &mut egui::Ui,
    renderer: &Arc<TerrainWgpuRenderer>,
    scene: TerrainPreviewScene<'_>,
    settings: TerrainPreviewSettings,
) -> TerrainCameraInteraction {
    let TerrainPreviewScene {
        center_cell,
        terrain,
        overlay,
        neighbors,
        model_meshes,
        road_patch_resources,
        tall_grass_resources,
    } = scene;
    let TerrainPreviewSettings {
        yaw,
        pitch,
        vertical_exaggeration,
        mesh_step,
        camera_distance,
        fov_y_radians,
        shader_state,
        focus_world_x,
        focus_world_z,
        show_roads,
        show_road_patches,
        show_tall_grass,
        show_static_props,
        show_impostors,
        show_dynamic_props,
        scene_revision,
    } = settings;

    let available = ui.available_size();
    let desired = egui::vec2(available.x.max(360.0), available.y.max(420.0));
    let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::drag());

    let surfaces: Vec<(HawaiiSectorCell, &SectorTerrain, &SectorWorldOverlay)> =
        std::iter::once((center_cell, terrain, overlay))
            .chain(
                neighbors
                    .iter()
                    .map(|neighbor| (neighbor.cell, &neighbor.terrain, &neighbor.overlay)),
            )
            .collect();

    let min_height = surfaces
        .iter()
        .map(|(_, surface, _)| surface.min_height)
        .fold(f32::INFINITY, f32::min);
    let max_height = surfaces
        .iter()
        .map(|(_, surface, _)| surface.max_height)
        .fold(f32::NEG_INFINITY, f32::max);
    let height_span = (max_height - min_height).max(0.001);

    let (center_origin_x, center_origin_z) = center_cell.world_origin();
    let target_x_index = ((focus_world_x - center_origin_x as f32) / terrain.quad_size)
        .round()
        .clamp(0.0, (terrain.grid_width.saturating_sub(1)) as f32)
        as usize;
    let target_z_index = ((focus_world_z - center_origin_z as f32) / terrain.quad_size)
        .round()
        .clamp(0.0, (terrain.grid_height.saturating_sub(1)) as f32)
        as usize;
    let center_height = terrain
        .height(target_x_index, target_z_index)
        .unwrap_or((terrain.min_height + terrain.max_height) * 0.5);

    let aspect = (rect.width() / rect.height().max(1.0)).max(0.01);
    let fov_y_radians = fov_y_radians.clamp(10.0_f32.to_radians(), 120.0_f32.to_radians());
    let tan_half_fov_y = (fov_y_radians * 0.5).tan().max(0.001);
    let camera_distance = camera_distance.max(1.0);
    let near_plane = 0.25;
    let far_plane = (camera_distance + 9000.0).max(10000.0);
    let half_height_pixels = (rect.height() * 0.5).max(1.0);
    let pixels_per_world_at_target = half_height_pixels / (camera_distance * tan_half_fov_y);
    let effective_mesh_step = if camera_distance < CLOSE_UP_CAMERA_DISTANCE {
        1
    } else {
        mesh_step.max(1)
    };

    let flags = u64::from(show_roads)
        | (u64::from(show_road_patches) << 1)
        | (u64::from(show_static_props) << 2)
        | (u64::from(show_impostors) << 3)
        | (u64::from(show_dynamic_props) << 4);
    let mut scene_key = scene_revision
        ^ (u64::from(effective_mesh_step) << 48)
        ^ flags.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for value in [
        shader_state.terrain_color[0],
        shader_state.terrain_color[1],
        shader_state.terrain_color[2],
        shader_state.terrain_contrast,
        shader_state.fog_color[0],
        shader_state.fog_color[1],
        shader_state.fog_color[2],
        shader_state.fog_start,
        shader_state.fog_end,
        shader_state.fog_max_intensity,
    ] {
        scene_key = scene_key.rotate_left(9) ^ u64::from(value.to_bits());
    }
    if shader_state.fog_enabled {
        scene_key ^= 0xa076_1d64_78bd_642f;
    }
    let build_scene = !renderer.scene_is_cached(scene_key);

    let grass_active = show_tall_grass && camera_distance < CLOSE_UP_CAMERA_DISTANCE;
    let mut grass_scene_key = scene_revision.rotate_left(17)
        ^ u64::from(focus_world_x.to_bits()).rotate_left(11)
        ^ u64::from(focus_world_z.to_bits()).rotate_left(29);
    if grass_active {
        grass_scene_key ^= 0xe703_7ed1_a0b4_28db;
    }
    if let Some(resources) = tall_grass_resources {
        grass_scene_key ^= resources.texture.bitmap_hash.rotate_left(7);
    }
    let build_grass_scene = !renderer.dynamic_scene_is_cached(grass_scene_key);

    let sample_axis = |len: usize| {
        let step = effective_mesh_step as usize;
        let mut indices: Vec<usize> = (0..len).step_by(step).collect();
        if indices.last().copied() != Some(len - 1) {
            indices.push(len - 1);
        }
        indices
    };

    let mut prepared_vertices = Vec::<TerrainGpuVertex>::new();
    let mut indices = Vec::new();
    let mut terrain_material_batches = Vec::new();
    let mut textured_batches = BTreeMap::<(TextureUpload, bool), TexturedMeshBatch>::new();
    let mut dynamic_textured_batches = BTreeMap::<(TextureUpload, bool), TexturedMeshBatch>::new();
    let terrain_upload = |texture: &SectorTerrainTexture, sampler_address: [u8; 3]| TextureUpload {
        bitmap_hash: texture.bitmap_hash,
        width: texture.width,
        height: texture.height,
        srgb: texture.srgb,
        rgba8: Arc::clone(&texture.rgba),
        sampler_address,
    };

    if build_scene {
        for (cell, surface, _) in &surfaces {
            let xs = sample_axis(surface.grid_width);
            let zs = sample_axis(surface.grid_height);
            let (origin_x, origin_z) = cell.world_origin();

            let native_material = (
                surface.ground_color_texture(),
                surface.shadow_texture(),
                surface.ground_type_texture(),
                surface.wrapped_detail_0_texture(),
                surface.wrapped_detail_1_texture(),
            );
            if let (
                Some(ground_color),
                Some(shadow),
                Some(ground_type),
                Some(detail_0),
                Some(detail_1),
            ) = native_material
            {
                let mut vertices = Vec::with_capacity(xs.len() * zs.len());
                for &z_index in &zs {
                    for &x_index in &xs {
                        let height = surface.height(x_index, z_index).unwrap_or(center_height);
                        let world_x = origin_x as f32 + x_index as f32 * surface.quad_size;
                        let world_z = origin_z as f32 + z_index as f32 * surface.quad_size;
                        let u = x_index as f32 / (surface.grid_width - 1) as f32;
                        let v = z_index as f32 / (surface.grid_height - 1) as f32;
                        vertices.push(TerrainMaterialGpuVertex {
                            position: [world_x, height, world_z, 1.0],
                            uv: [u, v],
                            distance: 0.0,
                            _padding: 0.0,
                        });
                    }
                }
                let mut terrain_indices = Vec::new();
                append_grid_indices(xs.len(), zs.len(), 0, &mut terrain_indices);
                terrain_material_batches.push(TerrainMaterialBatch {
                    textures: [
                        terrain_upload(ground_color, [2; 3]),
                        terrain_upload(shadow, [2; 3]),
                        terrain_upload(ground_type, [2; 3]),
                        terrain_upload(detail_0, [1; 3]),
                        terrain_upload(detail_1, [1; 3]),
                    ],
                    shader_state,
                    vertices,
                    indices: terrain_indices,
                });
                continue;
            }

            // Fail soft for incomplete/non-sector terrain sets.
            let base = prepared_vertices.len() as u32;
            for &z_index in &zs {
                for &x_index in &xs {
                    let height = surface.height(x_index, z_index).unwrap_or(center_height);
                    let world_x = origin_x as f32 + x_index as f32 * surface.quad_size;
                    let world_z = origin_z as f32 + z_index as f32 * surface.quad_size;
                    let u = x_index as f32 / (surface.grid_width - 1) as f32;
                    let v = z_index as f32 / (surface.grid_height - 1) as f32;
                    let rgba = surface
                        .sample_retail_material_color(u, v, 0.0, shader_state)
                        .unwrap_or_else(|| {
                            let normalized = ((height - min_height) / height_span).clamp(0.0, 1.0);
                            let shade = (55.0 + normalized * 175.0).round() as u8;
                            [shade, shade, shade, 255]
                        });
                    prepared_vertices.push(TerrainGpuVertex {
                        position: [world_x, height, world_z, 1.0],
                        color: [
                            f32::from(rgba[0]) / 255.0,
                            f32::from(rgba[1]) / 255.0,
                            f32::from(rgba[2]) / 255.0,
                            f32::from(rgba[3]) / 255.0,
                        ],
                        billboard_offset: [0.0; 2],
                        _padding: [0.0; 2],
                    });
                }
            }
            append_grid_indices(xs.len(), zs.len(), base, &mut indices);
        }
    }

    macro_rules! push_world_vertex {
        ($position:expr, $color:expr) => {{ push_world_vertex!($position, $color, [0.0, 0.0]) }};
        ($position:expr, $color:expr, $billboard_offset:expr) => {{
            let position = $position;
            let index = prepared_vertices.len() as u32;
            prepared_vertices.push(TerrainGpuVertex {
                position: [position[0], position[1], position[2], 1.0],
                color: $color,
                billboard_offset: $billboard_offset,
                _padding: [0.0; 2],
            });
            index
        }};
    }

    for (cell, surface, world_overlay) in &surfaces {
        if build_scene
            && show_road_patches
            && let Some(resources) = road_patch_resources
            && world_overlay.road_patches.vertices.len() == world_overlay.road_patches.uvs.len()
            && !world_overlay.road_patches.vertices.is_empty()
        {
            let upload = TextureUpload {
                bitmap_hash: resources.texture.bitmap_hash,
                width: resources.texture.width,
                height: resources.texture.height,
                srgb: resources.texture.srgb,
                rgba8: Arc::clone(&resources.texture.rgba8),
                sampler_address: resources.sampler_address,
            };
            let batch = textured_batches.entry((upload.clone(), resources.blend_enabled)).or_insert_with(|| TexturedMeshBatch {
                texture: upload,
                blend_enabled: resources.blend_enabled,
                vertices: Vec::new(),
                indices: Vec::new(),
            });
            let batch_base = batch.vertices.len() as u32;
            for (&position, &uv) in world_overlay
                .road_patches
                .vertices
                .iter()
                .zip(&world_overlay.road_patches.uvs)
            {
                batch.vertices.push(TexturedGpuVertex {
                    position: [position[0], position[1] + 0.01, position[2], 1.0],
                    uv,
                    color: [1.0, 1.0, 1.0, 1.0],
                    alpha_params: [
                        if resources.alpha_test == 0 { 1.0 } else { 0.0 },
                        f32::from(resources.alpha_ref) / 255.0,
                    ],
                    billboard_offset: [0.0; 2],
                });
            }
            batch.indices.extend(
                world_overlay
                    .road_patches
                    .indices
                    .iter()
                    .map(|index| batch_base + *index),
            );
        }

        if build_grass_scene
            && grass_active
            && let Some(resources) = tall_grass_resources
        {
            let sampler_address = [2; 3];
            let blend_enabled = true;
            let upload = TextureUpload {
                bitmap_hash: resources.texture.bitmap_hash,
                width: resources.texture.width,
                height: resources.texture.height,
                srgb: resources.texture.srgb,
                rgba8: Arc::clone(&resources.texture.rgba8),
                sampler_address,
            };
            let batch = dynamic_textured_batches.entry((upload.clone(), blend_enabled)).or_insert_with(|| TexturedMeshBatch {
                texture: upload,
                blend_enabled: blend_enabled,
                vertices: Vec::new(),
                indices: Vec::new(),
            });
            let (origin_x, origin_z) = cell.world_origin();
            let origin_x = origin_x as f32;
            let origin_z = origin_z as f32;
            let radius = 96.0f32;
            let spacing = 4.0f32;
            let min_grid_x =
                (((focus_world_x - radius - origin_x) / spacing).floor() as i32).max(0);
            let max_grid_x = (((focus_world_x + radius - origin_x) / spacing).ceil() as i32)
                .min((surface.world_width / spacing).ceil() as i32);
            let min_grid_z =
                (((focus_world_z - radius - origin_z) / spacing).floor() as i32).max(0);
            let max_grid_z = (((focus_world_z + radius - origin_z) / spacing).ceil() as i32)
                .min((surface.world_depth / spacing).ceil() as i32);
            let half_width = 0.8 * 1.4 * 0.5;
            let blade_height = 0.8;
            let inset_u = 0.5 / f32::from(resources.texture.width);
            let inset_v = 0.5 / f32::from(resources.texture.height);

            for grid_z in min_grid_z..=max_grid_z {
                for grid_x in min_grid_x..=max_grid_x {
                    let seed = (grid_x as u32).wrapping_mul(0x9e37_79b9)
                        ^ (grid_z as u32).wrapping_mul(0x85eb_ca6b)
                        ^ ((cell.area.x as u32) << 24)
                        ^ ((cell.area.y as u32) << 16)
                        ^ ((cell.x as u32) << 8)
                        ^ cell.y as u32;
                    let jitter_x = ((seed & 0xff) as f32 / 255.0 - 0.5) * spacing * 0.55;
                    let jitter_z = (((seed >> 8) & 0xff) as f32 / 255.0 - 0.5) * spacing * 0.55;
                    let world_x = origin_x + grid_x as f32 * spacing + jitter_x;
                    let world_z = origin_z + grid_z as f32 * spacing + jitter_z;
                    let dx = world_x - focus_world_x;
                    let dz = world_z - focus_world_z;
                    if dx * dx + dz * dz > radius * radius {
                        continue;
                    }
                    let u = (world_x - origin_x) / surface.world_width;
                    let v = (world_z - origin_z) / surface.world_depth;
                    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                        continue;
                    }
                    let Some(grass_type) = surface.sample_grass_type(u, v) else {
                        continue;
                    };
                    let Some(height) = surface.sample_height_uv(u, v) else {
                        continue;
                    };
                    let variant = if grass_type < 0x40 {
                        0
                    } else if grass_type < 0x80 {
                        1
                    } else {
                        2
                    };
                    let u0 = variant as f32 * 0.25 + inset_u;
                    let u1 = (variant + 1) as f32 * 0.25 - inset_u;
                    let v0 = inset_v;
                    let v1 = 1.0 - inset_v;
                    let bottom_y = height + 0.015;
                    let uvs = [[u0, v1], [u1, v1], [u0, v0], [u1, v0]];
                    let billboard_offsets = [
                        [-half_width, 0.0],
                        [half_width, 0.0],
                        [-half_width, blade_height],
                        [half_width, blade_height],
                    ];
                    let base = batch.vertices.len() as u32;
                    for (uv, billboard_offset) in uvs.into_iter().zip(billboard_offsets) {
                        batch.vertices.push(TexturedGpuVertex {
                            position: [world_x, bottom_y, world_z, 1.0],
                            uv,
                            color: [1.0, 1.0, 1.0, 1.0],
                            alpha_params: [1.0, 100.0 / 255.0],
                            billboard_offset,
                        });
                    }
                    batch.indices.extend_from_slice(&[
                        base,
                        base + 1,
                        base + 2,
                        base + 2,
                        base + 1,
                        base + 3,
                    ]);
                }
            }
        }
        if build_scene {
            for model in &world_overlay.static_models {
                for primitive in &model.primitives {
                    let vertex_start = primitive.vertex_start as usize;
                    let Some(vertex_end) =
                        vertex_start.checked_add(primitive.vertex_count as usize)
                    else {
                        continue;
                    };
                    let index_start = primitive.index_start as usize;
                    let Some(index_end) = index_start.checked_add(primitive.index_count as usize)
                    else {
                        continue;
                    };
                    if vertex_end > model.vertices.len() || index_end > model.indices.len()
                        || !valid_primitive_indices(&model.indices[index_start..index_end], primitive.vertex_start, primitive.vertex_count) {
                        continue;
                    }

                    let textured = primitive.material.as_ref().and_then(|material| {
                        let texture_hash = material.texture_hash?;
                        let texture = model
                            .textures
                            .iter()
                            .find(|texture| texture.bitmap_hash == texture_hash)?;
                        let uv_set = primitive.uv_sets.get(material.uv_map_index)?;
                        if uv_set.len() != primitive.vertex_count as usize {
                            return None;
                        }
                        Some((material, texture, uv_set))
                    });

                    if let Some((material, texture, uv_set)) = textured {
                        let upload = TextureUpload {
                            bitmap_hash: texture.bitmap_hash,
                            width: texture.width,
                            height: texture.height,
                            srgb: texture.srgb,
                            rgba8: Arc::clone(&texture.rgba8),
                            sampler_address: material.sampler_address,
                        };
                        let batch = textured_batches.entry((upload.clone(), material.blend_enabled)).or_insert_with(|| TexturedMeshBatch {
                            texture: upload,
                            blend_enabled: material.blend_enabled,
                            vertices: Vec::new(),
                            indices: Vec::new(),
                        });
                        let batch_vertex_start = batch.vertices.len();
                        let batch_index_start = batch.indices.len();
                        let batch_base = batch_vertex_start as u32;
                        for (vertex_index, &position) in
                            model.vertices[vertex_start..vertex_end].iter().enumerate()
                        {
                            batch.vertices.push(TexturedGpuVertex {
                                position: [position[0], position[1], position[2], 1.0],
                                uv: uv_set[vertex_index],
                                color: [1.0, 1.0, 1.0, 1.0],
                                alpha_params: [
                                    if material.alpha_test == 0 { 1.0 } else { 0.0 },
                                    f32::from(material.alpha_ref) / 255.0,
                                ],
                                billboard_offset: [0.0; 2],
                            });
                        }
                        let mut valid_indices = true;
                        for &model_index in &model.indices[index_start..index_end] {
                            let Some(local_index) = model_index.checked_sub(primitive.vertex_start)
                            else {
                                valid_indices = false;
                                break;
                            };
                            if local_index >= primitive.vertex_count {
                                valid_indices = false;
                                break;
                            }
                            batch.indices.push(batch_base + local_index);
                        }
                        if valid_indices {
                            continue;
                        }
                        batch.vertices.truncate(batch_vertex_start);
                        batch.indices.truncate(batch_index_start);
                    }

                    let flat_base = prepared_vertices.len() as u32;
                    for &position in &model.vertices[vertex_start..vertex_end] {
                        push_world_vertex!(position, [0.42, 0.42, 0.42, 1.0]);
                    }
                    for &model_index in &model.indices[index_start..index_end] {
                        let Some(local_index) = model_index.checked_sub(primitive.vertex_start)
                        else {
                            continue;
                        };
                        if local_index < primitive.vertex_count {
                            indices.push(flat_base + local_index);
                        }
                    }
                }
            }

            if show_roads {
                let base = prepared_vertices.len() as u32;
                for &position in &world_overlay.road.vertices {
                    let lifted = [position[0], position[1] + 0.15, position[2]];
                    push_world_vertex!(lifted, [0.12, 0.12, 0.13, 1.0]);
                }
                indices.extend(world_overlay.road.indices.iter().map(|index| base + *index));
            }

            for placement in &world_overlay.placements {
                if !placement.is_retail_render_candidate() {
                    continue;
                }

                let (enabled, color, radius, height) = match placement.class {
                    WorldPlacementClass::StaticProp => {
                        (show_static_props, [1.0, 0.38, 0.08, 1.0], 2.5, 8.0)
                    }
                    WorldPlacementClass::Impostor => {
                        (show_impostors, [0.15, 0.85, 0.18, 1.0], 1.25, 5.0)
                    }
                    WorldPlacementClass::DynamicProp => {
                        (show_dynamic_props, [0.10, 0.72, 1.0, 1.0], 2.0, 6.0)
                    }
                };
                if !enabled {
                    continue;
                }

                if matches!(
                    placement.class,
                    WorldPlacementClass::Impostor | WorldPlacementClass::DynamicProp
                ) && let Some(model) = model_meshes.get(&placement.template_hash)
                {
                    let mut rendered_primitive = false;
                    for primitive in &model.primitives {
                        let vertex_start = primitive.vertex_start as usize;
                        let Some(vertex_end) =
                            vertex_start.checked_add(primitive.vertex_count as usize)
                        else {
                            continue;
                        };
                        let index_start = primitive.index_start as usize;
                        let Some(index_end) =
                            index_start.checked_add(primitive.index_count as usize)
                        else {
                            continue;
                        };
                        if vertex_end > model.vertices.len() || index_end > model.indices.len()
                        || !valid_primitive_indices(&model.indices[index_start..index_end], primitive.vertex_start, primitive.vertex_count) {
                            continue;
                        }

                        let textured = primitive.material.as_ref().and_then(|material| {
                            let texture_hash = material.texture_hash?;
                            let texture = model
                                .textures
                                .iter()
                                .find(|texture| texture.bitmap_hash == texture_hash)?;
                            let uv_set = primitive.uv_sets.get(material.uv_map_index)?;
                            if uv_set.len() != primitive.vertex_count as usize {
                                return None;
                            }
                            Some((material, texture, uv_set))
                        });

                        if let Some((material, texture, uv_set)) = textured {
                            let upload = TextureUpload {
                                bitmap_hash: texture.bitmap_hash,
                                width: texture.width,
                                height: texture.height,
                                srgb: texture.srgb,
                                rgba8: Arc::clone(&texture.rgba8),
                                sampler_address: material.sampler_address,
                            };
                            let batch = textured_batches.entry((upload.clone(), material.blend_enabled)).or_insert_with(|| TexturedMeshBatch {
                                texture: upload,
                                blend_enabled: material.blend_enabled,
                                vertices: Vec::new(),
                                indices: Vec::new(),
                            });
                            let batch_vertex_start = batch.vertices.len();
                            let batch_index_start = batch.indices.len();
                            let batch_base = batch_vertex_start as u32;
                            for (vertex_index, &local_position) in
                                model.vertices[vertex_start..vertex_end].iter().enumerate()
                            {
                                let position = placement.transform_point(local_position);
                                let billboard_offset = primitive
                                    .billboard_offsets
                                    .as_ref()
                                    .and_then(|offsets| offsets.get(vertex_index))
                                    .map(|offset| {
                                        [
                                            offset[0] * placement.scale[0],
                                            offset[1] * placement.scale[1],
                                        ]
                                    })
                                    .unwrap_or([0.0; 2]);
                                batch.vertices.push(TexturedGpuVertex {
                                    position: [position[0], position[1], position[2], 1.0],
                                    uv: uv_set[vertex_index],
                                    color: [1.0, 1.0, 1.0, 1.0],
                                    alpha_params: [
                                        if material.alpha_test == 0 { 1.0 } else { 0.0 },
                                        f32::from(material.alpha_ref) / 255.0,
                                    ],
                                    billboard_offset,
                                });
                            }
                            let mut valid_indices = true;
                            for &model_index in &model.indices[index_start..index_end] {
                                let Some(local_index) =
                                    model_index.checked_sub(primitive.vertex_start)
                                else {
                                    valid_indices = false;
                                    break;
                                };
                                if local_index >= primitive.vertex_count {
                                    valid_indices = false;
                                    break;
                                }
                                batch.indices.push(batch_base + local_index);
                            }
                            if valid_indices {
                                rendered_primitive = true;
                                continue;
                            }
                            batch.vertices.truncate(batch_vertex_start);
                            batch.indices.truncate(batch_index_start);
                        }

                        let flat_base = prepared_vertices.len() as u32;
                        for (vertex_index, &local_position) in
                            model.vertices[vertex_start..vertex_end].iter().enumerate()
                        {
                            let position = placement.transform_point(local_position);
                            let billboard_offset = primitive
                                .billboard_offsets
                                .as_ref()
                                .and_then(|offsets| offsets.get(vertex_index))
                                .map(|offset| {
                                    [
                                        offset[0] * placement.scale[0],
                                        offset[1] * placement.scale[1],
                                    ]
                                })
                                .unwrap_or([0.0; 2]);
                            push_world_vertex!(position, color, billboard_offset);
                        }
                        for &model_index in &model.indices[index_start..index_end] {
                            if let Some(local_index) =
                                model_index.checked_sub(primitive.vertex_start)
                                && local_index < primitive.vertex_count
                            {
                                indices.push(flat_base + local_index);
                            }
                        }
                        rendered_primitive = true;
                    }
                    if !rendered_primitive && model.primitives.is_empty()
                        && u32::try_from(model.vertices.len()).is_ok_and(|count| valid_primitive_indices(&model.indices, 0, count))
                    {
                        let model_base = prepared_vertices.len() as u32;
                        for &local_position in &model.vertices {
                            push_world_vertex!(placement.transform_point(local_position), color);
                        }
                        indices.extend(model.indices.iter().map(|index| model_base + *index));
                    }
                    continue;
                }

                let scale = placement.scale[1].abs().clamp(0.5, 3.0);
                let radius = radius * scale;
                let height = height * scale;
                let [x, y, z] = placement.position;
                let base_y = y + 0.20;

                let marker_base = prepared_vertices.len() as u32;
                for position in [
                    [x - radius, base_y, z - radius],
                    [x + radius, base_y, z - radius],
                    [x + radius, base_y, z + radius],
                    [x - radius, base_y, z + radius],
                    [x, base_y + height, z],
                ] {
                    push_world_vertex!(position, color);
                }
                indices.extend_from_slice(&[
                    marker_base,
                    marker_base + 2,
                    marker_base + 1,
                    marker_base,
                    marker_base + 3,
                    marker_base + 2,
                    marker_base,
                    marker_base + 1,
                    marker_base + 4,
                    marker_base + 1,
                    marker_base + 2,
                    marker_base + 4,
                    marker_base + 2,
                    marker_base + 3,
                    marker_base + 4,
                    marker_base + 3,
                    marker_base,
                    marker_base + 4,
                ]);
            }
        }
    }

    ui.painter()
        .rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);

    let textured_batches: Vec<_> = textured_batches
        .into_values()
        .filter(|batch| !batch.vertices.is_empty() && !batch.indices.is_empty())
        .collect();
    let dynamic_textured_batches = build_grass_scene.then(|| {
        dynamic_textured_batches
            .into_values()
            .filter(|batch| !batch.vertices.is_empty() && !batch.indices.is_empty())
            .collect()
    });
    let scene_upload = build_scene.then_some(TerrainSceneUpload {
        vertices: prepared_vertices,
        indices,
        terrain_material_batches,
        textured_batches,
    });
    let camera = TerrainCameraState {
        focus_world_x,
        focus_world_z,
        center_height,
        vertical_exaggeration,
        yaw,
        pitch,
        camera_distance,
        fov_y_radians,
        aspect,
        near_plane,
        far_plane,
    };
    ui.painter().add(renderer.paint_callback(
        rect,
        scene_key,
        grass_scene_key,
        camera,
        scene_upload,
        dynamic_textured_batches,
    ));

    let mut interaction = TerrainCameraInteraction::default();
    let pointer_delta = ui.input(|input| input.pointer.delta());
    if response.dragged_by(egui::PointerButton::Primary)
        && let Some((dx, dz)) = tdu_camera_pan_delta(
            pointer_delta.x,
            pointer_delta.y,
            pixels_per_world_at_target,
            yaw,
            pitch,
        )
    {
        interaction.pan_dx = dx;
        interaction.pan_dz = dz;
    }
    if response.dragged_by(egui::PointerButton::Secondary) {
        interaction.yaw_delta = pointer_delta.x * 0.005;
        interaction.pitch_delta = -pointer_delta.y * 0.005;
    }
    if response.hovered() {
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        if scroll.abs() > f32::EPSILON {
            interaction.zoom_factor = (-scroll * 0.003).exp().clamp(0.5, 2.0);
        }
    }

    interaction
}

fn show_image(
    ui: &mut egui::Ui,
    texture: &egui::TextureHandle,
    width: u32,
    height: u32,
    zoom: f32,
    checkerboard: bool,
    chunk_size: Option<u32>,
) {
    egui::ScrollArea::both().show(ui, |ui| {
        let size = egui::vec2(width as f32 * zoom, height as f32 * zoom);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());

        if checkerboard {
            paint_checkerboard(ui, rect);
        }

        ui.put(rect, egui::Image::new(texture).fit_to_exact_size(size));

        if let Some(chunk_size) = chunk_size {
            let painter = ui.painter();
            let scaled = chunk_size as f32 * zoom;
            let stroke = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(150));
            for index in 1..3 {
                let offset = scaled * index as f32;
                painter.line_segment(
                    [
                        egui::pos2(rect.left() + offset, rect.top()),
                        egui::pos2(rect.left() + offset, rect.bottom()),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        egui::pos2(rect.left(), rect.top() + offset),
                        egui::pos2(rect.right(), rect.top() + offset),
                    ],
                    stroke,
                );
            }
        }
    });
}

fn paint_checkerboard(ui: &egui::Ui, rect: egui::Rect) {
    let visible = rect.intersect(ui.clip_rect());
    if visible.is_negative() {
        return;
    }

    let tile = 24.0;
    let start_x = ((visible.left() - rect.left()) / tile).floor() as i32;
    let end_x = ((visible.right() - rect.left()) / tile).ceil() as i32;
    let start_y = ((visible.top() - rect.top()) / tile).floor() as i32;
    let end_y = ((visible.bottom() - rect.top()) / tile).ceil() as i32;
    let painter = ui.painter();

    for y in start_y..=end_y {
        for x in start_x..=end_x {
            let color = if (x + y) & 1 == 0 {
                egui::Color32::from_gray(55)
            } else {
                egui::Color32::from_gray(85)
            };
            let min = egui::pos2(rect.left() + x as f32 * tile, rect.top() + y as f32 * tile);
            let tile_rect = egui::Rect::from_min_size(min, egui::vec2(tile, tile));
            painter.rect_filled(tile_rect.intersect(rect), 0.0, color);
        }
    }
}

fn valid_primitive_indices(indices: &[u32], start: u32, count: u32) -> bool {
    indices.len().is_multiple_of(3)
        && indices.iter().all(|&index| index.checked_sub(start).is_some_and(|i| i < count))
}

#[cfg(test)]
mod camera_projection_tests {
    use super::*;

    #[test]
    fn rejects_entire_invalid_triangle_range() {
        assert!(valid_primitive_indices(&[7, 8, 9], 7, 3));
        assert!(!valid_primitive_indices(&[7, 8, 10, 7, 8, 9], 7, 3));
        assert!(!valid_primitive_indices(&[7, 8], 7, 3));
        assert!(!valid_primitive_indices(&[6, 8, 9], 7, 3));
    }
    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1.0e-5,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn tdu_camera_axes_match_recovered_yaw_and_pitch_convention() {
        let (screen_x, screen_y, depth) = project_tdu_camera_relative(0.0, 0.0, -1.0, 0.0, 0.0);
        assert_close(screen_x, 0.0);
        assert_close(screen_y, 0.0);
        assert_close(depth, 1.0);

        let (_, _, depth) =
            project_tdu_camera_relative(1.0, 0.0, 0.0, std::f32::consts::FRAC_PI_2, 0.0);
        assert_close(depth, 1.0);

        let (_, _, depth) =
            project_tdu_camera_relative(0.0, 1.0, 0.0, 0.0, std::f32::consts::FRAC_PI_2);
        assert_close(depth, 1.0);
    }

    #[test]
    fn billboard_offsets_expand_in_camera_right_and_world_up() {
        let placement = WorldObjectPlacement {
            class: WorldPlacementClass::Impostor,
            template_hash: 1,
            pmi_kind: 1,
            position: [10.0, 20.0, 30.0],
            scale: [1.0; 3],
            rotation_radians: [0.0; 3],
            tile_index: 0,
        };

        let yaw_zero = billboard_world_position(placement, [1.0, 2.0, 3.0], [2.0, 3.0], 0.0);
        assert_close(yaw_zero[0], 13.0);
        assert_close(yaw_zero[1], 25.0);
        assert_close(yaw_zero[2], 33.0);

        let yaw_right = billboard_world_position(
            placement,
            [1.0, 2.0, 3.0],
            [2.0, 3.0],
            std::f32::consts::FRAC_PI_2,
        );
        assert_close(yaw_right[0], 11.0);
        assert_close(yaw_right[1], 25.0);
        assert_close(yaw_right[2], 35.0);
    }

    #[test]
    fn drag_pan_is_inverse_of_ground_plane_projection() {
        let yaw = 0.6;
        let pitch = -0.8;
        let scale = 0.75;
        let screen_dx = 18.0;
        let screen_dy = -11.0;
        let (world_dx, world_dz) =
            tdu_camera_pan_delta(screen_dx, screen_dy, scale, yaw, pitch).unwrap();

        let (projected_x, projected_y, _) =
            project_tdu_camera_relative(-world_dx, 0.0, -world_dz, yaw, pitch);
        assert_close(projected_x * scale, screen_dx);
        assert_close(projected_y * scale, screen_dy);
    }

    #[test]
    fn model_visibility_culls_only_outside_projected_bounds() {
        let model = WorldModelMesh {
            template_hash: 1,
            object_hash: 2,
            vertices: vec![[-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]],
            indices: vec![0, 1, 1],
            skipped_primitives: 0,
            primitives: Vec::new(),
            textures: Vec::new(),
        };
        let bounds = model_bounds(&model).unwrap();
        let placement = WorldObjectPlacement {
            class: WorldPlacementClass::Impostor,
            template_hash: 1,
            pmi_kind: 1,
            position: [0.0; 3],
            scale: [1.0; 3],
            rotation_radians: [0.0; 3],
            tile_index: 0,
        };

        let tan_half_fov_y = 30.0_f32.to_radians().tan();
        assert!(placement_model_is_visible(
            placement,
            bounds,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            0.0,
            100.0,
            tan_half_fov_y,
            1.0,
            0.25,
            1000.0,
        ));
        assert!(!placement_model_is_visible(
            WorldObjectPlacement {
                position: [100.0, 0.0, 0.0],
                ..placement
            },
            bounds,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            0.0,
            100.0,
            tan_half_fov_y,
            1.0,
            0.25,
            1000.0,
        ));
        assert!(placement_model_is_visible(
            WorldObjectPlacement {
                position: [70.0, 0.0, 0.0],
                scale: [10.0; 3],
                ..placement
            },
            bounds,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            0.0,
            100.0,
            tan_half_fov_y,
            1.0,
            0.25,
            1000.0,
        ));
    }

    #[test]
    fn automatic_stream_radius_shrinks_for_close_up_camera() {
        let cell = HawaiiSectorCell::new(4, 3, 0, 0).unwrap();
        let (center_x, center_z) = cell.world_center();
        assert_eq!(
            automatic_stream_radius(
                STREAM_RADIUS_ONE_DISTANCE - 1.0,
                60.0,
                center_x,
                center_z,
                cell,
            ),
            0
        );
        assert_eq!(
            automatic_stream_radius(STREAM_RADIUS_ONE_DISTANCE, 60.0, center_x, center_z, cell,),
            1
        );
        assert_eq!(
            automatic_stream_radius(STREAM_RADIUS_TWO_DISTANCE, 60.0, center_x, center_z, cell,),
            2
        );

        let (origin_x, origin_z) = cell.world_origin();
        assert_eq!(
            automatic_stream_radius(
                MIN_CAMERA_DISTANCE,
                60.0,
                origin_x as f32 + HAWAII_SECTOR_SIZE as f32 * 0.5,
                origin_z as f32 + 5.0,
                cell,
            ),
            1
        );
    }
}
