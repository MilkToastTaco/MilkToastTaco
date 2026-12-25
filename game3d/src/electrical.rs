//! Electrical components and readouts for placeable power equipment.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use serde_json::Value;
use uuid::Uuid;

use crate::game_time::{GameTime, tick_game_time};
use crate::player::FollowCamera;
use crate::sky::daylight_factor;
use crate::tool_placement::PlacedToolProp;
use crate::wires::WireNetwork;

pub(crate) const CAR_BATTERY_ITEM_ID: i32 = 9015;
pub(crate) const SOLAR_PANEL_ITEM_ID: i32 = 9016;
pub(crate) const BATTERY_POSITIVE_NODE: &str = "battery_positive_connector_point";
pub(crate) const BATTERY_NEGATIVE_NODE: &str = "battery_negative_connector_point";
pub(crate) const SOLAR_PANEL_POSITIVE_NODE: &str = "solar_panel_positive_connector_point";
pub(crate) const SOLAR_PANEL_NEGATIVE_NODE: &str = "solar_panel_negative_connector_point";

const BATTERY_AIM_DISTANCE_METERS: f32 = 24.0;
const BATTERY_AIM_RADIUS_METERS: f32 = 0.65;
const SOLAR_INTEGRATION_STEP_GAME_HOURS: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ElectricalEquipmentKind {
    Battery,
    SolarPanel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TerminalPolarity {
    Positive,
    Negative,
}

impl TerminalPolarity {
    fn as_str(self) -> &'static str {
        match self {
            Self::Positive => "positive",
            Self::Negative => "negative",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "positive" => Some(Self::Positive),
            "negative" => Some(Self::Negative),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ElectricalTerminalAttachment {
    pub(crate) equipment_id: Uuid,
    pub(crate) equipment: ElectricalEquipmentKind,
    pub(crate) terminal: TerminalPolarity,
}

impl ElectricalTerminalAttachment {
    pub(crate) fn to_value(self) -> Value {
        let id_key = match self.equipment {
            ElectricalEquipmentKind::Battery => "battery_id",
            ElectricalEquipmentKind::SolarPanel => "solar_panel_id",
        };
        let mut value = serde_json::Map::new();
        value.insert(
            id_key.to_string(),
            Value::String(self.equipment_id.to_string()),
        );
        value.insert(
            "terminal".to_string(),
            Value::String(self.terminal.as_str().to_string()),
        );
        Value::Object(value)
    }

    pub(crate) fn from_value(value: &Value) -> Result<Self, String> {
        let (id_key, equipment) = match (
            value.get("battery_id").and_then(Value::as_str),
            value.get("solar_panel_id").and_then(Value::as_str),
        ) {
            (Some(_), None) => ("battery_id", ElectricalEquipmentKind::Battery),
            (None, Some(_)) => ("solar_panel_id", ElectricalEquipmentKind::SolarPanel),
            _ => return Err("wire terminal has an invalid equipment ID".to_string()),
        };
        let equipment_id = value
            .get(id_key)
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| "wire terminal has an invalid equipment ID".to_string())?;
        let terminal = value
            .get("terminal")
            .and_then(Value::as_str)
            .and_then(TerminalPolarity::parse)
            .ok_or_else(|| "wire terminal has an invalid polarity".to_string())?;
        Ok(Self {
            equipment_id,
            equipment,
            terminal,
        })
    }

    pub(crate) fn node_name(self) -> &'static str {
        match (self.equipment, self.terminal) {
            (ElectricalEquipmentKind::Battery, TerminalPolarity::Positive) => BATTERY_POSITIVE_NODE,
            (ElectricalEquipmentKind::Battery, TerminalPolarity::Negative) => BATTERY_NEGATIVE_NODE,
            (ElectricalEquipmentKind::SolarPanel, TerminalPolarity::Positive) => {
                SOLAR_PANEL_POSITIVE_NODE
            }
            (ElectricalEquipmentKind::SolarPanel, TerminalPolarity::Negative) => {
                SOLAR_PANEL_NEGATIVE_NODE
            }
        }
    }

    pub(crate) fn matches_node_name(self, name: &str) -> bool {
        name == self.node_name()
            || matches!(
                (self.equipment, self.terminal, name),
                (
                    ElectricalEquipmentKind::Battery,
                    TerminalPolarity::Negative,
                    "battery_negative_connector_point.001"
                )
            )
    }
}

/// A placed battery's persistent charge state and identity for cable endpoints.
#[derive(Component, Clone, Debug, PartialEq)]
pub(crate) struct CarBattery {
    id: Uuid,
    capacity_ah: f32,
    charge_ah: f32,
}

impl CarBattery {
    pub(crate) fn new(capacity_ah: f32) -> Result<Self, String> {
        if !capacity_ah.is_finite() || capacity_ah <= 0.0 {
            return Err("battery capacity must be positive and finite".to_string());
        }
        Ok(Self {
            id: Uuid::new_v4(),
            capacity_ah,
            charge_ah: 0.0,
        })
    }

    pub(crate) fn id(&self) -> Uuid {
        self.id
    }

    pub(crate) fn capacity_ah(&self) -> f32 {
        self.capacity_ah
    }

    pub(crate) fn charge_ah(&self) -> f32 {
        self.charge_ah
    }

    pub(crate) fn add_charge(&mut self, amount_ah: f32) {
        if amount_ah.is_finite() && amount_ah > 0.0 {
            self.charge_ah = (self.charge_ah + amount_ah).min(self.capacity_ah);
        }
    }

    pub(crate) fn charge_percent(&self) -> f32 {
        (self.charge_ah / self.capacity_ah * 100.0).clamp(0.0, 100.0)
    }

    pub(crate) fn to_value(&self) -> Value {
        serde_json::json!({
            "id": self.id.to_string(),
            "capacity_ah": self.capacity_ah,
            "charge_ah": self.charge_ah,
        })
    }

    pub(crate) fn from_value(value: &Value, expected_capacity_ah: f32) -> Result<Self, String> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| "saved battery has an invalid ID".to_string())?;
        let capacity_ah = value
            .get("capacity_ah")
            .and_then(Value::as_f64)
            .map(|value| value as f32)
            .filter(|value| value.is_finite() && *value > 0.0)
            .ok_or_else(|| "saved battery has an invalid capacity".to_string())?;
        if (capacity_ah - expected_capacity_ah).abs() > f32::EPSILON {
            return Err("saved battery capacity no longer matches its item definition".to_string());
        }
        let charge_ah = value
            .get("charge_ah")
            .and_then(Value::as_f64)
            .map(|value| value as f32)
            .filter(|value| value.is_finite() && (0.0..=capacity_ah).contains(value))
            .ok_or_else(|| "saved battery has an invalid charge".to_string())?;
        Ok(Self {
            id,
            capacity_ah,
            charge_ah,
        })
    }
}

