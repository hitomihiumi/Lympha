//! The world renderer.
//!
//! Frame layout, in order:
//!
//! 1. **depth prepass** - opaque geometry, positions and the alpha test only.
//!    Everything after it is shaded exactly once per visible pixel instead of
//!    once per drawn fragment, which is where most of the old cost went.
//! 2. **world pass** into a floating point target - sky, terrain, block outline.
//! 3. **water pass** - reads the scene depth and a copy of the scene colour for
//!    screen space reflections.
//! 4. **bloom** - a small mip chain, threshold on the way down, tent filter on
//!    the way back up.
//! 5. **composite** - bloom, exposure and the ACES tonemap into the swapchain.
//! 6. **interface**.
//!
//! Lighting runs in linear radiance the whole way through and is only mapped to
//! display range in step 5. See `shaders/common.wgsl` for the model itself.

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

/// WGSL has no include directive, so the shared prelude is pasted in front of
/// each world shader here instead.
const COMMON_WGSL: &str = include_str!("../shaders/common.wgsl");
const TERRAIN_WGSL: &str = include_str!("../shaders/terrain.wgsl");
const SKY_WGSL: &str = include_str!("../shaders/sky.wgsl");
const WATER_WGSL: &str = include_str!("../shaders/water.wgsl");
const HIGHLIGHT_WGSL: &str = include_str!("../shaders/highlight.wgsl");
const POST_WGSL: &str = include_str!("../shaders/post.wgsl");

fn world_shader(body: &str) -> String {
    format!("{COMMON_WGSL}\n{body}")
}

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
    inv_view_proj: [[f32; 4]; 4],
    camera: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    sky_horizon: [f32; 4],
    sky_zenith: [f32; 4],
    ambient: [f32; 4],
    params: [f32; 4],
    world_origin: [f32; 4],
    world_size: [f32; 4],
    toggles: [f32; 4],
    shadow_params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PostUniforms {
    params: [f32; 4],
}

/// Everything the renderer needs that changes from frame to frame.
///
/// The colour fields come straight from `lympha_world::daylight`, so the time of
/// day is decided in one place and merely transported here.
pub struct FrameParams<'a, 'b> {
    pub camera: &'a Camera,
    pub ui: Option<UiFrame<'a, 'b>>,
    pub highlight: Option<[f32; 3]>,
    /// Sky colour at the horizon.
    pub sky_horizon: [f32; 3],
    /// Sky colour straight up.
    pub sky_zenith: [f32; 3],
    /// Tint of the direct sun or moon.
    pub sun_color: [f32; 3],
    /// Tint of the sky light that reaches shaded surfaces.
    pub ambient_color: [f32; 3],
    /// Direction the sunlight travels.
    pub sun_dir: [f32; 3],
    pub light_intensity: f32,
    pub ambient: f32,
    pub underwater: bool,
    /// Overall brightness before the tonemap. 1.0 is neutral.
    pub exposure: f32,
    /// Strength of the light the player carries. 0.0 turns it off.
    pub lantern: f32,
    /// Bloom strength. 0.0 skips the bloom passes entirely.
    pub bloom: f32,
    /// How far the world is actually drawn, in blocks. Anchors the distance haze.
    pub view_distance: f32,
    /// Screen-space reflections on water. The single most expensive effect in
    /// the frame, and the first thing to turn off on a tight budget.
    pub reflections: bool,
    /// Angular radius of the sun used for the shadow penumbra, as a tangent.
    /// 0.0 gives hard edges even in the soft setting.
    pub shadow_spread: f32,
    /// Maximum length of a shadow ray in blocks.
    pub shadow_distance: f32,
}

pub struct UiFrame<'layer, 'prims> {
    pub layer: &'layer mut UiLayer,
    pub prims: &'prims [egui::ClippedPrimitive],
    pub screen: ScreenDescriptor,
}

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Floating point, so a torch flame and a sunlit wall keep their real ratio all
/// the way to the tonemap.
const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Default maximum length of a shadow ray in blocks, until settings say otherwise.
pub const DEFAULT_SHADOW_DISTANCE: f32 = 34.0;
/// Default angular radius of the shadowed sun, as a tangent.
pub const DEFAULT_SHADOW_SPREAD: f32 = 0.05;
/// Bloom mip levels below half resolution. Four reaches wide enough to glow.
const BLOOM_MIPS: usize = 4;

/// Sections to draw this frame, each paired with its squared distance to the eye.
type DrawList<'a> = Vec<(f32, &'a SectionBuffers)>;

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

/// One level of the bloom chain, with the bind group that reads it.
struct BloomMip {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    source_bg: wgpu::BindGroup,
}

