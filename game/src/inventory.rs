//! Player inventory bridge + in-game UI (`inventory`).
//!
//! Bridges the data-driven sim (`crate::inventory_system`, i.e.
//! `game/src/gameplay/inventory_system/`) and the Bevy freeroam world:
//! - [`ItemCatalog`] lists every `data/items.xml` def (id, name, weight…).
//! - [`PlayerInventory`] is a per-player weight-checked sack component on
//!   the player entity (see `crate::players`) — default 50 KG, spawns with
//!   2x bread loaf + 1x water bottle + 1x machine gun. Every couch player
//!   owns one.
//! - [`InventoryFocus`] names whose sack the Tab window shows (player picker
//!   row inside the window; defaults to P1).
//! - [`InventoryUiOpen`] tracks whether the Tab window is shown.
//! - [`InventoryPlugin`] builds the catalog at startup, seeds a starter
//!   sack onto every player entity missing one, and draws the Tab window
//!   every frame (weight bar + carried stacks with Remove buttons + demo
//!   pickup list with weight-checked Add buttons).
//!
//! Weight math always goes through [`Inventory`](crate::inventory_system::inventory_system::Inventory)
//! with the catalog defs, so tuning stays in `data/items.xml`.

use crate::inventory_system::inventory_defs::ItemDefs;
use crate::inventory_system::inventory_system::Inventory;
use crate::players::{Player, PlayerId};
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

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

// One player's sack. Thin wrapper so Bevy sees a Component on the player
// entity while all weight math stays inside the pure sim `Inventory`.
#[derive(Component, Clone)]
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

    // Fresh starter sack: 50 KG with 2x bread loaf (id 1) + 1x water bottle
    // (id 6) + 1x machine gun (id 60, the hotbar starter). Missing ids just
    // skip — never a crash.
    pub fn starter(defs: &ItemDefs) -> Self {
        let mut inv = Inventory::new(50.0);
        for (id, qty) in [(1, 2), (6, 1), (60, 1)] {
            let _ = inv.add(defs, id, qty, 0.0);
        }
        PlayerInventory {
            inv,
            defs: defs.clone(),
        }
    }
}

// Whose sack the Tab window shows. Defaults to P1; the window's player row
// can point it anywhere (falls back to the first live sack when the focused
// player is gone).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryFocus(pub PlayerId);

impl Default for InventoryFocus {
    fn default() -> Self {
        InventoryFocus(PlayerId(0))
    }
}

// Whether the Tab inventory window is open.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct InventoryUiOpen(pub bool);

// Bevy plugin: builds the catalog at startup, seeds starter sacks onto
// player entities, owns Tab toggle + inventory window.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct InventoryPlugin;

impl Plugin for InventoryPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(InventoryUiOpen(false))
            .insert_resource(InventoryFocus::default())
            .add_systems(Startup, setup_catalog)
            .add_systems(Update, ensure_player_inventories)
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

