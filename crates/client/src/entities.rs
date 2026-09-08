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


// ----------------------------------------------------------------------- mobs

/// The two shapes a mob comes in. Placeholder looks until glTF assets land
/// (plan C1): everything is built from atlas tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobKind {
    /// Wanders the meadows. Only runs away.
    Passive,
    /// Comes for the player when it can.
    Hostile,
}

impl MobKind {
    pub fn health(self) -> f32 {
        match self {
            MobKind::Passive => 8.0,
            MobKind::Hostile => 12.0,
        }
    }
}

/// How many of each kind may exist at once. The spawner stops well before
/// the world turns into a theme park.
const MOB_CAPS: [(MobKind, usize); 2] = [(MobKind::Passive, 10), (MobKind::Hostile, 8)];
/// Hostiles start hunting within this distance of the player.
const AGGRO_RANGE: f32 = 14.0;
/// Distance at which a hostile swings.
const ATTACK_RANGE: f32 = 1.8;
/// Damage per swing, in half-hearts.
const ATTACK_DAMAGE: f32 = 2.0;
/// Seconds between swings.
const ATTACK_COOLDOWN: f32 = 1.1;
/// Walking speed while wandering.
const WANDER_SPEED: f32 = 1.3;
/// Running speed while hunting.
const CHASE_SPEED: f32 = 3.2;
const MOB_GRAVITY: f32 = 22.0;
/// Upward velocity that clears a one-block step.
const MOB_JUMP: f32 = 7.0;

pub struct Mob {
    pub kind: MobKind,
    health: f32,
    pub body: KinematicBody,
    /// Facing, radians; the model rotates around this.
    pub yaw: f32,
    /// Seconds until the next wander decision.
    decision_timer: f32,
    /// Horizontal wish direction of the current decision.
    wish: Vec3,
    attack_cooldown: f32,
    /// Seconds left running away after a hit.
    flee_timer: f32,
}

impl Mob {
    pub fn new(kind: MobKind, position: Vec3, rng: &mut u64) -> Self {
        let (half_width, height) = match kind {
            MobKind::Passive => (0.24, 0.6),
            MobKind::Hostile => (0.28, 0.92),
        };
        let mut mob = Self {
            kind,
            health: kind.health(),
            body: KinematicBody::new(position, half_width, height),
            yaw: 0.0,
            decision_timer: 0.0,
            wish: Vec3::ZERO,
            attack_cooldown: 0.0,
            flee_timer: 0.0,
        };
        mob.rethink(rng);
        mob
    }

    /// Pick the next short-term plan: stroll somewhere, or stand around.
    fn rethink(&mut self, rng: &mut u64) {
        *rng = rng.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(0x51);
        let angle = ((*rng >> 32) as f32 / (1u64 << 32) as f32) * std::f32::consts::TAU;
        // A third of the decisions are "just stand there".
        let move_now = (*rng & 0xff) > 0x55;
        self.wish = if move_now {
            Vec3::new(angle.sin(), 0.0, angle.cos())
        } else {
            Vec3::ZERO
        };
        self.decision_timer = 1.0 + ((*rng >> 40) as f32 / (1u64 << 24) as f32) * 3.0;
        if self.wish != Vec3::ZERO {
            self.yaw = angle;
        }
    }

    /// AABB of the whole body, for the player's attack ray.
    fn aabb(&self) -> (Vec3, Vec3) {
        let hw = self.body.half_width;
        (
            self.body.position - Vec3::new(hw, 0.0, hw),
            self.body.position + Vec3::new(hw, self.body.height, hw),
        )
    }
}

/// Every mob in the world, plus the little deterministic RNG that drives
/// their wandering.
#[derive(Default)]
pub struct Mobs {
    mobs: Vec<Mob>,
    rng: u64,
}

/// What the mobs did to the player this step.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct MobTick {
    /// Total damage the player takes this step. Attack cooldowns keep this
    /// from stacking into instadeath.
    pub damage: f32,
}

