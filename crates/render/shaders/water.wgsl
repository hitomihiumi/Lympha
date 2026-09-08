// Water surface. Appended to common.wgsl.
//
// Drawn after the opaque pass with read-only depth, so it can ray-march the
// scene depth buffer for reflections while blending over the scene colour.

@group(2) @binding(0) var scene_depth: texture_2d<f32>;
@group(2) @binding(1) var scene_color: texture_2d<f32>;

// Screen-space reflection budget. Beyond this the sky is used instead, which is
// both cheaper and less wrong: distant water reflects mostly sky anyway.
const SSR_STEPS: i32 = 14;
const SSR_REFINE: i32 = 3;
const SSR_MAX_DISTANCE: f32 = 38.0;
const SSR_RANGE: f32 = 60.0;
// A reflection climbing this steeply leaves the scene before it can hit
// anything, so marching it is guaranteed to end at the sky.
const SSR_SKY_SLOPE: f32 = 0.5;
// Water gets fewer shadow rays than the ground: its surface is in motion, so a
// traced penumbra is invisible on it, and it is the one material that can cover
// the whole screen at a grazing angle.
const WATER_SHADOW_TAPS: i32 = 2;
// Deep water absorbs red first; this is the colour the albedo is pushed towards.
const WATER_TINT = vec3<f32>(0.16, 0.42, 0.52);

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
    out.light = vec3<f32>(light.ao, light.sky, light.block);
    out.normal = light.normal;
    out.material = vec2<f32>(light.emissive, light.foliage);
    return out;
}

// Two crossing directional waves, differentiated analytically. Cheaper and
// steadier than sampling a normal map, and it never repeats visibly.
fn water_normal(p: vec2<f32>, t: f32) -> vec3<f32> {
    let dir1 = vec2<f32>(0.72, 0.69);
    let dir2 = vec2<f32>(-0.31, 0.95);
    let k1 = 1.15;
    let k2 = 2.35;
    let a1 = 0.055;
    let a2 = 0.025;
    let phase1 = dot(p, dir1) * k1 + t * 1.3;
    let phase2 = dot(p, dir2) * k2 - t * 1.9;
    let slope = dir1 * (a1 * k1 * cos(phase1)) + dir2 * (a2 * k2 * cos(phase2));
    return normalize(vec3<f32>(-slope.x, 1.0, -slope.y));
}

// World position to texture coordinates, with the y flip screen space needs.
fn to_screen(world: vec3<f32>) -> vec3<f32> {
    let clip = u.view_proj * vec4<f32>(world, 1.0);
    if (clip.w <= 0.0) {
        return vec3<f32>(-1.0);
    }
    let ndc = clip.xyz / clip.w;
    return vec3<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5, ndc.z);
}

fn scene_at(uv: vec2<f32>, dim: vec2<f32>) -> vec3<f32> {
    let coord = vec2<i32>(clamp(uv * dim, vec2<f32>(0.0), dim - 1.0));
    return textureLoad(scene_color, coord, 0).rgb;
}

fn depth_at(uv: vec2<f32>, dim: vec2<f32>) -> f32 {
    let coord = vec2<i32>(clamp(uv * dim, vec2<f32>(0.0), dim - 1.0));
    return textureLoad(scene_depth, coord, 0).x;
}

