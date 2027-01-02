//! Screen-centred reticle for on-foot world interactions.

use avian3d::prelude::{ColliderOf, RigidBodyColliders, SpatialQuery, SpatialQueryFilter};
use bevy::camera::primitives::Aabb;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

use crate::electrical::{CarBattery, SolarPanel};
use crate::inventory::ItemCatalog;
use crate::player::{FollowCamera, Player};
use crate::storage::StorageContainerInventory;
use crate::tool_placement::PlacedToolProp;
use crate::vehicle::Driving;
use crate::wires::WireNetwork;
use crate::world_interaction::{
    holdable_is_available, openable_node_bounds, ray_aabb_distance, HoldableObject, OpenableHinge,
};

const INTERACTION_REACH_METERS: f32 = 3.0;
const RETICLE_RADIUS: f32 = 5.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ReticleTarget {
    #[default]
    None,
    Holdable,
    Openable,
    Unavailable,
}

impl ReticleTarget {
    fn color(self) -> egui::Color32 {
        match self {
            Self::None => egui::Color32::WHITE,
            Self::Holdable => egui::Color32::from_rgb(70, 230, 105),
            Self::Openable => egui::Color32::from_rgb(255, 170, 45),
            Self::Unavailable => egui::Color32::from_rgb(245, 75, 75),
        }
    }
}

/// Gives movable hinges priority and only marks ready, in-reach props as holdable.
fn classify_target(
    aimed_at_openable: bool,
    holdable: bool,
    within_reach: bool,
    available: bool,
    collider_ready: bool,
) -> ReticleTarget {
    if aimed_at_openable {
        ReticleTarget::Openable
    } else if holdable && within_reach && available && collider_ready {
        ReticleTarget::Holdable
    } else {
        ReticleTarget::Unavailable
    }
}

fn should_draw_crosshair(driving: Option<&Driving>) -> bool {
    !driving.is_some_and(|driving| driving.vehicle.is_some())
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CrosshairPlugin;

impl Plugin for CrosshairPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(EguiPrimaryContextPass, draw_crosshair);
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
/// Draws a centered reticle and colors it for the nearest placed prop under aim.
fn draw_crosshair(
    mut contexts: EguiContexts,
    windows: Query<&CursorOptions, With<PrimaryWindow>>,
    players: Query<(Entity, &Transform), With<Player>>,
    cameras: Query<&Transform, With<FollowCamera>>,
    props: Query<(
        Entity,
        &Transform,
        &PlacedToolProp,
        Option<&HoldableObject>,
        Option<&OpenableHinge>,
        Option<&StorageContainerInventory>,
        Option<&CarBattery>,
        Option<&SolarPanel>,
        Option<&RigidBodyColliders>,
    )>,
    nodes: Query<(
        Option<&Name>,
        Option<&Children>,
        Option<&Aabb>,
        Option<&GlobalTransform>,
    )>,
    standalone_holdables: Query<
        (
            &Transform,
            &HoldableObject,
            Option<&RigidBodyColliders>,
            Option<&StorageContainerInventory>,
            Option<&CarBattery>,
            Option<&SolarPanel>,
        ),
        Without<PlacedToolProp>,
    >,
    collider_bodies: Query<&ColliderOf>,
    spatial: SpatialQuery,
    catalog: Option<Res<ItemCatalog>>,
    wires: Option<Res<WireNetwork>>,
    driving: Option<Res<Driving>>,
) {
    if !should_draw_crosshair(driving.as_deref()) {
        return;
    }
    let (Ok(window), Ok((player_entity, player)), Ok(camera)) =
        (windows.single(), players.single(), cameras.single())
    else {
        return;
    };
    if window.grab_mode != CursorGrabMode::Locked {
        return;
    }

    let direction = camera.forward().as_vec3();
    let max_distance = INTERACTION_REACH_METERS + camera.translation.distance(player.translation);
    let mut nearest: Option<(f32, ReticleTarget)> = None;

    for (entity, transform, prop, holdable, hinge, storage, battery, solar_panel, colliders) in
        &props
    {
        let item = catalog
            .as_deref()
            .and_then(|catalog| catalog.get(prop.item_id));
        let openable_distance = item
            .and_then(|item| item.openable_node.as_deref())
            .and_then(|node_name| find_named_descendant(entity, node_name, &nodes))
            .and_then(|node| openable_node_bounds(node, &nodes))
            .and_then(|(minimum, maximum)| {
                ray_aabb_distance(camera.translation, direction, minimum, maximum)
                    .filter(|distance| *distance <= max_distance)
            });
        let (distance, aimed_at_openable) = if let (Some(distance), Some(_)) =
            (openable_distance, hinge)
        {
            (distance, true)
        } else {
            let Some((minimum, maximum)) = openable_node_bounds(entity, &nodes) else {
                continue;
            };
            let Some(distance) = ray_aabb_distance(camera.translation, direction, minimum, maximum)
                .filter(|distance| *distance <= max_distance)
            else {
                continue;
            };
            (distance, false)
        };
        let target = classify_target(
            aimed_at_openable,
            holdable.is_some(),
            transform.translation.distance(player.translation) <= INTERACTION_REACH_METERS,
            holdable_is_available(storage, battery, solar_panel, wires.as_deref()),
            colliders.is_some_and(|colliders| colliders.iter().next().is_some()),
        );
        if nearest.is_none_or(|(nearest_distance, _)| distance < nearest_distance) {
            nearest = Some((distance, target));
        }
    }

    // Use the same physics hit as pickup for detached objects such as fuel nozzles.
    let filter = SpatialQueryFilter::from_excluded_entities([player_entity]);
    if let Some(hit) = spatial.cast_ray(
        camera.translation,
        camera.forward(),
        max_distance,
        true,
        &filter,
    ) {
        let body = collider_bodies
            .get(hit.entity)
            .map_or(hit.entity, |collider| collider.body);
        if let Ok((transform, _, colliders, storage, battery, solar_panel)) =
            standalone_holdables.get(body)
        {
            let target = classify_target(
                false,
                true,
                transform.translation.distance(player.translation) <= INTERACTION_REACH_METERS,
                holdable_is_available(storage, battery, solar_panel, wires.as_deref()),
                colliders.is_some_and(|colliders| colliders.iter().next().is_some()),
            );
            nearest = Some((hit.distance, target));
        }
    }

    let Ok(context) = contexts.ctx_mut() else {
        return;
    };
    let center = context.content_rect().center();
    let color = nearest.map_or(ReticleTarget::None.color(), |(_, target)| target.color());
    let painter = context.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("mtt_game3d_crosshair"),
    ));
    painter.circle_stroke(
        center,
        RETICLE_RADIUS,
        egui::Stroke::new(3.0, egui::Color32::from_black_alpha(190)),
    );
    painter.circle_stroke(center, RETICLE_RADIUS, egui::Stroke::new(1.5, color));
}

