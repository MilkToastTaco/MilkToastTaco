//! In-game configuration menu and persisted user settings.
//!
//! The `C` menu configures HUD, player art, vehicle handling, time, world
//! view, police dispatch, and named configuration presets:
//!
//! - **HUD** — what the overlay shows (speedometer, hotbar, health,
//!   control hints), the speed unit, and the HUD scale.
//! - **Player** — the on-foot character artwork.
//! - **Vehicle Handling** — the driving model (Arcade / Advanced) plus
//!   the shared handling sliders and the driver assists.
//! - **Time** — when the world starts, how fast a day passes, and whether
//!   the day/night cycle runs at all.
//! - **Dialogue** — how long police callout bubbles stay visible before fading.
//! - **Presets** — save, load, and delete named combinations of all settings.
//!
//! Settings live in an XML file in the user's config folder
//! (`%APPDATA%\MilkToastTaco\settings.xml` on Windows). The file is
//! hand-rolled (not serde) so it stays human-readable and forgiving: a
//! missing section or one bad value falls back to its default instead of
//! throwing the whole file away. The pre-XML `settings.json` is still
//! read once (and migrated) so nobody loses their setup.

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use crate::engine::engine_save_codec::xml_escape;
// The time preferences live with the clock (see `crate::day_cycle`) so the
// two never disagree about what "start time" means.
use crate::day_cycle::TimeSettings;
// The view-distance preferences live with the culler (see `crate::culling`).
use crate::culling::{CullingSettings, MAX_LOD_DISTANCE, MIN_LOD_DISTANCE};
use crate::item_system::item_gun::MachineGunSettings;
use crate::police::{DialogueSettings, PoliceSettings};

#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PlayerCustomizationSettings {
    pub art: PlayerArt,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PlayerArt {
    #[default]
    Small1,
    Small2,
}

impl PlayerArt {
    pub fn label(self) -> &'static str {
        match self {
            Self::Small1 => "Small 1",
            Self::Small2 => "Small 2",
        }
    }

    pub fn asset_path(self) -> &'static str {
        match self {
            Self::Small1 => crate::walk::WALKER_FILE,
            Self::Small2 => "2D/characters/cute_little_player_guy_small2.png",
        }
    }

    fn from_setting(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "small1" => Some(Self::Small1),
            "small2" => Some(Self::Small2),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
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

    // Parse a unit name from the settings file (`kmh` / `mph`).
    pub fn from_setting(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "kmh" | "km/h" | "kph" => Some(Self::Kmh),
            "mph" | "mi/h" => Some(Self::Mph),
            _ => None,
        }
    }
}

#[derive(Resource, Debug, Clone, PartialEq)]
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

#[derive(Resource, Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct VehicleHandlingSettings {
    pub mode: HandlingMode,
    pub top_speed: f32,
    pub acceleration: f32,
    pub steering: f32,
    pub grip: f32,
    pub braking: f32,
    pub coasting_deceleration: f32,
    pub traction_control: bool,
    pub stability_assist: bool,
    pub abs: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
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
            coasting_deceleration: 1.0,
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
            &mut self.coasting_deceleration,
        ] {
            *value = if value.is_finite() {
                value.clamp(0.5, 1.5)
            } else {
                1.0
            };
        }
    }
}

// Everything the game remembers between launches.
#[derive(Debug, Clone, PartialEq, Default)]
struct UserSettings {
    hud: HudSettings,
    player: PlayerCustomizationSettings,
    vehicle_handling: VehicleHandlingSettings,
    time: TimeSettings,
    view: CullingSettings,
    police: PoliceSettings,
    dialogue: DialogueSettings,
    machine_gun: MachineGunSettings,
}

#[derive(Resource, Debug, Default)]
struct ConfigPresets {
    entries: BTreeMap<String, UserSettings>,
    selected: Option<String>,
    name: String,
    status: Option<String>,
}

// The pre-XML on-disk format. Read once (and migrated into the XML file)
// so an existing setup survives the switch. Flat HUD fields + a nested
// `vehicle_handling` object — exactly what the old writer produced.
#[derive(Deserialize, Default)]
struct LegacyJsonSettings {
    show_speedometer: Option<bool>,
    show_hotbar: Option<bool>,
    show_health: Option<bool>,
    show_controls: Option<bool>,
    speed_unit: Option<SpeedUnit>,
    scale: Option<f32>,
    vehicle_handling: Option<VehicleHandlingSettings>,
}

#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ConfigMenuOpen(pub bool);

#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ConfigCategory {
    #[default]
    Hud,
    Player,
    VehicleHandling,
    Time,
    View,
    Police,
    Dialogue,
    Weapons,
}

#[derive(Resource, Debug, Default)]
struct ConfigSaveStatus(Option<String>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ConfigPlugin;

impl Plugin for ConfigPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HudSettings>()
            .init_resource::<PlayerCustomizationSettings>()
            .init_resource::<VehicleHandlingSettings>()
            .init_resource::<TimeSettings>()
            .init_resource::<CullingSettings>()
            .init_resource::<PoliceSettings>()
            .init_resource::<DialogueSettings>()
            .init_resource::<MachineGunSettings>()
            .init_resource::<ConfigMenuOpen>()
            .init_resource::<ConfigSaveStatus>()
            .init_resource::<ConfigPresets>()
            .init_resource::<ConfigCategory>()
            .add_systems(Startup, load_user_settings)
            .add_systems(EguiPrimaryContextPass, config_menu_system);
    }
}

// --- settings file location -------------------------------------------------

