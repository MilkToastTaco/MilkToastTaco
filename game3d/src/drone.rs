//! Placeable and pilotable FPV drone support.

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

use crate::inventory::{PlacedToolActivationSelected, GENERIC_DRONE_ITEM_ID};
use crate::notifications::{NotificationCenter, NotificationLevel};
use crate::player::{FollowCamera, LookAngles, Player};
use crate::tool_placement::{PlacedToolProp, PLACED_TOOL_PICKUP_RANGE};
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;

const TAKEOFF_CLEARANCE_METERS: f32 = 1.5;
const MINIMUM_GROUND_CLEARANCE_METERS: f32 = 0.2;
const MAX_HORIZONTAL_SPEED_METERS_PER_SECOND: f32 = 10.0;
const MAX_VERTICAL_SPEED_METERS_PER_SECOND: f32 = 4.0;
const HORIZONTAL_ACCELERATION: f32 = 5.0;
const YAW_RATE_RADIANS_PER_SECOND: f32 = 1.6;
const MAX_LEAN_RADIANS: f32 = 0.45;
const STRAFE_LEAN_FACTOR: f32 = 0.7;
const LANDING_ALTITUDE_LIMIT_METERS: f32 = 5.0;
const PROPELLER_SPIN_RADIANS_PER_SECOND: f32 = 70.0;
const FPV_FIELD_OF_VIEW_RADIANS: f32 = 100.0_f32.to_radians();

#[derive(Component)]
pub(crate) struct Drone {
    velocity: Vec3,
    yaw: f32,
    ground_position: Vec3,
}

impl Drone {
    fn at(transform: &Transform) -> Self {
        Self {
            velocity: Vec3::ZERO,
            yaw: transform.rotation.to_euler(EulerRot::YXZ).0,
            ground_position: transform.translation,
        }
    }

    pub(crate) fn grounded_transform(&self, transform: &Transform) -> Transform {
        let mut grounded = *transform;
        grounded.translation = self.ground_position;
        grounded.rotation = Quat::from_rotation_y(self.yaw);
        grounded
    }
}

#[derive(Component)]
struct DronePropeller {
    base_rotation: Quat,
    phase: f32,
    direction: f32,
}

#[derive(Resource, Default)]
pub(crate) struct DroneFlightState {
    pub(crate) active: bool,
    pub(crate) altitude_meters: f32,
    pub(crate) speed_meters_per_second: f32,
    drone: Option<Entity>,
    landing_requested: bool,
    escape_handled: bool,
    previous_field_of_view: Option<f32>,
}

impl DroneFlightState {
    pub(crate) fn controls(&self, entity: Entity) -> bool {
        self.active && self.drone == Some(entity)
    }

    pub(crate) fn consume_escape(&mut self) -> bool {
        if self.active {
            self.escape_handled = true;
            true
        } else {
            self.escape_handled
        }
    }
}

pub(crate) struct DronePlugin;

impl Plugin for DronePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DroneFlightState>()
            .add_systems(
                Update,
                (
                    initialize_placed_drones,
                    attach_drone_propellers,
                    activate_drone,
                    update_drone_flight,
                    animate_drone_propellers,
                )
                    .chain(),
            )
            .add_systems(EguiPrimaryContextPass, render_drone_hud);
    }
}

#[allow(clippy::type_complexity)]
fn initialize_placed_drones(
    mut commands: Commands,
    placed: Query<(Entity, &Transform, &PlacedToolProp), (Added<PlacedToolProp>, Without<Drone>)>,
) {
    for (entity, transform, placed) in &placed {
        if placed.item_id == GENERIC_DRONE_ITEM_ID {
            commands.entity(entity).insert(Drone::at(transform));
        }
    }
}

