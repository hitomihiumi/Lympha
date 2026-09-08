//! The player inventory model.
//!
//! Kept entirely on the client: the server knows nothing about items yet, while
//! block placement is still validated by it. The mode is creative — stacks are
//! not spent; the hook for changing that is [`Inventory::consume_selected`].

use lympha_world::block::BlockRegistry;

/// Hotbar slots, one per digit key.
pub const HOTBAR_SLOTS: usize = 9;
/// Backpack columns; matches the hotbar so both grids share a width.
pub const BACKPACK_COLUMNS: usize = 9;
/// Backpack rows.
pub const BACKPACK_ROWS: usize = 3;
/// Total backpack slots.
pub const BACKPACK_SLOTS: usize = BACKPACK_COLUMNS * BACKPACK_ROWS;
/// Maximum stack size.
pub const STACK_MAX: u16 = 64;

/// Blocks placed in the hotbar on first launch.
const DEFAULT_HOTBAR: [&str; HOTBAR_SLOTS] = [
    "stone",
    "cobblestone",
    "dirt",
    "sand",
    "planks",
    "glass",
    "stairs_wood",
    "torch",
    "glowstone",
];

/// A stack of items in one cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemStack {
    /// Block id in the registry.
    pub block: u16,
    /// How many items are in the stack.
    pub count: u16,
}

impl ItemStack {
    pub fn new(block: u16, count: u16) -> Self {
        Self {
            block,
            count: count.min(STACK_MAX),
        }
    }

    /// A full stack, which is what the block palette hands out.
    pub fn full(block: u16) -> Self {
        Self::new(block, STACK_MAX)
    }
}

/// A cell address. One type addresses both grids, so dragging between the
/// hotbar and the backpack needs no special case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlotRef {
    Hotbar(usize),
    Backpack(usize),
}

/// What is being dragged this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragPayload {
    /// An existing stack from the inventory; dropping swaps the two cells.
    Slot(SlotRef),
    /// A new block from the palette; dropping places a full stack.
    Block(u16),
}

/// The player inventory: hotbar plus backpack.
#[derive(Debug, Clone)]
pub struct Inventory {
    hotbar: [Option<ItemStack>; HOTBAR_SLOTS],
    backpack: [Option<ItemStack>; BACKPACK_SLOTS],
    selected: usize,
}

impl Inventory {
    /// Starting kit: known blocks from [`DEFAULT_HOTBAR`], empty backpack.
    ///
    /// A name missing from the registry is skipped silently, so a mod can remove
    /// a block without breaking the client.
    pub fn with_defaults(registry: &BlockRegistry) -> Self {
        let mut hotbar = [None; HOTBAR_SLOTS];
        for (slot, name) in DEFAULT_HOTBAR.iter().enumerate() {
            if let Some(id) = registry.by_name(name) {
                hotbar[slot] = Some(ItemStack::full(id.0));
            }
        }
        Self {
            hotbar,
            backpack: [None; BACKPACK_SLOTS],
            selected: 0,
        }
    }

    /// Index of the selected hotbar cell.
    pub fn selected_slot(&self) -> usize {
        self.selected
    }

    /// Block in the selected cell; `0` means empty, nothing to place.
    pub fn selected_block(&self) -> u16 {
        self.hotbar[self.selected].map_or(0, |stack| stack.block)
    }

    /// Select a hotbar cell directly (digit keys).
    pub fn select(&mut self, slot: usize) {
        if slot < HOTBAR_SLOTS {
            self.selected = slot;
        }
    }

    /// Move the selection around the ring (mouse wheel).
    pub fn cycle(&mut self, delta: i32) {
        let count = HOTBAR_SLOTS as i32;
        let next = (self.selected as i32 + delta).rem_euclid(count);
        self.selected = next as usize;
    }

    /// Hotbar contents, for drawing.
    pub fn hotbar(&self) -> &[Option<ItemStack>; HOTBAR_SLOTS] {
        &self.hotbar
    }

    /// Backpack contents, for drawing.
    pub fn backpack(&self) -> &[Option<ItemStack>; BACKPACK_SLOTS] {
        &self.backpack
    }

