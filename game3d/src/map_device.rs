//! GPS Map Device equipment, terrain sampling and minimap display.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

use crate::generated_world::ActiveGeneratedWorld;
use crate::inventory::{ItemRadialActionSelected, PlayerInventory};
use crate::maps::topographic::TopographicMap;
use crate::multiplayer::MultiplayerSession;
use crate::player::Player;
use crate::terrain::TerrainConfig;
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;
use crate::{
    configuration::GameConfiguration, maps::TerrainHeights, tool_placement::terrain_height,
};

pub(crate) const GPS_MAP_DEVICE_ITEM_ID: i32 = 9014;
pub(crate) const EQUIP_MAP_DEVICE_ACTION: &str = "equip_map_device";
pub(crate) const UNEQUIP_MAP_DEVICE_ACTION: &str = "unequip_map_device";
pub(crate) const ADJUST_MAP_SETTINGS_ACTION: &str = "adjust_map_settings";

const MAP_RADIUS_METRES: f32 = 250.0;
const MAP_RESOLUTION: usize = 128;
const MAP_REFRESH_SECONDS: f32 = 0.25;
const DEFAULT_MAP_DIAMETER_PX: f32 = 220.0;

#[derive(Clone, Copy)]
struct EquippedMapDevice {
    player: Entity,
    active_slot: usize,
}

#[derive(SystemParam)]
struct MapElevationRange<'w> {
    terrain_config: Option<Res<'w, TerrainConfig>>,
    active_world: Option<Res<'w, ActiveGeneratedWorld>>,
}

impl MapElevationRange<'_> {
    fn get(&self) -> Option<(f32, f32)> {
        self.active_world
            .as_deref()
            .and_then(|world| world.0.as_ref())
            .map(crate::generated_world::GeneratedWorld::height_range)
            .or_else(|| {
                self.terrain_config
                    .as_deref()
                    .map(|config| (0.0, config.height_scale))
            })
    }
}

/// Session state for the equipped map, its cached terrain raster and display size.
#[derive(Resource)]
pub(crate) struct MapDeviceState {
    equipped: Option<EquippedMapDevice>,
    pub(crate) settings_open: bool,
    pub(crate) diameter_px: f32,
    map: Option<TopographicMap>,
    color_height_range: Option<(f32, f32)>,
    map_revision: u64,
    refresh_elapsed: f32,
    last_center: Option<Vec2>,
}

impl Default for MapDeviceState {
    fn default() -> Self {
        Self {
            equipped: None,
            settings_open: false,
            diameter_px: DEFAULT_MAP_DIAMETER_PX,
            map: None,
            color_height_range: None,
            map_revision: 0,
            refresh_elapsed: 0.0,
            last_center: None,
        }
    }
}

impl MapDeviceState {
    pub(crate) fn is_equipped_for(&self, player: Entity, active_slot: usize) -> bool {
        self.equipped.is_some_and(|equipped| {
            equipped.player == player && equipped.active_slot == active_slot
        })
    }
}

#[derive(Default)]
struct MapTextureCache {
    texture: Option<egui::TextureHandle>,
    revision: Option<u64>,
}

/// Connects radial actions to the shared topographic sampler and minimap UI.
pub(crate) struct MapDevicePlugin;

impl Plugin for MapDevicePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MapDeviceState>()
            .add_systems(
                Update,
                (handle_map_device_actions, update_topographic_snapshot).chain(),
            )
            .add_systems(EguiPrimaryContextPass, map_device_ui);
    }
}

/// Validate inventory-backed radial actions before changing device equipment.
fn handle_map_device_actions(
    mut actions: MessageReader<ItemRadialActionSelected>,
    mut state: ResMut<MapDeviceState>,
    players: Query<&PlayerInventory, With<Player>>,
) {
    for action in actions.read() {
        if action.item_id != GPS_MAP_DEVICE_ITEM_ID {
            continue;
        }
        let is_in_slot = players
            .get(action.player)
            .ok()
            .and_then(|inventory| inventory.active_slots().get(action.active_slot))
            .and_then(Option::as_ref)
            .is_some_and(|stack| stack.item_id == GPS_MAP_DEVICE_ITEM_ID && stack.quantity > 0);
        if !is_in_slot {
            crate::logging::warning(
                "map_device",
                "Ignored a map-device action because the device is not in that active slot",
            );
            continue;
        }

        match action.action_id.as_str() {
            EQUIP_MAP_DEVICE_ACTION => {
                state.equipped = Some(EquippedMapDevice {
                    player: action.player,
                    active_slot: action.active_slot,
                });
                state.settings_open = false;
                state.map = None;
                state.last_center = None;
            }
            UNEQUIP_MAP_DEVICE_ACTION
                if state.is_equipped_for(action.player, action.active_slot) =>
            {
                clear_equipped_device(&mut state);
            }
            ADJUST_MAP_SETTINGS_ACTION
                if state.is_equipped_for(action.player, action.active_slot) =>
            {
                state.settings_open = true;
            }
            _ => {}
        }
    }
}

