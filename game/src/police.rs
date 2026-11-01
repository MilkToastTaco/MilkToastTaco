//! Wanted levels and pursuing police officers.
//!
//! Press `O` to adjust a couch player's wanted level, surrender, and spawn officers.
//! Officers steer around world obstacles, aim their assigned weapon at a
//! target, and fire projectiles that use the existing health/knockdown flow.

use crate::avatar::AvatarMode;
use crate::collision::{resolve_circle, CollisionWorld, StaticShape, WALKER_RADIUS};
use crate::downed::Downed;
use crate::drive::DriveState;
use crate::players::{Player, PlayerId};
use crate::status::PlayerStatus;
use crate::usable_items::{PlayerHotbar, UsableDefs};
use crate::walk::WalkState;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};
use std::collections::{HashMap, HashSet};

pub const POLICE_BODY_FILE: &str = "2D/characters/cute_little_police_guy1.png";
pub const POLICE_ALT_BODY_FILE: &str = "2D/characters/cute_little_police_guy2.png";
pub const POLICE_GOGGLES_BODY_FILE: &str = "2D/characters/cute_little_police_guy2_with_goggles.png";
pub const POLICE_SHIELD_BODY_FILE: &str = "2D/characters/cute_little_police_guy_with_shield1.png";
pub const POLICE_SWAT_BODY_FILE: &str = "2D/characters/cute_little_police_SWAT_guy1.png";
pub const POLICE_GUN_FILE: &str = "2D/world/objects/misc/semi_automatic_pistol1.png";
pub const POLICE_RIFLE_FILE: &str = "2D/world/objects/misc/semi_automatic_rifle1.png";
pub const POLICE_BULLET_FILE: &str = "2D/world/objects/misc/bullet1.png";
pub const POLICE_TASER_FILE: &str = "2D/world/objects/misc/police_taser_non_lethal_1.png";
pub const POLICE_TASER_BULLET_FILE: &str = "2D/world/objects/misc/taser_coil_bullet1.png";
pub const POLICE_SHOTS_FIRED_BUBBLE_FILE: &str =
    "2D/dialouge_bubbles/police_dialouge_bubble_shots_fired_text1.png";
pub const MAX_WANTED_LEVEL: u8 = 10;
pub const MAX_POLICE_OFFICERS: usize = 32;
pub const POLICE_BODY_SIZE: Vec2 = Vec2::splat(64.0);
// Preserve each portrait source image's aspect ratio before rotating it.
const POLICE_PISTOL_SIZE: Vec2 = Vec2::new(34.0 * 31.0 / 90.0, 34.0);
const POLICE_RIFLE_SIZE: Vec2 = Vec2::new(34.0 * 30.0 / 167.0, 34.0);
const POLICE_TASER_SIZE: Vec2 = Vec2::new(34.0 * 22.0 / 81.0, 34.0);
pub const POLICE_BULLET_SIZE: Vec2 = Vec2::new(8.0, 4.0);
const POLICE_TASER_BULLET_SIZE: Vec2 = Vec2::new(8.0 * 24.0 / 21.0, 8.0);
pub const POLICE_RADIUS: f32 = 20.0;
pub const POLICE_MAX_HEALTH: f32 = crate::status::MAX_HEALTH * 3.0;
pub const SWAT_MAX_HEALTH: f32 = POLICE_MAX_HEALTH * 3.0;
const AUTO_SPAWN_INTERVAL: f32 = 2.0;
const POLICE_SPEED: f32 = 165.0;
const POLICE_ACCELERATION: f32 = 520.0;
const ENGAGE_RANGE: f32 = 300.0;
const FIRE_INTERVAL: f32 = 1.15;
const CAPTURE_RANGE: f32 = 48.0;
const CAPTURE_COOLDOWN: f32 = 3.0;
const CAPTURE_SUCCESS_CHANCE: f32 = 0.6;
const POLICE_SIGHT_RANGE: f32 = 1200.0;
const POLICE_DIALOGUE_RANGE: f32 = 1200.0;
const POLICE_DIALOGUE_SIZE: Vec2 = Vec2::new(132.0, 53.0);
const POLICE_DIALOGUE_OFFSET: f32 = 88.0;
const POLICE_DIALOGUE_FADE_SECONDS: f32 = 0.75;
const PATROL_TARGET_REACHED_DISTANCE: f32 = 32.0;
const BULLET_SPEED: f32 = 720.0;
const BULLET_DAMAGE: f32 = 8.0;
const TASER_DAMAGE: f32 = 2.0;
const BULLET_LIFETIME: f32 = 1.5;
const POLICE_BULLET_RADIUS: f32 = 4.0;
const WALK_GRID_CELL_SIZE: f32 = 256.0;
const MUZZLE_FORWARD: f32 = 34.0;
const MUZZLE_LEFT: f32 = 11.0;
const HEALTH_BAR_SIZE: Vec2 = Vec2::new(44.0, 5.0);
const HEALTH_BAR_OFFSET: f32 = 42.0;
// A wanted player holding still ON FOOT with no gun selected is "hands
// calm": officers stop shooting and walk up to capture instead (their
// velocity has to drop below a real walk, matching `walk.rs`'s standstill
// threshold).
const CAPTURE_STANDSTILL_SPEED: f32 = 20.0;

// True when the wanted player has put their weapon away and is holding
// still: officers hold fire and walk up to CAPTURE them instead (see
// [`police_officer_system`]). On-foot only — a player sitting in a car is
// never "unarmed" to the police. Pure — unit-tested.
pub(crate) fn player_is_surrendering(selected_item_is_gun: bool, on_foot: bool, vel: Vec2) -> bool {
    on_foot && !selected_item_is_gun && vel.length() < CAPTURE_STANDSTILL_SPEED
}

// Officers keep their weapons holstered unless a wanted player is being
// chased — a calm street shows no drawn guns. Pure — unit-tested.
fn gun_drawn_for_mode(mode: PoliceOfficerMode) -> bool {
    matches!(mode, PoliceOfficerMode::Chase)
}

// Gate for one more shot at a target this frame: a capture attempt takes
// precedence, a SURRENDERING target (weapon away, standing still) never
// gets shot, and the normal engage range + fire cooldown hold otherwise.
// Pure — unit-tested.
fn officer_wants_to_fire(
    target_surrendering: bool,
    attempted_capture: bool,
    distance: f32,
    fire_cooldown: f32,
) -> bool {
    !attempted_capture && !target_surrendering && distance <= ENGAGE_RANGE && fire_cooldown <= 0.0
}

// Officers keep their distance from on-foot players: each officer is
// pushed fully out of every player's combined body radius (players are
// input-driven and keep their own ground; officers move around anyway).
// Returns true when any officer moved. Pure — unit-tested.
fn separate_officers_from_players(positions: &mut [Vec2], players: &[Vec2]) -> bool {
    let mut moved = false;
    for pos in positions.iter_mut() {
        for &player_pos in players {
            if let Some(push) =
                crate::collision::circle_vs_circle(*pos, POLICE_RADIUS, player_pos, WALKER_RADIUS)
            {
                *pos += push;
                moved = true;
            }
        }
    }
    moved
}

#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WantedLevel(pub u8);

impl WantedLevel {
    pub fn set(&mut self, level: u8) {
        self.0 = level.min(MAX_WANTED_LEVEL);
    }
}

#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PoliceMenuOpen(pub bool);

#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct PoliceSettings {
    pub automatic_spawning: bool,
    pub show_radar: bool,
    pub radar_sweep_seconds: f32,
    pub radar_range: f32,
}

#[derive(Message, Debug, Clone, Copy)]
pub struct ShotsFired {
    pub player: PlayerId,
    pub pos: Vec2,
}

#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct DialogueSettings {
    pub fade_delay_seconds: f32,
}

impl Default for DialogueSettings {
    fn default() -> Self {
        Self {
            fade_delay_seconds: 3.0,
        }
    }
}

