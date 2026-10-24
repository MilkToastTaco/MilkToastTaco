//! Wanted levels and pursuing police officers.
//!
//! Press Ctrl+P (or use the HUD button) to adjust a couch player's wanted
//! level and spawn officers. Officers steer around world obstacles, aim a
//! pistol at their assigned target, and fire projectiles that use the
//! existing health/knockdown flow.

use crate::avatar::AvatarMode;
use crate::collision::{resolve_circle, CollisionWorld, StaticShape, WALKER_RADIUS};
use crate::downed::Downed;
use crate::drive::DriveState;
use crate::players::{Player, PlayerId};
use crate::status::PlayerStatus;
use crate::walk::WalkState;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

pub const POLICE_BODY_FILE: &str = "2D/characters/cute_little_police_guy1.png";
pub const POLICE_GUN_FILE: &str = "2D/world/objects/misc/semi_automatic_pistol1.png";
pub const POLICE_BULLET_FILE: &str = "2D/world/objects/misc/bullet1.png";
pub const MAX_WANTED_LEVEL: u8 = 10;
pub const MAX_POLICE_OFFICERS: usize = 32;
pub const POLICE_BODY_SIZE: Vec2 = Vec2::splat(64.0);
pub const POLICE_GUN_SIZE: Vec2 = Vec2::new(18.0, 34.0);
pub const POLICE_BULLET_SIZE: Vec2 = Vec2::new(8.0, 4.0);
const POLICE_RADIUS: f32 = 20.0;
const POLICE_SPEED: f32 = 165.0;
const POLICE_ACCELERATION: f32 = 520.0;
const ENGAGE_RANGE: f32 = 300.0;
const FIRE_INTERVAL: f32 = 1.15;
const BULLET_SPEED: f32 = 720.0;
const BULLET_DAMAGE: f32 = 8.0;
const BULLET_LIFETIME: f32 = 1.5;
const POLICE_BULLET_RADIUS: f32 = 4.0;
const MUZZLE_FORWARD: f32 = 34.0;
const MUZZLE_LEFT: f32 = 11.0;

#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WantedLevel(pub u8);

impl WantedLevel {
    pub fn set(&mut self, level: u8) {
        self.0 = level.min(MAX_WANTED_LEVEL);
    }
}

#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PoliceMenuOpen(pub bool);

#[derive(Resource, Debug, Default)]
struct NextOfficerId(u32);

#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct PoliceOfficer {
    pub id: u32,
    pub pos: Vec2,
    pub vel: Vec2,
    pub heading: f32,
    pub aim: f32,
    pub target: Option<PlayerId>,
    fire_cooldown: f32,
}

#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
struct PoliceOfficerGun {
    owner: Entity,
}

#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct PoliceBullet {
    pub target: PlayerId,
    pub vel: Vec2,
    pub age: f32,
    pub lifetime: f32,
    pub damage: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct TargetInfo {
    id: PlayerId,
    level: u8,
    pos: Vec2,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PolicePlugin;

impl Plugin for PolicePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PoliceMenuOpen>()
            .init_resource::<NextOfficerId>()
            .add_systems(
                Update,
                (
                    ensure_wanted_levels,
                    toggle_police_menu,
                    police_officer_system,
                    police_bullet_system,
                ),
            )
            .add_systems(EguiPrimaryContextPass, police_menu_system);
    }
}

fn ensure_wanted_levels(
    mut commands: Commands,
    players: Query<Entity, (With<Player>, Without<WantedLevel>)>,
) {
    for entity in &players {
        commands.entity(entity).insert(WantedLevel::default());
    }
}

fn toggle_police_menu(
    keys: Res<ButtonInput<KeyCode>>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    mut open: ResMut<PoliceMenuOpen>,
    mut contexts: EguiContexts,
) {
    if editor.as_ref().is_some_and(|mode| mode.active)
        || !keys.just_pressed(KeyCode::KeyP)
        || !(keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight))
        || crate::input::typing_in_text_field(&mut contexts)
    {
        return;
    }
    open.0 = !open.0;
}

