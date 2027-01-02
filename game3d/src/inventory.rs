//! Game3D's player inventory, item catalog and item menus.

use std::collections::{BTreeMap, HashSet};
use std::f32::consts::{PI, TAU};
use std::path::{Component, Path, PathBuf};

use bevy::ecs::system::SystemParam;
use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};
use serde_json::Value;

use crate::fire_tools::{
    ExtinguisherEquipment, EQUIP_EXTINGUISHER_ACTION, FIRE_EXTINGUISHER_ITEM_ID,
    UNEQUIP_EXTINGUISHER_ACTION,
};
use crate::gamepad_input::{self, button_just_pressed};
use crate::map_device::{
    MapDeviceState, ADJUST_MAP_SETTINGS_ACTION, EQUIP_MAP_DEVICE_ACTION, GPS_MAP_DEVICE_ITEM_ID,
    UNEQUIP_MAP_DEVICE_ACTION,
};
use crate::ownership::{ReceiptViewer, PAPER_RECEIPT_ITEM_ID, VIEW_RECEIPT_ACTION};
use crate::radio::WalkieTalkieState;
use crate::shop::ShopMenu;
use crate::storage::StorageContainerInventory;
use crate::tool_placement::{
    PlacedToolAdjustment, PlacedToolProp, ToolPlacementState, PLACED_TOOL_PICKUP_RANGE,
};
use crate::wires::{WireModeState, EQUIP_WIRE_REMOVER_ACTION, UNEQUIP_WIRE_REMOVER_ACTION};

const DEFAULT_CARRY_WEIGHT_KG: f64 = 50.0;
const ACTIVE_SLOT_COUNT: usize = 5;
const PICK_UP_PLACED_TOOL_ACTION: &str = "mtt_pick_up_placed_tool";
const ADJUST_PLACED_TOOL_ACTION: &str = "mtt_adjust_placed_tool";
const ACTIVATE_TOTAL_STATION_ACTION: &str = "mtt_activate_total_station";
const TOTAL_STATION_ITEM_ID: i32 = 9003;
pub(crate) const GENERIC_DRONE_ITEM_ID: i32 = 9013;
const ACTIVATE_DRONE_ACTION: &str = "mtt_fly_drone";
pub(crate) const DEFAULT_HOLD_BREAK_FORCE_NEWTONS: f32 = 2_000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ItemDefinition {
    pub id: i32,
    pub name: String,
    pub weight_kg: f64,
    pub category: String,
    pub radial_controls: Vec<String>,
    pub placement_model: Option<String>,
    pub placement_adjustable_node: Option<String>,
    pub placement_max_tilt_degrees: Option<f32>,
    pub placement_rotating_node: Option<String>,
    pub placement_height_default_meters: Option<f32>,
    pub placement_height_min_meters: Option<f32>,
    pub placement_height_max_meters: Option<f32>,
    pub placement_height_step_meters: Option<f32>,
    pub placement_height_action_label: Option<String>,
    pub openable_node: Option<String>,
    pub openable_rotation_axis: Option<String>,
    pub openable_min_angle_degrees: Option<f32>,
    pub openable_max_angle_degrees: Option<f32>,
    pub openable_drag_degrees_per_pixel: Option<f32>,
    pub placement_autolevel: bool,
    pub placement_allow_movement: bool,
    pub placement_repeat: bool,
    pub storage_capacity_kg: Option<f64>,
    pub liquid_capacity_liters: Option<f32>,
    pub fuel_bowser: Option<FuelBowserDefinition>,
    pub battery_capacity_ah: Option<f32>,
    pub solar_output_ah_per_game_hour: Option<f32>,
    pub holdable: bool,
    pub hold_mass_kg: f32,
    pub hold_break_force_n: f32,
    pub hold_collider_box: Option<HoldColliderBox>,
}

/// Model nodes and fueling settings shared by placeable and generated bowsers.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct FuelBowserDefinition {
    pub nozzle_node: String,
    pub nozzle_end_node: String,
    pub nozzle_hose_in_node: String,
    pub hose_start_node: String,
    pub nozzle_mass_kg: f32,
    pub hose_length_meters: f32,
    pub fuel_type: String,
    pub flow_rate_liters_per_minute: f32,
    pub price_per_liter: f64,
}

/// Box collision proxy for a model-backed holdable item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoldColliderBox {
    pub size_m: Vec3,
    pub offset_m: Vec3,
}

/// One item-defined action shown for the selected active item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemRadialOption {
    pub id: String,
    pub label: String,
}

/// Emitted when a player chooses an item-defined radial option.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct ItemRadialActionSelected {
    pub player: Entity,
    pub item_id: i32,
    pub active_slot: usize,
    pub action_id: String,
}

#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlacedToolPickupSelected {
    pub player: Entity,
    pub item_id: i32,
    pub target_entity: Entity,
}

#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlacedToolAdjustmentSelected {
    pub player: Entity,
    pub item_id: i32,
    pub target_entity: Entity,
}

#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlacedToolActivationSelected {
    pub player: Entity,
    pub item_id: i32,
    pub target_entity: Entity,
}

#[derive(Resource, Clone, Debug, Default)]
pub struct ItemCatalog {
    entries: Vec<ItemDefinition>,
    radial_options: BTreeMap<i32, Vec<ItemRadialOption>>,
}

