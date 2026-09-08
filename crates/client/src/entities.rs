//! Loose item drops: the spinning mini-cubes a mined block leaves behind.
//!
//! Client-side like the inventory and the vitals — the server owns blocks,
//! the client owns what its player carries. A drop is a tiny kinematic body:
//! it falls, it slides to a stop, and once it is close enough to the player
//! it drifts in and becomes inventory items. Nothing here knows about the
//! renderer; the cube mesh is built elsewhere from the same block ids.

use glam::Vec3;
use lympha_phys::{KinematicBody, SolidAt};

/// Edge length of a drop cube, in blocks.
pub const DROP_SIZE: f32 = 0.25;
/// Centre-to-player distance at which a drop is collected.
pub const PICKUP_RADIUS: f32 = 1.3;
/// Within this distance a drop drifts towards the player instead of waiting
/// to be stepped on.
pub const MAGNET_RADIUS: f32 = 2.6;
/// A drop forgotten for this long despawns; the world is not a warehouse.
pub const LIFETIME_SECS: f32 = 300.0;
/// Seconds after spawning before the dropper's own pickup counts, so a mined
/// block does not fly straight back into the hand that mined it.
pub const SPAWN_GRACE: f32 = 0.4;
const GRAVITY: f32 = 18.0;
/// How hard the magnet pulls, in accelerations.
const MAGNET_PULL: f32 = 14.0;

pub struct ItemDrop {
    pub block: u16,
    pub count: u16,
    pub body: KinematicBody,
    pub age: f32,
    /// Visual only: where in its endless spin this cube is.
    pub spin: f32,
}

impl ItemDrop {
    pub fn new(block: u16, count: u16, position: Vec3, velocity: Vec3) -> Self {
        let mut body = KinematicBody::new(position, DROP_SIZE * 0.5, DROP_SIZE);
        body.velocity = velocity;
        Self {
            block,
            count,
            body,
            age: 0.0,
            // Scattering the spin phase by position keeps a heap of drops
            // from rotating in lockstep.
            spin: position.x * 2.3 + position.z * 1.7,
        }
    }

    /// Centre of the rendered cube. `body.position` is centred on x/z and
    /// sits at the feet, so only y needs the half-cube lift.
    pub fn center(&self) -> Vec3 {
        self.body.position + Vec3::new(0.0, DROP_SIZE * 0.5, 0.0)
    }
}

/// Every loose drop in the world.
#[derive(Default)]
pub struct DroppedItems {
    drops: Vec<ItemDrop>,
}

