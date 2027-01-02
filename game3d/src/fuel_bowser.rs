//! Placeable fuel bowsers with a detachable nozzle and a non-colliding hose.

use avian3d::prelude::*;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::prelude::*;
use bevy::render::mesh::{Indices, PrimitiveTopology};

use crate::inventory::{FuelBowserDefinition, HoldColliderBox, ItemCatalog};
use crate::liquids::LiquidContainer;
use crate::player::Player;
use crate::tool_placement::PlacedToolProp;
use crate::vehicle::{Vehicle, VehicleInstance};
use crate::world_interaction::{
    HeldObject, HoldableObject, NetworkInteractionOwner, NetworkObjectId,
};

const NOZZLE_BREAK_FORCE_NEWTONS: f32 = 500.0;
const HOSE_POINT_COUNT: usize = 16;
const HOSE_RADIAL_SEGMENTS: usize = 6;
const HOSE_RADIUS_METERS: f32 = 0.025;
const FILLER_SNAP_DISTANCE_METERS: f32 = 0.45;

#[derive(Component)]
struct FuelBowserNodes {
    nozzle_home_local: Transform,
}

#[derive(Component)]
struct FuelNozzle {
    bowser: Entity,
    outlet_local: Transform,
    attached_to: Option<Entity>,
    pending_vehicle_id: Option<u64>,
    was_held: bool,
}

#[derive(Component)]
pub(crate) struct FuelNozzleOutlet;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FuelNozzleUpdateSet;

#[derive(Component)]
pub(crate) struct VehicleFuelFiller {
    pub(crate) vehicle: Entity,
    pub(crate) visual: Entity,
}

#[derive(Component)]
pub(crate) struct PendingFuelNozzleAttachment(pub(crate) u64);

#[derive(Component)]
struct FuelHose {
    bowser: Entity,
    nozzle: Entity,
    hose_start: Entity,
    hose_in_local: Vec3,
    max_length_meters: f32,
    points: Vec<Vec3>,
    previous_points: Vec<Vec3>,
    mesh: Handle<Mesh>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FuelBowserPlugin;

impl Plugin for FuelBowserPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            (setup_fuel_bowsers, bind_vehicle_fillers).after(TransformSystems::Propagate),
        )
        .add_systems(
            Update,
            (return_unheld_nozzles, update_hoses, remove_orphaned_parts)
                .chain()
                .in_set(FuelNozzleUpdateSet)
                .after(crate::world_interaction::WorldInteractionSet),
        );
    }
}