/// A placed solar panel with its persistent terminal identity and hourly output.
#[derive(Component, Clone, Debug, PartialEq)]
pub(crate) struct SolarPanel {
    id: Uuid,
    output_ah_per_game_hour: f32,
}

impl SolarPanel {
    pub(crate) fn new(output_ah_per_game_hour: f32) -> Result<Self, String> {
        if !output_ah_per_game_hour.is_finite() || output_ah_per_game_hour <= 0.0 {
            return Err("solar output must be positive and finite".to_string());
        }
        Ok(Self {
            id: Uuid::new_v4(),
            output_ah_per_game_hour,
        })
    }

    pub(crate) fn id(&self) -> Uuid {
        self.id
    }

    pub(crate) fn output_ah_per_game_hour(&self) -> f32 {
        self.output_ah_per_game_hour
    }

    pub(crate) fn output_at(&self, hours: f32) -> f32 {
        self.output_ah_per_game_hour * daylight_factor(hours)
    }

    pub(crate) fn to_value(&self) -> Value {
        serde_json::json!({
            "id": self.id.to_string(),
            "output_ah_per_game_hour": self.output_ah_per_game_hour,
        })
    }

    pub(crate) fn from_value(value: &Value, expected_output: f32) -> Result<Self, String> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| "saved solar panel has an invalid ID".to_string())?;
        let output = value
            .get("output_ah_per_game_hour")
            .and_then(Value::as_f64)
            .map(|value| value as f32)
            .filter(|value| value.is_finite() && *value > 0.0)
            .ok_or_else(|| "saved solar panel has an invalid output".to_string())?;
        if (output - expected_output).abs() > f32::EPSILON {
            return Err("saved solar output no longer matches its item definition".to_string());
        }
        Ok(Self {
            id,
            output_ah_per_game_hour: output,
        })
    }
}

