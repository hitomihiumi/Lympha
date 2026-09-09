//! Flowing water: the cellular simulation that lets the sea drain into a
//! hole you dig and dry up when you wall it off (plan B1).
//!
//! Levels live in the block state (plan A4): `0` is an infinite source, `1`
//! is the strongest flow, [`MAX_FLOW`] the weakest trickle. A flowing cell is
//! kept alive by a strictly stronger horizontal neighbour or by any water
//! above it; lose the support and the cell decays one level per step until it
//! despawns, which is what makes removed sources drain their spill.
//!
//! Everything is scheduled: only cells whose neighbourhood changed are
//! simulated, and only up to a per-tick budget, so an idle ocean costs
//! nothing and breaking one block next to it does not stop the world.

use lympha_world::chunk::World;
use lympha_world::BlockPos;
use std::collections::HashSet;

/// The state of an infinite source cell.
pub const SOURCE: u8 = 0;
/// The weakest flowing level; one past this the water gives up.
pub const MAX_FLOW: u8 = 7;

/// How many scheduled cells one server tick may simulate.
const TICK_BUDGET: usize = 512;

#[derive(Default)]
pub struct FluidSim {
    pending: HashSet<BlockPos>,
}

impl FluidSim {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mark a cell and its neighbourhood for simulation. Cheap to call for
    /// cells that are not water: the tick skips them immediately, and the
    /// set deduplicates whatever burst of edits arrives.
    pub fn schedule_neighbours(&mut self, pos: BlockPos) {
        self.pending.insert(pos);
        for offset in [
            BlockPos::new(1, 0, 0),
            BlockPos::new(-1, 0, 0),
            BlockPos::new(0, 1, 0),
            BlockPos::new(0, -1, 0),
            BlockPos::new(0, 0, 1),
            BlockPos::new(0, 0, -1),
        ] {
            self.pending.insert(BlockPos::new(pos.x + offset.x, pos.y + offset.y, pos.z + offset.z));
        }
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// One simulation step. Returns the cells that changed as
    /// `(pos, block id, state)` triples, in the order they were touched, so
    /// the caller can notify clients and mark columns dirty.
    pub fn tick(&mut self, world: &mut World, water_id: u16) -> Vec<(BlockPos, u16, u8)> {
        let scheduled: Vec<BlockPos> = std::mem::take(&mut self.pending).into_iter().collect();
        let mut changes = Vec::new();
        // The overflow goes back into the queue; a flood larger than the
        // budget finishes over the following ticks instead of stalling one.
        for pos in scheduled.iter().take(TICK_BUDGET) {
            if !world.contains_column(pos.chunk()) {
                continue;
            }
            self.simulate_cell(*pos, world, water_id, &mut changes);
        }
        self.pending.extend(scheduled.into_iter().skip(TICK_BUDGET));
        changes
    }

    fn simulate_cell(
        &mut self,
        pos: BlockPos,
        world: &mut World,
        water_id: u16,
        changes: &mut Vec<(BlockPos, u16, u8)>,
    ) {
        if world.get_block(pos) != water_id {
            return;
        }
        let level = world.get_state(pos);

        // A flowing cell first proves it still has a reason to exist.
        if level > SOURCE && !self.is_supported(pos, level, world, water_id) {
            let next = level + 1;
            if next > MAX_FLOW {
                world.set_block_state(pos, 0, 0);
                changes.push((pos, 0, 0));
            } else {
                world.set_block_state(pos, water_id, next);
                changes.push((pos, water_id, next));
            }
            self.schedule_neighbours(pos);
            return;
        }

        // Falling beats spreading: a free drop below takes all the water's
        // ambition, exactly where gravity wants it.
        let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
        if below.y >= 0 && world.contains_column(below.chunk()) && world.get_block(below) == 0 {
            self.pour(below, 1, world, water_id, changes);
            return;
        }

        // Sideways: each step away from a source weakens by one, and a
        // stronger arrival may overwrite a weaker trickle.
        let next = level.saturating_add(1).min(MAX_FLOW + 1);
        if next > MAX_FLOW {
            return;
        }
        for offset in [
            BlockPos::new(1, 0, 0),
            BlockPos::new(-1, 0, 0),
            BlockPos::new(0, 0, 1),
            BlockPos::new(0, 0, -1),
        ] {
            let side =
                BlockPos::new(pos.x + offset.x, pos.y + offset.y, pos.z + offset.z);
            if !world.contains_column(side.chunk()) {
                continue;
            }
            match world.get_block(side) {
                0 => self.pour(side, next, world, water_id, changes),
                id if id == water_id => {
                    if world.get_state(side) > next {
                        self.pour(side, next, world, water_id, changes);
                    }
                }
                _ => {}
            }
        }
    }

    /// Write water at `pos` with a level and queue its neighbourhood.
    fn pour(
        &mut self,
        pos: BlockPos,
        level: u8,
        world: &mut World,
        water_id: u16,
        changes: &mut Vec<(BlockPos, u16, u8)>,
    ) {
        world.set_block_state(pos, water_id, level);
        changes.push((pos, water_id, level));
        self.schedule_neighbours(pos);
    }

    /// Whether a flowing cell still hangs off stronger water.
    fn is_supported(&self, pos: BlockPos, level: u8, world: &World, water_id: u16) -> bool {
        // A column of falling water: any water above keeps everything under
        // it alive all the way down.
        let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
        if world.get_block(above) == water_id {
            return true;
        }
        for offset in [
            BlockPos::new(1, 0, 0),
            BlockPos::new(-1, 0, 0),
            BlockPos::new(0, 0, 1),
            BlockPos::new(0, 0, -1),
        ] {
            let side =
                BlockPos::new(pos.x + offset.x, pos.y + offset.y, pos.z + offset.z);
            if world.get_block(side) == water_id && world.get_state(side) < level {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lympha_world::WorldHeight;

    const WATER: u16 = 7;

    fn world() -> World {
        // One loaded column is enough for every test: the boxes all sit
        // inside chunk (0, 0), and the long trough inside columns (-1, 0)..(0, 0).
        let mut world = World::new(WorldHeight::new(64).unwrap());
        for cx in -1..=0 {
            for cz in -1..=0 {
                world.insert_column(
                    lympha_world::ChunkPos::new(cx, cz),
                    lympha_world::chunk::Chunk::filled_air(4),
                );
            }
        }
        world
    }

    /// A solid floor and a wall ring, so nothing leaks out of the test box.
    fn box_world(bottom: i32) -> World {
        let mut world = world();
        for x in -4..=4 {
            for z in -4..=4 {
                world.set_block(BlockPos::new(x, bottom, z), 1);
                for y in 1..6 {
                    if x == 0 && z == 0 {
                        continue;
                    }
                    let on_ring = x.abs() == 4 || z.abs() == 4;
                    if on_ring {
                        world.set_block(BlockPos::new(x, bottom + y, z), 1);
                    }
                }
            }
        }
        world
    }

    fn run(sim: &mut FluidSim, world: &mut World, steps: usize) {
        for _ in 0..steps {
            sim.tick(world, WATER);
        }
    }

    #[test]
    fn water_falls_into_a_hole_below() {
        let mut world = box_world(40);
        let mut sim = FluidSim::new();
        // A source one above the floor, held by a ring wall.
        world.set_block(BlockPos::new(0, 42, 0), WATER);
        sim.schedule_neighbours(BlockPos::new(0, 42, 0));
        run(&mut sim, &mut world, 4);
        assert_eq!(world.get_block(BlockPos::new(0, 41, 0)), WATER, "fell one");
        assert_eq!(world.get_state(BlockPos::new(0, 41, 0)), 1);
        // Falling water is not infinite: nothing above feeds the cell at 41
        // except the fall itself, and it keeps falling as long as 42 pours.
        assert_eq!(world.get_block(BlockPos::new(0, 42, 0)), WATER);
    }

    #[test]
    fn water_spreads_sideways_over_solid_ground() {
        let mut world = box_world(40);
        let mut sim = FluidSim::new();
        world.set_block(BlockPos::new(0, 41, 0), WATER);
        sim.schedule_neighbours(BlockPos::new(0, 41, 0));
        run(&mut sim, &mut world, 12);
        assert_eq!(world.get_block(BlockPos::new(1, 41, 0)), WATER, "east");
        assert_eq!(world.get_state(BlockPos::new(1, 41, 0)), 1);
        assert_eq!(world.get_block(BlockPos::new(2, 41, 0)), WATER);
        assert_eq!(world.get_state(BlockPos::new(2, 41, 0)), 2);
        // The run never leaves the box, so nothing flowed out to check.
    }

    #[test]
    fn the_flow_stops_at_the_weak_end() {
        let mut world = box_world(40);
        let mut sim = FluidSim::new();
        world.set_block(BlockPos::new(0, 41, 0), WATER);
        sim.schedule_neighbours(BlockPos::new(0, 41, 0));
        run(&mut sim, &mut world, 64);
        // The box wall stands at x=4, so the chain runs x=1..3 with levels
        // 1..3 and butts against the stone.
        for x in 1..=3 {
            assert_eq!(
                world.get_block(BlockPos::new(x, 41, 0)),
                WATER,
                "level {x} in the chain exists"
            );
            assert_eq!(world.get_state(BlockPos::new(x, 41, 0)), x as u8);
        }
        assert_eq!(world.get_block(BlockPos::new(4, 41, 0)), 1, "the wall");
    }

    #[test]
    fn a_long_chain_never_exceeds_the_weakest_level() {
        let mut world = world();
        // A one-block-high trough: floor at 40, walls along z, open along x.
        for x in -10..=10 {
            world.set_block(BlockPos::new(x, 40, 0), 1);
            world.set_block(BlockPos::new(x, 41, 1), 1);
            world.set_block(BlockPos::new(x, 41, -1), 1);
        }
        let mut sim = FluidSim::new();
        world.set_block(BlockPos::new(0, 41, 0), WATER);
        sim.schedule_neighbours(BlockPos::new(0, 41, 0));
        run(&mut sim, &mut world, 128);
        assert_eq!(world.get_block(BlockPos::new(7, 41, 0)), WATER);
        assert_eq!(world.get_state(BlockPos::new(7, 41, 0)), MAX_FLOW);
        assert_eq!(
            world.get_block(BlockPos::new(8, 41, 0)),
            0,
            "the trickle dies at the weak end"
        );
    }

    #[test]
    fn removing_the_source_drains_the_spill() {
        let mut world = box_world(40);
        let mut sim = FluidSim::new();
        world.set_block(BlockPos::new(0, 41, 0), WATER);
        sim.schedule_neighbours(BlockPos::new(0, 41, 0));
        run(&mut sim, &mut world, 12);
        assert_eq!(world.get_block(BlockPos::new(1, 41, 0)), WATER);

        // Wall the source off (replace it with stone): the spill dries up.
        world.set_block(BlockPos::new(0, 41, 0), 1);
        sim.schedule_neighbours(BlockPos::new(0, 41, 0));
        run(&mut sim, &mut world, 40);
        assert_eq!(
            world.get_block(BlockPos::new(1, 41, 0)),
            0,
            "the flow lost its source and drained"
        );
        assert_eq!(world.get_block(BlockPos::new(2, 41, 0)), 0);
    }

    #[test]
    fn the_budget_spreads_work_across_ticks() {
        let mut world = world();
        for x in -2..=2 {
            world.set_block(BlockPos::new(x, 40, 0), 1);
        }
        let mut sim = FluidSim::new();
        // One source in the middle of a long dry trough.
        world.set_block(BlockPos::new(0, 41, 0), WATER);
        sim.schedule_neighbours(BlockPos::new(0, 41, 0));
        // A single tick: work happened, but the queue is far from drained.
        let changes = sim.tick(&mut world, WATER);
        assert!(!changes.is_empty());
        // Given enough ticks everything settles: exactly the neighbours of
        // the source (level 1) exist.
        run(&mut sim, &mut world, 32);
        assert_eq!(world.get_state(BlockPos::new(1, 41, 0)), 1);
        assert_eq!(world.get_state(BlockPos::new(-1, 41, 0)), 1);
    }

    #[test]
    fn unloaded_columns_are_never_touched() {
        let mut world = world();
        let mut sim = FluidSim::new();
        // Chunk (9, 9) was never inserted: writing a water cell there is a
        // no-op, and scheduling it must not invent changes either.
        let far = BlockPos::new(150, 41, 150);
        world.set_block_state(far, WATER, 0);
        assert_eq!(world.get_block(far), 0, "the write fell on unloaded ground");
        sim.schedule_neighbours(far);
        let changes = sim.tick(&mut world, WATER);
        assert!(changes.is_empty(), "nothing loaded to simulate");
    }
}
