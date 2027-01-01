//! Reusable physics-backed interaction for objects in the Game3D world.

use avian3d::prelude::*;
use bevy::camera::primitives::Aabb;
use bevy::input::gamepad::{Gamepad, GamepadButton};
use bevy::input::mouse::{MouseButton, MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy_egui::EguiContexts;

use crate::drone::DroneFlightState;
use crate::editor::EditorState;
use crate::electrical::{CarBattery, SolarPanel};
use crate::gamepad_input;
use crate::inventory::{HoldColliderBox, InventoryMenu, ItemCatalog, RadialMenu};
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
const HOLD_COLLISION_CLEARANCE_METERS: f32 = 0.02;
const MAX_HOLD_RECOVERY_METERS: f32 = 1.0;
const HOLD_RECOVERY_ITERATIONS: usize = 8;
const HOLD_FOLLOW_SPEED_METERS_PER_SECOND: f32 = 8.0;
const HOLD_FOLLOW_RESPONSE_PER_SECOND: f32 = 12.0;
const HOLD_FOLLOW_MAX_DELTA_SECONDS: f32 = 0.1;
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
    box_collider: Option<HoldColliderBox>,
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
            box_collider: None,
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

    /// Uses a box proxy instead of per-mesh collisions for a model-backed item.
    pub fn with_box_collider(
        collider: HoldColliderBox,
        mass_kg: f32,
        break_force_n: f32,
    ) -> Result<Self, String> {
        if !collider.size_m.is_finite()
            || collider.size_m.min_element() < 0.01
            || collider.size_m.max_element() > 10.0
            || !collider.offset_m.is_finite()
            || collider.offset_m.abs().max_element() > 5.0
        {
            return Err("holdable box collider dimensions or offset are out of range".to_string());
        }
        let mut holdable = Self::new(0.25, mass_kg, break_force_n)?;
        holdable.box_collider = Some(collider);
        Ok(holdable)
    }

    pub(crate) fn mass_kg(&self) -> f32 {
        self.mass_kg
    }

    pub(crate) fn set_mass_kg(&mut self, mass_kg: f32) {
        if mass_kg.is_finite() && mass_kg >= 0.05 {
            self.mass_kg = mass_kg;
        }
    }
}

#[derive(Resource, Default)]
pub(crate) struct HeldObject {
    pub(crate) entity: Option<Entity>,
    distance_m: f32,
    pub(crate) gamepad_controlled: bool,
}

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct WorldInteractionSet;

/// Stores the angle of an XML-configured hinged node on a placed world item.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct OpenableHinge {
    pub(crate) angle_degrees: f32,
    node: Option<Entity>,
    base_transform: Option<Transform>,
}

impl OpenableHinge {
    pub(crate) fn with_angle(angle_degrees: f32) -> Self {
        Self {
            angle_degrees,
            ..default()
        }
    }
}

#[derive(Resource, Default)]
pub(crate) struct OpenableInteractionState {
    pub(crate) dragging: Option<Entity>,
    pub(crate) suppress_mouse_look: bool,
    gamepad_controlled: bool,
}

type OpenableNodeTransforms<'w, 's> = Query<
    'w,
    's,
    &'static mut Transform,
    (
        Without<PlacedToolProp>,
        Without<Player>,
        Without<FollowCamera>,
    ),
>;

pub(crate) struct WorldInteractionPlugin;

impl Plugin for WorldInteractionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HeldObject>()
            .init_resource::<OpenableInteractionState>()
            .add_systems(
                Update,
                (
                    register_placed_holdables,
                    crate::liquids::register_placed_liquid_containers,
                    register_placed_openables,
                    initialize_holdable_physics,
                    crate::liquids::synchronize_liquid_container_mass,
                )
                    .chain(),
            )
            .add_systems(
                Update,
                prepare_openable_drag
                    .after(register_placed_openables)
                    .before(crate::player::PlayerInputSet),
            )
            .add_systems(
                Update,
                (update_openable_hinges, update_world_interaction)
                    .chain()
                    .in_set(WorldInteractionSet)
                    .after(prepare_openable_drag)
                    .after(crate::player::PlayerInputSet),
            );
    }
}

fn register_placed_openables(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    placed: Query<(Entity, &PlacedToolProp), Without<OpenableHinge>>,
) {
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for (entity, prop) in &placed {
        if catalog
            .get(prop.item_id)
            .is_some_and(|item| item.openable_node.is_some())
        {
            commands.entity(entity).insert(OpenableHinge::default());
        }
    }
}