/// Find the named connector node beneath a placed electrical model.
pub(crate) fn terminal_world_position(
    battery: Entity,
    attachment: ElectricalTerminalAttachment,
    root_children: &Query<&Children>,
    nodes: &Query<(Option<&Name>, Option<&Children>, Option<&GlobalTransform>)>,
) -> Option<Vec3> {
    let mut pending = root_children.get(battery).ok()?.iter().collect::<Vec<_>>();
    while let Some(entity) = pending.pop() {
        let Ok((name, children, transform)) = nodes.get(entity) else {
            continue;
        };
        if name.is_some_and(|name| attachment.matches_node_name(name.as_str())) {
            return transform.map(GlobalTransform::translation);
        }
        if let Some(children) = children {
            pending.extend(children.iter());
        }
    }
    None
}

/// Connects the crosshair readout to the battery currently under the player's aim.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ElectricalPlugin;

impl Plugin for ElectricalPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SolarChargingClock>()
            .add_systems(Update, charge_connected_batteries.after(tick_game_time))
            .add_systems(EguiPrimaryContextPass, battery_charge_readout);
    }
}

#[derive(Resource, Default)]
struct SolarChargingClock {
    previous_game_hour: Option<f64>,
}

fn charge_connected_batteries(
    time: Res<Time>,
    clock: Res<GameTime>,
    network: Res<WireNetwork>,
    mut charging_clock: ResMut<SolarChargingClock>,
    panels: Query<&SolarPanel>,
    mut batteries: Query<&mut CarBattery>,
) {
    let current_game_hour =
        clock.total_days as f64 * 24.0 + f64::from(clock.hours.rem_euclid(24.0));
    let previous_game_hour = charging_clock.previous_game_hour.replace(current_game_hour);
    if !clock.running {
        return;
    }
    let Some(previous_game_hour) = previous_game_hour else {
        return;
    };

    let elapsed_game_hours = current_game_hour - previous_game_hour;
    let expected_game_hours =
        f64::from(time.delta_secs()) * 24.0 / f64::from(clock.day_length_seconds);
    let tolerance = (expected_game_hours * 0.1).max(0.01);
    if !elapsed_game_hours.is_finite()
        || elapsed_game_hours <= 0.0
        || elapsed_game_hours > expected_game_hours + tolerance
        || elapsed_game_hours > 24.0
    {
        return;
    }

    let daylight_hours = integrate_daylight_hours(previous_game_hour, elapsed_game_hours);
    if daylight_hours <= 0.0 {
        return;
    }

    for panel in &panels {
        for mut battery in &mut batteries {
            if network.has_matching_terminal_circuit(panel.id(), battery.id()) {
                battery.add_charge(panel.output_ah_per_game_hour() * daylight_hours as f32);
            }
        }
    }
}

