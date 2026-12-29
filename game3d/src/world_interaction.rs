//! Reusable physics-backed interaction for objects in the Game3D world.

use avian3d::prelude::*;
use bevy::input::mouse::{MouseButton, MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy_egui::EguiContexts;

use crate::drone::DroneFlightState;
use crate::editor::EditorState;
use crate::electrical::{CarBattery, SolarPanel};
use crate::inventory::{InventoryMenu, ItemCatalog, RadialMenu};
use crate::jobs::JobBoardMenu;
use crate::player::{FollowCamera, Player};
use crate::radio::WalkieTalkieState;
use crate::shop::ShopMenu;
use crate::storage::StorageContainerInventory;
use crate::surveying::SurveyingController;
use crate::tool_placement::{PlacedToolAdjustment, PlacedToolProp, ToolPlacementState};
use crate::vehicle::Driving;
use crate::vehicle_menu::VehicleMenu;
use crate::wires::{WireModeState, WireNetwork};

const PLAYER_REACH_METERS: f32 = 3.0;
const MIN_HOLD_DISTANCE_METERS: f32 = 0.5;
const HOLD_DISTANCE_STEP_METERS: f32 = 0.25;
const HOLD_SPRING_STIFFNESS: f32 = 180.0;
const HOLD_SPRING_DAMPING: f32 = 28.0;
const MAX_HOLD_FORCE_NEWTONS: f32 = 1_200.0;
const HOLD_COLLISION_CLEARANCE_METERS: f32 = 0.02;
const DEFAULT_ANGULAR_DAMPING: f32 = 0.2;
const HELD_ANGULAR_DAMPING: f32 = 2.5;
const HELD_ROTATION_RADIANS_PER_PIXEL: f32 = 0.005;
const SETTLE_SPEED_METERS_PER_SECOND: f32 = 0.12;
const SETTLE_TIME_SECONDS: f32 = 0.5;

/// Marks an entity as a physics-backed object the player can pick up.
///
/// Add this component to a world entity with a `Transform` to use the
/// interaction system outside the item-placement flow. Placed item roots can
/// opt into collision geometry generated from their loaded model meshes.
#[derive(Component, Clone, Debug)]
pub struct HoldableObject {
    radius_m: f32,
    model_colliders: bool,
    mass_kg: f32,
    break_force_n: f32,
    held: bool,
    settle_time: f32,
}

impl HoldableObject {
    /// Creates a holdable object with a spherical collision proxy.
    pub fn new(radius_m: f32, mass_kg: f32, break_force_n: f32) -> Result<Self, String> {
        if !radius_m.is_finite() || !(0.03..=2.0).contains(&radius_m) {
            return Err("holdable collider radius must be between 0.03 and 2 metres".to_string());
        }
        if !mass_kg.is_finite() || !(0.05..=1_000.0).contains(&mass_kg) {
            return Err("holdable mass must be between 0.05 and 1,000 kg".to_string());
        }
        if !break_force_n.is_finite() || !(1.0..=10_000.0).contains(&break_force_n) {
            return Err("holdable break force must be between 1 and 10,000 N".to_string());
        }
        Ok(Self {
            radius_m,
            model_colliders: false,
            mass_kg,
            break_force_n,
            held: false,
            settle_time: 0.0,
        })
    }

    /// Builds convex collider pieces from each mesh in the loaded model hierarchy.
    pub fn from_model(mass_kg: f32, break_force_n: f32) -> Result<Self, String> {
        let mut holdable = Self::new(0.25, mass_kg, break_force_n)?;
        holdable.model_colliders = true;
        Ok(holdable)
    }
}

#[derive(Resource, Default)]
pub(crate) struct HeldObject {
    pub(crate) entity: Option<Entity>,
    distance_m: f32,
}

pub(crate) struct WorldInteractionPlugin;

impl Plugin for WorldInteractionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HeldObject>().add_systems(
            Update,
            (
                register_placed_holdables,
                initialize_holdable_physics,
                update_world_interaction,
            )
                .chain(),
        );
    }
}

fn register_placed_holdables(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    placed: Query<(Entity, &PlacedToolProp), Without<HoldableObject>>,
) {
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for (entity, placed) in &placed {
        let Some(item) = catalog.get(placed.item_id) else {
            continue;
        };
        if !item.holdable {
            continue;
        }
        match HoldableObject::from_model(item.hold_mass_kg, item.hold_break_force_n) {
            Ok(holdable) => {
                commands.entity(entity).insert(holdable);
            }
            Err(error) => crate::logging::warning(
                "world_interaction",
                &format!("Could not make item {} holdable: {error}", placed.item_id),
            ),
        }
    }
}

