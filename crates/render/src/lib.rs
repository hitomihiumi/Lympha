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
    sun_dir: vec4<f32>,
    params: vec4<f32>,
    sky: vec4<f32>,
    world_origin: vec4<f32>,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;
@group(1) @binding(0) var world_tex: texture_3d<u32>;

// Not fully black, so an unlit cave stays readable instead of turning into a void.
const CAVE_FLOOR: f32 = 0.045;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) ao: f32,
    @location(2) shade: f32,
    @location(3) emissive: f32,
    @location(4) world_position: vec3<f32>,
    @location(5) sky_light: f32,
    @location(6) block_light: f32,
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
    out.sky_light = sky_light;
    out.block_light = block_light;
    return out;
}

// params.x = ray-traced shadows on/off, params.y = sun intensity, params.z = ambient level.
// Sky light gates every daylight term, so anything roofed over goes dark; block
// light is independent of the time of day.
fn surface_light(sky_light: f32, block_light: f32, shade: f32, sun_visibility: f32) -> f32 {
    let sun = sky_light * uniforms.params.y * sun_visibility * shade;
    let ambient = sky_light * uniforms.params.z;
    let torch = block_light * 1.05;
    return max(sun * 0.72 + ambient, torch);
}

// The world texture stores opacity per voxel as (x, z, y); see Renderer::ensure_world_window.
fn voxel_opaque(x: i32, y: i32, z: i32) -> bool {
    let dim = vec3<i32>(textureDimensions(world_tex));
    let q = vec3<i32>(x, z, y) - vec3<i32>(uniforms.world_origin.xyz);
    if (q.x < 0 || q.y < 0 || q.z < 0 || q.x >= dim.x || q.y >= dim.y || q.z >= dim.z) {
        return false;
    }
    return textureLoad(world_tex, q, 0).x > 0u;
}

// Amanatides-Woo voxel traversal towards the sun. Returns 1.0 when the ray
// escapes to the sky and 0.0 when an opaque voxel blocks it.
fn trace_sun(p0: vec3<f32>, dir: vec3<f32>, max_dist: f32) -> f32 {
    let d = normalize(dir);
    var pos = vec3<i32>(floor(p0));
    let sgn = sign(d);
    let live = abs(d) > vec3<f32>(1e-6);
    let delta = select(vec3<f32>(1e9), abs(1.0 / d), live);
    let boundary = vec3<f32>(pos) + max(sgn, vec3<f32>(0.0));
    var tmax = select(vec3<f32>(1e9), (boundary - p0) / d, live);
    var t = 0.0;
    for (var i = 0; i < 40; i = i + 1) {
        if (tmax.x < tmax.y && tmax.x < tmax.z) {
            t = tmax.x;
            pos.x = pos.x + i32(sgn.x);
            tmax.x = tmax.x + delta.x;
        } else if (tmax.y < tmax.z) {
            t = tmax.y;
            pos.y = pos.y + i32(sgn.y);
            tmax.y = tmax.y + delta.y;
        } else {
            t = tmax.z;
            pos.z = pos.z + i32(sgn.z);
            tmax.z = tmax.z + delta.z;
        }
        if (t > max_dist) {
            return 1.0;
        }
        if (voxel_opaque(pos.x, pos.y, pos.z)) {
            return 0.0;
        }
    }
    return 1.0;
}

