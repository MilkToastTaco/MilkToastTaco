//! A test excavator built from its named GLB parts with articulated joints.

use avian3d::prelude::*;
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::world_serialization::WorldInstanceReady;
use bevy_egui::EguiContexts;
use bevy_egui::EguiPrimaryContextPass;
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};

use crate::maps::TerrainHeights;
use crate::terrain::{HeightSource, TerrainConfig};
use crate::vehicle::{
    ground_at, vehicle_spawn_height, Driving, Vehicle, VehicleConfig, VehicleConfigComponent,
    VehicleState, REST_HEIGHT,
};
use crate::vehicle_menu::{VehicleKind, VehicleMenu, VehicleSpawnRequested};
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;

const EXCAVATOR_MODEL: &str = "3D/vehicles/mtt_generic_excavator_1.glb";
const SPAWN_X: f32 = 8.0;
const MODEL_SCALE: f32 = 0.4;
// Approximate unscaled track bounds from the named GLB meshes.
const MODEL_TRACK_WIDTH: f32 = 5.35;
const MODEL_TRACK_LENGTH: f32 = 9.28;
const MODEL_TRACK_HALF_HEIGHT: f32 = 0.572;

#[derive(Component)]
pub struct Excavator;

#[derive(Component)]
struct ExcavatorArm {
    swing_pivot: Entity,
    boom_pivot: Entity,
    stick_pivot: Entity,
    bucket_pivot: Entity,
    swing_angle: f32,
    boom_angle: f32,
    stick_angle: f32,
    bucket_angle: f32,
    cylinders: Vec<HydraulicCylinder>,
    dogbones: Option<DogboneLinkage>,
}

#[derive(Clone, Copy)]
enum ArmSegment {
    Swing,
    Boom,
    Stick,
    Bucket,
}

#[derive(Clone, Copy)]
struct ArmPose {
    swing: f32,
    boom: f32,
    stick: f32,
    bucket: f32,
}

struct LinkMesh {
    entity: Entity,
    base_transform: Transform,
    x_bounds: (f32, f32),
}

impl LinkMesh {
    fn endpoints(&self) -> (Vec3, Vec3) {
        (
            transform_mesh_point(&self.base_transform, Vec3::new(self.x_bounds.0, 0.0, 0.0)),
            transform_mesh_point(&self.base_transform, Vec3::new(self.x_bounds.1, 0.0, 0.0)),
        )
    }

    fn length(&self) -> f32 {
        let (start, end) = self.endpoints();
        start.distance(end)
    }
}

struct HydraulicCylinder {
    link: LinkMesh,
    start_segment: ArmSegment,
    end_segment: ArmSegment,
}

struct DogboneLinkage {
    first: LinkMesh,
    second: LinkMesh,
    stick_anchor: Vec3,
    bucket_anchor: Vec3,
    joint: Vec3,
}

pub struct ExcavatorPlugin;

