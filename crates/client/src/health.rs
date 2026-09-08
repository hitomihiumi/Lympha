//! Survival vitals: hit points, fall damage, drowning and slow regeneration.
//!
//! Client-side like the inventory: the server owns the blocks, the client owns
//! the body. The health value rides along in [`crate`]'s `PlayerMoved` report,
//! so a world resumes with the health it was left at.

/// Full health, in half-hearts: the HUD draws ten hearts.
pub const MAX_HEALTH: f32 = 20.0;
/// A landing shorter than this hurts nothing, in blocks.
pub const SAFE_FALL_BLOCKS: f32 = 3.0;
/// Health lost per block beyond the safe fall distance.
pub const FALL_DAMAGE_PER_BLOCK: f32 = 1.0;
/// Seconds the head can stay underwater before drowning begins.
pub const AIR_SECONDS: f32 = 10.0;
/// Health lost per second once the air has run out.
pub const DROWN_DAMAGE_PER_SECOND: f32 = 2.0;
/// Rest after a hit before health starts coming back.
pub const REGEN_DELAY: f32 = 8.0;
/// Health regained per second once regeneration starts.
pub const REGEN_PER_SECOND: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vitals {
    health: f32,
    /// Seconds of air left; starts at [`AIR_SECONDS`].
    air: f32,
    /// Highest point of the current airborne run, for landing damage.
    fall_peak: f32,
    time_since_damage: f32,
    dead: bool,
}

impl Vitals {
    /// Vitals starting at `health` (clamped to the valid range; 0 is dead).
    pub fn new(health: f32) -> Self {
        let health = health.clamp(0.0, MAX_HEALTH);
        Self {
            health,
            air: AIR_SECONDS,
            fall_peak: 0.0,
            time_since_damage: REGEN_DELAY,
            dead: health <= 0.0,
        }
    }

    pub fn full() -> Self {
        Self::new(MAX_HEALTH)
    }

    pub fn health(&self) -> f32 {
        self.health
    }

    /// Air left as 0..1, for the HUD bubbles.
    pub fn air_fraction(&self) -> f32 {
        self.air / AIR_SECONDS
    }

    pub fn is_dead(&self) -> bool {
        self.dead
    }

    /// Per-frame body observation: where the feet are and whether they are
    /// supported. Landing damage counts the drop from the highest point of
    /// the airborne run; water at the body catches the fall instead.
    pub fn observe(&mut self, feet_y: f32, on_ground: bool, in_water: bool) {
        if self.dead {
            return;
        }
        if on_ground {
            let fell = self.fall_peak - feet_y;
            self.fall_peak = feet_y;
            if !in_water && fell > SAFE_FALL_BLOCKS {
                self.damage((fell - SAFE_FALL_BLOCKS) * FALL_DAMAGE_PER_BLOCK);
            }
        } else {
            self.fall_peak = self.fall_peak.max(feet_y);
        }
    }

    /// Per-frame vitals: the air clock and regeneration.
    ///
    /// `head_underwater` drains the air and, once it is empty, drowns the
    /// player. Surfacing refills the air at once — lungs are not a bucket.
    pub fn tick(&mut self, dt: f32, head_underwater: bool) {
        if self.dead {
            return;
        }
        self.time_since_damage += dt;
        if head_underwater {
            self.air = (self.air - dt).max(0.0);
            if self.air <= 0.0 {
                self.damage(DROWN_DAMAGE_PER_SECOND * dt);
            }
        } else {
            self.air = AIR_SECONDS;
        }
        if self.time_since_damage >= REGEN_DELAY && self.health > 0.0 {
            self.health = (self.health + REGEN_PER_SECOND * dt).min(MAX_HEALTH);
        }
    }

    /// Take a hit. Anything after the hit that killed is ignored: dead stays
    /// dead until the player respawns.
    pub fn damage(&mut self, amount: f32) {
        if self.dead || amount <= 0.0 {
            return;
        }
        self.time_since_damage = 0.0;
        self.health -= amount;
        if self.health <= 0.0 {
            self.health = 0.0;
            self.dead = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_drop_hurts_nothing_and_a_tall_one_hurts_per_block() {
        let mut vitals = Vitals::full();
        // An airborne run that peaks three blocks above the landing spot.
        vitals.observe(64.0, false, false);
        vitals.observe(65.0, false, false);
        vitals.observe(62.0, true, false);
        assert_eq!(vitals.health(), MAX_HEALTH, "under the safe distance");

        vitals.observe(70.0, false, false);
        vitals.observe(65.0, true, false);
        assert_eq!(
            vitals.health(),
            MAX_HEALTH - 2.0,
            "five blocks down: two past the safe distance"
        );
    }

    #[test]
    fn standing_still_never_accumulates_fall_damage() {
        let mut vitals = Vitals::full();
        for y in [90.0, 89.5, 89.0, 88.6, 88.0] {
            vitals.observe(y, true, false);
        }
        assert_eq!(vitals.health(), MAX_HEALTH, "walking downhill is not falling");
    }

    #[test]
    fn water_catches_the_fall() {
        let mut vitals = Vitals::full();
        vitals.observe(80.0, false, false);
        vitals.observe(44.0, true, true);
        assert_eq!(vitals.health(), MAX_HEALTH, "the pool breaks the fall");
    }

    #[test]
    fn drowning_drains_the_air_then_the_health() {
        let mut vitals = Vitals::full();
        for _ in 0..9 {
            vitals.tick(1.0, true);
        }
        assert_eq!(vitals.health(), MAX_HEALTH, "air lasts ten seconds");
        // One tick to empty the air (the first drowning hit), then six more
        // seconds underwater.
        for _ in 0..7 {
            vitals.tick(1.0, true);
        }
        assert!(
            (vitals.health() - (MAX_HEALTH - 14.0)).abs() < 1e-4,
            "drowning costs two per second, got {}",
            vitals.health()
        );
        vitals.tick(0.1, false);
        assert_eq!(vitals.air_fraction(), 1.0, "surfacing refills the lungs");
    }

    #[test]
    fn regeneration_starts_after_the_delay_and_refills_slowly() {
        let mut vitals = Vitals::full();
        vitals.damage(5.0);
        for _ in 0..7 {
            vitals.tick(1.0, false);
        }
        assert_eq!(vitals.health(), MAX_HEALTH - 5.0, "still resting");
        for _ in 0..4 {
            vitals.tick(1.0, false);
        }
        assert_eq!(vitals.health(), MAX_HEALTH - 3.0, "half a heart per second");
    }

    #[test]
    fn a_killing_blow_stays_dead() {
        let mut vitals = Vitals::full();
        vitals.damage(MAX_HEALTH + 5.0);
        assert!(vitals.is_dead());
        assert_eq!(vitals.health(), 0.0);
        vitals.damage(3.0);
        vitals.tick(100.0, false);
        assert!(vitals.is_dead(), "dead does not heal or take more");
        assert_eq!(vitals.health(), 0.0);
    }

    #[test]
    fn health_clamps_when_loaded() {
        assert_eq!(Vitals::new(30.0).health(), MAX_HEALTH);
        assert!(Vitals::new(-1.0).is_dead());
        assert_eq!(Vitals::new(-1.0).health(), 0.0);
    }
}
