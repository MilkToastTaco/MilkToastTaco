//! Usable-items Bevy bridge (`usable_items`).
//!
//! Renders the `item_system` sim (`game/src/gameplay/item_system/`):
//! - [`PlayerHotbar`] — per-player 5-slot bar (component on the player
//!   entity, like bodies). Seeded with the machine gun in slot 1.
//! - [`PlayerAim`] — per-player aim bearing (mouse world-delta for keyboard
//!   owners, right stick for pad owners). The gun orbits the walker.
//! - [`PlayerGun`] — per-player fire-rate, ammunition, and overheat state.
//! - Gun sprite per player (orbits the walker, visible on foot while a gun
//!   is highlighted) + bullet entities (visual-only flight, no damage yet).
//! - Muzzle-flash light per bullet (the standing per-slot pop from
//!   `crate::lighting` snaps to the muzzle tip + re-arms to full bright —
//!   toggle in the `L` window, default ON).
//! - Bottom hotbar panel: 5 slots per live player (`1`–`5` / wheel / `LB`
//!   `RB` to switch, `LMB` / `RT` to fire on foot).
//!
//! Inventory tie-in: slots hold inventory `item_id`s and the panel shows the
//! live sack count (`xN`) alongside the selected machine gun's ammo and heat.

use crate::avatar::AvatarMode;
use crate::collision::WALKER_RADIUS;
use crate::config::HudSettings;
use crate::downed::Downed;
use crate::item_system::item_aim::{
    aim_from_stick, aim_from_world_delta, gun_hold_pos, gun_rotation_for_aim,
};
use crate::item_system::item_defs::UsableItemDefs;
use crate::item_system::item_gun::{GunState, MachineGunSettings};
use crate::item_system::item_hotbar::{Hotbar, HOTBAR_SLOTS};
use crate::item_system::item_system::{
    can_fire, fire_bullet_with_settings, BULLET_FILE_FALLBACK, GUN_FILE_FALLBACK,
    MACHINE_GUN_ITEM_ID,
};
use crate::lighting::{DayNightCycle, MuzzleFlash, MUZZLE_FLASH_Z};
use crate::players::{Player, PlayerId};
use crate::police::{PoliceOfficer, PoliceOfficerGun, PoliceOfficerHealthBar, POLICE_RADIUS};
use crate::status::PlayerStatus;
use crate::walk::WalkState;
use bevy::input::gamepad::{Gamepad, GamepadAxis, GamepadButton};
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};
use bevy_firefly::prelude::PointLight2d;

// Asset paths (under root `assets/`) for the v1 gun + bullet + impact.
pub const GUN_FILE: &str = GUN_FILE_FALLBACK;
pub const BULLET_FILE: &str = BULLET_FILE_FALLBACK;
pub const IMPACT_EXPLOSION_FILE: &str = "2D/small_explosion1.png";

// Display sizes, px. The gun rides at the walker's hip; bullets streak
// short + thin (smaller so they read as tracers).
// Keep the source art's 57:167 aspect ratio; rotation presents its long axis
// horizontally in-game.
pub const GUN_SIZE: Vec2 = Vec2::new(72.0 * 57.0 / 167.0, 72.0);
pub const BULLET_SIZE: Vec2 = Vec2::new(8.0, 4.0);
pub const BULLET_Z: f32 = 5.0;
pub const GUN_Z: f32 = 4.0;

// Right-stick slop before the aim swings (shares the sim deadzone).
pub const AIM_DEADZONE: f32 = 0.25;
// Analog trigger squeeze that counts as "held".
pub const FIRE_TRIGGER_HELD: f32 = 0.4;

// Live usable defs (from `data/usable_items.xml`, fallback gun included).
#[derive(Resource, Debug, Clone, Default)]
pub struct UsableDefs(pub UsableItemDefs);