    pub fn get(&self, slot: SlotRef) -> Option<ItemStack> {
        match slot {
            SlotRef::Hotbar(index) => self.hotbar.get(index).copied().flatten(),
            SlotRef::Backpack(index) => self.backpack.get(index).copied().flatten(),
        }
    }

    pub fn set(&mut self, slot: SlotRef, stack: Option<ItemStack>) {
        match slot {
            SlotRef::Hotbar(index) => {
                if let Some(cell) = self.hotbar.get_mut(index) {
                    *cell = stack;
                }
            }
            SlotRef::Backpack(index) => {
                if let Some(cell) = self.backpack.get_mut(index) {
                    *cell = stack;
                }
            }
        }
    }

    /// Swap the contents of two cells.
    pub fn swap(&mut self, from: SlotRef, to: SlotRef) {
        if from == to {
            return;
        }
        let a = self.get(from);
        let b = self.get(to);
        self.set(from, b);
        self.set(to, a);
    }

    /// Apply a drag: from the inventory it swaps, from the palette it creates.
    pub fn apply_drag(&mut self, payload: DragPayload, target: SlotRef) {
        match payload {
            DragPayload::Slot(from) => self.swap(from, target),
            DragPayload::Block(block) => self.set(target, Some(ItemStack::full(block))),
        }
    }

    /// Empty a cell, for dropping an item outside the grids.
    pub fn clear(&mut self, slot: SlotRef) {
        self.set(slot, None);
    }

    /// Whether at least one more of `block` would fit somewhere.
    ///
    /// The item-drop magnets ask this before pulling a drop in: a full
    /// inventory leaves the cube lying on the ground instead of yo-yoing it.
    pub fn has_room(&self, block: u16) -> bool {
        if block == 0 {
            return false;
        }
        self.hotbar.iter().chain(self.backpack.iter()).any(|slot| {
            match slot {
                None => true,
                Some(stack) => stack.block == block && stack.count < STACK_MAX,
            }
        })
    }

    /// Put items in, filling part-full stacks of the same block first.
    ///
    /// Returns what did not fit, so a caller in survival can tell the player the
    /// inventory is full rather than quietly destroying what they mined.
    pub fn add(&mut self, block: u16, count: u16) -> u16 {
        if block == 0 || count == 0 {
            return 0;
        }
        let mut left = count;
        // Topping up an existing stack first is what keeps the hotbar from
        // filling with single items of something the player already has.
        for slot in self.hotbar.iter_mut().chain(self.backpack.iter_mut()) {
            if left == 0 {
                return 0;
            }
            if let Some(stack) = slot {
                if stack.block == block && stack.count < STACK_MAX {
                    let room = STACK_MAX - stack.count;
                    let moved = room.min(left);
                    stack.count += moved;
                    left -= moved;
                }
            }
        }
        for slot in self.hotbar.iter_mut().chain(self.backpack.iter_mut()) {
            if left == 0 {
                return 0;
            }
            if slot.is_none() {
                let moved = STACK_MAX.min(left);
                *slot = Some(ItemStack::new(block, moved));
                left -= moved;
            }
        }
        left
    }

    /// Whether the selected cell holds anything.
    pub fn selected_count(&self) -> u16 {
        self.hotbar[self.selected].map_or(0, |stack| stack.count)
    }