// Three rays with sub-voxel origin jitter give cheap penumbra softness.
fn sun_visibility(world_pos: vec3<f32>) -> f32 {
    // sun_dir points from the sun towards the ground, so rays march along -sun_dir.
    let sun = -normalize(uniforms.sun_dir.xyz);
    let p0 = world_pos + sun * 0.02;
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(sun.y) > 0.99);
    let t1 = normalize(cross(sun, up));
    let t2 = cross(sun, t1);
    var sum = trace_sun(p0, sun, uniforms.sun_dir.w);
    let soft = min(uniforms.sun_dir.w, 16.0);
    sum = sum + trace_sun(p0 + (t1 + t2) * 0.28, sun, soft);
    sum = sum + trace_sun(p0 + (t2 - t1) * 0.28, sun, soft);
    return sum / 3.0;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(atlas, atlas_sampler, input.uv);
    if (color.a < 0.05) {
        discard;
    }
    let distance = distance(input.world_position, uniforms.camera.xyz);
    let near = distance < 110.0;
    let traced = select(
        1.0,
        select(1.0, sun_visibility(input.world_position), near),
        uniforms.params.x > 0.5,
    );
    let sun_visibility = mix(1.0, traced, step(0.04, uniforms.params.y));
    let held = clamp(1.15 - distance / 15.0, 0.0, 1.0) * 0.9;
    let light = max(surface_light(input.sky_light, input.block_light, input.shade, sun_visibility), held);
    let lit = mix(clamp(light * input.ao, CAVE_FLOOR, 1.25), 1.25, clamp(input.emissive, 0.0, 1.0));
    let underwater = uniforms.params.w > 0.5;
    let fog_start = select(uniforms.camera.w * 0.82, 2.0, underwater);
    let fog_end = select(uniforms.camera.w * 0.98, 26.0, underwater);
    let fog = smoothstep(fog_start, fog_end, distance);
    let sky = uniforms.sky.rgb;
    // Submerged vision: everything fades into deep blue-green within a few blocks.
    let fog_color = select(
        sky,
        mix(
            vec3<f32>(0.012, 0.05, 0.09),
            vec3<f32>(0.05, 0.26, 0.4),
            uniforms.params.y,
        ),
        underwater,
    );
    let shaded = color.rgb * lit;
    return vec4<f32>(mix(shaded, fog_color, fog), 1.0);
}
"#;

const WATER_SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    sun_dir: vec4<f32>,
    params: vec4<f32>,
    sky: vec4<f32>,
    world_origin: vec4<f32>,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;
@group(1) @binding(0) var world_tex: texture_3d<u32>;
@group(2) @binding(0) var<uniform> time: vec4<f32>;
@group(3) @binding(0) var scene_depth: texture_2d<f32>;
@group(3) @binding(1) var scene_color: texture_2d<f32>;

const CAVE_FLOOR: f32 = 0.045;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) ao: f32,
    @location(2) shade: f32,
    @location(3) emissive: f32,
    @location(4) world_position: vec3<f32>,
    @location(5) sky_light: f32,
    @location(6) block_light: f32,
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
    out.sky_light = sky_light;
    out.block_light = block_light;
    return out;
}

// params.x = ray-traced shadows on/off, params.y = sun intensity, params.z = ambient level.
fn surface_light(sky_light: f32, block_light: f32, shade: f32, sun_visibility: f32) -> f32 {
    let sun = sky_light * uniforms.params.y * sun_visibility * shade;
    let ambient = sky_light * uniforms.params.z;
    let torch = block_light * 1.05;
    return max(sun * 0.72 + ambient, torch);
}

fn voxel_opaque(x: i32, y: i32, z: i32) -> bool {
    let dim = vec3<i32>(textureDimensions(world_tex));
    let q = vec3<i32>(x, z, y) - vec3<i32>(uniforms.world_origin.xyz);
    if (q.x < 0 || q.y < 0 || q.z < 0 || q.x >= dim.x || q.y >= dim.y || q.z >= dim.z) {
        return false;
    }
    return textureLoad(world_tex, q, 0).x > 0u;
}

fn trace_sun(p0: vec3<f32>, dir: vec3<f32>, max_dist: f32) -> f32 {
    let d = normalize(dir);
    var pos = vec3<i32>(floor(p0));
    let sgn = sign(d);
    let live = abs(d) > vec3<f32>(1e-6);
    let delta = select(vec3<f32>(1e9), abs(1.0 / d), live);
    let boundary = vec3<f32>(pos) + max(sgn, vec3<f32>(0.0));
    var tmax = select(vec3<f32>(1e9), (boundary - p0) / d, live);
    var t = 0.0;
    for (var i = 0; i < 40; i = i + 1) {
        if (tmax.x < tmax.y && tmax.x < tmax.z) {
            t = tmax.x;
            pos.x = pos.x + i32(sgn.x);
            tmax.x = tmax.x + delta.x;
        } else if (tmax.y < tmax.z) {
            t = tmax.y;
            pos.y = pos.y + i32(sgn.y);
            tmax.y = tmax.y + delta.y;
        } else {
            t = tmax.z;
            pos.z = pos.z + i32(sgn.z);
            tmax.z = tmax.z + delta.z;
        }
        if (t > max_dist) {
            return 1.0;
        }
        if (voxel_opaque(pos.x, pos.y, pos.z)) {
            return 0.0;
        }
    }
    return 1.0;
}