// One player's hotbar. Component on the player entity (per-player state
// lives on bodies — see `crate::players`).
#[derive(Component, Debug, Clone, PartialEq, Eq)]
pub struct PlayerHotbar {
    pub hotbar: Hotbar,
}

// One player's aim bearing, radians (`0` = +X). Component on the player.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct PlayerAim {
    pub angle: f32,
}

// One player's fire-rate, ammo, and overheat state. Component on the player.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct PlayerGun {
    pub state: GunState,
}

// Gun sprite marker, linked to its owning player slot.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct GunSprite {
    pub owner: PlayerId,
}

// One live bullet (visual-only flight — collision/damage applied on hit).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Bullet {
    pub vel: Vec2,
    pub age: f32,
    pub lifetime: f32,
    pub damage: f32,
    pub owner: u8,
}

// Small explosion effect on bullet impact.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct ImpactExplosion {
    pub age: f32,
    pub lifetime: f32,
}

impl ImpactExplosion {
    pub fn new(lifetime: f32) -> Self {
        Self { age: 0.0, lifetime }
    }
}

// Bevy plugin: owns the defs resource, per-player loadout seeding, aim +
// fire + bullet flight, gun sprites, and the bottom hotbar panel.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UsableItemsPlugin;

impl Plugin for UsableItemsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup_usable_defs)
            .init_resource::<MachineGunSettings>()
            .add_systems(
                Update,
                (
                    ensure_player_loadout,
                    hotbar_select_system,
                    aim_system,
                    fire_system,
                    bullet_system,
                    impact_explosion_system,
                    gun_render_system,
                )
                    .chain(),
            )
            .add_systems(EguiPrimaryContextPass, hotbar_ui_system);
    }
}

// Minimal fallback so the gun always exists (missing XML = still playable).
const FALLBACK_XML: &str = "<usable_items><usable_item><item_id>60</item_id>\
    <name>machine gun</name><kind>gun</kind>\
    <gun fire_interval=\"0.12\" bullet_speed=\"900\" bullet_lifetime=\"1.1\" \
    damage=\"10\" muzzle_offset=\"42\" side_offset=\"14\" spread_deg=\"2.5\" auto=\"true\" \
    gun_art=\"2D/world/objects/misc/semi_automatic_machine_gun_with_handle_left.png\" \
    bullet_art=\"2D/world/objects/misc/bullet1.png\" /></usable_item></usable_items>";

// Startup: load `data/usable_items.xml` (missing file = built-in machine
// gun, never an empty catalog).
fn setup_usable_defs(mut commands: Commands) {
    let mut defs = UsableItemDefs::load_default();
    if defs.get(MACHINE_GUN_ITEM_ID).is_none() {
        let warn: std::sync::Arc<dyn Fn(String) + Send + Sync> = std::sync::Arc::new(|_| {});
        defs.load_str(FALLBACK_XML, &warn);
    }
    commands.insert_resource(UsableDefs(defs));
}

// First gun id in load order (hotbar starter). Falls back to the machine
// gun id so the bar is never empty-headed.
fn starter_gun_id(defs: &UsableItemDefs) -> i32 {
    defs.ids().first().copied().unwrap_or(MACHINE_GUN_ITEM_ID)
}