impl DialogueSettings {
    pub fn normalize(&mut self) {
        self.fade_delay_seconds = if self.fade_delay_seconds.is_finite() {
            self.fade_delay_seconds.clamp(0.5, 15.0)
        } else {
            Self::default().fade_delay_seconds
        };
    }
}

fn dialogue_alpha(age: f32, fade_delay: f32) -> f32 {
    let fade_progress = ((age - fade_delay) / POLICE_DIALOGUE_FADE_SECONDS).clamp(0.0, 1.0);
    1.0 - fade_progress
}

#[derive(Component, Debug)]
struct PoliceDialogueBubble {
    owner: Entity,
    age: f32,
    fade_delay: f32,
}

impl Default for PoliceSettings {
    fn default() -> Self {
        Self {
            automatic_spawning: false,
            show_radar: true,
            radar_sweep_seconds: 5.0,
            radar_range: 1200.0,
        }
    }
}

impl PoliceSettings {
    pub fn normalize(&mut self) {
        self.radar_sweep_seconds = if self.radar_sweep_seconds.is_finite() {
            self.radar_sweep_seconds.clamp(1.0, 20.0)
        } else {
            Self::default().radar_sweep_seconds
        };
        self.radar_range = if self.radar_range.is_finite() {
            self.radar_range.clamp(250.0, 5000.0)
        } else {
            Self::default().radar_range
        };
    }
}

#[derive(Resource, Debug, Default)]
struct NextOfficerId(u32);

#[derive(Resource, Debug, Default)]
struct AutoSpawnCooldown(f32);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PoliceOfficerType {
    #[default]
    Standard,
    Patrol,
    Goggles,
    Taser,
    Shield,
    Swat,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PoliceOfficerMode {
    #[default]
    PatrolCalm,
    PatrolAlert,
    PatrolHighAlert,
    Chase,
}

impl PoliceOfficerType {
    fn max_health(self) -> f32 {
        match self {
            Self::Standard | Self::Patrol | Self::Goggles | Self::Taser | Self::Shield => {
                POLICE_MAX_HEALTH
            }
            Self::Swat => SWAT_MAX_HEALTH,
        }
    }

    fn fire_interval(self) -> f32 {
        match self {
            Self::Standard | Self::Patrol | Self::Goggles | Self::Taser => FIRE_INTERVAL,
            Self::Shield => FIRE_INTERVAL * 2.0,
            Self::Swat => FIRE_INTERVAL * 0.55,
        }
    }

    pub(crate) fn incoming_damage_scale(self) -> f32 {
        match self {
            Self::Shield => 0.3,
            Self::Standard | Self::Patrol | Self::Goggles | Self::Taser | Self::Swat => 1.0,
        }
    }

    fn body_file(self) -> &'static str {
        match self {
            Self::Standard => POLICE_BODY_FILE,
            Self::Patrol => POLICE_ALT_BODY_FILE,
            Self::Goggles => POLICE_GOGGLES_BODY_FILE,
            Self::Taser => POLICE_BODY_FILE,
            Self::Shield => POLICE_SHIELD_BODY_FILE,
            Self::Swat => POLICE_SWAT_BODY_FILE,
        }
    }

    fn gun_file(self) -> &'static str {
        match self {
            Self::Swat => POLICE_RIFLE_FILE,
            Self::Taser => POLICE_TASER_FILE,
            Self::Standard | Self::Patrol | Self::Goggles | Self::Shield => POLICE_GUN_FILE,
        }
    }

    fn gun_size(self) -> Vec2 {
        match self {
            Self::Swat => POLICE_RIFLE_SIZE,
            Self::Taser => POLICE_TASER_SIZE,
            Self::Standard | Self::Patrol | Self::Goggles | Self::Shield => POLICE_PISTOL_SIZE,
        }
    }

    fn bullet_file(self) -> &'static str {
        if self == Self::Taser {
            POLICE_TASER_BULLET_FILE
        } else {
            POLICE_BULLET_FILE
        }
    }

    fn bullet_size(self) -> Vec2 {
        if self == Self::Taser {
            POLICE_TASER_BULLET_SIZE
        } else {
            POLICE_BULLET_SIZE
        }
    }

    fn bullet_damage(self) -> f32 {
        if self == Self::Taser {
            TASER_DAMAGE
        } else {
            BULLET_DAMAGE
        }
    }

    fn is_taser(self) -> bool {
        self == Self::Taser
    }
}

#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct PoliceOfficer {
    pub id: u32,
    pub pos: Vec2,
    pub vel: Vec2,
    pub heading: f32,
    pub aim: f32,
    pub target: Option<PlayerId>,
    pub officer_type: PoliceOfficerType,
    pub mode: PoliceOfficerMode,
    pub health: f32,
    fire_cooldown: f32,
    capture_cooldown: f32,
    action_attempts: u32,
    patrol_target: Vec2,
    patrol_cooldown: f32,
}

#[derive(Component, Debug, Default)]
pub struct PoliceRoeStatus;

impl PoliceOfficer {
    pub fn take_damage(&mut self, amount: f32) {
        if amount.is_finite() && amount > 0.0 {
            self.health = (self.health - amount).max(0.0);
        }
    }
}

#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PoliceOfficerGun {
    pub owner: Entity,
}

#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PoliceOfficerHealthBar {
    pub owner: Entity,
    pub fill: bool,
}

#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct PoliceBullet {
    pub target: PlayerId,
    pub vel: Vec2,
    pub age: f32,
    pub lifetime: f32,
    pub damage: f32,
    pub taser: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct TargetInfo {
    id: PlayerId,
    level: u8,
    pos: Vec2,
    roe_authorized: bool,
    /// Weapon away + standing still: officers hold fire and capture instead.
    surrendering: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PolicePlugin;

impl Plugin for PolicePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PoliceMenuOpen>()
            .init_resource::<PoliceSettings>()
            .init_resource::<DialogueSettings>()
            .init_resource::<NextOfficerId>()
            .init_resource::<AutoSpawnCooldown>()
            .add_message::<ShotsFired>()
            .add_systems(
                Update,
                (
                    ensure_wanted_levels,
                    toggle_police_menu,
                    police_dialogue_system,
                    police_officer_system,
                    clear_roe_status_when_unwanted,
                    police_collision_system,
                    police_visual_system,
                    automatic_police_spawn_system,
                    police_bullet_system,
                )
                    .chain(),
            )
            .add_systems(EguiPrimaryContextPass, police_menu_system);
    }
}

fn police_dialogue_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
    settings: Res<DialogueSettings>,
    mut shots_fired: MessageReader<ShotsFired>,
    mut players: Query<(Entity, &Player, &mut WantedLevel, Option<&PoliceRoeStatus>)>,
    officers: Query<(Entity, &PoliceOfficer)>,
    mut bubbles: Query<(
        Entity,
        &mut PoliceDialogueBubble,
        &mut Sprite,
        &mut Transform,
    )>,
) {
    let dt = time.delta_secs().max(0.0);
    let mut escalated_players = HashSet::new();
    for (entity, mut bubble, mut sprite, mut transform) in &mut bubbles {
        bubble.age += dt;
        if bubble.age >= bubble.fade_delay + POLICE_DIALOGUE_FADE_SECONDS {
            commands.entity(entity).despawn();
            continue;
        }
        let Some((_, officer)) = officers.get(bubble.owner).ok() else {
            commands.entity(entity).despawn();
            continue;
        };
        sprite.color = Color::srgba(1.0, 1.0, 1.0, dialogue_alpha(bubble.age, bubble.fade_delay));
        transform.translation.x = officer.pos.x;
        transform.translation.y = officer.pos.y + POLICE_DIALOGUE_OFFSET;
    }

    for shot in shots_fired.read() {
        if escalated_players.insert(shot.player) {
            if let Some((entity, _, mut wanted, roe_status)) = players
                .iter_mut()
                .find(|(_, player, _, _)| player.id == shot.player)
            {
                if let Some(new_level) = wanted_level_after_shots(wanted.0, roe_status.is_some()) {
                    wanted.set(new_level);
                    commands.entity(entity).insert(PoliceRoeStatus);
                }
            }
        }
        let mut nearby: Vec<_> = officers
            .iter()
            .filter_map(|(entity, officer)| {
                let distance_squared = officer.pos.distance_squared(shot.pos);
                (distance_squared <= POLICE_DIALOGUE_RANGE.powi(2))
                    .then_some((entity, distance_squared))
            })
            .collect();
        nearby.sort_by(|a, b| a.1.total_cmp(&b.1));
        let bubbles_to_show = 1 + shot.player.0 as usize % 2;
        for (officer, _) in nearby.into_iter().take(bubbles_to_show) {
            if let Some((_, mut bubble, _, _)) = bubbles
                .iter_mut()
                .find(|(_, bubble, _, _)| bubble.owner == officer)
            {
                bubble.age = 0.0;
                bubble.fade_delay = settings.fade_delay_seconds;
            } else if let Ok((_, officer_data)) = officers.get(officer) {
                commands.spawn((
                    Sprite {
                        image: asset_server.load(POLICE_SHOTS_FIRED_BUBBLE_FILE),
                        custom_size: Some(POLICE_DIALOGUE_SIZE),
                        ..default()
                    },
                    Transform::from_xyz(
                        officer_data.pos.x,
                        officer_data.pos.y + POLICE_DIALOGUE_OFFSET,
                        5.2,
                    ),
                    PoliceDialogueBubble {
                        owner: officer,
                        age: 0.0,
                        fade_delay: settings.fade_delay_seconds,
                    },
                ));
            }
        }
    }
}

