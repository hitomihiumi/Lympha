// Shared prelude for every world shader: uniforms, the sky model, the lighting
// model and fog. Concatenated in front of the other files at build time, since
// WGSL has no include of its own.
//
// Everything below works in linear radiance and is allowed to exceed 1.0. The
// only place values are squeezed into display range is the tonemap in post.wgsl,
// which is what lets bright sources bloom instead of clipping to white.

struct Uniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    // xyz eye position, w far plane distance.
    camera: vec4<f32>,
    // xyz direction the sunlight travels (points down at noon), w shadow ray length.
    sun_dir: vec4<f32>,
    // rgb sun tint, w sun intensity.
    sun_color: vec4<f32>,
    // rgb sky colour at the horizon, w distance where the haze starts.
    sky_horizon: vec4<f32>,
    // rgb sky colour straight up, w distance where the haze is total.
    sky_zenith: vec4<f32>,
    // rgb sky light reaching surfaces the sun cannot see, w its intensity.
    ambient: vec4<f32>,
    // x shadow quality (0 off, 1 sharp, 2 soft), y seconds since start,
    // z underwater, w lantern strength.
    params: vec4<f32>,
    // xyz block coordinate of the voxel window corner.
    world_origin: vec4<f32>,
    // xyz size of the voxel window in blocks.
    world_size: vec4<f32>,
    // x screen-space water reflections on/off. The rest is spare.
    toggles: vec4<f32>,
    // Shadow tuning: x sun angular spread (penumbra tangent), y shadow ray
    // length in blocks, z where shadow rays start fading with distance,
    // w where they stop being traced at all.
    shadow_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;
@group(1) @binding(0) var world_tex: texture_3d<u32>;

// Torches and glowstone are firelight, not daylight.
const TORCH_COLOR = vec3<f32>(1.0, 0.58, 0.26);
// The light the player carries. Warmer and weaker than a placed torch.
const LANTERN_COLOR = vec3<f32>(1.0, 0.74, 0.46);
// Emissive faces are pushed past display white so the bloom pass can catch them.
const EMISSIVE_GAIN: f32 = 3.2;
// Bounced light that never reaches zero, so an unlit cave is dark but not a void.
const CAVE_FLOOR = vec3<f32>(0.006, 0.007, 0.011);
// Below this distance the full tap count is used, above it fewer.
const SHADOW_SOFT_DISTANCE: f32 = 28.0;
// A ray this dim is treated as fully blocked, which ends the walk early.
const SHADOW_CUTOFF: f32 = 0.035;
// How far two probe rays may disagree before the rest of the disc is worth
// casting. Below this the pixel is uniformly lit or uniformly shaded.
const SHADOW_AGREEMENT: f32 = 0.06;
// Cross-shaped blocks (grass tufts, flowers) carry this instead of a face index.
const NORMAL_FOLIAGE: u32 = 6u;

// Face index to unit normal, matching lympha_world::block::Face.
fn face_normal(code: u32) -> vec3<f32> {
    if (code >= NORMAL_FOLIAGE) {
        // Billboards have no face of their own; upright reads best.
        return vec3<f32>(0.0, 1.0, 0.0);
    }
    let dir = select(1.0, -1.0, (code & 1u) == 1u);
    let axis = code >> 1u;
    var n = vec3<f32>(0.0);
    if (axis == 0u) {
        n.x = dir;
    } else if (axis == 1u) {
        n.y = dir;
    } else {
        n.z = dir;
    }
    return n;
}

// Unpack a mesh vertex: ao:8 | sky:8 | block:8 | normal:3 | emissive:5.
struct VertexLight {
    ao: f32,
    sky: f32,
    block: f32,
    emissive: f32,
    normal: vec3<f32>,
    foliage: f32,
};

fn unpack_light(packed: u32) -> VertexLight {
    var out: VertexLight;
    out.ao = f32(packed & 0xffu) / 255.0;
    out.sky = f32((packed >> 8u) & 0xffu) / 255.0;
    out.block = f32((packed >> 16u) & 0xffu) / 255.0;
    let code = (packed >> 24u) & 7u;
    out.emissive = f32((packed >> 27u) & 31u) / 31.0;
    out.normal = face_normal(code);
    out.foliage = select(0.0, 1.0, code == NORMAL_FOLIAGE);
    return out;
}

fn sun_direction() -> vec3<f32> {
    // sun_dir travels with the light, so the direction towards the sun is its negation.
    return -normalize(u.sun_dir.xyz);
}