// Every frame: players missing loadout pieces get them (covers startup +
// lobby joins), plus one gun sprite each. Only touches the world on gaps.
fn ensure_player_loadout(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    defs: Option<Res<UsableDefs>>,
    missing_bars: Query<Entity, (With<Player>, Without<PlayerHotbar>)>,
    missing_aims: Query<Entity, (With<Player>, Without<PlayerAim>)>,
    missing_guns: Query<Entity, (With<Player>, Without<PlayerGun>)>,
    players: Query<&Player>,
    sprites: Query<&GunSprite>,
) {
    let gun_id = defs
        .as_ref()
        .map(|d| starter_gun_id(&d.0))
        .unwrap_or(MACHINE_GUN_ITEM_ID);
    for entity in &missing_bars {
        commands.entity(entity).insert(PlayerHotbar {
            hotbar: Hotbar::with_starter(gun_id),
        });
    }
    for entity in &missing_aims {
        commands.entity(entity).insert(PlayerAim { angle: 0.0 });
    }
    for entity in &missing_guns {
        commands.entity(entity).insert(PlayerGun {
            state: GunState::new(),
        });
    }
    // One orbiting gun sprite per live player.
    let sprited: Vec<PlayerId> = sprites.iter().map(|g| g.owner).collect();
    let gun_art = defs
        .as_ref()
        .and_then(|d| d.0.get(gun_id))
        .and_then(|d| d.gun.as_ref())
        .map(|g| g.gun_art.clone())
        .unwrap_or_else(|| GUN_FILE.to_string());
    for player in &players {
        if sprited.contains(&player.id) {
            continue;
        }
        commands.spawn((
            Sprite {
                image: asset_server.load(gun_art.clone()),
                color: Color::WHITE,
                custom_size: Some(GUN_SIZE),
                ..default()
            },
            Transform::from_xyz(0.0, 0.0, GUN_Z),
            Visibility::Hidden,
            GunSprite { owner: player.id },
        ));
    }
}

// Per-frame hotbar switching. Keyboard owners: `1`–`5` jump, wheel cycles.
// Pad owners: shoulder `LB`/`RB` cycle. Yields while typing or editing.
#[allow(clippy::too_many_arguments)]
fn hotbar_select_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<MouseWheel>,
    gamepads: Query<(Entity, &Gamepad)>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    mut players: Query<
        (
            &Player,
            &crate::players::PlayerInputSource,
            &mut PlayerHotbar,
        ),
        With<Player>,
    >,
    mut contexts: EguiContexts,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    let typing = crate::input::typing_in_text_field(&mut contexts);
    let mut pads: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
    pads.sort_by_key(|(e, _)| e.to_bits());
    let wheel_delta: f32 = wheel.read().map(|w| w.y).sum();
    for (player, source, mut bar) in &mut players {
        match *source {
            crate::players::PlayerInputSource::Keyboard => {
                if typing {
                    continue;
                }
                for (i, key) in [
                    KeyCode::Digit1,
                    KeyCode::Digit2,
                    KeyCode::Digit3,
                    KeyCode::Digit4,
                    KeyCode::Digit5,
                ]
                .iter()
                .enumerate()
                {
                    if i < HOTBAR_SLOTS && keys.just_pressed(*key) {
                        bar.hotbar.select(i);
                    }
                }
                if wheel_delta > 0.0 {
                    bar.hotbar.cycle_prev();
                } else if wheel_delta < 0.0 {
                    bar.hotbar.cycle_next();
                }
            }
            crate::players::PlayerInputSource::Gamepad(n) => {
                let Some((_, pad)) = pads.get(n) else {
                    continue;
                };
                if pad.just_pressed(GamepadButton::LeftTrigger) {
                    bar.hotbar.cycle_prev();
                }
                if pad.just_pressed(GamepadButton::RightTrigger) {
                    bar.hotbar.cycle_next();
                }
                let _ = player;
            }
        }
    }
}