// The user's config folder (`%APPDATA%\MilkToastTaco` on Windows).
fn settings_dir() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| {
        std::env::var_os("USERPROFILE")
            .map(|home| PathBuf::from(home).join("AppData").join("Roaming"))
    });

    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));

    root.map(|path| path.join("MilkToastTaco"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no user config directory found"))
}

// The current settings file (XML).
fn settings_path() -> io::Result<PathBuf> {
    Ok(settings_dir()?.join("settings.xml"))
}

// The pre-XML settings file — read once, then left alone.
fn legacy_settings_path() -> io::Result<PathBuf> {
    Ok(settings_dir()?.join("settings.json"))
}

// --- load / save ------------------------------------------------------------

fn load_user_settings(
    mut hud: ResMut<HudSettings>,
    mut player: ResMut<PlayerCustomizationSettings>,
    mut handling: ResMut<VehicleHandlingSettings>,
    mut time: ResMut<TimeSettings>,
    mut view: ResMut<CullingSettings>,
    mut police: ResMut<PoliceSettings>,
    mut dialogue: ResMut<DialogueSettings>,
    mut machine_gun: ResMut<MachineGunSettings>,
    mut presets: ResMut<ConfigPresets>,
) {
    match load_configuration_presets() {
        Ok(loaded) => presets.entries = loaded,
        Err(error) => warn!("Could not load configuration presets: {error}"),
    }
    let path = match settings_path() {
        Ok(path) => path,
        Err(error) => {
            warn!("Could not locate settings: {error}");
            return;
        }
    };
    // 1) The XML file (the current format).
    if let Ok(contents) = std::fs::read_to_string(&path) {
        match settings_from_xml(&contents) {
            Some(mut loaded) => {
                loaded.normalize();
                *hud = loaded.hud;
                *player = loaded.player;
                *handling = loaded.vehicle_handling;
                *time = loaded.time;
                *view = loaded.view;
                *police = loaded.police;
                *dialogue = loaded.dialogue;
                *machine_gun = loaded.machine_gun;
                return;
            }
            None => warn!("Could not parse settings file: {}", path.display()),
        }
    }
    // 2) The legacy JSON file (migrated on the next save).
    let legacy = match legacy_settings_path() {
        Ok(path) => path,
        Err(_) => return,
    };
    let Ok(contents) = std::fs::read_to_string(&legacy) else {
        return;
    };
    match serde_json::from_str::<LegacyJsonSettings>(&contents) {
        Ok(parsed) => {
            let mut loaded = UserSettings {
                hud: HudSettings {
                    show_speedometer: parsed.show_speedometer.unwrap_or(true),
                    show_hotbar: parsed.show_hotbar.unwrap_or(true),
                    show_health: parsed.show_health.unwrap_or(true),
                    show_controls: parsed.show_controls.unwrap_or(true),
                    speed_unit: parsed.speed_unit.unwrap_or_default(),
                    scale: parsed.scale.unwrap_or(1.0),
                },
                player: PlayerCustomizationSettings::default(),
                vehicle_handling: parsed.vehicle_handling.unwrap_or_default(),
                time: TimeSettings::default(),
                view: CullingSettings::default(),
                police: PoliceSettings::default(),
                dialogue: DialogueSettings::default(),
                machine_gun: MachineGunSettings::default(),
            };
            loaded.normalize();
            *hud = loaded.hud;
            *player = loaded.player;
            *handling = loaded.vehicle_handling;
            *time = loaded.time;
            *view = loaded.view;
            *police = loaded.police;
            *dialogue = loaded.dialogue;
            *machine_gun = loaded.machine_gun;
            bevy::log::info!(
                "Migrated legacy settings from {} — the new file is settings.xml",
                legacy.display()
            );
        }
        Err(error) => warn!("Could not parse legacy settings: {error}"),
    }
}

// Keep every section inside its valid range (bad values fall back).
impl UserSettings {
    fn normalize(&mut self) {
        self.hud.normalize();
        self.vehicle_handling.normalize();
        self.time.normalize();
        self.view.normalize();
        self.machine_gun.normalize();
        self.police.normalize();
        self.dialogue.normalize();
    }
}

fn save_user_settings(settings: &UserSettings) -> io::Result<()> {
    let path = settings_path()?;
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "settings path has no parent")
    })?;
    std::fs::create_dir_all(parent)?;
    std::fs::write(path, settings_to_xml(settings))
}

fn presets_path() -> io::Result<PathBuf> {
    Ok(settings_dir()?.join("configuration_presets.xml"))
}

fn load_configuration_presets() -> io::Result<BTreeMap<String, UserSettings>> {
    let path = presets_path()?;
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error),
    };
    configuration_presets_from_xml(&contents).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "configuration presets XML has an invalid root or structure",
        )
    })
}

fn save_configuration_presets(presets: &BTreeMap<String, UserSettings>) -> io::Result<()> {
    let path = presets_path()?;
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "configuration presets path has no parent",
        )
    })?;
    std::fs::create_dir_all(parent)?;
    std::fs::write(path, configuration_presets_to_xml(presets))
}

// --- XML format -------------------------------------------------------------

// The settings file, in full:
//
//   <settings version="1">
//     <hud show_speedometer="true" show_hotbar="true" show_health="true"
//          show_controls="true" speed_unit="kmh" scale="1.0" />
//     <player art="small1" />
//     <vehicle_handling mode="advanced" top_speed="1.0" acceleration="1.0"
//          steering="1.0" grip="1.0" braking="1.0"
//          coasting_deceleration="1.0" traction_control="true"
//          stability_assist="true" abs="true" />
//     <time start_hour="10" day_minutes="6" auto_cycle="true" />
//     <view cull_distant="true" view_distance="3000" />
//     <police automatic_spawning="false" show_radar="true" radar_sweep_seconds="5.0"
//         radar_range="1200" />
//     <dialogue fade_delay_seconds="3.0" />
//     <machine_gun infinite_ammo="false" ammo_capacity="240"
//          shots_before_overheat="40" overheat_cooldown="2.0" />
//   </settings>
//
// Hand-rolled so the file stays readable (and editable) by hand, and so
// one broken value never costs the player the whole file.
fn settings_to_xml(settings: &UserSettings) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!-- Milk Toast Taco settings. Safe to edit by hand: any value you\n\
         \x20    leave out (or get wrong) falls back to its default. -->\n\
         <settings version=\"1\">\n{}\
         </settings>\n",
        settings_sections_to_xml(settings)
    )
}