#[allow(clippy::type_complexity)]
fn setup_fuel_bowsers(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    roots: Query<
        (
            Entity,
            &PlacedToolProp,
            &Children,
            &GlobalTransform,
            Option<&NetworkObjectId>,
            Option<&PendingFuelNozzleAttachment>,
        ),
        Without<FuelBowserNodes>,
    >,
    children: Query<&Children>,
    nodes: Query<(
        Option<&Name>,
        Option<&GlobalTransform>,
        Option<&Mesh3d>,
        Option<&MeshMaterial3d<StandardMaterial>>,
    )>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let Some(catalog) = catalog.as_deref() else {
        return;
    };

    for (root, placed, root_children, root_transform, network_id, pending_attachment) in &roots {
        let Some(item) = catalog.get(placed.item_id) else {
            continue;
        };
        let Some(definition) = item.fuel_bowser.as_ref() else {
            continue;
        };
        let named = find_bowser_nodes(root_children, &children, &nodes, definition);
        let Some((nozzle_node, hose_start_node, hose_in_node, nozzle_tip_node)) = named else {
            continue;
        };
        let (
            Ok((_, Some(nozzle_transform), _, _)),
            Ok((_, Some(hose_start_transform), _, _)),
            Ok((_, Some(hose_in_transform), _, _)),
            Ok((_, Some(nozzle_tip_transform), _, _)),
        ) = (
            nodes.get(nozzle_node),
            nodes.get(hose_start_node),
            nodes.get(hose_in_node),
            nodes.get(nozzle_tip_node),
        )
        else {
            continue;
        };

        let mut nozzle_home_local = Transform::from_matrix(
            root_transform.to_matrix().inverse() * nozzle_transform.to_matrix(),
        );
        let nozzle_world = nozzle_transform.compute_transform();
        let nozzle_body = nozzle_body_transform(nozzle_world);
        nozzle_home_local.scale = Vec3::ONE;
        let hose_in_local = nozzle_body_local_point(
            nozzle_transform
                .affine()
                .inverse()
                .transform_point3(hose_in_transform.translation()),
            nozzle_world.scale,
        );
        let nozzle_tip_local = nozzle_body_local_point(
            nozzle_transform
                .affine()
                .inverse()
                .transform_point3(nozzle_tip_transform.translation()),
            nozzle_world.scale,
        );
        let outlet_local = Transform::from_translation(nozzle_tip_local).with_rotation(
            nozzle_body.rotation.inverse() * nozzle_tip_transform.compute_transform().rotation,
        );
        let Some(holdable) = HoldableObject::with_box_collider(
            HoldColliderBox {
                size_m: Vec3::splat(0.3),
                offset_m: Vec3::ZERO,
            },
            definition.nozzle_mass_kg,
            NOZZLE_BREAK_FORCE_NEWTONS,
        )
        .ok() else {
            crate::logging::warning(
                "fuel_bowser",
                &format!(
                    "Fuel bowser item {} has invalid nozzle mass",
                    placed.item_id
                ),
            );
            continue;
        };
        // A glTF node with multiple primitives stores its meshes on child entities.
        let mut pending = vec![nozzle_node];
        let mut visual_parts = Vec::new();
        while let Some(entity) = pending.pop() {
            if let Ok((_, Some(transform), Some(mesh), material)) = nodes.get(entity) {
                let local = Transform::from_matrix(
                    nozzle_body.to_matrix().inverse() * transform.to_matrix(),
                );
                visual_parts.push((mesh.clone(), material.cloned(), local));
            }
            if let Ok(descendants) = children.get(entity) {
                pending.extend(descendants.iter());
            }
        }
        if visual_parts.is_empty() {
            continue;
        }

        commands.entity(nozzle_node).insert(Visibility::Hidden);
        let nozzle = commands
            .spawn((
                Name::new("Fuel bowser nozzle"),
                nozzle_body,
                GlobalTransform::from(nozzle_body),
                Visibility::Visible,
                RigidBody::Static,
                holdable,
                FuelNozzle {
                    bowser: root,
                    outlet_local,
                    attached_to: None,
                    pending_vehicle_id: pending_attachment.map(|pending| pending.0),
                    was_held: false,
                },
            ))
            .id();
        if let Some(network_id) = network_id {
            commands
                .entity(nozzle)
                .insert(NetworkObjectId(nozzle_network_id(network_id.0)));
        }
        let outlet_transform = outlet_local;
        let outlet_global = GlobalTransform::from(nozzle_body * outlet_transform);
        commands.entity(nozzle).with_children(|children| {
            for (mesh, material, transform) in visual_parts {
                let material = material.unwrap_or_else(|| {
                    MeshMaterial3d(materials.add(StandardMaterial {
                        base_color: Color::srgb(0.15, 0.15, 0.15),
                        ..default()
                    }))
                });
                children.spawn((
                    Name::new("Fuel bowser nozzle mesh"),
                    mesh,
                    material,
                    transform,
                    GlobalTransform::from(nozzle_body * transform),
                    Visibility::Inherited,
                ));
            }
            children.spawn((
                Name::new("Fuel nozzle outlet"),
                outlet_transform,
                outlet_global,
                FuelNozzleOutlet,
            ));
        });

        let start = hose_start_transform.translation();
        let end = nozzle_body.transform_point(hose_in_local);
        let hose_origin = start.lerp(end, 0.5);
        let points = (0..HOSE_POINT_COUNT)
            .map(|index| {
                hose_start_transform.translation().lerp(
                    nozzle_body.transform_point(hose_in_local),
                    index as f32 / (HOSE_POINT_COUNT - 1) as f32,
                )
            })
            .collect::<Vec<_>>();
        let local_points = points
            .iter()
            .map(|point| *point - hose_origin)
            .collect::<Vec<_>>();
        let mesh = meshes.add(hose_tube_mesh(&local_points));
        let hose_material = materials.add(StandardMaterial {
            base_color: Color::srgb(0.13, 0.13, 0.13),
            perceptual_roughness: 0.95,
            unlit: true,
            ..default()
        });
        commands.spawn((
            Name::new("Fuel bowser hose"),
            Mesh3d(mesh.clone()),
            MeshMaterial3d(hose_material),
            NoFrustumCulling,
            Visibility::Visible,
            Transform::from_translation(hose_origin),
            GlobalTransform::from(Transform::from_translation(hose_origin)),
            FuelHose {
                bowser: root,
                nozzle,
                hose_start: hose_start_node,
                hose_in_local,
                max_length_meters: definition.hose_length_meters,
                previous_points: points.clone(),
                points,
                mesh,
            },
        ));
        commands
            .entity(root)
            .insert(FuelBowserNodes { nozzle_home_local })
            .remove::<PendingFuelNozzleAttachment>();
    }
}

