// Bloom and the final tonemap. Standalone: no world uniforms here.
//
// The world is rendered into a floating point target where a torch, a sunlit
// snow field and the sun disc itself all keep their real relative brightness.
// This file is the only place those values are squeezed into what a monitor can
// show, which is what makes bright things bloom instead of flattening to white.

struct Post {
    // x exposure, y bloom strength, z encode sRGB manually, w seconds.
    params: vec4<f32>,
};

// One layout for every post pipeline, so a bloom step and the composite bind the
// same way. The bloom steps simply never read the last two entries.
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var src_sampler: sampler;
@group(0) @binding(2) var bloom_tex: texture_2d<f32>;
@group(0) @binding(3) var<uniform> post: Post;

// Where a pixel starts counting as a light source rather than a lit surface.
const BLOOM_THRESHOLD: f32 = 1.05;
const BLOOM_KNEE: f32 = 0.62;

struct FullscreenOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: FullscreenOutput;
    out.clip_position = vec4<f32>(corner * 2.0 - vec2<f32>(1.0), 0.0, 1.0);
    out.uv = vec2<f32>(corner.x, 1.0 - corner.y);
    return out;
}

// Four bilinear taps around the target texel centre. Each tap already averages
// four source texels, so this is a 16 texel box for the price of four fetches.
fn box_sample(uv: vec2<f32>, texel: vec2<f32>) -> vec3<f32> {
    let o = texel * 0.5;
    return (textureSampleLevel(src, src_sampler, uv + vec2<f32>(-o.x, -o.y), 0.0).rgb
        + textureSampleLevel(src, src_sampler, uv + vec2<f32>(o.x, -o.y), 0.0).rgb
        + textureSampleLevel(src, src_sampler, uv + vec2<f32>(-o.x, o.y), 0.0).rgb
        + textureSampleLevel(src, src_sampler, uv + vec2<f32>(o.x, o.y), 0.0).rgb) * 0.25;
}

// Soft-knee threshold: a hard cut makes the bloom pop in and out as a surface
// crosses the threshold, which reads as flicker while the camera moves.
fn prefilter(color: vec3<f32>) -> vec3<f32> {
    let brightness = max(color.r, max(color.g, color.b));
    let soft = clamp(brightness - BLOOM_THRESHOLD + BLOOM_KNEE, 0.0, 2.0 * BLOOM_KNEE);
    let contribution = max(
        soft * soft / (4.0 * BLOOM_KNEE + 1e-4),
        brightness - BLOOM_THRESHOLD,
    );
    return color * (contribution / max(brightness, 1e-4));
}

@fragment
fn fs_bright(input: FullscreenOutput) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(src));
    return vec4<f32>(prefilter(box_sample(input.uv, texel)), 1.0);
}

@fragment
fn fs_down(input: FullscreenOutput) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(src));
    return vec4<f32>(box_sample(input.uv, texel), 1.0);
}

// Upsample with a tent filter, blended additively onto the larger mip.
@fragment
fn fs_up(input: FullscreenOutput) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(src));
    var sum = vec3<f32>(0.0);
    sum += textureSampleLevel(src, src_sampler, input.uv + vec2<f32>(-texel.x, 0.0), 0.0).rgb * 2.0;
    sum += textureSampleLevel(src, src_sampler, input.uv + vec2<f32>(texel.x, 0.0), 0.0).rgb * 2.0;
    sum += textureSampleLevel(src, src_sampler, input.uv + vec2<f32>(0.0, -texel.y), 0.0).rgb * 2.0;
    sum += textureSampleLevel(src, src_sampler, input.uv + vec2<f32>(0.0, texel.y), 0.0).rgb * 2.0;
    sum += textureSampleLevel(src, src_sampler, input.uv, 0.0).rgb * 4.0;
    sum += textureSampleLevel(src, src_sampler, input.uv + vec2<f32>(-texel.x, -texel.y), 0.0).rgb;
    sum += textureSampleLevel(src, src_sampler, input.uv + vec2<f32>(texel.x, -texel.y), 0.0).rgb;
    sum += textureSampleLevel(src, src_sampler, input.uv + vec2<f32>(-texel.x, texel.y), 0.0).rgb;
    sum += textureSampleLevel(src, src_sampler, input.uv + vec2<f32>(texel.x, texel.y), 0.0).rgb;
    return vec4<f32>(sum / 16.0, 1.0);
}

// Narkowicz's fit of the ACES filmic curve: cheap, and it rolls highlights off
// towards white instead of clipping each channel on its own, which is what stops
// a bright sky from turning into flat cyan.
fn tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_composite(input: FullscreenOutput) -> @location(0) vec4<f32> {
    var color = textureSampleLevel(src, src_sampler, input.uv, 0.0).rgb;
    color += textureSampleLevel(bloom_tex, src_sampler, input.uv, 0.0).rgb * post.params.y;
    color = tonemap(color * post.params.x);
    if (post.params.z > 0.5) {
        // The swapchain is a plain UNORM format, so the transfer curve is ours to apply.
        color = pow(color, vec3<f32>(1.0 / 2.2));
    }
    // A dark cave is exactly where 8 bit output bands. One LSB of noise costs
    // nothing and hides it.
    let noise = fract(sin(dot(input.uv, vec2<f32>(12.9898, 78.233))) * 43758.5453);
    color += (noise - 0.5) / 255.0;
    return vec4<f32>(color, 1.0);
}
