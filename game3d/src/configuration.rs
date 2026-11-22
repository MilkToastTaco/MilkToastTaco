//! Session configuration menu and toggles for optional gameplay effects.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

#[derive(Resource)]
pub(crate) struct GameConfiguration {
    pub(crate) terrain_deformation_enabled: bool,
    pub(crate) tire_tracks_enabled: bool,
}

impl Default for GameConfiguration {
    fn default() -> Self {
        Self {
            terrain_deformation_enabled: true,
            tire_tracks_enabled: true,
        }
    }
}

#[derive(Resource, Default)]
pub(crate) struct ConfigurationMenu {
    pub(crate) open: bool,
}

pub(crate) struct ConfigurationPlugin;

impl Plugin for ConfigurationPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GameConfiguration>()
            .init_resource::<ConfigurationMenu>()
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_configuration_menu, configuration_menu).chain(),
            );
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
) {
    if !menu.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    egui::Window::new("Configuration (F3)")
        .id("mtt_game3d_configuration".into())
        .default_pos([24.0, 60.0])
        .default_width(510.0)
        .open(&mut menu.open)
        .show(ctx, |ui| {
            ui.label("These settings apply for the current game session.");
            ui.separator();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_min_width(110.0);
                    ui.label(egui::RichText::new("Terrain").strong());
                    ui.add_space(8.0);
                    ui.weak("More categories coming soon.");
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.heading("Terrain");
                    ui.checkbox(
                        &mut config.terrain_deformation_enabled,
                        "Enable Terrain Deformation while driving",
                    );
                    ui.checkbox(&mut config.tire_tracks_enabled, "Enable tire tracks");
                });
            });
        });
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
}
