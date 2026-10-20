//! In-game configuration menu and persisted HUD preferences.

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::PathBuf;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeedUnit {
    #[default]
    Kmh,
    Mph,
}

impl SpeedUnit {
    pub fn from_kmh(self, kmh: f32) -> f32 {
        match self {
            Self::Kmh => kmh,
            Self::Mph => kmh * 0.621_371,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Kmh => "km/h",
            Self::Mph => "mph",
        }
    }
}

#[derive(Resource, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HudSettings {
    pub show_speedometer: bool,
    pub show_hotbar: bool,
    pub show_health: bool,
    pub show_controls: bool,
    pub speed_unit: SpeedUnit,
    pub scale: f32,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self {
            show_speedometer: true,
            show_hotbar: true,
            show_health: true,
            show_controls: true,
            speed_unit: SpeedUnit::Kmh,
            scale: 1.0,
        }
    }
}

impl HudSettings {
    fn normalize(&mut self) {
        self.scale = if self.scale.is_finite() {
            self.scale.clamp(0.75, 1.5)
        } else {
            1.0
        };
    }
}

#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ConfigMenuOpen(pub bool);

#[derive(Resource, Debug, Default)]
struct ConfigSaveStatus(Option<String>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ConfigPlugin;

impl Plugin for ConfigPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HudSettings>()
            .init_resource::<ConfigMenuOpen>()
            .init_resource::<ConfigSaveStatus>()
            .add_systems(Startup, load_hud_settings)
            .add_systems(EguiPrimaryContextPass, config_menu_system);
    }
}

fn settings_path() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| {
        std::env::var_os("USERPROFILE")
            .map(|home| PathBuf::from(home).join("AppData").join("Roaming"))
    });

    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));

    root.map(|path| path.join("MilkToastTaco").join("settings.json"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no user config directory found"))
}

fn load_hud_settings(mut settings: ResMut<HudSettings>) {
    let path = match settings_path() {
        Ok(path) => path,
        Err(error) => {
            warn!("Could not locate HUD settings: {error}");
            return;
        }
    };
    match std::fs::read_to_string(path) {
        Ok(contents) => match serde_json::from_str::<HudSettings>(&contents) {
            Ok(mut loaded) => {
                loaded.normalize();
                *settings = loaded;
            }
            Err(error) => warn!("Could not parse HUD settings: {error}"),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => warn!("Could not read HUD settings: {error}"),
    }
}

fn save_hud_settings(settings: &HudSettings) -> io::Result<()> {
    let path = settings_path()?;
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "settings path has no parent")
    })?;
    std::fs::create_dir_all(parent)?;
    let contents = serde_json::to_vec_pretty(settings)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    std::fs::write(path, contents)
}

fn config_menu_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut settings: ResMut<HudSettings>,
    mut open: ResMut<ConfigMenuOpen>,
    mut save_status: ResMut<ConfigSaveStatus>,
    mut pending_save: Local<bool>,
    mut contexts: EguiContexts,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    if keys.just_pressed(KeyCode::KeyC) && !ctx.text_edit_focused() {
        open.0 = !open.0;
    }

    let mut changed = false;
    if open.0 {
        egui::Window::new("Configuration")
            .id("mtt_config_menu".into())
            .default_size([560.0, 390.0])
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_min_width(110.0);
                        let _ = ui.selectable_label(true, "HUD");
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.heading("HUD");
                        ui.label("Customize the on-screen driving and player display.");
                        ui.separator();
                        changed |= ui
                            .checkbox(&mut settings.show_speedometer, "Show speedometer")
                            .changed();
                        changed |= ui
                            .checkbox(&mut settings.show_hotbar, "Show hotbar")
                            .changed();
                        changed |= ui
                            .checkbox(&mut settings.show_health, "Show player health")
                            .changed();
                        changed |= ui
                            .checkbox(&mut settings.show_controls, "Show control hints")
                            .changed();
                        ui.horizontal(|ui| {
                            ui.label("Speed units");
                            egui::ComboBox::from_id_salt("mtt_hud_speed_unit")
                                .selected_text(settings.speed_unit.label())
                                .show_ui(ui, |ui| {
                                    changed |= ui
                                        .selectable_value(
                                            &mut settings.speed_unit,
                                            SpeedUnit::Kmh,
                                            "Kilometres per hour",
                                        )
                                        .changed();
                                    changed |= ui
                                        .selectable_value(
                                            &mut settings.speed_unit,
                                            SpeedUnit::Mph,
                                            "Miles per hour",
                                        )
                                        .changed();
                                });
                        });
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut settings.scale, 0.75..=1.5).text("HUD size"),
                            )
                            .changed();
                        if ui.button("Reset HUD to defaults").clicked() {
                            settings.clone_from(&HudSettings::default());
                            changed = true;
                        }
                        if let Some(message) = &save_status.0 {
                            ui.separator();
                            ui.label(message);
                        } else {
                            ui.small("Changes save automatically.");
                        }
                    });
                });
            });
    }

    if changed {
        settings.normalize();
        *pending_save = true;
    }
    if *pending_save && !ctx.input(|input| input.pointer.any_down()) {
        match save_hud_settings(&settings) {
            Ok(()) => save_status.0 = Some("HUD settings saved.".to_string()),
            Err(error) => {
                save_status.0 = Some(format!("Could not save HUD settings: {error}"));
                warn!("Could not save HUD settings: {error}");
            }
        }
        *pending_save = false;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_units_convert_kilometres_per_hour() {
        assert_eq!(SpeedUnit::Kmh.from_kmh(100.0), 100.0);
        assert!((SpeedUnit::Mph.from_kmh(100.0) - 62.1371).abs() < 0.001);
    }

    #[test]
    fn settings_normalize_invalid_scale() {
        let mut settings = HudSettings {
            scale: f32::NAN,
            ..default()
        };
        settings.normalize();
        assert_eq!(settings.scale, 1.0);
        settings.scale = 2.0;
        settings.normalize();
        assert_eq!(settings.scale, 1.5);
    }
}
