//! Couch multiplayer roster + shared-screen camera (`players`).
//!
//! This is the multiplayer source of truth. Every future system (drive,
//! walk, inventory, vehicles, saves, and eventually online/splitscreen)
//! keys per-player state off [`PlayerId`] — never off a global singleton.
//!
//! Model:
//! - [`PlayerId`] — stable 0..[`MAX_PLAYERS`] slot. Save owners already use
//!   this shape (`profile_<p>:player_<n>` local, `mp:...` future net — see
//!   the bank system), so saves stay compatible when netplay lands.
//! - [`PlayerInputSource`] — which physical controller owns a slot.
//!   `Keyboard` is a single assignable slot (one keyboard on the couch —
//!   any player may claim it, including nobody). `Gamepad(n)` is the nth
//!   connected pad in sorted entity order (stable while the set is stable).
//! - [`PlayerConfig`] / [`PlayersRoster`] — the lobby state (1–4 active
//!   players, edited in the `M` multiplayer menu).
//! - [`Player`] (+ [`PlayerColor`]) — per-player Bevy components. Bodies
//!   (car pose [`crate::drive::DriveState`], feet [`crate::walk::WalkState`],
//!   mode [`crate::avatar::AvatarMode`]) live ON the player entity as
//!   components, so every system iterates `Query<&mut DriveState, With<Player>>`
//!   instead of touching a global `ResMut<DriveState>`.
//! - Shared camera math ([`shared_center`], [`shared_zoom_target`]) — pure,
//!   unit-tested, fits all active avatars with padding.
//!
//! Single-player is just a 1-roster: identical feel, zero special cases.

use bevy::prelude::*;

// How many couch players fit on one shared screen.
pub const MAX_PLAYERS: usize = 4;
pub const MIN_PLAYERS: usize = 1;

// Stable per-player slot. `0` is always the historic single player.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlayerId(pub u8);

impl PlayerId {
    pub fn new(index: usize) -> Self {
        PlayerId(index.min(MAX_PLAYERS - 1) as u8)
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }

    // Save-owner suffix for this slot (`profile_<p>:player_<n>`).
    // Matches the bank system's owner-string convention.
    pub fn save_owner(&self, profile: u32) -> String {
        format!("profile_{profile}:player_{}", self.0)
    }
}

// Which physical controller drives a player slot. `Keyboard` is unique —
// at most one roster entry may hold it (enforced by [`PlayersRoster::assign`]).
// A component on the player entity, so drive/walk/avatar systems read each
// player's own source instead of a global first-pad.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PlayerInputSource {
    #[default]
    Keyboard,
    Gamepad(usize),
}

impl PlayerInputSource {
    // Short label for the lobby dropdown + HUD chips.
    pub fn label(self, pad_count: usize) -> String {
        match self {
            PlayerInputSource::Keyboard => "Keyboard".to_string(),
            PlayerInputSource::Gamepad(n) => {
                if n < pad_count {
                    format!("Pad {}", n + 1)
                } else {
                    format!("Pad {} (away)", n + 1)
                }
            }
        }
    }

    // All sources currently assignable (keyboard + one entry per pad).
    pub fn assignable(pad_count: usize) -> Vec<PlayerInputSource> {
        let mut out = vec![PlayerInputSource::Keyboard];
        for n in 0..pad_count.max(1) {
            out.push(PlayerInputSource::Gamepad(n));
        }
        out
    }
}

// One lobby row: who plays + what they drive with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerConfig {
    pub id: PlayerId,
    pub name: String,
    pub input: PlayerInputSource,
}

impl PlayerConfig {
    pub fn new(index: usize, input: PlayerInputSource) -> Self {
        PlayerConfig {
            id: PlayerId::new(index),
            name: format!("P{}", index + 1),
            input,
        }
    }
}

// Lobby state: the active couch roster. Resource, edited by the `M` menu.
// Default = historic single player on the keyboard (game feels untouched).
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub struct PlayersRoster {
    pub active: Vec<PlayerConfig>,
}

impl Default for PlayersRoster {
    fn default() -> Self {
        PlayersRoster {
            active: vec![PlayerConfig::new(0, PlayerInputSource::Keyboard)],
        }
    }
}

impl PlayersRoster {
    pub fn count(&self) -> usize {
        self.active.len().clamp(MIN_PLAYERS, MAX_PLAYERS)
    }

