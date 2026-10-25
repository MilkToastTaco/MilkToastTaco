//! Hotbar selection (`item_hotbar.rs`).
//!
//! The 5-slot "active items" bar each couch player owns. Slots hold
//! inventory `item_id`s (see `data/items.xml` weights); whether a slotted
//! item *does* anything comes from
//! [`UsableItemDefs`](super::item_defs::UsableItemDefs) (`data/usable_items.xml`).
//! Pure: no Bevy, no inventory borrow — the Bevy bridge (`game/src/`) reads
//! the sack for display counts and enforces carry rules.
//!
//! ```rust,ignore
//! // Ignored: rustdoc cannot link mtt_game's Bevy staticlibs.
//! use mtt_game::gameplay::item_system::item_hotbar::Hotbar;
//! let mut bar = Hotbar::with_starter(60);
//! assert_eq!(bar.selected_item(), Some(60));
//! bar.select(3);
//! assert_eq!(bar.selected(), 3);
//! assert_eq!(bar.selected_item(), None);
//! ```

/// How many active slots each player sees (keys `1`–`5`).
pub const HOTBAR_SLOTS: usize = 5;

/// One player's active-item bar: fixed slots + a selected index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotbar {
    slots: [Option<i32>; HOTBAR_SLOTS],
    selected: usize,
}

impl Default for Hotbar {
    fn default() -> Self {
        Self::empty()
    }
}

impl Hotbar {
    /// Empty bar, slot 1 selected.
    pub fn empty() -> Self {
        Hotbar {
            slots: [None; HOTBAR_SLOTS],
            selected: 0,
        }
    }

    /// Demo-friendly starter: `gun_item_id` pre-slotted in slot 1 when
    /// positive, everything else empty. The Bevy seeder calls this with the
    /// machine-gun id so the gun is visible (and aimable) on frame one.
    pub fn with_starter(gun_item_id: i32) -> Self {
        let mut bar = Self::empty();
        if gun_item_id > 0 {
            bar.slots[0] = Some(gun_item_id);
        }
        bar
    }

    /// Currently highlighted slot index (`0..HOTBAR_SLOTS`).
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Item id in the highlighted slot, if any.
    pub fn selected_item(&self) -> Option<i32> {
        self.slots.get(self.selected).copied().flatten()
    }

    /// Item id in `slot`, if any. None for out-of-range slots.
    pub fn slot(&self, slot: usize) -> Option<i32> {
        self.slots.get(slot).copied().flatten()
    }

    /// Highlight `slot`. Returns false (and keeps the old highlight) when
    /// out of range.
    pub fn select(&mut self, slot: usize) -> bool {
        if slot >= HOTBAR_SLOTS {
            return false;
        }
        self.selected = slot;
        true
    }

    /// Highlight the next slot, wrapping around.
    pub fn cycle_next(&mut self) {
        self.selected = (self.selected + 1) % HOTBAR_SLOTS;
    }

    /// Highlight the previous slot, wrapping around.
    pub fn cycle_prev(&mut self) {
        self.selected = (self.selected + HOTBAR_SLOTS - 1) % HOTBAR_SLOTS;
    }

    /// Put `item_id` into `slot`. Positive ids only; out-of-range slots and
    /// non-positive ids are refused (never a panic).
    pub fn assign(&mut self, slot: usize, item_id: i32) -> bool {
        if slot >= HOTBAR_SLOTS || item_id <= 0 {
            return false;
        }
        self.slots[slot] = Some(item_id);
        true
    }

    /// Empty one slot. False when out of range.
    pub fn clear(&mut self, slot: usize) -> bool {
        if slot >= HOTBAR_SLOTS {
            return false;
        }
        self.slots[slot] = None;
        true
    }

    /// True when `item_id` sits in any slot.
    pub fn contains(&self, item_id: i32) -> bool {
        self.slots.iter().any(|s| *s == Some(item_id))
    }

    /// First slot holding `item_id`, if any.
    pub fn slot_of(&self, item_id: i32) -> Option<usize> {
        self.slots.iter().position(|s| *s == Some(item_id))
    }
}

#[cfg(test)]
mod item_hotbar_tests {
    use super::*;

    #[test]
    fn starter_preslots_the_gun() {
        let bar = Hotbar::with_starter(60);
        assert_eq!(bar.selected(), 0);
        assert_eq!(bar.selected_item(), Some(60));
        assert_eq!(bar.slot(1), None);
    }

    #[test]
    fn starter_with_bad_id_stays_empty() {
        let bar = Hotbar::with_starter(0);
        assert_eq!(bar.selected_item(), None);
    }

    #[test]
    fn select_rejects_out_of_range() {
        let mut bar = Hotbar::with_starter(60);
        assert!(!bar.select(HOTBAR_SLOTS));
        assert_eq!(bar.selected(), 0);
        assert!(bar.select(4));
        assert_eq!(bar.selected(), 4);
        assert_eq!(bar.selected_item(), None);
    }

    #[test]
    fn cycling_wraps_both_ways() {
        let mut bar = Hotbar::empty();
        bar.cycle_prev();
        assert_eq!(bar.selected(), HOTBAR_SLOTS - 1);
        bar.cycle_next();
        assert_eq!(bar.selected(), 0);
    }

    #[test]
    fn assign_and_clear_roundtrip() {
        let mut bar = Hotbar::empty();
        assert!(!bar.assign(HOTBAR_SLOTS, 60));
        assert!(!bar.assign(0, 0));
        assert!(!bar.assign(0, -3));
        assert!(bar.assign(2, 60));
        assert_eq!(bar.slot(2), Some(60));
        assert!(bar.contains(60));
        assert_eq!(bar.slot_of(60), Some(2));
        assert!(bar.clear(2));
        assert_eq!(bar.slot(2), None);
        assert!(!bar.clear(HOTBAR_SLOTS));
    }
}