/// Captures right-drag input before camera look and only when the door mesh is aimed at.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn prepare_openable_drag(
    mouse: Res<ButtonInput<MouseButton>>,
    gamepads: Query<&Gamepad>,
    mut blockers: InteractionBlockers,
    held: Res<HeldObject>,
    players: Query<&Transform, With<Player>>,
    cameras: Query<&Transform, With<FollowCamera>>,
    mut placed: Query<
        (Entity, &Transform, &PlacedToolProp, &mut OpenableHinge),
        With<PlacedToolProp>,
    >,
    children: Query<&Children>,
    nodes: Query<(
        Option<&Name>,
        Option<&Children>,
        Option<&Aabb>,
        Option<&GlobalTransform>,
    )>,
    named_nodes: Query<(Option<&Name>, Option<&Children>)>,
    local_transforms: OpenableNodeTransforms<'_, '_>,
    catalog: Option<Res<ItemCatalog>>,
) {
    if blockers.openable.dragging.is_some() {
        blockers.openable.suppress_mouse_look = true;
        let still_active = if blockers.openable.gamepad_controlled {
            gamepad_input::button_pressed(&gamepads, GamepadButton::LeftTrigger2)
        } else {
            mouse.pressed(MouseButton::Right)
        };
        if !still_active || blockers.is_blocked() {
            blockers.openable.dragging = None;
        }
        return;
    }
    blockers.openable.suppress_mouse_look = false;
    let gamepad_pressed = gamepad_input::button_pressed(&gamepads, GamepadButton::LeftTrigger2);
    let mouse_pressed = mouse.just_pressed(MouseButton::Right);
    if (!mouse_pressed && !gamepad_pressed) || blockers.is_blocked() || held.entity.is_some() {
        return;
    }
    let (Ok(player_transform), Ok(camera)) = (players.single(), cameras.single()) else {
        return;
    };
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    let ray_direction = camera.forward().as_vec3();
    let mut nearest_target = None;
    let mut nearest_distance =
        PLAYER_REACH_METERS + camera.translation.distance(player_transform.translation);
    for (entity, _, prop, mut hinge) in &mut placed {
        let Some(node_name) = catalog
            .get(prop.item_id)
            .and_then(|item| item.openable_node.as_deref())
        else {
            continue;
        };
        if hinge.node.is_none() {
            if let Some((node, base_transform)) = find_openable_node(
                entity,
                node_name,
                &children,
                &named_nodes,
                &local_transforms,
            ) {
                hinge.node = Some(node);
                hinge.base_transform = Some(base_transform);
            } else {
                continue;
            }
        }
        let Some(node) = hinge.node else {
            continue;
        };
        let Ok((name, _, _, _)) = nodes.get(node) else {
            continue;
        };
        if !name.is_some_and(|name| name.as_str() == node_name) {
            continue;
        }
        let Some((bounds_min, bounds_max)) = openable_node_bounds(node, &nodes) else {
            continue;
        };
        if let Some(distance) = openable_target_distance(
            camera.translation,
            ray_direction,
            bounds_min,
            bounds_max,
            nearest_distance,
        ) {
            nearest_target = Some(entity);
            nearest_distance = distance;
        }
    }
    if nearest_target.is_some() {
        blockers.openable.dragging = nearest_target;
        blockers.openable.suppress_mouse_look = true;
        blockers.openable.gamepad_controlled = gamepad_pressed && !mouse_pressed;
    }
}

#[allow(clippy::too_many_arguments)]
fn update_openable_hinges(
    mouse: Res<ButtonInput<MouseButton>>,
    gamepads: Query<&Gamepad>,
    time: Res<Time>,
    mut motion: MessageReader<MouseMotion>,
    catalog: Option<Res<ItemCatalog>>,
    interaction: Res<OpenableInteractionState>,
    mut placed: Query<(Entity, &PlacedToolProp, &mut OpenableHinge)>,
    children: Query<&Children>,
    nodes: Query<(Option<&Name>, Option<&Children>)>,
    mut transforms: OpenableNodeTransforms<'_, '_>,
) {
    let delta_x = if interaction.dragging.is_some() && interaction.gamepad_controlled {
        for _ in motion.read() {}
        if gamepad_input::button_pressed(&gamepads, GamepadButton::LeftTrigger2) {
            gamepad_input::right_stick(&gamepads).x
                * gamepad_input::INTERACTION_STICK_SPEED
                * time.delta_secs()
        } else {
            0.0
        }
    } else if interaction.dragging.is_some() && mouse.pressed(MouseButton::Right) {
        motion.read().map(|event| event.delta.x).sum::<f32>()
    } else {
        for _ in motion.read() {}
        0.0
    };
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for (entity, prop, mut hinge) in &mut placed {
        let Some(item) = catalog.get(prop.item_id) else {
            continue;
        };
        let (
            Some(node_name),
            Some(axis),
            Some(min_angle),
            Some(max_angle),
            Some(degrees_per_pixel),
        ) = (
            item.openable_node.as_deref(),
            item.openable_rotation_axis.as_deref(),
            item.openable_min_angle_degrees,
            item.openable_max_angle_degrees,
            item.openable_drag_degrees_per_pixel,
        )
        else {
            continue;
        };
        if hinge.node.is_none() {
            if let Some((node, base_transform)) =
                find_openable_node(entity, node_name, &children, &nodes, &transforms)
            {
                hinge.node = Some(node);
                hinge.base_transform = Some(base_transform);
            } else {
                continue;
            }
        }
        if interaction.dragging == Some(entity) {
            hinge.angle_degrees = next_openable_angle(
                hinge.angle_degrees,
                delta_x * degrees_per_pixel,
                min_angle,
                max_angle,
            );
        }
        let (Some(node), Some(base_transform)) = (hinge.node, hinge.base_transform) else {
            continue;
        };
        let Ok(mut transform) = transforms.get_mut(node) else {
            hinge.node = None;
            hinge.base_transform = None;
            continue;
        };
        *transform = base_transform;
        transform.rotation = base_transform.rotation * hinge_rotation(axis, hinge.angle_degrees);
    }
}