fn sun_visibility(world_pos: vec3<f32>) -> f32 {
    // sun_dir points from the sun towards the ground, so rays march along -sun_dir.
    let sun = -normalize(uniforms.sun_dir.xyz);
    let p0 = world_pos + sun * 0.02;
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(sun.y) > 0.99);
    let t1 = normalize(cross(sun, up));
    let t2 = cross(sun, t1);
    var sum = trace_sun(p0, sun, uniforms.sun_dir.w);
    let soft = min(uniforms.sun_dir.w, 16.0);
    sum = sum + trace_sun(p0 + (t1 + t2) * 0.28, sun, soft);
    sum = sum + trace_sun(p0 + (t2 - t1) * 0.28, sun, soft);
    return sum / 3.0;
}

fn to_screen(world: vec3<f32>) -> vec4<f32> {
    let clip = uniforms.view_proj * vec4<f32>(world, 1.0);
    if (clip.w <= 0.0) {
        return vec4<f32>(-1.0);
    }
    let ndc = clip.xyz / clip.w;
    return vec4<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5, ndc.z, 1.0);
}

// Screen-space ray march against the depth buffer, with a binary-search
// refinement; on a hit the already rendered scene is sampled as the mirror
// image, otherwise the ray escapes to the sky.
fn ssr_color(world_pos: vec3<f32>, sky: vec3<f32>) -> vec3<f32> {
    let view = normalize(world_pos - uniforms.camera.xyz);
    let r = reflect(view, vec3<f32>(0.0, 1.0, 0.0));
    if (r.y < 0.03) {
        return sky;
    }
    let dim = vec2<f32>(textureDimensions(scene_depth));
    var t_prev = 0.0;
    var t = 0.4;
    var hit = vec2<f32>(-1.0);
    for (var i = 0; i < 24; i = i + 1) {
        let s = to_screen(world_pos + r * t);
        if (s.w <= 0.0 || s.x < 0.0 || s.x > 1.0 || s.y < 0.0 || s.y > 1.0) {
            break;
        }
        let depth = textureLoad(scene_depth, vec2<i32>(floor(s.xy * dim)), 0).x;
        if (s.z > depth + 0.00025) {
            var lo = t_prev;
            var hi = t;
            for (var j = 0; j < 6; j = j + 1) {
                let mid = (lo + hi) * 0.5;
                let sm = to_screen(world_pos + r * mid);
                if (sm.w <= 0.0) {
                    lo = mid;
                    continue;
                }
                let dm = textureLoad(scene_depth, vec2<i32>(floor(sm.xy * dim)), 0).x;
                if (sm.z > dm + 0.00025) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            hit = to_screen(world_pos + r * hi).xy;
            break;
        }
        t_prev = t;
        t = t * 1.4 + 0.12;
        if (t > 48.0) {
            break;
        }
    }
    if (hit.x < 0.0) {
        return sky;
    }
    let cdim = vec2<f32>(textureDimensions(scene_color));
    return textureLoad(scene_color, vec2<i32>(floor(hit * cdim)), 0).rgb;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(atlas, atlas_sampler, input.uv);
    let distance = distance(input.world_position, uniforms.camera.xyz);
    let sky = uniforms.sky.rgb;
    let near = distance < 110.0;
    let traced = select(
        1.0,
        select(1.0, sun_visibility(input.world_position), near),
        uniforms.params.x > 0.5,
    );
    let sun_visibility = mix(1.0, traced, step(0.04, uniforms.params.y));
    let held = clamp(1.15 - distance / 15.0, 0.0, 1.0) * 0.9;
    let light = max(surface_light(input.sky_light, input.block_light, input.shade, sun_visibility), held);
    var shaded = color.rgb * clamp(light * input.ao, CAVE_FLOOR, 1.25);
    let shimmer = 0.88
        + 0.12 * sin(time.x * 1.6 + input.world_position.x * 1.7 + input.world_position.z * 2.3);
    shaded = shaded * shimmer;
    let view = normalize(input.world_position - uniforms.camera.xyz);
    let fresnel = 0.035 + 0.5 * pow(clamp(1.0 + view.y, 0.0, 1.0), 5.0);
    let reflection = select(
        ssr_color(input.world_position, sky),
        sky,
        distance > uniforms.camera.w * 0.82,
    );
    let combined = mix(shaded, reflection, clamp(fresnel * 1.6, 0.0, 0.85));
    let underwater = uniforms.params.w > 0.5;
    let fog_start = select(uniforms.camera.w * 0.82, 2.0, underwater);
    let fog_end = select(uniforms.camera.w * 0.98, 26.0, underwater);
    let fog = smoothstep(fog_start, fog_end, distance);
    let fog_color = select(
        sky,
        mix(
            vec3<f32>(0.012, 0.05, 0.09),
            vec3<f32>(0.05, 0.26, 0.4),
            uniforms.params.y,
        ),
        underwater,
    );
    return vec4<f32>(mix(combined, fog_color, fog), 0.72);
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
    sun_dir: [f32; 4],
    params: [f32; 4],
    sky: [f32; 4],
    world_origin: [f32; 4],
}

pub struct FrameParams<'a, 'b> {
    pub camera: &'a Camera,
    pub ui: Option<UiFrame<'a, 'b>>,
    pub highlight: Option<[f32; 3]>,
    pub sky: [f32; 3],
    pub sun_dir: [f32; 3],
    pub light_intensity: f32,
    pub ambient: f32,
    pub underwater: bool,
}

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Maximum length of a shadow ray in blocks, mirrored into `uniforms.sun_dir.w`.
const SUN_TRACE_DISTANCE: f32 = 32.0;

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
    ssr_bgl: wgpu::BindGroupLayout,
    ssr_bg: wgpu::BindGroup,
    depth_texture: wgpu::Texture,
    reflection_texture: wgpu::Texture,
    world_bgl: wgpu::BindGroupLayout,
    world_texture: wgpu::Texture,
    world_view: wgpu::TextureView,
    world_bg: wgpu::BindGroup,
    world_origin: [i32; 3],
    world_size: [u32; 3],
    shadows_enabled: bool,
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
        config.usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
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
        let atlas_data = atlas_rgba.unwrap_or_else(|| {
            tracing::info!("no atlas image supplied, using procedural placeholder");
            atlas::placeholder_atlas()
        });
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
            ],
        });
        // The voxel opacity texture lives in its own bind group so it can be
        // swapped when the window recenters without touching the atlas group.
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
        let world_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-world-bg"),
            layout: &world_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&world_view),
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
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lympha-terrain-pl"),
            bind_group_layouts: &[Some(&bind_group_layout), Some(&world_bgl)],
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
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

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
        let (depth_texture, depth_view) = create_depth_target(&device, config.width, config.height);
        let reflection_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lympha-reflection"),
            size: wgpu::Extent3d {
                width: config.width.max(1),
                height: config.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.format.into(),
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let ssr_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lympha-ssr-bgl"),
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
        let ssr_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-ssr-bg"),
            layout: &ssr_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&reflection_texture
                        .create_view(&wgpu::TextureViewDescriptor::default())),
                },
            ],
        });
        let water_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lympha-water"),
            source: wgpu::ShaderSource::Wgsl(WATER_SHADER.into()),
        });
        let water_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lympha-water-pl"),
            bind_group_layouts: &[
                Some(&bind_group_layout),
                Some(&world_bgl),
                Some(&water_time_bgl),
                Some(&ssr_bgl),
            ],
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
                format: DEPTH_FORMAT,
                // Read-only: the pass samples scene depth for SSR while drawing.
                depth_write_enabled: Some(false),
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
            ssr_bgl,
            ssr_bg,
            depth_texture,
            reflection_texture,
            world_bgl,
            world_texture,
            world_view,
            world_bg,
            world_origin: [0, 0, 0],
            world_size: [1, 1, 1],
            shadows_enabled: true,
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
        let (depth_texture, depth_view) =
            create_depth_target(&self.device, width, height);
        let reflection_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lympha-reflection"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.config.format.into(),
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let reflection_view =
            reflection_texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.ssr_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lympha-ssr-bg"),
            layout: &self.ssr_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&reflection_view),
                },
            ],
        });
        self.depth_texture = depth_texture;
        self.depth_view = depth_view;
        self.reflection_texture = reflection_texture;
    }

    pub fn set_shadows(&mut self, enabled: bool) {
        if self.shadows_enabled != enabled {
            tracing::info!(enabled, "shadows toggled");
        }
        self.shadows_enabled = enabled;
    }

    /// Current voxel opacity window, `[x, y, z]` block origin and `[sx, sy, sz]` extent.
    pub fn world_window(&self) -> ([i32; 3], [u32; 3]) {
        (self.world_origin, self.world_size)
    }

    /// (Re)create the voxel opacity window. Coordinates must be multiples of 16 on
    /// the horizontal axes so chunk-column uploads line up. Returns true when the
    /// window was rebuilt (the caller must re-upload every column inside it).
    pub fn ensure_world_window(&mut self, origin: [i32; 3], size: [u32; 3]) -> bool {
        if self.world_origin == origin && self.world_size == size {
            return false;
        }
        let size = [
            size[0].max(1),
            size[1].max(1),
            size[2].max(1),
        ];
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lympha-world-opacity"),
            // Texture axes are (width=X, height=Z, depth=Y) to match how the
            // shaders index it: texel (x, z, y) - world_origin.
            size: wgpu::Extent3d {
                width: size[0],
                height: size[2],
                depth_or_array_layers: size[1],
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
        self.world_view = view;
        self.world_origin = origin;
        self.world_size = size;
        true
    }

    /// Upload a compact `size[0] * size[1] * size[2]` opacity block (x fastest,
    /// then y, then z) into the world window at `origin`. Rows are padded to the
    /// wgpu-required 256 byte alignment; out-of-window parts are clipped.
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

        let uniforms = FrameUniforms {
            view_proj: view_proj.to_cols_array_2d(),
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
                SUN_TRACE_DISTANCE,
            ],
            params: [
                if self.shadows_enabled { 1.0 } else { 0.0 },
                frame_params.light_intensity,
                frame_params.ambient,
                if frame_params.underwater { 1.0 } else { 0.0 },
            ],
            sky: [
                frame_params.sky[0],
                frame_params.sky[1],
                frame_params.sky[2],
                1.0,
            ],
            world_origin: [
                self.world_origin[0] as f32,
                self.world_origin[1] as f32,
                self.world_origin[2] as f32,
                0.0,
            ],
        };
        self.queue
            .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
        let frustum = Frustum::from_view_proj(&view_proj);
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
            pass.set_bind_group(1, &self.world_bg, &[]);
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
        // Snapshot the opaque scene so the water pass can ray-march its own depth
        // buffer and sample real reflected colors.
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &surface_frame.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &self.reflection_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: self.config.width.max(1),
                height: self.config.height.max(1),
                depth_or_array_layers: 1,
            },
        );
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
                    // depth_ops: None marks the attachment read-only, which lets
                    // SSR sample the scene depth within the same pass.
                    depth_ops: None,
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut pass = pass.forget_lifetime();
            pass.set_pipeline(&self.water_pipeline);
            pass.set_bind_group(0, &self.terrain_bind_group, &[]);
            pass.set_bind_group(1, &self.world_bg, &[]);
            pass.set_bind_group(2, &self.water_time_bg, &[]);
            pass.set_bind_group(3, &self.ssr_bg, &[]);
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