fn nozzle_network_id(bowser_id: uuid::Uuid) -> uuid::Uuid {
    let mut bytes = *bowser_id.as_bytes();
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    uuid::Uuid::from_bytes(bytes)
}

pub(crate) fn attached_vehicle_id(world: &World, bowser: Entity) -> Option<u64> {
    if let Some(pending) = world.get::<PendingFuelNozzleAttachment>(bowser) {
        return Some(pending.0);
    }
    world.get::<FuelBowserNodes>(bowser)?;
    world.iter_entities().find_map(|entity| {
        let nozzle = entity.get::<FuelNozzle>()?;
        if nozzle.bowser != bowser {
            return None;
        }
        nozzle.pending_vehicle_id.or_else(|| {
            let filler = world.get::<VehicleFuelFiller>(nozzle.attached_to?)?;
            world
                .get::<VehicleInstance>(filler.vehicle)
                .map(|vehicle| vehicle.instance_id)
        })
    })
}

#[allow(clippy::type_complexity)]
fn find_bowser_nodes(
    root_children: &Children,
    children: &Query<&Children>,
    nodes: &Query<(
        Option<&Name>,
        Option<&GlobalTransform>,
        Option<&Mesh3d>,
        Option<&MeshMaterial3d<StandardMaterial>>,
    )>,
    definition: &FuelBowserDefinition,
) -> Option<(Entity, Entity, Entity, Entity)> {
    let mut pending = root_children.iter().collect::<Vec<_>>();
    let mut nozzle = None;
    let mut hose_start = None;
    let mut hose_in = None;
    let mut nozzle_tip = None;
    while let Some(entity) = pending.pop() {
        if let Ok((Some(name), _, _, _)) = nodes.get(entity) {
            match name.as_str() {
                name if name == definition.nozzle_node => nozzle = Some(entity),
                name if name == definition.hose_start_node => hose_start = Some(entity),
                name if name == definition.nozzle_hose_in_node => hose_in = Some(entity),
                name if name == definition.nozzle_end_node => nozzle_tip = Some(entity),
                _ => {}
            }
        }
        if let Ok(descendants) = children.get(entity) {
            pending.extend(descendants.iter());
        }
    }
    Some((nozzle?, hose_start?, hose_in?, nozzle_tip?))
}

