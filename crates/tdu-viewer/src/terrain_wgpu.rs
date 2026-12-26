use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use bytemuck::{Pod, Zeroable};
use eframe::egui;
use egui_wgpu::wgpu;
use wgpu::util::DeviceExt as _;

use tdu_assets::terrain::TerrainShaderState;

const TERRAIN_SHADER: &str = r#"
struct CameraUniform {
    focus_height_exaggeration: vec4<f32>,
    rotation: vec4<f32>,
    projection: vec4<f32>,
    depth: vec4<f32>,
};
@group(0) @binding(0) var<uniform> camera: CameraUniform;

struct VertexInput {
    @location(0) position: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) billboard_offset: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

fn project_world(world_position: vec3<f32>, billboard_offset: vec2<f32>) -> vec4<f32> {
    let sin_yaw = camera.rotation.x;
    let cos_yaw = camera.rotation.y;
    let sin_pitch = camera.rotation.z;
    let cos_pitch = camera.rotation.w;

    var position = world_position;
    position.x += cos_yaw * billboard_offset.x;
    position.y += billboard_offset.y;
    position.z += sin_yaw * billboard_offset.x;

    let x = position.x - camera.focus_height_exaggeration.x;
    let y = (position.y - camera.focus_height_exaggeration.y) *
        camera.focus_height_exaggeration.w;
    let z = position.z - camera.focus_height_exaggeration.z;
    let screen_x = cos_yaw * x + sin_yaw * z;
    let screen_y = sin_yaw * sin_pitch * x - cos_pitch * y -
        cos_yaw * sin_pitch * z;
    let relative_depth = sin_yaw * cos_pitch * x + sin_pitch * y -
        cos_yaw * cos_pitch * z;
    let depth = relative_depth + camera.projection.z;
    return vec4<f32>(
        screen_x / (camera.projection.x * camera.projection.y),
        -screen_y / camera.projection.x,
        camera.projection.w * depth + camera.depth.x,
        depth
    );
}

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.position = project_world(input.position.xyz, input.billboard_offset);
    output.color = input.color;
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    return input.color;
}
"#;

const TERRAIN_MATERIAL_SHADER: &str = r#"
@group(0) @binding(0) var ground_color_texture: texture_2d<f32>;
@group(0) @binding(1) var shadow_texture: texture_2d<f32>;
@group(0) @binding(2) var ground_type_texture: texture_2d<f32>;
@group(0) @binding(3) var detail_0_texture: texture_2d<f32>;
@group(0) @binding(4) var detail_1_texture: texture_2d<f32>;
@group(0) @binding(5) var clamp_sampler: sampler;
@group(0) @binding(6) var wrap_sampler: sampler;

struct TerrainMaterialUniform {
    terrain_color_contrast: vec4<f32>,
    fog_color_enabled: vec4<f32>,
    fog_params: vec4<f32>,
};
@group(0) @binding(7) var<uniform> material_state: TerrainMaterialUniform;

struct CameraUniform {
    focus_height_exaggeration: vec4<f32>,
    rotation: vec4<f32>,
    projection: vec4<f32>,
    depth: vec4<f32>,
};
@group(1) @binding(0) var<uniform> camera: CameraUniform;

struct VertexInput {
    @location(0) position: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) distance: f32,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) distance: f32,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    let sin_yaw = camera.rotation.x;
    let cos_yaw = camera.rotation.y;
    let sin_pitch = camera.rotation.z;
    let cos_pitch = camera.rotation.w;
    let x = input.position.x - camera.focus_height_exaggeration.x;
    let y = (input.position.y - camera.focus_height_exaggeration.y) *
        camera.focus_height_exaggeration.w;
    let z = input.position.z - camera.focus_height_exaggeration.z;
    let screen_x = cos_yaw * x + sin_yaw * z;
    let screen_y = sin_yaw * sin_pitch * x - cos_pitch * y -
        cos_yaw * sin_pitch * z;
    let relative_depth = sin_yaw * cos_pitch * x + sin_pitch * y -
        cos_yaw * cos_pitch * z;
    let depth = relative_depth + camera.projection.z;

    var output: VertexOutput;
    output.position = vec4<f32>(
        screen_x / (camera.projection.x * camera.projection.y),
        -screen_y / camera.projection.x,
        camera.projection.w * depth + camera.depth.x,
        depth
    );
    output.uv = input.uv;
    output.distance = length(vec3<f32>(screen_x, screen_y, depth));
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(ground_color_texture, clamp_sampler, input.uv);
    let shadow = textureSample(shadow_texture, clamp_sampler, input.uv);
    let ground_type = textureSample(ground_type_texture, clamp_sampler, input.uv);
    let detail_uv = input.uv * material_state.fog_params.w;
    let detail_0 = textureSample(detail_0_texture, wrap_sampler, detail_uv);
    let detail_1 = textureSample(detail_1_texture, wrap_sampler, detail_uv);
    let detail = mix(detail_0, detail_1, ground_type.r);

    let near_lift = material_state.terrain_color_contrast.w *
        max(1.0 - input.distance / 768.0, 0.0);
    let shade_factor = min(shadow.r + near_lift, 1.0);
    let lit = color.rgb * shade_factor *
        material_state.terrain_color_contrast.rgb * detail.rgb;

    var fog_factor = 1.0;
    if material_state.fog_color_enabled.w > 0.5 {
        let fog_start = material_state.fog_params.x;
        let fog_end = material_state.fog_params.y;
        let fog_max = material_state.fog_params.z;
        let fade = clamp((fog_end - input.distance) / (fog_end - fog_start), 0.0, 1.0);
        fog_factor = max(fade, 1.0 - fog_max);
    }

    let rgb = mix(material_state.fog_color_enabled.rgb, lit, fog_factor);
    return vec4<f32>(rgb, color.a * detail.a);
}
"#;

