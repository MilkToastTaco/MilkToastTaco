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

#[derive(Resource, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VehicleHandlingSettings {
    pub mode: HandlingMode,
    pub top_speed: f32,
    pub acceleration: f32,
    pub steering: f32,
    pub grip: f32,
    pub braking: f32,
    pub traction_control: bool,
    pub stability_assist: bool,
    pub abs: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandlingMode {
    Arcade,
    #[default]
    Advanced,
}

impl Default for VehicleHandlingSettings {
    fn default() -> Self {
        Self {
            mode: HandlingMode::Advanced,
            top_speed: 1.0,
            acceleration: 1.0,
            steering: 1.0,
            grip: 1.0,
            braking: 1.0,
            traction_control: true,
            stability_assist: true,
            abs: true,
        }
    }
}

impl VehicleHandlingSettings {
    fn normalize(&mut self) {
        for value in [
            &mut self.top_speed,
            &mut self.acceleration,
            &mut self.steering,
            &mut self.grip,
            &mut self.braking,
        ] {
            *value = if value.is_finite() {
                value.clamp(0.5, 1.5)
            } else {
                1.0
            };
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct UserSettings {
    #[serde(flatten)]
    hud: HudSettings,
    vehicle_handling: VehicleHandlingSettings,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            hud: HudSettings::default(),
            vehicle_handling: VehicleHandlingSettings::default(),
        }
    }
}

#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ConfigMenuOpen(pub bool);

#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ConfigCategory {
    #[default]
    Hud,
    VehicleHandling,
}