fn openable_target_distance(
    ray_origin: Vec3,
    ray_direction: Vec3,
    bounds_min: Vec3,
    bounds_max: Vec3,
    max_distance: f32,
) -> Option<f32> {
    ray_aabb_distance(ray_origin, ray_direction, bounds_min, bounds_max)
        .filter(|distance| *distance <= max_distance)
}

pub(crate) fn openable_node_bounds(
    root: Entity,
    nodes: &Query<(
        Option<&Name>,
        Option<&Children>,
        Option<&Aabb>,
        Option<&GlobalTransform>,
    )>,
) -> Option<(Vec3, Vec3)> {
    let mut pending = vec![root];
    let mut bounds: Option<(Vec3, Vec3)> = None;
    while let Some(entity) = pending.pop() {
        let Ok((_, children, aabb, global_transform)) = nodes.get(entity) else {
            continue;
        };
        if let (Some(aabb), Some(global_transform)) = (aabb, global_transform) {
            let (minimum, maximum) = world_aabb(aabb, global_transform);
            bounds = Some(match bounds {
                Some((bounds_min, bounds_max)) => {
                    (bounds_min.min(minimum), bounds_max.max(maximum))
                }
                None => (minimum, maximum),
            });
        }
        if let Some(children) = children {
            pending.extend(children.iter());
        }
    }
    bounds
}

fn find_openable_node(
    root: Entity,
    node_name: &str,
    children: &Query<&Children>,
    nodes: &Query<(Option<&Name>, Option<&Children>)>,
    transforms: &OpenableNodeTransforms<'_, '_>,
) -> Option<(Entity, Transform)> {
    let mut pending = children.get(root).ok()?.iter().collect::<Vec<_>>();
    while let Some(entity) = pending.pop() {
        let Ok((name, descendants)) = nodes.get(entity) else {
            continue;
        };
        if name.is_some_and(|name| name.as_str() == node_name) {
            return Some((entity, *transforms.get(entity).ok()?));
        }
        if let Some(descendants) = descendants {
            pending.extend(descendants.iter());
        }
    }
    None
}

fn world_aabb(aabb: &Aabb, transform: &GlobalTransform) -> (Vec3, Vec3) {
    let center = Vec3::from(aabb.center);
    let half_extents = Vec3::from(aabb.half_extents);
    let mut minimum = Vec3::splat(f32::INFINITY);
    let mut maximum = Vec3::splat(f32::NEG_INFINITY);
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            for z in [-1.0, 1.0] {
                let corner = center + half_extents * Vec3::new(x, y, z);
                let world_corner = transform.transform_point(corner);
                minimum = minimum.min(world_corner);
                maximum = maximum.max(world_corner);
            }
        }
    }
    (minimum, maximum)
}

pub(crate) fn ray_aabb_distance(
    origin: Vec3,
    direction: Vec3,
    minimum: Vec3,
    maximum: Vec3,
) -> Option<f32> {
    let mut near = 0.0_f32;
    let mut far = f32::INFINITY;
    for axis in 0..3 {
        let origin = origin[axis];
        let direction = direction[axis];
        let minimum = minimum[axis];
        let maximum = maximum[axis];
        if direction.abs() <= f32::EPSILON {
            if !(minimum..=maximum).contains(&origin) {
                return None;
            }
            continue;
        }
        let mut first = (minimum - origin) / direction;
        let mut second = (maximum - origin) / direction;
        if first > second {
            std::mem::swap(&mut first, &mut second);
        }
        near = near.max(first);
        far = far.min(second);
        if near > far {
            return None;
        }
    }
    far.is_finite().then_some(near)
}