impl ItemCatalog {
    pub fn get(&self, item_id: i32) -> Option<&ItemDefinition> {
        self.entries.iter().find(|item| item.id == item_id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ItemDefinition> {
        self.entries.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn radial_options(&self, item_id: i32) -> &[ItemRadialOption] {
        self.radial_options
            .get(&item_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveItemStack {
    pub item_id: i32,
    pub quantity: u32,
}

/// Game3D's own inventory data model; active-slot items count toward capacity.
#[derive(Component, Clone, Debug)]
pub struct PlayerInventory {
    stored: BTreeMap<i32, u32>,
    active: [Option<ActiveItemStack>; ACTIVE_SLOT_COUNT],
    placed: BTreeMap<i32, u32>,
    max_weight_kg: f64,
}

/// Temporary nearby stock used until item pickups and storage props are world entities.
#[derive(Resource, Clone, Debug, Default)]
pub(crate) struct NearbyInventory {
    items: BTreeMap<i32, u32>,
}

impl NearbyInventory {
    fn add(&mut self, item_id: i32, quantity: u32) -> bool {
        let Some(new_quantity) = self
            .items
            .get(&item_id)
            .copied()
            .unwrap_or_default()
            .checked_add(quantity)
        else {
            return false;
        };
        if quantity == 0 {
            return false;
        }
        self.items.insert(item_id, new_quantity);
        true
    }

    fn remove_one(&mut self, item_id: i32) -> bool {
        let Some(quantity) = self.items.get_mut(&item_id) else {
            return false;
        };
        *quantity -= 1;
        if *quantity == 0 {
            self.items.remove(&item_id);
        }
        true
    }

    fn save_state(&self) -> Value {
        let mut items = serde_json::Map::new();
        for (item_id, quantity) in &self.items {
            items.insert(item_id.to_string(), Value::from(*quantity));
        }
        Value::Object(items)
    }

    fn load_state(&mut self, catalog: &ItemCatalog, state: &Value) {
        let mut restored = BTreeMap::new();
        let Some(items) = state.as_object() else {
            crate::logging::warning("inventory", "save contains an invalid nearby inventory");
            *self = Self::default();
            return;
        };
        for (raw_id, raw_quantity) in items {
            let parsed = raw_id.parse::<i32>().ok().zip(
                raw_quantity
                    .as_u64()
                    .and_then(|quantity| u32::try_from(quantity).ok()),
            );
            let Some((item_id, quantity)) = parsed.filter(|(_, quantity)| *quantity > 0) else {
                crate::logging::warning(
                    "inventory",
                    &format!("save contains invalid nearby item '{raw_id}', skipping"),
                );
                continue;
            };
            if catalog.get(item_id).is_none() {
                crate::logging::warning(
                    "inventory",
                    &format!("save contains unavailable nearby item {item_id}, skipping"),
                );
                continue;
            }
            restored.insert(item_id, quantity);
        }
        self.items = restored;
    }
}

impl Default for PlayerInventory {
    fn default() -> Self {
        Self {
            stored: BTreeMap::new(),
            active: std::array::from_fn(|_| None),
            placed: BTreeMap::new(),
            max_weight_kg: DEFAULT_CARRY_WEIGHT_KG,
        }
    }
}

impl PlayerInventory {
    pub fn total_weight_kg(&self, catalog: &ItemCatalog) -> f64 {
        let stored_weight = self
            .stored
            .iter()
            .filter_map(|(id, quantity)| {
                catalog
                    .get(*id)
                    .map(|item| item.weight_kg * f64::from(*quantity))
            })
            .sum::<f64>();
        let active_weight = self
            .active
            .iter()
            .flatten()
            .filter_map(|stack| {
                catalog
                    .get(stack.item_id)
                    .map(|item| item.weight_kg * f64::from(stack.quantity))
            })
            .sum::<f64>();
        stored_weight + active_weight
    }

    pub fn can_add(&self, catalog: &ItemCatalog, item_id: i32, quantity: u32) -> bool {
        let Some(item) = catalog.get(item_id) else {
            return false;
        };
        quantity > 0
            && self.total_weight_kg(catalog) + item.weight_kg * f64::from(quantity)
                <= self.max_weight_kg + 1e-9
            && self
                .stored
                .get(&item_id)
                .copied()
                .unwrap_or_default()
                .checked_add(quantity)
                .is_some()
    }

    pub fn add(
        &mut self,
        catalog: &ItemCatalog,
        item_id: i32,
        quantity: u32,
    ) -> Result<(), String> {
        if catalog.get(item_id).is_none() {
            return Err(format!("item {item_id} is not in the catalog"));
        }
        if quantity == 0 {
            return Err("quantity must be greater than zero".to_string());
        }
        if !self.can_add(catalog, item_id, quantity) {
            return Err("item would exceed the carry-weight limit".to_string());
        }
        *self.stored.entry(item_id).or_default() += quantity;
        Ok(())
    }

    pub fn move_to_active(&mut self, item_id: i32, slot: usize) -> bool {
        let Some(target) = self.active.get(slot) else {
            return false;
        };
        if target
            .as_ref()
            .is_some_and(|stack| stack.item_id != item_id || stack.quantity == u32::MAX)
        {
            return false;
        }
        let Some(stored_quantity) = self.stored.get_mut(&item_id) else {
            return false;
        };
        if *stored_quantity == 0 {
            return false;
        }
        *stored_quantity -= 1;
        if *stored_quantity == 0 {
            self.stored.remove(&item_id);
        }
        match &mut self.active[slot] {
            Some(stack) => stack.quantity += 1,
            active_slot @ None => {
                *active_slot = Some(ActiveItemStack {
                    item_id,
                    quantity: 1,
                });
            }
        }
        true
    }

    pub fn move_to_storage(&mut self, slot: usize) -> bool {
        let Some(Some(stack)) = self.active.get(slot) else {
            return false;
        };
        let item_id = stack.item_id;
        let Some(new_quantity) = self
            .stored
            .get(&item_id)
            .copied()
            .unwrap_or_default()
            .checked_add(1)
        else {
            return false;
        };
        *self.stored.entry(item_id).or_default() = new_quantity;
        let active = self.active[slot].as_mut().expect("active slot was checked");
        active.quantity -= 1;
        if active.quantity == 0 {
            self.active[slot] = None;
        }
        true
    }

    pub fn drop_from_storage(&mut self, item_id: i32) -> bool {
        let Some(quantity) = self.stored.get_mut(&item_id) else {
            return false;
        };
        *quantity -= 1;
        if *quantity == 0 {
            self.stored.remove(&item_id);
        }
        true
    }

    pub fn drop_from_active(&mut self, slot: usize) -> bool {
        let Some(Some(stack)) = self.active.get_mut(slot) else {
            return false;
        };
        stack.quantity -= 1;
        if stack.quantity == 0 {
            self.active[slot] = None;
        }
        true
    }

    pub(crate) fn place_from_active(&mut self, slot: usize, item_id: i32) -> Result<(), String> {
        let is_available = self
            .active
            .get(slot)
            .and_then(Option::as_ref)
            .filter(|stack| stack.item_id == item_id && stack.quantity > 0)
            .is_some();
        if !is_available {
            return Err("The item is no longer in that active slot.".to_string());
        }
        let placed_quantity = self
            .placed
            .get(&item_id)
            .copied()
            .unwrap_or_default()
            .checked_add(1)
            .ok_or_else(|| "Too many copies of this item are already placed.".to_string())?;
        if !self.drop_from_active(slot) {
            return Err("Could not remove the item from its active slot.".to_string());
        }
        self.placed.insert(item_id, placed_quantity);
        Ok(())
    }

    pub(crate) fn pick_up_placed(
        &mut self,
        catalog: &ItemCatalog,
        item_id: i32,
    ) -> Result<(), String> {
        let quantity = self
            .placed
            .get(&item_id)
            .copied()
            .filter(|quantity| *quantity > 0)
            .ok_or_else(|| "That item is not currently placed.".to_string())?;
        self.add(catalog, item_id, 1)?;
        if quantity == 1 {
            self.placed.remove(&item_id);
        } else {
            self.placed.insert(item_id, quantity - 1);
        }
        Ok(())
    }

    pub(crate) fn placed_items(&self) -> impl Iterator<Item = (i32, u32)> + '_ {
        self.placed
            .iter()
            .map(|(item_id, quantity)| (*item_id, *quantity))
    }

    pub fn item_type_count(&self) -> usize {
        self.stored
            .keys()
            .copied()
            .chain(self.active.iter().flatten().map(|stack| stack.item_id))
            .chain(self.placed.keys().copied())
            .collect::<HashSet<_>>()
            .len()
    }

    pub fn general_items(&self) -> impl Iterator<Item = (i32, u32)> + '_ {
        self.stored
            .iter()
            .map(|(item_id, quantity)| (*item_id, *quantity))
    }

    pub fn active_slots(&self) -> &[Option<ActiveItemStack>; ACTIVE_SLOT_COUNT] {
        &self.active
    }

    pub fn max_weight_kg(&self) -> f64 {
        self.max_weight_kg
    }

    pub(crate) fn save_state(&self) -> Value {
        let mut stored = serde_json::Map::new();
        for (item_id, quantity) in &self.stored {
            stored.insert(item_id.to_string(), Value::from(*quantity));
        }
        let active = self
            .active
            .iter()
            .map(|stack| {
                stack.as_ref().map_or(Value::Null, |stack| {
                    serde_json::json!({
                        "item_id": stack.item_id,
                        "quantity": stack.quantity,
                    })
                })
            })
            .collect::<Vec<_>>();
        let mut placed = serde_json::Map::new();
        for (item_id, quantity) in &self.placed {
            placed.insert(item_id.to_string(), Value::from(*quantity));
        }
        serde_json::json!({ "stored": stored, "active": active, "placed": placed })
    }

    pub(crate) fn load_state(
        &mut self,
        catalog: &ItemCatalog,
        state: &Value,
    ) -> Result<(), String> {
        let stored = state
            .get("stored")
            .and_then(Value::as_object)
            .ok_or_else(|| "inventory state has no stored-items map".to_string())?;
        let mut restored = Self::default();
        for (raw_id, raw_quantity) in stored {
            let parsed = raw_id.parse::<i32>().ok().zip(
                raw_quantity
                    .as_u64()
                    .and_then(|quantity| u32::try_from(quantity).ok()),
            );
            let Some((item_id, quantity)) = parsed.filter(|(_, quantity)| *quantity > 0) else {
                crate::logging::warning(
                    "inventory",
                    &format!("save contains invalid stored item '{raw_id}', skipping"),
                );
                continue;
            };
            if catalog.get(item_id).is_none() || !restored.can_add(catalog, item_id, quantity) {
                crate::logging::warning(
                    "inventory",
                    &format!("save contains unavailable or overweight item {item_id}, skipping"),
                );
                continue;
            }
            restored.stored.insert(item_id, quantity);
        }

        if let Some(active) = state.get("active").and_then(Value::as_array) {
            for (slot, raw_stack) in active.iter().take(ACTIVE_SLOT_COUNT).enumerate() {
                if raw_stack.is_null() {
                    continue;
                }
                let parsed = raw_stack
                    .get("item_id")
                    .and_then(Value::as_i64)
                    .and_then(|item_id| i32::try_from(item_id).ok())
                    .zip(
                        raw_stack
                            .get("quantity")
                            .and_then(Value::as_u64)
                            .and_then(|quantity| u32::try_from(quantity).ok()),
                    );
                let Some((item_id, quantity)) = parsed.filter(|(_, quantity)| *quantity > 0) else {
                    crate::logging::warning(
                        "inventory",
                        &format!("save contains invalid active item in slot {slot}, skipping"),
                    );
                    continue;
                };
                let Some(item) = catalog.get(item_id) else {
                    crate::logging::warning(
                        "inventory",
                        &format!("save contains unavailable active item {item_id}, skipping"),
                    );
                    continue;
                };
                let new_weight =
                    restored.total_weight_kg(catalog) + item.weight_kg * f64::from(quantity);
                if new_weight > restored.max_weight_kg + 1e-9 {
                    crate::logging::warning(
                        "inventory",
                        &format!("active item {item_id} exceeds the carry-weight limit, skipping"),
                    );
                    continue;
                }
                restored.active[slot] = Some(ActiveItemStack { item_id, quantity });
            }
        }
        if let Some(placed_state) = state.get("placed") {
            let Some(placed) = placed_state.as_object() else {
                crate::logging::warning("inventory", "save contains an invalid placed items map");
                *self = restored;
                return Ok(());
            };
            for (raw_id, raw_quantity) in placed {
                let parsed = raw_id.parse::<i32>().ok().zip(
                    raw_quantity
                        .as_u64()
                        .and_then(|quantity| u32::try_from(quantity).ok()),
                );
                let Some((item_id, quantity)) = parsed.filter(|(_, quantity)| *quantity > 0) else {
                    crate::logging::warning(
                        "inventory",
                        &format!(
                            "save contains invalid currently-placed item '{raw_id}', skipping"
                        ),
                    );
                    continue;
                };
                let Some(item) = catalog.get(item_id) else {
                    crate::logging::warning(
                        "inventory",
                        &format!(
                            "save contains unavailable currently-placed item {item_id}, skipping"
                        ),
                    );
                    continue;
                };
                let Some(new_quantity) = restored
                    .stored
                    .get(&item_id)
                    .copied()
                    .unwrap_or_default()
                    .checked_add(quantity)
                else {
                    crate::logging::warning(
                        "inventory",
                        &format!("currently-placed item {item_id} quantity overflowed, skipping"),
                    );
                    continue;
                };
                restored.stored.insert(item_id, new_quantity);
                if restored.total_weight_kg(catalog) > restored.max_weight_kg + 1e-9 {
                    crate::logging::warning(
                        "inventory",
                        &format!(
                            "returned currently-placed item {} exceeds the carry-weight limit",
                            item.name
                        ),
                    );
                }
            }
        }
        *self = restored;
        Ok(())
    }
}

#[derive(Resource, Default)]
pub(crate) struct InventoryMenu {
    pub(crate) open: bool,
    search: String,
    pub(crate) status: Option<String>,
}

#[derive(Resource, Default)]
pub(crate) struct RadialMenu {
    pub(crate) open: bool,
    selected_slot: usize,
    controller_selection: Option<RadialSegment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InventoryAction {
    PickUp(i32),
    PickUpToActive(i32, usize),
    TransferFromNearby(i32),
    TransferFromNearbyToActive(i32, usize),
    TransferToNearbyStorage(i32),
    TransferActiveToNearby(usize),
    TransferFromContainer(Entity, i32),
    TransferFromContainerToActive(Entity, i32, usize),
    TransferToContainer(Entity, i32),
    TransferActiveToContainer(Entity, usize),
    MoveToActive(i32, usize),
    MoveToStorage(usize),
    MoveActiveToActive(usize, usize),
    DropFromStorage(i32),
    DropFromActive(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InventoryDragSource {
    PlayerStored(i32),
    PlayerActive(usize),
    NearbyCatalog(i32),
    NearbyStored(i32),
    ContainerStored(Entity, i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InventoryDropTarget {
    PlayerStorage,
    PlayerActive(usize),
    Nearby,
    Container(Entity),
}

struct NearbyStorageDisplay {
    entity: Entity,
    name: String,
    distance_meters: f32,
    current_weight_kg: f64,
    capacity_kg: f64,
    items: Vec<(ItemDefinition, u32)>,
}

fn inventory_drop_action(
    source: InventoryDragSource,
    target: InventoryDropTarget,
) -> Option<InventoryAction> {
    match (source, target) {
        (InventoryDragSource::NearbyCatalog(item_id), InventoryDropTarget::PlayerStorage) => {
            Some(InventoryAction::PickUp(item_id))
        }
        (InventoryDragSource::NearbyStored(item_id), InventoryDropTarget::PlayerStorage) => {
            Some(InventoryAction::TransferFromNearby(item_id))
        }
        (
            InventoryDragSource::ContainerStored(container, item_id),
            InventoryDropTarget::PlayerStorage,
        ) => Some(InventoryAction::TransferFromContainer(container, item_id)),
        (InventoryDragSource::PlayerActive(slot), InventoryDropTarget::PlayerStorage) => {
            Some(InventoryAction::MoveToStorage(slot))
        }
        (InventoryDragSource::PlayerStored(item_id), InventoryDropTarget::PlayerActive(slot)) => {
            Some(InventoryAction::MoveToActive(item_id, slot))
        }
        (InventoryDragSource::NearbyCatalog(item_id), InventoryDropTarget::PlayerActive(slot)) => {
            Some(InventoryAction::PickUpToActive(item_id, slot))
        }
        (InventoryDragSource::NearbyStored(item_id), InventoryDropTarget::PlayerActive(slot)) => {
            Some(InventoryAction::TransferFromNearbyToActive(item_id, slot))
        }
        (
            InventoryDragSource::ContainerStored(container, item_id),
            InventoryDropTarget::PlayerActive(slot),
        ) => Some(InventoryAction::TransferFromContainerToActive(
            container, item_id, slot,
        )),
        (InventoryDragSource::PlayerActive(source), InventoryDropTarget::PlayerActive(target))
            if source != target =>
        {
            Some(InventoryAction::MoveActiveToActive(source, target))
        }
        (InventoryDragSource::PlayerStored(item_id), InventoryDropTarget::Nearby) => {
            Some(InventoryAction::TransferToNearbyStorage(item_id))
        }
        (InventoryDragSource::PlayerActive(slot), InventoryDropTarget::Nearby) => {
            Some(InventoryAction::TransferActiveToNearby(slot))
        }
        (InventoryDragSource::PlayerStored(item_id), InventoryDropTarget::Container(container)) => {
            Some(InventoryAction::TransferToContainer(container, item_id))
        }
        (InventoryDragSource::PlayerActive(slot), InventoryDropTarget::Container(container)) => {
            Some(InventoryAction::TransferActiveToContainer(container, slot))
        }
        _ => None,
    }
}

fn paint_inventory_drop_target(
    ui: &egui::Ui,
    response: &egui::Response,
    target: InventoryDropTarget,
) {
    let can_drop = response
        .dnd_hover_payload::<InventoryDragSource>()
        .is_some_and(|source| inventory_drop_action(*source, target).is_some());
    if can_drop {
        ui.painter().rect_stroke(
            response.rect,
            4.0,
            egui::Stroke::new(2.0, egui::Color32::LIGHT_BLUE),
            egui::StrokeKind::Inside,
        );
    }
}

fn pick_up_to_active(
    inventory: &mut PlayerInventory,
    catalog: &ItemCatalog,
    item_id: i32,
    slot: usize,
) -> Result<(), String> {
    inventory.add(catalog, item_id, 1)?;
    if !inventory.move_to_active(item_id, slot) {
        if !inventory.drop_from_storage(item_id) {
            return Err(
                "Could not undo the pickup after the active-slot transfer failed.".to_string(),
            );
        }
        return Err("That slot is occupied or the item is unavailable.".to_string());
    }
    Ok(())
}

fn transfer_from_nearby(
    inventory: &mut PlayerInventory,
    nearby: &mut NearbyInventory,
    catalog: &ItemCatalog,
    item_id: i32,
) -> Result<(), String> {
    if !nearby.items.contains_key(&item_id) {
        return Err("That nearby item is unavailable.".to_string());
    }
    inventory.add(catalog, item_id, 1)?;
    if !nearby.remove_one(item_id) {
        inventory.drop_from_storage(item_id);
        return Err("That nearby item is unavailable.".to_string());
    }
    Ok(())
}

fn transfer_from_nearby_to_active(
    inventory: &mut PlayerInventory,
    nearby: &mut NearbyInventory,
    catalog: &ItemCatalog,
    item_id: i32,
    slot: usize,
) -> Result<(), String> {
    if !nearby.items.contains_key(&item_id) {
        return Err("That nearby item is unavailable.".to_string());
    }
    inventory.add(catalog, item_id, 1)?;
    if !inventory.move_to_active(item_id, slot) {
        if !inventory.drop_from_storage(item_id) {
            return Err(
                "Could not undo the pickup after the active-slot transfer failed.".to_string(),
            );
        }
        return Err("That slot is occupied or the item is unavailable.".to_string());
    }
    if !nearby.remove_one(item_id) {
        if !inventory.move_to_storage(slot) || !inventory.drop_from_storage(item_id) {
            return Err("Could not undo the active-slot transfer.".to_string());
        }
        return Err("That nearby item is unavailable.".to_string());
    }
    Ok(())
}

fn transfer_player_storage_to_nearby(
    inventory: &mut PlayerInventory,
    nearby: &mut NearbyInventory,
    item_id: i32,
) -> Result<(), String> {
    if !inventory.stored.contains_key(&item_id) {
        return Err("That player item is unavailable.".to_string());
    }
    if !nearby.add(item_id, 1) {
        return Err("Nearby stash quantity limit reached.".to_string());
    }
    if !inventory.drop_from_storage(item_id) {
        nearby.remove_one(item_id);
        return Err("That player item is unavailable.".to_string());
    }
    Ok(())
}

fn move_active_to_active(
    inventory: &mut PlayerInventory,
    source_slot: usize,
    target_slot: usize,
) -> Result<(), String> {
    if source_slot == target_slot {
        return Ok(());
    }
    let Some(source) = inventory
        .active_slots()
        .get(source_slot)
        .and_then(Option::as_ref)
    else {
        return Err("That active slot is empty.".to_string());
    };
    let item_id = source.item_id;
    match inventory.active_slots().get(target_slot) {
        None => return Err("That active slot is unavailable.".to_string()),
        Some(Some(target)) if target.item_id != item_id => {
            return Err("That active slot already holds a different item.".to_string());
        }
        Some(Some(target)) if target.quantity == u32::MAX => {
            return Err("That active slot is full.".to_string());
        }
        _ => {}
    }
    if !inventory.drop_from_active(source_slot) {
        return Err("That active slot is empty.".to_string());
    }
    match &mut inventory.active[target_slot] {
        Some(target) => target.quantity += 1,
        target @ None => {
            *target = Some(ActiveItemStack {
                item_id,
                quantity: 1,
            });
        }
    }
    Ok(())
}

fn transfer_active_to_nearby(
    inventory: &mut PlayerInventory,
    nearby: &mut NearbyInventory,
    slot: usize,
) -> Result<(), String> {
    let Some(item_id) = inventory
        .active_slots()
        .get(slot)
        .and_then(Option::as_ref)
        .map(|stack| stack.item_id)
    else {
        return Err("That active slot is empty.".to_string());
    };
    if !nearby.add(item_id, 1) {
        return Err("Nearby stash quantity limit reached.".to_string());
    }
    if !inventory.drop_from_active(slot) {
        nearby.remove_one(item_id);
        return Err("That active slot is empty.".to_string());
    }
    Ok(())
}

fn transfer_from_container(
    inventory: &mut PlayerInventory,
    container: &mut StorageContainerInventory,
    catalog: &ItemCatalog,
    item_id: i32,
) -> Result<(), String> {
    if !container.items().any(|(stored_id, _)| stored_id == item_id) {
        return Err("That container item is unavailable.".to_string());
    }
    inventory.add(catalog, item_id, 1)?;
    if !container.remove_one(item_id) {
        if !inventory.drop_from_storage(item_id) {
            return Err("Could not undo the container transfer.".to_string());
        }
        return Err("That container item is unavailable.".to_string());
    }
    Ok(())
}

fn transfer_from_container_to_active(
    inventory: &mut PlayerInventory,
    container: &mut StorageContainerInventory,
    catalog: &ItemCatalog,
    item_id: i32,
    slot: usize,
) -> Result<(), String> {
    if !container.items().any(|(stored_id, _)| stored_id == item_id) {
        return Err("That container item is unavailable.".to_string());
    }
    inventory.add(catalog, item_id, 1)?;
    if !inventory.move_to_active(item_id, slot) {
        if !inventory.drop_from_storage(item_id) {
            return Err("Could not undo the active-slot transfer.".to_string());
        }
        return Err("That slot is occupied or the item is unavailable.".to_string());
    }
    if !container.remove_one(item_id) {
        if !inventory.move_to_storage(slot) || !inventory.drop_from_storage(item_id) {
            return Err("Could not undo the active-slot transfer.".to_string());
        }
        return Err("That container item is unavailable.".to_string());
    }
    Ok(())
}

fn transfer_player_storage_to_container(
    inventory: &mut PlayerInventory,
    container: &mut StorageContainerInventory,
    catalog: &ItemCatalog,
    item_id: i32,
) -> Result<(), String> {
    if !inventory.stored.contains_key(&item_id) {
        return Err("That player item is unavailable.".to_string());
    }
    container.add_one(catalog, item_id)?;
    if !inventory.drop_from_storage(item_id) {
        if !container.remove_one(item_id) {
            return Err("Could not undo the container transfer.".to_string());
        }
        return Err("That player item is unavailable.".to_string());
    }
    Ok(())
}

fn transfer_active_to_container(
    inventory: &mut PlayerInventory,
    container: &mut StorageContainerInventory,
    catalog: &ItemCatalog,
    slot: usize,
) -> Result<(), String> {
    let item_id = inventory
        .active_slots()
        .get(slot)
        .and_then(Option::as_ref)
        .map(|stack| stack.item_id)
        .ok_or_else(|| "That active slot is empty.".to_string())?;
    container.add_one(catalog, item_id)?;
    if !inventory.drop_from_active(slot) {
        if !container.remove_one(item_id) {
            return Err("Could not undo the container transfer.".to_string());
        }
        return Err("That active slot is empty.".to_string());
    }
    Ok(())
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InventoryPlugin;

impl Plugin for InventoryPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<InventoryMenu>()
            .init_resource::<RadialMenu>()
            .init_resource::<NearbyInventory>()
            .init_resource::<ShopMenu>()
            .init_resource::<ToolPlacementState>()
            .init_resource::<PlacedToolAdjustment>()
            .add_message::<ItemRadialActionSelected>()
            .add_message::<PlacedToolPickupSelected>()
            .add_message::<PlacedToolAdjustmentSelected>()
            .add_message::<PlacedToolActivationSelected>()
            .add_systems(Startup, load_item_catalog)
            .add_systems(Update, ensure_player_inventory)
            .add_systems(
                EguiPrimaryContextPass,
                (
                    toggle_radial_menu,
                    radial_menu,
                    toggle_inventory_menu,
                    inventory_menu,
                )
                    .chain(),
            );
    }
}

pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    let player = world
        .iter_entities()
        .find_map(|entity| entity.get::<crate::player::Player>().map(|_| entity.id()))
        .ok_or_else(|| "player is not spawned".to_string())?;
    let player_inventory = world
        .get::<PlayerInventory>(player)
        .map(PlayerInventory::save_state)
        .ok_or_else(|| "player inventory is not initialized".to_string())?;
    let nearby = world
        .get_resource::<NearbyInventory>()
        .ok_or_else(|| "nearby inventory is not initialized".to_string())?;
    let placed_tools = crate::storage::save_placed_tools(world, player)?;
    Ok(serde_json::json!({
        "player": player_inventory,
        "nearby": nearby.save_state(),
        "placed_tools": placed_tools,
    }))
}

pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    let player = world
        .iter_entities()
        .find_map(|entity| entity.get::<crate::player::Player>().map(|_| entity.id()))
        .ok_or_else(|| "player is not spawned".to_string())?;
    // World state loads in PostStartup, before the Update inventory initializer runs.
    if world.get::<PlayerInventory>(player).is_none() {
        world.entity_mut(player).insert(PlayerInventory::default());
    }
    let catalog = world
        .get_resource::<ItemCatalog>()
        .cloned()
        .ok_or_else(|| "item catalog is not initialized".to_string())?;
    let player_state = state.get("player").unwrap_or(state);
    let saved_placed_tools = state
        .get("placed_tools")
        .or_else(|| state.get("storage_containers"))
        .map(|tools| crate::storage::parse_saved_placed_tools(&catalog, tools))
        .unwrap_or_default();
    if !saved_placed_tools.is_empty() && world.get_resource::<AssetServer>().is_none() {
        return Err("asset server is unavailable for restoring placed tools".to_string());
    }
    let mut player_state = player_state.clone();
    let mut saved_placed_counts = BTreeMap::<i32, u32>::new();
    for tool in &saved_placed_tools {
        let quantity = saved_placed_counts.entry(tool.item_id).or_default();
        *quantity = quantity
            .checked_add(1)
            .ok_or_else(|| "too many saved placed tools".to_string())?;
    }
    if let Some(placed) = player_state
        .get_mut("placed")
        .and_then(Value::as_object_mut)
    {
        for (item_id, count) in &saved_placed_counts {
            let key = item_id.to_string();
            let Some(quantity) = placed
                .get(&key)
                .and_then(Value::as_u64)
                .and_then(|quantity| u32::try_from(quantity).ok())
            else {
                continue;
            };
            if quantity <= *count {
                placed.remove(&key);
            } else {
                placed.insert(key, Value::from(quantity - count));
            }
        }
    }
    world
        .get_mut::<PlayerInventory>(player)
        .ok_or_else(|| "player inventory is not initialized".to_string())?
        .load_state(&catalog, &player_state)?;
    {
        let mut inventory = world
            .get_mut::<PlayerInventory>(player)
            .ok_or_else(|| "player inventory is not initialized".to_string())?;
        for (item_id, count) in &saved_placed_counts {
            let quantity = inventory
                .placed
                .get(item_id)
                .copied()
                .unwrap_or_default()
                .checked_add(*count)
                .ok_or_else(|| format!("placed item count overflow for item {item_id}"))?;
            inventory.placed.insert(*item_id, quantity);
        }
    }
    let nearby_state = state
        .get("nearby")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    world
        .get_resource_mut::<NearbyInventory>()
        .ok_or_else(|| "nearby inventory is not initialized".to_string())?
        .load_state(&catalog, &nearby_state);
    crate::storage::restore_placed_tools(world, player, &catalog, saved_placed_tools)?;
    Ok(())
}

pub(crate) fn load_item_catalog(mut commands: Commands) {
    let catalog = match discover_items_xml() {
        Some(path) => match std::fs::read_to_string(&path) {
            Ok(xml) => parse_item_catalog(&xml),
            Err(error) => {
                crate::logging::warning(
                    "inventory",
                    &format!("Could not read {}: {error}", path.display()),
                );
                ItemCatalog::default()
            }
        },
        None => {
            crate::logging::warning("inventory", "Could not locate data/items.xml");
            ItemCatalog::default()
        }
    };
    crate::logging::note(
        "inventory",
        &format!("Loaded {} item definitions", catalog.entries.len()),
    );
    commands.insert_resource(catalog);
}

fn discover_items_xml() -> Option<PathBuf> {
    discover_data_xml("items.xml")
}

pub(crate) fn discover_data_xml(file_name: &str) -> Option<PathBuf> {
    if !Path::new(file_name)
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
    {
        return None;
    }
    if let Ok(mut directory) = std::env::current_dir() {
        loop {
            let candidate = directory.join("data").join(file_name);
            if candidate.is_file() {
                return Some(candidate);
            }
            if !directory.pop() {
                break;
            }
        }
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("data")
        .join(file_name);
    manifest.is_file().then_some(manifest)
}

pub(crate) fn parse_item_catalog(xml: &str) -> ItemCatalog {
    let document = match roxmltree::Document::parse(xml) {
        Ok(document) => document,
        Err(error) => {
            crate::logging::warning("inventory", &format!("Invalid items.xml: {error}"));
            return ItemCatalog::default();
        }
    };
    let root = document.root_element();
    if root.tag_name().name() != "items" {
        crate::logging::warning("inventory", "items.xml is missing its <items> root");
        return ItemCatalog::default();
    }

    let mut items = BTreeMap::new();
    let mut radial_options_by_item = BTreeMap::new();
    for node in root.children().filter(|node| node.is_element()) {
        if node.tag_name().name() != "item" {
            continue;
        }
        let name = child_text(&node, "item_name");
        let id = child_text(&node, "item_id").and_then(|value| value.parse::<i32>().ok());
        let (Some(name), Some(id)) = (name, id) else {
            crate::logging::warning("inventory", "Skipped item without a valid name and id");
            continue;
        };
        let category = child_text(&node, "category")
            .unwrap_or_else(|| "other".to_string())
            .to_ascii_lowercase();
        let weight = child_text(&node, "weight")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|weight| weight.is_finite() && *weight >= 0.0);
        let Some(weight_kg) = weight else {
            crate::logging::warning(
                "inventory",
                &format!("Skipped item {id} with a missing or invalid weight"),
            );
            continue;
        };
        let radial_controls = node
            .children()
            .find(|child| child.is_element() && child.tag_name().name() == "radial_controls")
            .map(|controls| {
                controls
                    .children()
                    .filter(|child| child.is_element() && child.tag_name().name() == "control")
                    .filter_map(|control| control.text())
                    .map(str::trim)
                    .filter(|control| !control.is_empty())
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let placement_model = child_text(&node, "placement_model").and_then(|path| {
            if !path.is_empty()
                && Path::new(&path)
                    .components()
                    .all(|component| matches!(component, Component::Normal(_)))
            {
                Some(path)
            } else {
                crate::logging::warning(
                    "inventory",
                    &format!("Skipped invalid placement model path for item {id}"),
                );
                None
            }
        });
        let holdable = child_text(&node, "holdable")
            .and_then(|value| match value.parse::<bool>() {
                Ok(value) => Some(value),
                Err(_) => {
                    crate::logging::warning(
                        "inventory",
                        &format!("Item {id} has an invalid holdable setting; using its default"),
                    );
                    None
                }
            })
            .unwrap_or(placement_model.is_some());
        let hold_mass_kg = child_text(&node, "hold_mass_kg")
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|mass| mass.is_finite() && (0.05..=1_000.0).contains(mass))
            .or_else(|| {
                if child_text(&node, "hold_mass_kg").is_some() {
                    crate::logging::warning(
                        "inventory",
                        &format!("Item {id} has an invalid hold mass; using its item weight"),
                    );
                }
                None
            })
            .unwrap_or((weight_kg as f32).clamp(0.05, 1_000.0));
        let hold_break_force_n = child_text(&node, "hold_break_force_n")
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|force| force.is_finite() && (1.0..=10_000.0).contains(force))
            .or_else(|| {
                if child_text(&node, "hold_break_force_n").is_some() {
                    crate::logging::warning(
                        "inventory",
                        &format!("Item {id} has an invalid hold break force; using 2,000 N"),
                    );
                }
                None
            })
            .unwrap_or(DEFAULT_HOLD_BREAK_FORCE_NEWTONS);
        let hold_collider_box = parse_hold_collider_box(&node, id);
        let placement_adjustable_node =
            child_text(&node, "placement_adjustable_node").filter(|name| !name.is_empty());
        let placement_rotating_node =
            child_text(&node, "placement_rotating_node").filter(|name| !name.is_empty());
        let openable_node = child_text(&node, "openable_node");
        let openable_rotation_axis = child_text(&node, "openable_rotation_axis")
            .filter(|axis| matches!(axis.as_str(), "x" | "y" | "z"));
        let openable_min_angle_degrees = child_text(&node, "openable_min_angle_degrees")
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|degrees| degrees.is_finite() && (-360.0..=360.0).contains(degrees));
        let openable_max_angle_degrees = child_text(&node, "openable_max_angle_degrees")
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|degrees| degrees.is_finite() && (-360.0..=360.0).contains(degrees));
        let openable_drag_degrees_per_pixel = child_text(&node, "openable_drag_degrees_per_pixel")
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|degrees| degrees.is_finite() && *degrees > 0.0 && *degrees <= 10.0);
        if openable_node.is_some()
            && (openable_rotation_axis.is_none()
                || openable_min_angle_degrees.is_none()
                || openable_max_angle_degrees.is_none()
                || openable_drag_degrees_per_pixel.is_none()
                || openable_min_angle_degrees >= openable_max_angle_degrees)
        {
            crate::logging::warning(
                "inventory",
                &format!(
                    "Item {id} has incomplete or invalid openable settings; ignoring openable interaction"
                ),
            );
        }
        let openable_settings_are_valid = openable_node.is_some()
            && openable_rotation_axis.is_some()
            && openable_min_angle_degrees.is_some()
            && openable_max_angle_degrees.is_some()
            && openable_min_angle_degrees < openable_max_angle_degrees
            && openable_drag_degrees_per_pixel.is_some();
        let (
            openable_node,
            openable_rotation_axis,
            openable_min_angle_degrees,
            openable_max_angle_degrees,
            openable_drag_degrees_per_pixel,
        ) = if openable_settings_are_valid {
            (
                openable_node,
                openable_rotation_axis,
                openable_min_angle_degrees,
                openable_max_angle_degrees,
                openable_drag_degrees_per_pixel,
            )
        } else {
            (None, None, None, None, None)
        };
        let placement_max_tilt_degrees = child_text(&node, "placement_max_tilt_degrees")
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|degrees| degrees.is_finite() && *degrees > 0.0 && *degrees <= 90.0);
        if placement_adjustable_node.is_some() != placement_max_tilt_degrees.is_some()
            || placement_adjustable_node.is_some() != placement_rotating_node.is_some()
        {
            crate::logging::warning(
                "inventory",
                &format!(
                    "Item {id} needs placement_adjustable_node, placement_rotating_node and a valid placement_max_tilt_degrees together"
                ),
            );
        }
        let raw_height_values = (
            child_text(&node, "placement_height_default_meters"),
            child_text(&node, "placement_height_min_meters"),
            child_text(&node, "placement_height_max_meters"),
            child_text(&node, "placement_height_step_meters"),
            child_text(&node, "placement_height_action_label").filter(|label| !label.is_empty()),
        );
        let has_height_settings = raw_height_values.0.is_some()
            || raw_height_values.1.is_some()
            || raw_height_values.2.is_some()
            || raw_height_values.3.is_some()
            || raw_height_values.4.is_some();
        let parsed_height_settings = (
            raw_height_values
                .0
                .and_then(|value| value.parse::<f32>().ok()),
            raw_height_values
                .1
                .and_then(|value| value.parse::<f32>().ok()),
            raw_height_values
                .2
                .and_then(|value| value.parse::<f32>().ok()),
            raw_height_values
                .3
                .and_then(|value| value.parse::<f32>().ok()),
            raw_height_values.4,
        );
        let height_settings_are_valid = match &parsed_height_settings {
            (Some(default), Some(min), Some(max), Some(step), Some(_)) => {
                default.is_finite()
                    && min.is_finite()
                    && max.is_finite()
                    && step.is_finite()
                    && *min > 0.0
                    && *max > *min
                    && *default >= *min
                    && *default <= *max
                    && *max <= 100.0
                    && *step > 0.0
                    && *step <= *max - *min
                    && placement_adjustable_node.is_none()
                    && placement_rotating_node.is_none()
                    && placement_max_tilt_degrees.is_none()
            }
            _ => false,
        };
        if has_height_settings && !height_settings_are_valid {
            crate::logging::warning(
                "inventory",
                &format!(
                    "Item {id} has incomplete or invalid prism-pole height adjustment settings"
                ),
            );
        }
        let (
            placement_height_default_meters,
            placement_height_min_meters,
            placement_height_max_meters,
            placement_height_step_meters,
            placement_height_action_label,
        ) = if height_settings_are_valid {
            parsed_height_settings
        } else {
            (None, None, None, None, None)
        };
        let mut radial_options = Vec::new();
        let mut option_ids = HashSet::new();
        if let Some(options) = node
            .children()
            .find(|child| child.is_element() && child.tag_name().name() == "radial_options")
        {
            for option in options
                .children()
                .filter(|child| child.is_element() && child.tag_name().name() == "option")
            {
                let action_id = option
                    .attribute("id")
                    .map(str::trim)
                    .filter(|id| !id.is_empty());
                let label = option
                    .attribute("label")
                    .map(str::trim)
                    .filter(|label| !label.is_empty());
                let (Some(action_id), Some(label)) = (action_id, label) else {
                    crate::logging::warning(
                        "inventory",
                        &format!("Skipped invalid radial option for item {id}"),
                    );
                    continue;
                };
                if !option_ids.insert(action_id.to_string()) {
                    crate::logging::warning(
                        "inventory",
                        &format!("Skipped duplicate radial option {action_id:?} for item {id}"),
                    );
                    continue;
                }
                radial_options.push(ItemRadialOption {
                    id: action_id.to_string(),
                    label: label.to_string(),
                });
            }
        }
        let placement_allow_movement = child_bool(&node, "placement_allow_movement", id);
        let placement_repeat = child_bool(&node, "placement_repeat", id);
        let placement_autolevel = child_bool(&node, "placement_autolevel", id);
        let storage_capacity_kg = child_text(&node, "storage_capacity_kg").and_then(|value| {
            value
                .parse::<f64>()
                .ok()
                .filter(|capacity| capacity.is_finite() && *capacity > 0.0)
                .or_else(|| {
                    crate::logging::warning(
                        "inventory",
                        &format!("Item {id} has an invalid storage capacity; ignoring it"),
                    );
                    None
                })
        });
        let battery_capacity_ah = child_text(&node, "battery_capacity_ah").and_then(|value| {
            value
                .parse::<f32>()
                .ok()
                .filter(|capacity| capacity.is_finite() && *capacity > 0.0)
                .or_else(|| {
                    crate::logging::warning(
                        "inventory",
                        &format!("Item {id} has an invalid battery capacity; ignoring it"),
                    );
                    None
                })
        });
        let solar_output_ah_per_game_hour = child_text(&node, "solar_output_ah_per_game_hour")
            .and_then(|value| {
                value
                    .parse::<f32>()
                    .ok()
                    .filter(|output| output.is_finite() && *output > 0.0)
                    .or_else(|| {
                        crate::logging::warning(
                            "inventory",
                            &format!("Item {id} has an invalid solar output; ignoring it"),
                        );
                        None
                    })
            });
        let liquid_capacity_liters =
            child_text(&node, "liquid_capacity_liters").and_then(|value| {
                value
                    .parse::<f32>()
                    .ok()
                    .filter(|capacity| {
                        capacity.is_finite() && (0.01..=1_000_000.0).contains(capacity)
                    })
                    .or_else(|| {
                        crate::logging::warning(
                            "inventory",
                            &format!("Item {id} has an invalid liquid capacity; ignoring it"),
                        );
                        None
                    })
            });
        let fuel_bowser = parse_fuel_bowser_definition(&node, id);
        if items
            .insert(
                id,
                ItemDefinition {
                    id,
                    name,
                    weight_kg,
                    category,
                    radial_controls,
                    placement_model,
                    placement_adjustable_node,
                    placement_max_tilt_degrees,
                    placement_rotating_node,
                    placement_height_default_meters,
                    placement_height_min_meters,
                    placement_height_max_meters,
                    placement_height_step_meters,
                    placement_height_action_label,
                    openable_node,
                    openable_rotation_axis,
                    openable_min_angle_degrees,
                    openable_max_angle_degrees,
                    openable_drag_degrees_per_pixel,
                    placement_autolevel,
                    placement_allow_movement,
                    placement_repeat,
                    storage_capacity_kg,
                    liquid_capacity_liters,
                    fuel_bowser,
                    battery_capacity_ah,
                    solar_output_ah_per_game_hour,
                    holdable,
                    hold_mass_kg,
                    hold_break_force_n,
                    hold_collider_box,
                },
            )
            .is_some()
        {
            crate::logging::warning(
                "inventory",
                &format!("Duplicate item id {id}; the later definition is used"),
            );
        }
        radial_options_by_item.insert(id, radial_options);
    }
    ItemCatalog {
        entries: items.into_values().collect(),
        radial_options: radial_options_by_item,
    }
}

fn parse_fuel_bowser_definition(
    item: &roxmltree::Node<'_, '_>,
    item_id: i32,
) -> Option<FuelBowserDefinition> {
    let config = item
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "fuel_bowser")?;
    let node_name = |attribute: &str| {
        config
            .attribute(attribute)
            .map(str::trim)
            .filter(|name| !name.is_empty() && name.len() <= 128)
            .map(ToOwned::to_owned)
    };
    let nozzle_node = node_name("nozzle_node");
    let nozzle_end_node = node_name("nozzle_end_node");
    let nozzle_hose_in_node = node_name("nozzle_hose_in_node");
    let hose_start_node = node_name("hose_start_node");
    let nozzle_mass_kg = config
        .attribute("nozzle_mass_kg")
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|mass| mass.is_finite() && (0.05..=100.0).contains(mass));
    let hose_length_meters = config
        .attribute("hose_length_meters")
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|length| length.is_finite() && (0.5..=30.0).contains(length));
    let fuel_type = match config.attribute("fuel_type") {
        Some(value) => {
            let value = value.trim().to_ascii_lowercase();
            (!value.is_empty()
                && value.len() <= 64
                && value.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte)
                }))
            .then_some(value)
        }
        None => Some("petrol".to_string()),
    };
    let flow_rate_liters_per_minute = match config.attribute("flow_rate_liters_per_minute") {
        Some(value) => value
            .parse::<f32>()
            .ok()
            .filter(|rate| rate.is_finite() && (0.01..=10_000.0).contains(rate)),
        None => Some(50.0),
    };
    let price_per_liter = match config.attribute("price_per_liter") {
        Some(value) => value
            .parse::<f64>()
            .ok()
            .filter(|price| price.is_finite() && (0.01..=1_000_000.0).contains(price)),
        None => Some(2.0),
    };
    let (
        Some(nozzle_node),
        Some(nozzle_end_node),
        Some(nozzle_hose_in_node),
        Some(hose_start_node),
        Some(nozzle_mass_kg),
        Some(hose_length_meters),
        Some(fuel_type),
        Some(flow_rate_liters_per_minute),
        Some(price_per_liter),
    ) = (
        nozzle_node,
        nozzle_end_node,
        nozzle_hose_in_node,
        hose_start_node,
        nozzle_mass_kg,
        hose_length_meters,
        fuel_type,
        flow_rate_liters_per_minute,
        price_per_liter,
    )
    else {
        crate::logging::warning(
            "inventory",
            &format!("Item {item_id} has invalid fuel bowser settings; ignoring them"),
        );
        return None;
    };
    Some(FuelBowserDefinition {
        nozzle_node,
        nozzle_end_node,
        nozzle_hose_in_node,
        hose_start_node,
        nozzle_mass_kg,
        hose_length_meters,
        fuel_type,
        flow_rate_liters_per_minute,
        price_per_liter,
    })
}