// Per-frame aim. Keyboard owners track the mouse (world cursor minus walker
// pos); pad owners swing the right stick (deadzoned — centered sticks keep
// the old bearing). On-foot only; driving keeps the last aim.
#[allow(clippy::too_many_arguments)]
fn aim_system(
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform)>,
    gamepads: Query<(Entity, &Gamepad)>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    mut players: Query<
        (
            &Player,
            &crate::players::PlayerInputSource,
            &AvatarMode,
            &crate::walk::WalkState,
            &mut PlayerAim,
        ),
        With<Player>,
    >,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    let mut pads: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
    pads.sort_by_key(|(e, _)| e.to_bits());
    // Mouse world cursor (keyboard aim). Missing window/camera/cursor =
    // no mouse aim this frame (pads unaffected).
    let cursor_world: Option<Vec2> = (|| {
        let Ok(window) = windows.single() else {
            return None;
        };
        let cursor = window.cursor_position()?;
        let (camera, cam_xform) = cameras.iter().next()?;
        camera.viewport_to_world_2d(cam_xform, cursor).ok()
    })();
    for (_, source, avatar, walker, mut aim) in &mut players {
        if !avatar.on_foot() {
            continue;
        }
        match *source {
            crate::players::PlayerInputSource::Keyboard => {
                if let Some(cursor) = cursor_world {
                    let dx = cursor.x - walker.pos.x;
                    let dy = cursor.y - walker.pos.y;
                    if let Some(a) = aim_from_world_delta(dx, dy) {
                        aim.angle = a;
                    }
                }
            }
            crate::players::PlayerInputSource::Gamepad(n) => {
                let Some((_, pad)) = pads.get(n) else {
                    continue;
                };
                let x = pad.get(GamepadAxis::RightStickX).unwrap_or(0.0);
                let y = pad.get(GamepadAxis::RightStickY).unwrap_or(0.0);
                // Deadzone + normalization share the input convention.
                let len = (x * x + y * y).sqrt();
                if len >= AIM_DEADZONE {
                    if let Some(a) = aim_from_stick(x, y, AIM_DEADZONE) {
                        aim.angle = a;
                    }
                }
            }
        }
    }
}

