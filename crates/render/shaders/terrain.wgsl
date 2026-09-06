// Opaque world geometry. Appended to common.wgsl.
//
// Two entry point pairs share one vertex layout: the depth prepass, which only
// needs positions and the alpha test, and the shading pass, which runs once per
// surviving pixel because the prepass already resolved visibility.

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world_position: vec3<f32>,
    @location(2) light: vec3<f32>,
    @location(3) normal: vec3<f32>,
    @location(4) material: vec2<f32>,
};

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) packed: u32,
) -> VertexOutput {
    let light = unpack_light(packed);
    var out: VertexOutput;
    out.clip_position = u.view_proj * vec4<f32>(position, 1.0);
    out.uv = uv;
    out.world_position = position;
    // Only these three vary across a quad and need interpolating.
    out.light = vec3<f32>(light.ao, light.sky, light.block);
    out.normal = light.normal;
    out.material = vec2<f32>(light.emissive, light.foliage);
    return out;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(atlas, atlas_sampler, input.uv);
    if (texel.a < 0.05) {
        discard;
    }
    var light: VertexLight;
    light.ao = input.light.x;
    light.sky = input.light.y;
    light.block = input.light.z;
    light.emissive = input.material.x;
    light.foliage = input.material.y;
    light.normal = input.normal;

    let to_eye = u.camera.xyz - input.world_position;
    let dist = length(to_eye);
    let color = shade_surface(texel.rgb, input.world_position, input.normal, light, dist);
    let view_dir = -to_eye / max(dist, 1e-4);
    return vec4<f32>(apply_fog(color, view_dir, dist), 1.0);
}

// Depth prepass. The alpha test has to be repeated here, otherwise the empty
// corners of a grass billboard would claim depth and punch holes in the world
// behind them.
struct DepthOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_depth(
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) packed: u32,
) -> DepthOutput {
    var out: DepthOutput;
    out.clip_position = u.view_proj * vec4<f32>(position, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_depth(input: DepthOutput) {
    if (textureSample(atlas, atlas_sampler, input.uv).a < 0.05) {
        discard;
    }
}