const TEXTURED_SHADER: &str = r#"
@group(0) @binding(0) var tdu_texture: texture_2d<f32>;
@group(0) @binding(1) var tdu_sampler: sampler;

struct CameraUniform {
    focus_height_exaggeration: vec4<f32>,
    rotation: vec4<f32>,
    projection: vec4<f32>,
    depth: vec4<f32>,
};
@group(1) @binding(0) var<uniform> camera: CameraUniform;

struct VertexInput {
    @location(0) position: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) alpha_params: vec2<f32>,
    @location(4) billboard_offset: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) alpha_params: vec2<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    let sin_yaw = camera.rotation.x;
    let cos_yaw = camera.rotation.y;
    let sin_pitch = camera.rotation.z;
    let cos_pitch = camera.rotation.w;

    var position = input.position.xyz;
    position.x += cos_yaw * input.billboard_offset.x;
    position.y += input.billboard_offset.y;
    position.z += sin_yaw * input.billboard_offset.x;

    let x = position.x - camera.focus_height_exaggeration.x;
    let y = (position.y - camera.focus_height_exaggeration.y) *
        camera.focus_height_exaggeration.w;
    let z = position.z - camera.focus_height_exaggeration.z;
    let screen_x = cos_yaw * x + sin_yaw * z;
    let screen_y = sin_yaw * sin_pitch * x - cos_pitch * y -
        cos_yaw * sin_pitch * z;
    let relative_depth = sin_yaw * cos_pitch * x + sin_pitch * y -
        cos_yaw * cos_pitch * z;
    let depth = relative_depth + camera.projection.z;

    var output: VertexOutput;
    output.position = vec4<f32>(
        screen_x / (camera.projection.x * camera.projection.y),
        -screen_y / camera.projection.x,
        camera.projection.w * depth + camera.depth.x,
        depth
    );
    output.uv = input.uv;
    output.color = input.color;
    output.alpha_params = input.alpha_params;
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(tdu_texture, tdu_sampler, input.uv);
    let alpha = texel.a * input.color.a;
    if input.alpha_params.x > 0.5 && alpha <= input.alpha_params.y {
        discard;
    }
    return vec4<f32>(texel.rgb * input.color.rgb, alpha);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct TerrainGpuVertex {
    pub position: [f32; 4],
    pub color: [f32; 4],
    pub billboard_offset: [f32; 2],
    pub _padding: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct TerrainMaterialGpuVertex {
    pub position: [f32; 4],
    pub uv: [f32; 2],
    pub distance: f32,
    pub _padding: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TerrainMaterialUniform {
    terrain_color_contrast: [f32; 4],
    fog_color_enabled: [f32; 4],
    fog_params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    focus_height_exaggeration: [f32; 4],
    rotation: [f32; 4],
    projection: [f32; 4],
    depth: [f32; 4],
}

#[derive(Clone, Copy)]
pub struct TerrainCameraState {
    pub focus_world_x: f32,
    pub focus_world_z: f32,
    pub center_height: f32,
    pub vertical_exaggeration: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub camera_distance: f32,
    pub fov_y_radians: f32,
    pub aspect: f32,
    pub near_plane: f32,
    pub far_plane: f32,
}

impl TerrainCameraState {
    fn uniform(self) -> CameraUniform {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        let tan_half_fov_y = (self.fov_y_radians * 0.5).tan().max(0.001);
        let projection_a = self.far_plane / (self.far_plane - self.near_plane);
        let projection_b = -(self.far_plane * self.near_plane) / (self.far_plane - self.near_plane);
        CameraUniform {
            focus_height_exaggeration: [
                self.focus_world_x,
                self.center_height,
                self.focus_world_z,
                self.vertical_exaggeration,
            ],
            rotation: [sin_yaw, cos_yaw, sin_pitch, cos_pitch],
            projection: [
                tan_half_fov_y,
                self.aspect.max(0.01),
                self.camera_distance.max(1.0),
                projection_a,
            ],
            depth: [projection_b, self.near_plane, self.far_plane, 0.0],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct TexturedGpuVertex {
    pub position: [f32; 4],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub alpha_params: [f32; 2],
    pub billboard_offset: [f32; 2],
}

#[derive(Clone)]
pub struct TextureUpload {
    pub bitmap_hash: u64,
    pub width: u16,
    pub height: u16,
    pub srgb: bool,
    pub rgba8: Arc<[u8]>,
    pub sampler_address: [u8; 3],
}

impl TextureUpload {
    fn identity_metadata(&self) -> (u64, u16, u16, bool, [u8; 3]) {
        (self.bitmap_hash, self.width, self.height, self.srgb, self.sampler_address)
    }
}
impl PartialEq for TextureUpload {
    fn eq(&self, other: &Self) -> bool { self.cmp(other) == Ordering::Equal }
}
impl Eq for TextureUpload {}
impl PartialOrd for TextureUpload {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> { Some(self.cmp(other)) }
}
impl Ord for TextureUpload {
    fn cmp(&self, other: &Self) -> Ordering {
        self.identity_metadata().cmp(&other.identity_metadata()).then_with(|| {
            if Arc::ptr_eq(&self.rgba8, &other.rgba8) { Ordering::Equal }
            else { self.rgba8.as_ref().cmp(other.rgba8.as_ref()) }
        })
    }
}
impl Hash for TextureUpload {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Fast candidate key; Eq compares the exact payload to resolve collisions.
        self.identity_metadata().hash(state);
    }
}

pub struct TexturedMeshBatch {
    pub texture: TextureUpload,
    pub blend_enabled: bool,
    pub vertices: Vec<TexturedGpuVertex>,
    pub indices: Vec<u32>,
}

pub struct TerrainMaterialBatch {
    /// Ground colour, shadow/AO, ground type, wrapped detail 0, wrapped detail 1.
    pub textures: [TextureUpload; 5],
    pub shader_state: TerrainShaderState,
    pub vertices: Vec<TerrainMaterialGpuVertex>,
    pub indices: Vec<u32>,
}

pub struct TerrainSceneUpload {
    pub vertices: Vec<TerrainGpuVertex>,
    pub indices: Vec<u32>,
    pub terrain_material_batches: Vec<TerrainMaterialBatch>,
    pub textured_batches: Vec<TexturedMeshBatch>,
}

pub fn append_grid_indices(columns: usize, rows: usize, base: u32, indices: &mut Vec<u32>) {
    if columns < 2 || rows < 2
        || columns.checked_mul(rows).and_then(|n| u32::try_from(n - 1).ok())
            .and_then(|last| base.checked_add(last)).is_none()
    {
        return;
    }

    for row in 0..rows - 1 {
        for column in 0..columns - 1 {
            let a = base + (row * columns + column) as u32;
            let b = a + 1;
            let d = base + ((row + 1) * columns + column) as u32;
            let c = d + 1;
            indices.extend_from_slice(&[a, d, b, b, d, c]);
        }
    }
}

struct GpuTexture {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

pub struct TerrainWgpuRenderer {
    pipeline: wgpu::RenderPipeline,
    terrain_material_pipeline: wgpu::RenderPipeline,
    terrain_material_bind_group_layout: wgpu::BindGroupLayout,
    terrain_clamp_sampler: wgpu::Sampler,
    terrain_wrap_sampler: wgpu::Sampler,
    textured_pipeline: wgpu::RenderPipeline,
    textured_opaque_pipeline: wgpu::RenderPipeline,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    #[allow(clippy::type_complexity)]
    texture_cache: Mutex<HashMap<TextureUpload, Arc<GpuTexture>>>,
    scene_cache: Mutex<Option<(u64, Arc<TerrainGpuBuffers>)>>,
    dynamic_scene_cache: Mutex<Option<(u64, Vec<PreparedTexturedBatch>)>>,
}

fn rgba8_mip_chain(width: u32, height: u32, base: &[u8], srgb: bool) -> Vec<(u32, u32, Vec<u8>)> {
    assert!(width > 0 && height > 0);
    let (width_usize, height_usize) = (width as usize, height as usize);
    assert_eq!(Some(base.len()), width_usize.checked_mul(height_usize).and_then(|n| n.checked_mul(4)));
    let linear = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let encode = |c: f32| {
        let srgb = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    let lut: [f32; 256] = std::array::from_fn(|index| linear(index as u8));
    let mut levels = vec![(width, height, base.to_vec())];
    let (mut sw, mut sh) = (width_usize, height_usize);
    while sw > 1 || sh > 1 {
        let (dw, dh) = ((sw / 2).max(1), (sh / 2).max(1));
        let src = &levels.last().unwrap().2;
        let mut dst = vec![0u8; dw * dh * 4];
        for y in 0..dh {
            for x in 0..dw {
                // Include the final odd source row/column in filtering.
                let (x0, x1) = (x * sw / dw, (x + 1) * sw / dw);
                let (y0, y1) = (y * sh / dh, (y + 1) * sh / dh);
                let count = (x1 - x0) * (y1 - y0);
                for channel in 0..4 {
                    let mut sum = 0u32;
                    let mut linear_sum = 0.0;
                    for sy in y0..y1 {
                        for sx in x0..x1 {
                            let v = src[(sy * sw + sx) * 4 + channel];
                            if srgb && channel < 3 { linear_sum += lut[v as usize]; }
                            else { sum += u32::from(v); }
                        }
                    }
                    dst[(y * dw + x) * 4 + channel] = if srgb && channel < 3 {
                        encode(linear_sum / count as f32)
                    } else { ((sum + count as u32 / 2) / count as u32) as u8 };
                }
            }
        }
        levels.push((dw as u32, dh as u32, dst));
        (sw, sh) = (dw, dh);
    }
    levels
}

impl TerrainWgpuRenderer {
    pub fn new(render_state: &egui_wgpu::RenderState) -> Self {
        let device = &render_state.device;
        crate::diagnostics::log(&format!(
            "wgpu device max_buffer_size={}",
            device.limits().max_buffer_size
        ));
        let depth_format = egui_wgpu::depth_format_from_bits(24, 0)
            .expect("24-bit depth format must be available for the wgpu renderer");

        let camera_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SunTDU camera layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("SunTDU camera uniform"),
            contents: bytemuck::bytes_of(&CameraUniform::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SunTDU camera bind group"),
            layout: &camera_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SunTDU terrain shader"),
            source: wgpu::ShaderSource::Wgsl(TERRAIN_SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SunTDU terrain pipeline layout"),
            bind_group_layouts: &[&camera_bind_group_layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("SunTDU terrain pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<TerrainGpuVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 0,
                            shader_location: 0,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 16,
                            shader_location: 1,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 32,
                            shader_location: 2,
                        },
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: render_state.target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let mut terrain_layout_entries = (0..5u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            })
            .collect::<Vec<_>>();
        terrain_layout_entries.extend([
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ]);
        let terrain_material_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SunTDU terrain material layout"),
                entries: &terrain_layout_entries,
            });
        let terrain_clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SunTDU terrain clamp sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let terrain_wrap_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SunTDU terrain wrap sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let terrain_material_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SunTDU terrain material shader"),
            source: wgpu::ShaderSource::Wgsl(TERRAIN_MATERIAL_SHADER.into()),
        });
        let terrain_material_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("SunTDU terrain material pipeline layout"),
                bind_group_layouts: &[
                    &terrain_material_bind_group_layout,
                    &camera_bind_group_layout,
                ],
                push_constant_ranges: &[],
            });
        let terrain_material_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("SunTDU terrain material pipeline"),
                layout: Some(&terrain_material_layout),
                vertex: wgpu::VertexState {
                    module: &terrain_material_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<TerrainMaterialGpuVertex>()
                            as wgpu::BufferAddress,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &[
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x4,
                                offset: 0,
                                shader_location: 0,
                            },
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x2,
                                offset: 16,
                                shader_location: 1,
                            },
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32,
                                offset: 24,
                                shader_location: 2,
                            },
                        ],
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &terrain_material_shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: render_state.target_format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::LessEqual,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("SunTDU object texture layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let textured_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SunTDU textured object shader"),
            source: wgpu::ShaderSource::Wgsl(TEXTURED_SHADER.into()),
        });
        let textured_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SunTDU textured object pipeline layout"),
            bind_group_layouts: &[&texture_bind_group_layout, &camera_bind_group_layout],
            push_constant_ranges: &[],
        });
        let create_textured_pipeline =
            |label: &'static str, blend: Option<wgpu::BlendState>, depth_write_enabled: bool| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&textured_layout),
                    vertex: wgpu::VertexState {
                        module: &textured_shader,
                        entry_point: Some("vs_main"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        buffers: &[wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<TexturedGpuVertex>()
                                as wgpu::BufferAddress,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &[
                                wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Float32x4,
                                    offset: 0,
                                    shader_location: 0,
                                },
                                wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Float32x2,
                                    offset: 16,
                                    shader_location: 1,
                                },
                                wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Float32x4,
                                    offset: 24,
                                    shader_location: 2,
                                },
                                wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Float32x2,
                                    offset: 40,
                                    shader_location: 3,
                                },
                                wgpu::VertexAttribute {
                                    format: wgpu::VertexFormat::Float32x2,
                                    offset: 48,
                                    shader_location: 4,
                                },
                            ],
                        }],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &textured_shader,
                        entry_point: Some("fs_main"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: render_state.target_format,
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: depth_format,
                        depth_write_enabled,
                        depth_compare: wgpu::CompareFunction::LessEqual,
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview: None,
                    cache: None,
                })
            };
        let textured_pipeline = create_textured_pipeline(
            "SunTDU alpha-blended object pipeline",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            false,
        );
        let textured_opaque_pipeline =
            create_textured_pipeline("SunTDU opaque/cutout object pipeline", None, true);

        Self {
            pipeline,
            terrain_material_pipeline,
            terrain_material_bind_group_layout,
            terrain_clamp_sampler,
            terrain_wrap_sampler,
            textured_pipeline,
            textured_opaque_pipeline,
            texture_bind_group_layout,
            camera_buffer,
            camera_bind_group,
            texture_cache: Mutex::new(HashMap::new()),
            scene_cache: Mutex::new(None),
            dynamic_scene_cache: Mutex::new(None),
        }
    }

    pub fn scene_is_cached(&self, scene_key: u64) -> bool {
        self.scene_cache
            .lock()
            .expect("terrain scene cache mutex poisoned")
            .as_ref()
            .is_some_and(|(cached_key, _)| *cached_key == scene_key)
    }

    pub fn dynamic_scene_is_cached(&self, scene_key: u64) -> bool {
        self.dynamic_scene_cache
            .lock()
            .expect("dynamic scene cache mutex poisoned")
            .as_ref()
            .is_some_and(|(cached_key, _)| *cached_key == scene_key)
    }

    pub fn paint_callback(
        self: &Arc<Self>,
        rect: egui::Rect,
        scene_key: u64,
        dynamic_scene_key: u64,
        camera: TerrainCameraState,
        scene_upload: Option<TerrainSceneUpload>,
        dynamic_textured_batches: Option<Vec<TexturedMeshBatch>>,
    ) -> egui::PaintCallback {
        egui_wgpu::Callback::new_paint_callback(
            rect,
            TerrainPaintCallback {
                renderer: Arc::clone(self),
                scene_key,
                dynamic_scene_key,
                camera,
                scene_upload,
                dynamic_textured_batches,
                buffers: Mutex::new(None),
            },
        )
    }

    fn texture_for_upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        upload: &TextureUpload,
    ) -> Arc<GpuTexture> {
        let key = upload.clone();
        let mut cache = self
            .texture_cache
            .lock()
            .expect("object texture cache mutex poisoned");
        if let Some(texture) = cache.get(&key) {
            return Arc::clone(texture);
        }

        let size = wgpu::Extent3d {
            width: u32::from(upload.width),
            height: u32::from(upload.height),
            depth_or_array_layers: 1,
        };
        let mip_chain = rgba8_mip_chain(size.width, size.height, &upload.rgba8, upload.srgb);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("SunTDU object 2DB texture"),
            size,
            mip_level_count: mip_chain.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if upload.srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (mip_level, (width, height, rgba8)) in mip_chain.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip_level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                rgba8,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(*height),
                },
                wgpu::Extent3d {
                    width: *width,
                    height: *height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let address_mode = |mode: u8| match mode {
            2 => wgpu::AddressMode::ClampToEdge,
            3 => wgpu::AddressMode::MirrorRepeat,
            4 => wgpu::AddressMode::ClampToEdge,
            _ => wgpu::AddressMode::Repeat,
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SunTDU object 2DB sampler"),
            address_mode_u: address_mode(upload.sampler_address[0]),
            address_mode_v: address_mode(upload.sampler_address[1]),
            address_mode_w: address_mode(upload.sampler_address[2]),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("SunTDU object 2DB bind group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let result = Arc::new(GpuTexture {
            _texture: texture,
            view,
            bind_group,
        });
        cache.insert(key, Arc::clone(&result));
        result
    }
}