// Per-frame firing: tick cooldowns, read triggers (`LMB` / analog `RT`),
// spawn visual-only bullets at the muzzle through the pure sim, plus a
// muzzle-flash kick per bullet (the standing per-slot pop owned by
// `crate::lighting` snaps to the muzzle tip + re-arms to full bright, so
// EVERY bullet flashes 1:1 even at full auto; skipped when its lighting
// toggle is off).
#[allow(clippy::too_many_arguments)]
fn fire_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
    mouse: Res<ButtonInput<MouseButton>>,
    gamepads: Query<(Entity, &Gamepad)>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    defs: Option<Res<UsableDefs>>,
    cycle: Option<Res<DayNightCycle>>,
    machine_gun_settings: Res<MachineGunSettings>,
    mut shots_fired: MessageWriter<crate::police::ShotsFired>,
    mut flashes: Query<(&mut MuzzleFlash, &mut Transform, &mut PointLight2d)>,
    mut players: Query<
        (
            &Player,
            &crate::players::PlayerInputSource,
            &AvatarMode,
            &crate::walk::WalkState,
            &PlayerStatus,
            Option<&Downed>,
            &PlayerHotbar,
            &PlayerAim,
            &mut PlayerGun,
        ),
        With<Player>,
    >,
    mut contexts: EguiContexts,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    let Some(defs) = defs.as_ref() else {
        return;
    };
    let dt = time.delta_secs();
    let mut pads: Vec<(Entity, &Gamepad)> = gamepads.iter().collect();
    pads.sort_by_key(|(e, _)| e.to_bits());
    // Clicking egui (hotbar buttons, inventory `+1`, …) must never discharge
    // the gun behind the UI.
    let over_ui = contexts
        .ctx_mut()
        .map(|ctx| {
            ctx.is_pointer_over_egui()
                || ctx.egui_is_using_pointer()
                || ctx.egui_wants_pointer_input()
        })
        .unwrap_or(false);
    for (player, source, avatar, walker, status, downed, bar, aim, mut gun) in &mut players {
        gun.state.tick(dt);
        if status.is_down() || downed.is_some() {
            continue;
        }
        let on_foot = avatar.on_foot();
        if !can_fire(&defs.0, &bar.hotbar, on_foot) {
            continue;
        }
        let (held, edge) = match *source {
            crate::players::PlayerInputSource::Keyboard => {
                if over_ui {
                    (false, false)
                } else {
                    (
                        mouse.pressed(MouseButton::Left),
                        mouse.just_pressed(MouseButton::Left),
                    )
                }
            }
            crate::players::PlayerInputSource::Gamepad(n) => {
                let Some((_, pad)) = pads.get(n) else {
                    continue;
                };
                let rt = pad.get(GamepadButton::RightTrigger2).unwrap_or(0.0);
                (
                    rt > FIRE_TRIGGER_HELD,
                    pad.just_pressed(GamepadButton::RightTrigger2)
                        || (rt > FIRE_TRIGGER_HELD && gun.state.ready()),
                )
            }
        };
        if !held && !edge {
            continue;
        }
        if let Some(b) = fire_bullet_with_settings(
            &defs.0,
            &bar.hotbar,
            &mut gun.state,
            walker.pos.x,
            walker.pos.y,
            aim.angle,
            player.id.0,
            on_foot,
            held,
            edge,
            &machine_gun_settings,
        ) {
            shots_fired.write(crate::police::ShotsFired {
                player: player.id,
                pos: walker.pos,
            });
            let ang = b.vel.1.atan2(b.vel.0);
            commands.spawn((
                Sprite {
                    image: asset_server.load(BULLET_FILE),
                    color: Color::WHITE,
                    custom_size: Some(BULLET_SIZE),
                    ..default()
                },
                Transform::from_xyz(b.pos.0, b.pos.1, BULLET_Z)
                    .with_rotation(Quat::from_rotation_z(ang)),
                Bullet {
                    vel: Vec2::new(b.vel.0, b.vel.1),
                    age: 0.0,
                    lifetime: b.lifetime,
                    damage: b.damage,
                    owner: b.owner,
                },
            ));
            // Muzzle kick for THIS bullet: snap the owner's standing pop to
            // the muzzle tip (where this bullet spawned) + re-arm to full
            // bright now (not next tick — the lighting fade may have
            // already run this frame). A missing lighting resource reads
            // as enabled so guns never go dark silently; a missing pop
            // entity (headless/test without the lighting plugin) skips.
            if cycle.as_ref().map(|c| c.muzzle_flash).unwrap_or(true) {
                for (mut pop, mut xf, mut light) in &mut flashes {
                    if pop.owner != player.id {
                        continue;
                    }
                    pop.kick();
                    xf.translation.x = b.pos.0;
                    xf.translation.y = b.pos.1;
                    xf.translation.z = MUZZLE_FLASH_Z;
                    light.intensity = pop.peak;
                }
            }
        }
    }
}

