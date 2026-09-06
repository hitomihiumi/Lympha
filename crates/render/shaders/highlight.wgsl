// Wireframe box around the block under the crosshair. Drawn into the HDR target
// with the rest of the world, so the tonemap treats it like everything else.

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