impl DroppedItems {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.drops.is_empty()
    }

    pub fn len(&self) -> usize {
        self.drops.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &ItemDrop> {
        self.drops.iter()
    }

    pub fn clear(&mut self) {
        self.drops.clear();
    }

    /// Toss a stack into the world at `position` with a small scatter.
    pub fn spawn(&mut self, block: u16, count: u16, position: Vec3, velocity: Vec3) {
        if block == 0 || count == 0 {
            return;
        }
        self.drops.push(ItemDrop::new(block, count, position, velocity));
    }

    /// Advance every drop one step: gravity, collision, the magnet, pickup.
    ///
    /// `wants` decides whether the player can currently take a block (the
    /// inventory being full is the caller's business); a collected stack comes
    /// back as `(block, count)` pairs. Drops older than [`LIFETIME_SECS`] just
    /// quietly stop existing.
    pub fn update(
        &mut self,
        dt: f32,
        solid: &impl SolidAt,
        player: Vec3,
        wants: impl Fn(u16) -> bool,
    ) -> Vec<(u16, u16)> {
        let mut collected = Vec::new();
        let player_mid = player + Vec3::new(0.0, 0.9, 0.0);
        self.drops.retain_mut(|drop| {
            drop.age += dt;
            if drop.age >= LIFETIME_SECS {
                return false;
            }
            let offset = player_mid - drop.center();
            let distance = offset.length();
            let want_this = drop.age >= SPAWN_GRACE && wants(drop.block);
            if want_this && distance < PICKUP_RADIUS {
                collected.push((drop.block, drop.count));
                return false;
            }
            let grounded = drop.body.velocity.y == 0.0;
            if distance < MAGNET_RADIUS && want_this {
                let pull = offset / distance.max(1e-4) * MAGNET_PULL;
                drop.body.velocity = drop.body.velocity * (1.0 - 4.0 * dt).max(0.0) + pull * dt;
            } else {
                // World physics: fall, and rub against the ground until still.
                drop.body.velocity.y -= GRAVITY * dt;
                let drag = if grounded { 6.0 } else { 0.2 };
                drop.body.velocity.x *= (1.0 - drag * dt).max(0.0);
                drop.body.velocity.z *= (1.0 - drag * dt).max(0.0);
            }
            drop.body.sweep(dt, solid);
            if drop.body.velocity.y == 0.0 {
                drop.spin += dt * 1.6;
            } else {
                drop.spin += dt * 3.0;
            }
            true
        });
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    struct Grid(HashSet<(i32, i32, i32)>);

    impl SolidAt for Grid {
        fn solid_at(&self, pos: lympha_world::BlockPos) -> bool {
            self.0.contains(&(pos.x, pos.y, pos.z))
        }
    }

    fn floor(y: i32) -> Grid {
        let mut set = HashSet::new();
        for x in -8..=8 {
            for z in -8..=8 {
                set.insert((x, y, z));
            }
        }
        Grid(set)
    }

    #[test]
    fn a_drop_falls_and_rests_on_the_ground() {
        let grid = floor(40);
        let mut drops = DroppedItems::new();
        drops.spawn(1, 1, Vec3::new(0.5, 45.0, 0.5), Vec3::new(2.0, 0.0, 0.0));
        // Long enough to fall the four blocks to the floor and then rub to a
        // stop against it.
        for _ in 0..180 {
            drops.update(1.0 / 60.0, &grid, Vec3::new(100.0, 0.0, 100.0), |_| false);
        }
        let drop = drops.iter().next().expect("the drop still exists");
        assert!(
            (drop.body.position.y - 41.0).abs() < 0.1,
            "resting on top of the floor blocks, got {}",
            drop.body.position.y
        );
        assert!(
            drop.body.velocity.x.abs() < 0.05,
            "ground friction stopped the slide"
        );
    }

    #[test]
    fn drops_are_collected_when_the_player_comes_close() {
        let grid = Grid(HashSet::new());
        let mut drops = DroppedItems::new();
        drops.spawn(3, 1, Vec3::new(0.5, 66.0, 0.5), Vec3::ZERO);
        // The player stands right on the drop, but the drop is brand new.
        let collected =
            drops.update(0.05, &grid, Vec3::new(0.5, 65.7, 0.5), |_| true);
        assert!(collected.is_empty(), "spawn grace protects the dropper");

        let mut drops = DroppedItems::new();
        drops.spawn(3, 1, Vec3::new(0.5, 66.0, 0.5), Vec3::ZERO);
        let mut collected = Vec::new();
        for _ in 0..20 {
            collected = drops.update(0.25, &grid, Vec3::new(0.5, 65.7, 0.5), |_| true);
            if !collected.is_empty() {
                break;
            }
        }
        assert_eq!(collected, vec![(3, 1)], "the stack came back to the caller");
        assert!(drops.is_empty());
    }

    #[test]
    fn the_magnet_pulls_drops_in_from_the_edge_of_reach() {
        // A floor to land on, or the drop just falls away from everyone.
        let grid = floor(40);
        let mut drops = DroppedItems::new();
        // Feet on the floor, just outside pickup reach of a player standing
        // next to it.
        drops.spawn(1, 1, Vec3::new(2.4, 41.0, 0.5), Vec3::ZERO);
        let mut collected = Vec::new();
        for _ in 0..120 {
            collected = drops.update(1.0 / 20.0, &grid, Vec3::new(0.0, 41.0, 0.0), |_| true);
            if !collected.is_empty() {
                break;
            }
        }
        assert!(
            !collected.is_empty() || drops.is_empty(),
            "the drop drifted in and was picked up"
        );
    }

    #[test]
    fn a_player_who_cannot_take_leaves_the_drop_alone() {
        let grid = Grid(HashSet::new());
        let mut drops = DroppedItems::new();
        drops.spawn(1, 1, Vec3::new(0.5, 66.0, 0.5), Vec3::ZERO);
        for _ in 0..10 {
            let collected =
                drops.update(0.25, &grid, Vec3::new(0.5, 65.7, 0.5), |_| false);
            assert!(collected.is_empty());
        }
        assert_eq!(drops.len(), 1, "the drop waits where it landed");
    }

    #[test]
    fn forgotten_drops_despawn() {
        let grid = Grid(HashSet::new());
        let mut drops = DroppedItems::new();
        drops.spawn(1, 1, Vec3::new(0.5, 66.0, 0.5), Vec3::ZERO);
        drops.update(LIFETIME_SECS + 1.0, &grid, Vec3::new(50.0, 0.0, 50.0), |_| false);
        assert!(drops.is_empty(), "nothing lasts forever");
    }

    #[test]
    fn zero_blocks_and_air_never_spawn() {
        let mut drops = DroppedItems::new();
        drops.spawn(0, 5, Vec3::ZERO, Vec3::ZERO);
        drops.spawn(1, 0, Vec3::ZERO, Vec3::ZERO);
        assert!(drops.is_empty());
    }
}