impl Plugin for ExcavatorPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, spawn_excavator)
            .add_systems(EguiPrimaryContextPass, control_excavator_arm);
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_excavator(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    config: Res<VehicleConfig>,
    terrain: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    world: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    mut requests: MessageReader<VehicleSpawnRequested>,
    existing: Query<(), With<Excavator>>,
) {
    let requested = requests
        .read()
        .any(|request| request.0 == VehicleKind::Excavator);
    if !requested || !existing.is_empty() {
        return;
    }
    let world_mode = world.as_ref().is_some_and(|settings| settings.enabled);
    let Some(spawn_height) = vehicle_spawn_height(&config, |offset| {
        let position = Vec3::new(SPAWN_X + offset.x, offset.y, offset.z);
        let position = if world_mode {
            position
        } else {
            Vec3::new(
                position
                    .x
                    .clamp(-terrain.size.x * 0.5, terrain.size.x * 0.5),
                position.y,
                position
                    .z
                    .clamp(-terrain.size.y * 0.5, terrain.size.y * 0.5),
            )
        };
        ground_at(position, &terrain, &heights, world_mode, chunks.as_deref())
            .or_else(|| (!world_mode).then(|| heights.height(position.x, position.z)))
    }) else {
        crate::logging::warning(
            "excavator",
            "No loaded terrain under the excavator spawn footprint",
        );
        return;
    };

    let width = MODEL_TRACK_WIDTH * MODEL_SCALE;
    let length = MODEL_TRACK_LENGTH * MODEL_SCALE;
    let collider_height = 0.65;
    let chassis = commands
        .spawn((
            Excavator,
            Vehicle,
            VehicleConfigComponent(config.as_ref().clone()),
            VehicleState::new(&config),
            RigidBody::Static,
            Collider::cuboid(width, collider_height, length),
            ColliderDensity(config.mass / (width * collider_height * length)),
            AngularDamping(0.8),
            LinearDamping(0.03),
            Transform::from_xyz(SPAWN_X, spawn_height, 0.0),
            Visibility::default(),
        ))
        .id();

    let model_scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(EXCAVATOR_MODEL));
    let model_root = commands
        .spawn((WorldAssetRoot(model_scene), excavator_model_transform()))
        .id();
    commands.entity(chassis).add_child(model_root);

    let swing_origin = swing_anchor();
    let boom_origin = boom_anchor();
    let stick_origin = stick_anchor();
    let bucket_origin = bucket_anchor();
    let swing_pivot = commands
        .spawn((
            Transform::from_translation(swing_origin),
            Visibility::default(),
        ))
        .id();
    let boom_pivot = commands
        .spawn((
            Transform::from_translation(boom_origin - swing_origin),
            Visibility::default(),
        ))
        .id();
    let stick_pivot = commands
        .spawn((
            Transform::from_translation(stick_origin - boom_origin),
            Visibility::default(),
        ))
        .id();
    let bucket_pivot = commands
        .spawn((
            Transform::from_translation(bucket_origin - stick_origin),
            Visibility::default(),
        ))
        .id();
    commands.entity(model_root).add_child(swing_pivot);
    commands.entity(swing_pivot).add_child(boom_pivot);
    commands.entity(boom_pivot).add_child(stick_pivot);
    commands.entity(stick_pivot).add_child(bucket_pivot);
    commands.entity(model_root).observe(bind_excavator_parts);

    commands.entity(chassis).insert(ExcavatorArm {
        swing_pivot,
        boom_pivot,
        stick_pivot,
        bucket_pivot,
        swing_angle: 0.0,
        boom_angle: 0.0,
        stick_angle: 0.0,
        bucket_angle: 0.0,
        cylinders: Vec::new(),
        dogbones: None,
    });
    crate::logging::note(
        "excavator",
        &format!("Test excavator spawned at x={SPAWN_X:.1}"),
    );
}

fn excavator_model_transform() -> Transform {
    // The model's tracks are centred at Y=0; offset the root so their lower
    // edge rests on the same ground height as the vehicle chassis.
    Transform::from_xyz(
        0.0,
        MODEL_TRACK_HALF_HEIGHT * MODEL_SCALE - REST_HEIGHT,
        0.0,
    )
    .with_rotation(Quat::from_rotation_y(FRAC_PI_2))
    .with_scale(Vec3::splat(MODEL_SCALE))
}

fn swing_anchor() -> Vec3 {
    Vec3::new(0.0, MODEL_TRACK_HALF_HEIGHT, 0.0)
}

// Pivot origins are measured in the GLB's X-forward, Y-up coordinate space.
fn boom_anchor() -> Vec3 {
    Vec3::new(4.615_679_3, 3.302_914_9, 1.226_98)
}

fn stick_anchor() -> Vec3 {
    Vec3::new(8.722_058, 3.374_56, 1.011_366)
}

fn bucket_anchor() -> Vec3 {
    Vec3::new(9.983_477, -0.798_407_44, 1.013_499)
}

fn relative_to_pivot(mut transform: Transform, pivot: Vec3) -> Transform {
    transform.translation -= pivot;
    transform
}