    /// Spend one item from the selected cell.
    ///
    /// Never called in creative mode. This is the survival-mode hook: call it once
    /// the server has confirmed the placement.
    pub fn consume_selected(&mut self) {
        let Some(stack) = self.hotbar[self.selected] else {
            return;
        };
        self.hotbar[self.selected] = match stack.count.saturating_sub(1) {
            0 => None,
            count => Some(ItemStack { count, ..stack }),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inventory() -> Inventory {
        Inventory::with_defaults(&BlockRegistry::builtin())
    }

    #[test]
    fn defaults_fill_the_hotbar_from_the_registry() {
        let registry = BlockRegistry::builtin();
        let inventory = inventory();
        assert_eq!(
            inventory.selected_block(),
            registry.by_name("stone").unwrap().0
        );
        assert!(inventory.hotbar().iter().all(Option::is_some));
        assert!(inventory.backpack().iter().all(Option::is_none));
    }

    #[test]
    fn cycle_wraps_in_both_directions() {
        let mut inventory = inventory();
        inventory.cycle(-1);
        assert_eq!(inventory.selected_slot(), HOTBAR_SLOTS - 1);
        inventory.cycle(1);
        assert_eq!(inventory.selected_slot(), 0);
        inventory.select(HOTBAR_SLOTS + 5);
        assert_eq!(
            inventory.selected_slot(),
            0,
            "out of range select is ignored"
        );
    }

    #[test]
    fn dragging_a_slot_swaps_and_dragging_a_block_creates() {
        let mut inventory = inventory();
        let first = inventory.get(SlotRef::Hotbar(0));
        inventory.apply_drag(DragPayload::Slot(SlotRef::Hotbar(0)), SlotRef::Backpack(4));
        assert_eq!(inventory.get(SlotRef::Backpack(4)), first);
        assert!(inventory.get(SlotRef::Hotbar(0)).is_none());

        inventory.apply_drag(DragPayload::Block(7), SlotRef::Hotbar(0));
        assert_eq!(
            inventory.get(SlotRef::Hotbar(0)),
            Some(ItemStack::full(7)),
            "palette drop fills a full stack"
        );
    }

    #[test]
    fn adding_items_tops_up_stacks_before_opening_new_ones() {
        let mut inventory = inventory();
        for slot in 0..HOTBAR_SLOTS {
            inventory.set(SlotRef::Hotbar(slot), None);
        }
        inventory.set(SlotRef::Hotbar(3), Some(ItemStack::new(9, STACK_MAX - 10)));
        assert_eq!(inventory.add(9, 4), 0, "it all fits");
        assert_eq!(
            inventory.get(SlotRef::Hotbar(3)).unwrap().count,
            STACK_MAX - 6,
            "the part-full stack grew instead of a new one opening"
        );
        assert_eq!(inventory.add(9, 20), 0);
        assert_eq!(
            inventory.get(SlotRef::Hotbar(3)).unwrap().count,
            STACK_MAX,
            "the first stack filled up"
        );
        assert_eq!(inventory.get(SlotRef::Hotbar(0)).unwrap().count, 14);
    }

    #[test]
    fn has_room_tracks_partial_stacks_and_air() {
        let mut inventory = inventory();
        assert!(inventory.has_room(1), "an empty inventory takes anything");
        for slot in 0..HOTBAR_SLOTS {
            inventory.set(SlotRef::Hotbar(slot), Some(ItemStack::new(1, STACK_MAX)));
        }
        for slot in 0..BACKPACK_SLOTS {
            inventory.set(SlotRef::Backpack(slot), Some(ItemStack::new(1, STACK_MAX)));
        }
        assert!(!inventory.has_room(2), "full of something else");
        assert!(!inventory.has_room(1), "even matching stacks are full");
        inventory.set(SlotRef::Backpack(4), Some(ItemStack::new(2, STACK_MAX - 3)));
        assert!(inventory.has_room(2), "a part-full stack of the block has room");
        assert!(!inventory.has_room(0), "air is not an item");
    }

    #[test]
    fn a_full_inventory_reports_what_did_not_fit() {
        let mut inventory = inventory();
        for slot in 0..HOTBAR_SLOTS {
            inventory.set(SlotRef::Hotbar(slot), Some(ItemStack::new(1, STACK_MAX)));
        }
        for slot in 0..BACKPACK_SLOTS {
            inventory.set(SlotRef::Backpack(slot), Some(ItemStack::new(1, STACK_MAX)));
        }
        assert_eq!(inventory.add(2, 5), 5, "nowhere for a different block to go");
        assert_eq!(inventory.add(1, 5), 5, "and the matching stacks are full");
    }

    #[test]
    fn consuming_empties_the_slot_at_zero() {
        let mut inventory = inventory();
        inventory.set(SlotRef::Hotbar(0), Some(ItemStack::new(1, 2)));
        inventory.consume_selected();
        assert_eq!(inventory.selected_block(), 1);
        inventory.consume_selected();
        assert_eq!(inventory.selected_block(), 0, "slot empties out");
    }
}
