//! Total Station controls, prism tracking and the visible surveying laser.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

use crate::inventory::{
    InventoryMenu, ItemCatalog, PlacedToolActivationSelected, PlacedToolAdjustmentSelected,
};
use crate::maps::TerrainHeights;
use crate::player::Player;
use crate::terrain::HeightSource;
use crate::tool_placement::{
    PLACED_TOOL_PICKUP_RANGE, PlacedToolAdjustment, PlacedToolProp,
    STATION_AUTO_AIM_TOLERANCE_METERS, StationAimTarget, TotalStationAnglesSet,
};
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;

const TOTAL_STATION_ITEM_ID: i32 = 9003;
const PRISM_POLE_ITEM_ID: i32 = 9004;
const MAX_TARGET_RANGE_METERS: f32 = 500.0;
const LASER_ALIGNED_TOLERANCE_METERS: f32 = 0.05;
const LASER_COLOR: Color = Color::srgb(1.0, 0.02, 0.02);

#[derive(Clone, Copy, Debug, PartialEq)]
struct LaserMeasurement {
    distance_meters: f32,
    horizontal_distance_meters: f32,
    target_elevation_meters: f32,
    azimuth_degrees: f32,
    vertical_angle_degrees: f32,
    along_beam_meters: f32,
    miss_distance_meters: f32,
    aligned: bool,
}

#[derive(Resource, Default)]
pub(crate) struct SurveyingController {
    pub(crate) open: bool,
    station: Option<Entity>,
    player: Option<Entity>,
    selected_target: Option<Entity>,
    laser_active: bool,
    measurement: Option<LaserMeasurement>,
}

impl SurveyingController {
    pub(crate) fn close(&mut self) {
        self.open = false;
    }

    fn clear(&mut self) {
        self.close();
        self.station = None;
        self.player = None;
        self.selected_target = None;
        self.laser_active = false;
        self.measurement = None;
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SurveyingPlugin;

impl Plugin for SurveyingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SurveyingController>()
            .add_systems(
                Update,
                (
                    activate_total_station,
                    update_station_aim_target,
                    update_total_station_laser,
                )
                    .chain(),
            )
            .add_systems(EguiPrimaryContextPass, total_station_controller);
    }
}

fn activate_total_station(
    mut activations: MessageReader<PlacedToolActivationSelected>,
    mut adjustment_actions: MessageWriter<PlacedToolAdjustmentSelected>,
    players: Query<&Transform, With<Player>>,
    placed_tools: Query<(&Transform, &PlacedToolProp)>,
    adjustment: Res<PlacedToolAdjustment>,
    mut controller: ResMut<SurveyingController>,
    mut inventory_menu: ResMut<InventoryMenu>,
) {
    for action in activations.read() {
        if adjustment.active {
            inventory_menu.status =
                Some("Finish adjusting the current tool before activating a Total Station.".into());
            continue;
        }
        let Ok(player_transform) = players.get(action.player) else {
            continue;
        };
        let Ok((station_transform, station)) = placed_tools.get(action.target_entity) else {
            continue;
        };
        if station.item_id != TOTAL_STATION_ITEM_ID
            || action.item_id != TOTAL_STATION_ITEM_ID
            || station.owner != action.player
            || player_transform
                .translation
                .distance_squared(station_transform.translation)
                > PLACED_TOOL_PICKUP_RANGE.powi(2)
        {
            continue;
        }

        let same_station = controller.station == Some(action.target_entity)
            && controller.player == Some(action.player);
        if !same_station {
            controller.clear();
        }
        controller.open = true;
        controller.station = Some(action.target_entity);
        controller.player = Some(action.player);
        adjustment_actions.write(PlacedToolAdjustmentSelected {
            player: action.player,
            item_id: TOTAL_STATION_ITEM_ID,
            target_entity: action.target_entity,
        });
        crate::logging::note("surveying", "Total Station controller opened");
    }
}