#[allow(clippy::type_complexity)]
fn bind_vehicle_fillers(
    mut commands: Commands,
    vehicles: Query<(Entity, &Children), (With<Vehicle>, With<LiquidContainer>)>,
    children: Query<&Children>,
    names: Query<&Name>,
    bound: Query<(Entity, &VehicleFuelFiller)>,
) {
    for (marker, filler) in &bound {
        if vehicles.get(filler.vehicle).is_err() {
            commands.entity(marker).remove::<VehicleFuelFiller>();
        }
    }
    for (vehicle, root_children) in &vehicles {
        let mut pending = root_children.iter().collect::<Vec<_>>();
        let mut marker = None;
        let mut visual = None;
        while let Some(entity) = pending.pop() {
            if let Ok(name) = names.get(entity) {
                match name.as_str() {
                    "fuel_filler_point" => marker = Some(entity),
                    "fuel_filler" => visual = Some(entity),
                    _ => {}
                }
            }
            if let Ok(descendants) = children.get(entity) {
                pending.extend(descendants.iter());
            }
        }
        if let (Some(marker), Some(visual)) = (marker, visual) {
            if bound.get(marker).is_err() {
                commands
                    .entity(marker)
                    .insert(VehicleFuelFiller { vehicle, visual });
            }
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn return_unheld_nozzles(
    mut commands: Commands,
    held: Res<HeldObject>,
    session: Option<Res<crate::multiplayer::MultiplayerSession>>,
    bowsers: Query<&GlobalTransform>,
    nodes: Query<&FuelBowserNodes>,
    fillers: Query<(Entity, &GlobalTransform, &VehicleFuelFiller)>,
    vehicles: Query<&VehicleInstance>,
    mut nozzles: Query<
        (
            Entity,
            &mut Transform,
            &mut FuelNozzle,
            Option<&NetworkInteractionOwner>,
            Option<&Sensor>,
            Option<&RigidBody>,
            Option<&mut LinearVelocity>,
            Option<&mut AngularVelocity>,
        ),
        Without<Player>,
    >,
) {
    for (entity, mut transform, mut nozzle, owner, sensor, body, linear, angular) in &mut nozzles {
        let remotely_held = owner.is_some_and(|owner| {
            session
                .as_deref()
                .is_some_and(|session| owner.0 != session.local_player_id())
        });
        if held.entity == Some(entity) || remotely_held {
            if sensor.is_some() {
                commands.entity(entity).remove::<Sensor>();
            }
            nozzle.was_held = true;
            nozzle.attached_to = None;
            nozzle.pending_vehicle_id = None;
            continue;
        }
        let (Ok(bowser_transform), Ok(nodes)) =
            (bowsers.get(nozzle.bowser), nodes.get(nozzle.bowser))
        else {
            continue;
        };
        if nozzle.was_held {
            let outlet_position = transform.transform_point(nozzle.outlet_local.translation);
            nozzle.attached_to = fillers
                .iter()
                .filter_map(|(entity, filler, _)| {
                    let distance = outlet_position.distance(filler.translation());
                    (distance <= FILLER_SNAP_DISTANCE_METERS).then_some((entity, distance))
                })
                .min_by(|left, right| left.1.total_cmp(&right.1))
                .map(|(entity, _)| entity);
            nozzle.was_held = false;
        }
        if let Some(vehicle_id) = nozzle.pending_vehicle_id {
            if let Some((entity, _, _)) = fillers.iter().find(|(_, _, filler)| {
                vehicles
                    .get(filler.vehicle)
                    .is_ok_and(|vehicle| vehicle.instance_id == vehicle_id)
            }) {
                nozzle.attached_to = Some(entity);
                nozzle.pending_vehicle_id = None;
            }
        }
        *transform = if let Some((_, filler, _)) = nozzle
            .attached_to
            .and_then(|entity| fillers.get(entity).ok())
        {
            nozzle_filler_transform(filler, nozzle.outlet_local)
        } else {
            nozzle.attached_to = None;
            nozzle_home_transform(bowser_transform, nodes.nozzle_home_local)
        };
        if nozzle.attached_to.is_some() && sensor.is_none() {
            commands.entity(entity).insert(Sensor);
        } else if nozzle.attached_to.is_none() && sensor.is_some() {
            commands.entity(entity).remove::<Sensor>();
        }
        if !body.is_some_and(|body| *body == RigidBody::Static) {
            commands.entity(entity).insert((
                RigidBody::Static,
                LinearVelocity::ZERO,
                AngularVelocity::ZERO,
            ));
        }
        if let Some(mut linear) = linear {
            linear.0 = Vec3::ZERO;
        }
        if let Some(mut angular) = angular {
            angular.0 = Vec3::ZERO;
        }
    }
}

fn nozzle_filler_transform(filler: &GlobalTransform, outlet_local: Transform) -> Transform {
    let filler = filler.compute_transform();
    let rotation = filler.rotation * outlet_local.rotation.inverse();
    Transform::from_translation(filler.translation - rotation * outlet_local.translation)
        .with_rotation(rotation)
}

#[allow(clippy::type_complexity)]
fn update_hoses(
    time: Res<Time>,
    marker_transforms: Query<&GlobalTransform>,
    nozzle_transforms: Query<&Transform, (With<FuelNozzle>, Without<FuelHose>)>,
    mut hoses: Query<
        (&mut FuelHose, &mut Transform),
        (Without<FuelNozzle>, Without<FuelBowserNodes>),
    >,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let delta_seconds = time.delta_secs().clamp(0.0, 0.05);
    for (mut hose, mut transform) in &mut hoses {
        let (Ok(start), Ok(nozzle)) = (
            marker_transforms.get(hose.hose_start),
            nozzle_transforms.get(hose.nozzle),
        ) else {
            continue;
        };
        let start = start.translation();
        let end = nozzle.transform_point(hose.hose_in_local);
        let hose_origin = start.lerp(end, 0.5);
        let hose = &mut *hose;
        simulate_hose(
            &mut hose.points,
            &mut hose.previous_points,
            start,
            end,
            hose.max_length_meters,
            delta_seconds,
        );
        *transform = Transform::from_translation(hose_origin);
        let local_points = hose
            .points
            .iter()
            .map(|point| *point - hose_origin)
            .collect::<Vec<_>>();
        if let Some(mut mesh) = meshes.get_mut(&hose.mesh) {
            *mesh = hose_tube_mesh(&local_points);
        }
    }
}

fn remove_orphaned_parts(
    mut commands: Commands,
    bowsers: Query<(), With<PlacedToolProp>>,
    parts: Query<(Entity, Option<&FuelNozzle>, Option<&FuelHose>)>,
) {
    for (entity, nozzle, hose) in &parts {
        let bowser = nozzle
            .map(|part| part.bowser)
            .or_else(|| hose.map(|part| part.bowser));
        if bowser.is_some_and(|bowser| bowsers.get(bowser).is_err()) {
            commands.entity(entity).despawn();
        }
    }
}

fn nozzle_home_transform(bowser: &GlobalTransform, home_local: Transform) -> Transform {
    let mut transform = Transform::from_matrix(bowser.to_matrix() * home_local.to_matrix());
    transform.scale = Vec3::ONE;
    transform
}

fn nozzle_body_transform(nozzle_world: Transform) -> Transform {
    Transform {
        translation: nozzle_world.translation,
        rotation: nozzle_world.rotation,
        scale: Vec3::ONE,
    }
}

fn nozzle_body_local_point(nozzle_local: Vec3, model_scale: Vec3) -> Vec3 {
    nozzle_local * model_scale
}

fn simulate_hose(
    points: &mut [Vec3],
    previous_points: &mut [Vec3],
    start: Vec3,
    end: Vec3,
    max_length_meters: f32,
    delta_seconds: f32,
) {
    if points.len() < 2 || previous_points.len() != points.len() {
        return;
    }
    points[0] = start;
    let last = points.len() - 1;
    points[last] = end;
    let segment_length = max_length_meters.max(start.distance(end)).max(0.01) / last as f32;
    let dt = delta_seconds.clamp(0.0, 0.05);
    let gravity_step = Vec3::NEG_Y * (9.81 * dt * dt);

    for index in 1..last {
        let position = points[index];
        let velocity = (position - previous_points[index]) * 0.985;
        previous_points[index] = position;
        points[index] += velocity + gravity_step;
    }

    for _ in 0..6 {
        points[0] = start;
        points[last] = end;
        for index in 0..last {
            let delta = points[index + 1] - points[index];
            let distance = delta.length();
            if distance <= f32::EPSILON {
                continue;
            }
            let correction = delta * ((distance - segment_length) / distance);
            if index == 0 {
                points[index + 1] -= correction;
            } else if index + 1 == last {
                points[index] += correction;
            } else {
                points[index] += correction * 0.5;
                points[index + 1] -= correction * 0.5;
            }
        }
    }
    points[0] = start;
    points[last] = end;
}

fn hose_tube_mesh(points: &[Vec3]) -> Mesh {
    let mut vertices = Vec::with_capacity(points.len() * HOSE_RADIAL_SEGMENTS);
    let mut normals = Vec::with_capacity(vertices.capacity());
    let mut uvs = Vec::with_capacity(vertices.capacity());
    for (index, point) in points.iter().enumerate() {
        let tangent = if index == 0 {
            points.get(1).copied().unwrap_or(*point) - point
        } else if index + 1 == points.len() {
            *point - points[index - 1]
        } else {
            points[index + 1] - points[index - 1]
        }
        .normalize_or_zero();
        let mut axis_a = tangent.cross(Vec3::Y).normalize_or_zero();
        if axis_a.length_squared() < 0.5 {
            axis_a = tangent.cross(Vec3::X).normalize_or_zero();
        }
        let axis_b = tangent.cross(axis_a).normalize_or_zero();
        for radial in 0..HOSE_RADIAL_SEGMENTS {
            let angle = std::f32::consts::TAU * radial as f32 / HOSE_RADIAL_SEGMENTS as f32;
            let normal = axis_a * angle.cos() + axis_b * angle.sin();
            vertices.push((*point + normal * HOSE_RADIUS_METERS).to_array());
            normals.push(normal.to_array());
            uvs.push([
                radial as f32 / HOSE_RADIAL_SEGMENTS as f32,
                index as f32 / points.len().max(1) as f32,
            ]);
        }
    }

    let mut indices = Vec::with_capacity(points.len() * HOSE_RADIAL_SEGMENTS * 6);
    for ring in 0..points.len().saturating_sub(1) {
        let current = (ring * HOSE_RADIAL_SEGMENTS) as u32;
        let next = current + HOSE_RADIAL_SEGMENTS as u32;
        for radial in 0..HOSE_RADIAL_SEGMENTS {
            let around = (radial + 1) % HOSE_RADIAL_SEGMENTS;
            let a = current + radial as u32;
            let b = current + around as u32;
            let c = next + around as u32;
            let d = next + radial as u32;
            indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vertices);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::AssetPlugin;

    #[test]
    fn filler_binding_requires_a_tank_and_both_named_nodes() {
        let mut app = App::new();
        app.add_systems(Update, bind_vehicle_fillers);
        let vehicle = app
            .world_mut()
            .spawn((Vehicle, LiquidContainer::new(87.0).unwrap()))
            .id();
        let scene = app.world_mut().spawn(ChildOf(vehicle)).id();
        let marker = app
            .world_mut()
            .spawn((ChildOf(scene), Name::new("fuel_filler_point")))
            .id();
        app.update();
        assert!(app.world().get::<VehicleFuelFiller>(marker).is_none());
        let visual = app
            .world_mut()
            .spawn((ChildOf(scene), Name::new("fuel_filler")))
            .id();
        app.update();
        let filler = app.world().get::<VehicleFuelFiller>(marker).unwrap();
        assert_eq!(filler.vehicle, vehicle);
        assert_eq!(filler.visual, visual);
        app.world_mut()
            .entity_mut(vehicle)
            .remove::<LiquidContainer>();
        let other_vehicle = app.world_mut().spawn(Vehicle).id();
        let other_marker = app
            .world_mut()
            .spawn((ChildOf(other_vehicle), Name::new("fuel_filler_point")))
            .id();
        app.world_mut()
            .spawn((ChildOf(other_vehicle), Name::new("fuel_filler")));
        app.update();
        assert!(app.world().get::<VehicleFuelFiller>(marker).is_none());
        assert!(app.world().get::<VehicleFuelFiller>(other_marker).is_none());
    }

    #[test]
    fn nozzle_snaps_to_nearest_filler_on_release_and_tracks_its_pose() {
        let mut app = App::new();
        app.init_resource::<HeldObject>()
            .add_systems(Update, return_unheld_nozzles);
        let bowser = app
            .world_mut()
            .spawn((
                GlobalTransform::IDENTITY,
                FuelBowserNodes {
                    nozzle_home_local: Transform::from_xyz(0.0, 1.0, 0.0),
                },
            ))
            .id();
        let outlet = Transform::from_xyz(0.0, 0.0, -0.2).with_rotation(Quat::from_rotation_x(0.3));
        let nozzle = app
            .world_mut()
            .spawn((
                Transform::from_xyz(2.0, 1.0, 0.2),
                FuelNozzle {
                    bowser,
                    outlet_local: outlet,
                    attached_to: None,
                    pending_vehicle_id: None,
                    was_held: false,
                },
                RigidBody::Static,
            ))
            .id();
        let vehicle = app.world_mut().spawn_empty().id();
        let first = app
            .world_mut()
            .spawn((
                GlobalTransform::from(
                    Transform::from_xyz(2.2, 1.0, 0.0).with_rotation(Quat::from_rotation_z(0.6)),
                ),
                VehicleFuelFiller {
                    vehicle,
                    visual: vehicle,
                },
            ))
            .id();
        let closer = app
            .world_mut()
            .spawn((
                GlobalTransform::from(
                    Transform::from_xyz(2.05, 1.0, 0.0).with_rotation(Quat::from_rotation_z(-0.4)),
                ),
                VehicleFuelFiller {
                    vehicle,
                    visual: vehicle,
                },
            ))
            .id();
        app.world_mut().resource_mut::<HeldObject>().entity = Some(nozzle);
        app.update();
        app.world_mut().resource_mut::<HeldObject>().entity = None;
        app.update();

        assert_eq!(
            app.world().get::<FuelNozzle>(nozzle).unwrap().attached_to,
            Some(closer)
        );
        assert!(app.world().get::<Sensor>(nozzle).is_some());
        let body = *app.world().get::<Transform>(nozzle).unwrap();
        let marker = app.world().get::<GlobalTransform>(closer).unwrap();
        assert!(
            body.transform_point(outlet.translation)
                .abs_diff_eq(marker.translation(), 0.0001)
        );
        assert!(
            (body.rotation * outlet.rotation)
                .abs_diff_eq(marker.compute_transform().rotation, 0.0001)
        );

        let moved = Transform::from_xyz(5.0, 2.0, 1.0).with_rotation(Quat::from_rotation_y(0.7));
        *app.world_mut().get_mut::<GlobalTransform>(closer).unwrap() = GlobalTransform::from(moved);
        app.update();
        assert!(
            app.world()
                .get::<Transform>(nozzle)
                .unwrap()
                .transform_point(outlet.translation)
                .abs_diff_eq(moved.translation, 0.0001)
        );

        app.world_mut().resource_mut::<HeldObject>().entity = Some(nozzle);
        app.update();
        assert!(app.world().get::<Sensor>(nozzle).is_none());
        *app.world_mut().get_mut::<Transform>(nozzle).unwrap() =
            Transform::from_xyz(-4.0, 1.0, 0.0);
        app.world_mut().resource_mut::<HeldObject>().entity = None;
        app.update();
        assert_eq!(
            app.world().get::<Transform>(nozzle).unwrap().translation,
            Vec3::Y
        );
        assert_ne!(first, closer);
    }

    #[test]
    fn restored_nozzle_waits_for_the_vehicle_filler() {
        let mut app = App::new();
        app.init_resource::<HeldObject>()
            .add_systems(Update, return_unheld_nozzles);
        let bowser = app
            .world_mut()
            .spawn((
                GlobalTransform::IDENTITY,
                FuelBowserNodes {
                    nozzle_home_local: Transform::default(),
                },
            ))
            .id();
        let nozzle = app
            .world_mut()
            .spawn((
                Transform::default(),
                FuelNozzle {
                    bowser,
                    outlet_local: Transform::default(),
                    attached_to: None,
                    pending_vehicle_id: Some(42),
                    was_held: false,
                },
                RigidBody::Static,
            ))
            .id();
        app.update();
        assert_eq!(attached_vehicle_id(app.world(), bowser), Some(42));
        let vehicle = app
            .world_mut()
            .spawn(VehicleInstance {
                instance_id: 42,
                definition_id: "example".into(),
                owner_player_id: 1,
            })
            .id();
        let marker = app
            .world_mut()
            .spawn((
                GlobalTransform::from(Transform::from_xyz(3.0, 1.0, 0.0)),
                VehicleFuelFiller {
                    vehicle,
                    visual: vehicle,
                },
            ))
            .id();
        app.update();
        assert_eq!(
            app.world().get::<FuelNozzle>(nozzle).unwrap().attached_to,
            Some(marker)
        );
        assert_eq!(
            app.world().get::<Transform>(nozzle).unwrap().translation,
            Vec3::new(3.0, 1.0, 0.0)
        );
        assert_eq!(attached_vehicle_id(app.world(), bowser), Some(42));
        app.world_mut().entity_mut(marker).despawn();
        app.update();
        assert_eq!(
            app.world().get::<Transform>(nozzle).unwrap().translation,
            Vec3::ZERO
        );
    }

    #[test]
    fn setup_waits_for_and_copies_all_nozzle_mesh_primitives() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
        ))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .insert_resource(crate::inventory::parse_item_catalog(include_str!(
            "../../data/items.xml"
        )))
        .add_systems(
            PostUpdate,
            setup_fuel_bowsers.after(TransformSystems::Propagate),
        );

        let root = app
            .world_mut()
            .spawn((
                PlacedToolProp {
                    item_id: 9019,
                    owner: Entity::PLACEHOLDER,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
                Transform::from_xyz(3.0, 0.0, 2.0).with_rotation(Quat::from_rotation_y(0.5)),
            ))
            .id();
        let nozzle = app
            .world_mut()
            .spawn((
                ChildOf(root),
                Name::new("fuel_nozzle"),
                Transform::from_xyz(0.0, 1.0, 0.0).with_scale(Vec3::splat(0.05)),
                Visibility::Inherited,
            ))
            .id();
        for (name, translation) in [
            ("fuel_hose_start_point", Vec3::new(0.0, 2.0, 0.0)),
            ("fuel_pump_nozzle_hose_in_point", Vec3::new(0.0, 1.0, 0.2)),
            ("fuel_pump_nozzle_end.001", Vec3::new(0.0, 1.0, -0.2)),
        ] {
            app.world_mut().spawn((
                ChildOf(root),
                Name::new(name),
                Transform::from_translation(translation),
            ));
        }

        app.update();
        assert!(app.world().get::<FuelBowserNodes>(root).is_none());
        assert_eq!(
            *app.world().get::<Visibility>(nozzle).unwrap(),
            Visibility::Inherited
        );

        let mesh = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(Cuboid::default()));
        let material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        for x in [-1.0, 1.0] {
            app.world_mut().spawn((
                ChildOf(nozzle),
                Transform::from_xyz(x, 0.0, 0.0),
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material.clone()),
            ));
        }
        app.update();
        app.update();

        assert!(app.world().get::<FuelBowserNodes>(root).is_some());
        assert_eq!(
            *app.world().get::<Visibility>(nozzle).unwrap(),
            Visibility::Hidden
        );
        let world = app.world_mut();
        let mut nozzles =
            world.query_filtered::<(Entity, &Transform, &Children), With<FuelNozzle>>();
        let (body, body_transform, children) = nozzles.single(world).unwrap();
        assert_eq!(body_transform.scale, Vec3::ONE);
        assert!(world.get::<HoldableObject>(body).is_some());
        let visuals = children
            .iter()
            .filter_map(|entity| {
                let mesh = world.get::<Mesh3d>(entity)?;
                let transform = world.get::<GlobalTransform>(entity)?;
                Some((mesh, transform))
            })
            .collect::<Vec<_>>();
        assert_eq!(visuals.len(), 2);
        assert!(visuals.iter().all(|(visual, _)| visual.0 == mesh));
        assert!(visuals.iter().all(|(_, transform)| {
            transform.translation().distance(body_transform.translation) < 0.051
        }));
        let mut hoses = world.query_filtered::<Entity, With<FuelHose>>();
        assert_eq!(hoses.iter(world).count(), 1);
    }

    #[test]
    fn hose_simulation_keeps_both_ends_fixed_and_respects_length() {
        let start = Vec3::ZERO;
        let end = Vec3::new(2.0, 0.0, 0.0);
        let mut points = (0..HOSE_POINT_COUNT)
            .map(|index| start.lerp(end, index as f32 / (HOSE_POINT_COUNT - 1) as f32))
            .collect::<Vec<_>>();
        let mut previous = points.clone();
        for _ in 0..60 {
            simulate_hose(&mut points, &mut previous, start, end, 3.0, 1.0 / 60.0);
        }

        assert_eq!(points[0], start);
        assert_eq!(*points.last().unwrap(), end);
        assert!(points[HOSE_POINT_COUNT / 2].y < 0.0);
        assert!(points
            .windows(2)
            .all(|segment| segment[0].distance(segment[1]) <= 0.22));
    }

    #[test]
    fn hose_mesh_has_valid_tube_topology() {
        let mesh = hose_tube_mesh(&[Vec3::ZERO, Vec3::X, Vec3::new(2.0, 1.0, 0.0)]);
        assert_eq!(mesh.primitive_topology(), PrimitiveTopology::TriangleList);
        assert!(matches!(mesh.indices(), Some(Indices::U32(_))));
        assert_eq!(
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap()
                .len(),
            3 * HOSE_RADIAL_SEGMENTS
        );
    }

    #[test]
    fn nozzle_home_transform_tracks_the_bowser_transform() {
        let bowser = GlobalTransform::from(
            Transform::from_xyz(5.0, 1.0, -2.0).with_rotation(Quat::from_rotation_y(0.5)),
        );
        let home = Transform::from_xyz(1.0, 0.5, 0.0).with_scale(Vec3::splat(0.05));
        let returned = nozzle_home_transform(&bowser, home);

        assert_eq!(
            returned.translation,
            bowser.transform_point(home.translation)
        );
        assert_eq!(returned.scale, Vec3::ONE);
    }

    #[test]
    fn nozzle_visual_scale_does_not_shrink_its_pickup_body_or_anchor_points() {
        let nozzle_world = Transform::from_xyz(2.0, 1.0, -3.0)
            .with_rotation(Quat::from_rotation_y(0.7))
            .with_scale(Vec3::new(0.035, 0.052, 0.052));
        let nozzle_body = nozzle_body_transform(nozzle_world);
        let hose_in_nozzle_local = Vec3::new(0.0, 0.4, 3.0);
        let hose_in_body_local = nozzle_body_local_point(hose_in_nozzle_local, nozzle_world.scale);

        assert_eq!(nozzle_body.scale, Vec3::ONE);
        assert!(nozzle_body
            .transform_point(hose_in_body_local)
            .abs_diff_eq(nozzle_world.transform_point(hose_in_nozzle_local), 0.0001));
    }
}
