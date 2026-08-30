use glam::Vec3;
use lympha_world::BlockPos;

pub trait SolidAt {
    fn solid_at(&self, pos: BlockPos) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RaycastHit {
    pub block: BlockPos,
    pub adjacent: BlockPos,
}

pub fn raycast(
    origin: Vec3,
    dir: Vec3,
    max_dist: f32,
    is_hit: impl Fn(BlockPos) -> bool,
) -> Option<RaycastHit> {
    let dir = dir.normalize_or_zero();
    if dir == Vec3::ZERO {
        return None;
    }
    let mut x = origin.x.floor() as i32;
    let mut y = origin.y.floor() as i32;
    let mut z = origin.z.floor() as i32;

    let step_x = if dir.x >= 0.0 { 1 } else { -1 };
    let step_y = if dir.y >= 0.0 { 1 } else { -1 };
    let step_z = if dir.z >= 0.0 { 1 } else { -1 };

    let t_delta = |d: f32| if d != 0.0 { (1.0 / d).abs() } else { f32::INFINITY };
    let t_delta_x = t_delta(dir.x);
    let t_delta_y = t_delta(dir.y);
    let t_delta_z = t_delta(dir.z);

    let boundary = |o: f32, floor: i32, d: f32| -> f32 {
        if d > 0.0 {
            (floor + 1) as f32 - o
        } else if d < 0.0 {
            o - floor as f32
        } else {
            f32::INFINITY
        }
    };
    let mut t_max_x = if dir.x != 0.0 {
        boundary(origin.x, x, dir.x) * t_delta_x
    } else {
        f32::INFINITY
    };
    let mut t_max_y = if dir.y != 0.0 {
        boundary(origin.y, y, dir.y) * t_delta_y
    } else {
        f32::INFINITY
    };
    let mut t_max_z = if dir.z != 0.0 {
        boundary(origin.z, z, dir.z) * t_delta_z
    } else {
        f32::INFINITY
    };

    let mut t = 0.0f32;
    loop {
        let from = BlockPos::new(x, y, z);
        if t_max_x < t_max_y && t_max_x < t_max_z {
            x += step_x;
            t = t_max_x;
            t_max_x += t_delta_x;
        } else if t_max_y < t_max_z {
            y += step_y;
            t = t_max_y;
            t_max_y += t_delta_y;
        } else {
            z += step_z;
            t = t_max_z;
            t_max_z += t_delta_z;
        }
        if t > max_dist {
            return None;
        }
        let block = BlockPos::new(x, y, z);
        if is_hit(block) {
            return Some(RaycastHit { block, adjacent: from });
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct SweepOutcome {
    pub on_ground: bool,
    pub hit_x: bool,
    pub hit_y: bool,
    pub hit_z: bool,
}

#[derive(Debug, Clone)]
pub struct KinematicBody {
    pub position: Vec3,
    pub velocity: Vec3,
    pub half_width: f32,
    pub height: f32,
}

const EPS: f32 = 1e-3;
const MAX_STEP: f32 = 0.4;

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
    Z,
}

impl KinematicBody {
    pub fn new(position: Vec3, half_width: f32, height: f32) -> Self {
        Self {
            position,
            velocity: Vec3::ZERO,
            half_width,
            height,
        }
    }

    fn overlaps_solid(&self, pos: Vec3, solid: &impl SolidAt) -> bool {
        let min_x = (pos.x - self.half_width).floor() as i32;
        let max_x = (pos.x + self.half_width).floor() as i32;
        let min_y = pos.y.floor() as i32;
        let max_y = (pos.y + self.height).floor() as i32;
        let min_z = (pos.z - self.half_width).floor() as i32;
        let max_z = (pos.z + self.half_width).floor() as i32;
        for y in min_y..=max_y {
            for z in min_z..=max_z {
                for x in min_x..=max_x {
                    if solid.solid_at(BlockPos::new(x, y, z)) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn sweep(&mut self, dt: f32, solid: &impl SolidAt) -> SweepOutcome {
        let mut outcome = SweepOutcome::default();
        let travel = self.velocity * dt;
        let max_travel = travel.x.abs().max(travel.y.abs()).max(travel.z.abs());
        let steps = (max_travel / MAX_STEP).ceil().max(1.0) as u32;
        let sub_dt = dt / steps as f32;
        for _ in 0..steps {
            self.step_axis(Axis::Y, self.velocity.y * sub_dt, solid, &mut outcome);
            self.step_axis(Axis::X, self.velocity.x * sub_dt, solid, &mut outcome);
            self.step_axis(Axis::Z, self.velocity.z * sub_dt, solid, &mut outcome);
        }
        outcome
    }

    fn step_axis(
        &mut self,
        axis: Axis,
        delta: f32,
        solid: &impl SolidAt,
        outcome: &mut SweepOutcome,
    ) {
        if delta == 0.0 {
            return;
        }
        let mut new_pos = self.position;
        match axis {
            Axis::X => new_pos.x += delta,
            Axis::Y => new_pos.y += delta,
            Axis::Z => new_pos.z += delta,
        }
        if !self.overlaps_solid(new_pos, solid) {
            self.position = new_pos;
            return;
        }
        match axis {
            Axis::X => {
                if delta > 0.0 {
                    new_pos.x = (new_pos.x + self.half_width).floor() - self.half_width - EPS;
                } else {
                    new_pos.x = (new_pos.x - self.half_width).floor() + 1.0 + self.half_width + EPS;
                }
                outcome.hit_x = true;
                self.velocity.x = 0.0;
            }
            Axis::Y => {
                if delta < 0.0 {
                    new_pos.y = new_pos.y.floor() + 1.0 + EPS;
                    outcome.on_ground = true;
                } else {
                    new_pos.y = (new_pos.y + self.height).floor() - self.height - EPS;
                }
                outcome.hit_y = true;
                self.velocity.y = 0.0;
            }
            Axis::Z => {
                if delta > 0.0 {
                    new_pos.z = (new_pos.z + self.half_width).floor() - self.half_width - EPS;
                } else {
                    new_pos.z = (new_pos.z - self.half_width).floor() + 1.0 + self.half_width + EPS;
                }
                outcome.hit_z = true;
                self.velocity.z = 0.0;
            }
        }
        if self.overlaps_solid(new_pos, solid) {
            new_pos = self.position;
        }
        self.position = new_pos;
    }

    pub fn intersects_block(&self, block: BlockPos) -> bool {
        let block_min = Vec3::new(block.x as f32, block.y as f32, block.z as f32);
        let block_max = block_min + Vec3::splat(1.0);
        let aabb_min = self.position - Vec3::new(self.half_width, 0.0, self.half_width);
        let aabb_max =
            self.position + Vec3::new(self.half_width, self.height, self.half_width);
        aabb_min.x < block_max.x
            && aabb_max.x > block_min.x
            && aabb_min.y < block_max.y
            && aabb_max.y > block_min.y
            && aabb_min.z < block_max.z
            && aabb_max.z > block_min.z
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    struct Grid(HashSet<BlockPos>);

    impl SolidAt for Grid {
        fn solid_at(&self, pos: BlockPos) -> bool {
            self.0.contains(&pos)
        }
    }

    fn solid_floor(y: i32) -> Grid {
        let mut set = HashSet::new();
        for x in -8..=8 {
            for z in -8..=8 {
                set.insert(BlockPos::new(x, y, z));
            }
        }
        Grid(set)
    }

    #[test]
    fn raycast_hits_block_face_straight_ahead() {
        let grid = solid_floor(0);
        let origin = Vec3::new(0.5, 3.5, 0.5);
        let hit = raycast(origin, Vec3::NEG_Y, 10.0, |p| grid.solid_at(p)).expect("hit");
        assert_eq!(hit.block, BlockPos::new(0, 0, 0));
        assert_eq!(hit.adjacent, BlockPos::new(0, 1, 0));
    }

    #[test]
    fn raycast_misses_when_nothing_ahead() {
        let grid = Grid(HashSet::new());
        let hit = raycast(Vec3::new(0.5, 3.5, 0.5), Vec3::NEG_Y, 10.0, |p| grid.solid_at(p));
        assert!(hit.is_none());
    }

    #[test]
    fn raycast_respects_max_distance() {
        let grid = solid_floor(0);
        let hit = raycast(Vec3::new(0.5, 50.5, 0.5), Vec3::NEG_Y, 10.0, |p| grid.solid_at(p));
        assert!(hit.is_none());
    }

    #[test]
    fn raycast_walks_diagonally() {
        let mut set = HashSet::new();
        set.insert(BlockPos::new(3, -1, 3));
        let grid = Grid(set);
        let hit = raycast(
            Vec3::new(0.5, 0.5, 0.5),
            Vec3::new(1.0, -0.5, 1.0),
            20.0,
            |p| grid.solid_at(p),
        )
        .expect("hit");
        assert_eq!(hit.block, BlockPos::new(3, -1, 3));
    }

    #[test]
    fn body_lands_on_floor_and_stops() {
        let grid = solid_floor(0);
        let mut body = KinematicBody::new(Vec3::new(0.5, 5.0, 0.5), 0.3, 1.8);
        body.velocity = Vec3::new(0.0, -10.0, 0.0);
        let outcome = body.sweep(1.0, &grid);
        assert!(outcome.on_ground);
        assert_eq!(body.velocity.y, 0.0);
        assert!(
            (body.position.y - 1.0).abs() < 0.01,
            "feet on top of floor, got {}",
            body.position.y
        );
    }

    #[test]
    fn body_stops_at_wall() {
        let mut blocks = HashSet::new();
        for y in 0..4 {
            blocks.insert(BlockPos::new(2, y, 0));
        }
        let grid = Grid(blocks);
        let mut body = KinematicBody::new(Vec3::new(0.5, 0.001, 0.5), 0.3, 1.8);
        body.velocity = Vec3::new(5.0, 0.0, 0.0);
        let outcome = body.sweep(1.0, &grid);
        assert!(outcome.hit_x);
        assert!(body.position.x < 2.0 - 0.3, "x={}", body.position.x);
    }

    #[test]
    fn body_jumps_under_ceiling() {
        let mut blocks = HashSet::new();
        for x in -2..=2 {
            for z in -2..=2 {
                blocks.insert(BlockPos::new(x, 3, z));
            }
        }
        let grid = Grid(blocks);
        let mut body = KinematicBody::new(Vec3::new(0.5, 0.001, 0.5), 0.3, 1.8);
        body.velocity = Vec3::new(0.0, 20.0, 0.0);
        let outcome = body.sweep(1.0, &grid);
        assert!(outcome.hit_y);
        assert!(body.position.y + 1.8 < 3.0 + 0.01);
    }

    #[test]
    fn body_free_falls_through_air() {
        let grid = Grid(HashSet::new());
        let mut body = KinematicBody::new(Vec3::new(0.5, 100.0, 0.5), 0.3, 1.8);
        body.velocity = Vec3::new(0.0, -20.0, 0.0);
        let outcome = body.sweep(0.5, &grid);
        assert!(!outcome.on_ground);
        assert!((body.position.y - 90.0).abs() < 0.5);
    }
}