fn next_openable_angle(current: f32, delta: f32, min: f32, max: f32) -> f32 {
    (current + delta).clamp(min, max)
}

fn hinge_rotation(axis: &str, angle_degrees: f32) -> Quat {
    let axis = match axis {
        "x" => Vec3::X,
        "z" => Vec3::Z,
        _ => Vec3::Y,
    };
    Quat::from_axis_angle(axis, angle_degrees.to_radians())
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
        let holdable = match item.hold_collider_box {
            Some(collider) => HoldableObject::with_box_collider(
                collider,
                item.hold_mass_kg,
                item.hold_break_force_n,
            ),
            None => HoldableObject::from_model(item.hold_mass_kg, item.hold_break_force_n),
        };
        match holdable {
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
        if let Some(box_collider) = holdable.box_collider {
            entity_commands.insert(Collider::compound(vec![(
                box_collider.offset_m,
                Quat::IDENTITY,
                Collider::cuboid(
                    box_collider.size_m.x,
                    box_collider.size_m.y,
                    box_collider.size_m.z,
                ),
            )]));
        } else if holdable.model_colliders {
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
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    controller: ControllerInteractionInput,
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
    let gamepad_trigger_pressed =
        gamepad_input::button_pressed(&controller.gamepads, GamepadButton::LeftTrigger2);
    let gamepad_trigger_just_pressed =
        gamepad_input::button_just_pressed(&controller.gamepads, GamepadButton::LeftTrigger2);
    let gamepad_stick_delta = gamepad_input::right_stick(&controller.gamepads)
        * gamepad_input::INTERACTION_STICK_SPEED
        * controller.time.delta_secs();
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
            _,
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
            held.gamepad_controlled = false;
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
            release_held_body(
                &mut commands,
                entity,
                &mut transform,
                colliders,
                &blockers.collider_shapes,
                &spatial,
            );
            held.entity = None;
            held.gamepad_controlled = false;
            crate::logging::note(
                "world_interaction",
                "A hard collision released the held object",
            );
        } else if blocked
            || (held.gamepad_controlled && !gamepad_trigger_pressed)
            || (!held.gamepad_controlled && !mouse.pressed(MouseButton::Right))
        {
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
            release_held_body(
                &mut commands,
                entity,
                &mut transform,
                colliders,
                &blockers.collider_shapes,
                &spatial,
            );
            held.entity = None;
            held.gamepad_controlled = false;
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
                release_held_body(
                    &mut commands,
                    entity,
                    &mut transform,
                    colliders,
                    &blockers.collider_shapes,
                    &spatial,
                );
                held.entity = None;
                held.gamepad_controlled = false;
                return;
            };
            let rotate_with_gamepad = held.gamepad_controlled && gamepad_trigger_pressed;
            if keys.pressed(KeyCode::ControlLeft)
                || keys.pressed(KeyCode::ControlRight)
                || rotate_with_gamepad
            {
                let previous_transform = *transform;
                let delta = if rotate_with_gamepad {
                    mouse_delta + gamepad_stick_delta
                } else {
                    mouse_delta
                };
                rotate_held_object(&mut transform, camera, delta);
                if !held_rotation_is_clear(
                    &previous_transform,
                    transform.rotation,
                    colliders,
                    &blockers.collider_shapes,
                    &spatial,
                    entity,
                ) {
                    transform.rotation = previous_transform.rotation;
                }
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
            transform.translation = smooth_held_translation(
                transform.translation,
                target,
                controller.time.delta_secs(),
            );
            if let Some(mut force) = force {
                force.0 = Vec3::ZERO;
            }
            set_angular_damping(angular_damping, &mut commands, entity, HELD_ANGULAR_DAMPING);
            holdable.settle_time = 0.0;
        }
    }

    if held.entity.is_none()
        && blockers.openable.dragging.is_none()
        && !blocked
        && (mouse.just_pressed(MouseButton::Right) || gamepad_trigger_just_pressed)
    {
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
                    mut target_transform,
                    mut holdable,
                    _,
                    _,
                    _,
                    _,
                    _,
                    colliders,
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
                        let colliders_ready = colliders
                            .is_some_and(|body_colliders| body_colliders.iter().next().is_some());
                        if !colliders_ready
                            || !depenetrate_held_object(
                                &mut target_transform,
                                colliders,
                                &blockers.collider_shapes,
                                &spatial,
                                target,
                            )
                        {
                            crate::logging::warning(
                                "world_interaction",
                                "Cannot pick up this object until its collision shape is ready and clear",
                            );
                        } else {
                            let distance = player_transform
                                .translation
                                .distance(target_transform.translation)
                                .clamp(MIN_HOLD_DISTANCE_METERS, PLAYER_REACH_METERS);
                            holdable.held = true;
                            holdable.settle_time = 0.0;
                            held.entity = Some(target);
                            held.distance_m = distance;
                            held.gamepad_controlled = gamepad_trigger_just_pressed
                                && !mouse.just_pressed(MouseButton::Right);
                            commands.entity(target).insert((
                                RigidBody::Kinematic,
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
            holdable.settle_time += controller.time.delta_secs();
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
struct ControllerInteractionInput<'w, 's> {
    time: Res<'w, Time>,
    gamepads: Query<'w, 's, &'static Gamepad>,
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
    openable: ResMut<'w, OpenableInteractionState>,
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

pub(crate) fn holdable_is_available(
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

/// Eases a held object toward its collision-safe target without frame-rate jumps.
fn smooth_held_translation(current: Vec3, target: Vec3, delta_secs: f32) -> Vec3 {
    let offset = target - current;
    let distance = offset.length();
    if !distance.is_finite() || !delta_secs.is_finite() || delta_secs <= 0.0 {
        return current;
    }
    if distance <= 0.001 {
        return target;
    }

    let delta_secs = delta_secs.min(HOLD_FOLLOW_MAX_DELTA_SECONDS);
    let eased_step = distance * (1.0 - (-HOLD_FOLLOW_RESPONSE_PER_SECOND * delta_secs).exp());
    let max_step = HOLD_FOLLOW_SPEED_METERS_PER_SECOND * delta_secs;
    current + offset * (eased_step.min(max_step) / distance)
}

fn rotate_held_object(transform: &mut Transform, camera: &Transform, mouse_delta: Vec2) {
    let yaw = Quat::from_rotation_y(-mouse_delta.x * HELD_ROTATION_RADIANS_PER_PIXEL);
    let pitch = Quat::from_axis_angle(
        camera.right().as_vec3(),
        -mouse_delta.y * HELD_ROTATION_RADIANS_PER_PIXEL,
    );
    transform.rotation = yaw * pitch * transform.rotation;
}

fn held_rotation_is_clear(
    transform: &Transform,
    candidate_rotation: Quat,
    colliders: Option<&RigidBodyColliders>,
    collider_shapes: &Query<(&Collider, &GlobalTransform)>,
    spatial: &SpatialQuery,
    body: Entity,
) -> bool {
    held_pose_is_clear(
        transform,
        transform.translation,
        candidate_rotation,
        colliders,
        collider_shapes,
        spatial,
        body,
    )
}

fn held_pose_is_clear(
    transform: &Transform,
    candidate_translation: Vec3,
    candidate_rotation: Quat,
    colliders: Option<&RigidBodyColliders>,
    collider_shapes: &Query<(&Collider, &GlobalTransform)>,
    spatial: &SpatialQuery,
    body: Entity,
) -> bool {
    let Some(colliders) = colliders else {
        return false;
    };
    let mut excluded_entities = vec![body];
    excluded_entities.extend(colliders.iter());
    let filter = SpatialQueryFilter::from_excluded_entities(excluded_entities);

    let mut checked_any = false;
    for collider_entity in colliders.iter() {
        let Ok((collider, global_transform)) = collider_shapes.get(collider_entity) else {
            continue;
        };
        checked_any = true;
        let local_position = (transform.rotation.inverse()
            * (global_transform.translation() - transform.translation))
            / transform.scale;
        let local_rotation = transform.rotation.inverse() * global_transform.rotation();
        let candidate_position =
            candidate_translation + candidate_rotation * (local_position * transform.scale);
        let candidate_collider_rotation = candidate_rotation * local_rotation;
        if !spatial
            .shape_intersections(
                collider,
                candidate_position,
                candidate_collider_rotation,
                &filter,
            )
            .is_empty()
        {
            return false;
        }
    }
    checked_any
}

fn depenetrate_held_object(
    transform: &mut Transform,
    colliders: Option<&RigidBodyColliders>,
    collider_shapes: &Query<(&Collider, &GlobalTransform)>,
    spatial: &SpatialQuery,
    body: Entity,
) -> bool {
    if held_pose_is_clear(
        transform,
        transform.translation,
        transform.rotation,
        colliders,
        collider_shapes,
        spatial,
        body,
    ) {
        return true;
    }

    let original_translation = transform.translation;
    let is_clear_at_height = |height: f32| {
        held_pose_is_clear(
            transform,
            original_translation + Vec3::Y * height,
            transform.rotation,
            colliders,
            collider_shapes,
            spatial,
            body,
        )
    };
    if !is_clear_at_height(MAX_HOLD_RECOVERY_METERS) {
        return false;
    }

    let mut low = 0.0;
    let mut high = MAX_HOLD_RECOVERY_METERS;
    for _ in 0..HOLD_RECOVERY_ITERATIONS {
        let midpoint = (low + high) * 0.5;
        if is_clear_at_height(midpoint) {
            high = midpoint;
        } else {
            low = midpoint;
        }
    }

    let recovered_translation =
        original_translation + Vec3::Y * (high + HOLD_COLLISION_CLEARANCE_METERS);
    if held_pose_is_clear(
        transform,
        recovered_translation,
        transform.rotation,
        colliders,
        collider_shapes,
        spatial,
        body,
    ) {
        transform.translation = recovered_translation;
        true
    } else {
        false
    }
}

fn release_held_body(
    commands: &mut Commands,
    entity: Entity,
    transform: &mut Transform,
    colliders: Option<&RigidBodyColliders>,
    collider_shapes: &Query<(&Collider, &GlobalTransform)>,
    spatial: &SpatialQuery,
) {
    depenetrate_held_object(transform, colliders, collider_shapes, spatial, entity);
    commands
        .entity(entity)
        .insert(dynamic_release_components(transform));
}

fn dynamic_release_components(
    transform: &Transform,
) -> (
    RigidBody,
    Position,
    Rotation,
    LinearVelocity,
    AngularVelocity,
) {
    (
        RigidBody::Dynamic,
        Position::new(transform.translation),
        Rotation::from(transform.rotation),
        LinearVelocity::ZERO,
        AngularVelocity::ZERO,
    )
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
    if steps.is_finite() { steps } else { 0.0 }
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
    fn ray_hits_only_the_openable_mesh_bounds() {
        let bounds_min = Vec3::new(-0.5, -1.0, -0.1);
        let bounds_max = Vec3::new(0.5, 1.0, 0.1);
        assert_eq!(
            ray_aabb_distance(
                Vec3::new(0.0, 0.0, 2.0),
                Vec3::NEG_Z,
                bounds_min,
                bounds_max
            ),
            Some(1.9)
        );
        assert_eq!(
            ray_aabb_distance(
                Vec3::new(0.6, 0.0, 2.0),
                Vec3::NEG_Z,
                bounds_min,
                bounds_max
            ),
            None
        );
    }

    #[test]
    fn openable_target_uses_surface_reach_not_ground_level_model_origin() {
        let player_position = Vec3::ZERO;
        let camera_position = Vec3::new(0.0, 1.0, 0.0);
        let model_origin = Vec3::new(0.0, 0.0, -3.5);
        let bounds_min = Vec3::new(-0.5, 0.5, -4.0);
        let bounds_max = Vec3::new(0.5, 1.5, -3.0);
        let distance = openable_target_distance(
            camera_position,
            Vec3::NEG_Z,
            bounds_min,
            bounds_max,
            PLAYER_REACH_METERS + camera_position.distance(player_position),
        );

        assert!(model_origin.distance(player_position) > PLAYER_REACH_METERS);
        assert!(distance.is_some());
    }

    #[test]
    fn openable_target_bounds_include_mesh_primitive_children() {
        let mut world = World::new();
        let root = world
            .spawn((Name::new("door"), GlobalTransform::default()))
            .id();
        for x in [-1.0, 2.0] {
            let primitive = world
                .spawn((
                    Aabb {
                        center: Vec3A::ZERO,
                        half_extents: Vec3A::splat(0.5),
                    },
                    GlobalTransform::from(Transform::from_xyz(x, 0.0, 0.0)),
                ))
                .id();
            world.entity_mut(root).add_child(primitive);
        }

        let mut node_query = world.query::<(
            Option<&Name>,
            Option<&Children>,
            Option<&Aabb>,
            Option<&GlobalTransform>,
        )>();
        let bounds = openable_node_bounds(root, &node_query.query(&world));
        assert_eq!(
            bounds,
            Some((Vec3::new(-1.5, -0.5, -0.5), Vec3::new(2.5, 0.5, 0.5)))
        );
    }

    #[test]
    fn openable_rotation_stays_within_configured_limits() {
        assert_eq!(next_openable_angle(80.0, 25.0, -90.0, 90.0), 90.0);
        assert_eq!(next_openable_angle(-80.0, -25.0, -90.0, 90.0), -90.0);
        assert!((hinge_rotation("y", 90.0) * Vec3::X).distance(Vec3::NEG_Z) < 0.0001);
    }

    #[test]
    fn dragging_an_openable_rotates_only_its_configured_mesh_node() {
        let catalog = crate::inventory::parse_item_catalog(
            r#"<items>
                <item><item_name>Door</item_name><item_id>9017</item_id><weight>25</weight>
                    <openable_node>door</openable_node><openable_rotation_axis>y</openable_rotation_axis>
                    <openable_min_angle_degrees>-90</openable_min_angle_degrees>
                    <openable_max_angle_degrees>90</openable_max_angle_degrees>
                    <openable_drag_degrees_per_pixel>0.5</openable_drag_degrees_per_pixel>
                </item>
            </items>"#,
        );
        let mut app = App::new();
        app.insert_resource(catalog)
            .init_resource::<OpenableInteractionState>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<Time>()
            .add_message::<MouseMotion>()
            .add_systems(Update, update_openable_hinges);
        let owner = app.world_mut().spawn_empty().id();
        let prop = app
            .world_mut()
            .spawn((
                Transform::default(),
                PlacedToolProp {
                    item_id: 9017,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
                OpenableHinge::default(),
            ))
            .id();
        let door = app
            .world_mut()
            .spawn((Name::new("door"), Transform::default()))
            .id();
        let frame = app
            .world_mut()
            .spawn((Name::new("doorframe"), Transform::default()))
            .id();
        app.world_mut().entity_mut(prop).add_child(door);
        app.world_mut().entity_mut(prop).add_child(frame);
        app.update();

        app.world_mut()
            .resource_mut::<OpenableInteractionState>()
            .dragging = Some(prop);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.world_mut().write_message(MouseMotion {
            delta: Vec2::new(100.0, 0.0),
        });
        app.update();

        let angle = app
            .world()
            .get::<OpenableHinge>(prop)
            .unwrap()
            .angle_degrees;
        assert_eq!(angle, 50.0);
        let door_rotation = app.world().get::<Transform>(door).unwrap().rotation;
        let frame_rotation = app.world().get::<Transform>(frame).unwrap().rotation;
        assert!(door_rotation.abs_diff_eq(Quat::from_rotation_y(50.0_f32.to_radians()), 0.0001));
        assert!(frame_rotation.abs_diff_eq(Quat::IDENTITY, 0.0001));
    }

    #[test]
    fn holdable_rejects_invalid_physics_configuration() {
        assert!(HoldableObject::new(0.0, 1.0, 500.0).is_err());
        assert!(HoldableObject::new(0.25, f32::INFINITY, 500.0).is_err());
        assert!(HoldableObject::new(0.25, 1.0, 0.0).is_err());
        assert!(HoldableObject::new(0.25, 1.0, 500.0).is_ok());
    }

    #[test]
    fn held_rotation_cannot_turn_model_colliders_into_the_ground() {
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
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(10.0, 1.0, 10.0),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ));
        let body = app
            .world_mut()
            .spawn((
                RigidBody::Static,
                Collider::cuboid(2.0, 1.0, 0.5),
                Transform::from_xyz(0.0, 1.0, 0.0),
            ))
            .id();
        app.finish();
        app.cleanup();
        for _ in 0..4 {
            app.update();
        }

        let mut state: SystemState<(SpatialQuery, Query<(&Collider, &GlobalTransform)>)> =
            SystemState::new(app.world_mut());
        let (spatial, collider_shapes) = state.get(app.world()).unwrap();
        let transform = app.world().get::<Transform>(body).unwrap();
        let colliders = app.world().get::<RigidBodyColliders>(body);
        let candidate_rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);

        assert!(held_rotation_is_clear(
            transform,
            transform.rotation,
            colliders,
            &collider_shapes,
            &spatial,
            body,
        ));
        assert!(!held_rotation_is_clear(
            transform,
            candidate_rotation,
            colliders,
            &collider_shapes,
            &spatial,
            body,
        ));
    }

    #[test]
    fn pickup_recovers_a_model_collider_that_starts_inside_the_ground() {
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
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(10.0, 1.0, 10.0),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ));
        let body = app
            .world_mut()
            .spawn((
                RigidBody::Static,
                Collider::cuboid(0.5, 1.0, 0.5),
                Transform::from_xyz(0.0, 0.25, 0.0),
            ))
            .id();
        app.finish();
        app.cleanup();
        for _ in 0..4 {
            app.update();
        }

        let mut state: SystemState<(SpatialQuery, Query<(&Collider, &GlobalTransform)>)> =
            SystemState::new(app.world_mut());
        let (spatial, collider_shapes) = state.get(app.world()).unwrap();
        let mut transform = *app.world().get::<Transform>(body).unwrap();
        let original_transform = transform;
        let colliders = app.world().get::<RigidBodyColliders>(body);

        assert!(!held_pose_is_clear(
            &transform,
            transform.translation,
            transform.rotation,
            colliders,
            &collider_shapes,
            &spatial,
            body,
        ));
        assert!(depenetrate_held_object(
            &mut transform,
            colliders,
            &collider_shapes,
            &spatial,
            body,
        ));
        assert!(transform.translation.y > 0.5);
        assert!(
            held_pose_is_clear(
                &original_transform,
                transform.translation,
                transform.rotation,
                colliders,
                &collider_shapes,
                &spatial,
                body,
            ),
            "recovered pose still overlaps at y={}",
            transform.translation.y
        );
    }

    #[test]
    fn released_battery_box_proxy_lands_on_the_ground() {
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
        app.world_mut().spawn((
            RigidBody::Static,
            Collider::cuboid(10.0, 1.0, 10.0),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ));
        let body = app
            .world_mut()
            .spawn((
                RigidBody::Static,
                Collider::compound(vec![(
                    Vec3::Y * 0.11,
                    Quat::IDENTITY,
                    Collider::cuboid(0.22, 0.22, 0.35),
                )]),
                Mass(18.0),
                Transform::from_xyz(0.0, -0.1, 0.0),
            ))
            .id();
        app.finish();
        app.cleanup();
        for _ in 0..4 {
            app.update();
        }

        let mut transform = *app.world().get::<Transform>(body).unwrap();
        {
            let mut state: SystemState<(SpatialQuery, Query<(&Collider, &GlobalTransform)>)> =
                SystemState::new(app.world_mut());
            let (spatial, collider_shapes) = state.get(app.world()).unwrap();
            let colliders = app.world().get::<RigidBodyColliders>(body);
            assert!(depenetrate_held_object(
                &mut transform,
                colliders,
                &collider_shapes,
                &spatial,
                body,
            ));
        }
        app.world_mut().entity_mut(body).insert((
            RigidBody::Kinematic,
            Position::new(transform.translation),
            Rotation::from(transform.rotation),
        ));
        app.update();

        let held_transform = *app.world().get::<Transform>(body).unwrap();
        app.world_mut()
            .entity_mut(body)
            .insert(dynamic_release_components(&held_transform));
        for _ in 0..120 {
            app.update();
        }

        let final_height = app.world().get::<Transform>(body).unwrap().translation.y;
        assert!(
            (-0.02..0.08).contains(&final_height),
            "released body did not settle on the floor: y={final_height}"
        );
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
                <item><item_name>Car Battery</item_name><item_id>9015</item_id>
                    <weight>18</weight><placement_model>3D/misc/car_battery.glb</placement_model>
                    <hold_collider_box size_x="0.22" size_y="0.22" size_z="0.35" offset_y="0.11"/>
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
        let battery = app
            .world_mut()
            .spawn((
                Transform::default(),
                PlacedToolProp {
                    item_id: 9015,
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
        assert!(
            app.world()
                .get::<ColliderConstructorHierarchy>(entity)
                .is_some()
        );
        assert!(app.world().get::<HoldableObject>(entity).is_some());
        assert_eq!(app.world().get::<Mass>(entity).unwrap().0, 2.5);
        assert!(app.world().get::<Collider>(entity).is_none());
        assert_eq!(
            app.world().get::<RigidBody>(battery),
            Some(&RigidBody::Static)
        );
        assert!(app.world().get::<Collider>(battery).is_some());
        assert!(
            app.world()
                .get::<ColliderConstructorHierarchy>(battery)
                .is_none()
        );
        assert_eq!(app.world().get::<Mass>(battery).unwrap().0, 18.0);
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
    fn held_object_eases_back_toward_aim_when_its_path_clears() {
        let frame_delta = 1.0 / 60.0;
        let held_position = Vec3::ZERO;
        let target = Vec3::new(3.0, 0.0, 0.0);
        let first_step = smooth_held_translation(held_position, target, frame_delta);

        assert!(first_step.x > held_position.x);
        assert!(
            first_step.distance(held_position)
                <= HOLD_FOLLOW_SPEED_METERS_PER_SECOND * frame_delta + f32::EPSILON
        );
        assert!(first_step.distance(target) > 2.0);

        let near_target_position = target - Vec3::X * 0.1;
        let near_target_step = smooth_held_translation(near_target_position, target, frame_delta);
        assert!(
            near_target_step.distance(near_target_position) < first_step.distance(held_position)
        );

        let mut position = held_position;
        for _ in 0..120 {
            position = smooth_held_translation(position, target, frame_delta);
        }
        assert!(position.distance(target) < 0.001);

        let after_frame_hitch = smooth_held_translation(held_position, target, 5.0);
        assert!(
            after_frame_hitch.distance(held_position)
                <= HOLD_FOLLOW_SPEED_METERS_PER_SECOND * HOLD_FOLLOW_MAX_DELTA_SECONDS
                    + f32::EPSILON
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
        assert!(
            collision_force_newtons(12.0, 1.0 / 60.0)
                < crate::inventory::DEFAULT_HOLD_BREAK_FORCE_NEWTONS
        );
        assert!(
            collision_force_newtons(40.0, 1.0 / 60.0)
                >= crate::inventory::DEFAULT_HOLD_BREAK_FORCE_NEWTONS
        );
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