#[allow(clippy::too_many_arguments)]
fn police_menu_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut open: ResMut<PoliceMenuOpen>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    mut next_id: ResMut<NextOfficerId>,
    mut wanted: Query<(&Player, &mut WantedLevel)>,
    positions: Query<(&Player, &AvatarMode, &DriveState, &WalkState)>,
    officers: Query<(Entity, &PoliceOfficer)>,
    guns: Query<(Entity, &PoliceOfficerGun)>,
    mut contexts: EguiContexts,
) -> Result {
    if !open.0 || editor.as_ref().is_some_and(|mode| mode.active) {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let officer_count = officers.iter().count();
    let mut spawn_for = None;
    let mut remove_all = false;
    let mut close = false;
    egui::Window::new("Police — Ctrl+P")
        .id("mtt_police_menu".into())
        .default_size([390.0, 260.0])
        .max_size([480.0, 500.0])
        .resizable(false)
        .show(ctx, |ui| {
            ui.label(format!(
                "Wanted level: 0–{MAX_WANTED_LEVEL}. Higher levels make you a higher-priority target."
            ));
            ui.separator();
            let mut rows: Vec<(PlayerId, u8)> = wanted
                .iter()
                .map(|(player, level)| (player.id, level.0.min(MAX_WANTED_LEVEL)))
                .collect();
            rows.sort_by_key(|(id, _)| id.0);
            for (id, level) in rows {
                ui.horizontal(|ui| {
                    ui.label(format!("Player {}", id.index() + 1));
                    let mut value = level;
                    if ui
                        .add(egui::Slider::new(&mut value, 0..=MAX_WANTED_LEVEL).text("Wanted"))
                        .changed()
                    {
                        if let Some((_, mut current)) =
                            wanted.iter_mut().find(|(player, _)| player.id == id)
                        {
                            current.set(value);
                        }
                    }
                    if ui
                        .add_enabled(
                            officer_count < MAX_POLICE_OFFICERS,
                            egui::Button::new("Spawn officer"),
                        )
                        .clicked()
                    {
                        spawn_for = Some(id);
                    }
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(format!("Officers: {officer_count}/{MAX_POLICE_OFFICERS}"));
                if ui
                    .add_enabled(officer_count > 0, egui::Button::new("Remove all"))
                    .clicked()
                {
                    remove_all = true;
                }
                if ui.small_button("Close").clicked() {
                    close = true;
                }
            });
        });

    if let Some(id) = spawn_for {
        if officer_count < MAX_POLICE_OFFICERS {
            if let Some((_, mode, car, walker)) =
                positions.iter().find(|(player, ..)| player.id == id)
            {
                let target = if mode.on_foot() { walker.pos } else { car.pos };
                let angle = (next_id.0 as f32 * 2.399_963_1).rem_euclid(std::f32::consts::TAU);
                let pos = target + Vec2::from_angle(angle) * 600.0;
                spawn_officer(&mut commands, &asset_server, &mut next_id, pos, target);
            }
        }
    }
    if remove_all {
        for (entity, _) in &officers {
            commands.entity(entity).despawn();
        }
        for (entity, _) in &guns {
            commands.entity(entity).despawn();
        }
    }
    if close {
        open.0 = false;
    }
    Ok(())
}

fn spawn_officer(
    commands: &mut Commands,
    asset_server: &AssetServer,
    next_id: &mut NextOfficerId,
    pos: Vec2,
    target: Vec2,
) {
    let id = next_id.0;
    next_id.0 = next_id.0.wrapping_add(1);
    let aim = (target - pos).to_angle();
    let officer = commands
        .spawn((
            Sprite {
                image: asset_server.load(POLICE_BODY_FILE),
                custom_size: Some(POLICE_BODY_SIZE),
                ..default()
            },
            Transform::from_xyz(pos.x, pos.y, 3.2).with_rotation(Quat::from_rotation_z(
                aim + crate::walk::WALKER_BASE_ROTATION,
            )),
            PoliceOfficer {
                id,
                pos,
                vel: Vec2::ZERO,
                heading: aim,
                aim,
                target: None,
                fire_cooldown: 0.25,
            },
        ))
        .id();
    commands.spawn((
        Sprite {
            image: asset_server.load(POLICE_GUN_FILE),
            custom_size: Some(POLICE_GUN_SIZE),
            ..default()
        },
        Transform::from_xyz(pos.x, pos.y, 4.0)
            .with_rotation(Quat::from_rotation_z(aim + std::f32::consts::FRAC_PI_2)),
        PoliceOfficerGun { owner: officer },
    ));
}

fn choose_target(pos: Vec2, candidates: &[TargetInfo]) -> Option<TargetInfo> {
    candidates
        .iter()
        .copied()
        .filter(|target| target.level > 0)
        .max_by(|a, b| {
            a.level.cmp(&b.level).then_with(|| {
                b.pos
                    .distance_squared(pos)
                    .total_cmp(&a.pos.distance_squared(pos))
            })
        })
}

fn turn_toward(current: f32, target: f32, max_step: f32) -> f32 {
    let mut delta = (target - current + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    if delta.abs() <= max_step {
        target
    } else {
        delta = delta.signum() * max_step;
        current + delta
    }
}

fn steer_around_obstacles(pos: Vec2, target: Vec2, world: Option<&CollisionWorld>) -> Vec2 {
    let delta = target - pos;
    let Some(goal) = delta.try_normalize() else {
        return Vec2::ZERO;
    };
    let Some(world) = world else {
        return goal;
    };
    let statics: Vec<_> = world
        .statics
        .iter()
        .filter(|collider| collider.blocks_walk)
        .copied()
        .collect();
    if statics.is_empty() {
        return goal;
    }
    let mut best = goal;
    let mut best_score = f32::NEG_INFINITY;
    for step in -6..=6 {
        let direction = rotate_vec(goal, step as f32 * 0.22);
        let predicted = pos + direction * (POLICE_RADIUS * 3.0);
        let resolved = resolve_circle(predicted, POLICE_RADIUS, &statics);
        let score = direction.dot(goal) * 100.0 - resolved.distance(predicted) * 4.0;
        if score > best_score {
            best_score = score;
            best = direction;
        }
    }
    best
}

fn rotate_vec(vector: Vec2, angle: f32) -> Vec2 {
    let (sin, cos) = angle.sin_cos();
    Vec2::new(
        vector.x * cos - vector.y * sin,
        vector.x * sin + vector.y * cos,
    )
}

#[allow(clippy::too_many_arguments)]
fn police_officer_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    world: Option<Res<CollisionWorld>>,
    players: Query<(
        &Player,
        &AvatarMode,
        &DriveState,
        &WalkState,
        &WantedLevel,
        &PlayerStatus,
        Option<&Downed>,
    )>,
    mut officers: Query<(Entity, &mut PoliceOfficer, &mut Transform), Without<PoliceOfficerGun>>,
    mut guns: Query<(&PoliceOfficerGun, &mut Transform), Without<PoliceOfficer>>,
) {
    if editor.as_ref().is_some_and(|mode| mode.active) {
        return;
    }
    let dt = time.delta_secs().clamp(0.0, 0.1);
    if dt <= 0.0 {
        return;
    }
    let candidates: Vec<TargetInfo> = players
        .iter()
        .filter(|(_, _, _, _, wanted, status, downed)| {
            wanted.0 > 0 && !status.is_down() && downed.is_none()
        })
        .map(|(player, mode, car, walker, wanted, _, _)| TargetInfo {
            id: player.id,
            level: wanted.0.min(MAX_WANTED_LEVEL),
            pos: if mode.on_foot() { walker.pos } else { car.pos },
        })
        .collect();
    let mut poses = Vec::new();
    for (entity, mut officer, mut transform) in &mut officers {
        officer.fire_cooldown = (officer.fire_cooldown - dt).max(0.0);
        let target = choose_target(officer.pos, &candidates);
        officer.target = target.map(|target| target.id);
        if let Some(target) = target {
            let offset = target.pos - officer.pos;
            let distance = offset.length();
            officer.aim = offset.to_angle();
            if distance > ENGAGE_RANGE {
                let direction = steer_around_obstacles(officer.pos, target.pos, world.as_deref());
                let desired = direction * POLICE_SPEED;
                let blend = 1.0 - (-POLICE_ACCELERATION / POLICE_SPEED * dt).exp();
                officer.vel = officer.vel.lerp(desired, blend);
                let velocity = officer.vel;
                officer.pos += velocity * dt;
                if let Some(world) = world.as_deref() {
                    let statics: Vec<_> = world
                        .statics
                        .iter()
                        .filter(|collider| collider.blocks_walk)
                        .copied()
                        .collect();
                    officer.pos = resolve_circle(officer.pos, POLICE_RADIUS, &statics);
                }
                if officer.vel.length_squared() > 4.0 {
                    let movement = officer.vel.to_angle();
                    officer.heading = turn_toward(officer.heading, movement, 7.0 * dt);
                }
            } else {
                officer.vel = officer.vel.lerp(Vec2::ZERO, 1.0 - (-8.0 * dt).exp());
                if officer.fire_cooldown <= 0.0 {
                    spawn_police_bullet(
                        &mut commands,
                        &asset_server,
                        officer.pos,
                        officer.aim,
                        target.id,
                    );
                    officer.fire_cooldown = FIRE_INTERVAL;
                }
            }
        } else {
            officer.target = None;
            officer.vel = officer.vel.lerp(Vec2::ZERO, 1.0 - (-4.0 * dt).exp());
        }
        transform.translation.x = officer.pos.x;
        transform.translation.y = officer.pos.y;
        transform.rotation =
            Quat::from_rotation_z(officer.heading + crate::walk::WALKER_BASE_ROTATION);
        poses.push((entity, officer.pos, officer.aim));
    }
    for (gun, mut transform) in &mut guns {
        if let Some((_, pos, aim)) = poses.iter().find(|(entity, _, _)| *entity == gun.owner) {
            let left = Vec2::new(-aim.sin(), aim.cos()) * MUZZLE_LEFT;
            let hold = *pos + Vec2::from_angle(*aim) * (MUZZLE_FORWARD * 0.5) + left;
            transform.translation.x = hold.x;
            transform.translation.y = hold.y;
            transform.rotation = Quat::from_rotation_z(*aim + std::f32::consts::FRAC_PI_2);
        }
    }
}

fn spawn_police_bullet(
    commands: &mut Commands,
    asset_server: &AssetServer,
    pos: Vec2,
    aim: f32,
    target: PlayerId,
) {
    let left = Vec2::new(-aim.sin(), aim.cos()) * MUZZLE_LEFT;
    let origin = pos + Vec2::from_angle(aim) * MUZZLE_FORWARD + left;
    let velocity = Vec2::from_angle(aim) * BULLET_SPEED;
    commands.spawn((
        Sprite {
            image: asset_server.load(POLICE_BULLET_FILE),
            custom_size: Some(POLICE_BULLET_SIZE),
            ..default()
        },
        Transform::from_xyz(origin.x, origin.y, 5.0).with_rotation(Quat::from_rotation_z(aim)),
        PoliceBullet {
            target,
            vel: velocity,
            age: 0.0,
            lifetime: BULLET_LIFETIME,
            damage: BULLET_DAMAGE,
        },
    ));
}

#[allow(clippy::too_many_arguments)]
fn police_bullet_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
    world: Option<Res<CollisionWorld>>,
    mut impacts: MessageWriter<crate::lighting::ImpactFlash>,
    mut bullets: Query<(Entity, &mut Transform, &mut PoliceBullet)>,
    mut players: Query<(
        &Player,
        &AvatarMode,
        &DriveState,
        &WalkState,
        &mut PlayerStatus,
    )>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    for (entity, mut transform, mut bullet) in &mut bullets {
        transform.translation.x += bullet.vel.x * dt;
        transform.translation.y += bullet.vel.y * dt;
        bullet.age += dt;
        let pos = transform.translation.truncate();
        let mut hit = false;
        for (player, mode, car, walker, mut status) in &mut players {
            if player.id != bullet.target {
                continue;
            }
            let target = if mode.on_foot() { walker.pos } else { car.pos };
            if pos.distance(target) <= WALKER_RADIUS + POLICE_BULLET_RADIUS {
                status.damage(bullet.damage);
                hit = true;
            }
            break;
        }
        if !hit {
            if let Some(world) = world.as_deref() {
                hit = world.statics.iter().any(|collider| {
                    if !collider.blocks_walk {
                        return false;
                    }
                    match collider.shape {
                        StaticShape::Circle {
                            pos: obstacle,
                            radius,
                        } => crate::collision::circle_vs_circle(
                            pos,
                            POLICE_BULLET_RADIUS,
                            obstacle,
                            radius,
                        )
                        .is_some(),
                        StaticShape::Rect {
                            pos: obstacle,
                            angle,
                            half,
                        } => crate::collision::circle_vs_obb(
                            pos,
                            POLICE_BULLET_RADIUS,
                            obstacle,
                            angle,
                            half,
                        )
                        .is_some(),
                    }
                });
            }
        }
        if hit || bullet.age >= bullet.lifetime {
            if hit {
                commands.spawn((
                    Sprite {
                        image: asset_server.load(crate::usable_items::IMPACT_EXPLOSION_FILE),
                        custom_size: Some(Vec2::splat(32.0)),
                        ..default()
                    },
                    Transform::from_xyz(pos.x, pos.y, 6.0),
                    crate::usable_items::ImpactExplosion::new(0.15),
                ));
                impacts.write(crate::lighting::ImpactFlash { pos });
            }
            commands.entity(entity).despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collision::{StaticCollider, StaticShape};

    #[test]
    fn wanted_level_is_clamped_to_ten() {
        let mut wanted = WantedLevel::default();
        wanted.set(12);
        assert_eq!(wanted.0, MAX_WANTED_LEVEL);
    }

    #[test]
    fn officers_choose_highest_wanted_then_nearest_player() {
        let targets = [
            TargetInfo {
                id: PlayerId(0),
                level: 3,
                pos: Vec2::new(10.0, 0.0),
            },
            TargetInfo {
                id: PlayerId(1),
                level: 8,
                pos: Vec2::new(1000.0, 0.0),
            },
            TargetInfo {
                id: PlayerId(2),
                level: 8,
                pos: Vec2::new(20.0, 0.0),
            },
        ];
        assert_eq!(choose_target(Vec2::ZERO, &targets).unwrap().id, PlayerId(2));
    }

    #[test]
    fn officers_do_not_target_unwanted_players() {
        assert!(choose_target(
            Vec2::ZERO,
            &[TargetInfo {
                id: PlayerId(0),
                level: 0,
                pos: Vec2::ZERO,
            }]
        )
        .is_none());
    }

    #[test]
    fn obstacle_steering_turns_around_blocking_props() {
        let world = CollisionWorld {
            statics: vec![StaticCollider {
                shape: StaticShape::Circle {
                    pos: Vec2::new(60.0, 0.0),
                    radius: 35.0,
                },
                blocks_vehicle: true,
                blocks_walk: true,
            }],
        };
        let direction = steer_around_obstacles(Vec2::ZERO, Vec2::new(500.0, 0.0), Some(&world));
        assert!(direction.x > 0.0);
        assert!(direction.y.abs() > 0.1);
    }

    #[test]
    fn police_art_assets_are_present() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game crate has a repository root");
        for asset in [POLICE_BODY_FILE, POLICE_GUN_FILE, POLICE_BULLET_FILE] {
            assert!(
                root.join("assets").join(asset).is_file(),
                "missing police asset: {asset}"
            );
        }
    }
}