fn update_station_aim_target(
    mut controller: ResMut<SurveyingController>,
    catalog: Option<Res<ItemCatalog>>,
    mut aim_target: ResMut<StationAimTarget>,
    players: Query<(), With<Player>>,
    placed_tools: Query<(Entity, &GlobalTransform, &PlacedToolProp)>,
) {
    *aim_target = StationAimTarget::default();
    let (Some(station_entity), Some(player)) = (controller.station, controller.player) else {
        controller.clear();
        return;
    };
    let Ok(()) = players.get(player) else {
        controller.clear();
        return;
    };
    let Ok((_, station_transform, station)) = placed_tools.get(station_entity) else {
        controller.clear();
        return;
    };
    if station.item_id != TOTAL_STATION_ITEM_ID || station.owner != player {
        controller.clear();
        return;
    }
    aim_target.station = Some(station_entity);
    if !controller.laser_active {
        return;
    }
    let (Some(target_entity), Some(catalog)) = (controller.selected_target, catalog.as_deref())
    else {
        return;
    };
    let Ok((_, target_transform, target)) = placed_tools.get(target_entity) else {
        controller.selected_target = None;
        controller.laser_active = false;
        return;
    };
    if target.item_id != PRISM_POLE_ITEM_ID {
        controller.selected_target = None;
        controller.laser_active = false;
        return;
    }
    let Some(target_position) = prism_target_position(target_transform, catalog) else {
        return;
    };
    if station_transform.translation().distance(target_position) > MAX_TARGET_RANGE_METERS {
        controller.selected_target = None;
        controller.laser_active = false;
        return;
    }
    aim_target.position = Some(target_position);
}

#[allow(clippy::too_many_arguments)]
fn update_total_station_laser(
    mut controller: ResMut<SurveyingController>,
    catalog: Option<Res<ItemCatalog>>,
    heights: Option<Res<TerrainHeights>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    world_settings: Option<Res<WorldTerrainSettings>>,
    placed_tools: Query<(Entity, &GlobalTransform, &PlacedToolProp)>,
    root_children: Query<&Children>,
    nodes: Query<(Option<&Name>, Option<&Children>, Option<&GlobalTransform>)>,
    mut gizmos: Gizmos,
) {
    controller.measurement = None;
    if !controller.laser_active {
        return;
    }
    let (Some(station_entity), Some(target_entity), Some(catalog)) = (
        controller.station,
        controller.selected_target,
        catalog.as_deref(),
    ) else {
        return;
    };
    let Ok((_, station_transform, station)) = placed_tools.get(station_entity) else {
        return;
    };
    let Ok((_, target_transform, target)) = placed_tools.get(target_entity) else {
        return;
    };
    if station.item_id != TOTAL_STATION_ITEM_ID || target.item_id != PRISM_POLE_ITEM_ID {
        return;
    }
    let Some(target_position) = prism_target_position(target_transform, catalog) else {
        return;
    };
    let sensor_node = catalog
        .get(TOTAL_STATION_ITEM_ID)
        .and_then(|item| item.placement_adjustable_node.as_deref());
    let Some(sensor_node) =
        sensor_node.and_then(|name| find_named_node(station_entity, name, &root_children, &nodes))
    else {
        return;
    };
    let origin = sensor_node.translation();
    // The authored sensor housing faces backward, so the laser exits along its opposite axis.
    let direction = -sensor_node.forward().as_vec3().normalize_or_zero();
    let Some(measurement) = laser_measurement(origin, direction, target_position) else {
        return;
    };
    if station_transform.translation().distance(target_position) > MAX_TARGET_RANGE_METERS {
        return;
    }

    let beam_end = if measurement.aligned {
        target_position
    } else {
        laser_ground_hit(
            origin,
            direction,
            heights.as_deref(),
            chunks.as_deref(),
            world_settings.as_deref(),
        )
        .unwrap_or(origin + direction * MAX_TARGET_RANGE_METERS)
    };
    controller.measurement = Some(measurement);
    gizmos.line(origin, beam_end, LASER_COLOR);
}

