//! Game3D's player inventory, item catalog and item menus.

use std::collections::{BTreeMap, HashSet};
use std::f32::consts::{PI, TAU};
use std::path::PathBuf;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use serde_json::Value;

const DEFAULT_CARRY_WEIGHT_KG: f64 = 50.0;
const ACTIVE_SLOT_COUNT: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub struct ItemDefinition {
    pub id: i32,
    pub name: String,
    pub weight_kg: f64,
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
        serde_json::json!({ "stored": stored, "active": active })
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
            let parsed = raw_id
                .parse::<i32>()
                .ok()
                .zip(raw_quantity.as_u64().and_then(|quantity| u32::try_from(quantity).ok()));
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
                let Some((item_id, quantity)) = parsed.filter(|(_, quantity)| *quantity > 0)
                else {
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
                        &format!(
                            "active item {item_id} exceeds the carry-weight limit, skipping"
                        ),
                    );
                    continue;
                }
                restored.active[slot] = Some(ActiveItemStack { item_id, quantity });
            }
        }
        *self = restored;
        Ok(())
    }
}

#[derive(Resource, Default)]
pub(crate) struct InventoryMenu {
    pub(crate) open: bool,
    target_slot: usize,
    status: Option<String>,
}

#[derive(Resource, Default)]
pub(crate) struct RadialMenu {
    pub(crate) open: bool,
    selected_slot: usize,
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
            .init_resource::<RadialMenu>()
            .add_message::<ItemRadialActionSelected>()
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
    world
        .get::<PlayerInventory>(player)
        .map(PlayerInventory::save_state)
        .ok_or_else(|| "player inventory is not initialized".to_string())
}

pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    let player = world
        .iter_entities()
        .find_map(|entity| entity.get::<crate::player::Player>().map(|_| entity.id()))
        .ok_or_else(|| "player is not spawned".to_string())?;
    let catalog = world
        .get_resource::<ItemCatalog>()
        .cloned()
        .ok_or_else(|| "item catalog is not initialized".to_string())?;
    world
        .get_mut::<PlayerInventory>(player)
        .ok_or_else(|| "player inventory is not initialized".to_string())?
        .load_state(&catalog, state)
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
        if items
            .insert(id, ItemDefinition { id, name, weight_kg })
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

#[allow(clippy::too_many_arguments)]
fn toggle_radial_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    driving: Res<crate::vehicle::Driving>,
    editor: Res<crate::editor::EditorState>,
    inventory: Res<InventoryMenu>,
    finances: Res<crate::finance_menu::FinanceMenu>,
    configuration: Res<crate::configuration::ConfigurationMenu>,
    performance: Res<crate::performance::PerformancePanel>,
    mut menu: ResMut<RadialMenu>,
) {
    let can_open = driving.vehicle.is_none()
        && !editor.open
        && !inventory.open
        && !finances.open
        && !configuration.open
        && !performance.open;
    if !can_open {
        menu.open = false;
        return;
    }

    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if radial_toggle_requested(&keys, typing, menu.open, can_open) {
        menu.open = !menu.open;
    }
}