/// Every screen-sized resource. Rebuilt as a unit on resize, which keeps the
/// bind groups that point at these views from ever going stale one by one.
struct Targets {
    _depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
    hdr: wgpu::Texture,
    hdr_view: wgpu::TextureView,
    scene_copy: wgpu::Texture,
    /// Scene depth plus the colour copy, for the water pass.
    scene_bg: wgpu::BindGroup,
    /// Reads the HDR target, for the bloom threshold pass.
    hdr_source_bg: wgpu::BindGroup,
    /// Reads the HDR target and the finished bloom, for the tonemap.
    composite_bg: wgpu::BindGroup,
    bloom: Vec<BloomMip>,
    width: u32,
    height: u32,
}

impl Targets {
    fn new(
        device: &wgpu::Device,
        scene_bgl: &wgpu::BindGroupLayout,
        post_bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        post_buffer: &wgpu::Buffer,
        width: u32,
        height: u32,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let extent = |w: u32, h: u32| wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        };
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lympha-depth"),
            size: extent(width, height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        let hdr = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lympha-hdr"),
            size: extent(width, height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let hdr_view = hdr.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_copy = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lympha-scene-copy"),
            size: extent(width, height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let scene_copy_view = scene_copy.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-scene-bg"),
            layout: scene_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&scene_copy_view),
                },
            ],
        });

        let mut mip_textures = Vec::with_capacity(BLOOM_MIPS);
        let mut mip_views = Vec::with_capacity(BLOOM_MIPS);
        for level in 0..BLOOM_MIPS {
            let divisor = 1u32 << (level as u32 + 1);
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("lympha-bloom-mip"),
                size: extent(width / divisor, height / divisor),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            mip_views.push(texture.create_view(&wgpu::TextureViewDescriptor::default()));
            mip_textures.push(texture);
        }
        // One layout serves every post pipeline, so each bind group has to fill
        // the second texture slot as well. Only the composite actually reads it;
        // everywhere else it repeats the source, because a texture bound while
        // the same pass renders into it is a validation error even if unused.
        let bind = |label: &str, source: &wgpu::TextureView, bloom: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: post_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(bloom),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: post_buffer.as_entire_binding(),
                    },
                ],
            })
        };
        let hdr_source_bg = bind("lympha-hdr-source-bg", &hdr_view, &hdr_view);
        let composite_bg = bind("lympha-composite-bg", &hdr_view, &mip_views[0]);
        let mut mip_bind_groups = Vec::with_capacity(mip_views.len());
        for view in &mip_views {
            mip_bind_groups.push(bind("lympha-bloom-source-bg", view, view));
        }
        let bloom = mip_views
            .into_iter()
            .zip(mip_textures)
            .zip(mip_bind_groups)
            .map(|((view, texture), source_bg)| BloomMip {
                _texture: texture,
                view,
                source_bg,
            })
            .collect();

        Self {
            _depth: depth,
            depth_view,
            hdr,
            hdr_view,
            scene_copy,
            scene_bg,
            hdr_source_bg,
            composite_bg,
            bloom,
            width,
            height,
        }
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
    uniform_buffer: wgpu::Buffer,
    post_buffer: wgpu::Buffer,
    frame_bg: wgpu::BindGroup,
    linear_sampler: wgpu::Sampler,
    scene_bgl: wgpu::BindGroupLayout,
    post_bgl: wgpu::BindGroupLayout,
    world_bgl: wgpu::BindGroupLayout,
    world_texture: wgpu::Texture,
    world_bg: wgpu::BindGroup,
    world_origin: [i32; 3],
    world_size: [u32; 3],
    depth_pipeline: wgpu::RenderPipeline,
    sky_pipeline: wgpu::RenderPipeline,
    terrain_pipeline: wgpu::RenderPipeline,
    water_pipeline: wgpu::RenderPipeline,
    highlight_pipeline: wgpu::RenderPipeline,
    bloom_bright_pipeline: wgpu::RenderPipeline,
    bloom_down_pipeline: wgpu::RenderPipeline,
    bloom_up_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    highlight_camera_bg: wgpu::BindGroup,
    highlight_offset_buffer: wgpu::Buffer,
    highlight_offset_bg: wgpu::BindGroup,
    highlight_verts: wgpu::Buffer,
    targets: Targets,
    /// Item-drop cubes, rebuilt every frame. `None` when nothing is on the ground.
    entity_mesh: Option<MeshBuffers>,
    shadow_quality: f32,
    started: Instant,
    store: SectionStore,
    drawn_sections: usize,
}

/// Mesh vertex layout: position, atlas uv, and one word holding ambient
/// occlusion, both light channels, the face normal and the emissive level.
const VERTEX_LAYOUT: [wgpu::VertexAttribute; 3] = [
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
        format: wgpu::VertexFormat::Uint32,
    },
];

fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<BlockVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_LAYOUT,
    }
}

impl Renderer {
    pub fn new(
        window: Arc<Window>,
        width: u32,
        height: u32,
        vsync: bool,
        atlas_rgba: Option<Vec<u8>>,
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
        config.usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        surface.configure(&device, &config);

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lympha-frame-uniforms"),
            size: std::mem::size_of::<FrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let post_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lympha-post-uniforms"),
            size: std::mem::size_of::<PostUniforms>() as u64,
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
            mip_level_count: atlas::MIP_LEVELS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_data = atlas_rgba.unwrap_or_else(|| {
            tracing::info!("no atlas image supplied, using procedural placeholder");
            atlas::placeholder_atlas()
        });
        // Without mips, a texture this detailed turns into crawling noise as soon
        // as a block is more than a few metres away.
        for (level, pixels) in atlas::build_mips(&atlas_data).into_iter().enumerate() {
            let side = atlas::ATLAS_PX >> level;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &atlas_texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(side * 4),
                    rows_per_image: Some(side),
                },
                wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
            );
        }
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        // Nearest within a level keeps the pixel art crisp and, just as
        // importantly, never samples across a tile border into the neighbouring
        // material. Blending between levels is what removes the shimmer.
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("lympha-atlas-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            lod_min_clamp: 0.0,
            lod_max_clamp: (atlas::MIP_LEVELS - 1) as f32,
            ..Default::default()
        });
        // Bloom needs real bilinear taps; the atlas sampler is deliberately
        // nearest and cannot be reused for it.
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("lympha-linear-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let frame_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lympha-frame-bgl"),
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    // Filtering, because the sampler blends between mip levels.
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let frame_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-frame-bg"),
            layout: &frame_bgl,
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
            ],
        });

        // The voxel opacity window lives in its own bind group so recentering it
        // rebuilds one small group instead of the whole frame binding.
        let world_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lympha-world-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let world_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lympha-world-opacity"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let world_view = world_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let world_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-world-bg"),
            layout: &world_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&world_view),
            }],
        });

        // Scene depth and the colour copy the water pass marches through.
        let scene_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lympha-scene-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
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
            ],
        });
        let post_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lympha-post-bgl"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(
                            std::mem::size_of::<PostUniforms>() as u64,
                        ),
                    },
                    count: None,
                },
            ],
        });

        let terrain_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lympha-terrain"),
            source: wgpu::ShaderSource::Wgsl(world_shader(TERRAIN_WGSL).into()),
        });
        let sky_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lympha-sky"),
            source: wgpu::ShaderSource::Wgsl(world_shader(SKY_WGSL).into()),
        });
        let water_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lympha-water"),
            source: wgpu::ShaderSource::Wgsl(world_shader(WATER_WGSL).into()),
        });
        let post_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lympha-post"),
            source: wgpu::ShaderSource::Wgsl(POST_WGSL.into()),
        });
        let highlight_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lympha-highlight"),
            source: wgpu::ShaderSource::Wgsl(HIGHLIGHT_WGSL.into()),
        });

        let world_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lympha-world-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&world_bgl)],
            immediate_size: 0,
        });
        let water_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lympha-water-pl"),
            bind_group_layouts: &[Some(&frame_bgl), Some(&world_bgl), Some(&scene_bgl)],
            immediate_size: 0,
        });
        let post_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lympha-post-pl"),
            bind_group_layouts: &[Some(&post_bgl)],
            immediate_size: 0,
        });

        // Depth only. No colour target and no lighting: this pass exists purely
        // so the shading pass can reject hidden fragments before running.
        let depth_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lympha-depth-prepass"),
            layout: Some(&world_layout),
            vertex: wgpu::VertexState {
                module: &terrain_module,
                entry_point: Some("vs_depth"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_buffer_layout())],
            },
            fragment: Some(wgpu::FragmentState {
                module: &terrain_module,
                entry_point: Some("fs_depth"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        // Everything in the world pass tests against the prepass depth without
        // writing to it, which is what lets the hardware reject early.
        let world_depth = wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let terrain_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lympha-terrain-pipeline"),
            layout: Some(&world_layout),
            vertex: wgpu::VertexState {
                module: &terrain_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_buffer_layout())],
            },
            fragment: Some(wgpu::FragmentState {
                module: &terrain_module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(HDR_FORMAT.into())],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(world_depth.clone()),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let sky_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lympha-sky-pipeline"),
            layout: Some(&world_layout),
            vertex: wgpu::VertexState {
                module: &sky_module,
                entry_point: Some("vs_sky"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &sky_module,
                entry_point: Some("fs_sky"),
                compilation_options: Default::default(),
                targets: &[Some(HDR_FORMAT.into())],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            // Drawn first, over the whole frame, so it needs no depth test of
            // its own; the terrain then draws on top of it normally.
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let water_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lympha-water-pipeline"),
            layout: Some(&water_layout),
            vertex: wgpu::VertexState {
                module: &water_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_buffer_layout())],
            },
            fragment: Some(wgpu::FragmentState {
                module: &water_module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(world_depth.clone()),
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
                targets: &[Some(HDR_FORMAT.into())],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(world_depth),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        let post_pipeline = |label: &str, entry: &str, format: wgpu::TextureFormat, additive: bool| {
            let blend = if additive {
                Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                })
            } else {
                None
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&post_layout),
                vertex: wgpu::VertexState {
                    module: &post_module,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &post_module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let bloom_bright_pipeline =
            post_pipeline("lympha-bloom-bright", "fs_bright", HDR_FORMAT, false);
        let bloom_down_pipeline = post_pipeline("lympha-bloom-down", "fs_down", HDR_FORMAT, false);
        let bloom_up_pipeline = post_pipeline("lympha-bloom-up", "fs_up", HDR_FORMAT, true);
        let composite_pipeline =
            post_pipeline("lympha-composite", "fs_composite", config.format, false);

        let targets = Targets::new(
            &device,
            &scene_bgl,
            &post_bgl,
            &linear_sampler,
            &post_buffer,
            config.width,
            config.height,
        );

        tracing::info!(
            adapter = %adapter_info.name,
            backend = ?adapter_info.backend,
            format = ?config.format,
            srgb = config.format.is_srgb(),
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
            uniform_buffer,
            post_buffer,
            frame_bg,
            linear_sampler,
            scene_bgl,
            post_bgl,
            world_bgl,
            world_texture,
            world_bg,
            world_origin: [0, 0, 0],
            world_size: [1, 1, 1],
            depth_pipeline,
            sky_pipeline,
            terrain_pipeline,
            water_pipeline,
            highlight_pipeline,
            bloom_bright_pipeline,
            bloom_down_pipeline,
            bloom_up_pipeline,
            composite_pipeline,
            highlight_camera_bg,
            highlight_offset_buffer,
            highlight_offset_bg,
            highlight_verts,
            targets,
            entity_mesh: None,
            shadow_quality: 2.0,
            started: Instant::now(),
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
        self.targets = Targets::new(
            &self.device,
            &self.scene_bgl,
            &self.post_bgl,
            &self.linear_sampler,
            &self.post_buffer,
            width,
            height,
        );
    }

    /// Shadow quality: off, hard-edged, or soft with a traced penumbra.
    ///
    /// The soft setting casts several rays per pixel and costs roughly a third
    /// of the frame in an open scene, so it is the player's call rather than a
    /// fixed choice made here.
    pub fn set_shadows(&mut self, enabled: bool, soft: bool) {
        let quality = match (enabled, soft) {
            (false, _) => 0.0,
            (true, false) => 1.0,
            (true, true) => 2.0,
        };
        if self.shadow_quality != quality {
            tracing::info!(quality, "shadow quality changed");
        }
        self.shadow_quality = quality;
    }

    /// Current voxel opacity window, `[x, y, z]` block origin and `[sx, sy, sz]` extent.
    pub fn world_window(&self) -> ([i32; 3], [u32; 3]) {
        (self.world_origin, self.world_size)
    }

    /// Point the voxel opacity window at `origin`, resizing it if needed.
    ///
    /// Moving the window does **not** move or discard what is already in it: the
    /// shader addresses the texture by wrapped world position, so recentring is
    /// just a change of origin and only the strip that came into view needs
    /// uploading. Rebuilding, which does throw everything away, happens only when
    /// the size changes - that is what the return value reports.
    ///
    /// Horizontal coordinates and sizes must be multiples of 16 so a chunk column
    /// never straddles the wrap seam.
    pub fn ensure_world_window(&mut self, origin: [i32; 3], size: [u32; 3]) -> bool {
        let size = [size[0].max(1), size[1].max(1), size[2].max(1)];
        if self.world_size == size {
            self.world_origin = origin;
            return false;
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lympha-world-opacity"),
            // Texture axes are (width=Y, height=X, depth=Z): the shaders read
            // texel (y, x, z) - world_origin. Y is the row axis on purpose. A
            // chunk column is 16x16 blocks tall, and rows have to be a multiple
            // of 256 bytes; with X as rows every 16 byte row would be padded to
            // 256 and a column upload would cost 1 MB instead of 64 KB.
            size: wgpu::Extent3d {
                width: size[1],
                height: size[0],
                depth_or_array_layers: size[2],
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.world_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-world-bg"),
            layout: &self.world_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        self.world_texture = texture;
        self.world_origin = origin;
        self.world_size = size;
        true
    }

    /// Upload a compact `size[0] * size[1] * size[2]` block of shadow opacity
    /// (y fastest, then x, then z) into the world window at `origin`. Rows are
    /// padded to the wgpu-required 256 byte alignment; anything outside the
    /// window is clipped away, and the destination is wrapped into the scrolling
    /// window.
    pub fn write_voxels(&mut self, origin: [i32; 3], size: [u32; 3], compact: &[u8]) {
        let Some((tex_origin, tex_size, bytes_per_row, padded)) =
            pack_voxel_region(origin, size, self.world_origin, self.world_size, compact)
        else {
            return;
        };
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.world_texture,
                mip_level: 0,
                origin: tex_origin,
                aspect: wgpu::TextureAspect::All,
            },
            &padded,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(tex_size.height),
            },
            tex_size,
        );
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
        let entry = self.store.sections.entry(pos).or_default();
        entry.opaque = to_buffers(&mesh.opaque);
        entry.transparent = to_buffers(&mesh.transparent);
        if entry.opaque.is_none() && entry.transparent.is_none() {
            self.store.sections.remove(&pos);
        }
    }

    pub fn remove_section(&mut self, pos: SectionPos) {
        self.store.sections.remove(&pos);
    }

    /// Replace the item-drop mesh drawn after the terrain. Cheap by design:
    /// a handful of drops is a few hundred vertices rebuilt per frame.
    pub fn upload_entities(&mut self, vertices: &[BlockVertex], indices: &[u32]) {
        if indices.is_empty() {
            self.entity_mesh = None;
            return;
        }
        self.entity_mesh = Some(MeshBuffers {
            vertices: self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("lympha-entities"),
                    contents: bytemuck::cast_slice(vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
            indices: self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("lympha-entities-index"),
                    contents: bytemuck::cast_slice(indices),
                    usage: wgpu::BufferUsages::INDEX,
                }),
            index_count: indices.len() as u32,
        });
    }

    /// Drop every uploaded section.
    ///
    /// Used when a world closes: the meshes belong to that world, and keeping
    /// them would draw the old terrain underneath the new one.
    pub fn clear_sections(&mut self) {
        self.store.sections.clear();
        self.drawn_sections = 0;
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

    /// Frustum-cull the section store once per frame.
    ///
    /// Opaque sections come back sorted near to far, which is what makes the
    /// depth prepass effective: the closest surfaces claim the depth buffer
    /// first and everything behind them is rejected before it is shaded. Water
    /// comes back far to near, because alpha blending is order dependent.
    fn visible_sections(&self, frustum: &Frustum, eye: Vec3) -> (DrawList<'_>, DrawList<'_>) {
        let mut opaque = Vec::new();
        let mut transparent = Vec::new();
        for (pos, buffers) in self.store.sections.iter() {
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
            let center = min + Vec3::splat(SECTION_SIZE as f32 / 2.0);
            let distance = center.distance_squared(eye);
            if buffers.opaque.is_some() {
                opaque.push((distance, buffers));
            }
            if buffers.transparent.is_some() {
                transparent.push((distance, buffers));
            }
        }
        opaque.sort_by(|a, b| a.0.total_cmp(&b.0));
        transparent.sort_by(|a, b| b.0.total_cmp(&a.0));
        (opaque, transparent)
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
        let elapsed = self.started.elapsed().as_secs_f32();
        // The far plane is generous on purpose; the haze has to follow where the
        // chunks actually stop instead, or the world ends at a hard edge.
        let fog_end = frame_params.view_distance.max(32.0);
        let fog_start = fog_end * 0.7;

        let uniforms = FrameUniforms {
            view_proj: view_proj.to_cols_array_2d(),
            inv_view_proj: view_proj.inverse().to_cols_array_2d(),
            camera: [
                camera.position.x,
                camera.position.y,
                camera.position.z,
                camera.zfar,
            ],
            sun_dir: [
                frame_params.sun_dir[0],
                frame_params.sun_dir[1],
                frame_params.sun_dir[2],
                frame_params.shadow_distance.clamp(8.0, 96.0),
            ],
            sun_color: [
                frame_params.sun_color[0],
                frame_params.sun_color[1],
                frame_params.sun_color[2],
                frame_params.light_intensity,
            ],
            sky_horizon: [
                frame_params.sky_horizon[0],
                frame_params.sky_horizon[1],
                frame_params.sky_horizon[2],
                fog_start,
            ],
            sky_zenith: [
                frame_params.sky_zenith[0],
                frame_params.sky_zenith[1],
                frame_params.sky_zenith[2],
                fog_end,
            ],
            ambient: [
                frame_params.ambient_color[0],
                frame_params.ambient_color[1],
                frame_params.ambient_color[2],
                frame_params.ambient,
            ],
            params: [
                self.shadow_quality,
                elapsed,
                if frame_params.underwater { 1.0 } else { 0.0 },
                frame_params.lantern.max(0.0),
            ],
            world_origin: [
                self.world_origin[0] as f32,
                self.world_origin[1] as f32,
                self.world_origin[2] as f32,
                0.0,
            ],
            world_size: [
                self.world_size[0] as f32,
                self.world_size[1] as f32,
                self.world_size[2] as f32,
                0.0,
            ],
            toggles: [
                if frame_params.reflections { 1.0 } else { 0.0 },
                0.0,
                0.0,
                0.0,
            ],
            shadow_params: [
                // The penumbra angle; clamped so a typo in settings cannot
                // smear shadows across the whole terrain.
                frame_params.shadow_spread.clamp(0.0, 0.2),
                0.0,
                // The fades ride the view distance rather than fixed numbers:
                // shadows should dissolve before the chunks do at any render
                // distance.
                (fog_start * 0.65).min(62.0),
                fog_end.min(96.0),
            ],
        };
        self.queue
            .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
        let bloom_strength = frame_params.bloom.max(0.0);
        let post = PostUniforms {
            params: [
                frame_params.exposure.max(0.05),
                bloom_strength,
                // A non-sRGB swapchain hands us the transfer curve to apply.
                if self.config.format.is_srgb() { 0.0 } else { 1.0 },
                elapsed,
            ],
        };
        self.queue
            .write_buffer(&self.post_buffer, 0, bytemuck::bytes_of(&post));
        if let Some(origin) = highlight {
            self.queue.write_buffer(
                &self.highlight_offset_buffer,
                0,
                bytemuck::bytes_of(&[origin[0], origin[1], origin[2], 0.0f32]),
            );
        }

        let frustum = Frustum::from_view_proj(&view_proj);
        let (opaque, transparent) = self.visible_sections(&frustum, camera.position);
        let drawn = opaque.len();

        let surface_view = surface_frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("lympha-frame"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lympha-depth-prepass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.depth_view,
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
            pass.set_pipeline(&self.depth_pipeline);
            pass.set_bind_group(0, &self.frame_bg, &[]);
            pass.set_bind_group(1, &self.world_bg, &[]);
            for (_, buffers) in &opaque {
                if let Some(mesh) = &buffers.opaque {
                    pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                    pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                }
            }
        }

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lympha-world-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        // The sky covers every pixel, so the clear value is only
                        // ever seen if that draw is skipped.
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.depth_view,
                    // Read-only: the prepass already the visibility.
                    depth_ops: None,
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.frame_bg, &[]);
            pass.set_bind_group(1, &self.world_bg, &[]);
            pass.set_pipeline(&self.sky_pipeline);
            pass.draw(0..3, 0..1);
            pass.set_pipeline(&self.terrain_pipeline);
            for (_, buffers) in &opaque {
                if let Some(mesh) = &buffers.opaque {
                    pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                    pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                }
            }
            // Item drops ride the terrain pipeline: same atlas, same lighting,
            // same depth test as everything else in the world pass.
            if let Some(mesh) = &self.entity_mesh {
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
            if highlight.is_some() {
                pass.set_pipeline(&self.highlight_pipeline);
                pass.set_bind_group(0, &self.highlight_camera_bg, &[]);
                pass.set_bind_group(1, &self.highlight_offset_bg, &[]);
                pass.set_vertex_buffer(0, self.highlight_verts.slice(..));
                pass.draw(0..24, 0..1);
            }
        }

        if !transparent.is_empty() {
            // Water samples the scene it is drawn over, which it cannot do from
            // the target it is drawing into.
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.targets.hdr,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self.targets.scene_copy,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: self.targets.width,
                    height: self.targets.height,
                    depth_or_array_layers: 1,
                },
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lympha-water-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.depth_view,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.water_pipeline);
            pass.set_bind_group(0, &self.frame_bg, &[]);
            pass.set_bind_group(1, &self.world_bg, &[]);
            pass.set_bind_group(2, &self.targets.scene_bg, &[]);
            for (_, buffers) in &transparent {
                if let Some(mesh) = &buffers.transparent {
                    pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                    pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                }
            }
        }

        if bloom_strength > 0.0 {
            self.encode_bloom(&mut encoder);
        }

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lympha-composite-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.composite_pipeline);
            pass.set_bind_group(0, &self.targets.composite_bg, &[]);
            pass.draw(0..3, 0..1);
        }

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
                        view: &surface_view,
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

    /// Threshold and shrink the frame down the mip chain, then tent-filter it
    /// back up, adding each level onto the one above. Every pass is at most half
    /// resolution, so the whole chain costs well under one full-screen pass.
    fn encode_bloom(&self, encoder: &mut wgpu::CommandEncoder) {
        let mips = &self.targets.bloom;
        if mips.is_empty() {
            return;
        }
        let mut step = |label: &str,
                        pipeline: &wgpu::RenderPipeline,
                        source: &wgpu::BindGroup,
                        target: &wgpu::TextureView,
                        additive: bool| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if additive {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, source, &[]);
            pass.draw(0..3, 0..1);
        };

        step(
            "lympha-bloom-bright",
            &self.bloom_bright_pipeline,
            &self.targets.hdr_source_bg,
            &mips[0].view,
            false,
        );
        for level in 1..mips.len() {
            step(
                "lympha-bloom-down",
                &self.bloom_down_pipeline,
                &mips[level - 1].source_bg,
                &mips[level].view,
                false,
            );
        }
        for level in (1..mips.len()).rev() {
            step(
                "lympha-bloom-up",
                &self.bloom_up_pipeline,
                &mips[level].source_bg,
                &mips[level - 1].view,
                true,
            );
        }
    }
}

