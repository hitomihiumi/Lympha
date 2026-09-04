pub mod atlas;
pub mod camera;
pub mod frustum;
pub mod ui;

pub use crate::ui::UiLayer;

use crate::camera::Camera;
use crate::frustum::Frustum;
use egui_wgpu::ScreenDescriptor;
use glam::Vec3;
use lympha_mesh::{BlockVertex, SectionMesh};
use lympha_world::{ChunkPos, SectionPos, SECTION_SIZE};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use thiserror::Error;
use wgpu::util::DeviceExt;
use winit::window::Window;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("no suitable graphics adapter found")]
    NoAdapter,
    #[error("surface is not supported by the selected adapter")]
    UnsupportedSurface,
    #[error("failed to create surface: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    #[error("failed to request logical device: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),
}

const TERRAIN_SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    light_view_proj: mat4x4<f32>,
    params: vec4<f32>,
    sky: vec4<f32>,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;
@group(0) @binding(3) var shadow_tex: texture_depth_2d;
@group(0) @binding(4) var shadow_cmp: sampler_comparison;

// Not fully black, so an unlit cave stays readable instead of turning into a void.
const CAVE_FLOOR: f32 = 0.045;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) ao: f32,
    @location(2) shade: f32,
    @location(3) emissive: f32,
    @location(4) world_position: vec3<f32>,
    @location(5) shadow_position: vec4<f32>,
    @location(6) sky_light: f32,
    @location(7) block_light: f32,
};

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) ao: f32,
    @location(3) shade: f32,
    @location(4) emissive: f32,
    @location(5) sky_light: f32,
    @location(6) block_light: f32,
) -> VertexOutput {
    var out: VertexOutput;
    out.position = uniforms.view_proj * vec4<f32>(position, 1.0);
    out.uv = uv;
    out.ao = ao;
    out.shade = shade;
    out.emissive = emissive;
    out.world_position = position;
    out.shadow_position = uniforms.light_view_proj * vec4<f32>(position, 1.0);
    out.sky_light = sky_light;
    out.block_light = block_light;
    return out;
}

// params.x = shadow map on/off, params.y = sun intensity, params.z = ambient level.
// Sky light gates every daylight term, so anything roofed over goes dark; block
// light is independent of the time of day.
fn surface_light(sky_light: f32, block_light: f32, shade: f32, sun_visibility: f32) -> f32 {
    let sun = sky_light * uniforms.params.y * sun_visibility * shade;
    let ambient = sky_light * uniforms.params.z;
    let torch = block_light * 1.05;
    return max(sun * 0.72 + ambient, torch);
}

fn sample_shadow(shadow_position: vec4<f32>) -> f32 {
    let sp = shadow_position.xyz / shadow_position.w;
    if (sp.x < 0.0 || sp.x > 1.0 || sp.y < 0.0 || sp.y > 1.0 || sp.z > 1.0) {
        return 1.0;
    }
    let texel = 1.0 / 2048.0;
    let ref_depth = sp.z - 0.0022;
    let uv = vec2<f32>(sp.x, 1.0 - sp.y);
    var sum = 0.0;
    sum = sum + textureSampleCompareLevel(shadow_tex, shadow_cmp, uv, ref_depth);
    sum = sum + textureSampleCompareLevel(shadow_tex, shadow_cmp, uv + vec2<f32>(texel, 0.0), ref_depth);
    sum = sum + textureSampleCompareLevel(shadow_tex, shadow_cmp, uv + vec2<f32>(0.0, texel), ref_depth);
    sum = sum + textureSampleCompareLevel(shadow_tex, shadow_cmp, uv + vec2<f32>(texel, texel), ref_depth);
    return sum / 4.0;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(atlas, atlas_sampler, input.uv);
    if (color.a < 0.05) {
        discard;
    }
    // params.x == 0 means shadows are disabled: treat the whole world as lit.
    let sun_visibility = mix(1.0, sample_shadow(input.shadow_position), uniforms.params.x);
    let distance = distance(input.world_position, uniforms.camera.xyz);
    let held = clamp(1.15 - distance / 15.0, 0.0, 1.0) * 0.9;
    let light = max(surface_light(input.sky_light, input.block_light, input.shade, sun_visibility), held);
    let lit = mix(clamp(light * input.ao, CAVE_FLOOR, 1.25), 1.25, clamp(input.emissive, 0.0, 1.0));
    let fog_start = uniforms.camera.w * 0.82;
    let fog = smoothstep(fog_start, uniforms.camera.w * 0.98, distance);
    let sky = uniforms.sky.rgb;
    let shaded = color.rgb * lit;
    return vec4<f32>(mix(shaded, sky, fog), 1.0);
}
"#;