// Load live item defs (catalog fallback keeps the sack working even when
// the two loads disagree). Shared helper for the seeder below.
fn live_defs(catalog: Option<&ItemCatalog>) -> ItemDefs {
    let mut defs = ItemDefs::load_default();
    if defs.is_empty() {
        if let Some(catalog) = catalog {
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
    defs
}

// Every frame: any player entity missing a sack gets a starter one (covers
// startup + lobby joins — no ordering dance with the scene's spawner).
fn ensure_player_inventories(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    missing: Query<Entity, (With<Player>, Without<PlayerInventory>)>,
) {
    if missing.is_empty() {
        return;
    }
    let defs = live_defs(catalog.as_deref());
    for entity in &missing {
        commands
            .entity(entity)
            .insert(PlayerInventory::starter(&defs));
    }
}

// Per-frame inventory UI: Tab flips `open`, the window shows the focused
// player's sack (player picker row on top) — weight bar, carried stacks
// (Remove buttons), and a demo pickup list (Add buttons that refuse when
// overweight).
fn inventory_ui_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut open: ResMut<InventoryUiOpen>,
    mut focus: ResMut<InventoryFocus>,
    mut sacks: Query<(&Player, &mut PlayerInventory)>,
    catalog: Option<Res<ItemCatalog>>,
    mut contexts: EguiContexts,
) -> Result {
    if keys.just_pressed(KeyCode::Tab) {
        open.0 = !open.0;
    }
    if !open.0 {
        return Ok(());
    }
    // Focused sack, falling back to the first live one (e.g. the focused
    // player left the couch).
    let mut ids: Vec<PlayerId> = sacks.iter().map(|(p, _)| p.id).collect();
    ids.sort_by_key(|id| id.0);
    if !ids.contains(&focus.0) {
        if let Some(first) = ids.first() {
            focus.0 = *first;
        }
    }
    let ctx = contexts.ctx_mut()?;
    let mut close = false;
    let mut refocus: Option<PlayerId> = None;
    // Deferred mutations: the window closure borrows `sacks`/`catalog`
    // immutably for display, so adds/removes apply after the window.
    let mut add: Option<(i32, u32)> = None;
    let mut remove: Option<(i32, u32)> = None;
    // Snapshot the focused sack for display (owned clone avoids borrow
    // fights with the picker row + mutation targets below).
    let sack: Option<PlayerInventory> = sacks
        .iter()
        .find(|(p, _)| p.id == focus.0)
        .map(|(_, s)| s.clone());
    egui::Window::new("Inventory — Tab to close")
        .id("mtt_inventory_menu".into())
        .default_size([320.0, 260.0])
        .max_size([400.0, 340.0])
        .resizable(false)
        .show(ctx, |ui| {
            let Some(catalog) = catalog.as_ref() else {
                ui.label("Inventory still loading…");
                return;
            };
            // Whose sack: one button per live player.
            ui.horizontal(|ui| {
                ui.small("Whose sack:");
                for id in &ids {
                    let label = format!("P{}", id.index() + 1);
                    if ui.selectable_label(*id == focus.0, label).clicked() {
                        refocus = Some(*id);
                    }
                }
            });
            ui.separator();
            let Some(sack) = sack.as_ref() else {
                ui.label("No players yet — join the couch first.");
                return;
            };
            let total = sack.total_weight();
            let max = sack.inv.max_weight();
            ui.label(format!(
                "Carrying {total:.1}/{max:.0} kg ({} types)",
                sack.inv.distinct()
            ));
            let frac = if max > 0.0 {
                (total / max).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            ui.add(egui::ProgressBar::new(frac).show_percentage());
            ui.separator();
            if sack.inv.is_empty() {
                ui.small("Empty — grab something below.");
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("mtt_inventory_carried")
                    .max_height(110.0)
                    .show(ui, |ui| {
                        for s in sack.inv.list() {
                            let name = catalog
                                .get(s.item_id)
                                .map(|e| e.name.clone())
                                .unwrap_or_else(|| format!("item_{}", s.item_id));
                            let unit = catalog.get(s.item_id).map(|e| e.weight).unwrap_or(0.0);
                            ui.horizontal(|ui| {
                                ui.label(format!(
                                    "{} x{} ({:.1}kg)",
                                    name,
                                    s.quantity,
                                    unit * s.quantity as f64
                                ));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("−1").clicked() {
                                            remove = Some((s.item_id, 1));
                                        }
                                    },
                                );
                            });
                        }
                    });
            }
            ui.separator();
            ui.small("Pick up (demo — weight-checked):");
            egui::ScrollArea::vertical()
                .id_salt("mtt_inventory_pickup")
                .max_height(90.0)
                .show(ui, |ui| {
                    for e in &catalog.entries {
                        let fits = sack.inv.can_add(&sack.defs, e.id, 1).unwrap_or(false);
                        ui.horizontal(|ui| {
                            ui.label(format!("{} ({:.1}kg)", e.name, e.weight));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if fits {
                                        if ui.small_button("+1").clicked() {
                                            add = Some((e.id, 1));
                                        }
                                    } else {
                                        ui.add_enabled(false, egui::Button::new("+1"))
                                            .on_hover_text("Too heavy — drop something first");
                                    }
                                },
                            );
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
    // Mutations land on the focused player's live sack (looked up fresh —
    // focus may have moved via the picker row this same frame).
    if refocus.is_some() {
        focus.0 = refocus.unwrap_or(focus.0);
    }
    let apply_to = focus.0;
    if add.is_some() || remove.is_some() {
        for (p, mut sack) in &mut sacks {
            if p.id != apply_to {
                continue;
            }
            if let Some((id, qty)) = add {
                let defs = sack.defs.clone();
                let _ = sack.inv.add(&defs, id, qty, 0.0);
            }
            if let Some((id, qty)) = remove {
                let _ = sack.inv.remove(id, qty);
            }
        }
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
    fn starter_kit_is_bread_water_and_gun() {
        let defs = ItemDefs::load_default();
        assert!(defs.len() >= 20, "need real items.xml, got {}", defs.len());
        let player = PlayerInventory::starter(&defs);
        // 2x0.5 + 0.6 + 3.5 (machine gun id 60) = 5.1kg.
        assert!((player.total_weight() - 5.1).abs() < 1e-9);
        assert_eq!(player.weight_line(), "5.1/50 kg");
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

    #[test]
    fn starter_sacks_are_independent_per_player() {
        // Two starters diverge without touching each other — the per-player
        // sack contract the couch relies on.
        let defs = ItemDefs::load_default();
        let mut a = PlayerInventory::starter(&defs);
        let b = PlayerInventory::starter(&defs);
        let a_defs = a.defs.clone();
        assert!(a.inv.add(&a_defs, 1, 1, 0.0).unwrap());
        assert!((a.total_weight() - 5.6).abs() < 1e-9);
        assert!((b.total_weight() - 5.1).abs() < 1e-9);
    }
}