fn find_named_node(
    root: Entity,
    node_name: &str,
    root_children: &Query<&Children>,
    nodes: &Query<(Option<&Name>, Option<&Children>, Option<&GlobalTransform>)>,
) -> Option<GlobalTransform> {
    let mut pending = root_children.get(root).ok()?.iter().collect::<Vec<_>>();
    while let Some(entity) = pending.pop() {
        let Ok((name, children, transform)) = nodes.get(entity) else {
            continue;
        };
        if name.is_some_and(|name| name.as_str() == node_name) {
            return transform.copied();
        }
        if let Some(children) = children {
            pending.extend(children.iter());
        }
    }
    None
}

fn prism_target_position(transform: &GlobalTransform, catalog: &ItemCatalog) -> Option<Vec3> {
    let pole_height = catalog
        .get(PRISM_POLE_ITEM_ID)?
        .placement_height_default_meters?;
    let position = transform.translation() + Vec3::Y * pole_height * transform.scale().y;
    position.is_finite().then_some(position)
}

fn laser_measurement(origin: Vec3, direction: Vec3, target: Vec3) -> Option<LaserMeasurement> {
    let direction = direction.normalize_or_zero();
    let displacement = target - origin;
    let distance_meters = displacement.length();
    if !origin.is_finite()
        || !target.is_finite()
        || !direction.is_finite()
        || direction == Vec3::ZERO
        || !distance_meters.is_finite()
        || distance_meters <= f32::EPSILON
    {
        return None;
    }

    let horizontal_distance_meters = Vec2::new(displacement.x, displacement.z).length();
    let along_beam_meters = displacement.dot(direction);
    let miss_distance_meters = (displacement - direction * along_beam_meters).length();
    Some(LaserMeasurement {
        distance_meters,
        horizontal_distance_meters,
        target_elevation_meters: target.y,
        azimuth_degrees: displacement
            .x
            .atan2(displacement.z)
            .to_degrees()
            .rem_euclid(360.0),
        vertical_angle_degrees: displacement
            .y
            .atan2(horizontal_distance_meters)
            .to_degrees(),
        along_beam_meters,
        miss_distance_meters,
        aligned: along_beam_meters > 0.0
            && along_beam_meters <= MAX_TARGET_RANGE_METERS
            && miss_distance_meters <= LASER_ALIGNED_TOLERANCE_METERS,
    })
}

fn locked_measurement(measurement: Option<LaserMeasurement>) -> Option<LaserMeasurement> {
    measurement.filter(|reading| reading.aligned)
}

fn terrain_height(
    heights: &TerrainHeights,
    chunks: Option<&WorldChunkNeighborhood>,
    world_settings: Option<&WorldTerrainSettings>,
    x: f32,
    z: f32,
) -> Option<f32> {
    if world_settings.is_some_and(|settings| settings.enabled) {
        chunks?.sample_render_height(x, z)
    } else {
        Some(heights.height(x, z))
    }
}

fn laser_ground_hit(
    origin: Vec3,
    direction: Vec3,
    heights: Option<&TerrainHeights>,
    chunks: Option<&WorldChunkNeighborhood>,
    world_settings: Option<&WorldTerrainSettings>,
) -> Option<Vec3> {
    let heights = heights?;
    for step in 1..=MAX_TARGET_RANGE_METERS as usize {
        let point = origin + direction * step as f32;
        let ground = terrain_height(heights, chunks, world_settings, point.x, point.z)?;
        if point.y <= ground {
            return Some(Vec3::new(point.x, ground, point.z));
        }
    }
    None
}

