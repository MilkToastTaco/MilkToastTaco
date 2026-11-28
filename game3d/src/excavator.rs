//! A test excavator built from simple meshes with independently articulated joints.

use avian3d::prelude::*;
use bevy::prelude::*;
use bevy_egui::EguiContexts;
use std::f32::consts::{FRAC_PI_2, TAU};

use crate::maps::TerrainHeights;
use crate::terrain::{HeightSource, TerrainConfig};
use crate::vehicle::{
    ground_at, vehicle_spawn_height, Driving, Vehicle, VehicleConfig, VehicleState,
};
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;

const BUCKET_MODEL: &str =
    "3D/vehicles/parts/mtt_excavator_bucket_wide_generic_simple_attatcher1.glb";
const SPAWN_X: f32 = 8.0;
const BOOM_LENGTH: f32 = 2.5;
const STICK_LENGTH: f32 = 1.8;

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
}

pub struct ExcavatorPlugin;

impl Plugin for ExcavatorPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_excavator)
            .add_systems(Update, control_excavator_arm);
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_excavator(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    config: Res<VehicleConfig>,
    terrain: Res<TerrainConfig>,
    heights: Res<TerrainHeights>,
    world: Option<Res<WorldTerrainSettings>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
) {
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

    let width = config.track + 0.25;
    let length = config.wheelbase + 1.0;
    let collider_height = 0.65;
    let chassis = commands
        .spawn((
            Excavator,
            Vehicle,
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

    let yellow = materials.add(Color::srgb(0.92, 0.58, 0.08));
    let dark = materials.add(Color::srgb(0.16, 0.17, 0.16));
    let glass = materials.add(Color::srgb(0.18, 0.36, 0.43));
    let body_mesh = meshes.add(Cuboid::new(1.7, 0.38, 2.25));
    let track_mesh = meshes.add(Cuboid::new(0.42, 0.38, 3.05));
    let counterweight_mesh = meshes.add(Cuboid::new(1.25, 0.8, 0.7));
    let cab_mesh = meshes.add(Cuboid::new(0.82, 1.12, 0.82));
    let boom_mesh = meshes.add(Cuboid::new(0.34, 0.34, BOOM_LENGTH));
    let stick_mesh = meshes.add(Cuboid::new(0.27, 0.28, STICK_LENGTH));
    let bucket_scene = asset_server.load(GltfAssetLabel::Scene(0).from_asset(BUCKET_MODEL));

    spawn_box(
        &mut commands,
        chassis,
        body_mesh,
        yellow.clone(),
        Vec3::new(0.0, -0.27, 0.0),
    );
    for side in [-1.0, 1.0] {
        spawn_box(
            &mut commands,
            chassis,
            track_mesh.clone(),
            dark.clone(),
            Vec3::new(side * (config.track * 0.5 - 0.1), -0.63, 0.0),
        );
    }

    let swing_pivot = commands
        .spawn((Transform::from_xyz(0.0, -0.02, 0.0), Visibility::default()))
        .id();
    commands.entity(chassis).add_child(swing_pivot);
    spawn_box(
        &mut commands,
        swing_pivot,
        counterweight_mesh,
        yellow.clone(),
        Vec3::new(0.0, 0.37, 0.48),
    );
    spawn_box(
        &mut commands,
        swing_pivot,
        cab_mesh,
        yellow.clone(),
        Vec3::new(-0.49, 0.63, -0.02),
    );
    spawn_box(
        &mut commands,
        swing_pivot,
        meshes.add(Cuboid::new(0.84, 0.68, 0.045)),
        glass,
        Vec3::new(-0.49, 0.7, -0.44),
    );

    let boom_pivot = commands
        .spawn((
            Transform::from_xyz(0.22, 0.48, -0.52),
            Visibility::default(),
        ))
        .id();
    commands.entity(swing_pivot).add_child(boom_pivot);
    spawn_box(
        &mut commands,
        boom_pivot,
        boom_mesh,
        yellow.clone(),
        Vec3::new(0.0, 0.0, -BOOM_LENGTH * 0.5),
    );

    let stick_pivot = commands
        .spawn((
            Transform::from_xyz(0.0, 0.0, -BOOM_LENGTH),
            Visibility::default(),
        ))
        .id();
    commands.entity(boom_pivot).add_child(stick_pivot);
    spawn_box(
        &mut commands,
        stick_pivot,
        stick_mesh,
        yellow,
        Vec3::new(0.0, 0.0, -STICK_LENGTH * 0.5),
    );

    let bucket_pivot = commands
        .spawn((
            Transform::from_xyz(0.0, 0.0, -STICK_LENGTH),
            Visibility::default(),
        ))
        .id();
    commands.entity(stick_pivot).add_child(bucket_pivot);
    let bucket = commands
        .spawn((
            WorldAssetRoot(bucket_scene),
            Transform::from_rotation(Quat::from_rotation_y(-FRAC_PI_2))
                .with_scale(Vec3::splat(0.55)),
            Visibility::default(),
        ))
        .id();
    commands.entity(bucket_pivot).add_child(bucket);

    commands.entity(chassis).insert(ExcavatorArm {
        swing_pivot,
        boom_pivot,
        stick_pivot,
        bucket_pivot,
        swing_angle: 0.0,
        boom_angle: 0.35,
        stick_angle: -0.45,
        bucket_angle: 0.0,
    });
    crate::logging::note(
        "excavator",
        &format!("Test excavator spawned at x={SPAWN_X:.1}"),
    );
}

fn spawn_box(
    commands: &mut Commands,
    parent: Entity,
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    translation: Vec3,
) {
    let part = commands
        .spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::from_translation(translation),
            Visibility::default(),
        ))
        .id();
    commands.entity(parent).add_child(part);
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
    mut arms: Query<&mut ExcavatorArm, With<Excavator>>,
    mut transforms: Query<&mut Transform>,
) {
    if contexts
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
        -0.25,
        1.0,
    );
    arm.stick_angle = step_joint(
        arm.stick_angle,
        axis(KeyCode::Numpad6, KeyCode::Numpad4),
        0.75,
        dt,
        -1.0,
        1.0,
    );
    arm.bucket_angle = step_joint(
        arm.bucket_angle,
        axis(KeyCode::Numpad9, KeyCode::Numpad7),
        1.0,
        dt,
        -1.2,
        1.2,
    );

    for (entity, rotation) in [
        (arm.swing_pivot, Quat::from_rotation_y(arm.swing_angle)),
        (arm.boom_pivot, Quat::from_rotation_x(arm.boom_angle)),
        (arm.stick_pivot, Quat::from_rotation_x(arm.stick_angle)),
        (arm.bucket_pivot, Quat::from_rotation_x(arm.bucket_angle)),
    ] {
        if let Ok(mut transform) = transforms.get_mut(entity) {
            transform.rotation = rotation;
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
}