impl Mobs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.mobs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.mobs.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Mob> {
        self.mobs.iter()
    }

    pub fn clear(&mut self) {
        self.mobs.clear();
    }

    /// Whether the caps still allow one more of this kind.
    pub fn can_spawn(&self, kind: MobKind) -> bool {
        let count = self.mobs.iter().filter(|m| m.kind == kind).count();
        count < MOB_CAPS.iter().find(|(k, _)| *k == kind).map_or(0, |(_, cap)| *cap)
    }

    /// Place a mob. The caller owns the eligibility rules (ground, light,
    /// distance); this only checks the caps.
    pub fn spawn(&mut self, kind: MobKind, position: Vec3) {
        if !self.can_spawn(kind) {
            return;
        }
        let mut rng = self.rng;
        self.mobs.push(Mob::new(kind, position, &mut rng));
        self.rng = rng;
    }

    /// The nearest mob the ray touches within `max_dist`, entry distance included.
    pub fn ray_hit(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<(f32, usize)> {
        let mut best = None;
        for (index, mob) in self.mobs.iter().enumerate() {
            let (min, max) = mob.aabb();
            let Some(entry) = lympha_phys::ray_box_entry(origin, dir, min, max) else {
                continue;
            };
            let entry = entry.max(0.0);
            if entry <= max_dist && best.map_or(true, |(d, _)| entry < d) {
                best = Some((entry, index));
            }
        }
        best
    }

    /// Remove every mob farther than `max` from the player. Spawns ride the
    /// loaded window; a mob left behind by a flying player is not worth
    /// simulating. Returns how many went away.
    pub fn despawn_far(&mut self, player: Vec3, max: f32) -> usize {
        let before = self.mobs.len();
        self.mobs
            .retain(|mob| mob.body.position.distance(player) <= max);
        before - self.mobs.len()
    }

    /// Remove every mob of a kind. Dawn does this to the hostiles: they are
    /// creatures of the dark, not of attrition.
    pub fn despawn_kind(&mut self, kind: MobKind) -> usize {
        let before = self.mobs.len();
        self.mobs.retain(|mob| mob.kind != kind);
        before - self.mobs.len()
    }

    /// Hit the nearest mob on the ray: damage plus a knockback along it.
    /// Returns whether anything was hit; a mob at zero health is removed.
    pub fn strike(&mut self, origin: Vec3, dir: Vec3, max_dist: f32, damage: f32) -> bool {
        let Some((_, index)) = self.ray_hit(origin, dir, max_dist) else {
            return false;
        };
        let mob = &mut self.mobs[index];
        mob.health -= damage;
        mob.flee_timer = 3.0;
        let flat = Vec3::new(dir.x, 0.0, dir.z).normalize_or_zero();
        mob.body.velocity += flat * 6.0 + Vec3::Y * 3.0;
        if mob.health <= 0.0 {
            self.mobs.swap_remove(index);
        }
        true
    }

    /// Advance every mob: gravity, wandering, the hunt.
    ///
    /// `player_targetable` is false in creative and for the dead — hostiles
    /// then behave like oversized passive mobs.
    pub fn update(
        &mut self,
        dt: f32,
        solid: &impl SolidAt,
        player: Vec3,
        player_targetable: bool,
    ) -> MobTick {
        let mut tick = MobTick::default();
        let mut rng = self.rng;
        self.mobs.retain_mut(|mob| {
            mob.attack_cooldown = (mob.attack_cooldown - dt).max(0.0);
            mob.flee_timer = (mob.flee_timer - dt).max(0.0);
            mob.decision_timer -= dt;

            let offset = player - mob.body.position;
            let distance = offset.length();
            let hunting = mob.kind == MobKind::Hostile
                && player_targetable
                && distance < AGGRO_RANGE;

            let wish = if mob.flee_timer > 0.0 {
                // Freshly hit: straight away from the player, whatever kind.
                mob.yaw = offset.x.atan2(offset.z) + std::f32::consts::PI;
                Vec3::new(mob.yaw.sin(), 0.0, mob.yaw.cos())
            } else if hunting {
                mob.yaw = offset.x.atan2(offset.z);
                Vec3::new(mob.yaw.sin(), 0.0, mob.yaw.cos())
            } else {
                if mob.decision_timer <= 0.0 {
                    mob.rethink(&mut rng);
                }
                mob.wish
            };
            let speed = if hunting {
                CHASE_SPEED
            } else if mob.flee_timer > 0.0 {
                CHASE_SPEED * 0.8
            } else {
                WANDER_SPEED
            };
            mob.body.velocity.x = wish.x * speed;
            mob.body.velocity.z = wish.z * speed;
            mob.body.velocity.y -= MOB_GRAVITY * dt;

            let outcome = mob.body.sweep(dt, solid);
            // A step in the way while walking: hop it.
            if (outcome.hit_x || outcome.hit_z) && outcome.on_ground {
                mob.body.velocity.y = MOB_JUMP;
            }
            if hunting && distance < ATTACK_RANGE && mob.attack_cooldown <= 0.0 {
                tick.damage += ATTACK_DAMAGE;
                mob.attack_cooldown = ATTACK_COOLDOWN;
            }
            true
        });
        self.rng = rng;
        tick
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

    #[test]
    fn a_hostile_hunts_and_bites_when_close() {
        let grid = floor(40);
        let mut mobs = Mobs::new();
        mobs.spawn(MobKind::Hostile, Vec3::new(4.0, 41.0, 0.5));
        let mut damage = 0.0;
        for _ in 0..120 {
            damage += mobs.update(1.0 / 20.0, &grid, Vec3::new(0.0, 41.0, 0.0), true).damage;
            if damage > 0.0 {
                break;
            }
        }
        assert_eq!(damage, 2.0, "one swing landed");
        assert!(
            mobs.iter().next().unwrap().body.position.x < 4.0 - 1.0,
            "and the husk crossed the distance to deliver it"
        );
    }

    #[test]
    fn an_untargetable_player_is_ignored() {
        let grid = floor(40);
        let mut mobs = Mobs::new();
        mobs.spawn(MobKind::Hostile, Vec3::new(0.9, 41.0, 0.5));
        let mut damage = 0.0;
        for _ in 0..40 {
            // Creative flag: point-blank hostiles behave like scenery.
            damage += mobs.update(0.1, &grid, Vec3::new(0.0, 41.0, 0.0), false).damage;
        }
        assert_eq!(damage, 0.0);
    }

    #[test]
    fn swings_are_spaced_by_the_cooldown() {
        let grid = floor(40);
        let mut mobs = Mobs::new();
        mobs.spawn(MobKind::Hostile, Vec3::new(0.9, 41.0, 0.5));
        let first = mobs.update(0.1, &grid, Vec3::new(0.0, 41.0, 0.0), true).damage;
        assert_eq!(first, 2.0, "in range and ready");
        let mut quick = 0.0;
        for _ in 0..5 {
            quick += mobs.update(0.1, &grid, Vec3::new(0.0, 41.0, 0.0), true).damage;
        }
        assert_eq!(quick, 0.0, "half a second later: still cooling down");
        let mut later = 0.0;
        for _ in 0..15 {
            later += mobs.update(0.1, &grid, Vec3::new(0.0, 41.0, 0.0), true).damage;
        }
        assert_eq!(later, 2.0, "past the cooldown, it swings again");
    }

    #[test]
    fn a_passive_mob_never_bites() {
        let grid = floor(40);
        let mut mobs = Mobs::new();
        mobs.spawn(MobKind::Passive, Vec3::new(0.9, 41.0, 0.5));
        let mut damage = 0.0;
        for _ in 0..40 {
            damage += mobs.update(0.1, &grid, Vec3::new(0.0, 41.0, 0.0), true).damage;
        }
        assert_eq!(damage, 0.0);
    }

    #[test]
    fn strikes_hurt_knock_back_and_kill() {
        let grid = Grid(HashSet::new());
        let mut mobs = Mobs::new();
        mobs.spawn(MobKind::Passive, Vec3::new(2.0, 65.0, 0.0));
        let origin = Vec3::new(0.0, 65.3, 0.0);
        let dir = Vec3::new(1.0, 0.0, 0.0);
        // Passive health is 8: three hits of 3, with the first two surviving.
        assert!(mobs.strike(origin, dir, 4.0, 3.0), "the ray finds the mob");
        assert_eq!(mobs.len(), 1);
        // The knockback lands in the velocity; the next step integrates it.
        let shoved = mobs.iter().next().unwrap().body.velocity.x;
        assert!(shoved > 1.0, "the hit pushed the mob away, got {shoved}");
        assert!(mobs.strike(origin, dir, 4.0, 3.0));
        assert_eq!(mobs.len(), 1, "two hearts left");
        assert!(mobs.strike(origin, dir, 4.0, 3.0));
        assert!(mobs.is_empty(), "and down it goes");
        assert!(!mobs.strike(origin, dir, 4.0, 3.0), "nothing left to hit");
    }

    #[test]
    fn the_ray_only_reaches_so_far() {
        let mut mobs = Mobs::new();
        mobs.spawn(MobKind::Passive, Vec3::new(2.0, 65.0, 0.0));
        let origin = Vec3::new(0.0, 65.3, 0.0);
        let dir = Vec3::X;
        assert!(mobs.ray_hit(origin, dir, 3.0).is_some());
        assert!(mobs.ray_hit(origin, dir, 1.0).is_none(), "just out of reach");
        let sideways = Vec3::Z;
        assert!(mobs.ray_hit(origin, sideways, 50.0).is_none());
    }

    #[test]
    fn caps_hold_and_dawn_clears_the_hostiles() {
        let mut mobs = Mobs::new();
        for i in 0..10 {
            mobs.spawn(MobKind::Passive, Vec3::new(i as f32, 65.0, 0.0));
        }
        assert!(!mobs.can_spawn(MobKind::Passive), "the meadow is full");
        mobs.spawn(MobKind::Passive, Vec3::new(50.0, 65.0, 0.0));
        assert_eq!(mobs.len(), 10, "the extra spawn is refused");
        for i in 0..8 {
            mobs.spawn(MobKind::Hostile, Vec3::new(100.0 + i as f32, 65.0, 0.0));
        }
        assert!(!mobs.can_spawn(MobKind::Hostile));
        mobs.spawn(MobKind::Hostile, Vec3::new(200.0, 65.0, 0.0));
        assert_eq!(mobs.len(), 18);

        mobs.despawn_kind(MobKind::Hostile);
        assert_eq!(mobs.len(), 10, "sunlight takes the husks");
        assert!(mobs.can_spawn(MobKind::Hostile), "and the cap frees up");

        // A player who sprinted ahead leaves the tail of the crowd behind.
        let far = mobs.despawn_far(Vec3::new(0.0, 65.0, 0.0), 5.0);
        assert_eq!(far, 4, "mobs at x=6..9 are beyond the leash");
        assert_eq!(mobs.len(), 6);
    }
}