/// Refresh the sampled terrain periodically and whenever the player moves.
fn update_topographic_snapshot(
    time: Res<Time>,
    mut state: ResMut<MapDeviceState>,
    heights: Option<Res<TerrainHeights>>,
    elevation_range: MapElevationRange,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    world_settings: Option<Res<WorldTerrainSettings>>,
    players: Query<(&Transform, &PlayerInventory), With<Player>>,
) {
    let Some(equipped) = state.equipped else {
        state.map = None;
        state.last_center = None;
        state.refresh_elapsed = 0.0;
        return;
    };
    let Ok((transform, inventory)) = players.get(equipped.player) else {
        clear_equipped_device(&mut state);
        return;
    };
    let is_still_in_slot = inventory
        .active_slots()
        .get(equipped.active_slot)
        .and_then(Option::as_ref)
        .is_some_and(|stack| stack.item_id == GPS_MAP_DEVICE_ITEM_ID && stack.quantity > 0);
    if !is_still_in_slot {
        clear_equipped_device(&mut state);
        return;
    }
    let (Some(heights), Some(chunks), Some(world_settings)) = (
        heights.as_deref(),
        chunks.as_deref(),
        world_settings.as_deref(),
    ) else {
        return;
    };
    let color_height_range = elevation_range.get();

    let center = transform.translation.xz();
    state.refresh_elapsed += time.delta_secs().max(0.0);
    let moved = state
        .last_center
        .is_none_or(|last_center| last_center.distance_squared(center) >= 1.0);
    if state.map.is_some() && !moved && state.refresh_elapsed < MAP_REFRESH_SECONDS {
        return;
    }
    state.refresh_elapsed = 0.0;

    match TopographicMap::generate(
        center.to_array(),
        MAP_RADIUS_METRES,
        MAP_RESOLUTION,
        |x, z| terrain_height(heights, Some(chunks), Some(world_settings), x, z),
    ) {
        Ok(map) => {
            state.map = Some(map);
            state.color_height_range = color_height_range;
            state.map_revision = state.map_revision.wrapping_add(1);
            state.last_center = Some(center);
        }
        Err(error) => {
            state.map = None;
            crate::logging::error(
                "map_device",
                &format!("Could not generate the topographic map: {error}"),
            );
        }
    }
}

/// Clear the equipment, cached raster and any open device settings.
fn clear_equipped_device(state: &mut MapDeviceState) {
    state.equipped = None;
    state.settings_open = false;
    state.map = None;
    state.color_height_range = None;
    state.last_center = None;
    state.refresh_elapsed = 0.0;
}

fn player_marker_direction(rotation: Quat) -> egui::Vec2 {
    let forward = rotation * Vec3::NEG_Z;
    egui::vec2(forward.x, -forward.z).normalized()
}

/// Place a world X/Z position on the north-up map, excluding positions outside its circle.
fn other_player_map_offset(
    center_xz: Vec2,
    player_xz: Vec2,
    map_radius_px: f32,
) -> Option<egui::Vec2> {
    let relative = player_xz - center_xz;
    if !relative.is_finite() || relative.length_squared() > MAP_RADIUS_METRES * MAP_RADIUS_METRES {
        return None;
    }

    Some(egui::vec2(relative.x, -relative.y) * (map_radius_px / MAP_RADIUS_METRES))
}

fn other_player_marker_color(player_id: u64) -> egui::Color32 {
    match player_id % 4 {
        0 => egui::Color32::from_rgb(242, 140, 38),
        1 => egui::Color32::from_rgb(51, 128, 255),
        2 => egui::Color32::from_rgb(230, 97, 61),
        _ => egui::Color32::from_rgb(89, 204, 122),
    }
}