fn total_station_controller(
    mut contexts: EguiContexts,
    mut controller: ResMut<SurveyingController>,
    mut adjustment: ResMut<PlacedToolAdjustment>,
    mut notifications: Option<ResMut<crate::notifications::NotificationCenter>>,
    catalog: Option<Res<ItemCatalog>>,
    placed_tools: Query<(Entity, &GlobalTransform, &PlacedToolProp)>,
    mut angle_requests: MessageWriter<TotalStationAnglesSet>,
) {
    if !controller.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let station = controller.station;
    let station_position = station.and_then(|entity| {
        placed_tools
            .get(entity)
            .ok()
            .map(|(_, transform, _)| transform.translation())
    });
    let catalog = catalog.as_deref();
    let mut targets = station_position
        .into_iter()
        .flat_map(|station_position| {
            placed_tools
                .iter()
                .filter_map(move |(entity, transform, prop)| {
                    if prop.item_id != PRISM_POLE_ITEM_ID {
                        return None;
                    }
                    let target_position = prism_target_position(transform, catalog?)?;
                    let distance = station_position.distance(target_position);
                    (distance <= MAX_TARGET_RANGE_METERS).then_some((entity, distance))
                })
        })
        .collect::<Vec<_>>();
    targets.sort_by(|left, right| left.1.total_cmp(&right.1));

    let mut window_open = controller.open;
    let mut selected_target = None;
    let mut laser_toggle = false;
    let mut requested_angles = None;
    egui::Window::new("Total Station Controller")
        .id("mtt_game3d_total_station_controller".into())
        .default_width(430.0)
        .default_height(420.0)
        .resizable(true)
        .open(&mut window_open)
        .show(ctx, |ui| {
            ui.label("Prism Poles within 500 metres");
            egui::ScrollArea::vertical()
                .max_height(150.0)
                .show(ui, |ui| {
                    if targets.is_empty() {
                        ui.label("No Prism Poles are in range.");
                    }
                    for (entity, distance) in &targets {
                        let label = format!("Prism Pole {}  —  {:.1} m", entity.index(), distance);
                        if ui
                            .selectable_label(controller.selected_target == Some(*entity), label)
                            .clicked()
                        {
                            selected_target = Some(*entity);
                        }
                    }
                });

            if let Some(target) = selected_target {
                controller.selected_target = Some(target);
            }
            if controller.selected_target.is_some() {
                let button_label = if controller.laser_active {
                    "Deactivate Laser"
                } else {
                    "Activate Laser"
                };
                if ui.button(button_label).clicked() {
                    laser_toggle = true;
                }
            } else {
                ui.add_enabled(false, egui::Button::new("Select a Prism Pole"));
            }
            if laser_toggle {
                controller.laser_active = !controller.laser_active;
            }

            ui.separator();
            if !controller.laser_active {
                ui.label("Laser is off.");
            } else if let Some(reading) = locked_measurement(controller.measurement) {
                ui.colored_label(egui::Color32::LIGHT_GREEN, "Laser locked onto target");
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Distance: {:.2} m", reading.distance_meters));
                    ui.label(format!(
                        "Horizontal: {:.2} m",
                        reading.horizontal_distance_meters
                    ));
                    ui.label(format!(
                        "Elevation: {:.2} m",
                        reading.target_elevation_meters
                    ));
                    ui.label(format!("Azimuth: {:.2}°", reading.azimuth_degrees));
                    ui.label(format!(
                        "Vertical angle: {:+.2}°",
                        reading.vertical_angle_degrees
                    ));
                });
            } else if let Some(reading) = controller.measurement {
                if reading.along_beam_meters <= 0.0 {
                    ui.colored_label(egui::Color32::LIGHT_RED, "Target is behind the laser");
                } else {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        "Aim at the prism pole to lock on.",
                    );
                }
            } else {
                ui.label("Waiting for the Total Station model and selected prism pole...");
            }

            ui.separator();
            if let (Some(station), Some((mut rotation, mut tilt, max_tilt))) = (
                station,
                station.and_then(|station| adjustment.station_angles(station)),
            ) {
                ui.label("Aim the instrument");
                let rotation_changed = ui
                    .add(
                        egui::Slider::new(&mut rotation, 0.0..=359.75)
                            .step_by(0.25)
                            .text("Rotation"),
                    )
                    .changed();
                let tilt_changed = ui
                    .add(
                        egui::Slider::new(&mut tilt, -max_tilt..=max_tilt)
                            .step_by(0.25)
                            .text("Tilt"),
                    )
                    .changed();
                if rotation_changed || tilt_changed {
                    requested_angles = Some((station, rotation, tilt));
                }
                ui.label("Up/Down tilt; Left/Right rotate. The wheel rotates; Shift+wheel tilts.");
                ui.label("Rotation and tilt gauges show the current angles.");
                ui.label(format!(
                    "The instrument fine-aims automatically inside {:.0} m.",
                    STATION_AUTO_AIM_TOLERANCE_METERS
                ));
            } else {
                ui.label("Preparing the instrument controls...");
            }
        });

    if let Some((station, rotation_degrees, tilt_degrees)) = requested_angles {
        angle_requests.write(TotalStationAnglesSet {
            station,
            rotation_degrees,
            tilt_degrees,
        });
    }
    if !window_open {
        controller.close();
        crate::tool_placement::finish_adjustment_with_notification(
            &mut adjustment,
            notifications.as_deref_mut(),
        );
        crate::logging::note("surveying", "Total Station controller closed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn laser_measurements_report_distance_bearing_and_miss() {
        let origin = Vec3::new(0.0, 1.0, 0.0);
        let direction = Vec3::NEG_Z;
        let aligned = laser_measurement(origin, direction, Vec3::new(0.0, 1.0, -10.0))
            .expect("valid measurement");
        assert!(aligned.aligned);
        assert_eq!(aligned.distance_meters, 10.0);
        assert_eq!(aligned.azimuth_degrees, 180.0);
        assert_eq!(aligned.vertical_angle_degrees, 0.0);

        let off_axis = laser_measurement(origin, direction, Vec3::new(2.0, 1.0, -10.0))
            .expect("valid off-axis measurement");
        assert!(!off_axis.aligned);
        assert_eq!(off_axis.miss_distance_meters, 2.0);
        assert!((off_axis.azimuth_degrees - 168.69006).abs() < 0.001);
        assert!(locked_measurement(Some(off_axis)).is_none());

        let elevated = laser_measurement(origin, direction, Vec3::new(0.0, 2.0, -10.0))
            .expect("valid elevated target");
        assert!((elevated.vertical_angle_degrees - 5.710593).abs() < 0.001);
        assert_eq!(locked_measurement(Some(aligned)), Some(aligned));
    }

    #[test]
    fn laser_measurements_reject_invalid_or_out_of_range_direction_data() {
        assert!(laser_measurement(Vec3::ZERO, Vec3::ZERO, Vec3::Z).is_none());
        let behind = laser_measurement(Vec3::ZERO, Vec3::NEG_Z, Vec3::Z)
            .expect("finite target behind station");
        assert!(!behind.aligned);
        let too_far = laser_measurement(
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::new(0.0, 0.0, -MAX_TARGET_RANGE_METERS - 1.0),
        )
        .expect("finite target outside tracking range");
        assert!(!too_far.aligned);
    }

    #[test]
    fn laser_exits_opposite_the_sensor_housings_backward_facing_axis() {
        assert_eq!(
            -GlobalTransform::default()
                .forward()
                .as_vec3()
                .normalize_or_zero(),
            Vec3::Z
        );
    }

    #[test]
    fn closed_controller_keeps_its_active_laser_target() {
        let catalog = crate::inventory::parse_item_catalog(
            "<items>\
                <item><item_name>Total Station</item_name><item_id>9003</item_id><weight>4</weight></item>\
                <item><item_name>Prism Pole</item_name><item_id>9004</item_id><weight>1</weight>\
                    <placement_height_default_meters>2</placement_height_default_meters>\
                    <placement_height_min_meters>1</placement_height_min_meters>\
                    <placement_height_max_meters>3</placement_height_max_meters>\
                    <placement_height_step_meters>0.01</placement_height_step_meters>\
                    <placement_height_action_label>Adjust height</placement_height_action_label></item>\
            </items>",
        );
        let mut app = App::new();
        app.init_resource::<SurveyingController>()
            .init_resource::<StationAimTarget>()
            .insert_resource(catalog)
            .add_systems(Update, update_station_aim_target);

        let player = app.world_mut().spawn(Player).id();
        let station = app
            .world_mut()
            .spawn((
                GlobalTransform::IDENTITY,
                PlacedToolProp {
                    item_id: TOTAL_STATION_ITEM_ID,
                    owner: player,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        let target = app
            .world_mut()
            .spawn((
                GlobalTransform::from(Transform::from_xyz(0.0, 0.0, -10.0)),
                PlacedToolProp {
                    item_id: PRISM_POLE_ITEM_ID,
                    owner: player,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        {
            let mut controller = app.world_mut().resource_mut::<SurveyingController>();
            controller.station = Some(station);
            controller.player = Some(player);
            controller.selected_target = Some(target);
            controller.laser_active = true;
        }

        app.update();

        let aim_target = app.world().resource::<StationAimTarget>();
        assert_eq!(aim_target.station, Some(station));
        assert_eq!(aim_target.position, Some(Vec3::new(0.0, 2.0, -10.0)));
        assert!(!app.world().resource::<SurveyingController>().open);
    }

    #[test]
    fn activation_opens_only_for_the_nearby_station_owner() {
        let mut app = App::new();
        app.init_resource::<SurveyingController>()
            .init_resource::<PlacedToolAdjustment>()
            .init_resource::<InventoryMenu>()
            .add_message::<PlacedToolActivationSelected>()
            .add_message::<PlacedToolAdjustmentSelected>()
            .add_systems(Update, activate_total_station);

        let player = app.world_mut().spawn((Player, Transform::default())).id();
        let other_player = app.world_mut().spawn((Player, Transform::default())).id();
        let station = app
            .world_mut()
            .spawn((
                Transform::from_xyz(2.9, 0.0, 0.0),
                PlacedToolProp {
                    item_id: TOTAL_STATION_ITEM_ID,
                    owner: player,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        app.world_mut().write_message(PlacedToolActivationSelected {
            player: other_player,
            item_id: TOTAL_STATION_ITEM_ID,
            target_entity: station,
        });
        app.update();
        assert!(!app.world().resource::<SurveyingController>().open);

        app.world_mut().write_message(PlacedToolActivationSelected {
            player,
            item_id: TOTAL_STATION_ITEM_ID,
            target_entity: station,
        });
        app.update();
        let controller = app.world().resource::<SurveyingController>();
        assert!(controller.open);
        assert_eq!(controller.station, Some(station));
        assert_eq!(controller.player, Some(player));

        let target = app.world_mut().spawn_empty().id();
        {
            let mut controller = app.world_mut().resource_mut::<SurveyingController>();
            controller.selected_target = Some(target);
            controller.laser_active = true;
            controller.close();
            assert!(!controller.open);
            assert_eq!(controller.station, Some(station));
            assert_eq!(controller.selected_target, Some(target));
            assert!(controller.laser_active);
        }

        app.world_mut().write_message(PlacedToolActivationSelected {
            player,
            item_id: TOTAL_STATION_ITEM_ID,
            target_entity: station,
        });
        app.update();
        let controller = app.world().resource::<SurveyingController>();
        assert!(controller.open);
        assert_eq!(controller.selected_target, Some(target));
        assert!(controller.laser_active);
    }
}