// How far below the horizon the sun is, as 0 at day and 1 at full night.
fn night_amount() -> f32 {
    return 1.0 - smoothstep(-0.06, 0.14, -u.sun_dir.y);
}

fn hash13(p: vec3<f32>) -> f32 {
    var q = fract(p * 0.1031);
    q = q + dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

// Sky radiance along a view ray. Used by the sky pass, by fog and by whatever a
// reflection ray hits nothing, so all three always agree.
fn sky_radiance(dir: vec3<f32>) -> vec3<f32> {
    let up = clamp(dir.y, 0.0, 1.0);
    // The exponent keeps the horizon band tight instead of smearing it halfway up.
    var color = mix(u.sky_horizon.rgb, u.sky_zenith.rgb, pow(up, 0.55));
    // Below the horizon the sky darkens into ground haze.
    color = mix(color * 0.55, color, smoothstep(-0.35, 0.0, dir.y));

    let to_sun = sun_direction();
    let cos_sun = dot(dir, to_sun);
    let above = smoothstep(-0.12, 0.05, to_sun.y);
    // A broad forward-scattering halo, then the disc itself, blown well past
    // white so it survives the tonemap as a bright core with a bloom skirt.
    color += u.sun_color.rgb * pow(max(cos_sun, 0.0), 8.0) * 0.28 * u.sun_color.w;
    color += u.sun_color.rgb * pow(max(cos_sun, 0.0), 1400.0) * 14.0 * above;

    let night = night_amount();
    if (night > 0.01) {
        let cell = floor(dir * 260.0);
        let star = step(0.9972, hash13(cell));
        let twinkle = 0.65 + 0.35 * sin(u.params.y * 2.1 + hash13(cell + 7.0) * 40.0);
        color += vec3<f32>(star * twinkle * night * smoothstep(0.0, 0.2, dir.y) * 2.2);
    }
    return color;
}

// The voxel window stores how much of a light ray each block swallows, as
// (y, x, z). Outside the window counts as clear: the world simply is not known
// there, and guessing solid would put a shadow wall at the window edge.
//
// The window scrolls rather than moving its contents, so a block always lives at
// its world position wrapped by the window size. Walking one chunk east only
// overwrites the strip that just fell off the west side; everything already
// uploaded stays exactly where it is.
fn voxel_opacity(pos: vec3<i32>) -> f32 {
    let origin = vec3<i32>(u.world_origin.xyz);
    let size = vec3<i32>(u.world_size.xyz);
    let local = pos - origin;
    if (any(local < vec3<i32>(0)) || any(local >= size)) {
        return 0.0;
    }
    let wrapped = ((pos % size) + size) % size;
    return f32(textureLoad(world_tex, wrapped.yxz, 0).x) * (1.0 / 255.0);
}

// Amanatides-Woo traversal towards the sun, returning how much light survives.
//
// Transmittance accumulates instead of stopping at the first hit, so a block
// that only partly fills its cell only partly shades: a leaf canopy dapples the
// ground, water dims what is under it, and a tuft of grass is nearly invisible
// to the sun. A solid block still ends the walk on the first step.
fn trace_sun(p0: vec3<f32>, dir: vec3<f32>, max_dist: f32) -> f32 {
    var pos = vec3<i32>(floor(p0));
    let sgn = sign(dir);
    let live = abs(dir) > vec3<f32>(1e-6);
    let delta = select(vec3<f32>(1e9), abs(1.0 / dir), live);
    let boundary = vec3<f32>(pos) + max(sgn, vec3<f32>(0.0));
    var tmax = select(vec3<f32>(1e9), (boundary - p0) / dir, live);
    var t = 0.0;
    var light = 1.0;
    // A DDA crosses at most one boundary per axis per block of distance.
    let steps = i32(ceil(max_dist * 1.8)) + 2;
    // The window is a convex box and the ray is straight, so once the walk
    // leaves it, it never comes back. Everything out there reads as clear
    // anyway; stopping here instead of walking to max_dist is what keeps rays
    // that leave over the top or sideways from costing their full length.
    let window_origin = vec3<i32>(u.world_origin.xyz);
    let window_end = window_origin + vec3<i32>(u.world_size.xyz);
    for (var i = 0; i < steps; i = i + 1) {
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
        if (t > max_dist || any(pos < window_origin) || any(pos >= window_end)) {
            break;
        }
        let opacity = voxel_opacity(pos);
        if (opacity > 0.0) {
            light = light * (1.0 - opacity);
            if (light < SHADOW_CUTOFF) {
                return 0.0;
            }
        }
    }
    return light;
}

// How much of the sun a point can see, from 0 (fully shaded) to 1.
//
// Four cheap rejections come before any ray is cast, and together they remove
// most of the work in a typical frame: shadows switched off, a night sun, a face
// turned away from the sun, and a point the sky light says is sealed off from
// the sky. The last one is what makes caves free - underground there is nothing
// worth tracing.
fn sun_shadow(
    world_pos: vec3<f32>,
    normal: vec3<f32>,
    ndotl: f32,
    sky: f32,
    dist: f32,
    tap_budget: i32,
) -> f32 {
    // Every rejected case has another factor that already zeroes the sun term,
    // so full visibility is the safe answer for all of them.
    if (u.params.x < 0.5 || ndotl <= 0.0 || sky <= 0.004 || u.sun_color.w <= 0.02) {
        return 1.0;
    }
    let fade_near = u.shadow_params.z;
    let fade_far = u.shadow_params.w;
    let fade = 1.0 - smoothstep(fade_near, fade_far, dist);
    if (fade <= 0.001) {
        return 1.0;
    }

    let to_sun = sun_direction();
    // Pick a reference axis the sun is never parallel to, or the cross product
    // collapses when the sun is straight overhead.
    let axis = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(to_sun.y) > 0.95);
    let tangent = normalize(cross(to_sun, axis));
    let bitangent = cross(to_sun, tangent);
    // Leave along the surface normal, or the first voxel the ray enters is the
    // block being shaded and every lit face shadows itself.
    let p0 = world_pos + normal * 0.035 + to_sun * 0.02;

    // One ray gives a hard edge for a fraction of the cost. Extra rays only pay
    // for themselves up close, where the penumbra is wide enough to see, so the
    // count drops with distance even at the higher setting.
    var taps = 1;
    if (u.params.x > 1.5) {
        if (dist < SHADOW_SOFT_DISTANCE) {
            taps = 4;
        } else if (dist < fade_near * 0.6) {
            taps = 2;
        }
    }
    // A spread of zero makes every tap the same ray: the soft setting then
    // costs four times as much for exactly the hard answer.
    if (u.shadow_params.x < 0.004) {
        taps = 1;
    }
    // A caller that cannot show a penumbra anyway pays for fewer rays. Water is
    // the case that matters: its surface is already moving, and it is the one
    // surface that can fill the whole screen at a grazing angle.
    taps = min(taps, max(tap_budget, 1));
    // Rotating the tap pattern per small world cell breaks the banding a fixed
    // pattern would leave. Anchored in world space rather than screen space, so
    // it stays put instead of crawling when the camera moves.
    let rotation = hash13(floor(world_pos * 12.0)) * 6.2831853;

    // The first tap always rides the exact sun direction: the geometric shadow
    // edge is where precision matters most, and a lone tap at quality 1 would
    // otherwise wander off-centre by half the disc. Spreading the direction of
    // the remaining taps rather than their origin is what gives contact
    // hardening for free: rays that travel further before hitting something
    // have drifted further apart, so a distant occluder blurs and one touching
    // the surface stays sharp. Golden angle keeps any number of taps evenly
    // spread over the rest of the disc.
    let spread = u.shadow_params.x;
    var sum = trace_sun(p0, to_sun, u.sun_dir.w);
    var probes = 1;
    for (var i = 1; i < taps; i = i + 1) {
        let angle = rotation + f32(i) * 2.3999632;
        let radius = sqrt(f32(i) / f32(taps)) * spread;
        let ray = normalize(to_sun + tangent * (cos(angle) * radius) + bitangent * (sin(angle) * radius));
        let visible = trace_sun(p0, ray, u.sun_dir.w);
        sum = sum + visible;
        probes = probes + 1;
        // Two results that agree mean the whole disc sees the same thing, so
        // the remaining taps would only confirm it. They disagree exactly on a
        // penumbra edge, which is the one place the extra rays earn their keep.
        // Most of the screen is not an edge, so this is most of the cost.
        if (probes == 2 && abs(sum * 0.5 - visible) < SHADOW_AGREEMENT) {
            break;
        }
    }
    let lit = sum / f32(probes);
    return mix(1.0, lit, fade);
}

