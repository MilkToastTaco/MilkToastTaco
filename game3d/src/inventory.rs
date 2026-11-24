//! Game3D's session-only player inventory, item catalog and inventory menu.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

const DEFAULT_CARRY_WEIGHT_KG: f64 = 50.0;
const ACTIVE_SLOT_COUNT: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub struct ItemDefinition {
    pub id: i32,
    pub name: String,
    pub weight_kg: f64,
}

#[derive(Resource, Clone, Debug, Default)]
pub struct ItemCatalog {
    entries: Vec<ItemDefinition>,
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
    max_weight_kg: f64,
}

impl Default for PlayerInventory {
    fn default() -> Self {
        Self {
            stored: BTreeMap::new(),
            active: std::array::from_fn(|_| None),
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

    pub fn item_type_count(&self) -> usize {
        self.stored
            .keys()
            .copied()
            .chain(self.active.iter().flatten().map(|stack| stack.item_id))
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
}

#[derive(Resource, Default)]
pub(crate) struct InventoryMenu {
    pub(crate) open: bool,
    target_slot: usize,
    status: Option<String>,
}

#[derive(Debug, Clone, Copy)]
enum InventoryAction {
    PickUp(i32),
    MoveToActive(i32, usize),
    MoveToStorage(usize),
    DropFromStorage(i32),
    DropFromActive(usize),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InventoryPlugin;

impl Plugin for InventoryPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<InventoryMenu>()
            .add_systems(Startup, load_item_catalog)
            .add_systems(Update, ensure_player_inventory)
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_inventory_menu, inventory_menu).chain(),
            );
    }
}