fn wanted_level_after_shots(current: u8, already_authorized: bool) -> Option<u8> {
    (!already_authorized).then(|| current.saturating_add(5).min(MAX_WANTED_LEVEL))
}

fn clear_roe_status_when_unwanted(
    mut commands: Commands,
    players: Query<(Entity, &WantedLevel), With<PoliceRoeStatus>>,
) {
    for (entity, wanted) in &players {
        if wanted.0 == 0 {
            commands.entity(entity).remove::<PoliceRoeStatus>();
        }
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
        || !keys.just_pressed(KeyCode::KeyO)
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
    bullets: Query<(Entity, &PoliceBullet)>,
    guns: Query<(Entity, &PoliceOfficerGun)>,
    bars: Query<(Entity, &PoliceOfficerHealthBar)>,
    mut contexts: EguiContexts,
) -> Result {
    if !open.0 || editor.as_ref().is_some_and(|mode| mode.active) {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let officer_count = officers.iter().count();
    let mut spawn_for = None;
    let mut surrender_player = None;
    let mut remove_all = false;
    let mut close = false;
    egui::Window::new("Police — O")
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
                    if level > 0 && ui.small_button("Surrender").clicked() {
                        surrender_player = Some(id);
                    }
                    ui.menu_button("Spawn", |ui| {
                        for (officer_type, label) in [
                            (PoliceOfficerType::Standard, "Standard officer"),
                            (PoliceOfficerType::Patrol, "Patrol officer"),
                            (PoliceOfficerType::Goggles, "Goggle officer"),
                            (PoliceOfficerType::Taser, "Taser officer"),
                            (PoliceOfficerType::Shield, "Shield officer"),
                            (PoliceOfficerType::Swat, "SWAT officer"),
                        ] {
                            if ui
                                .add_enabled(
                                    officer_count < MAX_POLICE_OFFICERS,
                                    egui::Button::new(label),
                                )
                                .clicked()
                            {
                                spawn_for = Some((id, officer_type));
                                ui.close();
                            }
                        }
                    });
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

    if let Some(id) = surrender_player {
        if let Some((_, mut level)) = wanted.iter_mut().find(|(player, _)| player.id == id) {
            level.set(0);
        }
        for (entity, bullet) in &bullets {
            if bullet.target == id {
                commands.entity(entity).despawn();
            }
        }
    }
    if let Some((id, officer_type)) = spawn_for {
        if officer_count < MAX_POLICE_OFFICERS {
            if let Some((_, mode, car, walker)) =
                positions.iter().find(|(player, ..)| player.id == id)
            {
                let target = if mode.on_foot() { walker.pos } else { car.pos };
                let angle = (next_id.0 as f32 * 2.399_963_1).rem_euclid(std::f32::consts::TAU);
                let pos = target + Vec2::from_angle(angle) * 600.0;
                spawn_officer(
                    &mut commands,
                    &asset_server,
                    &mut next_id,
                    pos,
                    target,
                    officer_type,
                );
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
        for (entity, _) in &bars {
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
    officer_type: PoliceOfficerType,
) {
    let id = next_id.0;
    next_id.0 = next_id.0.wrapping_add(1);
    let aim = (target - pos).to_angle();
    let officer = commands
        .spawn((
            Sprite {
                image: asset_server.load(officer_type.body_file()),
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
                officer_type,
                mode: PoliceOfficerMode::PatrolCalm,
                health: officer_type.max_health(),
                fire_cooldown: 0.25,
                capture_cooldown: 0.0,
                action_attempts: 0,
                patrol_target: pos,
                patrol_cooldown: 0.0,
            },
        ))
        .id();
    commands.spawn((
        Sprite {
            image: asset_server.load(officer_type.gun_file()),
            custom_size: Some(officer_type.gun_size()),
            ..default()
        },
        Transform::from_xyz(pos.x, pos.y, 4.0)
            .with_rotation(Quat::from_rotation_z(aim + std::f32::consts::FRAC_PI_2)),
        PoliceOfficerGun { owner: officer },
    ));
    commands.spawn((
        Sprite {
            color: Color::srgb_u8(55, 20, 20),
            custom_size: Some(HEALTH_BAR_SIZE),
            ..default()
        },
        Transform::from_xyz(pos.x, pos.y + HEALTH_BAR_OFFSET, 4.5),
        PoliceOfficerHealthBar {
            owner: officer,
            fill: false,
        },
    ));
    commands.spawn((
        Sprite {
            color: Color::srgb_u8(80, 210, 90),
            custom_size: Some(HEALTH_BAR_SIZE),
            ..default()
        },
        Transform::from_xyz(pos.x, pos.y + HEALTH_BAR_OFFSET, 4.6),
        PoliceOfficerHealthBar {
            owner: officer,
            fill: true,
        },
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

fn weapon_fire_chance(wanted_level: u8) -> f32 {
    match wanted_level {
        0..=2 => 0.0,
        3..=5 => 0.2,
        6..=8 => 0.5,
        _ => 1.0,
    }
}

fn officer_fire_chance(
    officer_type: PoliceOfficerType,
    wanted_level: u8,
    roe_authorized: bool,
) -> f32 {
    if wanted_level == 0 {
        0.0
    } else if officer_type.is_taser() {
        0.5
    } else if wanted_level <= 2 && !roe_authorized {
        0.0
    } else if roe_authorized {
        1.0
    } else {
        weapon_fire_chance(wanted_level)
    }
}

fn behavior_roll(officer_id: u32, player: PlayerId, attempt: u32) -> f32 {
    let mut value = officer_id.wrapping_mul(0x9E37_79B9)
        ^ (player.0 as u32).rotate_left(13)
        ^ attempt.wrapping_mul(0x85EB_CA6B);
    value ^= value >> 16;
    value = value.wrapping_mul(0x7FEB_352D);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846C_A68B);
    value ^= value >> 16;
    (value >> 8) as f32 / 16_777_216.0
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

fn collider_radius(collider: &crate::collision::StaticCollider) -> f32 {
    match collider.shape {
        StaticShape::Circle { radius, .. } => radius,
        StaticShape::Rect { half, .. } => half.length(),
    }
}

#[derive(Default)]
struct WalkStaticIndex {
    cells: HashMap<(i32, i32), Vec<usize>>,
}

impl WalkStaticIndex {
    fn new(statics: &[crate::collision::StaticCollider]) -> Self {
        let mut index = Self::default();
        for (static_index, collider) in statics.iter().enumerate() {
            let center = match collider.shape {
                StaticShape::Circle { pos, .. } | StaticShape::Rect { pos, .. } => pos,
            };
            let radius = collider_radius(collider);
            let min = Self::cell(Vec2::splat(-radius) + center);
            let max = Self::cell(Vec2::splat(radius) + center);
            for x in min.0..=max.0 {
                for y in min.1..=max.1 {
                    index.cells.entry((x, y)).or_default().push(static_index);
                }
            }
        }
        index
    }

    fn nearby(
        &self,
        pos: Vec2,
        statics: &[crate::collision::StaticCollider],
    ) -> Vec<crate::collision::StaticCollider> {
        let search_radius = POLICE_RADIUS * 5.0;
        self.candidates_in_bounds(
            pos - Vec2::splat(search_radius),
            pos + Vec2::splat(search_radius),
        )
        .into_iter()
        .filter_map(|index| {
            let collider = statics[index];
            let center = match collider.shape {
                StaticShape::Circle { pos, .. } | StaticShape::Rect { pos, .. } => pos,
            };
            (center.distance_squared(pos) <= (search_radius + collider_radius(&collider)).powi(2))
                .then_some(collider)
        })
        .collect()
    }

    fn line_of_sight(
        &self,
        start: Vec2,
        end: Vec2,
        statics: &[crate::collision::StaticCollider],
    ) -> bool {
        self.candidates_in_bounds(start.min(end), start.max(end))
            .into_iter()
            .all(|index| !segment_intersects_static(start, end, &statics[index]))
    }

    fn candidates_in_bounds(&self, min_pos: Vec2, max_pos: Vec2) -> Vec<usize> {
        let min = Self::cell(min_pos);
        let max = Self::cell(max_pos);
        let mut seen = HashSet::new();
        for x in min.0..=max.0 {
            for y in min.1..=max.1 {
                if let Some(indices) = self.cells.get(&(x, y)) {
                    seen.extend(indices.iter().copied());
                }
            }
        }
        let mut candidates: Vec<_> = seen.into_iter().collect();
        candidates.sort_unstable();
        candidates
    }

    fn cell(pos: Vec2) -> (i32, i32) {
        (
            (pos.x / WALK_GRID_CELL_SIZE).floor() as i32,
            (pos.y / WALK_GRID_CELL_SIZE).floor() as i32,
        )
    }
}

fn segment_intersects_static(
    start: Vec2,
    end: Vec2,
    collider: &crate::collision::StaticCollider,
) -> bool {
    match collider.shape {
        StaticShape::Circle { pos, radius } => {
            let segment = end - start;
            let length_squared = segment.length_squared();
            let closest = if length_squared <= f32::EPSILON {
                start
            } else {
                start + segment * ((pos - start).dot(segment) / length_squared).clamp(0.0, 1.0)
            };
            closest.distance_squared(pos) <= radius * radius
        }
        StaticShape::Rect { pos, angle, half } => {
            let local_start = rotate_vec(start - pos, -angle);
            let local_end = rotate_vec(end - pos, -angle);
            segment_intersects_aabb(local_start, local_end, half)
        }
    }
}

fn segment_intersects_aabb(start: Vec2, end: Vec2, half: Vec2) -> bool {
    let segment = end - start;
    let mut enter = 0.0_f32;
    let mut exit = 1.0_f32;
    for (origin, direction, extent) in [(start.x, segment.x, half.x), (start.y, segment.y, half.y)]
    {
        if direction.abs() <= f32::EPSILON {
            if origin.abs() > extent {
                return false;
            }
            continue;
        }
        let first = (-extent - origin) / direction;
        let second = (extent - origin) / direction;
        enter = enter.max(first.min(second));
        exit = exit.min(first.max(second));
        if enter > exit {
            return false;
        }
    }
    true
}

fn patrol_mode(highest_wanted_level: u8) -> PoliceOfficerMode {
    match highest_wanted_level {
        0 => PoliceOfficerMode::PatrolCalm,
        1..=3 => PoliceOfficerMode::PatrolAlert,
        _ => PoliceOfficerMode::PatrolHighAlert,
    }
}

fn patrol_officer(
    officer: &mut PoliceOfficer,
    dt: f32,
    index: &WalkStaticIndex,
    statics: &[crate::collision::StaticCollider],
) {
    officer.patrol_cooldown = (officer.patrol_cooldown - dt).max(0.0);
    if officer.patrol_cooldown <= 0.0
        || officer.pos.distance_squared(officer.patrol_target)
            <= PATROL_TARGET_REACHED_DISTANCE.powi(2)
    {
        let first_roll = behavior_roll(officer.id, PlayerId(0), officer.action_attempts);
        let distance_roll = behavior_roll(
            officer.id,
            PlayerId(0),
            officer.action_attempts.wrapping_add(1),
        );
        let duration_roll = behavior_roll(
            officer.id,
            PlayerId(0),
            officer.action_attempts.wrapping_add(2),
        );
        officer.action_attempts = officer.action_attempts.wrapping_add(3);
        officer.patrol_target = officer.pos
            + Vec2::from_angle(first_roll * std::f32::consts::TAU)
                * (120.0 + distance_roll * 180.0);
        officer.patrol_cooldown = 3.0 + duration_roll * 4.0;
    }

    let speed = match officer.mode {
        PoliceOfficerMode::PatrolCalm => POLICE_SPEED * 0.35,
        PoliceOfficerMode::PatrolAlert => POLICE_SPEED * 0.55,
        PoliceOfficerMode::PatrolHighAlert => POLICE_SPEED * 0.75,
        PoliceOfficerMode::Chase => POLICE_SPEED,
    };
    let direction = steer_around_obstacles(officer.pos, officer.patrol_target, index, statics);
    let desired = direction * speed;
    let blend = 1.0 - (-POLICE_ACCELERATION / POLICE_SPEED * dt).exp();
    officer.vel = officer.vel.lerp(desired, blend);
    officer.pos += officer.vel * dt;
    let nearby = index.nearby(officer.pos, statics);
    officer.pos = resolve_circle(officer.pos, POLICE_RADIUS, &nearby);
    if officer.vel.length_squared() > 4.0 {
        officer.heading = turn_toward(officer.heading, officer.vel.to_angle(), 7.0 * dt);
    }
}

fn steer_around_obstacles(
    pos: Vec2,
    target: Vec2,
    index: &WalkStaticIndex,
    statics: &[crate::collision::StaticCollider],
) -> Vec2 {
    let delta = target - pos;
    let Some(goal) = delta.try_normalize() else {
        return Vec2::ZERO;
    };
    let nearby = index.nearby(pos, statics);
    if nearby.is_empty() {
        return goal;
    }
    let mut best = goal;
    let mut best_score = f32::NEG_INFINITY;
    for step in -6..=6 {
        let direction = rotate_vec(goal, step as f32 * 0.22);
        let predicted = pos + direction * (POLICE_RADIUS * 3.0);
        let resolved = resolve_circle(predicted, POLICE_RADIUS, &nearby);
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

fn resolve_officer_collisions(
    positions: &mut [Vec2],
    radius: f32,
    statics: &[Vec<crate::collision::StaticCollider>],
) {
    let directions: Vec<_> = (0..16)
        .map(|step| Vec2::from_angle(step as f32 * std::f32::consts::TAU / 16.0))
        .collect();
    for _ in 0..8 {
        let mut moved = false;
        for (index, pos) in positions.iter_mut().enumerate() {
            let fixed = resolve_circle(*pos, radius, &statics[index]);
            moved |= fixed != *pos;
            *pos = fixed;
        }
        for first in 0..positions.len() {
            for second in (first + 1)..positions.len() {
                if let Some(push) = crate::collision::circle_vs_circle(
                    positions[first],
                    radius,
                    positions[second],
                    radius,
                ) {
                    let original_first = positions[first];
                    let original_second = positions[second];
                    let mut best_first =
                        resolve_circle(original_first + push * 0.5, radius, &statics[first]);
                    let mut best_second =
                        resolve_circle(original_second - push * 0.5, radius, &statics[second]);
                    let mut best_distance = best_first.distance(best_second);
                    if best_distance < radius * 2.0 - 0.01 {
                        let separation = push.length();
                        for direction in &directions {
                            let candidate_first = resolve_circle(
                                original_first + *direction * (separation * 0.5),
                                radius,
                                &statics[first],
                            );
                            let candidate_second = resolve_circle(
                                original_second - *direction * (separation * 0.5),
                                radius,
                                &statics[second],
                            );
                            let distance = candidate_first.distance(candidate_second);
                            if distance > best_distance {
                                best_first = candidate_first;
                                best_second = candidate_second;
                                best_distance = distance;
                            }
                        }
                    }
                    moved |= best_first != original_first || best_second != original_second;
                    positions[first] = best_first;
                    positions[second] = best_second;
                }
            }
        }
        if !moved {
            break;
        }
    }
    for (index, pos) in positions.iter_mut().enumerate() {
        *pos = resolve_circle(*pos, radius, &statics[index]);
    }
}

#[allow(clippy::too_many_arguments)]
fn police_officer_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    world: Option<Res<CollisionWorld>>,
    mut players: Query<(
        &Player,
        &AvatarMode,
        &DriveState,
        &WalkState,
        &mut WantedLevel,
        &PlayerStatus,
        Option<&Downed>,
        Option<&PoliceRoeStatus>,
        Option<&PlayerHotbar>,
    )>,
    bullets: Query<(Entity, &PoliceBullet)>,
    defs: Option<Res<UsableDefs>>,
    mut officers: Query<(Entity, &mut PoliceOfficer, &mut Transform), Without<PoliceOfficerGun>>,
) {
    if editor.as_ref().is_some_and(|mode| mode.active) {
        return;
    }
    let dt = time.delta_secs().clamp(0.0, 0.1);
    if dt <= 0.0 {
        return;
    }
    let statics = world
        .as_deref()
        .map(CollisionWorld::walk_statics)
        .unwrap_or_default();
    let walk_index = WalkStaticIndex::new(&statics);
    // A player counts as armed unless we can prove otherwise: a missing
    // hotbar or missing item definitions means we never guess surrender.
    let selected_item_is_gun = |bar: Option<&PlayerHotbar>, defs: Option<&UsableDefs>| {
        let (bar, defs) = match (bar, defs) {
            (Some(bar), Some(defs)) => (bar, defs),
            _ => return true,
        };
        match bar.hotbar.selected_item() {
            None => false,
            Some(id) => match defs.0.get(id) {
                Some(def) => def.kind == crate::item_system::item_defs::UsableKind::Gun,
                None => true,
            },
        }
    };
    let mut candidates: Vec<TargetInfo> = players
        .iter()
        .filter(|(_, _, _, _, wanted, status, downed, _, _)| {
            wanted.0 > 0 && !status.is_down() && downed.is_none()
        })
        .map(
            |(player, mode, car, walker, wanted, _, _, roe_status, hotbar)| TargetInfo {
                id: player.id,
                level: wanted.0.min(MAX_WANTED_LEVEL),
                pos: if mode.on_foot() { walker.pos } else { car.pos },
                roe_authorized: roe_status.is_some(),
                surrendering: player_is_surrendering(
                    selected_item_is_gun(hotbar, defs.as_deref()),
                    mode.on_foot(),
                    walker.vel,
                ),
            },
        )
        .collect();
    let highest_wanted_level = candidates
        .iter()
        .map(|candidate| candidate.level)
        .max()
        .unwrap_or(0);
    let mut captured = Vec::new();
    for (_, mut officer, mut transform) in &mut officers {
        officer.fire_cooldown = (officer.fire_cooldown - dt).max(0.0);
        officer.capture_cooldown = (officer.capture_cooldown - dt).max(0.0);
        let previous_mode = officer.mode;
        let visible_targets: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|candidate| {
                officer.pos.distance_squared(candidate.pos) <= POLICE_SIGHT_RANGE.powi(2)
                    && walk_index.line_of_sight(officer.pos, candidate.pos, &statics)
            })
            .collect();
        let target = choose_target(officer.pos, &visible_targets);
        officer.mode = if target.is_some() {
            PoliceOfficerMode::Chase
        } else {
            patrol_mode(highest_wanted_level)
        };
        officer.target = target.map(|target| target.id);
        if let Some(target) = target {
            let offset = target.pos - officer.pos;
            let distance = offset.length();
            officer.aim = offset.to_angle();
            let mut attempted_capture = false;
            if distance <= CAPTURE_RANGE && officer.capture_cooldown <= 0.0 {
                officer.capture_cooldown = CAPTURE_COOLDOWN;
                let roll = behavior_roll(officer.id, target.id, officer.action_attempts);
                officer.action_attempts = officer.action_attempts.wrapping_add(1);
                attempted_capture = true;
                if roll < CAPTURE_SUCCESS_CHANCE {
                    captured.push(target.id);
                    if let Some(candidate) = candidates
                        .iter_mut()
                        .find(|candidate| candidate.id == target.id)
                    {
                        candidate.level = 0;
                    }
                    officer.target = None;
                    for (entity, bullet) in &bullets {
                        if bullet.target == target.id {
                            commands.entity(entity).despawn();
                        }
                    }
                }
            }
            if distance > CAPTURE_RANGE {
                let direction =
                    steer_around_obstacles(officer.pos, target.pos, &walk_index, &statics);
                let desired = direction * POLICE_SPEED;
                let blend = 1.0 - (-POLICE_ACCELERATION / POLICE_SPEED * dt).exp();
                officer.vel = officer.vel.lerp(desired, blend);
                let velocity = officer.vel;
                officer.pos += velocity * dt;
                let nearby = walk_index.nearby(officer.pos, &statics);
                officer.pos = resolve_circle(officer.pos, POLICE_RADIUS, &nearby);
                if officer.vel.length_squared() > 4.0 {
                    let movement = officer.vel.to_angle();
                    officer.heading = turn_toward(officer.heading, movement, 7.0 * dt);
                }
            } else {
                officer.vel = officer.vel.lerp(Vec2::ZERO, 1.0 - (-8.0 * dt).exp());
            }
            if officer_wants_to_fire(
                target.surrendering,
                attempted_capture,
                distance,
                officer.fire_cooldown,
            ) {
                let chance =
                    officer_fire_chance(officer.officer_type, target.level, target.roe_authorized);
                let roll = behavior_roll(officer.id, target.id, officer.action_attempts);
                officer.fire_cooldown = officer.officer_type.fire_interval();
                officer.action_attempts = officer.action_attempts.wrapping_add(1);
                if roll < chance {
                    spawn_police_bullet(
                        &mut commands,
                        &asset_server,
                        officer.pos,
                        officer.aim,
                        target.id,
                        officer.officer_type,
                    );
                }
            }
        } else {
            officer.target = None;
            if previous_mode == PoliceOfficerMode::Chase {
                officer.patrol_cooldown = 0.0;
            }
            patrol_officer(&mut officer, dt, &walk_index, &statics);
        }
        transform.translation.x = officer.pos.x;
        transform.translation.y = officer.pos.y;
        transform.rotation =
            Quat::from_rotation_z(officer.heading + crate::walk::WALKER_BASE_ROTATION);
    }
    if !captured.is_empty() {
        for (player, _, _, _, mut wanted, _, _, _, _) in &mut players {
            if captured.contains(&player.id) {
                wanted.set(0);
            }
        }
    }
}

fn police_collision_system(
    world: Option<Res<CollisionWorld>>,
    mut officers: Query<(Entity, &mut PoliceOfficer, &mut Transform), Without<PoliceOfficerGun>>,
    players: Query<(&Player, &AvatarMode, &WalkState)>,
) {
    let mut snapshots: Vec<(Entity, Vec2)> = officers
        .iter()
        .map(|(entity, officer, _)| (entity, officer.pos))
        .collect();
    if snapshots.is_empty() {
        return;
    }
    let statics = world
        .as_deref()
        .map(CollisionWorld::walk_statics)
        .unwrap_or_default();
    let walk_index = WalkStaticIndex::new(&statics);
    let local_statics: Vec<_> = snapshots
        .iter()
        .map(|(_, pos)| walk_index.nearby(*pos, &statics))
        .collect();
    let walker_positions: Vec<Vec2> = players
        .iter()
        .filter(|(_, mode, _)| mode.on_foot())
        .map(|(_, _, walker)| walker.pos)
        .collect();
    let mut positions: Vec<Vec2> = snapshots.iter().map(|(_, pos)| *pos).collect();
    resolve_officer_collisions(&mut positions, POLICE_RADIUS, &local_statics);
    separate_officers_from_players(&mut positions, &walker_positions);
    // Pushed officers stay clear of statics too.
    for (index, pos) in positions.iter_mut().enumerate() {
        *pos = resolve_circle(*pos, POLICE_RADIUS, &local_statics[index]);
    }
    for ((entity, _), pos) in snapshots.iter_mut().zip(&positions) {
        let (_, mut officer, mut transform) = officers
            .get_mut(*entity)
            .expect("officer query entity remains present during collision resolution");
        officer.pos = *pos;
        transform.translation.x = pos.x;
        transform.translation.y = pos.y;
    }
}

fn police_visual_system(
    officers: Query<(Entity, &PoliceOfficer), Without<PoliceOfficerGun>>,
    mut guns: Query<
        (&PoliceOfficerGun, &mut Transform, &mut Visibility),
        (Without<PoliceOfficer>, Without<PoliceOfficerHealthBar>),
    >,
    mut bars: Query<
        (&PoliceOfficerHealthBar, &mut Transform),
        (Without<PoliceOfficer>, Without<PoliceOfficerGun>),
    >,
) {
    let poses: Vec<_> = officers
        .iter()
        .map(|(entity, officer)| {
            (
                entity,
                officer.pos,
                officer.aim,
                officer.health,
                officer.officer_type.max_health(),
                officer.mode,
            )
        })
        .collect();
    for (gun, mut transform, mut visibility) in &mut guns {
        if let Some((_, pos, aim, _, _, mode)) =
            poses.iter().find(|(entity, ..)| *entity == gun.owner)
        {
            if gun_drawn_for_mode(*mode) {
                let left = Vec2::new(-aim.sin(), aim.cos()) * MUZZLE_LEFT;
                let hold = *pos + Vec2::from_angle(*aim) * (MUZZLE_FORWARD * 0.5) + left;
                transform.translation.x = hold.x;
                transform.translation.y = hold.y;
                transform.rotation = Quat::from_rotation_z(*aim + std::f32::consts::FRAC_PI_2);
            }
            visibility.set_if_neq(if gun_drawn_for_mode(*mode) {
                Visibility::Visible
            } else {
                Visibility::Hidden
            });
        } else {
            visibility.set_if_neq(Visibility::Hidden);
        }
    }
    for (bar, mut transform) in &mut bars {
        if let Some((_, pos, _, health, max_health, _)) =
            poses.iter().find(|(entity, ..)| *entity == bar.owner)
        {
            let fraction = (health / max_health).clamp(0.0, 1.0);
            transform.translation.x = pos.x;
            transform.translation.y = pos.y + HEALTH_BAR_OFFSET;
            if bar.fill {
                transform.scale.x = fraction;
                transform.translation.x -= HEALTH_BAR_SIZE.x * (1.0 - fraction) * 0.5;
            }
        }
    }
}

fn spawn_police_bullet(
    commands: &mut Commands,
    asset_server: &AssetServer,
    pos: Vec2,
    aim: f32,
    target: PlayerId,
    officer_type: PoliceOfficerType,
) {
    let left = Vec2::new(-aim.sin(), aim.cos()) * MUZZLE_LEFT;
    let origin = pos + Vec2::from_angle(aim) * MUZZLE_FORWARD + left;
    let velocity = Vec2::from_angle(aim) * BULLET_SPEED;
    commands.spawn((
        Sprite {
            image: asset_server.load(officer_type.bullet_file()),
            custom_size: Some(officer_type.bullet_size()),
            ..default()
        },
        Transform::from_xyz(origin.x, origin.y, 5.0).with_rotation(Quat::from_rotation_z(aim)),
        PoliceBullet {
            target,
            vel: velocity,
            age: 0.0,
            lifetime: BULLET_LIFETIME,
            damage: officer_type.bullet_damage(),
            taser: officer_type.is_taser(),
        },
    ));
}

fn dispatch_composition(wanted_level: u8) -> [usize; 4] {
    match wanted_level {
        0 => [0, 0, 0, 0],
        1..=2 => [2, 0, 0, 0],
        3..=4 => [0, 3, 1, 0],
        5..=6 => [0, 3, 2, 0],
        7..=8 => [0, 3, 2, 2],
        _ => [0, 3, 2, 4],
    }
}

fn automatic_police_spawn_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
    settings: Res<PoliceSettings>,
    mut cooldown: ResMut<AutoSpawnCooldown>,
    mut next_id: ResMut<NextOfficerId>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    players: Query<(&AvatarMode, &DriveState, &WalkState, &WantedLevel)>,
    officers: Query<&PoliceOfficer>,
) {
    if !settings.automatic_spawning || editor.as_ref().is_some_and(|mode| mode.active) {
        return;
    }
    let Some((mode, car, walker, wanted)) = players.iter().max_by_key(|(_, _, _, level)| level.0)
    else {
        return;
    };
    let level = wanted.0.min(MAX_WANTED_LEVEL);
    let desired = dispatch_composition(level);
    if desired == [0, 0, 0, 0] {
        cooldown.0 = 0.0;
        return;
    }
    let mut counts = [0usize; 4];
    for officer in &officers {
        counts[match officer.officer_type {
            PoliceOfficerType::Taser => 0,
            PoliceOfficerType::Standard
            | PoliceOfficerType::Patrol
            | PoliceOfficerType::Goggles => 1,
            PoliceOfficerType::Shield => 2,
            PoliceOfficerType::Swat => 3,
        }] += 1;
    }
    if counts
        .iter()
        .zip(desired)
        .all(|(current, target)| current >= &target)
        || officers.iter().count() >= MAX_POLICE_OFFICERS
    {
        cooldown.0 = 0.0;
        return;
    }
    cooldown.0 = (cooldown.0 - time.delta_secs().max(0.0)).max(0.0);
    if cooldown.0 > 0.0 {
        return;
    }
    let next_type = [
        PoliceOfficerType::Taser,
        PoliceOfficerType::Standard,
        PoliceOfficerType::Shield,
        PoliceOfficerType::Swat,
    ]
    .into_iter()
    .enumerate()
    .find(|(index, _)| counts[*index] < desired[*index])
    .map(|(_, officer_type)| officer_type);
    if let Some(officer_type) = next_type {
        let target = if mode.on_foot() { walker.pos } else { car.pos };
        let angle = (next_id.0 as f32 * 2.399_963_1).rem_euclid(std::f32::consts::TAU);
        let pos = target + Vec2::from_angle(angle) * 600.0;
        spawn_officer(
            &mut commands,
            &asset_server,
            &mut next_id,
            pos,
            target,
            officer_type,
        );
        cooldown.0 = AUTO_SPAWN_INTERVAL;
    }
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
        Entity,
        &Player,
        &AvatarMode,
        &DriveState,
        &WalkState,
        &mut PlayerStatus,
        Option<&mut crate::walk::TaserSlow>,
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
        for (player_entity, player, mode, car, walker, mut status, slow) in &mut players {
            if player.id != bullet.target {
                continue;
            }
            let target = if mode.on_foot() { walker.pos } else { car.pos };
            if pos.distance(target) <= WALKER_RADIUS + POLICE_BULLET_RADIUS {
                status.damage(bullet.damage);
                if bullet.taser && mode.on_foot() {
                    if let Some(mut slow) = slow {
                        slow.apply(crate::walk::TASER_SLOW_DURATION_SECS);
                    } else {
                        commands
                            .entity(player_entity)
                            .insert(crate::walk::TaserSlow::new(
                                crate::walk::TASER_SLOW_DURATION_SECS,
                            ));
                    }
                }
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
    fn police_force_escalates_with_wanted_level() {
        assert_eq!(weapon_fire_chance(2), 0.0);
        assert_eq!(weapon_fire_chance(3), 0.2);
        assert_eq!(weapon_fire_chance(6), 0.5);
        assert_eq!(weapon_fire_chance(9), 1.0);
    }

    #[test]
    fn firing_escalates_wanted_level_once_and_clamps_at_maximum() {
        assert_eq!(wanted_level_after_shots(0, false), Some(5));
        assert_eq!(wanted_level_after_shots(1, false), Some(6));
        assert_eq!(wanted_level_after_shots(2, false), Some(7));
        assert_eq!(wanted_level_after_shots(8, false), Some(MAX_WANTED_LEVEL));
        assert_eq!(
            wanted_level_after_shots(MAX_WANTED_LEVEL, false),
            Some(MAX_WANTED_LEVEL)
        );
        assert_eq!(wanted_level_after_shots(1, true), None);
    }

    #[test]
    fn shots_fired_dialogue_bubble_fades_after_configured_delay() {
        assert_eq!(dialogue_alpha(0.0, 3.0), 1.0);
        assert_eq!(dialogue_alpha(3.0, 3.0), 1.0);
        assert!((dialogue_alpha(3.375, 3.0) - 0.5).abs() < 1e-6);
        assert_eq!(dialogue_alpha(3.75, 3.0), 0.0);

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game crate has a repository root");
        assert!(root
            .join("assets")
            .join(POLICE_SHOTS_FIRED_BUBBLE_FILE)
            .is_file());
    }

    #[test]
    fn capture_attempt_rolls_average_sixty_percent_success() {
        let successes = (0..10_000)
            .filter(|attempt| behavior_roll(17, PlayerId(2), *attempt) < CAPTURE_SUCCESS_CHANCE)
            .count();
        let observed = successes as f32 / 10_000.0;
        assert!((observed - CAPTURE_SUCCESS_CHANCE).abs() < 0.02);
    }

    #[test]
    fn patrol_mode_tracks_wanted_level() {
        assert_eq!(patrol_mode(0), PoliceOfficerMode::PatrolCalm);
        assert_eq!(patrol_mode(1), PoliceOfficerMode::PatrolAlert);
        assert_eq!(patrol_mode(3), PoliceOfficerMode::PatrolAlert);
        assert_eq!(patrol_mode(4), PoliceOfficerMode::PatrolHighAlert);
    }

    #[test]
    fn line_of_sight_is_blocked_by_walkable_static_props_only_in_path() {
        let statics = vec![StaticCollider {
            shape: StaticShape::Circle {
                pos: Vec2::new(50.0, 0.0),
                radius: 12.0,
            },
            blocks_vehicle: true,
            blocks_walk: true,
        }];
        let index = WalkStaticIndex::new(&statics);
        assert!(!index.line_of_sight(Vec2::ZERO, Vec2::new(100.0, 0.0), &statics));
        assert!(index.line_of_sight(Vec2::ZERO, Vec2::new(100.0, 50.0), &statics));
    }

    #[test]
    fn police_officers_have_triple_player_health_and_damage_stops_at_zero() {
        let mut officer = PoliceOfficer {
            id: 0,
            pos: Vec2::ZERO,
            vel: Vec2::ZERO,
            heading: 0.0,
            aim: 0.0,
            target: None,
            officer_type: PoliceOfficerType::Standard,
            mode: PoliceOfficerMode::PatrolCalm,
            health: POLICE_MAX_HEALTH,
            fire_cooldown: 0.0,
            capture_cooldown: 0.0,
            action_attempts: 0,
            patrol_target: Vec2::ZERO,
            patrol_cooldown: 0.0,
        };
        assert_eq!(POLICE_MAX_HEALTH, crate::status::MAX_HEALTH * 3.0);
        officer.take_damage(25.0);
        assert_eq!(officer.health, POLICE_MAX_HEALTH - 25.0);
        officer.take_damage(f32::NAN);
        assert_eq!(officer.health, POLICE_MAX_HEALTH - 25.0);
        officer.take_damage(POLICE_MAX_HEALTH * 2.0);
        assert_eq!(officer.health, 0.0);
    }

    #[test]
    fn shield_reduces_bullet_damage_by_seventy_percent_and_fires_half_as_often() {
        assert!((PoliceOfficerType::Shield.incoming_damage_scale() - 0.3).abs() < f32::EPSILON);
        assert_eq!(
            PoliceOfficerType::Shield.fire_interval(),
            PoliceOfficerType::Standard.fire_interval() * 2.0
        );
    }

    #[test]
    fn swat_has_triple_standard_health_and_uses_rifle_art() {
        assert_eq!(
            PoliceOfficerType::Swat.max_health(),
            POLICE_MAX_HEALTH * 3.0
        );
        assert_eq!(PoliceOfficerType::Swat.gun_file(), POLICE_RIFLE_FILE);
    }

    #[test]
    fn alternate_patrol_officers_use_their_art_and_standard_equipment() {
        assert_eq!(PoliceOfficerType::Patrol.body_file(), POLICE_ALT_BODY_FILE);
        assert_eq!(
            PoliceOfficerType::Goggles.body_file(),
            POLICE_GOGGLES_BODY_FILE
        );
        for officer_type in [PoliceOfficerType::Patrol, PoliceOfficerType::Goggles] {
            assert_eq!(
                officer_type.max_health(),
                PoliceOfficerType::Standard.max_health()
            );
            assert_eq!(
                officer_type.fire_interval(),
                PoliceOfficerType::Standard.fire_interval()
            );
            assert_eq!(officer_type.gun_file(), POLICE_GUN_FILE);
            assert_eq!(officer_type.gun_size(), POLICE_PISTOL_SIZE);
        }
    }

    #[test]
    fn taser_officers_use_taser_art_and_deal_reduced_damage() {
        assert_eq!(PoliceOfficerType::Taser.body_file(), POLICE_BODY_FILE);
        assert_eq!(PoliceOfficerType::Taser.gun_file(), POLICE_TASER_FILE);
        assert_eq!(
            PoliceOfficerType::Taser.bullet_file(),
            POLICE_TASER_BULLET_FILE
        );
        assert!(PoliceOfficerType::Taser.is_taser());
        assert_eq!(
            PoliceOfficerType::Taser.max_health(),
            PoliceOfficerType::Standard.max_health()
        );
        assert!(PoliceOfficerType::Taser.bullet_damage() < BULLET_DAMAGE);
        assert_eq!(PoliceOfficerType::Standard.bullet_damage(), BULLET_DAMAGE);
        assert_eq!(officer_fire_chance(PoliceOfficerType::Taser, 1, false), 0.5);
        assert_eq!(officer_fire_chance(PoliceOfficerType::Taser, 0, true), 0.0);
        assert_eq!(officer_fire_chance(PoliceOfficerType::Taser, 7, true), 0.5);
        assert_eq!(
            officer_fire_chance(PoliceOfficerType::Standard, 1, false),
            0.0
        );
        assert_eq!(
            officer_fire_chance(PoliceOfficerType::Standard, 1, true),
            1.0
        );
        assert_eq!(
            officer_fire_chance(PoliceOfficerType::Standard, 6, true),
            1.0
        );
    }

    #[test]
    fn automatic_dispatch_scales_up_and_calls_special_units_at_high_wanted_levels() {
        assert_eq!(dispatch_composition(0), [0, 0, 0, 0]);
        assert_eq!(dispatch_composition(2), [2, 0, 0, 0]);
        assert_eq!(dispatch_composition(5), [0, 3, 2, 0]);
        assert_eq!(dispatch_composition(8), [0, 3, 2, 2]);
        assert_eq!(dispatch_composition(10), [0, 3, 2, 4]);
    }

    #[test]
    fn pathfinding_spatial_index_filters_distant_props_before_sampling_directions() {
        let mut statics = vec![StaticCollider {
            shape: StaticShape::Circle {
                pos: Vec2::new(50.0, 0.0),
                radius: 10.0,
            },
            blocks_vehicle: true,
            blocks_walk: true,
        }];
        statics.extend((0..100).map(|index| StaticCollider {
            shape: StaticShape::Circle {
                pos: Vec2::new(1000.0 + index as f32 * 50.0, 0.0),
                radius: 10.0,
            },
            blocks_vehicle: true,
            blocks_walk: true,
        }));
        let index = WalkStaticIndex::new(&statics);
        let nearby = index.nearby(Vec2::ZERO, &statics);
        assert_eq!(nearby.len(), 1);
    }

    #[test]
    fn pathfinding_spatial_index_matches_nearby_filter_across_cell_boundaries() {
        let mut statics = vec![
            StaticCollider {
                shape: StaticShape::Circle {
                    pos: Vec2::new(-256.0, 0.0),
                    radius: 120.0,
                },
                blocks_vehicle: true,
                blocks_walk: true,
            },
            StaticCollider {
                shape: StaticShape::Rect {
                    pos: Vec2::new(255.0, 255.0),
                    angle: 0.4,
                    half: Vec2::new(80.0, 45.0),
                },
                blocks_vehicle: true,
                blocks_walk: true,
            },
        ];
        statics.extend((0..40).map(|index| StaticCollider {
            shape: StaticShape::Circle {
                pos: Vec2::new(index as f32 * 180.0 - 900.0, 600.0),
                radius: 16.0,
            },
            blocks_vehicle: true,
            blocks_walk: true,
        }));

        let index = WalkStaticIndex::new(&statics);
        for pos in [
            Vec2::new(-256.0, 0.0),
            Vec2::new(-128.0, 128.0),
            Vec2::new(0.0, 0.0),
            Vec2::new(255.0, 255.0),
            Vec2::new(512.0, 512.0),
        ] {
            let nearby = index.nearby(pos, &statics);
            let expected: Vec<_> = statics
                .iter()
                .copied()
                .filter(|collider| {
                    let center = match collider.shape {
                        StaticShape::Circle { pos, .. } | StaticShape::Rect { pos, .. } => pos,
                    };
                    center.distance_squared(pos)
                        <= (POLICE_RADIUS * 5.0 + collider_radius(collider)).powi(2)
                })
                .collect();
            assert_eq!(nearby, expected);
        }
    }

    #[test]
    fn officers_are_pushed_apart_to_their_collision_radius() {
        let mut positions = [Vec2::ZERO, Vec2::new(10.0, 0.0), Vec2::new(12.0, 1.0)];
        resolve_officer_collisions(&mut positions, POLICE_RADIUS, &[vec![], vec![], vec![]]);
        for first in 0..positions.len() {
            for second in first + 1..positions.len() {
                assert!(positions[first].distance(positions[second]) >= POLICE_RADIUS * 2.0 - 0.01);
            }
        }
    }

    #[test]
    fn officers_separate_along_a_wall_when_direct_pushout_is_blocked() {
        let wall = StaticCollider {
            shape: StaticShape::Circle {
                pos: Vec2::ZERO,
                radius: 20.0,
            },
            blocks_vehicle: true,
            blocks_walk: true,
        };
        let mut positions = [Vec2::new(35.0, 0.0), Vec2::new(35.0, 0.0)];
        resolve_officer_collisions(&mut positions, POLICE_RADIUS, &[vec![wall], vec![wall]]);
        assert!(positions[0].distance(positions[1]) >= POLICE_RADIUS * 2.0 - 0.01);
    }

    #[test]
    fn officers_choose_highest_wanted_then_nearest_player() {
        let targets = [
            TargetInfo {
                id: PlayerId(0),
                level: 3,
                pos: Vec2::new(10.0, 0.0),
                roe_authorized: false,
                surrendering: false,
            },
            TargetInfo {
                id: PlayerId(1),
                level: 8,
                pos: Vec2::new(1000.0, 0.0),
                roe_authorized: false,
                surrendering: false,
            },
            TargetInfo {
                id: PlayerId(2),
                level: 8,
                pos: Vec2::new(20.0, 0.0),
                roe_authorized: false,
                surrendering: false,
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
                roe_authorized: false,
                surrendering: false,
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
        let statics = world.walk_statics();
        let index = WalkStaticIndex::new(&statics);
        let direction = steer_around_obstacles(Vec2::ZERO, Vec2::new(500.0, 0.0), &index, &statics);
        assert!(direction.x > 0.0);
        assert!(direction.y.abs() > 0.1);
    }

    #[test]
    fn police_art_assets_are_present() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game crate has a repository root");
        for asset in [
            POLICE_BODY_FILE,
            POLICE_ALT_BODY_FILE,
            POLICE_GOGGLES_BODY_FILE,
            POLICE_SHIELD_BODY_FILE,
            POLICE_SWAT_BODY_FILE,
            POLICE_GUN_FILE,
            POLICE_RIFLE_FILE,
            POLICE_TASER_FILE,
            POLICE_TASER_BULLET_FILE,
            POLICE_BULLET_FILE,
        ] {
            assert!(
                root.join("assets").join(asset).is_file(),
                "missing police asset: {asset}"
            );
        }
    }

    #[test]
    fn officers_holster_guns_while_patrolling() {
        assert!(!gun_drawn_for_mode(PoliceOfficerMode::PatrolCalm));
        assert!(!gun_drawn_for_mode(PoliceOfficerMode::PatrolAlert));
        assert!(!gun_drawn_for_mode(PoliceOfficerMode::PatrolHighAlert));
        assert!(gun_drawn_for_mode(PoliceOfficerMode::Chase));
    }

    #[test]
    fn holstered_still_player_reads_as_surrendering() {
        assert!(player_is_surrendering(false, true, Vec2::new(5.0, 0.0)));
        // A drawn weapon anywhere means no surrender...
        assert!(!player_is_surrendering(true, true, Vec2::new(5.0, 0.0)));
        // ...and neither does running with empty hands...
        assert!(!player_is_surrendering(false, true, Vec2::new(100.0, 0.0)));
        // ...nor being inside a car where "hands" mean nothing.
        assert!(!player_is_surrendering(false, false, Vec2::new(5.0, 0.0)));
        // Exactly the standstill threshold still counts as moving.
        assert!(!player_is_surrendering(
            false,
            true,
            Vec2::new(CAPTURE_STANDSTILL_SPEED, 0.0)
        ));
    }

    #[test]
    fn surrendering_target_suppresses_officer_fire() {
        // Not at the officer's mercy (needs range and cooldown checks too)...
        assert!(officer_wants_to_fire(false, false, ENGAGE_RANGE, 0.0));
        // ...but a surrendered target is never fired at.
        assert!(!officer_wants_to_fire(true, false, ENGAGE_RANGE, 0.0));
        // Capture attempts take precedence over shooting.
        assert!(!officer_wants_to_fire(false, true, ENGAGE_RANGE, 0.0));
        // Out of range or on cooldown, as before.
        assert!(!officer_wants_to_fire(
            false,
            false,
            ENGAGE_RANGE + 0.1,
            0.0
        ));
        assert!(!officer_wants_to_fire(false, false, ENGAGE_RANGE, 0.5));
    }

    #[test]
    fn officers_cannot_stand_on_top_of_players() {
        let mut positions = [Vec2::new(30.0, 0.0), Vec2::new(500.0, 500.0)];
        let players = [Vec2::new(0.0, 0.0)];
        assert!(separate_officers_from_players(&mut positions, &players));
        assert!(positions[0].distance(players[0]) >= POLICE_RADIUS + WALKER_RADIUS - 0.01);
        // An officer nowhere near a player stays put.
        assert_eq!(positions[1], Vec2::new(500.0, 500.0));
    }
}