    pub fn input_of(&self, id: PlayerId) -> PlayerInputSource {
        self.active
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.input)
            .unwrap_or(PlayerInputSource::Keyboard)
    }

    // Who (if anyone) currently holds the keyboard.
    pub fn keyboard_holder(&self) -> Option<PlayerId> {
        self.active
            .iter()
            .find(|c| c.input == PlayerInputSource::Keyboard)
            .map(|c| c.id)
    }

    // Assign `input` to `id`. Keyboard is exclusive: claiming it pulls it
    // off whoever held it (they fall back to their pad slot). Returns false
    // when the roster doesn't contain `id`.
    pub fn assign(&mut self, id: PlayerId, input: PlayerInputSource) -> bool {
        let Some(pos) = self.active.iter().position(|c| c.id == id) else {
            return false;
        };
        if input == PlayerInputSource::Keyboard {
            for (i, other) in self.active.iter_mut().enumerate() {
                if i != pos && other.input == PlayerInputSource::Keyboard {
                    other.input = PlayerInputSource::Gamepad(other.id.index());
                }
            }
        }
        self.active[pos].input = input;
        true
    }

    // Grow/shrink the couch (1–4). Growing adds pad-defaulted slots with
    // spread spawn names; shrinking truncates (P1 always survives).
    pub fn set_count(&mut self, count: usize) {
        let want = count.clamp(MIN_PLAYERS, MAX_PLAYERS);
        while self.active.len() < want {
            let i = self.active.len();
            // First extra player tries pad 0, next pad 1, … — lobby can
            // re-point them at the keyboard if that's what's plugged in.
            self.active.push(PlayerConfig::new(
                i,
                PlayerInputSource::Gamepad(i.saturating_sub(1)),
            ));
        }
        self.active.truncate(want);
    }
}

// Marker on each live player entity. Bodies (DriveState/WalkState/
// AvatarMode) sit on the same entity as components — systems query by
// player, never by global resource.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Player {
    pub id: PlayerId,
}

// Per-player color (walker sprite + HUD chip + lobby row + floating
// nametag). Trucks wear their real paint untinted — nametags tell drivers
// apart. P1 is plain white so single-player screenshots never change.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct PlayerColor(pub Color);

impl PlayerColor {
    pub fn of(id: PlayerId) -> Self {
        match id.index() {
            0 => PlayerColor(Color::WHITE),
            1 => PlayerColor(Color::srgb(0.45, 0.75, 1.0)),
            2 => PlayerColor(Color::srgb(0.55, 1.0, 0.6)),
            3 => PlayerColor(Color::srgb(1.0, 0.6, 0.85)),
            _ => PlayerColor(Color::WHITE),
        }
    }
}

// Where player `i` of `n` spawns (px, Y-up): a loose ring around the origin
// so couch players never start stacked inside each other. Pure.
pub fn spawn_pos(index: usize, count: usize) -> Vec2 {
    let n = count.clamp(MIN_PLAYERS, MAX_PLAYERS).max(1) as f32;
    if n <= 1.0 {
        return Vec2::ZERO;
    }
    let angle = (index as f32 / n) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
    Vec2::new(angle.cos(), angle.sin()) * 220.0
}

// --- Shared-screen camera ------------------------------------------------
// Fits every active avatar: center on the bounding-box middle, zoom out with
// the spread. Pure math over avatar positions (car pos while driving,
// walker pos on foot — callers pick per player).

// Base framing (today's solo view) + hard limits. Larger scale = further
// out. `SHARED_PAD` keeps the outermost player off the screen edge;
// `SHARED_PER_PX` converts bounding-box size into zoom.
pub const SHARED_ZOOM_BASE: f32 = 1.0;
pub const SHARED_ZOOM_MAX: f32 = 4.0;
pub const SHARED_PAD_PX: f32 = 420.0;
pub const SHARED_PER_PX: f32 = 1.0 / 900.0;

// Middle of all avatar positions. Empty = origin (never NaN).
pub fn shared_center(positions: &[Vec2]) -> Vec2 {
    if positions.is_empty() {
        return Vec2::ZERO;
    }
    let sum = positions.iter().fold(Vec2::ZERO, |a, p| a + *p);
    sum / positions.len() as f32
}

// Zoom that fits the whole couch: bounding-box diagonal + padding mapped
// to scale, clamped to [base, max]. One avatar = base (solo feel kept).
pub fn shared_zoom_target(positions: &[Vec2]) -> f32 {
    if positions.len() < 2 {
        return SHARED_ZOOM_BASE;
    }
    let (mut min, mut max) = (positions[0], positions[0]);
    for p in &positions[1..] {
        min = min.min(*p);
        max = max.max(*p);
    }
    let size = (max - min + Vec2::splat(SHARED_PAD_PX)).length();
    (SHARED_ZOOM_BASE + size * SHARED_PER_PX).clamp(SHARED_ZOOM_BASE, SHARED_ZOOM_MAX)
}

