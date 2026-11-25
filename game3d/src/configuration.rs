//! Session configuration menu and toggles for optional gameplay effects.

use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

#[derive(Resource)]
pub(crate) struct GameConfiguration {
    pub(crate) terrain_deformation_enabled: bool,
    pub(crate) tire_tracks_enabled: bool,
    pub(crate) fps_limit: u32,
}

impl Default for GameConfiguration {
    fn default() -> Self {
        Self {
            terrain_deformation_enabled: true,
            tire_tracks_enabled: true,
            fps_limit: 60,
        }
    }
}

#[derive(Default)]
struct FrameLimiterClock {
    fps_limit: Option<u32>,
    next_frame: Option<Instant>,
}

#[derive(Resource, Default)]
pub(crate) struct ConfigurationMenu {
    pub(crate) open: bool,
    category: ConfigurationCategory,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ConfigurationCategory {
    #[default]
    Terrain,
    SaveGames,
}

pub(crate) struct ConfigurationPlugin;

impl Plugin for ConfigurationPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GameConfiguration>()
            .init_resource::<ConfigurationMenu>()
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_configuration_menu, configuration_menu).chain(),
            )
            .add_systems(Last, apply_frame_limit);
    }
}

fn toggle_configuration_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut menu: ResMut<ConfigurationMenu>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if configuration_toggle_requested(&keys, typing) {
        menu.open = !menu.open;
    }
}

fn configuration_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool) -> bool {
    !typing && keys.just_pressed(KeyCode::F3)
}

fn configuration_menu(
    mut contexts: EguiContexts,
    mut menu: ResMut<ConfigurationMenu>,
    mut config: ResMut<GameConfiguration>,
    mut save_menu: ResMut<crate::save_system::SaveGameMenu>,
) {
    if !menu.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let mut is_open = menu.open;
    let mut category = menu.category;
    egui::Window::new("Configuration (F3)")
        .id("mtt_game3d_configuration".into())
        .default_pos([24.0, 60.0])
        .default_width(510.0)
        .open(&mut is_open)
        .show(ctx, |ui| {
            ui.label("Configuration options apply for the current game session.");
            ui.separator();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_min_width(110.0);
                    if ui
                        .selectable_label(category == ConfigurationCategory::Terrain, "Terrain")
                        .clicked()
                    {
                        category = ConfigurationCategory::Terrain;
                    }
                    if ui
                        .selectable_label(
                            category == ConfigurationCategory::SaveGames,
                            "Save Games",
                        )
                        .clicked()
                    {
                        category = ConfigurationCategory::SaveGames;
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    match category {
                        ConfigurationCategory::Terrain => {
                            ui.heading("Terrain");
                            ui.checkbox(
                                &mut config.terrain_deformation_enabled,
                                "Enable Terrain Deformation while driving",
                            );
                            ui.checkbox(&mut config.tire_tracks_enabled, "Enable tire tracks");
                            ui.add_space(12.0);
                            ui.heading("Performance");
                            ui.add(
                                egui::Slider::new(&mut config.fps_limit, 1..=100)
                                    .text("FPS limit")
                                    .integer(),
                            );
                            ui.weak(
                                "Limits the game to this frame rate for the current session.",
                            );
                        }
                        ConfigurationCategory::SaveGames => save_menu.draw(ui),
                    }
                });
            });
        });
    menu.open = is_open;
    menu.category = category;
}

fn apply_frame_limit(config: Res<GameConfiguration>, mut clock: Local<FrameLimiterClock>) {
    let fps_limit = config.fps_limit.clamp(1, 100);
    let frame_period = Duration::from_secs_f64(1.0 / f64::from(fps_limit));
    let now = Instant::now();

    if clock.fps_limit != Some(fps_limit) {
        clock.fps_limit = Some(fps_limit);
        clock.next_frame = Some(now);
    }

    if let Some(deadline) = clock.next_frame {
        if let Some(delay) = deadline.checked_duration_since(now) {
            std::thread::sleep(delay);
        }
        clock.next_frame = Some(next_frame_deadline(deadline, frame_period, Instant::now()));
    }
}

fn next_frame_deadline(deadline: Instant, frame_period: Duration, now: Instant) -> Instant {
    let next = deadline + frame_period;
    if next > now {
        next
    } else {
        now + frame_period
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_menu_uses_f3_without_toggling_while_typing() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyC);
        assert!(!configuration_toggle_requested(&keys, false));
        keys.reset_all();
        keys.press(KeyCode::F3);
        assert!(configuration_toggle_requested(&keys, false));
        assert!(!configuration_toggle_requested(&keys, true));
    }

    #[test]
    fn frame_limiter_skips_missed_deadlines_instead_of_catching_up() {
        let frame_period = Duration::from_millis(100);
        let deadline = Instant::now();

        assert_eq!(
            next_frame_deadline(deadline, frame_period, deadline),
            deadline + frame_period
        );
        assert_eq!(
            next_frame_deadline(deadline, frame_period, deadline + frame_period),
            deadline + frame_period + frame_period
        );
        assert_eq!(
            next_frame_deadline(deadline, frame_period, deadline + frame_period * 3),
            deadline + frame_period * 4
        );
    }
}