// March the reflected ray against the depth buffer, then bisect around the
// crossing. Misses fall back to the sky, so nothing is ever left undefined.
fn reflection(world_pos: vec3<f32>, normal: vec3<f32>, view: vec3<f32>) -> vec3<f32> {
    let ray = reflect(view, normal);
    let sky = sky_radiance(ray);
    // Three ways out before a single tap: the ray goes down into the water, it
    // climbs steeply enough that only sky is up there, or the surface is far
    // enough away that a screen-space march would be mostly noise anyway.
    if (ray.y < 0.02 || ray.y > SSR_SKY_SLOPE
        || distance(world_pos, u.camera.xyz) > SSR_RANGE) {
        return sky;
    }
    let dim = vec2<f32>(textureDimensions(scene_depth));
    var previous = 0.0;
    var t = 0.5;
    var hit = -1.0;
    for (var i = 0; i < SSR_STEPS; i = i + 1) {
        let s = to_screen(world_pos + ray * t);
        if (s.x < 0.0 || s.x > 1.0 || s.y < 0.0 || s.y > 1.0) {
            break;
        }
        if (s.z > depth_at(s.xy, dim) + 0.0002) {
            var lo = previous;
            var hi = t;
            for (var j = 0; j < SSR_REFINE; j = j + 1) {
                let mid = (lo + hi) * 0.5;
                let sm = to_screen(world_pos + ray * mid);
                if (sm.z > depth_at(sm.xy, dim) + 0.0002) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            hit = hi;
            break;
        }
        previous = t;
        t = t * 1.45 + 0.25;
        if (t > SSR_MAX_DISTANCE) {
            break;
        }
    }
    if (hit < 0.0) {
        return sky;
    }
    let s = to_screen(world_pos + ray * hit);
    // Fade the reflection out at the screen edges, where the information the
    // march depends on simply is not there any more.
    let edge = min(min(s.x, 1.0 - s.x), min(s.y, 1.0 - s.y));
    let color_dim = vec2<f32>(textureDimensions(scene_color));
    return mix(sky, scene_at(s.xy, color_dim), smoothstep(0.0, 0.06, edge));
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(atlas, atlas_sampler, input.uv);
    let to_eye = u.camera.xyz - input.world_position;
    let dist = length(to_eye);
    let view = -to_eye / max(dist, 1e-4);

    // Waves flatten out with distance, otherwise they alias into noise.
    let detail = 1.0 - smoothstep(24.0, 90.0, dist);
    let flat_normal = vec3<f32>(0.0, 1.0, 0.0);
    let normal = normalize(mix(flat_normal, water_normal(input.world_position.xz, u.params.y), detail));

    var light: VertexLight;
    light.ao = input.light.x;
    light.sky = input.light.y;
    light.block = input.light.z;
    light.emissive = input.material.x;
    light.foliage = 0.0;
    light.normal = normal;

    // The shadow is traced once and used by both the diffuse and the glint.
    let to_sun = sun_direction();
    let ndotl = max(dot(normal, to_sun), 0.0);
    let shadow = sun_shadow(
        input.world_position,
        flat_normal,
        ndotl,
        light.sky,
        dist,
        WATER_SHADOW_TAPS,
    );

    let albedo = mix(texel.rgb, WATER_TINT, 0.55);
    var color =
        shade_surface_shadowed(albedo, input.world_position, normal, light, ndotl, shadow);

    // Schlick, with water's real normal-incidence reflectance.
    let facing = clamp(dot(normal, -view), 0.0, 1.0);
    var fresnel = 0.02 + 0.98 * pow(1.0 - facing, 5.0);
    if (u.params.z > 0.5) {
        // Seen from below the surface is a window, not a mirror.
        fresnel = fresnel * 0.25;
    }
    // Below the waterline there is no scene above to reflect, so skip the march.
    // This has to branch rather than use `select`, which evaluates both arms.
    var mirror = sky_radiance(reflect(view, normal));
    if (u.params.z <= 0.5 && u.toggles.x > 0.5) {
        mirror = reflection(input.world_position, normal, view);
    }
    color = mix(color, mirror, clamp(fresnel, 0.0, 0.92));

    // Specular glint, gated by the same shadow so water in a mountain's shadow
    // does not sparkle.
    let highlight = pow(max(dot(reflect(view, normal), to_sun), 0.0), 220.0);
    color += u.sun_color.rgb * u.sun_color.w * highlight * shadow * light.sky * 2.4;

    let alpha = clamp(mix(0.66, 0.97, fresnel), 0.0, 1.0);
    return vec4<f32>(apply_fog(color, view, dist), alpha);
}