// Advance bullets, check player + prop collisions, despawning on hit or expiry.
fn bullet_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    time: Res<Time>,
    collision_world: Option<Res<crate::collision::CollisionWorld>>,
    mut impacts: MessageWriter<crate::lighting::ImpactFlash>,
    mut bullets: Query<(Entity, &mut Transform, &mut Bullet)>,
    mut players: Query<(&Player, &WalkState, &mut PlayerStatus)>,
    mut officers: Query<(Entity, &mut PoliceOfficer, &Transform), Without<Bullet>>,
    officer_guns: Query<(Entity, &PoliceOfficerGun)>,
    officer_bars: Query<(Entity, &PoliceOfficerHealthBar)>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    const BULLET_RADIUS: f32 = 4.0;
    const HIT_EXPLOSION_LIFETIME: f32 = 0.15;
    for (entity, mut xf, mut b) in &mut bullets {
        xf.translation.x += b.vel.x * dt;
        xf.translation.y += b.vel.y * dt;
        b.age += dt;
        let bullet_pos = Vec2::new(xf.translation.x, xf.translation.y);
        let mut hit = false;
        // Player hit — deals damage.
        for (player, walker, mut status) in &mut players {
            if player.id.0 == b.owner {
                continue;
            }
            let dist = bullet_pos.distance(walker.pos);
            if dist <= WALKER_RADIUS + BULLET_RADIUS {
                status.damage(b.damage);
                hit = true;
                break;
            }
        }
        if !hit {
            for (officer_entity, mut officer, transform) in &mut officers {
                let center = transform.translation.truncate();
                if bullet_pos.distance(center) <= POLICE_RADIUS + BULLET_RADIUS {
                    let damage = b.damage * officer.officer_type.incoming_damage_scale();
                    officer.take_damage(damage);
                    hit = true;
                    if officer.health <= 0.0 {
                        commands.entity(officer_entity).despawn();
                        for (entity, gun) in &officer_guns {
                            if gun.owner == officer_entity {
                                commands.entity(entity).despawn();
                            }
                        }
                        for (entity, bar) in &officer_bars {
                            if bar.owner == officer_entity {
                                commands.entity(entity).despawn();
                            }
                        }
                    }
                    break;
                }
            }
        }
        // Prop hit — no damage, just stops the bullet with an explosion.
        if !hit {
            if let Some(ref world) = collision_world {
                for s in &world.statics {
                    let overlap = match s.shape {
                        crate::collision::StaticShape::Circle { pos, radius } => {
                            crate::collision::circle_vs_circle(
                                bullet_pos,
                                BULLET_RADIUS,
                                pos,
                                radius,
                            )
                        }
                        crate::collision::StaticShape::Rect { pos, angle, half } => {
                            crate::collision::circle_vs_obb(
                                bullet_pos,
                                BULLET_RADIUS,
                                pos,
                                angle,
                                half,
                            )
                        }
                    };
                    if overlap.is_some() {
                        hit = true;
                        break;
                    }
                }
            }
        }
        if hit || b.age >= b.lifetime {
            if hit {
                commands.spawn((
                    Sprite {
                        image: asset_server.load(IMPACT_EXPLOSION_FILE),
                        color: Color::WHITE,
                        custom_size: Some(Vec2::new(32.0, 32.0)),
                        ..default()
                    },
                    Transform::from_xyz(bullet_pos.x, bullet_pos.y, BULLET_Z + 1.0),
                    ImpactExplosion::new(HIT_EXPLOSION_LIFETIME),
                ));
                // Light the impact: without it the little explosion is
                // invisible at night unless you are standing in your own
                // light. The lighting module owns the pop (it keeps a
                // small pool of standing lights around for this).
                impacts.write(crate::lighting::ImpactFlash { pos: bullet_pos });
            }
            commands.entity(entity).despawn();
        }
    }
}

// Tick impact explosions and despawn when done.
fn impact_explosion_system(
    mut commands: Commands,
    time: Res<Time>,
    mut explosions: Query<(Entity, &mut ImpactExplosion)>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    for (entity, mut exp) in &mut explosions {
        exp.age += dt;
        if exp.age >= exp.lifetime {
            commands.entity(entity).despawn();
        }
    }
}