fn integrate_daylight_hours(start_game_hour: f64, duration_game_hours: f64) -> f64 {
    let step_count = (duration_game_hours / SOLAR_INTEGRATION_STEP_GAME_HOURS).ceil() as usize;
    if step_count == 0 {
        return 0.0;
    }
    let step = duration_game_hours / step_count as f64;
    (0..step_count)
        .map(|index| {
            let midpoint = start_game_hour + (index as f64 + 0.5) * step;
            f64::from(daylight_factor(midpoint.rem_euclid(24.0) as f32)) * step
        })
        .sum()
}

fn battery_charge_readout(
    mut contexts: EguiContexts,
    cameras: Query<&Transform, With<FollowCamera>>,
    batteries: Query<(&CarBattery, &GlobalTransform), With<PlacedToolProp>>,
    panels: Query<(&SolarPanel, &GlobalTransform), With<PlacedToolProp>>,
    clock: Res<GameTime>,
    network: Option<Res<WireNetwork>>,
) {
    let Some(camera) = cameras.single().ok() else {
        return;
    };
    let origin = camera.translation;
    let direction = camera.forward().as_vec3();
    let battery_target = batteries
        .iter()
        .filter_map(|(battery, transform)| {
            let offset = transform.translation() - origin;
            let distance = offset.dot(direction);
            let miss = (offset - direction * distance).length_squared();
            (distance > 0.0
                && distance <= BATTERY_AIM_DISTANCE_METERS
                && miss <= BATTERY_AIM_RADIUS_METERS.powi(2))
            .then_some((battery, distance))
        })
        .min_by(|left, right| left.1.total_cmp(&right.1));
    let panel_target = panels
        .iter()
        .filter_map(|(panel, transform)| {
            let offset = transform.translation() - origin;
            let distance = offset.dot(direction);
            let miss = (offset - direction * distance).length_squared();
            (distance > 0.0
                && distance <= BATTERY_AIM_DISTANCE_METERS
                && miss <= BATTERY_AIM_RADIUS_METERS.powi(2))
            .then_some((panel, distance))
        })
        .min_by(|left, right| left.1.total_cmp(&right.1));
    let battery_readout = battery_target.map(|(battery, distance)| {
        (distance, {
            format!(
                "Car Battery  ·  {:.0}%  ({:.1} / {:.0} Ah)",
                battery.charge_percent(),
                battery.charge_ah(),
                battery.capacity_ah()
            )
        })
    });
    let panel_readout = panel_target.map(|(panel, distance)| {
        let current_output = panel.output_at(clock.hours);
        let connected = batteries.iter().any(|(battery, _)| {
            network.as_deref().is_some_and(|network| {
                network.has_matching_terminal_circuit(panel.id(), battery.id())
            })
        });
        let charging = clock.running
            && current_output > 0.0
            && batteries.iter().any(|(battery, _)| {
                network.as_deref().is_some_and(|network| {
                    network.has_matching_terminal_circuit(panel.id(), battery.id())
                        && battery.charge_ah() < battery.capacity_ah()
                })
            });
        let status = if current_output <= 0.0 {
            " · No sunlight"
        } else if !clock.running {
            " · Clock stopped"
        } else if charging {
            " · Charging connected battery"
        } else if connected {
            " · Connected battery is full"
        } else {
            " · Not connected to a battery"
        };
        (
            distance,
            format!("Medium Solar Panel  ·  +{current_output:.1} Ah/game hour{status}"),
        )
    });
    let readout = match (battery_readout, panel_readout) {
        (Some(battery), Some(panel)) if battery.0 <= panel.0 => Some(battery.1),
        (Some(_), Some(panel)) => Some(panel.1),
        (Some(battery), None) => Some(battery.1),
        (None, Some(panel)) => Some(panel.1),
        (None, None) => None,
    };
    let Some(readout) = readout else {
        return;
    };
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    egui::Area::new(egui::Id::new("mtt_battery_charge_readout"))
        .anchor(egui::Align2::CENTER_TOP, [0.0, 58.0])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(185))
                .corner_radius(5)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(readout).color(egui::Color32::WHITE));
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_starts_empty_and_persists_identity_and_capacity() {
        let battery = CarBattery::new(100.0).expect("valid capacity");
        assert_eq!(battery.charge_ah(), 0.0);
        assert_eq!(battery.charge_percent(), 0.0);

        let restored =
            CarBattery::from_value(&battery.to_value(), 100.0).expect("valid saved battery");
        assert_eq!(restored, battery);
    }

    #[test]
    fn battery_rejects_invalid_capacity_and_charge() {
        assert!(CarBattery::new(0.0).is_err());
        let battery = CarBattery::new(100.0).unwrap();
        let invalid_charge = serde_json::json!({
            "id": battery.id().to_string(),
            "capacity_ah": 100.0,
            "charge_ah": 101.0,
        });
        assert!(CarBattery::from_value(&invalid_charge, 100.0).is_err());
    }

    #[test]
    fn battery_charge_is_bounded_by_its_capacity() {
        let mut battery = CarBattery::new(100.0).unwrap();
        battery.add_charge(35.0);
        assert_eq!(battery.charge_ah(), 35.0);
        battery.add_charge(100.0);
        assert_eq!(battery.charge_ah(), 100.0);
    }

    #[test]
    fn solar_panel_saves_identity_and_only_outputs_in_daylight() {
        let panel = SolarPanel::new(2.0).unwrap();
        assert_eq!(panel.output_at(0.0), 0.0);
        assert_eq!(panel.output_at(12.0), 2.0);
        let restored = SolarPanel::from_value(&panel.to_value(), 2.0).expect("valid saved panel");
        assert_eq!(restored, panel);
    }

    #[test]
    fn daylight_integration_excludes_night_and_counts_daytime() {
        assert_eq!(integrate_daylight_hours(0.0, 4.0), 0.0);
        assert_eq!(integrate_daylight_hours(23.0, 2.0), 0.0);
        assert!((integrate_daylight_hours(12.0, 1.0) - 1.0).abs() < 0.001);
        assert!(integrate_daylight_hours(5.0, 2.0) > 0.0);
    }

    #[test]
    fn electrical_terminal_attachments_round_trip_kind_polarity_and_id() {
        let battery = ElectricalTerminalAttachment {
            equipment_id: Uuid::new_v4(),
            equipment: ElectricalEquipmentKind::Battery,
            terminal: TerminalPolarity::Negative,
        };
        assert_eq!(
            ElectricalTerminalAttachment::from_value(&battery.to_value()).unwrap(),
            battery
        );
        assert_eq!(battery.node_name(), BATTERY_NEGATIVE_NODE);

        let panel = ElectricalTerminalAttachment {
            equipment_id: Uuid::new_v4(),
            equipment: ElectricalEquipmentKind::SolarPanel,
            terminal: TerminalPolarity::Positive,
        };
        assert_eq!(
            ElectricalTerminalAttachment::from_value(&panel.to_value()).unwrap(),
            panel
        );
        assert_eq!(panel.node_name(), SOLAR_PANEL_POSITIVE_NODE);
    }

    #[test]
    fn negative_battery_terminal_accepts_the_glb_duplicate_suffix() {
        let negative = ElectricalTerminalAttachment {
            equipment_id: Uuid::new_v4(),
            equipment: ElectricalEquipmentKind::Battery,
            terminal: TerminalPolarity::Negative,
        };
        assert!(negative.matches_node_name(BATTERY_NEGATIVE_NODE));
        assert!(negative.matches_node_name("battery_negative_connector_point.001"));

        let positive = ElectricalTerminalAttachment {
            terminal: TerminalPolarity::Positive,
            ..negative
        };
        assert!(!positive.matches_node_name("battery_negative_connector_point.001"));
    }
}