/// Draw the same facing arrow for the local player and remote map markers.
fn paint_player_marker(
    painter: &egui::Painter,
    center: egui::Pos2,
    direction: egui::Vec2,
    marker_size: f32,
    color: egui::Color32,
) {
    let side = egui::vec2(-direction.y, direction.x);
    let tip = center + direction * marker_size;
    let base = center - direction * marker_size * 0.72;
    painter.add(egui::Shape::convex_polygon(
        vec![
            tip,
            base + side * marker_size * 0.68,
            base - side * marker_size * 0.68,
        ],
        color,
        egui::Stroke::new(1.5, egui::Color32::from_gray(45)),
    ));
}

/// Draw the cached map and its size controls in the primary egui pass.
fn map_device_ui(
    mut contexts: EguiContexts,
    mut state: ResMut<MapDeviceState>,
    mut configuration: ResMut<GameConfiguration>,
    session: Res<MultiplayerSession>,
    mut texture_cache: Local<MapTextureCache>,
    players: Query<&Transform, With<Player>>,
    remote_avatars: Query<&Transform, Without<Player>>,
) {
    if state.map.is_none() && !state.settings_open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };

    if let Some(map) = state.map.as_ref() {
        if texture_cache.revision != Some(state.map_revision) {
            let rgba: Vec<u8> = map
                .rgba_pixels_with_height_range(state.color_height_range)
                .into_iter()
                .flatten()
                .collect();
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [map.resolution(), map.resolution()],
                &rgba,
            );
            if let Some(texture) = texture_cache.texture.as_mut() {
                texture.set(image, egui::TextureOptions::NEAREST);
            } else {
                texture_cache.texture = Some(ctx.load_texture(
                    "mtt_topographic_minimap",
                    image,
                    egui::TextureOptions::NEAREST,
                ));
            }
            texture_cache.revision = Some(state.map_revision);
        }

        if let Some(texture) = texture_cache.texture.as_ref() {
            let diameter = state.diameter_px.clamp(140.0, 360.0);
            egui::Area::new(egui::Id::new("mtt_topographic_minimap"))
                .anchor(egui::Align2::RIGHT_BOTTOM, [-18.0, -18.0])
                .order(egui::Order::Foreground)
                .interactable(false)
                .show(ctx, |ui| {
                    let (response, painter) =
                        ui.allocate_painter(egui::Vec2::splat(diameter), egui::Sense::hover());
                    let rect = response.rect;
                    painter.image(
                        texture.id(),
                        rect,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                    painter.circle_stroke(
                        rect.center(),
                        diameter * 0.5 - 1.0,
                        egui::Stroke::new(2.0, egui::Color32::from_gray(225)),
                    );
                    if configuration.map_device_show_other_players {
                        let map_center = Vec2::from_array(map.center_xz());
                        let marker_size = (diameter * 0.04).clamp(6.0, 10.0);
                        for (player_id, entity) in session.remote_avatars() {
                            let Ok(transform) = remote_avatars.get(entity) else {
                                continue;
                            };
                            let Some(offset) = other_player_map_offset(
                                map_center,
                                transform.translation.xz(),
                                diameter * 0.5,
                            ) else {
                                continue;
                            };
                            paint_player_marker(
                                &painter,
                                rect.center() + offset,
                                player_marker_direction(transform.rotation),
                                marker_size,
                                other_player_marker_color(player_id),
                            );
                        }
                    }
                    painter.text(
                        egui::pos2(rect.center().x, rect.top() + diameter * 0.12),
                        egui::Align2::CENTER_CENTER,
                        "N",
                        egui::FontId::proportional((diameter * 0.07).clamp(11.0, 18.0)),
                        egui::Color32::WHITE,
                    );
                    if let Some(equipped) = state.equipped {
                        if let Ok(transform) = players.get(equipped.player) {
                            let marker_size = (diameter * 0.045).clamp(7.0, 12.0);
                            paint_player_marker(
                                &painter,
                                rect.center(),
                                player_marker_direction(transform.rotation),
                                marker_size,
                                egui::Color32::WHITE,
                            );
                        }
                    }
                    painter.text(
                        egui::pos2(rect.center().x, rect.bottom() - diameter * 0.11),
                        egui::Align2::CENTER_CENTER,
                        "500 m",
                        egui::FontId::proportional((diameter * 0.055).clamp(10.0, 14.0)),
                        egui::Color32::WHITE,
                    );
                });
        }
    }

    if state.settings_open {
        let mut is_open = state.settings_open;
        egui::Window::new("Map Device Settings")
            .open(&mut is_open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("Choose the circular minimap's display size.");
                ui.add(egui::Slider::new(&mut state.diameter_px, 140.0..=360.0).text("Map size"));
                ui.checkbox(
                    &mut configuration.map_device_show_other_players,
                    "Show other players on Map?",
                );
            });
        state.settings_open = is_open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::inventory::{ItemCatalog, parse_item_catalog};

    #[test]
    fn radial_actions_only_equip_a_device_in_its_active_slot() {
        let mut app = App::new();
        app.add_message::<ItemRadialActionSelected>()
            .init_resource::<MapDeviceState>()
            .add_systems(Update, handle_map_device_actions);
        let catalog = parse_item_catalog(include_str!("../../data/items.xml"));
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, GPS_MAP_DEVICE_ITEM_ID, 1).unwrap();
        inventory.move_to_active(GPS_MAP_DEVICE_ITEM_ID, 2);
        let player = app.world_mut().spawn((Player, inventory)).id();

        app.world_mut().write_message(ItemRadialActionSelected {
            player,
            item_id: GPS_MAP_DEVICE_ITEM_ID,
            active_slot: 0,
            action_id: EQUIP_MAP_DEVICE_ACTION.to_string(),
        });
        app.update();
        assert!(
            !app.world()
                .resource::<MapDeviceState>()
                .is_equipped_for(player, 2)
        );

        app.world_mut().write_message(ItemRadialActionSelected {
            player,
            item_id: GPS_MAP_DEVICE_ITEM_ID,
            active_slot: 2,
            action_id: EQUIP_MAP_DEVICE_ACTION.to_string(),
        });
        app.update();
        assert!(
            app.world()
                .resource::<MapDeviceState>()
                .is_equipped_for(player, 2)
        );

        app.world_mut().write_message(ItemRadialActionSelected {
            player,
            item_id: GPS_MAP_DEVICE_ITEM_ID,
            active_slot: 2,
            action_id: ADJUST_MAP_SETTINGS_ACTION.to_string(),
        });
        app.update();
        assert!(app.world().resource::<MapDeviceState>().settings_open);
    }

    #[test]
    fn map_size_defaults_to_a_reasonable_circle() {
        assert_eq!(
            MapDeviceState::default().diameter_px,
            DEFAULT_MAP_DIAMETER_PX
        );
    }

    #[test]
    fn map_marker_points_in_the_player_facing_direction() {
        assert!((player_marker_direction(Quat::IDENTITY) - egui::vec2(0.0, 1.0)).length() < 1e-6);
        assert!(
            (player_marker_direction(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))
                - egui::vec2(-1.0, 0.0))
            .length()
                < 1e-6
        );
    }

    #[test]
    fn remote_markers_follow_the_north_up_map_and_stay_inside_its_range() {
        let center = Vec2::new(100.0, 50.0);
        let map_radius_px = 100.0;

        assert_eq!(
            other_player_map_offset(center, center + Vec2::new(25.0, 0.0), map_radius_px),
            Some(egui::vec2(10.0, 0.0))
        );
        assert_eq!(
            other_player_map_offset(center, center + Vec2::new(0.0, 25.0), map_radius_px),
            Some(egui::vec2(0.0, -10.0))
        );
        assert_eq!(
            other_player_map_offset(center, center + Vec2::new(0.0, -25.0), map_radius_px),
            Some(egui::vec2(0.0, 10.0))
        );
        assert_eq!(
            other_player_map_offset(center, center + Vec2::new(251.0, 0.0), map_radius_px),
            None
        );
    }

    #[test]
    fn catalog_contains_the_map_device() {
        let catalog: ItemCatalog = parse_item_catalog(include_str!("../../data/items.xml"));
        let item = catalog
            .get(GPS_MAP_DEVICE_ITEM_ID)
            .expect("GPS Map Device catalog entry");

        assert_eq!(item.name, "GPS Map Device");
        assert_eq!(
            catalog.radial_options(GPS_MAP_DEVICE_ITEM_ID),
            &[
                crate::inventory::ItemRadialOption {
                    id: EQUIP_MAP_DEVICE_ACTION.to_string(),
                    label: "Equip Map Device".to_string(),
                },
                crate::inventory::ItemRadialOption {
                    id: ADJUST_MAP_SETTINGS_ACTION.to_string(),
                    label: "Adjust Settings".to_string(),
                }
            ]
        );
    }
}