#[derive(Resource, Debug, Default)]
struct ConfigSaveStatus(Option<String>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ConfigPlugin;

impl Plugin for ConfigPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HudSettings>()
            .init_resource::<VehicleHandlingSettings>()
            .init_resource::<ConfigMenuOpen>()
            .init_resource::<ConfigSaveStatus>()
            .init_resource::<ConfigCategory>()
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

fn load_hud_settings(mut hud: ResMut<HudSettings>, mut handling: ResMut<VehicleHandlingSettings>) {
    let path = match settings_path() {
        Ok(path) => path,
        Err(error) => {
            warn!("Could not locate settings: {error}");
            return;
        }
    };
    match std::fs::read_to_string(path) {
        Ok(contents) => match serde_json::from_str::<UserSettings>(&contents) {
            Ok(mut loaded) => {
                loaded.hud.normalize();
                loaded.vehicle_handling.normalize();
                *hud = loaded.hud;
                *handling = loaded.vehicle_handling;
            }
            Err(error) => warn!("Could not parse settings: {error}"),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => warn!("Could not read settings: {error}"),
    }
}

fn save_user_settings(settings: &UserSettings) -> io::Result<()> {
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
    mut handling: ResMut<VehicleHandlingSettings>,
    mut open: ResMut<ConfigMenuOpen>,
    mut category: ResMut<ConfigCategory>,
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
                        if ui
                            .selectable_label(*category == ConfigCategory::Hud, "HUD")
                            .clicked()
                        {
                            *category = ConfigCategory::Hud;
                        }
                        if ui
                            .selectable_label(
                                *category == ConfigCategory::VehicleHandling,
                                "Vehicle Handling",
                            )
                            .clicked()
                        {
                            *category = ConfigCategory::VehicleHandling;
                        }
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        match *category {
                            ConfigCategory::Hud => {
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
                                        egui::Slider::new(&mut settings.scale, 0.75..=1.5)
                                            .text("HUD size"),
                                    )
                                    .changed();
                                if ui.button("Reset HUD to defaults").clicked() {
                                    settings.clone_from(&HudSettings::default());
                                    changed = true;
                                }
                            }
                            ConfigCategory::VehicleHandling => {
                                ui.heading("Vehicle Handling");
                                ui.label(
                                    "Choose how vehicles respond, then tune their shared feel.",
                                );
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.label("Driving model");
                                    egui::ComboBox::from_id_salt("mtt_handling_mode")
                                        .selected_text(match handling.mode {
                                            HandlingMode::Arcade => "Arcade",
                                            HandlingMode::Advanced => "Advanced",
                                        })
                                        .show_ui(ui, |ui| {
                                            changed |= ui
                                                .selectable_value(
                                                    &mut handling.mode,
                                                    HandlingMode::Arcade,
                                                    "Arcade",
                                                )
                                                .changed();
                                            changed |= ui
                                                .selectable_value(
                                                    &mut handling.mode,
                                                    HandlingMode::Advanced,
                                                    "Advanced",
                                                )
                                                .changed();
                                        });
                                });
                                if handling.mode == HandlingMode::Advanced {
                                    changed |= ui
                                        .checkbox(
                                            &mut handling.traction_control,
                                            "Traction control",
                                        )
                                        .changed();
                                    changed |= ui
                                        .checkbox(
                                            &mut handling.stability_assist,
                                            "Stability assist",
                                        )
                                        .changed();
                                    changed |= ui
                                        .checkbox(&mut handling.abs, "Anti-lock braking (ABS)")
                                        .changed();
                                    ui.separator();
                                }
                                changed |= ui
                                    .add(
                                        egui::Slider::new(&mut handling.top_speed, 0.5..=1.5)
                                            .text("Top speed"),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::Slider::new(&mut handling.acceleration, 0.5..=1.5)
                                            .text("Acceleration"),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::Slider::new(&mut handling.steering, 0.5..=1.5)
                                            .text("Steering response"),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::Slider::new(&mut handling.grip, 0.5..=1.5)
                                            .text("Tire grip"),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::Slider::new(&mut handling.braking, 0.5..=1.5)
                                            .text("Braking"),
                                    )
                                    .changed();
                                if ui.button("Reset handling to defaults").clicked() {
                                    handling.clone_from(&VehicleHandlingSettings::default());
                                    changed = true;
                                }
                            }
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
        handling.normalize();
        *pending_save = true;
    }
    if *pending_save && !ctx.input(|input| input.pointer.any_down()) {
        let user_settings = UserSettings {
            hud: settings.clone(),
            vehicle_handling: handling.clone(),
        };
        match save_user_settings(&user_settings) {
            Ok(()) => save_status.0 = Some("Settings saved.".to_string()),
            Err(error) => {
                save_status.0 = Some(format!("Could not save settings: {error}"));
                warn!("Could not save settings: {error}");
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

    #[test]
    fn legacy_hud_settings_load_with_default_vehicle_handling() {
        let settings: UserSettings =
            serde_json::from_str(r#"{"show_speedometer":false,"speed_unit":"mph"}"#)
                .expect("legacy HUD settings");
        assert!(!settings.hud.show_speedometer);
        assert_eq!(settings.hud.speed_unit, SpeedUnit::Mph);
        assert_eq!(
            settings.vehicle_handling,
            VehicleHandlingSettings::default()
        );
    }

    #[test]
    fn handling_settings_roundtrip_with_hud_preferences() {
        let original = UserSettings {
            hud: HudSettings {
                show_hotbar: false,
                ..default()
            },
            vehicle_handling: VehicleHandlingSettings {
                mode: HandlingMode::Arcade,
                top_speed: 1.2,
                acceleration: 0.8,
                steering: 1.1,
                grip: 0.9,
                braking: 1.3,
                traction_control: false,
                stability_assist: false,
                abs: false,
            },
        };
        let serialized = serde_json::to_string(&original).expect("serialize settings");
        let restored: UserSettings =
            serde_json::from_str(&serialized).expect("deserialize settings");
        assert_eq!(restored, original);
    }

    #[test]
    fn handling_settings_normalize_garbage_and_out_of_range_values() {
        let mut settings = VehicleHandlingSettings {
            top_speed: f32::INFINITY,
            acceleration: 0.1,
            steering: 2.0,
            ..default()
        };
        settings.normalize();
        assert_eq!(settings.top_speed, 1.0);
        assert_eq!(settings.acceleration, 0.5);
        assert_eq!(settings.steering, 1.5);
    }
}