const WATER_SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    light_view_proj: mat4x4<f32>,
    params: vec4<f32>,
    sky: vec4<f32>,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;
@group(0) @binding(3) var shadow_tex: texture_depth_2d;
@group(0) @binding(4) var shadow_cmp: sampler_comparison;
@group(1) @binding(0) var<uniform> time: vec4<f32>;

const CAVE_FLOOR: f32 = 0.045;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) ao: f32,
    @location(2) shade: f32,
    @location(3) emissive: f32,
    @location(4) world_position: vec3<f32>,
    @location(5) shadow_position: vec4<f32>,
    @location(6) sky_light: f32,
    @location(7) block_light: f32,
};

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) ao: f32,
    @location(3) shade: f32,
    @location(4) emissive: f32,
    @location(5) sky_light: f32,
    @location(6) block_light: f32,
) -> VertexOutput {
    var out: VertexOutput;
    out.position = uniforms.view_proj * vec4<f32>(position, 1.0);
    out.uv = uv;
    out.ao = ao;
    out.shade = shade;
    out.emissive = emissive;
    out.world_position = position;
    out.shadow_position = uniforms.light_view_proj * vec4<f32>(position, 1.0);
    out.sky_light = sky_light;
    out.block_light = block_light;
    return out;
}

// params.x = shadow map on/off, params.y = sun intensity, params.z = ambient level.
// Sky light gates every daylight term, so anything roofed over goes dark; block
// light is independent of the time of day.
fn surface_light(sky_light: f32, block_light: f32, shade: f32, sun_visibility: f32) -> f32 {
    let sun = sky_light * uniforms.params.y * sun_visibility * shade;
    let ambient = sky_light * uniforms.params.z;
    let torch = block_light * 1.05;
    return max(sun * 0.72 + ambient, torch);
}

fn sample_shadow(shadow_position: vec4<f32>) -> f32 {
    let sp = shadow_position.xyz / shadow_position.w;
    if (sp.x < 0.0 || sp.x > 1.0 || sp.y < 0.0 || sp.y > 1.0 || sp.z > 1.0) {
        return 1.0;
    }
    let texel = 1.0 / 2048.0;
    let ref_depth = sp.z - 0.0022;
    let uv = vec2<f32>(sp.x, 1.0 - sp.y);
    var sum = 0.0;
    sum = sum + textureSampleCompareLevel(shadow_tex, shadow_cmp, uv, ref_depth);
    sum = sum + textureSampleCompareLevel(shadow_tex, shadow_cmp, uv + vec2<f32>(texel, 0.0), ref_depth);
    sum = sum + textureSampleCompareLevel(shadow_tex, shadow_cmp, uv + vec2<f32>(0.0, texel), ref_depth);
    sum = sum + textureSampleCompareLevel(shadow_tex, shadow_cmp, uv + vec2<f32>(texel, texel), ref_depth);
    return sum / 4.0;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(atlas, atlas_sampler, input.uv);
    let distance = distance(input.world_position, uniforms.camera.xyz);
    let fog_start = uniforms.camera.w * 0.82;
    let fog = smoothstep(fog_start, uniforms.camera.w * 0.98, distance);
    let sky = uniforms.sky.rgb;
    let sun_visibility = mix(1.0, sample_shadow(input.shadow_position), uniforms.params.x);
    let held = clamp(1.15 - distance / 15.0, 0.0, 1.0) * 0.9;
    let light = max(surface_light(input.sky_light, input.block_light, input.shade, sun_visibility), held);
    var shaded = color.rgb * clamp(light * input.ao, CAVE_FLOOR, 1.25);
    let shimmer = 0.88
        + 0.12 * sin(time.x * 1.6 + input.world_position.x * 1.7 + input.world_position.z * 2.3);
    shaded = shaded * shimmer;
    return vec4<f32>(mix(shaded, sky, fog), 0.72);
}
"#;