fn settings_sections_to_xml(settings: &UserSettings) -> String {
    let hud = &settings.hud;
    let player = settings.player;
    let handling = &settings.vehicle_handling;
    let time = &settings.time;
    let view = &settings.view;
    let police = &settings.police;
    let dialogue = &settings.dialogue;
    let machine_gun = &settings.machine_gun;
    format!(
        "  <hud show_speedometer=\"{}\" show_hotbar=\"{}\" show_health=\"{}\" show_controls=\"{}\" speed_unit=\"{}\" scale=\"{}\" />\n\
         \x20 <player art=\"{}\" />\n\
         \x20 <vehicle_handling mode=\"{}\" top_speed=\"{}\" acceleration=\"{}\" steering=\"{}\" grip=\"{}\" braking=\"{}\" coasting_deceleration=\"{}\" traction_control=\"{}\" stability_assist=\"{}\" abs=\"{}\" />\n\
         \x20 <time start_hour=\"{}\" day_minutes=\"{}\" auto_cycle=\"{}\" />\n\
         \x20 <view cull_distant=\"{}\" view_distance=\"{}\" />\n\
         \x20 <police automatic_spawning=\"{}\" show_radar=\"{}\" radar_sweep_seconds=\"{}\" radar_range=\"{}\" />\n\
         \x20 <dialogue fade_delay_seconds=\"{}\" />\n\
         \x20 <machine_gun infinite_ammo=\"{}\" ammo_capacity=\"{}\" shots_before_overheat=\"{}\" overheat_cooldown=\"{}\" />\n",
        hud.show_speedometer,
        hud.show_hotbar,
        hud.show_health,
        hud.show_controls,
        match hud.speed_unit {
            SpeedUnit::Kmh => "kmh",
            SpeedUnit::Mph => "mph",
        },
        hud.scale,
        match player.art {
            PlayerArt::Small1 => "small1",
            PlayerArt::Small2 => "small2",
        },
        match handling.mode {
            HandlingMode::Arcade => "arcade",
            HandlingMode::Advanced => "advanced",
        },
        handling.top_speed,
        handling.acceleration,
        handling.steering,
        handling.grip,
        handling.braking,
        handling.coasting_deceleration,
        handling.traction_control,
        handling.stability_assist,
        handling.abs,
        time.start_hour,
        time.day_minutes,
        time.auto_cycle,
        view.enabled,
        view.lod_distance,
        police.automatic_spawning,
        police.show_radar,
        police.radar_sweep_seconds,
        police.radar_range,
        dialogue.fade_delay_seconds,
        machine_gun.infinite_ammo,
        machine_gun.ammo_capacity,
        machine_gun.shots_before_overheat,
        machine_gun.overheat_cooldown,
    )
}

fn configuration_presets_to_xml(presets: &BTreeMap<String, UserSettings>) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!-- Saved configurations for Milk Toast Taco. -->\n\
         <configuration_presets version=\"1\">\n",
    );
    for (name, settings) in presets {
        xml.push_str(&format!(
            "  <preset name=\"{}\">\n    <settings version=\"1\">\n{}    </settings>\n  </preset>\n",
            xml_escape(name),
            settings_sections_to_xml(settings)
                .lines()
                .map(|line| format!("  {line}\n"))
                .collect::<String>()
        ));
    }
    xml.push_str("</configuration_presets>\n");
    xml
}

fn configuration_presets_from_xml(xml: &str) -> Option<BTreeMap<String, UserSettings>> {
    let document = roxmltree::Document::parse(xml).ok()?;
    let root = document.root_element();
    if !root.has_tag_name("configuration_presets") {
        return None;
    }
    let mut presets = BTreeMap::new();
    for preset in root.children().filter(|node| node.has_tag_name("preset")) {
        let Some(name) = preset.attribute("name").map(str::trim) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let Some(settings_node) = preset.children().find(|node| node.has_tag_name("settings"))
        else {
            continue;
        };
        let mut settings = settings_from_node(settings_node);
        settings.normalize();
        presets.insert(name.to_string(), settings);
    }
    Some(presets)
}

// Read the XML settings back. `None` when the file is not a settings
// document at all (the caller then falls back to defaults / legacy).
fn settings_from_xml(xml: &str) -> Option<UserSettings> {
    let document = roxmltree::Document::parse(xml).ok()?;
    let root = document.root_element();
    if root.tag_name().name() != "settings" {
        warn!(
            "settings: unexpected root <{}> — ignoring the file",
            root.tag_name().name()
        );
        return None;
    }
    Some(settings_from_node(root))
}

