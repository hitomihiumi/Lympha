use glam::{Mat4, Vec3};

#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub position: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub fov_y_degrees: f32,
    pub znear: f32,
    pub zfar: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            position: Vec3::new(8.0, 96.0, 8.0),
            yaw: 2.35,
            pitch: -0.30,
            fov_y_degrees: 70.0,
            znear: 0.1,
            zfar: 1200.0,
        }
    }
}

impl Camera {
    pub fn forward(&self) -> Vec3 {
        let cp = self.pitch.cos();
        Vec3::new(cp * self.yaw.sin(), self.pitch.sin(), -cp * self.yaw.cos())
    }

    pub fn right(&self) -> Vec3 {
        self.forward().cross(Vec3::Y).normalize_or_zero()
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let proj = glam::camera::rh::proj::directx::perspective(
            self.fov_y_degrees.to_radians(),
            aspect,
            self.znear,
            self.zfar,
        );
        let view = glam::camera::rh::view::look_to_mat4(self.position, self.forward(), Vec3::Y);
        proj * view
    }

    pub fn chunk(&self) -> lympha_world::ChunkPos {
        lympha_world::ChunkPos::new(
            (self.position.x / 16.0).floor() as i32,
            (self.position.z / 16.0).floor() as i32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_zero_faces_negative_z() {
        let camera = Camera {
            yaw: 0.0,
            pitch: 0.0,
            ..Default::default()
        };
        let forward = camera.forward();
        assert!(forward.z < -0.999);
        assert!(forward.x.abs() < 0.001);
        let right = camera.right();
        assert!(right.x > 0.999);
    }
}
