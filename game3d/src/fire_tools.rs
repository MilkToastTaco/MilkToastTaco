//! Placeable fire tools and the fire extinguisher's harmless particle spray.

use bevy::ecs::system::SystemParam;
use bevy::gltf::GltfAssetLabel;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};

use crate::editor::EditorState;
use crate::inventory::{
    InventoryMenu, ItemCatalog, ItemRadialActionSelected, PlayerInventory, RadialMenu,
};
use crate::player::Player;
use crate::shop::ShopMenu;
use crate::tool_placement::ToolPlacementState;
use crate::vehicle::Driving;

pub(crate) const FIRE_EXTINGUISHER_ITEM_ID: i32 = 9008;
pub(crate) const EQUIP_EXTINGUISHER_ACTION: &str = "equip_fire_extinguisher";
pub(crate) const UNEQUIP_EXTINGUISHER_ACTION: &str = "unequip_fire_extinguisher";
const HELD_EXTINGUISHER_OFFSET: Vec3 = Vec3::new(0.42, 0.18, -0.38);
const SPRAY_NOZZLE_OFFSET: Vec3 = Vec3::new(0.42, 0.5, -0.62);
const PARTICLE_INTERVAL_SECONDS: f32 = 0.035;
const MAX_PARTICLES_PER_FRAME: usize = 6;

#[derive(Component)]
struct HeldExtinguisher;

#[derive(Component)]
struct ExtinguisherSprayParticle {
    velocity: Vec3,
    remaining_seconds: f32,
    lifetime_seconds: f32,
}

#[derive(Resource)]
struct SprayParticleAssets {
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
}

#[derive(Clone, Copy)]
struct EquippedExtinguisher {
    player: Entity,
    active_slot: usize,
    visual: Entity,
}

#[derive(Resource, Default)]
pub(crate) struct ExtinguisherEquipment {
    equipped: Option<EquippedExtinguisher>,
    emission_remainder: f32,
}

impl ExtinguisherEquipment {
    pub(crate) fn is_equipped_for(&self, player: Entity, active_slot: usize) -> bool {
        self.equipped.is_some_and(|equipped| {
            equipped.player == player && equipped.active_slot == active_slot
        })
    }
}

#[derive(SystemParam)]
struct SprayBlockers<'w> {
    inventory: Res<'w, InventoryMenu>,
    radial: Res<'w, RadialMenu>,
    shop: Res<'w, ShopMenu>,
    placement: Res<'w, ToolPlacementState>,
    editor: Res<'w, EditorState>,
    driving: Res<'w, Driving>,
}

#[derive(SystemParam)]
struct SprayContext<'w, 's> {
    buttons: Res<'w, ButtonInput<MouseButton>>,
    equipment: ResMut<'w, ExtinguisherEquipment>,
    players: Query<'w, 's, &'static Transform, With<Player>>,
    windows: Query<'w, 's, &'static CursorOptions, With<PrimaryWindow>>,
    blockers: SprayBlockers<'w>,
    assets: Res<'w, SprayParticleAssets>,
    time: Res<'w, Time>,
}

/// Handles equipping, placing and spraying the extinguisher; lighter placement
/// is provided by the shared item-defined placement system.
pub(crate) struct FireToolsPlugin;

impl Plugin for FireToolsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ExtinguisherEquipment>()
            .add_systems(Startup, create_spray_particle_assets)
            .add_systems(
                Update,
                (
                    handle_extinguisher_actions,
                    validate_equipped_extinguisher,
                    spray_extinguisher,
                    advance_spray_particles,
                )
                    .chain(),
            );
    }
}

fn create_spray_particle_assets(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.insert_resource(SprayParticleAssets {
        mesh: meshes.add(Sphere::new(1.0)),
        material: materials.add(StandardMaterial {
            base_color: Color::WHITE,
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            ..default()
        }),
    });
}

fn handle_extinguisher_actions(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    catalog: Res<ItemCatalog>,
    mut actions: MessageReader<ItemRadialActionSelected>,
    mut equipment: ResMut<ExtinguisherEquipment>,
    players: Query<&PlayerInventory, With<Player>>,
) {
    for action in actions.read() {
        match action.action_id.as_str() {
            EQUIP_EXTINGUISHER_ACTION if action.item_id == FIRE_EXTINGUISHER_ITEM_ID => {
                let active_item_matches = players
                    .get(action.player)
                    .ok()
                    .and_then(|inventory| inventory.active_slots().get(action.active_slot))
                    .and_then(Option::as_ref)
                    .is_some_and(|stack| {
                        stack.item_id == FIRE_EXTINGUISHER_ITEM_ID && stack.quantity > 0
                    });
                if !active_item_matches {
                    crate::logging::warning(
                        "fire_tools",
                        "Could not equip the extinguisher because it is not in the selected slot",
                    );
                    continue;
                }
                let Some(model_path) = catalog
                    .get(FIRE_EXTINGUISHER_ITEM_ID)
                    .and_then(|item| item.placement_model.as_deref())
                else {
                    crate::logging::warning(
                        "fire_tools",
                        "Fire extinguisher has no model configured in the item catalogue",
                    );
                    continue;
                };
                if let Some(previous) = equipment.equipped.take() {
                    commands.entity(previous.visual).despawn();
                }
                let visual = commands
                    .spawn((
                        HeldExtinguisher,
                        WorldAssetRoot(
                            asset_server
                                .load(GltfAssetLabel::Scene(0).from_asset(model_path.to_string())),
                        ),
                        Transform::from_translation(HELD_EXTINGUISHER_OFFSET),
                        Visibility::Visible,
                    ))
                    .id();
                commands.entity(action.player).add_child(visual);
                equipment.equipped = Some(EquippedExtinguisher {
                    player: action.player,
                    active_slot: action.active_slot,
                    visual,
                });
                equipment.emission_remainder = 0.0;
                crate::logging::note("fire_tools", "Equipped the fire extinguisher");
            }
            UNEQUIP_EXTINGUISHER_ACTION
                if action.item_id == FIRE_EXTINGUISHER_ITEM_ID
                    && equipment.is_equipped_for(action.player, action.active_slot) =>
            {
                if let Some(equipped) = equipment.equipped.take() {
                    commands.entity(equipped.visual).despawn();
                }
                equipment.emission_remainder = 0.0;
                crate::logging::note("fire_tools", "Unequipped the fire extinguisher");
            }
            _ => {}
        }
    }
}