fn bind_excavator_parts(
    scene_ready: On<WorldInstanceReady>,
    mut commands: Commands,
    children: Query<&Children>,
    named_parts: Query<(&Name, &Transform, Option<&Mesh3d>)>,
    parents: Query<&ChildOf>,
    mut excavators: Query<&mut ExcavatorArm, With<Excavator>>,
    meshes: Res<Assets<Mesh>>,
) {
    let model_root = scene_ready.entity;
    let Ok(parent) = parents.get(model_root) else {
        crate::logging::warning(
            "excavator",
            "Excavator model instance has no chassis parent",
        );
        return;
    };
    let chassis = parent.parent();
    let Ok(mut arm) = excavators.get_mut(chassis) else {
        crate::logging::warning("excavator", "Excavator model instance has no arm rig");
        return;
    };

    let mut parts = HashMap::new();
    for entity in children.iter_descendants(model_root) {
        if let Ok((name, transform, mesh)) = named_parts.get(entity) {
            parts.insert(
                name.as_str().to_owned(),
                ScenePart {
                    entity,
                    transform: *transform,
                    mesh: mesh.map(|mesh| mesh.0.clone()),
                },
            );
        }
    }

    let swing = arm.swing_pivot;
    let boom = arm.boom_pivot;
    let stick = arm.stick_pivot;
    let bucket = arm.bucket_pivot;
    let articulated_parts = [
        ("body_and_cab", swing, swing_anchor()),
        ("exhaust", swing, swing_anchor()),
        ("main_arm", boom, boom_anchor()),
        ("dipper_arm", stick, stick_anchor()),
        ("buckets_attatcher", bucket, bucket_anchor()),
        ("bucket", bucket, bucket_anchor()),
    ];
    let mut missing = Vec::new();
    for (name, pivot, origin) in articulated_parts {
        if !attach_named_part(&mut commands, &parts, name, pivot, origin) {
            missing.push(name);
        }
    }

    const REQUIRED_PARTS: &[&str] = &[
        "track_left",
        "track_right",
        "body_and_cab",
        "exhaust",
        "main_arm",
        "dipper_arm",
        "dipper_cylinder",
        "dipper_cylinder.001",
        "dipper_arm_dog_bone_part",
        "dipper_arm_dog_bone_part.001",
        "buckets_attatcher",
        "bucket",
    ];
    missing.extend(
        REQUIRED_PARTS
            .iter()
            .copied()
            .filter(|name| !parts.contains_key(*name)),
    );
    missing.sort_unstable();
    missing.dedup();
    if !missing.is_empty() {
        crate::logging::warning(
            "excavator",
            &format!(
                "Excavator model is missing named parts: {}",
                missing.join(", ")
            ),
        );
    }

    let mut cylinders = Vec::new();
    for (name, start_segment, end_segment) in [
        ("dipper_cylinder", ArmSegment::Swing, ArmSegment::Boom),
        ("dipper_cylinder.001", ArmSegment::Stick, ArmSegment::Bucket),
    ] {
        if let Some(part) = parts.get(name) {
            commands.entity(model_root).add_child(part.entity);
            commands.entity(part.entity).insert(part.transform);
            if let Some(link) = link_from_part(part, &meshes) {
                cylinders.push(HydraulicCylinder {
                    link,
                    start_segment,
                    end_segment,
                });
            } else {
                crate::logging::warning(
                    "excavator",
                    &format!("Could not read the mesh bounds for {name}"),
                );
            }
        }
    }

    let first_dogbone = parts
        .get("dipper_arm_dog_bone_part")
        .and_then(|part| link_from_part(part, &meshes));
    let second_dogbone = parts
        .get("dipper_arm_dog_bone_part.001")
        .and_then(|part| link_from_part(part, &meshes));
    arm.dogbones = match (first_dogbone, second_dogbone) {
        (Some(first), Some(second)) => {
            let (stick_anchor, joint_a) = first.endpoints();
            let (joint_b, bucket_anchor) = second.endpoints();
            let joint_hint = (joint_a + joint_b) * 0.5;
            let first_length = first.length();
            let second_length = second.length();
            let joint = solve_linkage_joint(
                stick_anchor,
                bucket_anchor,
                first_length,
                second_length,
                joint_hint,
            )
            .unwrap_or(joint_hint);
            for link in [&first, &second] {
                commands.entity(model_root).add_child(link.entity);
                commands.entity(link.entity).insert(link.base_transform);
            }
            Some(DogboneLinkage {
                first,
                second,
                stick_anchor,
                bucket_anchor,
                joint,
            })
        }
        _ => {
            if parts.contains_key("dipper_arm_dog_bone_part")
                || parts.contains_key("dipper_arm_dog_bone_part.001")
            {
                crate::logging::warning(
                    "excavator",
                    "Could not read both dog-bone meshes; bucket linkage will not animate",
                );
            }
            None
        }
    };
    arm.cylinders = cylinders;

    crate::logging::note(
        "excavator",
        "Bound named excavator model parts to the arm rig",
    );
}