fn settings_from_node(root: roxmltree::Node) -> UserSettings {
    let mut settings = UserSettings::default();
    if let Some(node) = root.children().find(|n| n.has_tag_name("hud")) {
        let mut hud = HudSettings::default();
        hud.show_speedometer = attr_bool(node, "show_speedometer", hud.show_speedometer);
        hud.show_hotbar = attr_bool(node, "show_hotbar", hud.show_hotbar);
        hud.show_health = attr_bool(node, "show_health", hud.show_health);
        hud.show_controls = attr_bool(node, "show_controls", hud.show_controls);
        hud.speed_unit = attr_string(node, "speed_unit")
            .and_then(|raw| SpeedUnit::from_setting(&raw))
            .unwrap_or(hud.speed_unit);
        hud.scale = attr_f32(node, "scale", hud.scale);
        settings.hud = hud;
    }
    if let Some(node) = root.children().find(|n| n.has_tag_name("player")) {
        settings.player.art = attr_string(node, "art")
            .and_then(|raw| PlayerArt::from_setting(&raw))
            .unwrap_or_default();
    }
    if let Some(node) = root.children().find(|n| n.has_tag_name("vehicle_handling")) {
        let mut handling = VehicleHandlingSettings::default();
        handling.mode = attr_string(node, "mode")
            .and_then(|raw| match raw.trim().to_ascii_lowercase().as_str() {
                "arcade" => Some(HandlingMode::Arcade),
                "advanced" => Some(HandlingMode::Advanced),
                _ => None,
            })
            .unwrap_or(handling.mode);
        handling.top_speed = attr_f32(node, "top_speed", handling.top_speed);
        handling.acceleration = attr_f32(node, "acceleration", handling.acceleration);
        handling.steering = attr_f32(node, "steering", handling.steering);
        handling.grip = attr_f32(node, "grip", handling.grip);
        handling.braking = attr_f32(node, "braking", handling.braking);
        handling.coasting_deceleration = attr_f32(
            node,
            "coasting_deceleration",
            handling.coasting_deceleration,
        );
        handling.traction_control = attr_bool(node, "traction_control", handling.traction_control);
        handling.stability_assist = attr_bool(node, "stability_assist", handling.stability_assist);
        handling.abs = attr_bool(node, "abs", handling.abs);
        settings.vehicle_handling = handling;
    }
    if let Some(node) = root.children().find(|n| n.has_tag_name("time")) {
        let mut time = TimeSettings::default();
        time.start_hour = attr_f32(node, "start_hour", time.start_hour);
        time.day_minutes = attr_f32(node, "day_minutes", time.day_minutes);
        time.auto_cycle = attr_bool(node, "auto_cycle", time.auto_cycle);
        settings.time = time;
    }
    if let Some(node) = root.children().find(|n| n.has_tag_name("view")) {
        let mut view = CullingSettings::default();
        view.enabled = attr_bool(node, "cull_distant", view.enabled);
        view.lod_distance = attr_f32(node, "view_distance", view.lod_distance);
        settings.view = view;
    }
    if let Some(node) = root.children().find(|n| n.has_tag_name("police")) {
        settings.police.automatic_spawning = attr_bool(
            node,
            "automatic_spawning",
            settings.police.automatic_spawning,
        );
        settings.police.show_radar = attr_bool(node, "show_radar", settings.police.show_radar);
        settings.police.radar_sweep_seconds = attr_f32(
            node,
            "radar_sweep_seconds",
            settings.police.radar_sweep_seconds,
        );
        settings.police.radar_range =
            attr_f32(node, "radar_range", settings.police.radar_range);
    }
    if let Some(node) = root.children().find(|n| n.has_tag_name("dialogue")) {
        settings.dialogue.fade_delay_seconds = attr_f32(
            node,
            "fade_delay_seconds",
            settings.dialogue.fade_delay_seconds,
        );
    }
    if let Some(node) = root.children().find(|n| n.has_tag_name("machine_gun")) {
        settings.machine_gun.infinite_ammo =
            attr_bool(node, "infinite_ammo", settings.machine_gun.infinite_ammo);
        settings.machine_gun.ammo_capacity =
            attr_u32(node, "ammo_capacity", settings.machine_gun.ammo_capacity);
        settings.machine_gun.shots_before_overheat = attr_u32(
            node,
            "shots_before_overheat",
            settings.machine_gun.shots_before_overheat,
        );
        settings.machine_gun.overheat_cooldown = attr_f32(
            node,
            "overheat_cooldown",
            settings.machine_gun.overheat_cooldown,
        );
    }
    settings
}

// Lenient attribute readers: a missing or unusable value keeps the
// default (and says so in the log) instead of failing the whole file.
fn attr_bool(node: roxmltree::Node, name: &str, fallback: bool) -> bool {
    let Some(raw) = node.attribute(name) else {
        return fallback;
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => true,
        "false" | "0" | "no" | "off" => false,
        other => {
            warn!("settings: '{other}' is not a yes/no value for '{name}' — using the default");
            fallback
        }
    }
}

fn attr_f32(node: roxmltree::Node, name: &str, fallback: f32) -> f32 {
    let Some(raw) = node.attribute(name) else {
        return fallback;
    };
    match raw.trim().parse::<f32>() {
        Ok(value) if value.is_finite() => value,
        _ => {
            warn!("settings: '{raw}' is not a number for '{name}' — using the default");
            fallback
        }
    }
}

fn attr_u32(node: roxmltree::Node, name: &str, fallback: u32) -> u32 {
    let Some(raw) = node.attribute(name) else {
        return fallback;
    };
    match raw.trim().parse::<u32>() {
        Ok(value) => value,
        _ => {
            warn!("settings: '{raw}' is not a positive integer for '{name}' — using the default");
            fallback
        }
    }
}

fn attr_string(node: roxmltree::Node, name: &str) -> Option<String> {
    node.attribute(name).map(|raw| raw.trim().to_string())
}