struct TerrainGpuBuffers {
    chunks: Vec<GpuChunk>,
    terrain_material: Vec<PreparedTerrainMaterialBatch>,
    textured: Vec<PreparedTexturedBatch>,
}

struct GpuChunk {
    vertex: wgpu::Buffer,
    index: wgpu::Buffer,
    index_count: u32,
}

struct PreparedTerrainMaterialBatch {
    _textures: [Arc<GpuTexture>; 5],
    _uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    chunks: Vec<GpuChunk>,
}

struct PreparedTexturedBatch {
    texture: Arc<GpuTexture>,
    blend_enabled: bool,
    chunks: Vec<GpuChunk>,
}

struct TerrainPaintCallback {
    renderer: Arc<TerrainWgpuRenderer>,
    scene_key: u64,
    dynamic_scene_key: u64,
    camera: TerrainCameraState,
    scene_upload: Option<TerrainSceneUpload>,
    dynamic_textured_batches: Option<Vec<TexturedMeshBatch>>,
    buffers: Mutex<Option<Arc<TerrainGpuBuffers>>>,
}

fn partition_mesh<T: Copy>(
    vertices: &[T],
    indices: &[u32],
    max_vertices: usize,
    max_indices: usize,
    mut emit: impl FnMut(&[T], &[u32]),
) {
    assert!(max_vertices >= 3 && max_indices >= 3);
    let mut vertex_map = HashMap::<u32, u32>::new();
    let mut chunk_vertices = Vec::new();
    let mut chunk_indices = Vec::new();

    for triangle in indices.chunks_exact(3) {
        let additional = triangle
            .iter()
            .filter(|&&index| !vertex_map.contains_key(&index))
            .count();
        if !chunk_indices.is_empty()
            && (chunk_vertices.len() + additional > max_vertices
                || chunk_indices.len() + 3 > max_indices)
        {
            emit(&chunk_vertices, &chunk_indices);
            chunk_vertices.clear();
            chunk_indices.clear();
            vertex_map.clear();
        }
        for &index in triangle {
            let local_index = match vertex_map.get(&index) {
                Some(&local_index) => local_index,
                None => {
                    let local_index = chunk_vertices.len() as u32;
                    chunk_vertices.push(vertices[index as usize]);
                    vertex_map.insert(index, local_index);
                    local_index
                }
            };
            chunk_indices.push(local_index);
        }
    }
    if !chunk_indices.is_empty() {
        emit(&chunk_vertices, &chunk_indices);
    }
}