fn initialize_holdable_physics(
    mut commands: Commands,
    added: Query<(Entity, &HoldableObject), Added<HoldableObject>>,
) {
    for (entity, holdable) in &added {
        let mut entity_commands = commands.entity(entity);
        entity_commands.insert((
            RigidBody::Static,
            CollisionEventsEnabled,
            Mass(holdable.mass_kg),
            AngularDamping(DEFAULT_ANGULAR_DAMPING),
            ConstantForce::default(),
        ));
        if holdable.model_colliders {
            entity_commands.insert(ColliderConstructorHierarchy::new(
                ColliderConstructor::ConvexDecompositionFromMesh,
            ));
        } else {
            let radius = holdable.radius_m;
            entity_commands.insert(Collider::compound(vec![(
                Vec3::Y * radius,
                Quat::IDENTITY,
                Collider::sphere(radius),
            )]));
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_world_interaction(
    time: Res<Time>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut motion: MessageReader<MouseMotion>,
    mut scroll: MessageReader<MouseWheel>,
    mut commands: Commands,
    mut held: ResMut<HeldObject>,
    players: Query<(Entity, &Transform), With<Player>>,
    cameras: Query<&Transform, With<FollowCamera>>,
    mut objects: Query<
        (
            Entity,
            &mut Transform,
            &mut HoldableObject,
            Option<&mut ConstantForce>,
            Option<&LinearVelocity>,
            Option<&mut AngularVelocity>,
            Option<&RigidBody>,
            Option<&mut AngularDamping>,
            Option<&RigidBodyColliders>,
            Option<&StorageContainerInventory>,
            Option<&CarBattery>,
            Option<&SolarPanel>,
        ),
        (Without<Player>, Without<FollowCamera>),
    >,
    blockers: InteractionBlockers,
    wires: Option<Res<WireNetwork>>,
    mut egui_contexts: EguiContexts,
    spatial: SpatialQuery,
    contacts: Option<Res<ContactGraph>>,
    physics_time: Option<Res<Time<Physics>>>,
) {
    let mouse_delta = motion.read().map(|event| event.delta).sum::<Vec2>();
    let pointer_busy = egui_contexts
        .ctx_mut()
        .map(|context| context.egui_wants_pointer_input())
        .unwrap_or(true);
    let blocked = blockers.is_blocked() || pointer_busy;
    let player = players.single().ok();
    let camera = cameras.single().ok();

    if let Some(entity) = held.entity {
        let Ok((
            _,
            mut transform,
            mut holdable,
            force,
            velocity,
            angular_velocity,
            _,
            angular_damping,
            colliders,
            _,
            _,
            _,
        )) = objects.get_mut(entity)
        else {
            held.entity = None;
            return;
        };

        let physics_delta = physics_time
            .as_deref()
            .map(Time::delta_secs)
            .unwrap_or(1.0 / 120.0)
            .max(f32::EPSILON);
        let impact_impulse = contacts
            .as_deref()
            .map(|graph| {
                let body_impulse = graph
                    .contact_pairs_with(entity)
                    .filter(|pair| pair.is_touching())
                    .map(|pair| pair.total_normal_impulse_magnitude())
                    .sum::<f32>();
                let attached_impulse = colliders
                    .into_iter()
                    .flat_map(|body_colliders| body_colliders.iter())
                    .map(|collider| {
                        graph
                            .contact_pairs_with(collider)
                            .filter(|pair| pair.is_touching())
                            .map(|pair| pair.total_normal_impulse_magnitude())
                            .sum::<f32>()
                    })
                    .sum::<f32>();
                body_impulse + attached_impulse
            })
            .unwrap_or_default();
        let impact_force = collision_force_newtons(impact_impulse, physics_delta);

        let impact_threshold = holdable.break_force_n + holdable.mass_kg * 9.81;
        if impact_force >= impact_threshold {
            holdable.held = false;
            holdable.settle_time = 0.0;
            if let Some(mut force) = force {
                force.0 = Vec3::ZERO;
            }
            set_angular_damping(
                angular_damping,
                &mut commands,
                entity,
                DEFAULT_ANGULAR_DAMPING,
            );
            held.entity = None;
            crate::logging::note(
                "world_interaction",
                "A hard collision released the held object",
            );
        } else if !mouse.pressed(MouseButton::Right) || blocked {
            holdable.held = false;
            holdable.settle_time = 0.0;
            if let Some(mut force) = force {
                force.0 = Vec3::ZERO;
            }
            set_angular_damping(
                angular_damping,
                &mut commands,
                entity,
                DEFAULT_ANGULAR_DAMPING,
            );
            held.entity = None;
        } else {
            let (Some((_, player_transform)), Some(camera)) = (player, camera) else {
                holdable.held = false;
                holdable.settle_time = 0.0;
                if let Some(mut force) = force {
                    force.0 = Vec3::ZERO;
                }
                set_angular_damping(
                    angular_damping,
                    &mut commands,
                    entity,
                    DEFAULT_ANGULAR_DAMPING,
                );
                held.entity = None;
                return;
            };
            if keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight) {
                rotate_held_object(&mut transform, camera, mouse_delta);
                if let Some(mut angular_velocity) = angular_velocity {
                    angular_velocity.0 = Vec3::ZERO;
                }
            }
            let target = hold_target(player_transform.translation, camera, held.distance_m);
            let target = clamp_held_target(
                target,
                transform.translation,
                colliders,
                &blockers.collider_shapes,
                &spatial,
                entity,
            );
            let current_velocity = velocity.map_or(Vec3::ZERO, |velocity| velocity.0);
            let spring_force = ((target - transform.translation) * HOLD_SPRING_STIFFNESS
                - current_velocity * HOLD_SPRING_DAMPING)
                .clamp_length_max(MAX_HOLD_FORCE_NEWTONS);
            if let Some(mut force) = force {
                force.0 = spring_force;
            } else {
                commands.entity(entity).insert(ConstantForce(spring_force));
            }
            set_angular_damping(angular_damping, &mut commands, entity, HELD_ANGULAR_DAMPING);
            holdable.settle_time = 0.0;
        }
    }

    if held.entity.is_none() && !blocked && mouse.just_pressed(MouseButton::Right) {
        if let (Some((player_entity, player_transform)), Some(camera)) = (player, camera) {
            let ray_direction = camera.forward();
            let camera_offset = camera.translation - player_transform.translation;
            let ray_distance = camera_offset.length() + PLAYER_REACH_METERS;
            let filter = SpatialQueryFilter::from_excluded_entities([player_entity]);
            if let Some(hit) = spatial.cast_ray(
                camera.translation,
                ray_direction,
                ray_distance,
                true,
                &filter,
            ) {
                let target_entity = blockers
                    .collider_bodies
                    .get(hit.entity)
                    .map_or(hit.entity, |collider| collider.body);
                if let Ok((
                    target,
                    target_transform,
                    mut holdable,
                    _,
                    _,
                    _,
                    _,
                    _,
                    _,
                    storage,
                    battery,
                    solar_panel,
                )) = objects.get_mut(target_entity)
                {
                    if player_transform
                        .translation
                        .distance(target_transform.translation)
                        <= PLAYER_REACH_METERS
                        && holdable_is_available(storage, battery, solar_panel, wires.as_deref())
                    {
                        let distance = player_transform
                            .translation
                            .distance(target_transform.translation)
                            .clamp(MIN_HOLD_DISTANCE_METERS, PLAYER_REACH_METERS);
                        holdable.held = true;
                        holdable.settle_time = 0.0;
                        held.entity = Some(target);
                        held.distance_m = distance;
                        commands.entity(target).insert((
                            RigidBody::Dynamic,
                            LinearVelocity::ZERO,
                            AngularVelocity::ZERO,
                            AngularDamping(HELD_ANGULAR_DAMPING),
                            ConstantForce::default(),
                        ));
                    }
                }
            }
        }
    }

    if held.entity.is_some() && !blocked {
        let steps = scroll.read().map(scroll_steps).sum::<f32>();
        held.distance_m = adjusted_hold_distance(held.distance_m, steps);
    } else {
        for _ in scroll.read() {}
    }

    let Some(contacts) = contacts.as_deref() else {
        return;
    };
    for (
        entity,
        _,
        mut holdable,
        force,
        velocity,
        angular_velocity,
        rigid_body,
        _,
        colliders,
        ..,
    ) in &mut objects
    {
        if holdable.held || Some(entity) == held.entity {
            continue;
        }
        if rigid_body.is_some_and(|body| *body == RigidBody::Static) {
            continue;
        }
        let touching = contacts
            .contact_pairs_with(entity)
            .any(|pair| pair.is_touching())
            || colliders
                .into_iter()
                .flat_map(|body_colliders| body_colliders.iter())
                .any(|collider| {
                    contacts
                        .contact_pairs_with(collider)
                        .any(|pair| pair.is_touching())
                });
        let linear_speed = velocity.map_or(f32::INFINITY, |velocity| velocity.length());
        let angular_speed = angular_velocity.map_or(f32::INFINITY, |velocity| velocity.length());
        if touching
            && linear_speed <= SETTLE_SPEED_METERS_PER_SECOND
            && angular_speed <= SETTLE_SPEED_METERS_PER_SECOND
        {
            holdable.settle_time += time.delta_secs();
            if holdable.settle_time >= SETTLE_TIME_SECONDS {
                holdable.settle_time = 0.0;
                if let Some(mut force) = force {
                    force.0 = Vec3::ZERO;
                }
                commands.entity(entity).insert(RigidBody::Static);
            }
        } else {
            holdable.settle_time = 0.0;
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct InteractionBlockers<'w, 's> {
    editor: Res<'w, EditorState>,
    inventory: Res<'w, InventoryMenu>,
    radial: Res<'w, RadialMenu>,
    job_board: Res<'w, JobBoardMenu>,
    shop: Res<'w, ShopMenu>,
    vehicle_menu: Res<'w, VehicleMenu>,
    placement: Res<'w, ToolPlacementState>,
    adjustment: Res<'w, PlacedToolAdjustment>,
    driving: Res<'w, Driving>,
    wire_mode: Res<'w, WireModeState>,
    drone_flight: Res<'w, DroneFlightState>,
    walkie_talkie: Res<'w, WalkieTalkieState>,
    surveying: Res<'w, SurveyingController>,
    collider_bodies: Query<'w, 's, &'static ColliderOf>,
    collider_shapes: Query<'w, 's, (&'static Collider, &'static GlobalTransform)>,
}

impl InteractionBlockers<'_, '_> {
    fn is_blocked(&self) -> bool {
        self.editor.open
            || self.inventory.open
            || self.radial.open
            || self.job_board.open
            || self.shop.open
            || self.vehicle_menu.open
            || self.placement.active
            || self.adjustment.active
            || self.driving.vehicle.is_some()
            || self.wire_mode.active
            || self.drone_flight.active
            || self.walkie_talkie.open
            || self.surveying.open
    }
}

fn holdable_is_available(
    storage: Option<&StorageContainerInventory>,
    battery: Option<&CarBattery>,
    solar_panel: Option<&SolarPanel>,
    wires: Option<&WireNetwork>,
) -> bool {
    !storage.is_some_and(|storage| !storage.is_empty())
        && !battery
            .map(CarBattery::id)
            .or_else(|| solar_panel.map(SolarPanel::id))
            .is_some_and(|id| wires.is_some_and(|wires| wires.has_attached_cable(id)))
}

fn hold_target(player_position: Vec3, camera: &Transform, distance_m: f32) -> Vec3 {
    let forward = camera.forward().as_vec3();
    let camera_offset = camera.translation - player_position;
    let projected_offset = camera_offset.dot(forward);
    let perpendicular_sq = (camera_offset.length_squared() - projected_offset.powi(2)).max(0.0);
    let distance_along_ray =
        (-projected_offset + (distance_m.powi(2) - perpendicular_sq).max(0.0).sqrt()).max(0.0);
    camera.translation + forward * distance_along_ray
}

fn clamp_held_target(
    target: Vec3,
    current_position: Vec3,
    colliders: Option<&RigidBodyColliders>,
    collider_shapes: &Query<(&Collider, &GlobalTransform)>,
    spatial: &SpatialQuery,
    body: Entity,
) -> Vec3 {
    let displacement = target - current_position;
    let distance = displacement.length();
    let Ok(direction) = Dir3::new(displacement) else {
        return current_position;
    };
    let mut excluded_entities = vec![body];
    if let Some(colliders) = colliders {
        excluded_entities.extend(colliders.iter());
    }
    let filter = SpatialQueryFilter::from_excluded_entities(excluded_entities);
    let mut safe_distance = distance;

    if let Some(colliders) = colliders {
        for collider_entity in colliders.iter() {
            let Ok((collider, transform)) = collider_shapes.get(collider_entity) else {
                continue;
            };
            let mut config = ShapeCastConfig::from_max_distance(safe_distance);
            config.target_distance = HOLD_COLLISION_CLEARANCE_METERS;
            config.ignore_origin_penetration = true;
            if let Some(hit) = spatial.cast_shape(
                collider,
                transform.translation(),
                transform.rotation(),
                direction,
                &config,
                &filter,
            ) {
                safe_distance =
                    safe_distance.min((hit.distance - HOLD_COLLISION_CLEARANCE_METERS).max(0.0));
            }
        }
    }

    current_position + *direction * safe_distance
}

fn rotate_held_object(transform: &mut Transform, camera: &Transform, mouse_delta: Vec2) {
    let yaw = Quat::from_rotation_y(-mouse_delta.x * HELD_ROTATION_RADIANS_PER_PIXEL);
    let pitch = Quat::from_axis_angle(
        camera.right().as_vec3(),
        -mouse_delta.y * HELD_ROTATION_RADIANS_PER_PIXEL,
    );
    transform.rotation = yaw * pitch * transform.rotation;
}

fn set_angular_damping(
    damping: Option<Mut<'_, AngularDamping>>,
    commands: &mut Commands,
    entity: Entity,
    value: f32,
) {
    if let Some(mut damping) = damping {
        damping.0 = value;
    } else {
        commands.entity(entity).insert(AngularDamping(value));
    }
}

fn scroll_steps(event: &MouseWheel) -> f32 {
    let steps = match event.unit {
        MouseScrollUnit::Line => event.y,
        MouseScrollUnit::Pixel => event.y / 100.0,
    };
    if steps.is_finite() {
        steps
    } else {
        0.0
    }
}

fn adjusted_hold_distance(current: f32, steps: f32) -> f32 {
    (current + steps * HOLD_DISTANCE_STEP_METERS)
        .clamp(MIN_HOLD_DISTANCE_METERS, PLAYER_REACH_METERS)
}

fn collision_force_newtons(impulse_ns: f32, physics_delta: f32) -> f32 {
    if impulse_ns.is_finite() && physics_delta.is_finite() && physics_delta > 0.0 {
        impulse_ns / physics_delta
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::SystemState;
    use bevy::time::TimeUpdateStrategy;

    #[test]
    fn holdable_rejects_invalid_physics_configuration() {
        assert!(HoldableObject::new(0.0, 1.0, 500.0).is_err());
        assert!(HoldableObject::new(0.25, f32::INFINITY, 500.0).is_err());
        assert!(HoldableObject::new(0.25, 1.0, 0.0).is_err());
        assert!(HoldableObject::new(0.25, 1.0, 500.0).is_ok());
    }

    #[test]
    fn placed_models_use_static_mesh_based_physics_bodies() {
        let catalog = crate::inventory::parse_item_catalog(
            r#"<items>
                <item><item_name>Drone</item_name><item_id>9013</item_id><weight>0.8</weight>
                    <placement_model>3D/misc/drone.glb</placement_model>
                    <hold_mass_kg>2.5</hold_mass_kg>
                </item>
                <item><item_name>Surveyor's Total Station</item_name><item_id>9003</item_id>
                    <weight>4</weight><placement_model>3D/misc/total_station.glb</placement_model>
                    <holdable>false</holdable>
                </item>
            </items>"#,
        );
        let mut app = App::new();
        app.insert_resource(catalog).add_systems(
            Update,
            (register_placed_holdables, initialize_holdable_physics).chain(),
        );
        let owner = app.world_mut().spawn_empty().id();
        let entity = app
            .world_mut()
            .spawn((
                Transform::default(),
                PlacedToolProp {
                    item_id: 9013,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        let fixed = app
            .world_mut()
            .spawn((
                Transform::default(),
                PlacedToolProp {
                    item_id: 9003,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();
        let custom = app
            .world_mut()
            .spawn((
                Transform::default(),
                HoldableObject::new(0.2, 1.0, 500.0).unwrap(),
            ))
            .id();

        app.update();

        assert_eq!(
            app.world().get::<RigidBody>(entity),
            Some(&RigidBody::Static)
        );
        assert!(app
            .world()
            .get::<ColliderConstructorHierarchy>(entity)
            .is_some());
        assert!(app.world().get::<HoldableObject>(entity).is_some());
        assert_eq!(app.world().get::<Mass>(entity).unwrap().0, 2.5);
        assert!(app.world().get::<Collider>(entity).is_none());
        assert!(app.world().get::<HoldableObject>(fixed).is_none());
        assert!(app.world().get::<RigidBody>(fixed).is_none());
        assert!(app.world().get::<Collider>(custom).is_some());
    }

    #[test]
    fn held_collision_sweep_stops_before_solid_geometry() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::asset::AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
        ))
        .init_asset::<Mesh>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f64(1.0 / 60.0),
        ));
        let body = app
            .world_mut()
            .spawn((
                RigidBody::Dynamic,
                Collider::cuboid(0.5, 0.5, 0.5),
                Transform::default(),
            ))
            .id();
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(1.0, 1.0, 1.0),
            Transform::from_xyz(2.0, 0.0, 0.0),
        ));
        app.finish();
        app.cleanup();
        for _ in 0..4 {
            app.update();
        }

        let mut state: SystemState<(SpatialQuery, Query<(&Collider, &GlobalTransform)>)> =
            SystemState::new(app.world_mut());
        let (spatial, collider_shapes) = state.get(app.world()).unwrap();
        let target = clamp_held_target(
            Vec3::new(4.0, 0.0, 0.0),
            Vec3::ZERO,
            app.world().get::<RigidBodyColliders>(body),
            &collider_shapes,
            &spatial,
            body,
        );

        assert!(
            (1.0..1.25).contains(&target.x),
            "held target did not stop at the blocker: {target:?}"
        );
    }

    #[test]
    fn held_target_tracks_camera_aim_at_the_saved_player_distance() {
        let camera =
            Transform::from_xyz(0.0, 2.0, -7.5).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y);
        let target = hold_target(Vec3::new(0.0, 1.0, 0.0), &camera, 2.0);
        assert!((target.distance(Vec3::new(0.0, 1.0, 0.0)) - 2.0).abs() < 0.01);
        assert!(
            camera
                .forward()
                .dot((target - camera.translation).normalize())
                > 0.999
        );
    }

    #[test]
    fn item_cannot_be_held_while_storage_is_filled_or_cabled() {
        let mut container = StorageContainerInventory::new(9007, 150.0);
        let catalog = crate::inventory::parse_item_catalog(
            r#"<items>
                <item><item_name>Stored item</item_name><item_id>1</item_id><weight>1</weight></item>
            </items>"#,
        );
        container.add_one(&catalog, 1).unwrap();
        assert!(!holdable_is_available(Some(&container), None, None, None));
        let wires = WireNetwork::default();
        assert!(holdable_is_available(None, None, None, Some(&wires)));
    }

    #[test]
    fn hold_distance_scroll_is_clamped_to_reach() {
        let close = adjusted_hold_distance(
            1.0,
            scroll_steps(&MouseWheel {
                unit: MouseScrollUnit::Line,
                x: 0.0,
                y: -100.0,
                window: Entity::PLACEHOLDER,
                phase: bevy::input::touch::TouchPhase::Moved,
            }),
        );
        let far = adjusted_hold_distance(2.0, 100.0);
        assert_eq!(close, MIN_HOLD_DISTANCE_METERS);
        assert_eq!(far, PLAYER_REACH_METERS);
    }

    #[test]
    fn contact_impulse_is_converted_to_force_using_physics_step() {
        assert_eq!(collision_force_newtons(6.0, 0.01), 600.0);
        assert_eq!(collision_force_newtons(6.0, 0.0), 0.0);
    }

    #[test]
    fn hold_target_preserves_distance_for_first_person_camera_offset() {
        let camera = Transform::from_xyz(0.0, 1.72, 0.0).looking_to(Dir3::NEG_Z, Vec3::Y);
        let target = hold_target(Vec3::new(0.0, 1.0, 0.0), &camera, 2.0);
        assert!((target.distance(Vec3::new(0.0, 1.0, 0.0)) - 2.0).abs() < 0.01);
    }

    #[test]
    fn ctrl_mouse_rotation_changes_both_object_axes() {
        let camera = Transform::default();
        let mut object = Transform::default();
        rotate_held_object(&mut object, &camera, Vec2::new(100.0, 50.0));
        assert!(object.rotation.dot(Quat::IDENTITY).abs() < 0.999);
        assert!(object.rotation.is_finite());
    }

    #[test]
    fn model_based_objects_keep_their_original_mesh_collider_source() {
        let object = HoldableObject::from_model(2.5, 500.0).unwrap();
        assert!(object.model_colliders);
        assert!(HoldableObject::from_model(f32::INFINITY, 500.0).is_err());
    }
}
