//! Extensible per-player status values and their on-screen HUD.

use std::collections::HashSet;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::configuration::GameConfiguration;
use crate::player::Player;
use crate::temperature::PlayerTemperature;
use crate::vehicle::Driving;

#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayerStats {
    stats: Vec<PlayerStat>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlayerStat {
    id: String,
    label: String,
    value: f32,
    min: f32,
    max: f32,
}

impl PlayerStats {
    /// Add a bounded value that other gameplay systems can update by id.
    pub fn register(
        &mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        min: f32,
        max: f32,
        initial: f32,
    ) -> Result<(), String> {
        let id = id.into();
        let label = label.into();
        if id.trim().is_empty() || label.trim().is_empty() {
            return Err("player stat id and label cannot be empty".to_string());
        }
        if self.stats.iter().any(|stat| stat.id == id) {
            return Err(format!("player stat '{id}' is already registered"));
        }
        if !min.is_finite() || !max.is_finite() || max <= min {
            return Err(format!("player stat '{id}' has an invalid range"));
        }
        if !initial.is_finite() {
            return Err(format!("player stat '{id}' has a non-finite initial value"));
        }

        self.stats.push(PlayerStat {
            id,
            label,
            value: initial.clamp(min, max),
            min,
            max,
        });
        Ok(())
    }

    /// Read the current value for a registered stat.
    pub fn value(&self, id: &str) -> Option<f32> {
        self.stats
            .iter()
            .find(|stat| stat.id == id)
            .map(|stat| stat.value)
    }

    /// Set a stat, clamping it to its registered range.
    pub fn set_value(&mut self, id: &str, value: f32) -> Result<(), String> {
        if !value.is_finite() {
            return Err(format!(
                "player stat '{id}' cannot be set to a non-finite value"
            ));
        }
        let stat = self
            .stats
            .iter_mut()
            .find(|stat| stat.id == id)
            .ok_or_else(|| format!("player stat '{id}' is not registered"))?;
        stat.value = value.clamp(stat.min, stat.max);
        Ok(())
    }

    /// Change a stat by a delta, keeping the registered bounds.
    pub fn adjust(&mut self, id: &str, delta: f32) -> Result<(), String> {
        if !delta.is_finite() {
            return Err(format!(
                "player stat '{id}' cannot be adjusted by a non-finite value"
            ));
        }
        let value = self
            .value(id)
            .ok_or_else(|| format!("player stat '{id}' is not registered"))?;
        self.set_value(id, value + delta)
    }

    /// Iterate over the registered stats in display order.
    pub fn iter(&self) -> impl Iterator<Item = &PlayerStat> {
        self.stats.iter()
    }

    fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        for stat in &self.stats {
            if stat.id.trim().is_empty() || stat.label.trim().is_empty() {
                return Err("saved player stat has an empty id or label".to_string());
            }
            if !ids.insert(stat.id.as_str()) {
                return Err(format!("saved player stat '{}' is duplicated", stat.id));
            }
            if !stat.min.is_finite()
                || !stat.max.is_finite()
                || stat.max <= stat.min
                || !stat.value.is_finite()
                || stat.value < stat.min
                || stat.value > stat.max
            {
                return Err(format!(
                    "saved player stat '{}' has invalid bounds or value",
                    stat.id
                ));
            }
        }
        Ok(())
    }
}

impl PlayerStat {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn current(&self) -> f32 {
        self.value
    }

    pub fn normalized(&self) -> f32 {
        ((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
    }
}

impl Default for PlayerStats {
    fn default() -> Self {
        Self {
            stats: vec![
                default_stat("hunger", "Hunger", 100.0),
                default_stat("thirst", "Thirst", 100.0),
                default_stat("energy", "Energy", 100.0),
                default_stat("health", "Health", 100.0),
                default_stat("temperature", "Temp.", 50.0),
            ],
        }
    }
}

fn default_stat(id: &str, label: &str, value: f32) -> PlayerStat {
    PlayerStat {
        id: id.to_string(),
        label: label.to_string(),
        value,
        min: 0.0,
        max: 100.0,
    }
}

pub struct PlayerStatsPlugin;

impl Plugin for PlayerStatsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(EguiPrimaryContextPass, render_player_stats);
    }
}

fn render_player_stats(
    mut contexts: EguiContexts,
    configuration: Res<GameConfiguration>,
    drone_flight: Option<Res<crate::drone::DroneFlightState>>,
    driving: Option<Res<Driving>>,
    players: Query<(&PlayerStats, Option<&PlayerTemperature>), With<Player>>,
) {
    let drone_active = drone_flight.as_ref().is_some_and(|flight| flight.active);
    let in_vehicle = driving
        .as_ref()
        .is_some_and(|driving| driving.vehicle.is_some());
    if !player_stats_hud_visible(drone_active, in_vehicle) {
        return;
    }
    let Some((stats, temperature)) = players.iter().next() else {
        return;
    };
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };

    egui::Area::new("mtt_game3d_player_stats".into())
        .anchor(egui::Align2::LEFT_BOTTOM, [12.0, -12.0])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(180))
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_min_width(230.0);
                    ui.heading(egui::RichText::new("Player").color(egui::Color32::WHITE));
                    if configuration.show_altitude {
                        if let Some(temperature) = temperature {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Altitude: {:.0} m",
                                    temperature.altitude_m()
                                ))
                                .color(egui::Color32::WHITE),
                            );
                        }
                    }
                    for stat in stats.iter() {
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [58.0, 18.0],
                                egui::Label::new(
                                    egui::RichText::new(stat.label()).color(egui::Color32::WHITE),
                                )
                                .extend(),
                            );
                            ui.add(
                                egui::ProgressBar::new(stat.normalized())
                                    .fill(stat_bar_color(stat.id(), stat.normalized()))
                                    .desired_width(150.0)
                                    .text(
                                        egui::RichText::new(format!("{:.0}", stat.current()))
                                            .color(egui::Color32::WHITE),
                                    ),
                            );
                        });
                    }
                });
        });
}