/// Pack a compact voxel region into the padded buffer layout of the world
/// opacity texture.
///
/// Input runs y fastest, then x, then z, relative to `origin`. The texture axes
/// are (width=Y, height=X, depth=Z), so a buffer row is one vertical run of
/// blocks; rows are padded to the 256 byte wgpu alignment. Returns the
/// texture-space origin, the extent, the row stride and the padded buffer, or
/// `None` when the region lies fully outside the window.
fn pack_voxel_region(
    origin: [i32; 3],
    size: [u32; 3],
    window_origin: [i32; 3],
    window_size: [u32; 3],
    compact: &[u8],
) -> Option<(wgpu::Origin3d, wgpu::Extent3d, u32, Vec<u8>)> {
    // Everything below is in window-local coordinates unless named otherwise.
    let local = [
        origin[0] - window_origin[0],
        origin[1] - window_origin[1],
        origin[2] - window_origin[2],
    ];
    let mut lo = [0i32; 3];
    let mut ext = [0usize; 3];
    for axis in 0..3 {
        let start = local[axis].max(0);
        let end = (local[axis] + size[axis] as i32).min(window_size[axis] as i32);
        if end <= start {
            return None;
        }
        lo[axis] = start;
        ext[axis] = (end - start) as usize;
    }
    // Where the clipped part starts inside `compact`, which is relative to `origin`.
    let rel = [
        (lo[0] - local[0]) as usize,
        (lo[1] - local[1]) as usize,
        (lo[2] - local[2]) as usize,
    ];

    let bytes_per_row = round_up_256(ext[1] as u32) as usize;
    let mut padded = vec![0u8; bytes_per_row * ext[0] * ext[2]];
    let stride_x = size[1] as usize;
    let stride_z = stride_x * size[0] as usize;
    for z in 0..ext[2] {
        for x in 0..ext[0] {
            let src = rel[1] + stride_x * (rel[0] + x) + stride_z * (rel[2] + z);
            let dst = bytes_per_row * (x + ext[0] * z);
            padded[dst..dst + ext[1]].copy_from_slice(&compact[src..src + ext[1]]);
        }
    }
    // Window-local coordinates become texture coordinates by wrapping the world
    // position, which is what lets the window scroll in place. Callers upload
    // whole 16-aligned chunk columns into a window whose size is a multiple of
    // 16, so a region never straddles the seam and never needs splitting.
    let wrap = |axis: usize| {
        let world = window_origin[axis] + lo[axis];
        let modulus = window_size[axis] as i32;
        world.rem_euclid(modulus) as u32
    };
    debug_assert!(
        (0..3).all(|axis| wrap(axis) + ext[axis] as u32 <= window_size[axis]),
        "voxel upload straddles the window seam"
    );
    Some((
        wgpu::Origin3d {
            x: wrap(1),
            y: wrap(0),
            z: wrap(2),
        },
        wgpu::Extent3d {
            width: ext[1] as u32,
            height: ext[0] as u32,
            depth_or_array_layers: ext[2] as u32,
        },
        bytes_per_row as u32,
        padded,
    ))
}

