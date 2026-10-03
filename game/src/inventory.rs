//! Player inventory bridge + in-game UI (`inventory`).
//!
//! Bridges the data-driven sim (`crate::inventory_system`, i.e.
//! `game/systems/gameplay/inventory_system/`) and the Bevy freeroam world:
//! - [`ItemCatalog`] lists every `data/items.xml` def (id, name, weight…).
//! - [`PlayerInventory`] is the single weight-checked player sack (default
//!   50 KG, spawns with 2x bread loaf + 1x water bottle).
//! - [`InventoryUiOpen`] tracks whether the Tab window is shown.
//! - [`InventoryPlugin`] builds all three at startup and draws the Tab
//!   window every frame (weight bar + carried stacks with Remove buttons +
//!   demo pickup list with weight-checked Add buttons).
//!
//! Weight math always goes through [`Inventory`](crate::inventory_system::inventory_system::Inventory)
//! with the catalog defs, so tuning stays in `data/items.xml`.

use crate::inventory_system::inventory_defs::ItemDefs;
use crate::inventory_system::inventory_system::Inventory;
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

// One row in the Bevy-facing catalog (subset of `ItemDef` the UI needs).
#[derive(Debug, Clone, PartialEq)]
pub struct ItemEntry {
    pub id: i32,
    pub name: String,
    pub weight: f64,
    pub category: String,
    pub description: String,
}

// Full item showroom, sorted by id for a stable menu order.
#[derive(Resource, Debug, Clone, Default)]
pub struct ItemCatalog {
    pub entries: Vec<ItemEntry>,
}

impl ItemCatalog {
    pub fn get(&self, id: i32) -> Option<&ItemEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

// The player's sack. Thin wrapper so Bevy sees a Resource while all weight
// math stays inside the pure sim `Inventory`.
#[derive(Resource, Clone)]
pub struct PlayerInventory {
    pub inv: Inventory,
    /// Live defs (kept alongside so weight math never needs a global).
    pub defs: ItemDefs,
}

impl PlayerInventory {
    pub fn total_weight(&self) -> f64 {
        self.inv.total_weight(&self.defs)
    }

    pub fn weight_line(&self) -> String {
        format!("{:.1}/{:.0} kg", self.total_weight(), self.inv.max_weight())
    }
}

// Whether the Tab inventory window is open.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct InventoryUiOpen(pub bool);

// Bevy plugin: builds catalog + starter sack at startup, owns Tab toggle +
// inventory window.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct InventoryPlugin;

impl Plugin for InventoryPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(InventoryUiOpen(false))
            .add_systems(Startup, (setup_catalog, setup_player).chain())
            .add_systems(EguiPrimaryContextPass, inventory_ui_system);
    }
}

// Startup: load `data/items.xml` into a Bevy-friendly catalog. Missing file
// = empty catalog (UI shows "no items", never a crash).
fn setup_catalog(mut commands: Commands) {
    let defs = ItemDefs::load_default();
    let mut entries: Vec<ItemEntry> = defs
        .iter()
        .map(|d| ItemEntry {
            id: d.item_id,
            name: d.name.clone(),
            weight: d.weight,
            category: d.category.clone(),
            description: d.description.clone(),
        })
        .collect();
    entries.sort_by_key(|e| e.id);
    commands.insert_resource(ItemCatalog { entries });
}

// Startup (after catalog): fresh 50 KG sack with the starter kit (2x bread
// loaf id 1 + 1x water bottle id 6 — missing ids just skip, never a crash).
fn setup_player(mut commands: Commands, catalog: Option<Res<ItemCatalog>>) {
    let mut defs = ItemDefs::load_default();
    if defs.is_empty() {
        // Fall back to the catalog entries (same source, but keeps the sack
        // working even if the two loads disagree).
        if let Some(catalog) = catalog.as_ref() {
            let warn: std::sync::Arc<dyn Fn(String) + Send + Sync> = std::sync::Arc::new(|_| {});
            let xml = format!(
                "<items>{}</items>",
                catalog
                    .entries
                    .iter()
                    .map(|e| format!(
                        "<item><item_name>{}</item_name><item_id>{}</item_id><weight>{}</weight><category>{}</category><item_description>{}</item_description></item>",
                        e.name, e.id, e.weight, e.category, e.description,
                    ))
                    .collect::<String>()
            );
            defs.load_str(&xml, &warn);
        }
    }
    let mut inv = Inventory::new(50.0);
    for (id, qty) in [(1, 2), (6, 1)] {
        let _ = inv.add(&defs, id, qty, 0.0);
    }
    commands.insert_resource(PlayerInventory { inv, defs });
}