fn parse_hold_collider_box(
    item_node: &roxmltree::Node<'_, '_>,
    item_id: i32,
) -> Option<HoldColliderBox> {
    let collider_node = item_node
        .children()
        .find(|child| child.is_element() && child.tag_name().name() == "hold_collider_box")?;
    let parse_attribute = |name: &str, default: Option<f32>| match collider_node.attribute(name) {
        Some(value) => value.parse::<f32>().ok(),
        None => default,
    };
    let parsed_box = (
        parse_attribute("size_x", None),
        parse_attribute("size_y", None),
        parse_attribute("size_z", None),
        parse_attribute("offset_x", Some(0.0)),
        parse_attribute("offset_y", Some(0.0)),
        parse_attribute("offset_z", Some(0.0)),
    );
    let (Some(size_x), Some(size_y), Some(size_z), Some(offset_x), Some(offset_y), Some(offset_z)) =
        parsed_box
    else {
        crate::logging::warning(
            "inventory",
            &format!("Item {item_id} has an incomplete or invalid hold collider box"),
        );
        return None;
    };
    let size_m = Vec3::new(size_x, size_y, size_z);
    let offset_m = Vec3::new(offset_x, offset_y, offset_z);
    let valid_size =
        size_m.is_finite() && size_m.min_element() >= 0.01 && size_m.max_element() <= 10.0;
    let valid_offset = offset_m.is_finite() && offset_m.abs().max_element() <= 5.0;
    if valid_size && valid_offset {
        Some(HoldColliderBox { size_m, offset_m })
    } else {
        crate::logging::warning(
            "inventory",
            &format!("Item {item_id} has an invalid hold collider box; using model colliders"),
        );
        None
    }
}

fn child_text(node: &roxmltree::Node<'_, '_>, tag: &str) -> Option<String> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name() == tag)
        .and_then(|child| child.text())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