struct ScenePart {
    entity: Entity,
    transform: Transform,
    mesh: Option<Handle<Mesh>>,
}

fn attach_named_part(
    commands: &mut Commands,
    parts: &HashMap<String, ScenePart>,
    name: &str,
    pivot: Entity,
    pivot_origin: Vec3,
) -> bool {
    let Some(part) = parts.get(name) else {
        return false;
    };
    commands.entity(pivot).add_child(part.entity);
    commands
        .entity(part.entity)
        .insert(relative_to_pivot(part.transform, pivot_origin));
    true
}

fn link_from_part(part: &ScenePart, meshes: &Assets<Mesh>) -> Option<LinkMesh> {
    let mesh = meshes.get(part.mesh.as_ref()?)?;
    let x_bounds = mesh_x_bounds(mesh)?;
    (x_bounds.0 < x_bounds.1).then_some(LinkMesh {
        entity: part.entity,
        base_transform: part.transform,
        x_bounds,
    })
}

fn mesh_x_bounds(mesh: &Mesh) -> Option<(f32, f32)> {
    let VertexAttributeValues::Float32x3(positions) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?
    else {
        return None;
    };
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    for position in positions {
        min_x = min_x.min(position[0]);
        max_x = max_x.max(position[0]);
    }
    (min_x.is_finite() && max_x.is_finite()).then_some((min_x, max_x))
}

fn transform_mesh_point(transform: &Transform, point: Vec3) -> Vec3 {
    transform.translation + transform.rotation * (transform.scale * point)
}

fn link_transform(
    base: &Transform,
    x_bounds: (f32, f32),
    start: Vec3,
    end: Vec3,
) -> Option<Transform> {
    let (base_start, base_end) = (
        transform_mesh_point(base, Vec3::new(x_bounds.0, 0.0, 0.0)),
        transform_mesh_point(base, Vec3::new(x_bounds.1, 0.0, 0.0)),
    );
    let base_axis = base_end - base_start;
    let target_axis = end - start;
    let base_length = base_axis.length();
    let target_length = target_axis.length();
    if base_length <= 1e-5 || target_length <= 1e-5 {
        return None;
    }

    let rotation = Quat::from_rotation_arc(base_axis / base_length, target_axis / target_length)
        * base.rotation;
    let mut scale = base.scale;
    scale.x *= target_length / base_length;
    let local_center = Vec3::new((x_bounds.0 + x_bounds.1) * 0.5, 0.0, 0.0);
    Some(Transform {
        translation: (start + end) * 0.5 - rotation * (scale * local_center),
        rotation,
        scale,
    })
}

fn articulated_point(point: Vec3, segment: ArmSegment, pose: ArmPose) -> Vec3 {
    let boom = boom_anchor();
    let stick = stick_anchor();
    let bucket = bucket_anchor();
    let in_upper_frame = match segment {
        ArmSegment::Swing => point,
        ArmSegment::Boom => boom + Quat::from_rotation_z(pose.boom) * (point - boom),
        ArmSegment::Stick => {
            boom + Quat::from_rotation_z(pose.boom)
                * (stick - boom + Quat::from_rotation_z(pose.stick) * (point - stick))
        }
        ArmSegment::Bucket => {
            boom + Quat::from_rotation_z(pose.boom)
                * (stick - boom
                    + Quat::from_rotation_z(pose.stick)
                        * (bucket - stick + Quat::from_rotation_z(pose.bucket) * (point - bucket)))
        }
    };
    let swing = swing_anchor();
    swing + Quat::from_rotation_y(pose.swing) * (in_upper_frame - swing)
}