fn player_stats_hud_visible(drone_active: bool, in_vehicle: bool) -> bool {
    !drone_active && !in_vehicle
}

fn stat_bar_color(id: &str, progress: f32) -> egui::Color32 {
    match id {
        "health" => egui::Color32::from_rgb(220, 65, 65),
        "energy" => egui::Color32::from_rgb(65, 185, 90),
        "hunger" => egui::Color32::from_rgb(224, 145, 55),
        "thirst" => egui::Color32::from_rgb(70, 155, 220),
        "temperature" => temperature_bar_color(progress),
        _ => egui::Color32::from_rgb(160, 120, 220),
    }
}

fn temperature_bar_color(progress: f32) -> egui::Color32 {
    let heat = progress.clamp(0.0, 1.0);
    let (start, end, amount) = if heat <= 0.5 {
        (
            egui::Color32::from_rgb(70, 155, 220),
            egui::Color32::from_rgb(65, 185, 90),
            heat * 2.0,
        )
    } else {
        (
            egui::Color32::from_rgb(65, 185, 90),
            egui::Color32::from_rgb(220, 65, 65),
            (heat - 0.5) * 2.0,
        )
    };
    let blend = |from: u8, to: u8| {
        (f32::from(from) + (f32::from(to) - f32::from(from)) * amount).round() as u8
    };
    egui::Color32::from_rgb(
        blend(start.r(), end.r()),
        blend(start.g(), end.g()),
        blend(start.b(), end.b()),
    )
}

pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    let stats = world
        .iter_entities()
        .find_map(|entity| {
            entity
                .get::<Player>()
                .and_then(|_| entity.get::<PlayerStats>())
        })
        .ok_or_else(|| "player stats are not initialized".to_string())?;
    serde_json::to_value(stats).map_err(|error| format!("could not encode player stats: {error}"))
}

pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    let stats: PlayerStats = serde_json::from_value(state.clone())
        .map_err(|error| format!("could not decode player stats: {error}"))?;
    stats.validate()?;
    let player = world
        .iter_entities()
        .find_map(|entity| entity.get::<Player>().map(|_| entity.id()))
        .ok_or_else(|| "player is not spawned".to_string())?;
    world.entity_mut(player).insert(stats);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_cover_the_player_needs_in_display_order() {
        let stats = PlayerStats::default();
        let displayed: Vec<_> = stats.iter().map(|stat| stat.id()).collect();

        assert_eq!(
            displayed,
            ["hunger", "thirst", "energy", "health", "temperature"]
        );
        assert_eq!(stats.value("temperature"), Some(50.0));
    }

    #[test]
    fn status_bars_have_distinct_colors_and_temperature_blends_cold_to_hot() {
        assert_eq!(
            stat_bar_color("health", 0.5),
            egui::Color32::from_rgb(220, 65, 65)
        );
        assert_eq!(
            stat_bar_color("energy", 0.5),
            egui::Color32::from_rgb(65, 185, 90)
        );
        assert_eq!(
            temperature_bar_color(0.0),
            egui::Color32::from_rgb(70, 155, 220)
        );
        assert_eq!(
            temperature_bar_color(0.5),
            egui::Color32::from_rgb(65, 185, 90)
        );
        assert_eq!(
            temperature_bar_color(1.0),
            egui::Color32::from_rgb(220, 65, 65)
        );
    }

    #[test]
    fn player_stats_hud_is_hidden_in_a_vehicle_or_while_flying() {
        assert!(player_stats_hud_visible(false, false));
        assert!(!player_stats_hud_visible(false, true));
        assert!(!player_stats_hud_visible(true, false));
    }

    #[test]
    fn registered_stats_are_bounded_and_adjustable() {
        let mut stats = PlayerStats::default();
        stats
            .register("comfort", "Comfort", 0.0, 10.0, 4.0)
            .expect("register custom stat");
        stats.adjust("comfort", 20.0).expect("adjust custom stat");

        assert_eq!(stats.value("comfort"), Some(10.0));
        assert!(
            stats
                .register("comfort", "Duplicate", 0.0, 1.0, 0.5)
                .is_err()
        );
        assert!(stats.set_value("comfort", f32::NAN).is_err());
    }

    #[test]
    fn save_round_trip_preserves_custom_stats() {
        let mut source = World::new();
        let mut stats = PlayerStats::default();
        stats
            .register("warmth", "Warmth", -10.0, 10.0, 3.0)
            .expect("register custom stat");
        source.spawn((Player, stats));
        let snapshot = save_state(&source).expect("save stats");

        let mut restored = World::new();
        restored.spawn((Player, PlayerStats::default()));
        load_state(&mut restored, &snapshot).expect("restore stats");
        let restored_stats = restored
            .iter_entities()
            .find_map(|entity| entity.get::<PlayerStats>())
            .expect("restored stats");

        assert_eq!(restored_stats.value("warmth"), Some(3.0));
        assert_eq!(restored_stats.value("hunger"), Some(100.0));
    }
}