// Per-frame inventory UI: Tab flips `open`, the window shows the weight bar,
// carried stacks (Remove buttons), and a demo pickup list (Add buttons that
// refuse when overweight).
fn inventory_ui_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut open: ResMut<InventoryUiOpen>,
    mut player: Option<ResMut<PlayerInventory>>,
    catalog: Option<Res<ItemCatalog>>,
    mut contexts: EguiContexts,
) -> Result {
    if keys.just_pressed(KeyCode::Tab) {
        open.0 = !open.0;
    }
    if !open.0 {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let mut close = false;
    // Deferred mutations: the window closure borrows `player`/`catalog`
    // immutably for display, so adds/removes apply after the window.
    let mut add: Option<(i32, u32)> = None;
    let mut remove: Option<(i32, u32)> = None;
    egui::Window::new("Inventory — Tab to close")
        .id("mtt_inventory_menu".into())
        .default_size([320.0, 240.0])
        .max_size([380.0, 320.0])
        .resizable(false)
        .show(ctx, |ui| {
            let (Some(player), Some(catalog)) = (player.as_ref(), catalog.as_ref()) else {
                ui.label("Inventory still loading…");
                return;
            };
            let total = player.total_weight();
            let max = player.inv.max_weight();
            ui.label(format!("Carrying {total:.1}/{max:.0} kg ({} types)", player.inv.distinct()));
            let frac = if max > 0.0 { (total / max).clamp(0.0, 1.0) as f32 } else { 0.0 };
            ui.add(egui::ProgressBar::new(frac).show_percentage());
            ui.separator();
            if player.inv.is_empty() {
                ui.small("Empty — grab something below.");
            } else {
                egui::ScrollArea::vertical().id_salt("mtt_inventory_carried").max_height(110.0).show(ui, |ui| {
                    for s in player.inv.list() {
                        let name = catalog
                            .get(s.item_id)
                            .map(|e| e.name.clone())
                            .unwrap_or_else(|| format!("item_{}", s.item_id));
                        let unit = catalog.get(s.item_id).map(|e| e.weight).unwrap_or(0.0);
                        ui.horizontal(|ui| {
                            ui.label(format!("{} x{} ({:.1}kg)", name, s.quantity, unit * s.quantity as f64));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("−1").clicked() {
                                    remove = Some((s.item_id, 1));
                                }
                            });
                        });
                    }
                });
            }
            ui.separator();
            ui.small("Pick up (demo — weight-checked):");
            egui::ScrollArea::vertical().id_salt("mtt_inventory_pickup").max_height(90.0).show(ui, |ui| {
                for e in &catalog.entries {
                    let fits = player
                        .inv
                        .can_add(&player.defs, e.id, 1)
                        .unwrap_or(false);
                    ui.horizontal(|ui| {
                        ui.label(format!("{} ({:.1}kg)", e.name, e.weight));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if fits {
                                if ui.small_button("+1").clicked() {
                                    add = Some((e.id, 1));
                                }
                            } else {
                                ui.add_enabled(false, egui::Button::new("+1"))
                                    .on_hover_text("Too heavy — drop something first");
                            }
                        });
                    });
                }
                if catalog.is_empty() {
                    ui.label("No items in data/items.xml");
                }
            });
            ui.horizontal(|ui| {
                if ui.small_button("Close (Tab)").clicked() {
                    close = true;
                }
            });
        });
    if let (Some(player), Some((id, qty))) = (player.as_mut(), add) {
        let defs = player.defs.clone();
        let _ = player.inv.add(&defs, id, qty, 0.0);
    }
    if let (Some(player), Some((id, qty))) = (player.as_mut(), remove) {
        let _ = player.inv.remove(id, qty);
    }
    if close {
        open.0 = false;
    }
    Ok(())
}

#[cfg(test)]
mod inventory_bridge_tests {
    use super::*;

    #[test]
    fn starter_kit_is_bread_and_water() {
        let defs = ItemDefs::load_default();
        assert!(defs.len() >= 20, "need real items.xml, got {}", defs.len());
        let mut inv = Inventory::new(50.0);
        assert!(inv.add(&defs, 1, 2, 0.0).unwrap());
        assert!(inv.add(&defs, 6, 1, 0.0).unwrap());
        let player = PlayerInventory { inv, defs };
        // 2x0.5 + 0.6 = 1.6kg.
        assert!((player.total_weight() - 1.6).abs() < 1e-9);
        assert_eq!(player.weight_line(), "1.6/50 kg");
    }

    #[test]
    fn weight_line_formats_one_decimal() {
        let defs = ItemDefs::load_default();
        let player = PlayerInventory {
            inv: Inventory::new(50.0),
            defs,
        };
        assert_eq!(player.weight_line(), "0.0/50 kg");
    }
}