fn validate_equipped_extinguisher(
    mut commands: Commands,
    mut equipment: ResMut<ExtinguisherEquipment>,
    players: Query<&PlayerInventory, With<Player>>,
) {
    let Some(equipped) = equipment.equipped else {
        return;
    };
    let still_active = players
        .get(equipped.player)
        .ok()
        .and_then(|inventory| inventory.active_slots().get(equipped.active_slot))
        .and_then(Option::as_ref)
        .is_some_and(|stack| stack.item_id == FIRE_EXTINGUISHER_ITEM_ID && stack.quantity > 0);
    if !still_active {
        commands.entity(equipped.visual).despawn();
        equipment.equipped = None;
        equipment.emission_remainder = 0.0;
    }
}

fn spray_extinguisher(
    mut commands: Commands,
    mut random_state: Local<u32>,
    mut context: SprayContext,
) {
    let can_spray = context.buttons.pressed(MouseButton::Left)
        && context
            .windows
            .single()
            .is_ok_and(|window| window.grab_mode == CursorGrabMode::Locked)
        && !context.blockers.inventory.open
        && !context.blockers.radial.open
        && !context.blockers.shop.open
        && !context.blockers.placement.active
        && !context.blockers.editor.open
        && context.blockers.driving.vehicle.is_none();
    let Some(equipped) = context.equipment.equipped else {
        return;
    };
    if !can_spray {
        context.equipment.emission_remainder = 0.0;
        return;
    }
    let Ok(player_transform) = context.players.get(equipped.player) else {
        return;
    };

    context.equipment.emission_remainder += context.time.delta_secs().min(0.1);
    let forward = player_transform.rotation * Vec3::NEG_Z;
    let origin = player_transform.translation + player_transform.rotation * SPRAY_NOZZLE_OFFSET;
    let right = player_transform.rotation * Vec3::X;
    let up = player_transform.rotation * Vec3::Y;
    let mut emitted = 0;
    while context.equipment.emission_remainder >= PARTICLE_INTERVAL_SECONDS
        && emitted < MAX_PARTICLES_PER_FRAME
    {
        context.equipment.emission_remainder -= PARTICLE_INTERVAL_SECONDS;
        let spread_right = (random_unit(&mut random_state) - 0.5) * 0.28;
        let spread_up = (random_unit(&mut random_state) - 0.5) * 0.22;
        let speed = 3.5 + random_unit(&mut random_state) * 1.7;
        let lifetime = 0.45 + random_unit(&mut random_state) * 0.25;
        let size = 0.035 + random_unit(&mut random_state) * 0.035;
        let velocity = forward * speed + right * (spread_right * 4.0) + up * (spread_up * 4.0);
        commands.spawn((
            Mesh3d(context.assets.mesh.clone()),
            MeshMaterial3d(context.assets.material.clone()),
            Transform::from_translation(origin + right * spread_right + up * spread_up)
                .with_scale(Vec3::splat(size)),
            NotShadowCaster,
            ExtinguisherSprayParticle {
                velocity,
                remaining_seconds: lifetime,
                lifetime_seconds: lifetime,
            },
        ));
        emitted += 1;
    }
}

fn advance_spray_particles(
    mut commands: Commands,
    time: Res<Time>,
    mut particles: Query<(Entity, &mut Transform, &mut ExtinguisherSprayParticle)>,
) {
    let delta = time.delta_secs().min(0.1);
    for (entity, mut transform, mut particle) in &mut particles {
        particle.remaining_seconds -= delta;
        if particle.remaining_seconds <= 0.0 {
            commands.entity(entity).despawn();
            continue;
        }
        particle.velocity.y -= 1.2 * delta;
        particle.velocity *= 1.0 - delta * 0.8;
        transform.translation += particle.velocity * delta;
        let fade = (particle.remaining_seconds / particle.lifetime_seconds).clamp(0.0, 1.0);
        transform.scale = Vec3::splat(0.07 * fade.max(0.2));
    }
}

fn random_unit(state: &mut u32) -> f32 {
    *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*state >> 8) as f32 / (u32::MAX >> 8) as f32
}