/// Pack a compact voxel region (x fastest, then y, then z, relative to
/// `origin`) into the padded buffer layout of the world opacity texture.
/// The texture axes are (width=X, height=Z, depth=Y); buffer rows run along X
/// with Z rows per Y layer, each row padded to the 256 byte wgpu alignment.
/// Returns the texture-space origin, region extent, byte stride and padded
/// buffer, or `None` when the region lies fully outside the window.
fn pack_voxel_region(
    origin: [i32; 3],
    size: [u32; 3],
    window_origin: [i32; 3],
    window_size: [u32; 3],
    compact: &[u8],
) -> Option<(wgpu::Origin3d, wgpu::Extent3d, u32, Vec<u8>)> {
    let wo = window_origin;
    let ws = window_size;
    let lo = [
        (origin[0] - wo[0]).max(0),
        (origin[1] - wo[1]).max(0),
        (origin[2] - wo[2]).max(0),
    ];
    let hi_x = ((origin[0] - wo[0]) + size[0] as i32).min(ws[0] as i32);
    let hi_y = ((origin[1] - wo[1]) + size[1] as i32).min(ws[1] as i32);
    let hi_z = ((origin[2] - wo[2]) + size[2] as i32).min(ws[2] as i32);
    if hi_x <= lo[0] || hi_y <= lo[1] || hi_z <= lo[2] {
        return None;
    }
    let ext = [
        (hi_x - lo[0]) as usize,
        (hi_y - lo[1]) as usize,
        (hi_z - lo[2]) as usize,
    ];
    let bytes_per_row = round_up_256(ext[0] as u32) as usize;
    let mut padded = vec![0u8; bytes_per_row * ext[2] * ext[1]];
    // Clip bounds in region-local coordinates: `lo` is window-relative while
    // `compact` is relative to `origin`.
    let rel = [
        lo[0] - (origin[0] - wo[0]),
        lo[1] - (origin[1] - wo[1]),
        lo[2] - (origin[2] - wo[2]),
    ];
    for y in 0..ext[1] {
        for z in 0..ext[2] {
            let sy = rel[1] as usize + y;
            let sz = rel[2] as usize + z;
            for x in 0..ext[0] {
                let sx = rel[0] as usize + x;
                let src = sx + size[0] as usize * (sy + size[1] as usize * sz);
                let dst = x + bytes_per_row * (z + ext[2] * y);
                padded[dst] = compact[src];
            }
        }
    }
    Some((
        wgpu::Origin3d {
            x: lo[0] as u32,
            y: lo[2] as u32,
            z: lo[1] as u32,
        },
        wgpu::Extent3d {
            width: ext[0] as u32,
            height: ext[2] as u32,
            depth_or_array_layers: ext[1] as u32,
        },
        bytes_per_row as u32,
        padded,
    ))
}
/// Depth32Float so the water pass can sample the scene depth for SSR.
fn create_depth_target(    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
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
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn round_up_256(v: u32) -> u32 {
    v.div_ceil(256) * 256
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voxel_region_lands_on_texture_xyz_axes() {
        // Window 8x8x8 at origin 0; a 2x3x4 region at (1, 2, 3) filled with a
        // unique byte per voxel. Texture axes are (X, Z, Y).
        let size = [2u32, 3, 4];
        let mut compact = vec![0u8; 2 * 3 * 4];
        for (i, byte) in compact.iter_mut().enumerate() {
            *byte = i as u8 + 1;
        }
        let (origin, extent, stride, padded) =
            pack_voxel_region([1, 2, 3], size, [0, 0, 0], [8, 8, 8], &compact).unwrap();
        assert_eq!((origin.x, origin.y, origin.z), (1, 3, 2), "texture axes (X, Z, Y)");
        assert_eq!(extent.width, 2);
        assert_eq!(extent.height, 4, "texture height axis is world Z");
        assert_eq!(extent.depth_or_array_layers, 3, "texture depth axis is world Y");
        assert_eq!(stride, 256, "rows padded to the wgpu alignment");
        assert_eq!(padded.len(), 256 * 4 * 3);

        // The buffer is region-local: compact index (x + 2*(y + 3*z)) lands at
        // padded[x + 256*(z + 4*y)] while the texture origin places it at
        // texel (1+x, 3+z, 2+y).
        for y in 0..3usize {
            for z in 0..4usize {
                for x in 0..2usize {
                    let src = x + 2 * (y + 3 * z);
                    let dst = x + 256 * (z + 4 * y);
                    assert_eq!(padded[dst], compact[src], "voxel ({x},{y},{z})");
                }
            }
        }
    }

    #[test]
    fn voxel_region_outside_window_is_skipped() {
        let compact = [7u8];
        assert!(pack_voxel_region([100, 0, 0], [1, 1, 1], [0, 0, 0], [8, 8, 8], &compact).is_none());
        assert!(pack_voxel_region([-5, 0, 0], [1, 1, 1], [0, 0, 0], [8, 8, 8], &compact).is_none());
    }

    #[test]
    fn voxel_region_negative_window_clips() {
        // Column partially left of the window: only the inside part is packed.
        let size = [4u32, 2, 1];
        let compact = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let (_, extent, _, padded) =
            pack_voxel_region([-6, 0, 0], size, [-4, 0, 0], [8, 8, 8], &compact).unwrap();
        assert_eq!(extent.width, 2, "only x -2..0 is inside the window");
        assert_eq!(padded[0], 3, "first inside voxel is compact x=2");
        assert_eq!(padded[1], 4);
        assert_eq!(padded[256], 7);
        assert_eq!(padded[257], 8);
    }
}
