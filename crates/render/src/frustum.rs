use glam::{Mat4, Vec3, Vec4, Vec4Swizzles};

#[derive(Debug, Clone, Copy)]
pub struct Frustum {
    planes: [Vec4; 6],
}

impl Frustum {
    pub fn from_view_proj(matrix: &Mat4) -> Self {
        let row = |i: usize| {
            Vec4::new(
                matrix.x_axis[i],
                matrix.y_axis[i],
                matrix.z_axis[i],
                matrix.w_axis[i],
            )
        };
        let r0 = row(0);
        let r1 = row(1);
        let r2 = row(2);
        let r3 = row(3);
        let mut planes = [
            r3 + r0,
            r3 - r0,
            r3 + r1,
            r3 - r1,
            r3 + r2,
            r3 - r2,
        ];
        for plane in &mut planes {
            let length = plane.xyz().length();
            if length > 0.0 {
                *plane /= length;
            }
        }
        Self { planes }
    }

    pub fn contains_aabb(&self, min: Vec3, max: Vec3) -> bool {
        for plane in &self.planes {
            let normal = plane.xyz();
            let p_vertex = Vec3::select(
                normal.cmple(Vec3::ZERO),
                min,
                max,
            );
            if plane.dot(Vec4::from((p_vertex, 1.0))) < 0.0 {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera;

    #[test]
    fn frustum_rejects_behind_camera() {
        let camera = Camera::default();
        let frustum = Frustum::from_view_proj(&camera.view_proj(16.0 / 9.0));
        let forward = camera.forward();
        let ahead = camera.position + forward * 100.0;
        let behind = camera.position - forward * 100.0;
        assert!(frustum.contains_aabb(ahead - Vec3::splat(8.0), ahead + Vec3::splat(8.0)));
        assert!(!frustum.contains_aabb(behind - Vec3::splat(8.0), behind + Vec3::splat(8.0)));
    }
}
