// Fullscreen sky. Drawn first in the main pass with the depth test disabled, so
// it replaces the clear colour and the terrain then draws straight over it.

struct SkyOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) index: u32) -> SkyOutput {
    // One oversized triangle instead of two quad triangles: no diagonal seam and
    // no vertex buffer to bind.
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    let ndc = corner * 2.0 - vec2<f32>(1.0);
    var out: SkyOutput;
    out.clip_position = vec4<f32>(ndc, 1.0, 1.0);
    out.ndc = ndc;
    return out;
}

@fragment
fn fs_sky(input: SkyOutput) -> @location(0) vec4<f32> {
    // Unproject the pixel at both depth planes to recover its view ray.
    let near = u.inv_view_proj * vec4<f32>(input.ndc, 0.0, 1.0);
    let far = u.inv_view_proj * vec4<f32>(input.ndc, 1.0, 1.0);
    let dir = normalize(far.xyz / far.w - near.xyz / near.w);
    // Running it through the fog keeps the sky and the far terrain edge matched,
    // and turns the sky into open water when the camera is submerged.
    return vec4<f32>(apply_fog(sky_radiance(dir), dir, u.camera.w * 2.0), 1.0);
}