fn child_bool(node: &roxmltree::Node<'_, '_>, tag: &str, item_id: i32) -> bool {
    let Some(value) = child_text(node, tag) else {
        return false;
    };
    match value.parse::<bool>() {
        Ok(value) => value,
        Err(_) => {
            crate::logging::warning(
                "inventory",
                &format!("Item {item_id} has invalid {tag} value '{value}', using false"),
            );
            false
        }
    }
}

fn item_matches_search(item: &ItemDefinition, search: &str) -> bool {
    let search = search.trim().to_lowercase();
    search.is_empty()
        || item.name.to_lowercase().contains(&search)
        || item.category.to_lowercase().contains(&search)
}

fn item_category_color(category: &str) -> egui::Color32 {
    match category.trim().to_ascii_lowercase().as_str() {
        "food" => egui::Color32::from_rgb(112, 205, 126),
        "tool" => egui::Color32::from_rgb(240, 164, 76),
        "weapon" => egui::Color32::from_rgb(235, 93, 93),
        "vehicle_part" => egui::Color32::from_rgb(90, 185, 210),
        "building_material" => egui::Color32::from_rgb(195, 155, 110),
        "resource" => egui::Color32::from_rgb(220, 196, 90),
        "valuable" => egui::Color32::from_rgb(186, 128, 220),
        _ => egui::Color32::from_rgb(170, 180, 190),
    }
}

fn ensure_player_inventory(
    mut commands: Commands,
    players: Query<Entity, (With<crate::player::Player>, Without<PlayerInventory>)>,
) {
    for entity in &players {
        commands.entity(entity).insert(PlayerInventory::default());
    }
}

#[allow(clippy::too_many_arguments)]
fn toggle_radial_menu(
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<&Gamepad>,
    mut contexts: EguiContexts,
    driving: Res<crate::vehicle::Driving>,
    editor: Res<crate::editor::EditorState>,
    inventory: Res<InventoryMenu>,
    finances: Res<crate::finance_menu::FinanceMenu>,
    configuration: Res<crate::configuration::ConfigurationMenu>,
    performance: Res<crate::performance::PerformancePanel>,
    shop: Res<ShopMenu>,
    walkie_talkie: Option<Res<WalkieTalkieState>>,
    placement: Res<ToolPlacementState>,
    wire_mode: Option<Res<WireModeState>>,
    mut menu: ResMut<RadialMenu>,
    head_adjustment: Res<PlacedToolAdjustment>,
) {
    let can_open = driving.vehicle.is_none()
        && !editor.open
        && !inventory.open
        && !shop.open
        && !walkie_talkie.as_ref().is_some_and(|radio| radio.open)
        && !placement.active
        && !wire_mode.as_ref().is_some_and(|state| state.active)
        && !head_adjustment.active
        && !finances.open
        && !configuration.open
        && !performance.open;
    if !can_open {
        menu.open = false;
        menu.controller_selection = None;
        return;
    }

    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if radial_toggle_requested(
        &keys,
        typing,
        menu.open,
        can_open,
        button_just_pressed(&gamepads, GamepadButton::North),
        button_just_pressed(&gamepads, GamepadButton::East),
    ) {
        menu.open = !menu.open;
        menu.controller_selection = None;
    }
}

fn radial_toggle_requested(
    keys: &ButtonInput<KeyCode>,
    typing: bool,
    is_open: bool,
    on_foot: bool,
    controller_toggle: bool,
    controller_back: bool,
) -> bool {
    let can_toggle = on_foot && (!typing || is_open);
    (keys.just_pressed(KeyCode::KeyX) && can_toggle)
        || (controller_toggle && can_toggle)
        || (controller_back && is_open)
}

fn initial_radial_slot(inventory: &PlayerInventory, selected_slot: usize) -> usize {
    let selected_slot = selected_slot.min(ACTIVE_SLOT_COUNT - 1);
    if inventory.active_slots()[selected_slot].is_some() {
        return selected_slot;
    }
    inventory
        .active_slots()
        .iter()
        .position(Option::is_some)
        .unwrap_or(selected_slot)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RadialSegment {
    ActiveSlot(usize),
    ItemOption(usize),
}

/// Hit-tests the upper inventory half and lower item-action half of the ring.
fn radial_segment_at(
    center: egui::Pos2,
    point: egui::Pos2,
    inner_radius: f32,
    outer_radius: f32,
    option_count: usize,
) -> Option<RadialSegment> {
    let offset = point - center;
    let radius = offset.length();
    if radius < inner_radius || radius > outer_radius {
        return None;
    }

    let angle = offset.y.atan2(offset.x).rem_euclid(TAU);
    if angle >= PI {
        let fraction = (angle - PI) / PI;
        let slot = (fraction * ACTIVE_SLOT_COUNT as f32).floor() as usize;
        Some(RadialSegment::ActiveSlot(slot.min(ACTIVE_SLOT_COUNT - 1)))
    } else if option_count > 0 {
        let fraction = angle / PI;
        let option = (fraction * option_count as f32).floor() as usize;
        Some(RadialSegment::ItemOption(option.min(option_count - 1)))
    } else {
        None
    }
}

fn radial_segment_from_stick(stick: Vec2, option_count: usize) -> Option<RadialSegment> {
    if stick == Vec2::ZERO {
        return None;
    }
    let center = egui::pos2(0.0, 0.0);
    radial_segment_at(
        center,
        center + egui::vec2(stick.x, -stick.y),
        0.0,
        1.1,
        option_count,
    )
}

fn radial_click_is_outside(center: egui::Pos2, point: egui::Pos2, outer_radius: f32) -> bool {
    center.distance(point) > outer_radius
}

/// Approximate one annular wedge with outer and inner arc points.
fn radial_segment_points(
    center: egui::Pos2,
    inner_radius: f32,
    outer_radius: f32,
    start_angle: f32,
    end_angle: f32,
) -> (Vec<egui::Pos2>, Vec<egui::Pos2>) {
    let steps = (((end_angle - start_angle) * outer_radius / 8.0).ceil() as usize).max(3);
    let mut outer_points = Vec::with_capacity(steps + 1);
    let mut inner_points = Vec::with_capacity(steps + 1);
    for step in 0..=steps {
        let angle = start_angle + (end_angle - start_angle) * step as f32 / steps as f32;
        let direction = egui::vec2(angle.cos(), angle.sin());
        outer_points.push(center + direction * outer_radius);
        inner_points.push(center + direction * inner_radius);
    }
    (outer_points, inner_points)
}

/// Draw one selectable, translucent segment of the radial menu.
#[allow(clippy::too_many_arguments)]
fn draw_radial_segment(
    painter: &egui::Painter,
    center: egui::Pos2,
    inner_radius: f32,
    outer_radius: f32,
    start_angle: f32,
    end_angle: f32,
    fill: egui::Color32,
    stroke: egui::Color32,
) {
    let (outer_points, inner_points) =
        radial_segment_points(center, inner_radius, outer_radius, start_angle, end_angle);
    for index in 0..outer_points.len() - 1 {
        painter.add(egui::Shape::convex_polygon(
            vec![
                outer_points[index],
                outer_points[index + 1],
                inner_points[index + 1],
                inner_points[index],
            ],
            fill,
            egui::Stroke::NONE,
        ));
    }
    let start_boundary = [outer_points[0], inner_points[0]];
    let end_boundary = [
        *outer_points
            .last()
            .expect("segment always contains an outer arc"),
        *inner_points
            .last()
            .expect("segment always contains an inner arc"),
    ];
    let outline = egui::Stroke::new(1.5, stroke);
    painter.add(egui::Shape::line(outer_points, outline));
    painter.add(egui::Shape::line(inner_points, outline));
    painter.line_segment(start_boundary, outline);
    painter.line_segment(end_boundary, outline);
}

/// Keep segment labels readable by wrapping and limiting their line count.
fn radial_label(text: &str, max_chars: usize, max_lines: usize) -> String {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let added_chars = word.chars().count() + usize::from(!current.is_empty());
        if !current.is_empty() && current.chars().count() + added_chars > max_chars {
            lines.push(std::mem::take(&mut current));
            if lines.len() == max_lines {
                if let Some(last) = lines.last_mut() {
                    last.push_str("...");
                }
                return lines.join("\n");
            }
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines.join("\n")
}

/// Render and handle the centered ring, with inventory slots above and item actions below.
#[allow(clippy::too_many_arguments)]
fn radial_menu(
    mut contexts: EguiContexts,
    gamepads: Query<&Gamepad>,
    catalog: Option<Res<ItemCatalog>>,
    mut menu: ResMut<RadialMenu>,
    mut receipt_viewer: ResMut<ReceiptViewer>,
    extinguisher: Option<Res<ExtinguisherEquipment>>,
    wire_mode: Option<Res<WireModeState>>,
    map_device: Option<Res<MapDeviceState>>,
    head_adjustment: Res<PlacedToolAdjustment>,
    players: Query<(Entity, &Transform, &PlayerInventory), With<crate::player::Player>>,
    placed_tools: Query<(Entity, &Transform, &PlacedToolProp)>,
    mut selected_actions: MessageWriter<ItemRadialActionSelected>,
    mut selected_pickups: MessageWriter<PlacedToolPickupSelected>,
    mut selected_adjustments: MessageWriter<PlacedToolAdjustmentSelected>,
    mut selected_activations: MessageWriter<PlacedToolActivationSelected>,
) {
    if !menu.open || head_adjustment.active {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let Some((player, player_transform, inventory)) = players.iter().next() else {
        return;
    };
    let Some(catalog) = catalog.as_deref() else {
        return;
    };

    let nearby_placed_tool = placed_tool_nearby(
        player,
        player_transform.translation,
        placed_tools.iter().map(|(entity, transform, tool)| {
            (entity, transform.translation, tool.item_id, tool.owner)
        }),
    );
    let nearby_total_station = placed_tool_nearby_for_item(
        player,
        player_transform.translation,
        TOTAL_STATION_ITEM_ID,
        placed_tools.iter().map(|(entity, transform, tool)| {
            (entity, transform.translation, tool.item_id, tool.owner)
        }),
    );
    let nearby_drone = placed_tool_nearby_for_item(
        player,
        player_transform.translation,
        GENERIC_DRONE_ITEM_ID,
        placed_tools.iter().map(|(entity, transform, tool)| {
            (entity, transform.translation, tool.item_id, tool.owner)
        }),
    );
    let selected_slot = initial_radial_slot(inventory, menu.selected_slot);
    let active_stack = inventory.active_slots()[selected_slot].as_ref();
    let selected_item = active_stack.and_then(|stack| catalog.get(stack.item_id));
    let mut options = selected_item
        .map(|item| catalog.radial_options(item.id).to_vec())
        .unwrap_or_default();
    let extinguisher_is_equipped = selected_item.is_some_and(|item| {
        item.id == FIRE_EXTINGUISHER_ITEM_ID
            && extinguisher
                .as_deref()
                .is_some_and(|state| state.is_equipped_for(player, selected_slot))
    });
    update_extinguisher_radial_option(&mut options, extinguisher_is_equipped);
    update_wire_remover_radial_option(
        &mut options,
        wire_mode
            .as_deref()
            .is_some_and(|state| state.remover_equipped_for(player)),
    );
    update_map_device_radial_option(
        &mut options,
        selected_item.is_some_and(|item| item.id == GPS_MAP_DEVICE_ITEM_ID),
        map_device
            .as_deref()
            .is_some_and(|state| state.is_equipped_for(player, selected_slot)),
    );
    if let Some((_, item_id)) = nearby_placed_tool {
        if let Some(item) = catalog.get(item_id) {
            options.push(ItemRadialOption {
                id: PICK_UP_PLACED_TOOL_ACTION.to_string(),
                label: format!("Pick Up {}", item.name),
            });
        }
    }
    if let Some((_, item_id)) = nearby_placed_tool {
        if let Some(item) = catalog.get(item_id) {
            if let Some(option) = placed_tool_adjustment_option(item) {
                options.push(option);
            }
        }
    }
    if nearby_total_station.is_some() {
        options.push(ItemRadialOption {
            id: ACTIVATE_TOTAL_STATION_ACTION.to_string(),
            label: "Activate Total Station".to_string(),
        });
    }
    if nearby_drone.is_some() {
        options.push(ItemRadialOption {
            id: ACTIVATE_DRONE_ACTION.to_string(),
            label: "Fly Drone".to_string(),
        });
    }
    let controls = selected_item
        .map(|item| item.radial_controls.as_slice())
        .unwrap_or_default();
    let option_count = options.len();
    if let Some(segment) =
        radial_segment_from_stick(gamepad_input::right_stick(&gamepads), option_count)
    {
        menu.controller_selection = Some(segment);
    }
    if matches!(
        menu.controller_selection,
        Some(RadialSegment::ItemOption(index)) if index >= option_count
    ) {
        menu.controller_selection = None;
    }
    let controller_selection = menu.controller_selection;
    let controller_confirm = button_just_pressed(&gamepads, GamepadButton::South);
    let mut clicked_segment = None;
    let mut clicked_outside = false;
    let mut selected_action = None;
    let mut selected_pickup = None;
    let mut selected_adjustment = None;
    let mut selected_activation = None;

    egui::Area::new("mtt_game3d_radial_menu".into())
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .interactable(true)
        .show(ctx, |ui| {
            let (response, painter) =
                ui.allocate_painter(egui::vec2(560.0, 600.0), egui::Sense::click());
            let center = response.rect.center();
            let inner_radius = 86.0;
            let outer_radius = 242.0;
            let label_radius = (inner_radius + outer_radius) * 0.5;
            let pointer_segment = ui.ctx().pointer_hover_pos().and_then(|point| {
                radial_segment_at(center, point, inner_radius, outer_radius, option_count)
            });
            let hovered_segment = controller_selection.or(pointer_segment);

            for slot in 0..ACTIVE_SLOT_COUNT {
                let start_angle = PI + PI * slot as f32 / ACTIVE_SLOT_COUNT as f32;
                let end_angle = PI + PI * (slot + 1) as f32 / ACTIVE_SLOT_COUNT as f32;
                let highlighted = slot == selected_slot
                    || hovered_segment == Some(RadialSegment::ActiveSlot(slot));
                draw_radial_segment(
                    &painter,
                    center,
                    inner_radius,
                    outer_radius,
                    start_angle,
                    end_angle,
                    if highlighted {
                        egui::Color32::from_rgba_unmultiplied(137, 103, 35, 225)
                    } else {
                        egui::Color32::from_rgba_unmultiplied(28, 38, 48, 215)
                    },
                    egui::Color32::from_gray(185),
                );
                let angle = (start_angle + end_angle) * 0.5;
                let position = center + egui::vec2(angle.cos(), angle.sin()) * label_radius;
                let label = inventory.active_slots()[slot]
                    .as_ref()
                    .and_then(|stack| {
                        catalog
                            .get(stack.item_id)
                            .map(|item| format!("{}. {}\nx{}", slot + 1, item.name, stack.quantity))
                    })
                    .unwrap_or_else(|| format!("{}. Empty", slot + 1));
                painter.text(
                    position,
                    egui::Align2::CENTER_CENTER,
                    radial_label(&label, 14, 3),
                    egui::FontId::proportional(13.0),
                    egui::Color32::WHITE,
                );
            }

            if options.is_empty() {
                draw_radial_segment(
                    &painter,
                    center,
                    inner_radius,
                    outer_radius,
                    0.0,
                    PI,
                    egui::Color32::from_rgba_unmultiplied(25, 30, 36, 185),
                    egui::Color32::from_gray(130),
                );
                painter.text(
                    center + egui::vec2(0.0, label_radius),
                    egui::Align2::CENTER_CENTER,
                    if selected_item.is_some() {
                        "No item actions"
                    } else {
                        "Empty active slot"
                    },
                    egui::FontId::proportional(14.0),
                    egui::Color32::LIGHT_GRAY,
                );
            } else {
                for (index, option) in options.iter().enumerate() {
                    let start_angle = PI * index as f32 / option_count as f32;
                    let end_angle = PI * (index + 1) as f32 / option_count as f32;
                    let highlighted = hovered_segment == Some(RadialSegment::ItemOption(index));
                    draw_radial_segment(
                        &painter,
                        center,
                        inner_radius,
                        outer_radius,
                        start_angle,
                        end_angle,
                        if highlighted {
                            egui::Color32::from_rgba_unmultiplied(48, 102, 120, 230)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(28, 55, 62, 215)
                        },
                        egui::Color32::from_gray(185),
                    );
                    let angle = (start_angle + end_angle) * 0.5;
                    let position = center + egui::vec2(angle.cos(), angle.sin()) * label_radius;
                    let max_chars =
                        ((label_radius * (end_angle - start_angle) / 7.0) as usize).clamp(5, 24);
                    painter.text(
                        position,
                        egui::Align2::CENTER_CENTER,
                        radial_label(&option.label, max_chars, 3),
                        egui::FontId::proportional(13.0),
                        egui::Color32::WHITE,
                    );
                }
            }

            painter.circle_filled(
                center,
                inner_radius - 5.0,
                egui::Color32::from_black_alpha(225),
            );
            painter.circle_stroke(
                center,
                inner_radius - 5.0,
                egui::Stroke::new(1.5, egui::Color32::from_gray(185)),
            );
            let center_label = selected_item
                .or_else(|| nearby_placed_tool.and_then(|(_, item_id)| catalog.get(item_id)))
                .map(|item| radial_label(&item.name, 16, 2))
                .unwrap_or_else(|| "No item selected".to_string());
            painter.text(
                center - egui::vec2(0.0, 21.0),
                egui::Align2::CENTER_CENTER,
                center_label,
                egui::FontId::proportional(16.0),
                egui::Color32::WHITE,
            );
            if let Some(stack) = active_stack {
                painter.text(
                    center + egui::vec2(0.0, 4.0),
                    egui::Align2::CENTER_CENTER,
                    format!("x{}", stack.quantity),
                    egui::FontId::proportional(13.0),
                    egui::Color32::LIGHT_GRAY,
                );
            }
            painter.text(
                center + egui::vec2(0.0, 30.0),
                egui::Align2::CENTER_CENTER,
                "Y / B / Esc to close  |  A select  |  Right stick choose",
                egui::FontId::proportional(11.0),
                egui::Color32::GRAY,
            );
            if !controls.is_empty() {
                painter.text(
                    center + egui::vec2(0.0, outer_radius + 24.0),
                    egui::Align2::CENTER_CENTER,
                    radial_label(&format!("Controls: {}", controls.join(" | ")), 72, 2),
                    egui::FontId::proportional(12.0),
                    egui::Color32::LIGHT_GRAY,
                );
            }

            if response.clicked() {
                clicked_segment = response.interact_pointer_pos().and_then(|point| {
                    radial_segment_at(center, point, inner_radius, outer_radius, option_count)
                });
            }
            let pointer_click = ui.ctx().input(|input| {
                input
                    .pointer
                    .button_clicked(egui::PointerButton::Primary)
                    .then(|| input.pointer.interact_pos())
                    .flatten()
            });
            clicked_outside = pointer_click
                .is_some_and(|point| radial_click_is_outside(center, point, outer_radius));
        });

    if clicked_outside {
        menu.open = false;
        menu.controller_selection = None;
        return;
    }

    if controller_confirm {
        clicked_segment =
            Some(controller_selection.unwrap_or(RadialSegment::ActiveSlot(selected_slot)));
    }

    let mut selected_slot = selected_slot;
    if let Some(segment) = clicked_segment {
        match segment {
            RadialSegment::ActiveSlot(slot) => {
                selected_slot = slot;
                menu.controller_selection = Some(RadialSegment::ActiveSlot(slot));
            }
            RadialSegment::ItemOption(index) => {
                if let Some(option) = options.get(index) {
                    if option.id == PICK_UP_PLACED_TOOL_ACTION {
                        if let Some((target, item_id)) = nearby_placed_tool {
                            selected_pickup = Some((target, item_id));
                        }
                    } else if option.id == ADJUST_PLACED_TOOL_ACTION {
                        if let Some((target, item_id)) = nearby_placed_tool {
                            selected_adjustment = Some((target, item_id));
                        }
                    } else if option.id == ACTIVATE_TOTAL_STATION_ACTION {
                        if let Some((target, item_id)) = nearby_total_station {
                            selected_activation = Some((target, item_id));
                        }
                    } else if option.id == ACTIVATE_DRONE_ACTION {
                        if let Some((target, item_id)) = nearby_drone {
                            selected_activation = Some((target, item_id));
                        }
                    } else if let Some(item) = selected_item {
                        selected_action = Some((item.id, option.id.clone()));
                    }
                }
            }
        }
    }
    menu.selected_slot = selected_slot;
    if let Some((item_id, action_id)) = selected_action {
        if item_id == PAPER_RECEIPT_ITEM_ID && action_id == VIEW_RECEIPT_ACTION {
            receipt_viewer.open = true;
        }
        selected_actions.write(ItemRadialActionSelected {
            player,
            item_id,
            active_slot: selected_slot,
            action_id,
        });
        menu.open = false;
    } else if let Some((target_entity, item_id)) = selected_adjustment {
        selected_adjustments.write(PlacedToolAdjustmentSelected {
            player,
            item_id,
            target_entity,
        });
        menu.open = false;
    } else if let Some((target_entity, item_id)) = selected_pickup {
        selected_pickups.write(PlacedToolPickupSelected {
            player,
            item_id,
            target_entity,
        });
        menu.open = false;
    } else if let Some((target_entity, item_id)) = selected_activation {
        selected_activations.write(PlacedToolActivationSelected {
            player,
            item_id,
            target_entity,
        });
        menu.open = false;
    }
    if !menu.open {
        menu.controller_selection = None;
    }
}

fn update_extinguisher_radial_option(options: &mut Vec<ItemRadialOption>, equipped: bool) {
    if !equipped {
        return;
    }
    options.retain(|option| option.id != EQUIP_EXTINGUISHER_ACTION);
    options.push(ItemRadialOption {
        id: UNEQUIP_EXTINGUISHER_ACTION.to_string(),
        label: "Unequip Fire Extinguisher".to_string(),
    });
}

fn update_wire_remover_radial_option(options: &mut Vec<ItemRadialOption>, equipped: bool) {
    if !equipped {
        return;
    }
    options.retain(|option| option.id != EQUIP_WIRE_REMOVER_ACTION);
    options.push(ItemRadialOption {
        id: UNEQUIP_WIRE_REMOVER_ACTION.to_string(),
        label: "Unequip Wire Remover".to_string(),
    });
}

fn update_map_device_radial_option(
    options: &mut Vec<ItemRadialOption>,
    is_map_device: bool,
    equipped: bool,
) {
    if !is_map_device {
        return;
    }

    if equipped {
        options.retain(|option| {
            option.id != EQUIP_MAP_DEVICE_ACTION
                && option.id != UNEQUIP_MAP_DEVICE_ACTION
                && option.id != ADJUST_MAP_SETTINGS_ACTION
        });
        options.push(ItemRadialOption {
            id: UNEQUIP_MAP_DEVICE_ACTION.to_string(),
            label: "Unequip Map Device".to_string(),
        });
        options.push(ItemRadialOption {
            id: ADJUST_MAP_SETTINGS_ACTION.to_string(),
            label: "Adjust Settings".to_string(),
        });
    } else {
        options.retain(|option| {
            option.id != ADJUST_MAP_SETTINGS_ACTION && option.id != UNEQUIP_MAP_DEVICE_ACTION
        });
    }
}

fn placed_tool_adjustment_option(item: &ItemDefinition) -> Option<ItemRadialOption> {
    if item.placement_adjustable_node.is_some()
        && item.placement_max_tilt_degrees.is_some()
        && item.placement_rotating_node.is_some()
    {
        return Some(ItemRadialOption {
            id: ADJUST_PLACED_TOOL_ACTION.to_string(),
            label: "Adjust Total Station".to_string(),
        });
    }
    item.placement_height_action_label
        .as_ref()
        .map(|label| ItemRadialOption {
            id: ADJUST_PLACED_TOOL_ACTION.to_string(),
            label: label.clone(),
        })
}

fn placed_tool_nearby(
    player: Entity,
    player_position: Vec3,
    placed_tools: impl Iterator<Item = (Entity, Vec3, i32, Entity)>,
) -> Option<(Entity, i32)> {
    placed_tools
        .filter_map(|(entity, position, item_id, owner)| {
            if owner != player {
                return None;
            }
            let distance_squared = player_position.distance_squared(position);
            (distance_squared <= PLACED_TOOL_PICKUP_RANGE.powi(2)).then_some((
                entity,
                item_id,
                distance_squared,
            ))
        })
        .min_by(|left, right| left.2.total_cmp(&right.2))
        .map(|(entity, item_id, _)| (entity, item_id))
}

fn placed_tool_nearby_for_item(
    player: Entity,
    player_position: Vec3,
    item_id: i32,
    placed_tools: impl Iterator<Item = (Entity, Vec3, i32, Entity)>,
) -> Option<(Entity, i32)> {
    placed_tools
        .filter_map(|(entity, position, placed_item_id, owner)| {
            if owner != player || placed_item_id != item_id {
                return None;
            }
            let distance_squared = player_position.distance_squared(position);
            (distance_squared <= PLACED_TOOL_PICKUP_RANGE.powi(2)).then_some((
                entity,
                placed_item_id,
                distance_squared,
            ))
        })
        .min_by(|left, right| left.2.total_cmp(&right.2))
        .map(|(entity, item_id, _)| (entity, item_id))
}

#[derive(SystemParam)]
struct InventoryToggleBlockers<'w> {
    shop: Res<'w, ShopMenu>,
    walkie_talkie: Option<Res<'w, WalkieTalkieState>>,
    placement: Res<'w, ToolPlacementState>,
    wire_mode: Option<Res<'w, WireModeState>>,
    head_adjustment: Res<'w, PlacedToolAdjustment>,
}

fn toggle_inventory_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut menu: ResMut<InventoryMenu>,
    mut radial_menu: ResMut<RadialMenu>,
    blockers: InventoryToggleBlockers,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if inventory_toggle_requested(&keys, typing)
        && !blockers.shop.open
        && !blockers
            .walkie_talkie
            .as_ref()
            .is_some_and(|radio| radio.open)
        && !blockers.placement.active
        && !blockers
            .wire_mode
            .as_ref()
            .is_some_and(|state| state.active)
        && !blockers.head_adjustment.active
    {
        menu.open = !menu.open;
        if menu.open {
            radial_menu.open = false;
        }
    }
}

fn inventory_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool) -> bool {
    keys.just_pressed(KeyCode::KeyI) && !typing
}