fn solve_linkage_joint(
    start: Vec3,
    end: Vec3,
    first_length: f32,
    second_length: f32,
    preferred: Vec3,
) -> Option<Vec3> {
    // Keep the shared dog-bone pin on the same circle-intersection branch.
    let start_2d = Vec2::new(start.x, start.y);
    let end_2d = Vec2::new(end.x, end.y);
    let delta = end_2d - start_2d;
    let distance = delta.length();
    if distance <= 1e-5
        || distance > first_length + second_length
        || distance < (first_length - second_length).abs()
    {
        return None;
    }

    let along = (first_length * first_length - second_length * second_length + distance * distance)
        / (2.0 * distance);
    let height = (first_length * first_length - along * along)
        .max(0.0)
        .sqrt();
    let direction = delta / distance;
    let perpendicular = Vec2::new(-direction.y, direction.x);
    let base = start_2d + direction * along;
    let first = base + perpendicular * height;
    let second = base - perpendicular * height;
    let preferred_2d = Vec2::new(preferred.x, preferred.y);
    let joint = if first.distance_squared(preferred_2d) <= second.distance_squared(preferred_2d) {
        first
    } else {
        second
    };
    Some(Vec3::new(joint.x, joint.y, (start.z + end.z) * 0.5))
}

fn step_joint(angle: f32, input: f32, rate: f32, dt: f32, min: f32, max: f32) -> f32 {
    (angle + input.clamp(-1.0, 1.0) * rate * dt).clamp(min, max)
}

fn step_swing(angle: f32, input: f32, dt: f32) -> f32 {
    (angle + input.clamp(-1.0, 1.0) * 0.8 * dt).rem_euclid(TAU)
}