// Torch falloff. Block light arrives as level/15; the exponential curve keeps a
// torch as a tight bright pool instead of a wide flat wash.
fn torch_falloff(block_light: f32) -> f32 {
    if (block_light <= 0.001) {
        return 0.0;
    }
    let raw = pow(0.78, 15.0 * (1.0 - block_light));
    return clamp((raw - 0.028) / 0.972, 0.0, 1.0);
}

// The light the player carries. Quadratic falloff, so it lights the room you are
// standing in and leaves the rest of the cave dark.
fn lantern_light(world_pos: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let strength = u.params.w;
    if (strength <= 0.001) {
        return vec3<f32>(0.0);
    }
    let offset = u.camera.xyz - world_pos;
    let dist = length(offset);
    let to_light = offset / max(dist, 1e-4);
    let attenuation = 1.0 / (1.0 + dist * dist * 0.06);
    // Partly wrapped, so surfaces just off-axis do not go abruptly black.
    let ndotl = max(dot(normal, to_light), 0.0) * 0.7 + 0.3;
    return LANTERN_COLOR * strength * attenuation * ndotl;
}

// How much the sun faces this surface, foliage included.
fn surface_ndotl(normal: vec3<f32>, foliage: f32) -> f32 {
    let raw = dot(normal, sun_direction());
    // Foliage is a flat billboard with no real normal, so it is lit from both
    // sides and only weakly directional.
    return mix(max(raw, 0.0), 0.45 + 0.35 * abs(raw), foliage);
}