// Orbit each gun sprite at its walker's hip: half the muzzle offset forward
// plus the side offset right of the aim bearing (visible on foot while a
// gun is highlighted, hidden otherwise).
fn gun_render_system(
    defs: Option<Res<UsableDefs>>,
    players: Query<(
        &Player,
        &AvatarMode,
        &crate::walk::WalkState,
        &PlayerHotbar,
        &PlayerAim,
    )>,
    mut guns: Query<(&GunSprite, &mut Transform, &mut Visibility)>,
) {
    let modes: Vec<(PlayerId, Vec2, f32, bool, f32, f32)> = players
        .iter()
        .map(|(p, a, w, bar, aim)| {
            let (offset, side) = bar
                .hotbar
                .selected_item()
                .and_then(|id| defs.as_ref()?.0.get(id))
                .and_then(|d| d.gun.as_ref())
                .map(|g| (g.muzzle_offset, g.side_offset))
                .unwrap_or((42.0, 14.0));
            let show = a.on_foot()
                && bar
                    .hotbar
                    .selected_item()
                    .and_then(|id| defs.as_ref()?.0.get(id))
                    .is_some_and(|d| d.kind == crate::item_system::item_defs::UsableKind::Gun);
            (p.id, w.pos, aim.angle, show, offset, side)
        })
        .collect();
    for (sprite, mut xf, mut vis) in &mut guns {
        let Some((_, pos, aim, show, offset, side)) =
            modes.iter().find(|(id, _, _, _, _, _)| *id == sprite.owner)
        else {
            vis.set_if_neq(Visibility::Hidden);
            continue;
        };
        vis.set_if_neq(if *show {
            Visibility::Visible
        } else {
            Visibility::Hidden
        });
        if !show {
            continue;
        }
        let half = offset.max(0.0) * 0.5;
        let (gx, gy) = gun_hold_pos(pos.x, pos.y, *aim, half, *side);
        xf.translation.x = gx;
        xf.translation.y = gy;
        xf.rotation = Quat::from_rotation_z(gun_rotation_for_aim(*aim));
    }
}