// --- the menu ---------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn config_menu_system(
    keys: Res<ButtonInput<KeyCode>>,
    mut settings: ResMut<HudSettings>,
    mut player: ResMut<PlayerCustomizationSettings>,
    mut handling: ResMut<VehicleHandlingSettings>,
    mut time: ResMut<TimeSettings>,
    mut view: ResMut<CullingSettings>,
    mut police: ResMut<PoliceSettings>,
    mut dialogue: ResMut<DialogueSettings>,
    mut machine_gun: ResMut<MachineGunSettings>,
    mut open: ResMut<ConfigMenuOpen>,
    mut category: ResMut<ConfigCategory>,
    mut save_status: ResMut<ConfigSaveStatus>,
    mut presets: ResMut<ConfigPresets>,
    mut pending_save: Local<bool>,
    mut contexts: EguiContexts,
    mut clock: Option<ResMut<crate::day_cycle::TimeOfDay>>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    if keys.just_pressed(KeyCode::KeyC) && !ctx.text_edit_focused() {
        open.0 = !open.0;
    }

    let mut changed = false;
    let active_settings = UserSettings {
        hud: settings.clone(),
        player: *player,
        vehicle_handling: handling.clone(),
        time: *time,
        view: view.clone(),
        police: police.clone(),
        dialogue: *dialogue,
        machine_gun: *machine_gun,
    };
    let preset_names = presets.entries.keys().cloned().collect::<Vec<_>>();
    if open.0 {
        egui::Window::new("Configuration")
            .id("mtt_config_menu".into())
            .default_size([560.0, 430.0])
            .resizable(false)
            .show(ctx, |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label("Preset");
                        egui::ComboBox::from_id_salt("mtt_config_preset")
                            .selected_text(presets.selected.as_deref().unwrap_or("Select preset"))
                            .show_ui(ui, |ui| {
                                for name in &preset_names {
                                    ui.selectable_value(
                                        &mut presets.selected,
                                        Some(name.clone()),
                                        name,
                                    );
                                }
                            });
                        let selected_exists = presets
                            .selected
                            .as_ref()
                            .is_some_and(|name| presets.entries.contains_key(name));
                        if ui
                            .add_enabled(selected_exists, egui::Button::new("Load"))
                            .clicked()
                        {
                            if let Some(loaded) = presets
                                .selected
                                .as_ref()
                                .and_then(|name| presets.entries.get(name))
                                .cloned()
                            {
                                *settings = loaded.hud;
                                *player = loaded.player;
                                *handling = loaded.vehicle_handling;
                                *time = loaded.time;
                                *view = loaded.view;
                                *police = loaded.police;
                                *dialogue = loaded.dialogue;
                                *machine_gun = loaded.machine_gun;
                                changed = true;
                                presets.status = Some("Configuration preset loaded.".to_string());
                            }
                        }
                        ui.separator();
                        ui.add(
                            egui::TextEdit::singleline(&mut presets.name)
                                .hint_text("Preset name")
                                .desired_width(110.0),
                        );
                        if ui.button("Save").clicked() {
                            let name = presets.name.trim().to_string();
                            if name.is_empty() {
                                presets.status = Some("Enter a name for the preset.".to_string());
                            } else if name.chars().any(char::is_control) {
                                presets.status = Some(
                                    "Preset names can't contain control characters.".to_string(),
                                );
                            } else if name.chars().count() > 32 {
                                presets.status =
                                    Some("Preset names must be 32 characters or fewer.".to_string());
                            } else {
                                let mut updated = presets.entries.clone();
                                updated.insert(name.clone(), active_settings.clone());
                                match save_configuration_presets(&updated) {
                                    Ok(()) => {
                                        presets.entries = updated;
                                        presets.selected = Some(name.clone());
                                        presets.status =
                                            Some(format!("Saved preset \"{name}\"."));
                                    }
                                    Err(error) => {
                                        presets.status =
                                            Some(format!("Could not save preset: {error}"));
                                        warn!("Could not save configuration preset: {error}");
                                    }
                                }
                            }
                        }
                        if ui
                            .add_enabled(selected_exists, egui::Button::new("Delete"))
                            .clicked()
                        {
                            if let Some(name) = presets.selected.clone() {
                                let mut updated = presets.entries.clone();
                                updated.remove(&name);
                                match save_configuration_presets(&updated) {
                                    Ok(()) => {
                                        presets.entries = updated;
                                        presets.selected = None;
                                        presets.status =
                                            Some(format!("Deleted preset \"{name}\"."));
                                    }
                                    Err(error) => {
                                        presets.status =
                                            Some(format!("Could not delete preset: {error}"));
                                        warn!("Could not delete configuration preset: {error}");
                                    }
                                }
                            }
                        }
                    });
                    if let Some(message) = &presets.status {
                        ui.small(message);
                    }
                    ui.separator();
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
                            .selectable_label(*category == ConfigCategory::Player, "Player")
                            .clicked()
                        {
                            *category = ConfigCategory::Player;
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
                        if ui
                            .selectable_label(*category == ConfigCategory::Time, "Time")
                            .clicked()
                        {
                            *category = ConfigCategory::Time;
                        }
                        if ui
                            .selectable_label(*category == ConfigCategory::View, "View")
                            .clicked()
                        {
                            *category = ConfigCategory::View;
                        }
                        if ui
                            .selectable_label(*category == ConfigCategory::Police, "Police")
                            .clicked()
                        {
                            *category = ConfigCategory::Police;
                        }
                        if ui
                            .selectable_label(
                                *category == ConfigCategory::Dialogue,
                                "Dialogue",
                            )
                            .clicked()
                        {
                            *category = ConfigCategory::Dialogue;
                        }
                        if ui
                            .selectable_label(*category == ConfigCategory::Weapons, "Weapons")
                            .clicked()
                        {
                            *category = ConfigCategory::Weapons;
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
                            ConfigCategory::Player => {
                                ui.heading("Player");
                                ui.label("Choose the artwork used by every on-foot player.");
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.label("Character art");
                                    egui::ComboBox::from_id_salt("mtt_player_art")
                                        .selected_text(player.art.label())
                                        .show_ui(ui, |ui| {
                                            changed |= ui
                                                .selectable_value(
                                                    &mut player.art,
                                                    PlayerArt::Small1,
                                                    PlayerArt::Small1.label(),
                                                )
                                                .changed();
                                            changed |= ui
                                                .selectable_value(
                                                    &mut player.art,
                                                    PlayerArt::Small2,
                                                    PlayerArt::Small2.label(),
                                                )
                                                .changed();
                                        });
                                });
                                if ui.button("Reset player art to default").clicked() {
                                    player.art = PlayerArt::default();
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
                                changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut handling.coasting_deceleration,
                                            0.5..=1.5,
                                        )
                                        .text("Coasting deceleration"),
                                    )
                                    .changed();
                                if ui.button("Reset handling to defaults").clicked() {
                                    handling.clone_from(&VehicleHandlingSettings::default());
                                    changed = true;
                                }
                            }
                            ConfigCategory::Time => {
                                ui.heading("Time");
                                ui.label("Set when the world starts and how fast a day passes.");
                                ui.separator();
                                // Start time (0-24 h). The label shows the
                                // clock face, the slider is in hours.
                                let mut start = time.start_hour;
                                let start_label = crate::day_cycle::clock_label(start);
                                if ui
                                    .add(
                                        egui::Slider::new(&mut start, 0.0..=24.0)
                                            .text("Start time")
                                            .custom_formatter(|value, _| {
                                                crate::day_cycle::clock_label(value as f32)
                                            }),
                                    )
                                    .changed()
                                {
                                    time.start_hour = crate::day_cycle::wrap_time(start);
                                    changed = true;
                                }
                                ui.small(format!("World opens at {start_label}."));
                                // Day length: real minutes for a full 24h.
                                let mut minutes = time.day_minutes;
                                if ui
                                    .add(
                                        egui::Slider::new(&mut minutes, 1.0..=120.0)
                                            .text("Minutes per in-game day"),
                                    )
                                    .changed()
                                {
                                    time.day_minutes = minutes;
                                    changed = true;
                                }
                                changed |= ui
                                    .checkbox(&mut time.auto_cycle, "Run the day/night cycle")
                                    .changed();
                                ui.separator();
                                // Live clock readout + a shortcut to the
                                // configured start time (handy for testing
                                // night driving without waiting for dusk).
                                if let Some(clock) = clock.as_ref() {
                                    ui.label(format!(
                                        "World time: {}",
                                        crate::day_cycle::clock_label(clock.time_hours)
                                    ));
                                }
                                if ui.button("Jump to start time").clicked() {
                                    if let Some(clock) = clock.as_mut() {
                                        clock.time_hours = crate::day_cycle::wrap_time(time.start_hour);
                                        changed = true;
                                    }
                                }
                                if ui.button("Reset time to defaults").clicked() {
                                    time.clone_from(&TimeSettings::default());
                                    changed = true;
                                }
                            }
                            ConfigCategory::View => {
                                ui.heading("View");
                                ui.label("How much of the world the game draws around you.");
                                ui.separator();
                                changed |= ui
                                    .checkbox(&mut view.enabled, "Hide very distant objects")
                                    .changed();
                                let mut distance = view.lod_distance;
                                if ui
                                    .add(
                                        egui::Slider::new(
                                            &mut distance,
                                            MIN_LOD_DISTANCE..=MAX_LOD_DISTANCE,
                                        )
                                        .text("View distance"),
                                    )
                                    .changed()
                                {
                                    view.lod_distance = distance;
                                    changed = true;
                                }
                                ui.small(format!(
                                    "Objects further than {:.0} map units from the camera stop drawing.",
                                    view.lod_distance
                                ));
                                ui.small(
                                    "Lower is faster on big maps; higher shows more of the world.",
                                );
                                if ui.button("Reset view to defaults").clicked() {
                                    view.clone_from(&CullingSettings::default());
                                    changed = true;
                                }
                            }
                            ConfigCategory::Police => {
                                ui.heading("Police");
                                ui.label("Configure wanted-player police dispatch.");
                                ui.separator();
                                changed |= ui.checkbox(
                                    &mut police.automatic_spawning,
                                    "Automatically dispatch officers",
                                ).changed();
                                ui.small(
                                    "Higher wanted levels call in larger teams, including shield officers and SWAT.",
                                );
                                changed |= ui
                                    .checkbox(&mut police.show_radar, "Show police radar")
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut police.radar_sweep_seconds,
                                            1.0..=20.0,
                                        )
                                        .text("Radar sweep duration (seconds)"),
                                    )
                                    .changed();
                                ui.small("Shorter sweeps rotate the radar beam faster.");
                                changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut police.radar_range,
                                            250.0..=5000.0,
                                        )
                                        .text("Radar detection range"),
                                    )
                                    .changed();
                                ui.small("Range is measured in world units.");
                            }
                            ConfigCategory::Dialogue => {
                                ui.heading("Dialogue");
                                ui.label("Configure police callouts when shots are fired nearby.");
                                ui.separator();
                                changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut dialogue.fade_delay_seconds,
                                            0.5..=15.0,
                                        )
                                        .text("Seconds before bubble fades"),
                                    )
                                    .changed();
                                ui.small("After this delay, the bubble fades out over 0.75 seconds.");
                                if ui.button("Reset dialogue settings to defaults").clicked() {
                                    *dialogue = DialogueSettings::default();
                                    changed = true;
                                }
                            }
                            ConfigCategory::Weapons => {
                                ui.heading("Weapons");
                                ui.label("Tune player machine-gun ammunition and overheating.");
                                ui.separator();
                                changed |= ui
                                    .checkbox(&mut machine_gun.infinite_ammo, "Infinite ammo")
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut machine_gun.ammo_capacity,
                                            1..=1200,
                                        )
                                        .text("Ammo capacity"),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut machine_gun.shots_before_overheat,
                                            1..=100,
                                        )
                                        .text("Shots before overheat"),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::Slider::new(
                                            &mut machine_gun.overheat_cooldown,
                                            0.5..=10.0,
                                        )
                                        .text("Overheat cooldown (seconds)"),
                                    )
                                    .changed();
                                if ui.button("Reset weapon settings to defaults").clicked() {
                                    *machine_gun = MachineGunSettings::default();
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
        });
    }

    if changed {
        settings.normalize();
        handling.normalize();
        time.normalize();
        view.normalize();
        machine_gun.normalize();
        police.normalize();
        dialogue.normalize();
        *pending_save = true;
    }
    if *pending_save && !ctx.input(|input| input.pointer.any_down()) {
        let user_settings = UserSettings {
            hud: settings.clone(),
            player: *player,
            vehicle_handling: handling.clone(),
            time: *time,
            view: view.clone(),
            police: police.clone(),
            dialogue: *dialogue,
            machine_gun: *machine_gun,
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
        settings.coasting_deceleration = 2.0;
        settings.normalize();
        assert_eq!(settings.coasting_deceleration, 1.5);
    }

    // --- XML round trip ---

    #[test]
    fn settings_round_trip_through_xml() {
        let original = UserSettings {
            hud: HudSettings {
                show_hotbar: false,
                show_speedometer: false,
                speed_unit: SpeedUnit::Mph,
                scale: 1.25,
                ..default()
            },
            player: PlayerCustomizationSettings {
                art: PlayerArt::Small2,
            },
            vehicle_handling: VehicleHandlingSettings {
                mode: HandlingMode::Arcade,
                top_speed: 1.2,
                acceleration: 0.8,
                steering: 1.1,
                grip: 0.9,
                braking: 1.3,
                coasting_deceleration: 1.4,
                traction_control: false,
                stability_assist: false,
                abs: false,
            },
            time: TimeSettings {
                start_hour: 6.5,
                day_minutes: 12.0,
                auto_cycle: false,
            },
            view: CullingSettings {
                enabled: false,
                lod_distance: 8000.0,
            },
            police: PoliceSettings {
                automatic_spawning: true,
                show_radar: false,
                radar_sweep_seconds: 8.0,
                radar_range: 2400.0,
            },
            dialogue: DialogueSettings {
                fade_delay_seconds: 8.0,
            },
            machine_gun: MachineGunSettings {
                infinite_ammo: true,
                ammo_capacity: 800,
                shots_before_overheat: 65,
                overheat_cooldown: 4.0,
            },
        };
        let xml = settings_to_xml(&original);
        assert!(xml.contains("<settings"));
        let restored = settings_from_xml(&xml).expect("settings parse");
        assert_eq!(restored, original);
    }

    #[test]
    fn configuration_presets_round_trip_and_escape_names() {
        let settings = UserSettings {
            hud: HudSettings {
                show_hotbar: false,
                speed_unit: SpeedUnit::Mph,
                ..default()
            },
            player: PlayerCustomizationSettings {
                art: PlayerArt::Small2,
            },
            vehicle_handling: VehicleHandlingSettings {
                mode: HandlingMode::Arcade,
                coasting_deceleration: 1.25,
                ..default()
            },
            machine_gun: MachineGunSettings {
                ammo_capacity: 600,
                shots_before_overheat: 70,
                ..default()
            },
            dialogue: DialogueSettings {
                fade_delay_seconds: 6.0,
            },
            ..default()
        };
        let presets = BTreeMap::from([("Rain & Night".to_string(), settings.clone())]);
        let xml = configuration_presets_to_xml(&presets);
        assert!(xml.contains("name=\"Rain &amp; Night\""));
        assert_eq!(
            configuration_presets_from_xml(&xml).expect("presets parse"),
            presets
        );
    }

    #[test]
    fn malformed_preset_entries_are_skipped_without_losing_valid_ones() {
        let xml = r#"<configuration_presets>
          <preset name=""><settings /></preset>
          <preset name="Missing settings" />
          <preset name="Valid"><settings><hud show_hotbar="false" /></settings></preset>
        </configuration_presets>"#;
        let parsed = configuration_presets_from_xml(xml).expect("valid root");
        assert_eq!(parsed.len(), 1);
        assert!(!parsed["Valid"].hud.show_hotbar);
        assert!(configuration_presets_from_xml("<settings />").is_none());
    }

    #[test]
    fn broken_values_fall_back_to_defaults() {
        // A hand-edited file with junk in it must not lose the whole setup.
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <settings version="1">
          <hud show_speedometer="banana" scale="not-a-number" speed_unit="furlongs" show_hotbar="no" />
          <player art="unknown" />
          <vehicle_handling mode="teleport" top_speed="1.4" />
          <time start_hour="99" day_minutes="0" auto_cycle="yes" />
        </settings>"#;
        let settings = settings_from_xml(xml).expect("settings parse");
        assert!(settings.hud.show_speedometer, "bad bool should fall back");
        assert!(!settings.hud.show_hotbar, "'no' should read as false");
        assert_eq!(settings.hud.speed_unit, SpeedUnit::Kmh);
        assert_eq!(settings.hud.scale, 1.0);
        assert_eq!(settings.vehicle_handling.mode, HandlingMode::Advanced);
        assert_eq!(settings.player, PlayerCustomizationSettings::default());
        assert_eq!(settings.vehicle_handling.top_speed, 1.4);
        assert_eq!(settings.vehicle_handling.coasting_deceleration, 1.0);
        assert_eq!(settings.time.auto_cycle, true);
        // Out-of-range values are caught by the normalizer (99h wraps to 03:00).
        let mut normalized = settings;
        normalized.normalize();
        assert!((normalized.time.start_hour - 3.0).abs() < 1e-6);
        assert_eq!(normalized.time.day_minutes, 1.0);
    }

    #[test]
    fn a_file_that_is_not_settings_is_ignored() {
        assert!(settings_from_xml("<map name=\"default\"></map>").is_none());
        assert!(settings_from_xml("not xml at all <<<").is_none());
    }

    #[test]
    fn missing_sections_keep_their_defaults() {
        let xml = r#"<settings version="1"><hud show_hotbar="false" /></settings>"#;
        let settings = settings_from_xml(xml).expect("settings parse");
        assert!(!settings.hud.show_hotbar);
        assert!(
            settings.hud.show_speedometer,
            "absent value keeps its default"
        );
        assert_eq!(
            settings.vehicle_handling,
            VehicleHandlingSettings::default()
        );
        assert_eq!(settings.time, TimeSettings::default());
        assert_eq!(settings.police, PoliceSettings::default());
        assert_eq!(settings.dialogue, DialogueSettings::default());
        assert_eq!(settings.machine_gun, MachineGunSettings::default());
    }

    #[test]
    fn police_settings_round_trip_and_invalid_values_fall_back() {
        let settings = UserSettings {
            police: PoliceSettings {
                automatic_spawning: true,
                show_radar: false,
                radar_sweep_seconds: 8.0,
                radar_range: 2400.0,
            },
            ..default()
        };
        let xml = settings_to_xml(&settings);
        assert!(xml.contains(r#"<police automatic_spawning="true" show_radar="false" radar_sweep_seconds="8" radar_range="2400" />"#));
        assert_eq!(settings_from_xml(&xml).unwrap().police, settings.police);

        let malformed = r#"<settings><police automatic_spawning="sometimes" show_radar="sometimes" /></settings>"#;
        assert_eq!(
            settings_from_xml(malformed).unwrap().police,
            PoliceSettings::default()
        );
    }

    #[test]
    fn radar_sweep_duration_is_normalized_and_legacy_settings_keep_defaults() {
        let mut settings = UserSettings {
            police: PoliceSettings {
                radar_sweep_seconds: f32::INFINITY,
                radar_range: f32::INFINITY,
                ..default()
            },
            ..default()
        };
        settings.normalize();
        assert_eq!(settings.police.radar_sweep_seconds, 5.0);
        assert_eq!(settings.police.radar_range, 1200.0);
        let legacy = settings_from_xml(
            r#"<settings><police automatic_spawning="true" show_radar="false" /></settings>"#,
        )
        .unwrap();
        assert_eq!(legacy.police.radar_sweep_seconds, 5.0);
    }

    #[test]
    fn dialogue_fade_delay_round_trips_and_invalid_values_use_defaults() {
        let settings = UserSettings {
            dialogue: DialogueSettings {
                fade_delay_seconds: 8.0,
            },
            ..default()
        };
        let xml = settings_to_xml(&settings);
        assert!(xml.contains(r#"<dialogue fade_delay_seconds="8" />"#));
        assert_eq!(settings_from_xml(&xml).unwrap().dialogue, settings.dialogue);

        let malformed =
            settings_from_xml(r#"<settings><dialogue fade_delay_seconds="not-a-number" /></settings>"#)
                .unwrap();
        assert_eq!(malformed.dialogue, DialogueSettings::default());
        let mut out_of_range = UserSettings {
            dialogue: DialogueSettings {
                fade_delay_seconds: f32::INFINITY,
            },
            ..default()
        };
        out_of_range.normalize();
        assert_eq!(
            out_of_range.dialogue.fade_delay_seconds,
            DialogueSettings::default().fade_delay_seconds
        );
    }

    #[test]
    fn machine_gun_settings_round_trip_and_invalid_values_fall_back() {
        let settings = UserSettings {
            machine_gun: MachineGunSettings {
                infinite_ammo: true,
                ammo_capacity: 900,
                shots_before_overheat: 75,
                overheat_cooldown: 3.5,
            },
            ..default()
        };
        let xml = settings_to_xml(&settings);
        assert!(xml.contains(
            r#"<machine_gun infinite_ammo="true" ammo_capacity="900" shots_before_overheat="75" overheat_cooldown="3.5" />"#
        ));
        assert_eq!(
            settings_from_xml(&xml).unwrap().machine_gun,
            settings.machine_gun
        );

        let malformed = r#"<settings><machine_gun infinite_ammo="sometimes" ammo_capacity="none" shots_before_overheat="nope" overheat_cooldown="nope" /></settings>"#;
        assert_eq!(
            settings_from_xml(malformed).unwrap().machine_gun,
            MachineGunSettings::default()
        );
    }

    #[test]
    fn player_art_options_resolve_to_existing_character_assets() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game crate has a repository root");
        for art in [PlayerArt::Small1, PlayerArt::Small2] {
            assert!(
                root.join("assets").join(art.asset_path()).is_file(),
                "missing player art: {}",
                art.asset_path()
            );
        }
    }

    // --- legacy JSON migration ---

    #[test]
    fn legacy_json_settings_are_read() {
        let legacy = r#"{"show_speedometer":false,"speed_unit":"mph","scale":1.2,
            "vehicle_handling":{"mode":"arcade","top_speed":1.1,"acceleration":1.0,
            "steering":1.0,"grip":1.0,"braking":1.0,"traction_control":false,
            "stability_assist":false,"abs":false}}"#;
        let parsed: LegacyJsonSettings = serde_json::from_str(legacy).expect("legacy settings");
        assert_eq!(parsed.show_speedometer, Some(false));
        assert_eq!(parsed.speed_unit, Some(SpeedUnit::Mph));
        assert_eq!(parsed.scale, Some(1.2));
        let handling = parsed.vehicle_handling.expect("legacy handling");
        assert_eq!(handling.mode, HandlingMode::Arcade);
    }
}