/// Full surface lighting with the shadow term already known.
///
/// Split out because water needs the same shadow for its diffuse and for its
/// specular glint, and tracing it twice was doubling the cost of every water
/// pixel on screen.
fn shade_surface_shadowed(
    albedo: vec3<f32>,
    world_pos: vec3<f32>,
    normal: vec3<f32>,
    light: VertexLight,
    ndotl: f32,
    shadow: f32,
) -> vec3<f32> {
    // Sky light gates every daylight term: roofed over means no sun and no sky.
    let sun = u.sun_color.rgb * u.sun_color.w * ndotl * shadow * light.sky;
    // Upward faces see more of the sky dome than downward ones.
    let hemisphere = 0.5 + 0.5 * normal.y;
    let ambient = u.ambient.rgb * u.ambient.w * mix(hemisphere, 0.85, light.foliage) * light.sky;
    let torch = TORCH_COLOR * torch_falloff(light.block);
    let lantern = lantern_light(world_pos, normal);

    // Occlusion belongs to the omnidirectional terms; direct sun is barely touched
    // by it, which keeps corner darkening from eating the sunlit side of a hill.
    let occluded = (ambient + torch + lantern + CAVE_FLOOR) * light.ao;
    let direct = sun * mix(1.0, light.ao, 0.3);
    return albedo * (direct + occluded) + albedo * light.emissive * EMISSIVE_GAIN;
}

// Full surface lighting. `albedo` is linear, straight off the atlas.
fn shade_surface(
    albedo: vec3<f32>,
    world_pos: vec3<f32>,
    normal: vec3<f32>,
    light: VertexLight,
    dist: f32,
) -> vec3<f32> {
    let ndotl = surface_ndotl(normal, light.foliage);
    let shadow = sun_shadow(world_pos, normal, ndotl, light.sky, dist, 4);
    return shade_surface_shadowed(albedo, world_pos, normal, light, ndotl, shadow);
}

// Distance haze. Above water it blends into the sky along the view ray, so the
// far edge of the world dissolves into whatever part of the sky is behind it
// rather than into one flat colour.
fn apply_fog(color: vec3<f32>, view_dir: vec3<f32>, dist: f32) -> vec3<f32> {
    let underwater = u.params.z > 0.5;
    if (underwater) {
        let absorbed = 1.0 - exp(-dist * 0.16);
        let water_tint = mix(
            vec3<f32>(0.008, 0.032, 0.055),
            vec3<f32>(0.03, 0.17, 0.26),
            u.sun_color.w,
        );
        return mix(color, water_tint, clamp(absorbed, 0.0, 1.0));
    }
    // The haze is pinned to the view distance rather than to the far plane, so
    // it always finishes exactly where the last chunk does and the world never
    // ends against a visible edge.
    let start = u.sky_horizon.w;
    let end = u.sky_zenith.w;
    let d = clamp((dist - start) / max(end - start, 1.0), 0.0, 1.0);
    // Cubed, so the haze stays out of the way until the last stretch and then
    // closes fast enough to hide the edge of the loaded world.
    let fog = 1.0 - exp(-d * d * d * 6.0);
    return mix(color, sky_radiance(view_dir), fog);
}