fn create_chunks<T: Pod + Copy>(
    device: &wgpu::Device,
    vertices: &[T],
    indices: &[u32],
    label: &'static str,
) -> Vec<GpuChunk> {
    if vertices.is_empty() || indices.is_empty() {
        return Vec::new();
    }
    if !indices.len().is_multiple_of(3)
        || indices.iter().any(|&index| index as usize >= vertices.len())
    {
        crate::diagnostics::log("skipping invalid terrain mesh index range");
        return Vec::new();
    }
    let max_buffer_size = device.limits().max_buffer_size as usize;
    let vertex_bytes = vertices.len().saturating_mul(std::mem::size_of::<T>());
    let index_bytes = indices.len().saturating_mul(std::mem::size_of::<u32>());
    let mut chunks = Vec::new();
    let mut emit = |vertices: &[T], indices: &[u32]| {
        let vertex = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("SunTDU world indices"),
            contents: bytemuck::cast_slice(indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        chunks.push(GpuChunk {
            vertex,
            index,
            index_count: indices.len() as u32,
        });
    };
    if vertex_bytes <= max_buffer_size && index_bytes <= max_buffer_size {
        emit(vertices, indices);
    } else {
        let max_vertices = (max_buffer_size / std::mem::size_of::<T>()).max(3);
        let max_indices = (max_buffer_size / std::mem::size_of::<u32>()).max(3);
        partition_mesh(vertices, indices, max_vertices, max_indices, &mut emit);
    }
    chunks
}

impl egui_wgpu::CallbackTrait for TerrainPaintCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &egui_wgpu::ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        _callback_resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        queue.write_buffer(
            &self.renderer.camera_buffer,
            0,
            bytemuck::bytes_of(&self.camera.uniform()),
        );

        let buffers = {
            let mut scene_cache = self
                .renderer
                .scene_cache
                .lock()
                .expect("terrain scene cache mutex poisoned");
            if let Some((cached_key, buffers)) = scene_cache.as_ref()
                && *cached_key == self.scene_key
            {
                Arc::clone(buffers)
            } else {
                let Some(upload) = self.scene_upload.as_ref() else {
                    *self
                        .buffers
                        .lock()
                        .expect("terrain GPU buffer mutex poisoned") = None;
                    return Vec::new();
                };

                let chunks = create_chunks(
                    device,
                    &upload.vertices,
                    &upload.indices,
                    "SunTDU terrain vertices",
                );
                let terrain_material = upload
                    .terrain_material_batches
                    .iter()
                    .map(|batch| {
                        let textures: [Arc<GpuTexture>; 5] = std::array::from_fn(|index| {
                            self.renderer
                                .texture_for_upload(device, queue, &batch.textures[index])
                        });
                        let state = batch.shader_state;
                        let uniform = TerrainMaterialUniform {
                            terrain_color_contrast: [
                                state.terrain_color[0],
                                state.terrain_color[1],
                                state.terrain_color[2],
                                state.terrain_contrast,
                            ],
                            fog_color_enabled: [
                                state.fog_color[0],
                                state.fog_color[1],
                                state.fog_color[2],
                                if state.fog_enabled { 1.0 } else { 0.0 },
                            ],
                            fog_params: [
                                state.fog_start,
                                state.fog_end,
                                state.fog_max_intensity,
                                96.0,
                            ],
                        };
                        let uniform_buffer =
                            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("SunTDU terrain material uniform"),
                                contents: bytemuck::bytes_of(&uniform),
                                usage: wgpu::BufferUsages::UNIFORM,
                            });
                        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("SunTDU terrain material bind group"),
                            layout: &self.renderer.terrain_material_bind_group_layout,
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource: wgpu::BindingResource::TextureView(&textures[0].view),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: wgpu::BindingResource::TextureView(&textures[1].view),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 2,
                                    resource: wgpu::BindingResource::TextureView(&textures[2].view),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 3,
                                    resource: wgpu::BindingResource::TextureView(&textures[3].view),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 4,
                                    resource: wgpu::BindingResource::TextureView(&textures[4].view),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 5,
                                    resource: wgpu::BindingResource::Sampler(
                                        &self.renderer.terrain_clamp_sampler,
                                    ),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 6,
                                    resource: wgpu::BindingResource::Sampler(
                                        &self.renderer.terrain_wrap_sampler,
                                    ),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 7,
                                    resource: uniform_buffer.as_entire_binding(),
                                },
                            ],
                        });
                        PreparedTerrainMaterialBatch {
                            _textures: textures,
                            _uniform: uniform_buffer,
                            bind_group,
                            chunks: create_chunks(
                                device,
                                &batch.vertices,
                                &batch.indices,
                                "SunTDU terrain material vertices",
                            ),
                        }
                    })
                    .collect();

                let textured = upload
                    .textured_batches
                    .iter()
                    .map(|batch| PreparedTexturedBatch {
                        texture: self
                            .renderer
                            .texture_for_upload(device, queue, &batch.texture),
                        blend_enabled: batch.blend_enabled,
                        chunks: create_chunks(
                            device,
                            &batch.vertices,
                            &batch.indices,
                            "SunTDU textured object vertices",
                        ),
                    })
                    .collect();

                let buffers = Arc::new(TerrainGpuBuffers {
                    chunks,
                    terrain_material,
                    textured,
                });
                *scene_cache = Some((self.scene_key, Arc::clone(&buffers)));
                buffers
            }
        };

        *self
            .buffers
            .lock()
            .expect("terrain GPU buffer mutex poisoned") = Some(buffers);

        let mut dynamic_scene_cache = self
            .renderer
            .dynamic_scene_cache
            .lock()
            .expect("dynamic scene cache mutex poisoned");
        let needs_dynamic_update = dynamic_scene_cache
            .as_ref()
            .is_none_or(|(cached_key, _)| *cached_key != self.dynamic_scene_key);
        if needs_dynamic_update {
            if let Some(batches) = self.dynamic_textured_batches.as_ref() {
                let prepared = batches
                    .iter()
                    .map(|batch| PreparedTexturedBatch {
                        texture: self
                            .renderer
                            .texture_for_upload(device, queue, &batch.texture),
                        blend_enabled: batch.blend_enabled,
                        chunks: create_chunks(
                            device,
                            &batch.vertices,
                            &batch.indices,
                            "SunTDU dynamic textured vertices",
                        ),
                    })
                    .collect();
                *dynamic_scene_cache = Some((self.dynamic_scene_key, prepared));
            } else {
                *dynamic_scene_cache = None;
            }
        }

        // Prepared batches hold active textures, so old sectors can be evicted.
        if self.scene_upload.is_some() || needs_dynamic_update {
            self.renderer.texture_cache.lock()
                .expect("object texture cache mutex poisoned")
                .retain(|_, texture| Arc::strong_count(texture) > 1);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        _callback_resources: &egui_wgpu::CallbackResources,
    ) {
        let buffers = self
            .buffers
            .lock()
            .expect("terrain GPU buffer mutex poisoned");
        let Some(buffers) = buffers.as_ref() else {
            return;
        };

        for batch in &buffers.terrain_material {
            render_pass.set_pipeline(&self.renderer.terrain_material_pipeline);
            render_pass.set_bind_group(0, &batch.bind_group, &[]);
            render_pass.set_bind_group(1, &self.renderer.camera_bind_group, &[]);
            for chunk in &batch.chunks {
                render_pass.set_vertex_buffer(0, chunk.vertex.slice(..));
                render_pass.set_index_buffer(chunk.index.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..chunk.index_count, 0, 0..1);
            }
        }

        render_pass.set_pipeline(&self.renderer.pipeline);
        render_pass.set_bind_group(0, &self.renderer.camera_bind_group, &[]);
        for chunk in &buffers.chunks {
            render_pass.set_vertex_buffer(0, chunk.vertex.slice(..));
            render_pass.set_index_buffer(chunk.index.slice(..), wgpu::IndexFormat::Uint32);
            render_pass.draw_indexed(0..chunk.index_count, 0, 0..1);
        }

        for batch in &buffers.textured {
            let pipeline = if batch.blend_enabled {
                &self.renderer.textured_pipeline
            } else {
                &self.renderer.textured_opaque_pipeline
            };
            render_pass.set_pipeline(pipeline);
            render_pass.set_bind_group(0, &batch.texture.bind_group, &[]);
            render_pass.set_bind_group(1, &self.renderer.camera_bind_group, &[]);
            for chunk in &batch.chunks {
                render_pass.set_vertex_buffer(0, chunk.vertex.slice(..));
                render_pass.set_index_buffer(chunk.index.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..chunk.index_count, 0, 0..1);
            }
        }

        let dynamic_scene_cache = self
            .renderer
            .dynamic_scene_cache
            .lock()
            .expect("dynamic scene cache mutex poisoned");
        let Some((cached_key, dynamic_textured)) = dynamic_scene_cache.as_ref() else {
            return;
        };
        if *cached_key != self.dynamic_scene_key {
            return;
        }
        for batch in dynamic_textured {
            let pipeline = if batch.blend_enabled {
                &self.renderer.textured_pipeline
            } else {
                &self.renderer.textured_opaque_pipeline
            };
            render_pass.set_pipeline(pipeline);
            render_pass.set_bind_group(0, &batch.texture.bind_group, &[]);
            render_pass.set_bind_group(1, &self.renderer.camera_bind_group, &[]);
            for chunk in &batch.chunks {
                render_pass.set_vertex_buffer(0, chunk.vertex.slice(..));
                render_pass.set_index_buffer(chunk.index.slice(..), wgpu::IndexFormat::Uint32);
                render_pass.draw_indexed(0..chunk.index_count, 0, 0..1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba8_mip_chain_reduces_high_frequency_detail() {
        let base = [
            0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255,
            0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255,
        ];
        let levels = rgba8_mip_chain(4, 2, &base, false);
        assert_eq!(levels.len(), 3);
        assert_eq!((levels[1].0, levels[1].1), (2, 1));
        assert_eq!(levels[1].2, vec![128, 128, 128, 255, 128, 128, 128, 255]);
        assert_eq!((levels[2].0, levels[2].1), (1, 1));
        assert_eq!(levels[2].2, vec![128, 128, 128, 255]);
    }

    #[test]
    fn texture_identity_includes_content_dimensions_sampler_and_color_space() {
        let first = TextureUpload { bitmap_hash: 7, width: 1, height: 1,
            srgb: false, rgba8: Arc::from([0u8, 0, 0, 255]), sampler_address: [1; 3] };
        let mut other = first.clone();
        assert!(first == other);
        other.rgba8 = Arc::from([1u8, 0, 0, 255]);
        assert!(first != other);
        let mut cache = HashMap::new();
        cache.insert(first.clone(), 1);
        cache.insert(other, 2);
        assert_eq!(cache.len(), 2);
        let mut other = first.clone(); other.srgb = true; assert!(first != other);
        other = first.clone(); other.width = 2; assert!(first != other);
        other = first.clone(); other.sampler_address = [2; 3]; assert!(first != other);
    }

    #[test]
    fn mips_include_odd_edges_and_filter_srgb_in_linear_space() {
        let odd = [0,0,0,255, 0,0,0,255, 255,255,255,255];
        assert_eq!(rgba8_mip_chain(3,1,&odd,false)[1].2, vec![85,85,85,255]);
        let contrast = [0,0,0,0, 255,255,255,255];
        assert_eq!(rgba8_mip_chain(2,1,&contrast,true)[1].2, vec![188,188,188,128]);
    }

    #[test]
    fn large_mesh_is_partitioned_without_index_loss() {
        let vertices = (0..12)
            .map(|i| TerrainGpuVertex {
                position: [i as f32, 0.0, 0.0, 1.0],
                color: [1.0; 4],
                billboard_offset: [0.0; 2],
                _padding: [0.0; 2],
            })
            .collect::<Vec<_>>();
        let indices = (0..12).collect::<Vec<u32>>();
        let mut recovered = Vec::new();
        let mut parts = 0;
        partition_mesh(&vertices, &indices, 5, 6, |verts, tris| {
            parts += 1;
            assert!(verts.len() <= 5 && tris.len() <= 6);
            recovered.extend(tris.iter().map(|i| verts[*i as usize].position[0] as u32));
        });
        assert_eq!(recovered, indices);
        assert_eq!(parts, 4);
    }

    #[test]
    fn two_by_two_grid_is_two_triangles() {
        let mut indices = Vec::new();
        append_grid_indices(2, 2, 0, &mut indices);
        assert_eq!(indices, vec![0, 2, 1, 1, 2, 3]);
    }

    #[test]
    fn grid_indices_cover_each_quad_once_and_honor_base() {
        let mut indices = Vec::new();
        append_grid_indices(3, 2, 10, &mut indices);
        assert_eq!(
            indices,
            vec![10, 13, 11, 11, 13, 14, 11, 14, 12, 12, 14, 15]
        );
    }
}