// Shared bottom hotbar surface: one row per live player, with 5 selectable
// slots and live sack counts. Selection is deferred until after drawing.
#[allow(clippy::too_many_arguments)]
fn hotbar_ui_system(
    mut players: Query<(&Player, &AvatarMode, &mut PlayerHotbar, Option<&PlayerGun>)>,
    sacks: Query<(&Player, &crate::inventory::PlayerInventory)>,
    defs: Option<Res<UsableDefs>>,
    settings: Res<HudSettings>,
    machine_gun_settings: Res<MachineGunSettings>,
    mut contexts: EguiContexts,
) -> Result {
    if players.is_empty() || !settings.show_hotbar {
        return Ok(());
    }
    // Owned snapshot for display (the UI closure borrows nothing live).
    let mut rows: Vec<(PlayerId, Hotbar, Option<GunState>)> = players
        .iter()
        .filter(|(_, avatar, _, _)| avatar.on_foot())
        .map(|(p, _, bar, gun)| (p.id, bar.hotbar.clone(), gun.map(|gun| gun.state)))
        .collect();
    if rows.is_empty() {
        return Ok(());
    }
    rows.sort_by_key(|(id, _, _)| id.0);
    let ctx = contexts.ctx_mut()?;
    let mut picks: Vec<(PlayerId, usize)> = Vec::new();
    let viewport = ctx.viewport_rect();
    egui::Area::new("mtt_hotbar".into())
        .fixed_pos(egui::pos2(viewport.center().x, viewport.bottom() - 12.0))
        .pivot(egui::Align2::CENTER_BOTTOM)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(205))
                .corner_radius(egui::CornerRadius::same(12))
                .inner_margin(egui::Margin::same((10.0 * settings.scale) as i8))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        for (id, bar, gun) in &rows {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("P{}", id.index() + 1))
                                        .strong()
                                        .color(egui::Color32::from_rgb(255, 190, 75)),
                                );
                                for slot in 0..HOTBAR_SLOTS {
                                    let item = bar.slot(slot);
                                    let (name, count) = match item {
                                        Some(item_id) => {
                                            let label = defs
                                                .as_ref()
                                                .and_then(|d| d.0.get(item_id))
                                                .map(|d| d.name.clone())
                                                .unwrap_or_else(|| format!("item_{item_id}"));
                                            let n = sacks
                                                .iter()
                                                .find(|(p, _)| p.id == *id)
                                                .map(|(_, s)| s.inv.count(item_id))
                                                .unwrap_or(0);
                                            (label, n)
                                        }
                                        None => ("Empty".to_string(), 0),
                                    };
                                    let key = format!("{}", slot + 1);
                                    let text = if item.is_some() {
                                        format!("{key}\n{name}\nx{count}")
                                    } else {
                                        format!("{key}\n—")
                                    };
                                    let selected = slot == bar.selected();
                                    let fill = if selected {
                                        egui::Color32::from_rgb(87, 62, 28)
                                    } else {
                                        egui::Color32::from_rgb(35, 39, 45)
                                    };
                                    let stroke = egui::Stroke::new(
                                        if selected { 2.0 } else { 1.0 },
                                        if selected {
                                            egui::Color32::from_rgb(255, 190, 75)
                                        } else {
                                            egui::Color32::from_gray(75)
                                        },
                                    );
                                    let button = egui::Button::new(
                                        egui::RichText::new(text)
                                            .size(12.0 * settings.scale),
                                    )
                                    .fill(fill)
                                    .stroke(stroke)
                                    .corner_radius(egui::CornerRadius::same(7));
                                    if ui
                                        .add_sized(
                                            [
                                                86.0 * settings.scale,
                                                62.0 * settings.scale,
                                            ],
                                            button,
                                        )
                                        .clicked()
                                    {
                                        picks.push((*id, slot));
                                    }
                                }
                            });
                            if bar.selected_item() == Some(MACHINE_GUN_ITEM_ID) {
                                if let Some(gun) = gun {
                                    if machine_gun_settings.infinite_ammo {
                                        ui.small("Ammo: infinite");
                                    } else {
                                        ui.small(format!(
                                            "Ammo: {} / {}",
                                            gun.ammo_remaining(&machine_gun_settings),
                                            machine_gun_settings.ammo_capacity
                                        ));
                                    }
                                    let heat_text = if gun.overheat_remaining() > 0.0 {
                                        format!(
                                            "Overheated: {:.1}s",
                                            gun.overheat_remaining()
                                        )
                                    } else {
                                        format!(
                                            "Heat: {} / {}",
                                            gun.shots_since_cooling(),
                                            machine_gun_settings.shots_before_overheat
                                        )
                                    };
                                    ui.small(heat_text);
                                }
                            }
                        }
                        if settings.show_controls {
                            ui.label(
                                egui::RichText::new(
                                    "1–5 / wheel · LB/RB · aim mouse/right stick · fire LMB/RT on foot",
                                )
                                .small()
                                .weak(),
                            );
                        }
                    });
                });
        });
    // Deferred click-selection on the live bars.
    for (id, slot) in picks {
        for (p, avatar, mut bar, _) in &mut players {
            if p.id == id && avatar.on_foot() {
                bar.hotbar.select(slot);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod usable_items_bridge_tests {
    use super::*;
    use crate::item_system::item_defs::UsableItemDefs;
    use std::sync::Arc;

    fn defs_with_gun() -> UsableItemDefs {
        let mut defs = UsableItemDefs::empty();
        let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| {});
        defs.load_str(FALLBACK_XML, &warn);
        defs
    }

    #[test]
    fn catalog_fallback_always_has_the_machine_gun() {
        let defs = defs_with_gun();
        let gun = defs.get(MACHINE_GUN_ITEM_ID).expect("fallback gun");
        assert_eq!(gun.kind, crate::item_system::item_defs::UsableKind::Gun);
        assert!(gun.gun.as_ref().is_some_and(|g| g.auto_fire));
    }

    #[test]
    fn gun_and_bullet_art_exist_in_root_assets() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game/ has a parent");
        for file in [GUN_FILE, BULLET_FILE] {
            let path = root.join("assets").join(file);
            assert!(path.is_file(), "missing usable art: {}", path.display());
        }
    }

    #[test]
    fn starter_bar_preslots_the_gun() {
        let defs = defs_with_gun();
        let bar = Hotbar::with_starter(starter_gun_id(&defs));
        assert_eq!(bar.selected_item(), Some(MACHINE_GUN_ITEM_ID));
        assert!(can_fire(&defs, &bar, true));
        assert!(!can_fire(&defs, &bar, false));
    }
}