fn round_up_256(v: u32) -> u32 {
    v.div_ceil(256) * 256
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Parses and validates every shader the renderer builds.
    ///
    /// Pipeline creation is the only other place WGSL is checked, and that needs
    /// a window and an adapter. This runs anywhere and reports the exact line.
    #[test]
    fn every_shader_is_valid_wgsl() {
        let shaders = [
            ("terrain", world_shader(TERRAIN_WGSL)),
            ("sky", world_shader(SKY_WGSL)),
            ("water", world_shader(WATER_WGSL)),
            ("highlight", HIGHLIGHT_WGSL.to_string()),
            ("post", POST_WGSL.to_string()),
        ];
        for (name, source) in shaders {
            let module = match naga::front::wgsl::parse_str(&source) {
                Ok(module) => module,
                Err(error) => panic!("{name}: {}", error.emit_to_string(&source)),
            };
            let mut validator = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            );
            if let Err(error) = validator.validate(&module) {
                panic!("{name}: {}", error.emit_to_string(&source));
            }
        }
    }

    #[test]
    fn voxel_region_lands_on_texture_yxz_axes() {
        // Window 8x8x8 at the origin; a 2x3x4 region at (1, 2, 3) filled with a
        // unique byte per voxel. Compact input runs y fastest, then x, then z.
        let size = [2u32, 3, 4];
        let mut compact = vec![0u8; 2 * 3 * 4];
        for (i, byte) in compact.iter_mut().enumerate() {
            *byte = i as u8 + 1;
        }
        let (origin, extent, stride, padded) =
            pack_voxel_region([1, 2, 3], size, [0, 0, 0], [8, 8, 8], &compact).unwrap();
        assert_eq!(
            (origin.x, origin.y, origin.z),
            (2, 1, 3),
            "texture axes are (Y, X, Z)"
        );
        assert_eq!(extent.width, 3, "texture width axis is world Y");
        assert_eq!(extent.height, 2, "texture height axis is world X");
        assert_eq!(extent.depth_or_array_layers, 4, "texture depth axis is world Z");
        assert_eq!(stride, 256, "rows padded to the wgpu alignment");
        assert_eq!(padded.len(), 256 * 2 * 4);

        for z in 0..4usize {
            for x in 0..2usize {
                for y in 0..3usize {
                    let src = y + 3 * (x + 2 * z);
                    let dst = y + 256 * (x + 2 * z);
                    assert_eq!(padded[dst], compact[src], "voxel ({x},{y},{z})");
                }
            }
        }
    }

    #[test]
    fn a_column_keeps_its_texels_while_the_window_scrolls() {
        // The whole point of the scrolling window: a column that is still in view
        // after the window moves must land on the same texels, so nothing has to
        // be re-uploaded and the shadows never blink out.
        let size = [64u32, 16, 64];
        let column = vec![7u8; 16 * 16 * 16];
        let at = |window_x: i32| {
            pack_voxel_region([32, 0, 32], [16, 16, 16], [window_x, 0, 0], size, &column)
                .expect("column is inside the window")
                .0
        };
        let before = at(0);
        let after = at(16);
        assert_eq!(
            (before.x, before.y, before.z),
            (after.x, after.y, after.z),
            "the column did not move when the window did"
        );

        // A column past the far edge wraps around to the near one, which is what
        // reuses the texels of the column that just scrolled out.
        let wrapped = pack_voxel_region([80, 0, 32], [16, 16, 16], [64, 0, 0], size, &column)
            .expect("inside the moved window")
            .0;
        assert_eq!(wrapped.y, 16, "world x 80 wraps to texel 16 of a 64 wide window");

        // Negative world coordinates wrap the same way, not towards zero.
        let negative = pack_voxel_region([-32, 0, 0], [16, 16, 16], [-64, 0, 0], size, &column)
            .expect("inside the window")
            .0;
        assert_eq!(negative.y, 32, "world x -32 wraps to texel 32");
    }

    #[test]
    fn voxel_region_outside_window_is_skipped() {
        let compact = [7u8];
        assert!(pack_voxel_region([100, 0, 0], [1, 1, 1], [0, 0, 0], [8, 8, 8], &compact).is_none());
        assert!(pack_voxel_region([-5, 0, 0], [1, 1, 1], [0, 0, 0], [8, 8, 8], &compact).is_none());
    }

    #[test]
    fn voxel_region_negative_window_clips() {
        // A column that hangs off the left edge: only the part inside is packed.
        // Region is 4 wide in X and 2 tall in Y, y fastest.
        let size = [4u32, 2, 1];
        let compact = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let (origin, extent, stride, padded) =
            pack_voxel_region([-6, 0, 0], size, [-4, 0, 0], [8, 8, 8], &compact).unwrap();
        assert_eq!(extent.height, 2, "only x -2..0 is inside the window");
        // World x -4 is the window edge, and in a wrapping 8 wide window that is
        // texel 4, not texel 0.
        assert_eq!(origin.y, 4, "clipped region wraps like everything else");
        assert_eq!(padded[0], 5, "first inside voxel is compact x=2, y=0");
        assert_eq!(padded[1], 6);
        assert_eq!(padded[stride as usize], 7, "next X row is compact x=3");
        assert_eq!(padded[stride as usize + 1], 8);
    }
}
