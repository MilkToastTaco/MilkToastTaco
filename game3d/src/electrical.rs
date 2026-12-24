//! Electrical components and readouts for placeable power equipment.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use serde_json::Value;
use uuid::Uuid;

use crate::player::FollowCamera;
use crate::tool_placement::PlacedToolProp;

pub(crate) const CAR_BATTERY_ITEM_ID: i32 = 9015;
pub(crate) const BATTERY_POSITIVE_NODE: &str = "battery_positive_connector_point";
pub(crate) const BATTERY_NEGATIVE_NODE: &str = "battery_negative_connector_point";

const BATTERY_AIM_DISTANCE_METERS: f32 = 24.0;
const BATTERY_AIM_RADIUS_METERS: f32 = 0.65;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatteryTerminal {
    Positive,
    Negative,
}

impl BatteryTerminal {
    pub(crate) fn node_name(self) -> &'static str {
        match self {
            Self::Positive => BATTERY_POSITIVE_NODE,
            Self::Negative => BATTERY_NEGATIVE_NODE,
        }
    }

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
pub(crate) struct BatteryTerminalAttachment {
    pub(crate) battery_id: Uuid,
    pub(crate) terminal: BatteryTerminal,
}

impl BatteryTerminalAttachment {
    pub(crate) fn to_value(self) -> Value {
        serde_json::json!({
            "battery_id": self.battery_id.to_string(),
            "terminal": self.terminal.as_str(),
        })
    }

    pub(crate) fn from_value(value: &Value) -> Result<Self, String> {
        let battery_id = value
            .get("battery_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| "wire terminal has an invalid battery ID".to_string())?;
        let terminal = value
            .get("terminal")
            .and_then(Value::as_str)
            .and_then(BatteryTerminal::parse)
            .ok_or_else(|| "wire terminal has an invalid polarity".to_string())?;
        Ok(Self {
            battery_id,
            terminal,
        })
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

/// Find the named positive or negative connector node beneath a battery model.
pub(crate) fn terminal_world_position(
    battery: Entity,
    terminal: BatteryTerminal,
    root_children: &Query<&Children>,
    nodes: &Query<(Option<&Name>, Option<&Children>, Option<&GlobalTransform>)>,
) -> Option<Vec3> {
    let mut pending = root_children.get(battery).ok()?.iter().collect::<Vec<_>>();
    while let Some(entity) = pending.pop() {
        let Ok((name, children, transform)) = nodes.get(entity) else {
            continue;
        };
        if name.is_some_and(|name| name.as_str() == terminal.node_name()) {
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
        app.add_systems(EguiPrimaryContextPass, battery_charge_readout);
    }
}

fn battery_charge_readout(
    mut contexts: EguiContexts,
    cameras: Query<&Transform, With<FollowCamera>>,
    batteries: Query<(&CarBattery, &GlobalTransform), With<PlacedToolProp>>,
) {
    let Some((battery, _)) = cameras.single().ok().and_then(|camera| {
        let origin = camera.translation;
        let direction = camera.forward().as_vec3();
        batteries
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
            .min_by(|left, right| left.1.total_cmp(&right.1))
    }) else {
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
                    ui.label(
                        egui::RichText::new(format!(
                            "Car Battery  ·  {:.0}%  ({:.1} / {:.0} Ah)",
                            battery.charge_percent(),
                            battery.charge_ah(),
                            battery.capacity_ah()
                        ))
                        .color(egui::Color32::WHITE),
                    );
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
    fn terminal_attachment_round_trips_polarity_and_battery_id() {
        let attachment = BatteryTerminalAttachment {
            battery_id: Uuid::new_v4(),
            terminal: BatteryTerminal::Negative,
        };
        assert_eq!(
            BatteryTerminalAttachment::from_value(&attachment.to_value()).unwrap(),
            attachment
        );
    }
}