fn control_excavator_arm(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    driving: Res<Driving>,
    vehicle_menu: Res<VehicleMenu>,
    mut arms: Query<&mut ExcavatorArm, With<Excavator>>,
    mut transforms: Query<&mut Transform>,
) {
    if vehicle_menu.open
        || contexts
            .ctx_mut()
            .map(|ctx| ctx.egui_wants_keyboard_input())
            .unwrap_or(true)
    {
        return;
    }
    let Some(vehicle) = driving.vehicle else {
        return;
    };
    let Ok(mut arm) = arms.get_mut(vehicle) else {
        return;
    };
    let dt = time.delta_secs().min(0.1);
    let axis = |positive, negative| {
        keys.pressed(positive) as i8 as f32 - keys.pressed(negative) as i8 as f32
    };
    arm.swing_angle = step_swing(arm.swing_angle, axis(KeyCode::KeyE, KeyCode::KeyQ), dt);
    arm.boom_angle = step_joint(
        arm.boom_angle,
        axis(KeyCode::Numpad8, KeyCode::Numpad2),
        0.65,
        dt,
        -0.55,
        0.9,
    );
    arm.stick_angle = step_joint(
        arm.stick_angle,
        axis(KeyCode::Numpad6, KeyCode::Numpad4),
        0.75,
        dt,
        -1.1,
        1.1,
    );
    arm.bucket_angle = step_joint(
        arm.bucket_angle,
        axis(KeyCode::Numpad9, KeyCode::Numpad7),
        0.9,
        dt,
        -1.2,
        1.2,
    );

    let pose = ArmPose {
        swing: arm.swing_angle,
        boom: arm.boom_angle,
        stick: arm.stick_angle,
        bucket: arm.bucket_angle,
    };
    for (entity, rotation) in [
        (arm.swing_pivot, Quat::from_rotation_y(pose.swing)),
        (arm.boom_pivot, Quat::from_rotation_z(pose.boom)),
        (arm.stick_pivot, Quat::from_rotation_z(pose.stick)),
        (arm.bucket_pivot, Quat::from_rotation_z(pose.bucket)),
    ] {
        if let Ok(mut transform) = transforms.get_mut(entity) {
            transform.rotation = rotation;
        }
    }

    for cylinder in &arm.cylinders {
        let (base_start, base_end) = cylinder.link.endpoints();
        let start = articulated_point(base_start, cylinder.start_segment, pose);
        let end = articulated_point(base_end, cylinder.end_segment, pose);
        if let (Some(link_transform), Ok(mut transform)) = (
            link_transform(
                &cylinder.link.base_transform,
                cylinder.link.x_bounds,
                start,
                end,
            ),
            transforms.get_mut(cylinder.link.entity),
        ) {
            *transform = link_transform;
        }
    }

    if let Some(linkage) = arm.dogbones.as_mut() {
        let upper_pose = ArmPose { swing: 0.0, ..pose };
        let stick_anchor = articulated_point(linkage.stick_anchor, ArmSegment::Stick, upper_pose);
        let bucket_anchor =
            articulated_point(linkage.bucket_anchor, ArmSegment::Bucket, upper_pose);
        if let Some(joint) = solve_linkage_joint(
            stick_anchor,
            bucket_anchor,
            linkage.first.length(),
            linkage.second.length(),
            linkage.joint,
        ) {
            linkage.joint = joint;
        }
        let full_pose_joint =
            swing_anchor() + Quat::from_rotation_y(pose.swing) * (linkage.joint - swing_anchor());
        let full_pose_stick = articulated_point(linkage.stick_anchor, ArmSegment::Stick, pose);
        let full_pose_bucket = articulated_point(linkage.bucket_anchor, ArmSegment::Bucket, pose);
        for (link, start, end) in [
            (&linkage.first, full_pose_stick, full_pose_joint),
            (&linkage.second, full_pose_joint, full_pose_bucket),
        ] {
            if let (Some(link_transform), Ok(mut transform)) = (
                link_transform(&link.base_transform, link.x_bounds, start, end),
                transforms.get_mut(link.entity),
            ) {
                *transform = link_transform;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arm_joint_input_is_rate_limited_and_stays_within_its_travel() {
        assert!((step_joint(0.0, 1.0, 1.0, 0.1, -0.5, 0.5) - 0.1).abs() < 1e-6);
        assert_eq!(step_joint(0.49, 1.0, 1.0, 1.0, -0.5, 0.5), 0.5);
        assert_eq!(step_joint(-0.49, -1.0, 1.0, 1.0, -0.5, 0.5), -0.5);
        assert_eq!(step_joint(0.2, 0.0, 1.0, 1.0, -0.5, 0.5), 0.2);
    }

    #[test]
    fn body_swing_angle_wraps_instead_of_growing_without_bound() {
        assert!((step_swing(TAU - 0.1, 1.0, 0.25) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn arm_parts_rotate_about_their_authored_machine_pivots() {
        let pose = ArmPose {
            swing: 0.0,
            boom: FRAC_PI_2,
            stick: 0.0,
            bucket: 0.0,
        };
        let point = boom_anchor() + Vec3::X;
        let moved = articulated_point(point, ArmSegment::Boom, pose);
        assert!(moved.distance(boom_anchor() + Vec3::Y) < 1e-5);
    }

    #[test]
    fn hydraulic_link_transform_maps_mesh_ends_to_the_attachment_points() {
        let base = Transform::IDENTITY;
        let start = Vec3::new(2.0, 0.0, 0.0);
        let end = Vec3::new(2.0, 4.0, 0.0);
        let transformed = link_transform(&base, (-1.0, 1.0), start, end).unwrap();
        assert!(
            transform_mesh_point(&transformed, Vec3::new(-1.0, 0.0, 0.0)).distance(start) < 1e-5
        );
        assert!(transform_mesh_point(&transformed, Vec3::new(1.0, 0.0, 0.0)).distance(end) < 1e-5);
    }

    #[test]
    fn dogbone_linkage_keeps_both_rigid_links_connected() {
        let start = Vec3::new(0.0, 0.0, 0.0);
        let end = Vec3::new(1.0, 0.0, 0.0);
        let preferred = Vec3::new(0.5, 0.5, 0.0);
        let joint = solve_linkage_joint(start, end, 0.7, 0.7, preferred).unwrap();
        assert!((joint.distance(start) - 0.7).abs() < 1e-5);
        assert!((joint.distance(end) - 0.7).abs() < 1e-5);
        assert!(joint.y > 0.0);
    }
}