const HIGHLIGHT_SHADER: &str = r#"
struct CameraUniforms {
    view_proj: mat4x4<f32>,
};
struct BlockOrigin {
    origin: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: CameraUniforms;
@group(1) @binding(0) var<uniform> block: BlockOrigin;

@vertex
fn vs_main(@location(0) corner: vec3<f32>) -> @builtin(position) vec4<f32> {
    let inflated = corner * 1.004 - vec3<f32>(0.002);
    return camera.view_proj * vec4<f32>(inflated + block.origin.xyz, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return vec4<f32>(0.02, 0.02, 0.02, 1.0);
}
"#;

const CUBE_EDGE_VERTICES: [[f32; 3]; 24] = [
    [0.0, 0.0, 0.0], [1.0, 0.0, 0.0],
    [1.0, 0.0, 0.0], [1.0, 0.0, 1.0],
    [1.0, 0.0, 1.0], [0.0, 0.0, 1.0],
    [0.0, 0.0, 1.0], [0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0], [1.0, 1.0, 0.0],
    [1.0, 1.0, 0.0], [1.0, 1.0, 1.0],
    [1.0, 1.0, 1.0], [0.0, 1.0, 1.0],
    [0.0, 1.0, 1.0], [0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0], [0.0, 1.0, 0.0],
    [1.0, 0.0, 0.0], [1.0, 1.0, 0.0],
    [1.0, 0.0, 1.0], [1.0, 1.0, 1.0],
    [0.0, 0.0, 1.0], [0.0, 1.0, 1.0],
];

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FrameUniforms {
    view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    light_view_proj: [[f32; 4]; 4],
    params: [f32; 4],
    sky: [f32; 4],
}

pub struct FrameParams<'a, 'b> {
    pub camera: &'a Camera,
    pub ui: Option<UiFrame<'a, 'b>>,
    pub highlight: Option<[f32; 3]>,
    pub sky: [f32; 3],
    pub sun_dir: [f32; 3],
    pub light_intensity: f32,
    pub ambient: f32,
}

const SHADOW_MAP_SIZE: u32 = 2048;

struct MeshBuffers {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
}

#[derive(Default)]
struct SectionBuffers {
    opaque: Option<MeshBuffers>,
    transparent: Option<MeshBuffers>,
}

#[derive(Default)]
pub struct SectionStore {
    sections: HashMap<SectionPos, SectionBuffers>,
}

impl SectionStore {
    pub fn len(&self) -> usize {
        self.sections.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }
}

pub struct Renderer {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub adapter_info: wgpu::AdapterInfo,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    needs_reconfigure: bool,
    terrain_pipeline: wgpu::RenderPipeline,
    terrain_bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    water_pipeline: wgpu::RenderPipeline,
    water_time_buffer: wgpu::Buffer,
    water_time_bg: wgpu::BindGroup,
    shadow_view: wgpu::TextureView,
    shadow_uniform: wgpu::Buffer,
    shadow_bg: wgpu::BindGroup,
    shadow_pipeline: wgpu::RenderPipeline,
    shadows_enabled: bool,
    shadow_extent: f32,
    started: Instant,
    highlight_pipeline: wgpu::RenderPipeline,
    highlight_camera_bg: wgpu::BindGroup,
    highlight_offset_buffer: wgpu::Buffer,
    highlight_offset_bg: wgpu::BindGroup,
    highlight_verts: wgpu::Buffer,
    depth_view: wgpu::TextureView,
    store: SectionStore,
    drawn_sections: usize,
}

pub struct UiFrame<'layer, 'prims> {
    pub layer: &'layer mut UiLayer,
    pub prims: &'prims [egui::ClippedPrimitive],
    pub screen: ScreenDescriptor,
}

impl Renderer {
    pub fn new(
        window: Arc<Window>,
        width: u32,
        height: u32,
        vsync: bool,
    ) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            backend_options: wgpu::BackendOptions::default(),
            display: None,
        });
        let surface = instance.create_surface(window)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .map_err(|_| RenderError::NoAdapter)?;
        let adapter_info = adapter.get_info();
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
        let mut config = surface
            .get_default_config(&adapter, width.max(1), height.max(1))
            .ok_or(RenderError::UnsupportedSurface)?;
        config.present_mode = if vsync {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        config.desired_maximum_frame_latency = 2;
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lympha-terrain"),
            source: wgpu::ShaderSource::Wgsl(TERRAIN_SHADER.into()),
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lympha-frame-uniforms"),
            size: std::mem::size_of::<FrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lympha-atlas"),
            size: wgpu::Extent3d {
                width: atlas::ATLAS_PX,
                height: atlas::ATLAS_PX,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_data = atlas::placeholder_atlas();
        queue.write_texture(
            atlas_texture.as_image_copy(),
            &atlas_data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(atlas::ATLAS_PX * 4),
                rows_per_image: Some(atlas::ATLAS_PX),
            },
            wgpu::Extent3d {
                width: atlas::ATLAS_PX,
                height: atlas::ATLAS_PX,
                depth_or_array_layers: 1,
            },
        );
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("lympha-atlas-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lympha-terrain-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(
                            std::mem::size_of::<FrameUniforms>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let shadow_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lympha-shadow-map"),
            size: wgpu::Extent3d {
                width: SHADOW_MAP_SIZE,
                height: SHADOW_MAP_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth24Plus,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_view = shadow_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("lympha-shadow-sampler"),
            compare: Some(wgpu::CompareFunction::Less),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let shadow_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lympha-shadow-uniform"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lympha-shadow-uniform-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(64),
                },
                count: None,
            }],
        });
        let shadow_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-shadow-uniform-bg"),
            layout: &shadow_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_uniform.as_entire_binding(),
            }],
        });
        let terrain_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-terrain-bg"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&atlas_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&shadow_sampler),
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lympha-terrain-pl"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let terrain_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lympha-terrain-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<BlockVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            offset: 0,
                            shader_location: 0,
                            format: wgpu::VertexFormat::Float32x3,
                        },
                        wgpu::VertexAttribute {
                            offset: 12,
                            shader_location: 1,
                            format: wgpu::VertexFormat::Float32x2,
                        },
                        wgpu::VertexAttribute {
                            offset: 20,
                            shader_location: 2,
                            format: wgpu::VertexFormat::Float32,
                        },
                        wgpu::VertexAttribute {
                            offset: 24,
                            shader_location: 3,
                            format: wgpu::VertexFormat::Float32,
                        },
                        wgpu::VertexAttribute {
                            offset: 28,
                            shader_location: 4,
                            format: wgpu::VertexFormat::Float32,
                        },
                        wgpu::VertexAttribute {
                            offset: 32,
                            shader_location: 5,
                            format: wgpu::VertexFormat::Float32,
                        },
                        wgpu::VertexAttribute {
                            offset: 36,
                            shader_location: 6,
                            format: wgpu::VertexFormat::Float32,
                        },
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(config.format.into())],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        let highlight_camera_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("lympha-highlight-camera-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(64),
                    },
                    count: None,
                }],
            });
        let highlight_offset_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("lympha-highlight-offset-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(16),
                    },
                    count: None,
                }],
            });
        let highlight_camera_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-highlight-camera-bg"),
            layout: &highlight_camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });
        let highlight_offset_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lympha-highlight-offset"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let highlight_offset_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-highlight-offset-bg"),
            layout: &highlight_offset_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: highlight_offset_buffer.as_entire_binding(),
            }],
        });
        let highlight_verts = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lympha-highlight-verts"),
            contents: bytemuck::cast_slice(&CUBE_EDGE_VERTICES),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let highlight_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lympha-highlight"),
            source: wgpu::ShaderSource::Wgsl(HIGHLIGHT_SHADER.into()),
        });
        let highlight_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lympha-highlight-pl"),
            bind_group_layouts: &[Some(&highlight_camera_bgl), Some(&highlight_offset_bgl)],
            immediate_size: 0,
        });
        let highlight_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lympha-highlight-pipeline"),
            layout: Some(&highlight_layout),
            vertex: wgpu::VertexState {
                module: &highlight_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 12,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[wgpu::VertexAttribute {
                        offset: 0,
                        shader_location: 0,
                        format: wgpu::VertexFormat::Float32x3,
                    }],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &highlight_module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(config.format.into())],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        let shadow_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lympha-shadow"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
                @group(0) @binding(0) var<uniform> light_view_proj: mat4x4<f32>;
                @vertex
                fn vs_main(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
                    return light_view_proj * vec4<f32>(position, 1.0);
                }
                "#
                .into(),
            ),
        });
        let shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("lympha-shadow-pl"),
                bind_group_layouts: &[Some(&shadow_bgl)],
                immediate_size: 0,
            });
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lympha-shadow-pipeline"),
            layout: Some(&shadow_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shadow_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<BlockVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[wgpu::VertexAttribute {
                        offset: 0,
                        shader_location: 0,
                        format: wgpu::VertexFormat::Float32x3,
                    }],
                })],
            },
            fragment: None,
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Front),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        let depth_view = create_depth_view(&device, config.width, config.height);
        let water_time_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lympha-water-time"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let water_time_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lympha-water-time-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(16),
                },
                count: None,
            }],
        });
        let water_time_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-water-time-bg"),
            layout: &water_time_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: water_time_buffer.as_entire_binding(),
            }],
        });
        let water_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lympha-water"),
            source: wgpu::ShaderSource::Wgsl(WATER_SHADER.into()),
        });
        let water_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lympha-water-pl"),
            bind_group_layouts: &[Some(&bind_group_layout), Some(&water_time_bgl)],
            immediate_size: 0,
        });
        let water_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lympha-water-pipeline"),
            layout: Some(&water_layout),
            vertex: wgpu::VertexState {
                module: &water_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<BlockVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            offset: 0,
                            shader_location: 0,
                            format: wgpu::VertexFormat::Float32x3,
                        },
                        wgpu::VertexAttribute {
                            offset: 12,
                            shader_location: 1,
                            format: wgpu::VertexFormat::Float32x2,
                        },
                        wgpu::VertexAttribute {
                            offset: 20,
                            shader_location: 2,
                            format: wgpu::VertexFormat::Float32,
                        },
                        wgpu::VertexAttribute {
                            offset: 24,
                            shader_location: 3,
                            format: wgpu::VertexFormat::Float32,
                        },
                        wgpu::VertexAttribute {
                            offset: 28,
                            shader_location: 4,
                            format: wgpu::VertexFormat::Float32,
                        },
                        wgpu::VertexAttribute {
                            offset: 32,
                            shader_location: 5,
                            format: wgpu::VertexFormat::Float32,
                        },
                        wgpu::VertexAttribute {
                            offset: 36,
                            shader_location: 6,
                            format: wgpu::VertexFormat::Float32,
                        },
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &water_module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format.into(),
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        tracing::info!(
            adapter = %adapter_info.name,
            backend = ?adapter_info.backend,
            format = ?config.format,
            present_mode = ?config.present_mode,
            "graphics context ready"
        );
        Ok(Self {
            instance,
            adapter,
            adapter_info,
            device,
            queue,
            surface,
            config,
            needs_reconfigure: false,
            terrain_pipeline,
            terrain_bind_group,
            uniform_buffer,
            water_pipeline,
            water_time_buffer,
            water_time_bg,
            shadow_view,
            shadow_uniform,
            shadow_bg,
            shadow_pipeline,
            shadows_enabled: true,
            shadow_extent: 300.0,
            started: Instant::now(),
            highlight_pipeline,
            highlight_camera_bg,
            highlight_offset_buffer,
            highlight_offset_bg,
            highlight_verts,
            depth_view,
            store: SectionStore::default(),
            drawn_sections: 0,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.depth_view = create_depth_view(&self.device, width, height);
    }

    pub fn set_shadows(&mut self, enabled: bool) {
        if self.shadows_enabled != enabled {
            tracing::info!(enabled, "shadows toggled");
        }
        self.shadows_enabled = enabled;
    }

    pub fn set_shadow_extent(&mut self, extent: f32) {
        self.shadow_extent = extent.max(64.0);
    }

    pub fn set_vsync(&mut self, vsync: bool) {
        let mode = if vsync {
            wgpu::PresentMode::AutoVsync
        } else {
            wgpu::PresentMode::AutoNoVsync
        };
        if self.config.present_mode == mode {
            return;
        }
        self.config.present_mode = mode;
        self.surface.configure(&self.device, &self.config);
        tracing::info!(present_mode = ?mode, "vsync updated");
    }

    pub fn upload_section(&mut self, pos: SectionPos, mesh: &SectionMesh) {
        if mesh.is_empty() {
            self.remove_section(pos);
            return;
        }
        let to_buffers = |data: &lympha_mesh::MeshData| -> Option<MeshBuffers> {
            if data.is_empty() {
                return None;
            }
            Some(MeshBuffers {
                vertices: self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: None,
                        contents: bytemuck::cast_slice(&data.vertices),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
                indices: self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: None,
                        contents: bytemuck::cast_slice(&data.indices),
                        usage: wgpu::BufferUsages::INDEX,
                    }),
                index_count: data.indices.len() as u32,
            })
        };
        let entry = self
            .store
            .sections
            .entry(pos)
            .or_insert_with(SectionBuffers::default);
        entry.opaque = to_buffers(&mesh.opaque);
        entry.transparent = to_buffers(&mesh.transparent);
        if entry.opaque.is_none() && entry.transparent.is_none() {
            self.store.sections.remove(&pos);
        }
    }

    pub fn remove_section(&mut self, pos: SectionPos) {
        self.store.sections.remove(&pos);
    }

    pub fn remove_column(&mut self, pos: ChunkPos) {
        self.store
            .sections
            .retain(|section, _| section.to_chunk() != pos);
    }

    pub fn section_count(&self) -> usize {
        self.store.len()
    }

    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn drawn_sections(&self) -> usize {
        self.drawn_sections
    }

    pub fn render(&mut self, frame_params: FrameParams<'_, '_>) -> Result<(), RenderError> {
        let camera = frame_params.camera;
        let ui = frame_params.ui;
        let highlight = frame_params.highlight;
        if self.needs_reconfigure {
            self.needs_reconfigure = false;
            self.surface.configure(&self.device, &self.config);
        }
        let surface_frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(surface_frame) => surface_frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(surface_frame) => {
                self.needs_reconfigure = true;
                surface_frame
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.needs_reconfigure = true;
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                tracing::error!("surface validation error while acquiring frame");
                return Ok(());
            }
        };
        let aspect = self.config.width as f32 / self.config.height.max(1) as f32;
        let view_proj = camera.view_proj(aspect);

        let snap = 4.0;
        let target = Vec3::new(
            (camera.position.x / snap).floor() * snap,
            (camera.position.y / snap).floor() * snap,
            (camera.position.z / snap).floor() * snap,
        );
        let extent = self.shadow_extent.max(64.0);
        let sun = glam::Vec3::from(frame_params.sun_dir).normalize_or_zero();
        let light_eye = target - sun * 260.0;
        let light_view = glam::camera::rh::view::look_to_mat4(light_eye, sun, glam::Vec3::Y);
        let light_proj = glam::camera::rh::proj::directx::orthographic(
            -extent, extent, -extent, extent, 1.0, 640.0,
        );
        let light_view_proj = light_proj * light_view;

        let uniforms = FrameUniforms {
            view_proj: view_proj.to_cols_array_2d(),
            camera: [
                camera.position.x,
                camera.position.y,
                camera.position.z,
                camera.zfar,
            ],
            light_view_proj: light_view_proj.to_cols_array_2d(),
            params: [
                if self.shadows_enabled { 1.0 } else { 0.0 },
                frame_params.light_intensity,
                frame_params.ambient,
                0.0,
            ],
            sky: [
                frame_params.sky[0],
                frame_params.sky[1],
                frame_params.sky[2],
                1.0,
            ],
        };
        self.queue
            .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
        self.queue.write_buffer(
            &self.shadow_uniform,
            0,
            bytemuck::bytes_of(&light_view_proj.to_cols_array_2d()),
        );
        let frustum = Frustum::from_view_proj(&view_proj);
        let light_frustum = Frustum::from_view_proj(&light_view_proj);
        if let Some(origin) = highlight {
            self.queue.write_buffer(
                &self.highlight_offset_buffer,
                0,
                bytemuck::bytes_of(&[origin[0], origin[1], origin[2], 0.0f32]),
            );
        }

        let view = surface_frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("lympha-frame"),
            });
        let mut drawn = 0usize;
        let mut transparent_visible: Vec<(f32, &SectionBuffers)> = Vec::new();
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lympha-shadow-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut pass = pass.forget_lifetime();
            pass.set_pipeline(&self.shadow_pipeline);
            pass.set_bind_group(0, &self.shadow_bg, &[]);
            for (pos, buffers) in self.store.sections.iter() {
                let Some(opaque) = &buffers.opaque else {
                    continue;
                };
                if opaque.index_count == 0 {
                    continue;
                }
                let block_origin = pos.block_origin();
                let min = Vec3::new(
                    block_origin.x as f32,
                    block_origin.y as f32,
                    block_origin.z as f32,
                );
                let max = min + Vec3::splat(SECTION_SIZE as f32);
                if !light_frustum.contains_aabb(min, max) {
                    continue;
                }
                pass.set_vertex_buffer(0, opaque.vertices.slice(..));
                pass.set_index_buffer(opaque.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..opaque.index_count, 0, 0..1);
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lympha-terrain-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: frame_params.sky[0] as f64,
                            g: frame_params.sky[1] as f64,
                            b: frame_params.sky[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.terrain_pipeline);
            pass.set_bind_group(0, &self.terrain_bind_group, &[]);
            for (pos, buffers) in self.store.sections.iter() {
                if buffers
                    .opaque
                    .as_ref()
                    .map(|b| b.index_count == 0)
                    .unwrap_or(true)
                    && buffers
                        .transparent
                        .as_ref()
                        .map(|b| b.index_count == 0)
                        .unwrap_or(true)
                {
                    continue;
                }
                let block_origin = pos.block_origin();
                let min = Vec3::new(
                    block_origin.x as f32,
                    block_origin.y as f32,
                    block_origin.z as f32,
                );
                let max = min + Vec3::splat(SECTION_SIZE as f32);
                if !frustum.contains_aabb(min, max) {
                    continue;
                }
                if let Some(opaque) = &buffers.opaque {
                    drawn += 1;
                    pass.set_vertex_buffer(0, opaque.vertices.slice(..));
                    pass.set_index_buffer(opaque.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..opaque.index_count, 0, 0..1);
                }
                if let Some(_transparent) = &buffers.transparent {
                    let center = min + Vec3::splat(SECTION_SIZE as f32 / 2.0);
                    let distance = center.distance_squared(camera.position);
                    transparent_visible.push((distance, buffers));
                }
            }
            if highlight.is_some() {
                pass.set_pipeline(&self.highlight_pipeline);
                pass.set_bind_group(0, &self.highlight_camera_bg, &[]);
                pass.set_bind_group(1, &self.highlight_offset_bg, &[]);
                pass.set_vertex_buffer(0, self.highlight_verts.slice(..));
                pass.draw(0..24, 0..1);
            }
        }
        transparent_visible.sort_by(|a, b| b.0.total_cmp(&a.0));
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lympha-water-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut pass = pass.forget_lifetime();
            pass.set_pipeline(&self.water_pipeline);
            pass.set_bind_group(0, &self.terrain_bind_group, &[]);
            pass.set_bind_group(1, &self.water_time_bg, &[]);
            for (_, buffers) in &transparent_visible {
                if let Some(transparent) = &buffers.transparent {
                    pass.set_vertex_buffer(0, transparent.vertices.slice(..));
                    pass.set_index_buffer(transparent.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..transparent.index_count, 0, 0..1);
                }
            }
        }

        let elapsed = self.started.elapsed().as_secs_f32();
        self.queue.write_buffer(
            &self.water_time_buffer,
            0,
            bytemuck::bytes_of(&[elapsed, 0.0f32, 0.0, 0.0]),
        );
        if let Some(frame) = ui {
            frame.layer.update_buffers(
                &self.device,
                &self.queue,
                &mut encoder,
                frame.prims,
                &frame.screen,
            );
            {
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("lympha-ui-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                let mut pass = pass.forget_lifetime();
                frame.layer.render(&mut pass, frame.prims, &frame.screen);
            }
        }
        self.drawn_sections = drawn;
        self.queue.submit([encoder.finish()]);
        self.queue.present(surface_frame);
        Ok(())
    }
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lympha-depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24Plus,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}