// Whether the `M` multiplayer lobby is open.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MultiplayerMenuOpen(pub bool);

// One exponential chase step for the shared zoom (same lazy-out / snappy-in
// feel as the solo speed zoom, but clamped to the shared range). Pure.
pub fn shared_zoom_step(current: f32, target: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        return current;
    }
    let rate = if target > current { 0.9 } else { 3.0 };
    let t = 1.0 - (-rate * dt).exp();
    (current + (target - current) * t).clamp(SHARED_ZOOM_BASE, SHARED_ZOOM_MAX)
}

// Bevy plugin: owns the roster + lobby flag. Body systems (drive/walk/
// avatar/camera) read the roster; the lobby window below edits it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PlayersPlugin;

impl Plugin for PlayersPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PlayersRoster>()
            .init_resource::<MultiplayerMenuOpen>()
            .add_systems(Update, toggle_multiplayer_menu)
            .add_systems(bevy_egui::EguiPrimaryContextPass, multiplayer_menu_system);
    }
}

// `M` flips the couch lobby (keyboard-only, like `V`/`Tab`/`L`). Typing in a
// text field still wins — renaming a road never opens the lobby.
fn toggle_multiplayer_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut open: ResMut<MultiplayerMenuOpen>,
    mut contexts: bevy_egui::EguiContexts,
) {
    if keys.just_pressed(KeyCode::KeyM) && !crate::input::typing_in_text_field(&mut contexts) {
        open.0 = !open.0;
    }
}

// Couch lobby window: player count 1–4, per-player controller dropdown
// (Keyboard + one row per connected pad), color chips + names. Edits apply
// live to [`PlayersRoster`]; the scene spawns/despawns bodies to match.
#[allow(clippy::too_many_arguments)]
fn multiplayer_menu_system(
    mut roster: ResMut<PlayersRoster>,
    mut open: ResMut<MultiplayerMenuOpen>,
    pads: Query<(Entity, &bevy::input::gamepad::Gamepad)>,
    mut contexts: bevy_egui::EguiContexts,
) -> Result {
    if !open.0 {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let pad_count = pads.iter().count();
    let mut want_count: Option<usize> = None;
    let mut assignments: Vec<(PlayerId, PlayerInputSource)> = Vec::new();
    let mut close = false;
    bevy_egui::egui::Window::new("Multiplayer — M to close")
        .id("mtt_multiplayer_menu".into())
        .default_size([380.0, 300.0])
        .max_size([440.0, 420.0])
        .resizable(false)
        .show(ctx, |ui| {
            ui.small("Shared-screen couch: one keyboard + gamepads. The camera fits everyone.");
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Players:");
                for n in MIN_PLAYERS..=MAX_PLAYERS {
                    let selected = roster.count() == n;
                    if ui.selectable_label(selected, format!("{n}")).clicked() {
                        want_count = Some(n);
                    }
                }
            });
            ui.separator();
            for cfg in roster.active.iter() {
                let tint = PlayerColor::of(cfg.id).0;
                let (r, g, b) = (
                    (tint.to_srgba().red * 255.0) as u8,
                    (tint.to_srgba().green * 255.0) as u8,
                    (tint.to_srgba().blue * 255.0) as u8,
                );
                ui.horizontal(|ui| {
                    ui.label(
                        bevy_egui::egui::RichText::new(format!("● {}", cfg.name))
                            .strong()
                            .color(bevy_egui::egui::Color32::from_rgb(r, g, b)),
                    );
                    bevy_egui::egui::ComboBox::from_id_salt(format!("mtt_pad_{}", cfg.id.0))
                        .selected_text(cfg.input.label(pad_count))
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(
                                    cfg.input == PlayerInputSource::Keyboard,
                                    "Keyboard",
                                )
                                .clicked()
                            {
                                assignments.push((cfg.id, PlayerInputSource::Keyboard));
                            }
                            for n in 0..pad_count.max(1) {
                                let src = PlayerInputSource::Gamepad(n);
                                if ui
                                    .selectable_label(cfg.input == src, src.label(pad_count))
                                    .clicked()
                                {
                                    assignments.push((cfg.id, src));
                                }
                            }
                        });
                });
            }
            if pad_count == 0 {
                ui.small("No gamepads seen — plug pads in, then assign them here.");
            } else {
                ui.small(format!(
                    "{pad_count} pad{} connected.",
                    if pad_count == 1 { "" } else { "s" }
                ));
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.small_button("Close (M)").clicked() {
                    close = true;
                }
            });
        });
    if let Some(n) = want_count {
        roster.set_count(n);
    }
    for (id, src) in assignments {
        roster.assign(id, src);
    }
    if close {
        open.0 = false;
    }
    Ok(())
}