fn load_item_catalog(mut commands: Commands) {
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
    if let Ok(mut directory) = std::env::current_dir() {
        loop {
            let candidate = directory.join("data").join("items.xml");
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
        .join("items.xml");
    manifest.is_file().then_some(manifest)
}

fn parse_item_catalog(xml: &str) -> ItemCatalog {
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
        if items
            .insert(
                id,
                ItemDefinition {
                    id,
                    name,
                    weight_kg,
                },
            )
            .is_some()
        {
            crate::logging::warning(
                "inventory",
                &format!("Duplicate item id {id}; the later definition is used"),
            );
        }
    }
    ItemCatalog {
        entries: items.into_values().collect(),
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

fn ensure_player_inventory(
    mut commands: Commands,
    players: Query<Entity, (With<crate::player::Player>, Without<PlayerInventory>)>,
) {
    for entity in &players {
        commands.entity(entity).insert(PlayerInventory::default());
    }
}

fn toggle_inventory_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut menu: ResMut<InventoryMenu>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if inventory_toggle_requested(&keys, typing, menu.open) {
        menu.open = !menu.open;
    }
}

fn inventory_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool, is_open: bool) -> bool {
    keys.just_pressed(KeyCode::KeyI) && (!typing || is_open)
}

fn inventory_menu(
    mut contexts: EguiContexts,
    catalog: Option<Res<ItemCatalog>>,
    mut menu: ResMut<InventoryMenu>,
    mut players: Query<&mut PlayerInventory, With<crate::player::Player>>,
) {
    if !menu.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let inventory = players.iter().next().cloned();
    let mut action = None;
    let mut open = menu.open;

    egui::Window::new("Inventory (I)")
        .id("mtt_game3d_inventory".into())
        .default_pos([36.0, 76.0])
        .default_width(520.0)
        .default_height(520.0)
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

            ui.heading("Active items");
            for (slot, stack) in inventory.active.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("{}.", slot + 1));
                    if let Some(stack) = stack {
                        let name = catalog
                            .as_deref()
                            .and_then(|catalog| catalog.get(stack.item_id))
                            .map(|item| item.name.as_str())
                            .unwrap_or("Unknown item");
                        ui.label(format!("{name} x{}", stack.quantity));
                        if ui.small_button("To inventory").clicked() {
                            action = Some(InventoryAction::MoveToStorage(slot));
                        }
                        if ui.small_button("Drop 1").clicked() {
                            action = Some(InventoryAction::DropFromActive(slot));
                        }
                    } else {
                        ui.weak("Empty");
                    }
                });
            }
            ui.separator();

            ui.heading("General inventory");
            ui.horizontal(|ui| {
                ui.label("Move one item to active slot:");
                egui::ComboBox::from_id_salt("mtt_game3d_inventory_target_slot")
                    .selected_text(format!("Slot {}", menu.target_slot + 1))
                    .show_ui(ui, |ui| {
                        for slot in 0..ACTIVE_SLOT_COUNT {
                            ui.selectable_value(
                                &mut menu.target_slot,
                                slot,
                                format!("Slot {}", slot + 1),
                            );
                        }
                    });
            });
            if inventory.stored.is_empty() {
                ui.weak("Nothing in general storage.");
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("mtt_game3d_inventory_storage")
                    .max_height(130.0)
                    .show(ui, |ui| {
                        for (item_id, quantity) in &inventory.stored {
                            let Some(item) =
                                catalog.as_deref().and_then(|catalog| catalog.get(*item_id))
                            else {
                                continue;
                            };
                            ui.horizontal(|ui| {
                                ui.label(format!(
                                    "{} x{} ({:.1} kg)",
                                    item.name,
                                    quantity,
                                    item.weight_kg * f64::from(*quantity)
                                ));
                                if ui.small_button("Activate 1").clicked() {
                                    action = Some(InventoryAction::MoveToActive(
                                        *item_id,
                                        menu.target_slot,
                                    ));
                                }
                                if ui.small_button("Drop 1").clicked() {
                                    action = Some(InventoryAction::DropFromStorage(*item_id));
                                }
                            });
                        }
                    });
            }
            ui.separator();

            ui.heading("Item catalogue");
            ui.weak("Pickups are simulated here until world items are available.");
            egui::ScrollArea::vertical()
                .id_salt("mtt_game3d_inventory_catalog")
                .max_height(150.0)
                .show(ui, |ui| {
                    if let Some(catalog) = catalog.as_deref() {
                        for item in &catalog.entries {
                            ui.horizontal(|ui| {
                                ui.label(format!("{} ({:.1} kg)", item.name, item.weight_kg));
                                let can_add = inventory.can_add(catalog, item.id, 1);
                                if ui
                                    .add_enabled(can_add, egui::Button::new("Pick up 1"))
                                    .on_hover_text(if can_add {
                                        "Add one item to general inventory"
                                    } else {
                                        "Too heavy — drop something first"
                                    })
                                    .clicked()
                                {
                                    action = Some(InventoryAction::PickUp(item.id));
                                }
                            });
                        }
                    } else {
                        ui.label("No item catalogue loaded.");
                    }
                });
            if let Some(status) = menu.status.as_deref() {
                ui.separator();
                ui.label(status);
            }
        });

    menu.open = open;
    if let Some(action) = action {
        if let Some(mut inventory) = players.iter_mut().next() {
            let result = match action {
                InventoryAction::PickUp(item_id) => catalog
                    .as_deref()
                    .ok_or_else(|| "Item catalogue is unavailable".to_string())
                    .and_then(|catalog| inventory.add(catalog, item_id, 1))
                    .map(|()| "Picked up 1 item.".to_string()),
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
                <item><item_name>bread</item_name><item_id>1</item_id><weight>0.5</weight></item>\
                <item><item_name>tyre</item_name><item_id>2</item_id><weight>12</weight></item>\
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
        assert!(catalog.get(2).is_none());
    }

    #[test]
    fn loads_weights_from_the_repository_item_catalog() {
        let path = discover_items_xml().expect("repository data/items.xml");
        let xml = std::fs::read_to_string(path).expect("read item catalog");
        let catalog = parse_item_catalog(&xml);
        assert!(catalog.entries.len() >= 20);
        assert_eq!(catalog.get(1).unwrap().weight_kg, 0.5);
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
    fn active_items_count_toward_capacity_and_slots_are_protected() {
        let catalog = catalog();
        let mut inventory = PlayerInventory::default();
        inventory.max_weight_kg = 1.0;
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
    fn inventory_menu_uses_i_without_toggling_while_typing_unless_already_open() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyI);
        assert!(inventory_toggle_requested(&keys, false, false));
        assert!(!inventory_toggle_requested(&keys, true, false));
        assert!(inventory_toggle_requested(&keys, true, true));
    }
}