#[allow(clippy::type_complexity)]
fn attach_drone_propellers(
    mut commands: Commands,
    roots: Query<Entity, With<Drone>>,
    children: Query<&Children>,
    nodes: Query<(Entity, &Name, &Transform, Option<&DronePropeller>)>,
) {
    for root in &roots {
        for entity in children.iter_descendants(root) {
            let Ok((entity, name, transform, propeller)) = nodes.get(entity) else {
                continue;
            };
            if propeller.is_some() {
                continue;
            }
            let Some(direction) = propeller_direction(name.as_str()) else {
                continue;
            };
            commands.entity(entity).insert(DronePropeller {
                base_rotation: transform.rotation,
                phase: 0.0,
                direction,
            });
        }
    }
}

fn propeller_direction(name: &str) -> Option<f32> {
    match name {
        "drone_prop1" | "drone_prop3" => Some(1.0),
        "drone_prop2" | "drone_prop4" => Some(-1.0),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn activate_drone(
    mut activations: MessageReader<PlacedToolActivationSelected>,
    mut flight: ResMut<DroneFlightState>,
    mut drones: Query<
        (&mut Transform, &mut Drone, &PlacedToolProp),
        (Without<FollowCamera>, Without<Player>),
    >,
    players: Query<&Transform, With<Player>>,
    look: Res<LookAngles>,
    heights: Res<crate::maps::TerrainHeights>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    settings: Option<Res<WorldTerrainSettings>>,
    mut projections: Query<&mut Projection, With<FollowCamera>>,
    mut notifications: ResMut<NotificationCenter>,
) {
    if flight.active {
        return;
    }
    for activation in activations.read() {
        if activation.item_id != GENERIC_DRONE_ITEM_ID {
            continue;
        }
        let Ok(player) = players.get(activation.player) else {
            continue;
        };
        let Ok((mut transform, mut drone, placed)) = drones.get_mut(activation.target_entity)
        else {
            continue;
        };
        if placed.item_id != GENERIC_DRONE_ITEM_ID
            || placed.owner != activation.player
            || player.translation.distance(transform.translation) > PLACED_TOOL_PICKUP_RANGE
        {
            continue;
        }

        let ground_y = ground_height(
            &heights,
            chunks.as_deref(),
            settings.as_deref(),
            transform.translation.x,
            transform.translation.z,
            transform.translation.y,
        );
        drone.yaw = look.yaw;
        drone.velocity = Vec3::ZERO;
        drone.ground_position =
            Vec3::new(transform.translation.x, ground_y, transform.translation.z);
        transform.translation.y = ground_y + TAKEOFF_CLEARANCE_METERS;
        transform.rotation = Quat::from_rotation_y(drone.yaw);
        flight.active = true;
        flight.drone = Some(activation.target_entity);
        flight.landing_requested = false;
        flight.altitude_meters = TAKEOFF_CLEARANCE_METERS;
        flight.speed_meters_per_second = 0.0;
        flight.previous_field_of_view = set_fpv_field_of_view(&mut projections);
        notifications.notify_with_level(
            NotificationLevel::Success,
            "Drone connected. Press Esc to land.",
        );
        break;
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_drone_flight(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut flight: ResMut<DroneFlightState>,
    mut drones: Query<
        (&mut Transform, &mut Drone, &PlacedToolProp),
        (Without<FollowCamera>, Without<Player>),
    >,
    mut cameras: Query<&mut Transform, (With<FollowCamera>, Without<Player>)>,
    heights: Res<crate::maps::TerrainHeights>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    settings: Option<Res<WorldTerrainSettings>>,
    mut projections: Query<&mut Projection, With<FollowCamera>>,
    mut notifications: ResMut<NotificationCenter>,
) {
    if !keys.just_pressed(KeyCode::Escape) {
        flight.escape_handled = false;
    } else if flight.active {
        flight.escape_handled = true;
        if can_land_at_altitude(flight.altitude_meters) {
            flight.landing_requested = true;
        } else {
            notifications
                .notify_with_level(NotificationLevel::Warning, "You are too high to land.");
        }
    }
    if !flight.active {
        return;
    }
    let Some(drone_entity) = flight.drone else {
        finish_flight(&mut flight, &mut projections);
        return;
    };
    let Ok((mut transform, mut drone, placed)) = drones.get_mut(drone_entity) else {
        finish_flight(&mut flight, &mut projections);
        notifications.notify_with_level(
            NotificationLevel::Warning,
            "Drone connection lost. Camera returned to the player.",
        );
        return;
    };
    if placed.item_id != GENERIC_DRONE_ITEM_ID {
        finish_flight(&mut flight, &mut projections);
        return;
    }

    if flight.landing_requested {
        land_drone(
            &mut transform,
            &mut drone,
            &heights,
            chunks.as_deref(),
            settings.as_deref(),
        );
        flight.altitude_meters = 0.0;
        flight.speed_meters_per_second = 0.0;
        finish_flight(&mut flight, &mut projections);
        notifications.notify_with_level(NotificationLevel::Success, "Drone landed.");
        return;
    }

    let dt = time.delta_secs().clamp(0.0, 0.1);
    drone.yaw = (drone.yaw + yaw_input(&keys) * YAW_RATE_RADIANS_PER_SECOND * dt)
        .rem_euclid(std::f32::consts::TAU);
    let movement = movement_input(&keys);
    let yaw_rotation = Quat::from_rotation_y(drone.yaw);
    let horizontal_direction = yaw_rotation * Vec3::new(movement.x, 0.0, -movement.y);
    let target_horizontal = horizontal_direction * MAX_HORIZONTAL_SPEED_METERS_PER_SECOND;
    let smoothing = 1.0 - (-HORIZONTAL_ACCELERATION * dt).exp();
    drone.velocity.x += (target_horizontal.x - drone.velocity.x) * smoothing;
    drone.velocity.z += (target_horizontal.z - drone.velocity.z) * smoothing;
    drone.velocity.y = vertical_input(&keys) * MAX_VERTICAL_SPEED_METERS_PER_SECOND;

    let mut next_position = transform.translation + drone.velocity * dt;
    let ground_y = ground_height(
        &heights,
        chunks.as_deref(),
        settings.as_deref(),
        next_position.x,
        next_position.z,
        drone.ground_position.y,
    );
    let minimum_y = ground_y + MINIMUM_GROUND_CLEARANCE_METERS;
    if next_position.y < minimum_y {
        next_position.y = minimum_y;
        drone.velocity.y = 0.0;
    }
    transform.translation = next_position;
    drone.ground_position = Vec3::new(next_position.x, ground_y, next_position.z);
    transform.rotation = drone_rotation(drone.yaw, drone.velocity);
    flight.altitude_meters = (next_position.y - ground_y).max(0.0);
    flight.speed_meters_per_second = drone.velocity.length();

    let camera_position = transform.translation + transform.rotation * Vec3::new(0.0, 0.08, -0.16);
    for mut camera in &mut cameras {
        camera.translation = camera_position;
        camera.rotation = transform.rotation;
    }
}

fn animate_drone_propellers(
    time: Res<Time>,
    flight: Res<DroneFlightState>,
    children: Query<&Children>,
    mut propellers: Query<(&mut Transform, &mut DronePropeller)>,
) {
    if !flight.active {
        return;
    }
    let Some(drone) = flight.drone else {
        return;
    };
    let dt = time.delta_secs().clamp(0.0, 0.1);
    for entity in children.iter_descendants(drone) {
        let Ok((mut transform, mut propeller)) = propellers.get_mut(entity) else {
            continue;
        };
        propeller.phase = (propeller.phase
            + PROPELLER_SPIN_RADIANS_PER_SECOND * propeller.direction * dt)
            .rem_euclid(std::f32::consts::TAU);
        transform.rotation = propeller.base_rotation * Quat::from_rotation_y(propeller.phase);
    }
}

fn land_drone(
    transform: &mut Transform,
    drone: &mut Drone,
    heights: &crate::maps::TerrainHeights,
    chunks: Option<&WorldChunkNeighborhood>,
    settings: Option<&WorldTerrainSettings>,
) {
    let ground_y = ground_height(
        heights,
        chunks,
        settings,
        transform.translation.x,
        transform.translation.z,
        drone.ground_position.y,
    );
    transform.translation.y = ground_y;
    transform.rotation = Quat::from_rotation_y(drone.yaw);
    drone.velocity = Vec3::ZERO;
    drone.ground_position = Vec3::new(transform.translation.x, ground_y, transform.translation.z);
}

fn ground_height(
    heights: &crate::maps::TerrainHeights,
    chunks: Option<&WorldChunkNeighborhood>,
    settings: Option<&WorldTerrainSettings>,
    x: f32,
    z: f32,
    fallback: f32,
) -> f32 {
    crate::tool_placement::terrain_height(heights, chunks, settings, x, z).unwrap_or(fallback)
}

fn movement_input(keys: &ButtonInput<KeyCode>) -> Vec2 {
    let mut movement = Vec2::new(
        f32::from(keys.pressed(KeyCode::KeyD)) - f32::from(keys.pressed(KeyCode::KeyA)),
        f32::from(keys.pressed(KeyCode::KeyW)) - f32::from(keys.pressed(KeyCode::KeyS)),
    );
    if movement.length_squared() > 1.0 {
        movement = movement.normalize();
    }
    movement
}

fn yaw_input(keys: &ButtonInput<KeyCode>) -> f32 {
    f32::from(keys.pressed(KeyCode::ArrowLeft)) - f32::from(keys.pressed(KeyCode::ArrowRight))
}

fn vertical_input(keys: &ButtonInput<KeyCode>) -> f32 {
    f32::from(keys.pressed(KeyCode::ArrowUp)) - f32::from(keys.pressed(KeyCode::ArrowDown))
}

fn can_land_at_altitude(altitude_meters: f32) -> bool {
    altitude_meters <= LANDING_ALTITUDE_LIMIT_METERS
}

fn drone_rotation(yaw: f32, velocity: Vec3) -> Quat {
    let local_velocity = Quat::from_rotation_y(-yaw) * velocity;
    let pitch = (local_velocity.z / MAX_HORIZONTAL_SPEED_METERS_PER_SECOND * MAX_LEAN_RADIANS)
        .clamp(-MAX_LEAN_RADIANS, MAX_LEAN_RADIANS);
    let max_strafe_lean = MAX_LEAN_RADIANS * STRAFE_LEAN_FACTOR;
    let roll = (-local_velocity.x / MAX_HORIZONTAL_SPEED_METERS_PER_SECOND * max_strafe_lean)
        .clamp(-max_strafe_lean, max_strafe_lean);
    Quat::from_rotation_y(yaw) * Quat::from_euler(EulerRot::XYZ, pitch, 0.0, roll)
}

fn set_fpv_field_of_view(
    projections: &mut Query<&mut Projection, With<FollowCamera>>,
) -> Option<f32> {
    let Ok(mut projection) = projections.single_mut() else {
        return None;
    };
    let Projection::Perspective(perspective) = &mut *projection else {
        return None;
    };
    let previous = perspective.fov;
    perspective.fov = FPV_FIELD_OF_VIEW_RADIANS;
    Some(previous)
}

fn restore_field_of_view(
    projections: &mut Query<&mut Projection, With<FollowCamera>>,
    field_of_view: Option<f32>,
) {
    let (Some(field_of_view), Ok(mut projection)) = (field_of_view, projections.single_mut())
    else {
        return;
    };
    if let Projection::Perspective(perspective) = &mut *projection {
        perspective.fov = field_of_view;
    }
}

fn finish_flight(
    flight: &mut DroneFlightState,
    projections: &mut Query<&mut Projection, With<FollowCamera>>,
) {
    restore_field_of_view(projections, flight.previous_field_of_view.take());
    flight.active = false;
    flight.drone = None;
    flight.landing_requested = false;
}

fn render_drone_hud(mut contexts: EguiContexts, flight: Res<DroneFlightState>) {
    if !flight.active {
        return;
    }
    let Ok(context) = contexts.ctx_mut() else {
        return;
    };
    let altitude_color = if can_land_at_altitude(flight.altitude_meters) {
        egui::Color32::LIGHT_GREEN
    } else {
        egui::Color32::WHITE
    };
    egui::Area::new("mtt_game3d_drone_hud".into())
        .anchor(egui::Align2::LEFT_TOP, [16.0, 56.0])
        .interactable(false)
        .show(context, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(180))
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.heading(egui::RichText::new("DRONE FPV").color(egui::Color32::WHITE));
                    ui.label(
                        egui::RichText::new(format!("Altitude: {:.1} m", flight.altitude_meters))
                            .color(altitude_color),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "Speed: {:.1} m/s",
                            flight.speed_meters_per_second
                        ))
                        .color(egui::Color32::WHITE),
                    );
                    ui.weak("W/A/S/D move · Left/Right yaw · Up/Down altitude · Esc land");
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drone_controls_normalize_diagonal_movement_and_climb() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyW);
        keys.press(KeyCode::KeyD);
        keys.press(KeyCode::ArrowUp);

        let movement = movement_input(&keys);
        assert!((movement.length() - 1.0).abs() < 1e-6);
        assert_eq!(vertical_input(&keys), 1.0);
        assert!(
            drone_rotation(0.0, Vec3::new(0.0, 0.0, -10.0))
                .to_euler(EulerRot::XYZ)
                .0
                < 0.0
        );
    }

    #[test]
    fn a_strafes_left_and_d_strafes_right() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyA);
        assert_eq!(movement_input(&keys).x, -1.0);

        keys.release(KeyCode::KeyA);
        keys.press(KeyCode::KeyD);
        assert_eq!(movement_input(&keys).x, 1.0);
    }

    #[test]
    fn strafe_roll_opposes_velocity_and_is_reduced_by_thirty_percent() {
        let (_, _, right_roll) =
            drone_rotation(0.0, Vec3::X * MAX_HORIZONTAL_SPEED_METERS_PER_SECOND)
                .to_euler(EulerRot::XYZ);
        let (_, _, left_roll) =
            drone_rotation(0.0, Vec3::NEG_X * MAX_HORIZONTAL_SPEED_METERS_PER_SECOND)
                .to_euler(EulerRot::XYZ);

        let expected_lean = MAX_LEAN_RADIANS * STRAFE_LEAN_FACTOR;
        assert!((right_roll + expected_lean).abs() < 1e-6);
        assert!((left_roll - expected_lean).abs() < 1e-6);
    }

    #[test]
    fn left_right_arrows_yaw_in_opposite_directions() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::ArrowLeft);
        assert_eq!(yaw_input(&keys), 1.0);

        keys.release(KeyCode::ArrowLeft);
        keys.press(KeyCode::ArrowRight);
        assert_eq!(yaw_input(&keys), -1.0);
    }

    #[test]
    fn landing_is_allowed_only_when_the_altitude_readout_is_green() {
        assert!(can_land_at_altitude(5.0));
        assert!(can_land_at_altitude(1.5));
        assert!(!can_land_at_altitude(5.01));
    }

    #[test]
    fn all_named_propellers_receive_alternating_spin_directions() {
        assert_eq!(propeller_direction("drone_prop1"), Some(1.0));
        assert_eq!(propeller_direction("drone_prop2"), Some(-1.0));
        assert_eq!(propeller_direction("drone_prop3"), Some(1.0));
        assert_eq!(propeller_direction("drone_prop4"), Some(-1.0));
        assert_eq!(propeller_direction("body"), None);
    }

    #[test]
    fn saving_a_flying_drone_uses_its_grounded_position() {
        let mut world = World::new();
        let owner = world.spawn_empty().id();
        let drone = world
            .spawn((
                Transform::from_xyz(12.0, 30.0, -4.0).with_rotation(Quat::from_euler(
                    EulerRot::XYZ,
                    0.4,
                    0.7,
                    -0.2,
                )),
                PlacedToolProp {
                    item_id: GENERIC_DRONE_ITEM_ID,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
                Drone {
                    velocity: Vec3::new(3.0, 0.0, -4.0),
                    yaw: 0.7,
                    ground_position: Vec3::new(12.0, 8.0, -4.0),
                },
            ))
            .id();
        world.insert_resource(DroneFlightState {
            active: true,
            drone: Some(drone),
            ..default()
        });

        let saved = crate::storage::save_placed_tools(&world, owner).unwrap();
        let expected_rotation = Quat::from_rotation_y(0.7);

        assert_eq!(
            saved[0]["translation"],
            serde_json::json!([12.0, 8.0, -4.0])
        );
        assert_eq!(
            saved[0]["rotation"],
            serde_json::json!([
                expected_rotation.x,
                expected_rotation.y,
                expected_rotation.z,
                expected_rotation.w
            ])
        );
    }

    #[test]
    fn saving_an_unpiloted_drone_keeps_its_current_transform() {
        let mut world = World::new();
        let owner = world.spawn_empty().id();
        let current = Transform::from_xyz(20.0, 9.0, 5.0).with_rotation(Quat::from_euler(
            EulerRot::XYZ,
            0.2,
            0.4,
            -0.1,
        ));
        world.spawn((
            current,
            PlacedToolProp {
                item_id: GENERIC_DRONE_ITEM_ID,
                owner,
                rotation_degrees: 0.0,
                head_angle_degrees: 0.0,
            },
            Drone {
                velocity: Vec3::ZERO,
                yaw: 0.7,
                ground_position: Vec3::new(12.0, 8.0, -4.0),
            },
        ));

        let saved = crate::storage::save_placed_tools(&world, owner).unwrap();
        assert_eq!(saved[0]["translation"], serde_json::json!([20.0, 9.0, 5.0]));
        assert_eq!(
            saved[0]["rotation"],
            serde_json::json!([
                current.rotation.x,
                current.rotation.y,
                current.rotation.z,
                current.rotation.w
            ])
        );
    }

    #[test]
    fn world_save_restores_a_drone_at_its_saved_ground_position_and_heading() {
        let catalog = crate::inventory::parse_item_catalog(
            r#"<items>
                <item><item_name>Drone</item_name><item_id>9013</item_id><weight>1</weight>
                    <placement_model>3D/misc/mtt_drone_generic_1.glb</placement_model></item>
            </items>"#,
        );
        let mut inventory = crate::inventory::PlayerInventory::default();
        inventory.add(&catalog, GENERIC_DRONE_ITEM_ID, 1).unwrap();
        assert!(inventory.move_to_active(GENERIC_DRONE_ITEM_ID, 0));
        inventory
            .place_from_active(0, GENERIC_DRONE_ITEM_ID)
            .unwrap();

        let mut source = World::new();
        source.insert_resource(catalog.clone());
        source.insert_resource(crate::inventory::NearbyInventory::default());
        let owner = source.spawn((Player, inventory)).id();
        let drone = source
            .spawn((
                Transform::from_xyz(12.0, 30.0, -4.0),
                PlacedToolProp {
                    item_id: GENERIC_DRONE_ITEM_ID,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
                Drone {
                    velocity: Vec3::ZERO,
                    yaw: 0.7,
                    ground_position: Vec3::new(12.0, 8.0, -4.0),
                },
            ))
            .id();
        source.insert_resource(DroneFlightState {
            active: true,
            drone: Some(drone),
            ..default()
        });
        let saved = crate::inventory::save_state(&source).unwrap();

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::world_serialization::WorldSerializationPlugin,
        ));
        app.world_mut().insert_resource(catalog);
        app.world_mut()
            .insert_resource(crate::inventory::NearbyInventory::default());
        app.world_mut().spawn(Player);
        crate::inventory::load_state(app.world_mut(), &saved).unwrap();
        app.add_systems(Update, initialize_placed_drones);
        app.update();

        let (position, yaw, ground_position) = app
            .world()
            .iter_entities()
            .find_map(|entity| {
                let position = entity.get::<Transform>()?.translation;
                let drone = entity.get::<Drone>()?;
                Some((position, drone.yaw, drone.ground_position))
            })
            .expect("restored drone");
        assert_eq!(position, Vec3::new(12.0, 8.0, -4.0));
        assert!((yaw - 0.7).abs() < 1e-5);
        assert_eq!(ground_position, Vec3::new(12.0, 8.0, -4.0));
    }
}