fn inventory_menu(
    mut contexts: EguiContexts,
    catalog: Option<Res<ItemCatalog>>,
    mut nearby: ResMut<NearbyInventory>,
    mut menu: ResMut<InventoryMenu>,
    mut players: Query<(&Transform, &mut PlayerInventory), With<crate::player::Player>>,
    mut storage_containers: Query<(
        Entity,
        &Transform,
        &PlacedToolProp,
        &mut StorageContainerInventory,
    )>,
) {
    if !menu.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let player = players
        .iter_mut()
        .next()
        .map(|(transform, inventory)| (transform.translation, inventory.clone()));
    let inventory = player.as_ref().map(|(_, inventory)| inventory.clone());
    let nearby_storages = match (player.as_ref(), catalog.as_deref()) {
        (Some((player_position, _)), Some(catalog)) => storage_containers
            .iter_mut()
            .filter_map(|(entity, transform, placed, storage)| {
                let distance_meters = player_position.distance(transform.translation);
                if distance_meters > PLACED_TOOL_PICKUP_RANGE {
                    return None;
                }
                let definition = catalog.get(placed.item_id)?;
                let mut items = storage
                    .items()
                    .filter_map(|(item_id, quantity)| {
                        catalog.get(item_id).cloned().map(|item| (item, quantity))
                    })
                    .collect::<Vec<_>>();
                items.sort_by(|left, right| {
                    left.0.name.to_lowercase().cmp(&right.0.name.to_lowercase())
                });
                Some(NearbyStorageDisplay {
                    entity,
                    name: definition.name.clone(),
                    distance_meters,
                    current_weight_kg: storage.weight_kg(catalog),
                    capacity_kg: storage.capacity_kg(),
                    items,
                })
            })
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let mut action = None;
    let mut open = menu.open;

    egui::Window::new("Inventory (I)")
        .id("mtt_game3d_inventory".into())
        .default_pos([36.0, 76.0])
        .default_width(900.0)
        .default_height(620.0)
        .resizable(true)
        .open(&mut open)
        .show(ctx, |ui| {
            let Some(inventory) = inventory.as_ref() else {
                ui.label("Your inventory is still loading…");
                return;
            };
            let total = catalog
                .as_deref()
                .map(|catalog| inventory.total_weight_kg(catalog))
                .unwrap_or_default();
            ui.label(format!(
                "Carrying {total:.1}/{:.0} kg  |  {} item types",
                inventory.item_type_count(),
                inventory.max_weight_kg
            ));
            let fraction = (total / inventory.max_weight_kg).clamp(0.0, 1.0) as f32;
            ui.add(egui::ProgressBar::new(fraction).show_percentage());
            ui.separator();

            let panel_style = ui.style().clone();
            ui.columns(2, |columns| {
                egui::Frame::group(&panel_style).show(&mut columns[0], |ui| {
                        ui.heading("Your inventory");
                        ui.horizontal(|ui| {
                            ui.label("Search");
                            let clear_button_width = ui.spacing().interact_size.x;
                            let search_width = (ui.available_width()
                                - clear_button_width
                                - ui.spacing().item_spacing.x)
                                .max(64.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut menu.search)
                                    .desired_width(search_width)
                                    .hint_text("Name or item type..."),
                            );
                            if ui
                                .small_button("X")
                                .on_hover_text("Clear search")
                                .clicked()
                            {
                                menu.search.clear();
                            }
                        });
                        ui.separator();
                        egui::ScrollArea::vertical()
                            .id_salt("mtt_game3d_player_inventory")
                            .max_height(440.0)
                            .show(ui, |ui| {
                                ui.heading("Active slots");
                                for (slot, stack) in inventory.active.iter().enumerate() {
                                    let slot_response = egui::Frame::NONE.show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(format!("{}.", slot + 1));
                                            if let Some(stack) = stack {
                                                let item = catalog
                                                    .as_deref()
                                                    .and_then(|catalog| catalog.get(stack.item_id));
                                                let name = item
                                                    .map(|item| item.name.as_str())
                                                    .unwrap_or("Unknown item");
                                                if item.map_or_else(
                                                    || menu.search.trim().is_empty(),
                                                    |item| {
                                                        item_matches_search(item, &menu.search)
                                                    },
                                                ) {
                                                    ui.dnd_drag_source(
                                                        egui::Id::new((
                                                            "mtt_game3d_player_active_item",
                                                            slot,
                                                        )),
                                                        InventoryDragSource::PlayerActive(slot),
                                                        |ui| {
                                                            ui.label(
                                                                egui::RichText::new(format!(
                                                                    "{name} x{}",
                                                                    stack.quantity
                                                                ))
                                                                .color(item.map_or(
                                                                    egui::Color32::LIGHT_GRAY,
                                                                    |item| {
                                                                        item_category_color(
                                                                            &item.category,
                                                                        )
                                                                    },
                                                                )),
                                                            )
                                                        },
                                                    );
                                                    if ui.small_button("Drop 1").clicked() {
                                                        action = Some(
                                                            InventoryAction::DropFromActive(slot),
                                                        );
                                                    }
                                                } else {
                                                    ui.weak("Hidden by search");
                                                }
                                            } else {
                                                ui.weak("Empty");
                                            }
                                        });
                                    });
                                    if let Some(source) = slot_response
                                        .response
                                        .dnd_release_payload::<InventoryDragSource>()
                                    {
                                        action = inventory_drop_action(
                                            *source,
                                            InventoryDropTarget::PlayerActive(slot),
                                        );
                                    }
                                    paint_inventory_drop_target(
                                        ui,
                                        &slot_response.response,
                                        InventoryDropTarget::PlayerActive(slot),
                                    );
                                }
                                ui.separator();
                                let storage_response = egui::Frame::NONE.show(ui, |ui| {
                                    ui.heading("General inventory");
                                    let mut items = inventory
                                        .stored
                                        .iter()
                                        .filter_map(|(item_id, quantity)| {
                                            let item = catalog
                                                .as_deref()
                                                .and_then(|catalog| catalog.get(*item_id))?;
                                            item_matches_search(item, &menu.search)
                                                .then_some((item, *quantity))
                                        })
                                        .collect::<Vec<_>>();
                                    items.sort_by(|left, right| {
                                        left.0
                                            .name
                                            .to_lowercase()
                                            .cmp(&right.0.name.to_lowercase())
                                    });
                                    if items.is_empty() {
                                        ui.weak(if inventory.stored.is_empty() {
                                            "Nothing in general storage."
                                        } else {
                                            "No items match your search."
                                        });
                                    }
                                    for (item, quantity) in items {
                                        ui.horizontal(|ui| {
                                            ui.dnd_drag_source(
                                                egui::Id::new((
                                                    "mtt_game3d_player_stored_item",
                                                    item.id,
                                                )),
                                                InventoryDragSource::PlayerStored(item.id),
                                                |ui| {
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "{} x{} ({:.1} kg)",
                                                            item.name,
                                                            quantity,
                                                            item.weight_kg
                                                                * f64::from(quantity)
                                                        ))
                                                        .color(item_category_color(&item.category)),
                                                    )
                                                },
                                            );
                                            if ui.small_button("Drop 1").clicked() {
                                                action = Some(
                                                    InventoryAction::DropFromStorage(item.id),
                                                );
                                            }
                                        });
                                    }
                                    let mut placed_items = inventory
                                        .placed_items()
                                        .filter_map(|(item_id, quantity)| {
                                            let item = catalog
                                                .as_deref()
                                                .and_then(|catalog| catalog.get(item_id))?;
                                            item_matches_search(item, &menu.search)
                                                .then_some((item, quantity))
                                        })
                                        .collect::<Vec<_>>();
                                    placed_items.sort_by(|left, right| {
                                        left.0
                                            .name
                                            .to_lowercase()
                                            .cmp(&right.0.name.to_lowercase())
                                    });
                                    if !placed_items.is_empty() {
                                        ui.separator();
                                        ui.heading("Currently placed");
                                        for (item, quantity) in placed_items {
                                            let quantity = if quantity > 1 {
                                                format!(" x{quantity}")
                                            } else {
                                                String::new()
                                            };
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{} - Currently Placed{quantity}",
                                                    item.name
                                                ))
                                                .color(item_category_color(&item.category)),
                                            );
                                        }
                                    }
                                });
                                if let Some(source) = storage_response
                                    .response
                                    .dnd_release_payload::<InventoryDragSource>()
                                {
                                    action = inventory_drop_action(
                                        *source,
                                        InventoryDropTarget::PlayerStorage,
                                    );
                                }
                                paint_inventory_drop_target(
                                    ui,
                                    &storage_response.response,
                                    InventoryDropTarget::PlayerStorage,
                                );
                            });
                    });

                egui::Frame::group(&panel_style).show(&mut columns[1], |ui| {
                    ui.heading("Nearby inventories");
                    ui.weak("Nearby storage containers are available within 3 m.");
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("mtt_game3d_nearby_inventory")
                        .max_height(440.0)
                        .show(ui, |ui| {
                            let stash_response = egui::Frame::NONE.show(ui, |ui| {
                                    ui.heading("Nearby stash");
                                    if nearby.items.is_empty() {
                                        ui.weak(
                                            "Nothing in the nearby stash. Drag items here to put them down.",
                                        );
                                    } else {
                                        let mut items = nearby
                                            .items
                                            .iter()
                                            .filter_map(|(item_id, quantity)| {
                                                let item = catalog.as_deref()?.get(*item_id)?;
                                                Some((item, *quantity))
                                            })
                                            .collect::<Vec<_>>();
                                        items.sort_by(|left, right| {
                                            left.0
                                                .name
                                                .to_lowercase()
                                                .cmp(&right.0.name.to_lowercase())
                                        });
                                        for (item, quantity) in items {
                                            ui.horizontal(|ui| {
                                                ui.dnd_drag_source(
                                                    egui::Id::new((
                                                        "mtt_game3d_nearby_stashed_item",
                                                        item.id,
                                                    )),
                                                    InventoryDragSource::NearbyStored(item.id),
                                                    |ui| {
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{} x{} ({:.1} kg)",
                                                                item.name,
                                                                quantity,
                                                                item.weight_kg
                                                                    * f64::from(quantity)
                                                            ))
                                                            .color(item_category_color(
                                                                &item.category,
                                                            )),
                                                        )
                                                    },
                                                );
                                            });
                                        }
                                    }
                                });
                            if let Some(source) = stash_response
                                .response
                                .dnd_release_payload::<InventoryDragSource>()
                            {
                                action = inventory_drop_action(
                                    *source,
                                    InventoryDropTarget::Nearby,
                                );
                            }
                            paint_inventory_drop_target(
                                ui,
                                &stash_response.response,
                                InventoryDropTarget::Nearby,
                            );
                            for storage in &nearby_storages {
                                let storage_response = egui::Frame::group(ui.style()).show(ui, |ui| {
                                    ui.heading(format!(
                                        "{} ({:.1} m)",
                                        storage.name, storage.distance_meters
                                    ));
                                    ui.label(format!(
                                        "{:.1} / {:.0} kg",
                                        storage.current_weight_kg, storage.capacity_kg
                                    ));
                                    if storage.items.is_empty() {
                                        ui.weak("Empty. Drag items here to store them.");
                                    }
                                    for (item, quantity) in &storage.items {
                                        ui.dnd_drag_source(
                                            egui::Id::new((
                                                "mtt_game3d_container_item",
                                                storage.entity,
                                                item.id,
                                            )),
                                            InventoryDragSource::ContainerStored(
                                                storage.entity,
                                                item.id,
                                            ),
                                            |ui| {
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{} x{} ({:.1} kg)",
                                                        item.name,
                                                        quantity,
                                                        item.weight_kg * f64::from(*quantity)
                                                    ))
                                                    .color(item_category_color(&item.category)),
                                                )
                                            },
                                        );
                                    }
                                });
                                if let Some(source) = storage_response
                                    .response
                                    .dnd_release_payload::<InventoryDragSource>()
                                {
                                    action = inventory_drop_action(
                                        *source,
                                        InventoryDropTarget::Container(storage.entity),
                                    );
                                }
                                paint_inventory_drop_target(
                                    ui,
                                    &storage_response.response,
                                    InventoryDropTarget::Container(storage.entity),
                                );
                            }
                            ui.separator();
                            ui.heading("Item catalogue");
                            ui.weak("Drag an item to your inventory or an active slot to pick it up.");
                            if let Some(catalog) = catalog.as_deref() {
                                let mut items = catalog.entries.iter().collect::<Vec<_>>();
                                items.sort_by(|left, right| {
                                    left.name
                                        .to_lowercase()
                                        .cmp(&right.name.to_lowercase())
                                });
                                for item in items {
                                    ui.horizontal(|ui| {
                                        ui.dnd_drag_source(
                                            egui::Id::new((
                                                "mtt_game3d_nearby_catalog_item",
                                                item.id,
                                            )),
                                            InventoryDragSource::NearbyCatalog(item.id),
                                            |ui| {
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{} ({:.1} kg) · {}",
                                                        item.name,
                                                        item.weight_kg,
                                                        item.category.replace('_', " ")
                                                    ))
                                                    .color(item_category_color(&item.category)),
                                                )
                                            },
                                        );
                                    });
                                }
                            } else {
                                ui.label("No item catalogue loaded.");
                            }
                        });
                });
            });
            if let Some(status) = menu.status.as_deref() {
                ui.separator();
                ui.label(status);
            }
        });

    menu.open = open;

    if let Some(action) = action {
        if let Some((_, mut inventory)) = players.iter_mut().next() {
            let result = match action {
                InventoryAction::PickUp(item_id) => catalog
                    .as_deref()
                    .ok_or_else(|| "Item catalogue is unavailable".to_string())
                    .and_then(|catalog| inventory.add(catalog, item_id, 1))
                    .map(|()| "Picked up 1 item.".to_string()),
                InventoryAction::PickUpToActive(item_id, slot) => catalog
                    .as_deref()
                    .ok_or_else(|| "Item catalogue is unavailable".to_string())
                    .and_then(|catalog| pick_up_to_active(&mut inventory, catalog, item_id, slot))
                    .map(|()| format!("Picked up 1 item into active slot {}.", slot + 1)),
                InventoryAction::TransferFromNearby(item_id) => catalog
                    .as_deref()
                    .ok_or_else(|| "Item catalogue is unavailable".to_string())
                    .and_then(|catalog| {
                        transfer_from_nearby(&mut inventory, &mut nearby, catalog, item_id)
                    })
                    .map(|()| "Moved 1 item from the nearby stash.".to_string()),
                InventoryAction::TransferFromNearbyToActive(item_id, slot) => catalog
                    .as_deref()
                    .ok_or_else(|| "Item catalogue is unavailable".to_string())
                    .and_then(|catalog| {
                        transfer_from_nearby_to_active(
                            &mut inventory,
                            &mut nearby,
                            catalog,
                            item_id,
                            slot,
                        )
                    })
                    .map(|()| format!("Moved 1 item to active slot {}.", slot + 1)),
                InventoryAction::TransferToNearbyStorage(item_id) => {
                    transfer_player_storage_to_nearby(&mut inventory, &mut nearby, item_id)
                        .map(|()| "Moved 1 item to the nearby stash.".to_string())
                }
                InventoryAction::TransferActiveToNearby(slot) => {
                    transfer_active_to_nearby(&mut inventory, &mut nearby, slot)
                        .map(|()| "Moved 1 active item to the nearby stash.".to_string())
                }
                InventoryAction::TransferFromContainer(container, item_id) => catalog
                    .as_deref()
                    .ok_or_else(|| "Item catalogue is unavailable".to_string())
                    .and_then(|catalog| {
                        storage_containers
                            .get_mut(container)
                            .map_err(|_| "That storage container is no longer nearby.".to_string())
                            .and_then(|(_, _, _, mut container)| {
                                transfer_from_container(
                                    &mut inventory,
                                    &mut container,
                                    catalog,
                                    item_id,
                                )
                            })
                    })
                    .map(|()| "Moved 1 item from the storage container.".to_string()),
                InventoryAction::TransferFromContainerToActive(container, item_id, slot) => catalog
                    .as_deref()
                    .ok_or_else(|| "Item catalogue is unavailable".to_string())
                    .and_then(|catalog| {
                        storage_containers
                            .get_mut(container)
                            .map_err(|_| "That storage container is no longer nearby.".to_string())
                            .and_then(|(_, _, _, mut container)| {
                                transfer_from_container_to_active(
                                    &mut inventory,
                                    &mut container,
                                    catalog,
                                    item_id,
                                    slot,
                                )
                            })
                    })
                    .map(|()| format!("Moved 1 item to active slot {}.", slot + 1)),
                InventoryAction::TransferToContainer(container, item_id) => catalog
                    .as_deref()
                    .ok_or_else(|| "Item catalogue is unavailable".to_string())
                    .and_then(|catalog| {
                        storage_containers
                            .get_mut(container)
                            .map_err(|_| "That storage container is no longer nearby.".to_string())
                            .and_then(|(_, _, _, mut container)| {
                                transfer_player_storage_to_container(
                                    &mut inventory,
                                    &mut container,
                                    catalog,
                                    item_id,
                                )
                            })
                    })
                    .map(|()| "Moved 1 item into the storage container.".to_string()),
                InventoryAction::TransferActiveToContainer(container, slot) => catalog
                    .as_deref()
                    .ok_or_else(|| "Item catalogue is unavailable".to_string())
                    .and_then(|catalog| {
                        storage_containers
                            .get_mut(container)
                            .map_err(|_| "That storage container is no longer nearby.".to_string())
                            .and_then(|(_, _, _, mut container)| {
                                transfer_active_to_container(
                                    &mut inventory,
                                    &mut container,
                                    catalog,
                                    slot,
                                )
                            })
                    })
                    .map(|()| "Moved 1 active item into the storage container.".to_string()),
                InventoryAction::MoveToActive(item_id, slot) => {
                    Ok(if inventory.move_to_active(item_id, slot) {
                        "Moved 1 item to an active slot."
                    } else {
                        "That slot is occupied or the item is unavailable."
                    }
                    .to_string())
                }
                InventoryAction::MoveToStorage(slot) => Ok(if inventory.move_to_storage(slot) {
                    "Moved 1 item to general inventory."
                } else {
                    "That active slot is empty or full."
                }
                .to_string()),
                InventoryAction::MoveActiveToActive(source, target) => {
                    move_active_to_active(&mut inventory, source, target)
                        .map(|()| format!("Moved 1 item to active slot {}.", target + 1))
                }
                InventoryAction::DropFromStorage(item_id) => {
                    Ok(if inventory.drop_from_storage(item_id) {
                        "Dropped 1 item from general inventory."
                    } else {
                        "That item is unavailable."
                    }
                    .to_string())
                }
                InventoryAction::DropFromActive(slot) => Ok(if inventory.drop_from_active(slot) {
                    "Dropped 1 active item."
                } else {
                    "That active slot is empty."
                }
                .to_string()),
            };
            menu.status = Some(result.unwrap_or_else(|error| error));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> ItemCatalog {
        parse_item_catalog(
            "<items>\
                <item><item_name>bread</item_name><item_id>1</item_id><weight>0.5</weight><category>food</category></item>\
                <item><item_name>tyre</item_name><item_id>2</item_id><weight>12</weight><category>vehicle_part</category></item>\
            </items>",
        )
    }

    #[test]
    fn parses_game3d_catalog_and_skips_invalid_rows() {
        let catalog = parse_item_catalog(
            "<items>\
                <item><item_name>bread</item_name><item_id>1</item_id><weight>0.5</weight></item>\
                <item><item_name>missing weight</item_name><item_id>2</item_id></item>\
                <item><item_id>3</item_id><weight>1</weight></item>\
            </items>",
        );
        assert_eq!(catalog.entries.len(), 1);
        assert_eq!(catalog.get(1).unwrap().weight_kg, 0.5);
        assert_eq!(catalog.get(1).unwrap().category, "other");
        assert!(catalog.get(2).is_none());
    }

    #[test]
    fn parses_world_interaction_settings_with_safe_defaults() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Placed item</item_name><item_id>1</item_id><weight>2</weight>
                    <placement_model>3D/misc/placed.glb</placement_model>
                    <hold_mass_kg>3</hold_mass_kg><hold_break_force_n>800</hold_break_force_n>
                </item>
                <item><item_name>Not holdable</item_name><item_id>2</item_id><weight>1</weight>
                    <placement_model>3D/misc/fixed.glb</placement_model><holdable>false</holdable>
                    <hold_mass_kg>0</hold_mass_kg>
                    <hold_break_force_n>0</hold_break_force_n>
                </item>
            </items>"#,
        );
        let placed = catalog.get(1).unwrap();
        assert!(placed.holdable);
        assert_eq!(placed.hold_mass_kg, 3.0);
        assert_eq!(placed.hold_break_force_n, 800.0);

        let fixed = catalog.get(2).unwrap();
        assert!(!fixed.holdable);
        assert_eq!(fixed.hold_mass_kg, 1.0);
        assert_eq!(fixed.hold_break_force_n, 2_000.0);
    }

    #[test]
    fn openable_items_configure_a_hinge_without_becoming_holdable() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Door</item_name><item_id>9017</item_id><weight>25</weight>
                    <placement_model>3D/misc/door.glb</placement_model><holdable>false</holdable>
                    <openable_node>door</openable_node><openable_rotation_axis>y</openable_rotation_axis>
                    <openable_min_angle_degrees>-90</openable_min_angle_degrees>
                    <openable_max_angle_degrees>90</openable_max_angle_degrees>
                    <openable_drag_degrees_per_pixel>0.5</openable_drag_degrees_per_pixel>
                    <radial_options><option id="place" label="Place Door"/></radial_options>
                </item>
            </items>"#,
        );
        let door = catalog.get(9017).unwrap();
        assert!(!door.holdable);
        assert_eq!(door.openable_node.as_deref(), Some("door"));
        assert_eq!(door.openable_rotation_axis.as_deref(), Some("y"));
        assert_eq!(door.openable_min_angle_degrees, Some(-90.0));
        assert_eq!(door.openable_max_angle_degrees, Some(90.0));
        assert_eq!(door.openable_drag_degrees_per_pixel, Some(0.5));
        assert_eq!(
            catalog.radial_options(9017),
            &[ItemRadialOption {
                id: "place".to_string(),
                label: "Place Door".to_string(),
            }]
        );
    }

    #[test]
    fn openable_items_reject_zero_drag_sensitivity() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Door</item_name><item_id>9017</item_id><weight>25</weight>
                    <openable_node>door</openable_node><openable_rotation_axis>y</openable_rotation_axis>
                    <openable_min_angle_degrees>-90</openable_min_angle_degrees>
                    <openable_max_angle_degrees>90</openable_max_angle_degrees>
                    <openable_drag_degrees_per_pixel>0</openable_drag_degrees_per_pixel>
                </item>
            </items>"#,
        );
        let door = catalog.get(9017).unwrap();
        assert_eq!(door.openable_node, None);
        assert_eq!(door.openable_drag_degrees_per_pixel, None);
    }

    #[test]
    fn car_battery_item_defines_capacity_and_placement_action() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Car Battery</item_name><item_id>9015</item_id>
                    <weight>18</weight><category>tool</category>
                    <battery_capacity_ah>100</battery_capacity_ah>
                    <placement_model>3D/misc/car_battery.glb</placement_model>
                    <hold_collider_box size_x="0.22" size_y="0.22" size_z="0.35" offset_y="0.11"/>
                    <radial_options><option id="place" label="Place Car Battery"/></radial_options>
                </item>
            </items>"#,
        );
        let battery = catalog.get(crate::electrical::CAR_BATTERY_ITEM_ID).unwrap();
        assert_eq!(battery.battery_capacity_ah, Some(100.0));
        assert_eq!(
            battery.placement_model.as_deref(),
            Some("3D/misc/car_battery.glb")
        );
        assert_eq!(
            battery.hold_collider_box,
            Some(HoldColliderBox {
                size_m: Vec3::new(0.22, 0.22, 0.35),
                offset_m: Vec3::new(0.0, 0.11, 0.0),
            })
        );
        assert_eq!(catalog.radial_options(battery.id)[0].id, "place");
    }

    #[test]
    fn solar_panel_item_defines_daylight_output_and_placement_action() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Medium Solar Panel</item_name><item_id>9016</item_id>
                    <weight>25</weight><category>tool</category>
                    <solar_output_ah_per_game_hour>2.0</solar_output_ah_per_game_hour>
                    <placement_model>3D/misc/solar_panel.glb</placement_model>
                    <radial_options><option id="place" label="Place Solar Panel"/></radial_options>
                </item>
            </items>"#,
        );
        let panel = catalog.get(crate::electrical::SOLAR_PANEL_ITEM_ID).unwrap();
        assert_eq!(panel.solar_output_ah_per_game_hour, Some(2.0));
        assert_eq!(
            panel.placement_model.as_deref(),
            Some("3D/misc/solar_panel.glb")
        );
        assert_eq!(catalog.radial_options(panel.id)[0].id, "place");
    }

    #[test]
    fn paper_receipt_is_usable_carryable_and_storable() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Paper Receipt</item_name><item_id>9010</item_id>
                    <weight>0</weight><category>document</category>
                    <radial_options><option id="view_receipt" label="View Receipt"/></radial_options>
                </item>
                <item><item_name>Storage Container</item_name><item_id>9007</item_id>
                    <weight>1</weight><storage_capacity_kg>10</storage_capacity_kg></item>
            </items>"#,
        );
        let receipt = catalog.get(PAPER_RECEIPT_ITEM_ID).unwrap();
        assert_eq!(
            catalog.radial_options(receipt.id)[0].id,
            VIEW_RECEIPT_ACTION
        );

        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, PAPER_RECEIPT_ITEM_ID, 2).unwrap();
        assert!(inventory.move_to_active(PAPER_RECEIPT_ITEM_ID, 0));
        assert_eq!(inventory.total_weight_kg(&catalog), 0.0);

        let mut container = StorageContainerInventory::new(9007, 10.0);
        transfer_active_to_container(&mut inventory, &mut container, &catalog, 0).unwrap();
        transfer_player_storage_to_container(
            &mut inventory,
            &mut container,
            &catalog,
            PAPER_RECEIPT_ITEM_ID,
        )
        .unwrap();
        assert_eq!(container.items().collect::<Vec<_>>(), vec![(9010, 2)]);
    }

    #[test]
    fn item_categories_drive_case_insensitive_search_and_type_colours() {
        let catalog = catalog();
        let bread = catalog.get(1).unwrap();
        assert!(item_matches_search(bread, "BREAD"));
        assert!(item_matches_search(bread, "FOOD"));
        assert!(!item_matches_search(bread, "tool"));
        assert_ne!(item_category_color("food"), item_category_color("tool"));
        assert_ne!(item_category_color("tool"), item_category_color("weapon"));
        assert_eq!(item_category_color("unknown"), item_category_color("other"));
    }

    #[test]
    fn inventory_drag_targets_cover_storage_active_slots_and_nearby_stash() {
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::NearbyCatalog(1),
                InventoryDropTarget::PlayerStorage
            ),
            Some(InventoryAction::PickUp(1))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::NearbyStored(2),
                InventoryDropTarget::PlayerStorage
            ),
            Some(InventoryAction::TransferFromNearby(2))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::PlayerActive(4),
                InventoryDropTarget::PlayerStorage
            ),
            Some(InventoryAction::MoveToStorage(4))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::PlayerStored(3),
                InventoryDropTarget::PlayerActive(1)
            ),
            Some(InventoryAction::MoveToActive(3, 1))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::NearbyCatalog(5),
                InventoryDropTarget::PlayerActive(2)
            ),
            Some(InventoryAction::PickUpToActive(5, 2))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::NearbyStored(6),
                InventoryDropTarget::PlayerActive(3)
            ),
            Some(InventoryAction::TransferFromNearbyToActive(6, 3))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::PlayerActive(0),
                InventoryDropTarget::PlayerActive(4)
            ),
            Some(InventoryAction::MoveActiveToActive(0, 4))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::PlayerActive(4),
                InventoryDropTarget::PlayerActive(4)
            ),
            None
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::PlayerStored(3),
                InventoryDropTarget::Nearby
            ),
            Some(InventoryAction::TransferToNearbyStorage(3))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::PlayerActive(4),
                InventoryDropTarget::Nearby
            ),
            Some(InventoryAction::TransferActiveToNearby(4))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::NearbyCatalog(1),
                InventoryDropTarget::Nearby
            ),
            None
        );
        let container = Entity::from_bits(42);
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::PlayerActive(1),
                InventoryDropTarget::Container(container)
            ),
            Some(InventoryAction::TransferActiveToContainer(container, 1))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::ContainerStored(container, 2),
                InventoryDropTarget::PlayerStorage
            ),
            Some(InventoryAction::TransferFromContainer(container, 2))
        );
        assert_eq!(
            inventory_drop_action(
                InventoryDragSource::ContainerStored(container, 2),
                InventoryDropTarget::PlayerActive(3)
            ),
            Some(InventoryAction::TransferFromContainerToActive(
                container, 2, 3
            ))
        );
    }

    #[test]
    fn dragging_between_active_slots_moves_one_item_and_rejects_different_items() {
        let catalog = catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 1, 3).unwrap();
        assert!(inventory.move_to_active(1, 0));
        assert!(inventory.move_to_active(1, 1));

        move_active_to_active(&mut inventory, 1, 0).unwrap();

        assert!(inventory.active_slots()[1].is_none());
        assert_eq!(inventory.active_slots()[0].as_ref().unwrap().quantity, 2);
        assert_eq!(inventory.stored.get(&1), Some(&1));
        assert_eq!(inventory.total_weight_kg(&catalog), 1.5);

        inventory.add(&catalog, 2, 1).unwrap();
        assert!(inventory.move_to_active(2, 2));
        assert!(move_active_to_active(&mut inventory, 0, 2).is_err());
        assert_eq!(inventory.active_slots()[0].as_ref().unwrap().quantity, 2);
        assert_eq!(inventory.active_slots()[2].as_ref().unwrap().item_id, 2);
    }

    #[test]
    fn nearby_items_can_be_dragged_directly_to_active_slots() {
        let catalog = catalog();
        let mut inventory = PlayerInventory {
            max_weight_kg: 1.0,
            ..Default::default()
        };
        let mut nearby = NearbyInventory::default();
        pick_up_to_active(&mut inventory, &catalog, 1, 0).unwrap();
        assert_eq!(inventory.active_slots()[0].as_ref().unwrap().quantity, 1);
        assert!(inventory.stored.is_empty());

        nearby.add(1, 1);
        transfer_from_nearby_to_active(&mut inventory, &mut nearby, &catalog, 1, 0).unwrap();
        assert_eq!(inventory.active_slots()[0].as_ref().unwrap().quantity, 2);
        assert!(nearby.items.is_empty());

        nearby.add(2, 1);
        assert!(
            transfer_from_nearby_to_active(&mut inventory, &mut nearby, &catalog, 2, 1).is_err()
        );
        assert_eq!(nearby.items.get(&2), Some(&1));
        assert!(inventory.active_slots()[1].is_none());
    }

    #[test]
    fn storage_container_transfers_enforce_weight_without_losing_items() {
        let catalog = catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 1, 2).unwrap();
        inventory.add(&catalog, 2, 1).unwrap();
        let mut container = StorageContainerInventory::new(9007, 1.0);

        transfer_player_storage_to_container(&mut inventory, &mut container, &catalog, 1).unwrap();
        assert_eq!(container.weight_kg(&catalog), 0.5);
        assert!(
            transfer_player_storage_to_container(&mut inventory, &mut container, &catalog, 2)
                .is_err()
        );
        assert_eq!(inventory.stored.get(&2), Some(&1));

        transfer_from_container_to_active(&mut inventory, &mut container, &catalog, 1, 0).unwrap();
        assert!(container.is_empty());
        assert_eq!(inventory.active_slots()[0].as_ref().unwrap().item_id, 1);
        transfer_active_to_container(&mut inventory, &mut container, &catalog, 0).unwrap();
        assert_eq!(container.weight_kg(&catalog), 0.5);
        assert!(
            transfer_player_storage_to_container(&mut inventory, &mut container, &catalog, 2)
                .is_err()
        );
        assert_eq!(inventory.stored.get(&2), Some(&1));
    }

    #[test]
    fn parses_item_radial_options_and_skips_invalid_or_duplicate_entries() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>bread</item_name><item_id>1</item_id><weight>0.5</weight>
                    <radial_options>
                        <option id="eat" label="Eat"/>
                        <option id="eat" label="Eat again"/>
                        <option id="" label="Missing id"/>
                        <option id="discard" label="Discard"/>
                    </radial_options>
                </item>
            </items>"#,
        );
        assert_eq!(
            catalog.radial_options(1).to_vec(),
            vec![
                ItemRadialOption {
                    id: "eat".to_string(),
                    label: "Eat".to_string(),
                },
                ItemRadialOption {
                    id: "discard".to_string(),
                    label: "Discard".to_string(),
                },
            ]
        );
    }

    #[test]
    fn map_device_radial_options_follow_equipment_state() {
        let mut options = vec![
            ItemRadialOption {
                id: EQUIP_MAP_DEVICE_ACTION.to_string(),
                label: "Equip Map Device".to_string(),
            },
            ItemRadialOption {
                id: ADJUST_MAP_SETTINGS_ACTION.to_string(),
                label: "Adjust Settings".to_string(),
            },
        ];

        update_map_device_radial_option(&mut options, true, false);
        assert_eq!(
            options,
            vec![ItemRadialOption {
                id: EQUIP_MAP_DEVICE_ACTION.to_string(),
                label: "Equip Map Device".to_string(),
            }]
        );

        update_map_device_radial_option(&mut options, true, true);
        assert_eq!(
            options,
            vec![
                ItemRadialOption {
                    id: UNEQUIP_MAP_DEVICE_ACTION.to_string(),
                    label: "Unequip Map Device".to_string(),
                },
                ItemRadialOption {
                    id: ADJUST_MAP_SETTINGS_ACTION.to_string(),
                    label: "Adjust Settings".to_string(),
                },
            ]
        );

        update_map_device_radial_option(&mut options, false, false);
        assert_eq!(options.len(), 2);
    }

    #[test]
    fn loads_weights_from_the_repository_item_catalog() {
        let path = discover_items_xml().expect("repository data/items.xml");
        let xml = std::fs::read_to_string(path).expect("read item catalog");
        let catalog = parse_item_catalog(&xml);
        assert!(catalog.entries.len() >= 20);
        assert_eq!(catalog.get(1).unwrap().weight_kg, 0.5);
        let total_station = catalog.get(9003).expect("total station item");
        assert_eq!(
            total_station.placement_model.as_deref(),
            Some("3D/misc/mtt_total_station_improved2_with_seperate_head_parts.glb")
        );
        let battery = catalog
            .get(crate::electrical::CAR_BATTERY_ITEM_ID)
            .expect("car battery item");
        assert!(battery.hold_collider_box.is_some());
        assert_eq!(
            total_station.placement_adjustable_node.as_deref(),
            Some("total_station_sensor_and_optical_housing")
        );
        assert_eq!(total_station.placement_max_tilt_degrees, Some(15.0));
        assert!(!total_station.placement_autolevel);
        assert_eq!(
            total_station.placement_rotating_node.as_deref(),
            Some("total_station_alidade_frame")
        );
        assert_eq!(catalog.radial_options(9003)[0].id, "place");
        assert_eq!(total_station.radial_controls.len(), 2);

        let prism_pole = catalog.get(9004).expect("prism pole item");
        assert_eq!(
            prism_pole.placement_model.as_deref(),
            Some("3D/misc/mtt_survey_prism_pole1.glb")
        );
        assert_eq!(prism_pole.placement_height_default_meters, Some(2.0));
        assert_eq!(prism_pole.placement_height_min_meters, Some(1.0));
        assert_eq!(prism_pole.placement_height_max_meters, Some(3.0));
        assert_eq!(prism_pole.placement_height_step_meters, Some(0.01));
        assert!(!prism_pole.placement_autolevel);
        assert_eq!(
            prism_pole.placement_height_action_label.as_deref(),
            Some("Adjust Prism Pole")
        );
        assert_eq!(catalog.radial_options(9004)[0].id, "place");

        let surveyor_peg = catalog.get(9005).expect("surveyor peg item");
        assert_eq!(
            surveyor_peg.placement_model.as_deref(),
            Some("3D/misc/mtt_surveyer_peg_1.glb")
        );
        assert!(surveyor_peg.placement_allow_movement);
        assert!(surveyor_peg.placement_repeat);
        assert_eq!(catalog.radial_options(9005)[0].label, "Place Surveyor Pegs");
        let walkie_talkie = catalog.get(9006).expect("walkie talkie item");
        assert_eq!(
            walkie_talkie.placement_model.as_deref(),
            Some("3D/misc/mtt_walkie_talkie1.glb")
        );
        assert_eq!(
            catalog.radial_options(9006)[0].label,
            "Turn On Walkie Talkie"
        );
        let storage_container = catalog.get(9007).expect("storage container item");
        assert_eq!(
            storage_container.placement_model.as_deref(),
            Some("3D/misc/mtt_storage_crate_military_green1.glb")
        );
        assert_eq!(storage_container.storage_capacity_kg, Some(150.0));
        assert!(storage_container.placement_autolevel);
        assert!(storage_container.placement_allow_movement);
        assert_eq!(
            catalog.radial_options(9007)[0].label,
            "Place Storage Container"
        );
        let oil_barrel = catalog.get(9018).expect("oil barrel item");
        assert_eq!(
            oil_barrel.placement_model.as_deref(),
            Some("3D/misc/mtt_oil_barrel1.glb")
        );
        assert_eq!(oil_barrel.liquid_capacity_liters, Some(200.0));
        assert_eq!(oil_barrel.hold_mass_kg, 15.0);
        assert_eq!(catalog.radial_options(9018)[0].label, "Place Oil Barrel");
        let fuel_bowser = catalog.get(9019).expect("fuel bowser item");
        assert_eq!(
            fuel_bowser.placement_model.as_deref(),
            Some("3D/misc/mtt_fuel_bowser_old_1.glb")
        );
        let fuel_bowser = fuel_bowser.fuel_bowser.as_ref().expect("fuel bowser setup");
        assert_eq!(fuel_bowser.nozzle_node, "fuel_nozzle");
        assert_eq!(fuel_bowser.nozzle_end_node, "fuel_pump_nozzle_end.001");
        assert_eq!(
            fuel_bowser.nozzle_hose_in_node,
            "fuel_pump_nozzle_hose_in_point"
        );
        assert_eq!(fuel_bowser.hose_start_node, "fuel_hose_start_point");
        assert_eq!(fuel_bowser.fuel_type, "petrol");
        assert_eq!(fuel_bowser.flow_rate_liters_per_minute, 50.0);
        assert_eq!(fuel_bowser.price_per_liter, 2.0);
        let depot_bowser = catalog
            .get(9020)
            .and_then(|item| item.fuel_bowser.as_ref())
            .expect("pickup depot diesel bowser settings");
        assert_eq!(depot_bowser.nozzle_node, "fuel_nozzle");
        assert_eq!(depot_bowser.nozzle_end_node, "fuel_pump_nozzle_end.001");
        assert_eq!(
            depot_bowser.nozzle_hose_in_node,
            "fuel_pump_nozzle_hose_in_point"
        );
        assert_eq!(depot_bowser.hose_start_node, "fuel_hose_start_point");
        assert_eq!(depot_bowser.fuel_type, "diesel");
        assert_eq!(depot_bowser.flow_rate_liters_per_minute, 50.0);
        assert_eq!(depot_bowser.price_per_liter, 2.0);
        let extinguisher = catalog
            .get(FIRE_EXTINGUISHER_ITEM_ID)
            .expect("fire extinguisher");
        assert_eq!(
            extinguisher.placement_model.as_deref(),
            Some("3D/misc/mtt_fire_extinguisher1.glb")
        );
        assert_eq!(
            catalog.radial_options(FIRE_EXTINGUISHER_ITEM_ID),
            &[
                ItemRadialOption {
                    id: "place".to_string(),
                    label: "Put Down".to_string()
                },
                ItemRadialOption {
                    id: EQUIP_EXTINGUISHER_ACTION.to_string(),
                    label: "Equip Fire Extinguisher".to_string()
                }
            ]
        );
        let mut extinguisher_options = catalog.radial_options(FIRE_EXTINGUISHER_ITEM_ID).to_vec();
        update_extinguisher_radial_option(&mut extinguisher_options, true);
        assert_eq!(
            extinguisher_options.last(),
            Some(&ItemRadialOption {
                id: UNEQUIP_EXTINGUISHER_ACTION.to_string(),
                label: "Unequip Fire Extinguisher".to_string()
            })
        );
        assert!(extinguisher_options
            .iter()
            .all(|option| option.id != EQUIP_EXTINGUISHER_ACTION));

        let lighter = catalog.get(9009).expect("lighter");
        assert_eq!(
            lighter.placement_model.as_deref(),
            Some("3D/misc/mtt_canister_lighter_1.glb")
        );
        assert_eq!(catalog.radial_options(9009)[0].label, "Put Down");
        let receipt = catalog.get(PAPER_RECEIPT_ITEM_ID).expect("paper receipt");
        assert_eq!(receipt.weight_kg, 0.0);
        assert_eq!(
            catalog.radial_options(PAPER_RECEIPT_ITEM_ID)[0].id,
            VIEW_RECEIPT_ACTION
        );
        let wire_cable = catalog.get(9011).expect("wire cable");
        assert_eq!(catalog.radial_options(wire_cable.id)[0].id, "place_wire");
        assert_eq!(wire_cable.radial_controls.len(), 2);
        let wire_remover = catalog.get(9012).expect("wire remover");
        assert_eq!(
            catalog.radial_options(wire_remover.id)[0].id,
            EQUIP_WIRE_REMOVER_ACTION
        );
        let mut remover_options = catalog.radial_options(wire_remover.id).to_vec();
        update_wire_remover_radial_option(&mut remover_options, true);
        assert_eq!(
            remover_options.last(),
            Some(&ItemRadialOption {
                id: UNEQUIP_WIRE_REMOVER_ACTION.to_string(),
                label: "Unequip Wire Remover".to_string()
            })
        );
        assert!(remover_options
            .iter()
            .all(|option| option.id != EQUIP_WIRE_REMOVER_ACTION));
        let drone = catalog
            .get(GENERIC_DRONE_ITEM_ID)
            .expect("generic drone item");
        assert!(drone.holdable);
        assert_eq!(drone.hold_mass_kg, 2.5);
        assert_eq!(drone.name, "Generic Drone");
        assert_eq!(
            drone.placement_model.as_deref(),
            Some("3D/misc/mtt_drone_generic_1.glb")
        );
        assert_eq!(
            catalog.radial_options(GENERIC_DRONE_ITEM_ID)[0].label,
            "Use Drone"
        );
        assert_eq!(
            placed_tool_adjustment_option(prism_pole).unwrap().label,
            "Adjust Prism Pole"
        );
    }

    #[test]
    fn invalid_placed_height_settings_are_ignored() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Bad Pole</item_name><item_id>9004</item_id><weight>2</weight>
                    <placement_height_default_meters>2</placement_height_default_meters>
                    <placement_height_min_meters>3</placement_height_min_meters>
                    <placement_height_max_meters>1</placement_height_max_meters>
                    <placement_height_step_meters>0.01</placement_height_step_meters>
                    <placement_height_action_label>Edit Height</placement_height_action_label>
                </item>
            </items>"#,
        );

        let pole = catalog.get(9004).unwrap();
        assert!(placed_tool_adjustment_option(pole).is_none());
    }

    #[test]
    fn active_transfers_preserve_weight_and_stored_quantities() {
        let catalog = catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 1, 2).unwrap();
        let before = inventory.total_weight_kg(&catalog);
        assert!(inventory.move_to_active(1, 0));
        assert_eq!(inventory.stored.get(&1), Some(&1));
        assert_eq!(inventory.active[0].as_ref().unwrap().quantity, 1);
        assert!(inventory.move_to_storage(0));
        assert_eq!(inventory.stored.get(&1), Some(&2));
        assert!(inventory.active[0].is_none());
        assert_eq!(inventory.total_weight_kg(&catalog), before);
    }

    #[test]
    fn inventory_save_round_trip_preserves_storage_and_active_slots() {
        let catalog = catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 1, 3).unwrap();
        inventory.add(&catalog, 2, 1).unwrap();
        assert!(inventory.move_to_active(1, 2));
        let saved = inventory.save_state();
        let mut restored = PlayerInventory::default();

        restored.load_state(&catalog, &saved).unwrap();

        assert_eq!(
            restored.general_items().collect::<Vec<_>>(),
            vec![(1, 2), (2, 1)]
        );
        assert_eq!(
            restored.active_slots()[2],
            Some(ActiveItemStack {
                item_id: 1,
                quantity: 1,
            })
        );
        assert_eq!(
            restored.total_weight_kg(&catalog),
            inventory.total_weight_kg(&catalog)
        );
    }

    #[test]
    fn placing_and_picking_up_an_item_updates_its_inventory_state() {
        let catalog = catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 1, 1).unwrap();
        assert!(inventory.move_to_active(1, 0));

        inventory.place_from_active(0, 1).unwrap();

        assert!(inventory.active_slots()[0].is_none());
        assert_eq!(inventory.placed_items().collect::<Vec<_>>(), vec![(1, 1)]);
        assert_eq!(inventory.item_type_count(), 1);
        assert_eq!(inventory.total_weight_kg(&catalog), 0.0);

        inventory.pick_up_placed(&catalog, 1).unwrap();

        assert!(inventory.placed_items().next().is_none());
        assert_eq!(inventory.general_items().collect::<Vec<_>>(), vec![(1, 1)]);
        assert_eq!(inventory.total_weight_kg(&catalog), 0.5);
    }

    #[test]
    fn placed_items_return_to_storage_when_a_save_is_loaded() {
        let catalog = catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 1, 1).unwrap();
        assert!(inventory.move_to_active(1, 0));
        inventory.place_from_active(0, 1).unwrap();

        let mut restored = PlayerInventory::default();
        restored
            .load_state(&catalog, &inventory.save_state())
            .unwrap();

        assert_eq!(restored.general_items().collect::<Vec<_>>(), vec![(1, 1)]);
        assert!(restored.placed_items().next().is_none());
    }

    #[test]
    fn radial_pickup_target_selects_nearest_placed_tool_in_range() {
        let mut world = World::new();
        let farther = world.spawn_empty().id();
        let nearer = world.spawn_empty().id();
        let out_of_range = world.spawn_empty().id();
        let player = world.spawn_empty().id();
        let another_player = world.spawn_empty().id();
        let other_owner_tool = world.spawn_empty().id();
        let selected = placed_tool_nearby(
            player,
            Vec3::ZERO,
            vec![
                (farther, Vec3::new(2.0, 0.0, 0.0), 9003, player),
                (nearer, Vec3::new(1.0, 0.0, 0.0), 9003, player),
                (out_of_range, Vec3::new(4.0, 0.0, 0.0), 9003, player),
                (
                    other_owner_tool,
                    Vec3::new(0.5, 0.0, 0.0),
                    9003,
                    another_player,
                ),
            ]
            .into_iter(),
        );

        assert_eq!(selected, Some((nearer, 9003)));
    }

    #[test]
    fn radial_activation_target_only_selects_owned_total_stations_in_range() {
        let mut world = World::new();
        let station = world.spawn_empty().id();
        let pole = world.spawn_empty().id();
        let far_station = world.spawn_empty().id();
        let other_owner_station = world.spawn_empty().id();
        let player = world.spawn_empty().id();
        let other_player = world.spawn_empty().id();
        let selected = placed_tool_nearby_for_item(
            player,
            Vec3::ZERO,
            TOTAL_STATION_ITEM_ID,
            vec![
                (
                    station,
                    Vec3::new(2.0, 0.0, 0.0),
                    TOTAL_STATION_ITEM_ID,
                    player,
                ),
                (pole, Vec3::new(0.5, 0.0, 0.0), 9004, player),
                (
                    far_station,
                    Vec3::new(PLACED_TOOL_PICKUP_RANGE + 0.1, 0.0, 0.0),
                    TOTAL_STATION_ITEM_ID,
                    player,
                ),
                (
                    other_owner_station,
                    Vec3::new(0.5, 0.0, 0.0),
                    TOTAL_STATION_ITEM_ID,
                    other_player,
                ),
            ]
            .into_iter(),
        );

        assert_eq!(selected, Some((station, TOTAL_STATION_ITEM_ID)));
    }

    #[test]
    fn radial_activation_target_only_selects_owned_drones_within_three_metres() {
        let mut world = World::new();
        let drone = world.spawn_empty().id();
        let far_drone = world.spawn_empty().id();
        let other_owner_drone = world.spawn_empty().id();
        let player = world.spawn_empty().id();
        let other_player = world.spawn_empty().id();
        let selected = placed_tool_nearby_for_item(
            player,
            Vec3::ZERO,
            GENERIC_DRONE_ITEM_ID,
            vec![
                (
                    drone,
                    Vec3::new(2.9, 0.0, 0.0),
                    GENERIC_DRONE_ITEM_ID,
                    player,
                ),
                (
                    far_drone,
                    Vec3::new(PLACED_TOOL_PICKUP_RANGE + 0.1, 0.0, 0.0),
                    GENERIC_DRONE_ITEM_ID,
                    player,
                ),
                (
                    other_owner_drone,
                    Vec3::new(0.5, 0.0, 0.0),
                    GENERIC_DRONE_ITEM_ID,
                    other_player,
                ),
            ]
            .into_iter(),
        );

        assert_eq!(selected, Some((drone, GENERIC_DRONE_ITEM_ID)));
    }

    #[test]
    fn inventory_save_provider_persists_nearby_stock_and_loads_legacy_player_data() {
        let catalog = catalog();
        let mut world = World::new();
        world.insert_resource(catalog.clone());
        let mut nearby = NearbyInventory::default();
        nearby.add(1, 2);
        world.insert_resource(nearby);
        let mut player_inventory = PlayerInventory::default();
        player_inventory.add(&catalog, 1, 1).unwrap();
        world.spawn((crate::player::Player, player_inventory));

        let saved = save_state(&world).unwrap();
        assert_eq!(saved["nearby"]["1"], 2);

        let mut restored_world = World::new();
        restored_world.insert_resource(catalog.clone());
        restored_world.insert_resource(NearbyInventory::default());
        let player = restored_world
            .spawn((crate::player::Player, PlayerInventory::default()))
            .id();
        load_state(&mut restored_world, &saved).unwrap();
        assert_eq!(
            restored_world
                .get_resource::<NearbyInventory>()
                .unwrap()
                .items
                .get(&1),
            Some(&2)
        );
        assert_eq!(
            restored_world
                .get::<PlayerInventory>(player)
                .unwrap()
                .general_items()
                .collect::<Vec<_>>(),
            vec![(1, 1)]
        );

        let legacy_player_state = PlayerInventory::default().save_state();
        load_state(&mut restored_world, &legacy_player_state).unwrap();
        assert!(restored_world
            .get_resource::<NearbyInventory>()
            .unwrap()
            .items
            .is_empty());
    }

    #[test]
    fn inventory_save_provider_restores_placed_tools_and_rotations() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Item</item_name><item_id>1</item_id><weight>2</weight></item>
                <item><item_name>Total Station</item_name><item_id>9003</item_id>
                    <weight>4</weight>
                    <placement_model>3D/misc/mtt_total_station_improved2_with_seperate_head_parts.glb</placement_model>
                </item>
                <item><item_name>Storage Container</item_name><item_id>9007</item_id>
                    <weight>10</weight><storage_capacity_kg>150</storage_capacity_kg>
                    <placement_model>3D/misc/mtt_storage_crate_military_green1.glb</placement_model>
                </item>
            </items>"#,
        );
        let mut source_world = World::new();
        source_world.insert_resource(catalog.clone());
        source_world.insert_resource(NearbyInventory::default());
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 9003, 1).unwrap();
        inventory.add(&catalog, 9007, 1).unwrap();
        inventory.add(&catalog, 1, 2).unwrap();
        assert!(inventory.move_to_active(9003, 0));
        assert!(inventory.move_to_active(9007, 1));
        assert!(inventory.move_to_active(1, 2));
        inventory.place_from_active(0, 9003).unwrap();
        inventory.place_from_active(1, 9007).unwrap();
        let player = source_world.spawn((crate::player::Player, inventory)).id();
        source_world.spawn((
            Transform::from_xyz(-3.0, 0.0, 8.0)
                .with_rotation(Quat::from_rotation_y(120.0_f32.to_radians())),
            PlacedToolProp {
                item_id: 9003,
                owner: player,
                rotation_degrees: 120.0,
                head_angle_degrees: 4.5,
            },
        ));
        let mut container = StorageContainerInventory::new(9007, 150.0);
        container.add_one(&catalog, 1).unwrap();
        source_world.spawn((
            Transform::from_xyz(12.0, 2.0, -4.0)
                .with_rotation(Quat::from_rotation_y(90.0_f32.to_radians())),
            PlacedToolProp {
                item_id: 9007,
                owner: player,
                rotation_degrees: 90.0,
                head_angle_degrees: 0.0,
            },
            container,
        ));
        let saved = save_state(&source_world).unwrap();

        let mut restored_app = App::new();
        restored_app
            .add_plugins(MinimalPlugins)
            .add_plugins(bevy::asset::AssetPlugin::default())
            .add_plugins(bevy::world_serialization::WorldSerializationPlugin);
        restored_app.world_mut().insert_resource(catalog.clone());
        restored_app
            .world_mut()
            .insert_resource(NearbyInventory::default());
        let restored_player = restored_app.world_mut().spawn(crate::player::Player).id();
        load_state(restored_app.world_mut(), &saved).unwrap();

        let (position, rotation, heading, contents) = restored_app
            .world()
            .iter_entities()
            .find_map(|entity| {
                let transform = entity.get::<Transform>()?;
                let placed = entity.get::<PlacedToolProp>()?;
                if placed.item_id != 9007 {
                    return None;
                }
                let storage = entity.get::<StorageContainerInventory>()?;
                Some((
                    transform.translation,
                    transform.rotation,
                    placed.rotation_degrees,
                    storage.items().collect::<Vec<_>>(),
                ))
            })
            .expect("storage container restored");
        assert_eq!(position, Vec3::new(12.0, 2.0, -4.0));
        assert!(rotation.abs_diff_eq(Quat::from_rotation_y(90.0_f32.to_radians()), 1e-5));
        assert_eq!(heading, 90.0);
        assert_eq!(contents, vec![(1, 1)]);
        let (station_position, station_rotation, station_heading, station_tilt) = restored_app
            .world()
            .iter_entities()
            .find_map(|entity| {
                let placed = entity.get::<PlacedToolProp>()?;
                if placed.item_id != 9003 {
                    return None;
                }
                let transform = entity.get::<Transform>()?;
                Some((
                    transform.translation,
                    transform.rotation,
                    placed.rotation_degrees,
                    placed.head_angle_degrees,
                ))
            })
            .expect("Total Station restored");
        assert_eq!(station_position, Vec3::new(-3.0, 0.0, 8.0));
        assert!(station_rotation.abs_diff_eq(Quat::from_rotation_y(120.0_f32.to_radians()), 1e-5));
        assert_eq!(station_heading, 120.0);
        assert_eq!(station_tilt, 4.5);
        assert_eq!(
            restored_app
                .world()
                .get::<PlayerInventory>(restored_player)
                .unwrap()
                .placed_items()
                .collect::<Vec<_>>(),
            vec![(9003, 1), (9007, 1)]
        );
        let restored_inventory = restored_app
            .world()
            .get::<PlayerInventory>(restored_player)
            .unwrap();
        assert_eq!(
            restored_inventory.general_items().collect::<Vec<_>>(),
            vec![(1, 1)]
        );
        assert_eq!(
            restored_inventory.active_slots()[2],
            Some(ActiveItemStack {
                item_id: 1,
                quantity: 1,
            })
        );
    }

    #[test]
    fn active_items_count_toward_capacity_and_slots_are_protected() {
        let catalog = catalog();
        let mut inventory = PlayerInventory {
            max_weight_kg: 1.0,
            ..Default::default()
        };
        inventory.add(&catalog, 1, 2).unwrap();
        assert!(inventory.move_to_active(1, 0));
        assert!(inventory.add(&catalog, 1, 1).is_err());
        assert!(!inventory.move_to_active(1, 5));
        assert!(!inventory.move_to_active(2, 0));
        assert_eq!(inventory.stored.get(&1), Some(&1));
        assert_eq!(inventory.active[0].as_ref().unwrap().item_id, 1);
        assert_eq!(inventory.total_weight_kg(&catalog), 1.0);
    }

    #[test]
    fn nearby_transfers_move_one_item_and_enforce_player_carry_limit() {
        let catalog = catalog();
        let mut inventory = PlayerInventory::default();
        let mut nearby = NearbyInventory::default();
        inventory.add(&catalog, 1, 2).unwrap();

        transfer_player_storage_to_nearby(&mut inventory, &mut nearby, 1).unwrap();
        assert_eq!(inventory.general_items().collect::<Vec<_>>(), vec![(1, 1)]);
        assert_eq!(nearby.items.get(&1), Some(&1));
        transfer_from_nearby(&mut inventory, &mut nearby, &catalog, 1).unwrap();
        assert_eq!(inventory.general_items().collect::<Vec<_>>(), vec![(1, 2)]);
        assert!(nearby.items.is_empty());

        inventory.max_weight_kg = 1.0;
        nearby.add(2, 1);
        assert!(transfer_from_nearby(&mut inventory, &mut nearby, &catalog, 2).is_err());
        assert_eq!(nearby.items.get(&2), Some(&1));
        assert_eq!(inventory.total_weight_kg(&catalog), 1.0);

        assert!(inventory.move_to_active(1, 0));
        transfer_active_to_nearby(&mut inventory, &mut nearby, 0).unwrap();
        assert!(inventory.active_slots()[0].is_none());
        assert_eq!(nearby.items.get(&1), Some(&1));
    }

    #[test]
    fn nearby_inventory_save_round_trip_skips_unknown_items() {
        let catalog = catalog();
        let mut nearby = NearbyInventory::default();
        assert!(nearby.add(1, 2));
        let saved = nearby.save_state();
        let mut restored = NearbyInventory::default();
        restored.load_state(&catalog, &saved);
        assert_eq!(restored.items, nearby.items);

        restored.load_state(
            &catalog,
            &serde_json::json!({ "1": 1, "999": 2, "invalid": 3, "2": 0 }),
        );
        assert_eq!(restored.items, BTreeMap::from([(1, 1)]));
    }

    #[test]
    fn inventory_menu_ignores_i_while_typing() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyI);
        assert!(inventory_toggle_requested(&keys, false));
        assert!(!inventory_toggle_requested(&keys, true));
    }

    #[test]
    fn radial_menu_uses_x_only_on_foot_and_selects_an_occupied_slot() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyX);
        assert!(radial_toggle_requested(
            &keys, false, false, true, false, false
        ));
        assert!(!radial_toggle_requested(
            &keys, true, false, true, false, false
        ));
        assert!(radial_toggle_requested(
            &keys, true, true, true, false, false
        ));
        assert!(!radial_toggle_requested(
            &keys, false, false, false, false, false
        ));

        let catalog = catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 1, 1).unwrap();
        assert!(inventory.move_to_active(1, 0));
        assert_eq!(initial_radial_slot(&inventory, 4), 0);
        inventory.add(&catalog, 2, 1).unwrap();
        assert!(inventory.move_to_active(2, 3));
        assert_eq!(initial_radial_slot(&inventory, 3), 3);
    }

    #[test]
    fn radial_menu_opens_with_y_and_b_closes_it() {
        let keys = ButtonInput::default();
        assert!(radial_toggle_requested(
            &keys, false, false, true, true, false
        ));
        assert!(!radial_toggle_requested(
            &keys, false, false, false, true, false
        ));
        assert!(radial_toggle_requested(
            &keys, false, true, true, false, true
        ));
        assert!(!radial_toggle_requested(
            &keys, false, false, true, false, true
        ));
    }

    #[test]
    fn radial_segments_hit_top_slots_and_bottom_item_options() {
        let center = egui::pos2(100.0, 100.0);
        let point_at =
            |angle: f32, radius: f32| center + egui::vec2(angle.cos(), angle.sin()) * radius;
        assert_eq!(
            radial_segment_at(center, point_at(PI + PI / 10.0, 150.0), 80.0, 220.0, 2),
            Some(RadialSegment::ActiveSlot(0))
        );
        assert_eq!(
            radial_segment_at(center, point_at(TAU - PI / 10.0, 150.0), 80.0, 220.0, 2),
            Some(RadialSegment::ActiveSlot(4))
        );
        assert_eq!(
            radial_segment_at(center, point_at(PI / 2.0, 150.0), 80.0, 220.0, 2),
            Some(RadialSegment::ItemOption(1))
        );
        assert_eq!(radial_segment_at(center, center, 80.0, 220.0, 2), None);
        assert_eq!(
            radial_segment_at(center, point_at(PI / 2.0, 150.0), 80.0, 220.0, 0),
            None
        );
    }

    #[test]
    fn right_stick_selects_the_radial_ring_half_and_segment() {
        assert_eq!(
            radial_segment_from_stick(Vec2::Y, 2),
            Some(RadialSegment::ActiveSlot(2))
        );
        assert_eq!(
            radial_segment_from_stick(Vec2::NEG_Y, 2),
            Some(RadialSegment::ItemOption(1))
        );
        assert_eq!(radial_segment_from_stick(Vec2::ZERO, 2), None);
        assert_eq!(radial_segment_from_stick(Vec2::NEG_Y, 0), None);
    }

    #[test]
    fn radial_menu_closes_only_for_clicks_outside_the_ring() {
        let center = egui::pos2(100.0, 100.0);
        assert!(radial_click_is_outside(
            center,
            egui::pos2(100.0, 350.0),
            242.0
        ));
        assert!(!radial_click_is_outside(
            center,
            egui::pos2(100.0, 342.0),
            242.0
        ));
        assert!(!radial_click_is_outside(center, center, 242.0));
    }
}