#[allow(clippy::type_complexity)]
/// Finds the configured movable model node below a placed prop.
fn find_named_descendant(
    root: Entity,
    target_name: &str,
    nodes: &Query<(
        Option<&Name>,
        Option<&Children>,
        Option<&Aabb>,
        Option<&GlobalTransform>,
    )>,
) -> Option<Entity> {
    let mut pending = nodes.get(root).ok()?.1?.iter().collect::<Vec<_>>();
    while let Some(entity) = pending.pop() {
        let Ok((name, children, _, _)) = nodes.get(entity) else {
            continue;
        };
        if name.is_some_and(|name| name.as_str() == target_name) {
            return Some(entity);
        }
        if let Some(children) = children {
            pending.extend(children.iter());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reticle_colors_distinguish_grab_hinge_and_unavailable_targets() {
        assert_eq!(ReticleTarget::None.color(), egui::Color32::WHITE);
        assert_eq!(
            ReticleTarget::Holdable.color(),
            egui::Color32::from_rgb(70, 230, 105)
        );
        assert_eq!(
            ReticleTarget::Openable.color(),
            egui::Color32::from_rgb(255, 170, 45)
        );
        assert_eq!(
            ReticleTarget::Unavailable.color(),
            egui::Color32::from_rgb(245, 75, 75)
        );
    }

    #[test]
    fn reticle_only_marks_a_ready_in_reach_holdable_as_green() {
        assert_eq!(
            classify_target(false, true, true, true, true),
            ReticleTarget::Holdable
        );
        assert_eq!(
            classify_target(false, false, true, true, true),
            ReticleTarget::Unavailable
        );
        assert_eq!(
            classify_target(false, true, false, true, true),
            ReticleTarget::Unavailable
        );
        assert_eq!(
            classify_target(false, true, true, false, true),
            ReticleTarget::Unavailable
        );
        assert_eq!(
            classify_target(false, true, true, true, false),
            ReticleTarget::Unavailable
        );
    }

    #[test]
    fn reticle_marks_a_movable_hinge_orange_before_holdability() {
        assert_eq!(
            classify_target(true, false, false, false, false),
            ReticleTarget::Openable
        );
    }

    #[test]
    fn reticle_is_hidden_only_while_driving() {
        assert!(should_draw_crosshair(None));
        assert!(should_draw_crosshair(Some(&Driving::default())));

        let driving = Driving {
            vehicle: Some(Entity::PLACEHOLDER),
            ..default()
        };
        assert!(!should_draw_crosshair(Some(&driving)));
    }
}