#[cfg(test)]
mod players_tests {
    use super::*;

    #[test]
    fn single_player_is_keyboard_alone() {
        let roster = PlayersRoster::default();
        assert_eq!(roster.count(), 1);
        assert_eq!(roster.keyboard_holder(), Some(PlayerId(0)));
    }

    #[test]
    fn keyboard_claim_is_exclusive() {
        let mut roster = PlayersRoster::default();
        roster.set_count(2);
        assert!(roster.assign(PlayerId(1), PlayerInputSource::Keyboard));
        // P1 stole it: P1 holds it, P2 fell back to a pad.
        assert_eq!(roster.keyboard_holder(), Some(PlayerId(1)));
        assert_eq!(roster.input_of(PlayerId(0)), PlayerInputSource::Gamepad(0));
    }

    #[test]
    fn unknown_player_assign_fails_quietly() {
        let mut roster = PlayersRoster::default();
        assert!(!roster.assign(PlayerId(3), PlayerInputSource::Keyboard));
    }

    #[test]
    fn roster_grows_and_shrinks_1_to_4() {
        let mut roster = PlayersRoster::default();
        roster.set_count(4);
        assert_eq!(roster.count(), 4);
        roster.set_count(99);
        assert_eq!(roster.count(), MAX_PLAYERS);
        roster.set_count(0);
        assert_eq!(roster.count(), MIN_PLAYERS);
        assert_eq!(roster.active[0].id, PlayerId(0));
    }

    #[test]
    fn save_owner_strings_match_bank_convention() {
        assert_eq!(PlayerId(0).save_owner(1), "profile_1:player_0");
        assert_eq!(PlayerId(2).save_owner(7), "profile_7:player_2");
    }

    #[test]
    fn spawn_ring_spreads_but_solo_stays_home() {
        assert_eq!(spawn_pos(0, 1), Vec2::ZERO);
        let a = spawn_pos(0, 2);
        let b = spawn_pos(1, 2);
        assert!(
            (a.distance(b) - 440.0).abs() < 1.0,
            "gap: {}",
            a.distance(b)
        );
        // 4-ring: neighbours ~311px apart, nobody at the origin.
        let pts: Vec<Vec2> = (0..4).map(|i| spawn_pos(i, 4)).collect();
        for p in &pts {
            assert!(p.length() > 100.0, "stacked: {p:?}");
        }
        assert!((pts[0].distance(pts[1]) - 311.0).abs() < 2.0);
    }

    #[test]
    fn shared_center_averages_and_empty_is_origin() {
        assert_eq!(shared_center(&[]), Vec2::ZERO);
        let c = shared_center(&[Vec2::new(0.0, 0.0), Vec2::new(100.0, 0.0)]);
        assert!((c - Vec2::new(50.0, 0.0)).length() < 1e-4);
    }

    #[test]
    fn shared_zoom_solo_is_base_and_spread_zooms_out() {
        assert!((shared_zoom_target(&[Vec2::ZERO]) - SHARED_ZOOM_BASE).abs() < 1e-6);
        let near = shared_zoom_target(&[Vec2::ZERO, Vec2::new(100.0, 0.0)]);
        let far = shared_zoom_target(&[Vec2::ZERO, Vec2::new(1000.0, 0.0)]);
        assert!(
            near > SHARED_ZOOM_BASE && far > near,
            "near {near} far {far}"
        );
        let huge = shared_zoom_target(&[Vec2::new(-5000.0, 0.0), Vec2::new(5000.0, 0.0)]);
        assert!((huge - SHARED_ZOOM_MAX).abs() < 1e-6, "zoom {huge}");
    }

    #[test]
    fn shared_zoom_step_eases_and_clamps() {
        let next = shared_zoom_step(SHARED_ZOOM_BASE, SHARED_ZOOM_MAX, 1.0 / 60.0);
        assert!(next > SHARED_ZOOM_BASE && next < SHARED_ZOOM_MAX);
        assert!((shared_zoom_step(2.0, 99.0, 99.0) - SHARED_ZOOM_MAX).abs() < 1e-6);
        assert!((shared_zoom_step(2.0, -99.0, 99.0) - SHARED_ZOOM_BASE).abs() < 1e-6);
        assert_eq!(shared_zoom_step(2.0, 3.0, 0.0), 2.0);
    }

    #[test]
    fn p1_tint_is_plain_white() {
        assert_eq!(PlayerColor::of(PlayerId(0)).0, Color::WHITE);
        assert_ne!(PlayerColor::of(PlayerId(1)).0, Color::WHITE);
    }
}