fn radial_toggle_requested(
    keys: &ButtonInput<KeyCode>,
    typing: bool,
    is_open: bool,
    on_foot: bool,
) -> bool {
    keys.just_pressed(KeyCode::KeyX) && on_foot && (!typing || is_open)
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
        Some(RadialSegment::ActiveSlot(
            slot.min(ACTIVE_SLOT_COUNT - 1),
        ))
    } else if option_count > 0 {
        let fraction = angle / PI;
        let option = (fraction * option_count as f32).floor() as usize;
        Some(RadialSegment::ItemOption(option.min(option_count - 1)))
    } else {
        None
    }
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
    let (outer_points, inner_points) = radial_segment_points(
        center,
        inner_radius,
        outer_radius,
        start_angle,
        end_angle,
    );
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
        *outer_points.last().expect("segment always contains an outer arc"),
        *inner_points.last().expect("segment always contains an inner arc"),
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
fn radial_menu(
    mut contexts: EguiContexts,
    catalog: Option<Res<ItemCatalog>>,
    mut menu: ResMut<RadialMenu>,
    players: Query<(Entity, &PlayerInventory), With<crate::player::Player>>,
    mut selected_actions: MessageWriter<ItemRadialActionSelected>,
) {
    if !menu.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let Some((player, inventory)) = players.iter().next() else {
        return;
    };
    let Some(catalog) = catalog.as_deref() else {
        return;
    };

    let selected_slot = initial_radial_slot(inventory, menu.selected_slot);
    let active_stack = inventory.active_slots()[selected_slot].as_ref();
    let selected_item = active_stack.and_then(|stack| catalog.get(stack.item_id));
    let options = selected_item
        .map(|item| catalog.radial_options(item.id))
        .unwrap_or_default();
    let option_count = options.len();
    let mut clicked_segment = None;
    let mut clicked_outside = false;
    let mut selected_action = None;

    egui::Area::new("mtt_game3d_radial_menu".into())
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .interactable(true)
        .show(ctx, |ui| {
            let (response, painter) =
                ui.allocate_painter(egui::vec2(520.0, 520.0), egui::Sense::click());
            let center = response.rect.center();
            let inner_radius = 86.0;
            let outer_radius = 242.0;
            let label_radius = (inner_radius + outer_radius) * 0.5;
            let hovered_segment = ui.ctx().pointer_hover_pos().and_then(|point| {
                radial_segment_at(
                    center,
                    point,
                    inner_radius,
                    outer_radius,
                    option_count,
                )
            });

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
                    let highlighted =
                        hovered_segment == Some(RadialSegment::ItemOption(index));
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
                "X / Esc to close",
                egui::FontId::proportional(11.0),
                egui::Color32::GRAY,
            );

            if response.clicked() {
                clicked_segment = response.interact_pointer_pos().and_then(|point| {
                    radial_segment_at(
                        center,
                        point,
                        inner_radius,
                        outer_radius,
                        option_count,
                    )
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
        return;
    }

    let mut selected_slot = selected_slot;
    if let Some(segment) = clicked_segment {
        match segment {
            RadialSegment::ActiveSlot(slot) => selected_slot = slot,
            RadialSegment::ItemOption(index) => {
                if let (Some(item), Some(option)) = (selected_item, options.get(index)) {
                    selected_action = Some((item.id, option.id.clone()));
                }
            }
        }
    }
    menu.selected_slot = selected_slot;
    if let Some((item_id, action_id)) = selected_action {
        selected_actions.write(ItemRadialActionSelected {
            player,
            item_id,
            active_slot: selected_slot,
            action_id,
        });
        menu.open = false;
    }
}

fn toggle_inventory_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut menu: ResMut<InventoryMenu>,
    mut radial_menu: ResMut<RadialMenu>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if inventory_toggle_requested(&keys, typing, menu.open) {
        menu.open = !menu.open;
        if menu.open {
            radial_menu.open = false;
        }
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
    fn inventory_save_round_trip_preserves_storage_and_active_slots() {
        let catalog = catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, 1, 3).unwrap();
        inventory.add(&catalog, 2, 1).unwrap();
        assert!(inventory.move_to_active(1, 2));
        let saved = inventory.save_state();
        let mut restored = PlayerInventory::default();

        restored.load_state(&catalog, &saved).unwrap();

        assert_eq!(restored.general_items().collect::<Vec<_>>(), vec![(1, 2), (2, 1)]);
        assert_eq!(
            restored.active_slots()[2],
            Some(ActiveItemStack {
                item_id: 1,
                quantity: 1,
            })
        );
        assert_eq!(restored.total_weight_kg(&catalog), inventory.total_weight_kg(&catalog));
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

    #[test]
    fn radial_menu_uses_x_only_on_foot_and_selects_an_occupied_slot() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyX);
        assert!(radial_toggle_requested(&keys, false, false, true));
        assert!(!radial_toggle_requested(&keys, true, false, true));
        assert!(radial_toggle_requested(&keys, true, true, true));
        assert!(!radial_toggle_requested(&keys, false, false, false));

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
    fn radial_segments_hit_top_slots_and_bottom_item_options() {
        let center = egui::pos2(100.0, 100.0);
        let point_at = |angle: f32, radius: f32| {
            center + egui::vec2(angle.cos(), angle.sin()) * radius
        };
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
        assert_eq!(
            radial_segment_at(center, center, 80.0, 220.0, 2),
            None
        );
        assert_eq!(
            radial_segment_at(center, point_at(PI / 2.0, 150.0), 80.0, 220.0, 0),
            None
        );
    }

    #[test]
    fn radial_menu_closes_only_for_clicks_outside_the_ring() {
        let center = egui::pos2(100.0, 100.0);
        assert!(radial_click_is_outside(center, egui::pos2(100.0, 350.0), 242.0));
        assert!(!radial_click_is_outside(center, egui::pos2(100.0, 342.0), 242.0));
        assert!(!radial_click_is_outside(center, center, 242.0));
    }
}
