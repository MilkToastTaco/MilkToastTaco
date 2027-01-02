//! XML-defined liquids and reusable mixed-liquid containers for Game3D.

use std::collections::BTreeMap;

use avian3d::prelude::Mass;
use bevy::camera::primitives::Aabb;
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

use crate::inventory::ItemCatalog;
use crate::player::FollowCamera;
use crate::tool_placement::PlacedToolProp;
use crate::world_interaction::HoldableObject;

const LIQUID_AIM_DISTANCE_METERS: f32 = 24.0;
const LIQUID_AIM_RADIUS_METERS: f32 = 0.65;
const MAX_LIQUID_CAPACITY_LITERS: f32 = 1_000_000.0;

/// A data-defined liquid and its physical and future gameplay properties.
#[derive(Clone, Debug, PartialEq)]
pub struct LiquidDefinition {
    pub id: String,
    pub name: String,
    pub density_kg_per_liter: f32,
    pub flammability: f32,
    pub explosivity: f32,
    pub extreme_heat_threshold_c: Option<f32>,
    pub drinkable: bool,
}

/// Definitions loaded from `data/liquids.xml`, shared by all liquid systems.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct LiquidCatalog {
    liquids: BTreeMap<String, LiquidDefinition>,
}

impl LiquidCatalog {
    pub fn get(&self, id: &str) -> Option<&LiquidDefinition> {
        self.liquids.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &LiquidDefinition> {
        self.liquids.values()
    }

    /// Parses valid liquid rows and skips invalid or duplicate definitions.
    pub fn parse(xml: &str) -> Self {
        let document = match roxmltree::Document::parse(xml) {
            Ok(document) => document,
            Err(error) => {
                crate::logging::warning("liquids", &format!("Invalid liquids.xml: {error}"));
                return Self::default();
            }
        };
        if document.root_element().tag_name().name() != "liquids" {
            crate::logging::warning("liquids", "liquids.xml is missing its <liquids> root");
            return Self::default();
        }

        let mut liquids = BTreeMap::new();
        for node in document
            .root_element()
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "liquid")
        {
            let id = node.attribute("id").map(str::trim).unwrap_or_default();
            let name = child_text(&node, "name");
            let density = child_text(&node, "density_kg_per_liter")
                .and_then(|value| value.parse::<f32>().ok())
                .filter(|value| value.is_finite() && *value > 0.0 && *value <= 1_000.0);
            let flammability = child_text(&node, "flammability")
                .and_then(|value| value.parse::<f32>().ok())
                .filter(|value| value.is_finite() && (0.0..=1.0).contains(value));
            let explosivity = child_text(&node, "explosivity")
                .and_then(|value| value.parse::<f32>().ok())
                .filter(|value| value.is_finite() && (0.0..=1.0).contains(value));
            let drinkable =
                child_text(&node, "drinkable").and_then(|value| value.parse::<bool>().ok());
            let threshold = match child_text(&node, "extreme_heat_threshold_c") {
                Some(value) => match value
                    .parse::<f32>()
                    .ok()
                    .filter(|value| value.is_finite() && (-273.15..=5_000.0).contains(value))
                {
                    Some(value) => Some(value),
                    None => {
                        crate::logging::warning(
                            "liquids",
                            &format!("Liquid {id:?} has an invalid extreme-heat threshold"),
                        );
                        continue;
                    }
                },
                None => None,
            };
            let (
                Some(name),
                Some(density_kg_per_liter),
                Some(flammability),
                Some(explosivity),
                Some(drinkable),
            ) = (name, density, flammability, explosivity, drinkable)
            else {
                crate::logging::warning(
                    "liquids",
                    &format!("Skipped incomplete or invalid liquid definition {id:?}"),
                );
                continue;
            };
            if !valid_liquid_id(id) {
                crate::logging::warning(
                    "liquids",
                    &format!("Skipped liquid with invalid id {id:?}"),
                );
                continue;
            }
            if liquids.contains_key(id) {
                crate::logging::warning(
                    "liquids",
                    &format!("Duplicate liquid id {id:?}; keeping its first definition"),
                );
                continue;
            }
            liquids.insert(
                id.to_string(),
                LiquidDefinition {
                    id: id.to_string(),
                    name,
                    density_kg_per_liter,
                    flammability,
                    explosivity,
                    extreme_heat_threshold_c: threshold,
                    drinkable,
                },
            );
        }
        Self { liquids }
    }
}

/// Persistent volume-by-liquid state for a placed canister or other container.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct LiquidContainer {
    capacity_liters: f32,
    contents_liters: BTreeMap<String, f32>,
}

impl LiquidContainer {
    pub fn new(capacity_liters: f32) -> Result<Self, String> {
        if !capacity_liters.is_finite()
            || !(0.01..=MAX_LIQUID_CAPACITY_LITERS).contains(&capacity_liters)
        {
            return Err("liquid capacity must be between 0.01 and 1,000,000 litres".to_string());
        }
        Ok(Self {
            capacity_liters,
            contents_liters: BTreeMap::new(),
        })
    }

    pub fn capacity_liters(&self) -> f32 {
        self.capacity_liters
    }

    pub fn total_liters(&self) -> f32 {
        self.contents_liters.values().sum()
    }

    pub fn fill_percent(&self) -> f32 {
        (self.total_liters() / self.capacity_liters * 100.0).clamp(0.0, 100.0)
    }

    pub fn is_empty(&self) -> bool {
        self.contents_liters.is_empty()
    }

    pub fn amount_liters(&self, liquid_id: &str) -> f32 {
        self.contents_liters
            .get(liquid_id)
            .copied()
            .unwrap_or_default()
    }

    /// Returns each liquid's volume and share of the mixture, not of capacity.
    pub fn contents(&self) -> impl Iterator<Item = (&str, f32, f32)> {
        let total = self.total_liters();
        self.contents_liters.iter().map(move |(id, liters)| {
            let percent = if total > 0.0 {
                liters / total * 100.0
            } else {
                0.0
            };
            (id.as_str(), *liters, percent)
        })
    }

    /// Adds a whole amount of a known liquid, leaving the container unchanged on failure.
    pub fn add_liquid(
        &mut self,
        liquid_id: &str,
        liters: f32,
        catalog: &LiquidCatalog,
    ) -> Result<(), String> {
        if catalog.get(liquid_id).is_none() {
            return Err(format!("liquid '{liquid_id}' is not in the catalogue"));
        }
        if !liters.is_finite() || liters <= 0.0 {
            return Err("liquid volume must be positive and finite".to_string());
        }
        let next_total = self.total_liters() + liters;
        if !next_total.is_finite() || next_total > self.capacity_liters {
            return Err(format!(
                "adding {liters:.2} L would exceed the {:.2} L container capacity",
                self.capacity_liters
            ));
        }
        let new_amount = self.amount_liters(liquid_id) + liters;
        if !new_amount.is_finite() {
            return Err("liquid volume exceeds the supported range".to_string());
        }
        self.contents_liters
            .insert(liquid_id.to_string(), new_amount);
        Ok(())
    }

    /// Removes a whole amount of one liquid without disturbing other mixture components.
    pub fn remove_liquid(&mut self, liquid_id: &str, liters: f32) -> Result<(), String> {
        if !liters.is_finite() || liters <= 0.0 {
            return Err("liquid volume must be positive and finite".to_string());
        }
        let current = self.amount_liters(liquid_id);
        if current == 0.0 {
            return Err(format!("container does not contain liquid '{liquid_id}'"));
        }
        if liters > current {
            return Err(format!(
                "cannot remove {liters:.2} L of '{liquid_id}'; only {current:.2} L is present"
            ));
        }
        let remaining = current - liters;
        if remaining <= f32::EPSILON {
            self.contents_liters.remove(liquid_id);
        } else {
            self.contents_liters
                .insert(liquid_id.to_string(), remaining);
        }
        Ok(())
    }

    pub fn total_mass_kg(
        &self,
        empty_mass_kg: f32,
        catalog: &LiquidCatalog,
    ) -> Result<f32, String> {
        if !empty_mass_kg.is_finite() || empty_mass_kg < 0.0 {
            return Err("empty container mass must be finite and non-negative".to_string());
        }
        self.contents_liters
            .iter()
            .try_fold(empty_mass_kg, |mass_kg, (liquid_id, liters)| {
                let liquid = catalog
                    .get(liquid_id)
                    .ok_or_else(|| format!("liquid '{liquid_id}' is not in the catalogue"))?;
                let total = mass_kg + liters * liquid.density_kg_per_liter;
                total.is_finite().then_some(total).ok_or_else(|| {
                    "total container mass is outside the supported range".to_string()
                })
            })
    }

    pub(crate) fn to_value(&self) -> serde_json::Value {
        serde_json::json!({ "contents_liters": self.contents_liters })
    }

    pub(crate) fn from_value(
        value: &serde_json::Value,
        capacity_liters: f32,
    ) -> Result<Self, String> {
        let raw_contents = value
            .get("contents_liters")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| "liquid container has an invalid contents list".to_string())?;
        let mut container = Self::new(capacity_liters)?;
        for (liquid_id, raw_liters) in raw_contents {
            let liters = raw_liters
                .as_f64()
                .map(|liters| liters as f32)
                .filter(|liters| liters.is_finite() && *liters > 0.0)
                .ok_or_else(|| format!("liquid '{liquid_id}' has an invalid saved volume"))?;
            if !valid_liquid_id(liquid_id) {
                return Err(format!(
                    "liquid container has invalid liquid id '{liquid_id}'"
                ));
            }
            let total = container.total_liters() + liters;
            if !total.is_finite() || total > capacity_liters {
                return Err("saved liquids exceed the container capacity".to_string());
            }
            container.contents_liters.insert(liquid_id.clone(), liters);
        }
        Ok(container)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LiquidsPlugin;

impl Plugin for LiquidsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LiquidCatalog>()
            .add_systems(Startup, load_liquid_catalog)
            .add_systems(EguiPrimaryContextPass, liquid_container_readout);
    }
}

fn load_liquid_catalog(mut commands: Commands) {
    let catalog = match crate::inventory::discover_data_xml("liquids.xml") {
        Some(path) => match std::fs::read_to_string(&path) {
            Ok(xml) => LiquidCatalog::parse(&xml),
            Err(error) => {
                crate::logging::warning(
                    "liquids",
                    &format!("Could not read {}: {error}", path.display()),
                );
                LiquidCatalog::default()
            }
        },
        None => {
            crate::logging::warning("liquids", "Could not locate data/liquids.xml");
            LiquidCatalog::default()
        }
    };
    crate::logging::note(
        "liquids",
        &format!("Loaded {} liquid definitions", catalog.liquids.len()),
    );
    commands.insert_resource(catalog);
}

pub(crate) fn register_placed_liquid_containers(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    placed: NewLiquidContainerItems<'_, '_>,
) {
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for (entity, prop) in &placed {
        let Some(capacity_liters) = catalog
            .get(prop.item_id)
            .and_then(|item| item.liquid_capacity_liters)
        else {
            continue;
        };
        match LiquidContainer::new(capacity_liters) {
            Ok(container) => {
                commands.entity(entity).insert(container);
            }
            Err(error) => crate::logging::warning(
                "liquids",
                &format!(
                    "Could not initialize liquid container item {}: {error}",
                    prop.item_id
                ),
            ),
        }
    }
}

type NewLiquidContainerItems<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static PlacedToolProp),
    (Added<PlacedToolProp>, Without<LiquidContainer>),
>;

type LiquidContainerMassUpdates<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static PlacedToolProp,
        &'static LiquidContainer,
        Option<&'static mut HoldableObject>,
        Option<&'static mut Mass>,
    ),
    Or<(
        Changed<LiquidContainer>,
        Changed<HoldableObject>,
        Changed<Mass>,
    )>,
>;

pub(crate) fn synchronize_liquid_container_mass(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    liquids: Option<Res<LiquidCatalog>>,
    mut containers: LiquidContainerMassUpdates<'_, '_>,
) {
    let (Some(catalog), Some(liquids)) = (catalog.as_deref(), liquids.as_deref()) else {
        return;
    };
    for (entity, prop, container, holdable, mass) in &mut containers {
        let Some(item) = catalog.get(prop.item_id) else {
            continue;
        };
        let Ok(total_mass_kg) = container.total_mass_kg(item.hold_mass_kg, liquids) else {
            crate::logging::warning(
                "liquids",
                &format!(
                    "Could not calculate liquid mass for placed item {}",
                    prop.item_id
                ),
            );
            continue;
        };
        if let Some(mut holdable) = holdable {
            if (holdable.mass_kg() - total_mass_kg).abs() > 0.0001 {
                holdable.set_mass_kg(total_mass_kg);
            }
        }
        if let Some(mut mass) = mass {
            if (mass.0 - total_mass_kg).abs() > 0.0001 {
                mass.0 = total_mass_kg;
            }
        } else {
            commands.entity(entity).insert(Mass(total_mass_kg));
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn liquid_container_readout(
    mut contexts: EguiContexts,
    cameras: Query<&Transform, With<FollowCamera>>,
    catalog: Option<Res<ItemCatalog>>,
    liquids: Res<LiquidCatalog>,
    containers: Query<(&LiquidContainer, &GlobalTransform, &PlacedToolProp)>,
    fillers: Query<(&crate::fuel_bowser::VehicleFuelFiller, &GlobalTransform)>,
    vehicle_tanks: Query<(&LiquidContainer, &crate::vehicle::VehicleInstance)>,
    vehicle_catalog: Option<Res<crate::vehicle_definitions::VehicleCatalog>>,
    nodes: Query<(
        Option<&Name>,
        Option<&Children>,
        Option<&Aabb>,
        Option<&GlobalTransform>,
    )>,
) {
    let (Some(camera), Some(catalog)) = (cameras.single().ok(), catalog.as_deref()) else {
        return;
    };
    let origin = camera.translation;
    let direction = camera.forward().as_vec3();
    let target = containers
        .iter()
        .filter_map(|(container, transform, placed)| {
            let offset = transform.translation() - origin;
            let distance = offset.dot(direction);
            let miss = (offset - direction * distance).length_squared();
            (distance > 0.0
                && distance <= LIQUID_AIM_DISTANCE_METERS
                && miss <= LIQUID_AIM_RADIUS_METERS.powi(2))
            .then(|| {
                catalog
                    .get(placed.item_id)
                    .map(|item| (container, item.name.clone(), distance))
            })
            .flatten()
        })
        .min_by(|left, right| left.2.total_cmp(&right.2));
    let filler_target = fillers
        .iter()
        .filter_map(|(filler, _)| {
            let (container, vehicle) = vehicle_tanks.get(filler.vehicle).ok()?;
            let (minimum, maximum) =
                crate::world_interaction::openable_node_bounds(filler.visual, &nodes)?;
            let distance =
                crate::world_interaction::ray_aabb_distance(origin, direction, minimum, maximum)?;
            if distance > LIQUID_AIM_DISTANCE_METERS {
                return None;
            }
            let name = vehicle_catalog
                .as_deref()
                .and_then(|catalog| {
                    catalog
                        .vehicles
                        .iter()
                        .find(|definition| definition.id == vehicle.definition_id)
                })
                .map_or_else(
                    || "Vehicle fuel tank".to_string(),
                    |definition| format!("{} fuel tank", definition.name),
                );
            Some((container, name, distance))
        })
        .min_by(|left, right| left.2.total_cmp(&right.2));
    let target = target
        .into_iter()
        .chain(filler_target)
        .min_by(|left, right| left.2.total_cmp(&right.2));
    let Some((container, name, _)) = target else {
        return;
    };
    let readout = liquid_readout_text(&name, container, &liquids);
    let Ok(context) = contexts.ctx_mut() else {
        return;
    };
    egui::Area::new(egui::Id::new("mtt_liquid_container_readout"))
        .anchor(egui::Align2::CENTER_TOP, [0.0, 104.0])
        .interactable(false)
        .show(context, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(185))
                .corner_radius(5)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(readout).color(egui::Color32::WHITE));
                });
        });
}

fn liquid_readout_text(name: &str, container: &LiquidContainer, catalog: &LiquidCatalog) -> String {
    let heading = format!(
        "{name}  ·  {:.1} / {:.1} L ({:.0}%)",
        container.total_liters(),
        container.capacity_liters(),
        container.fill_percent()
    );
    if container.is_empty() {
        return format!("{heading}\nEmpty");
    }
    let composition = container
        .contents()
        .map(|(id, _, percent)| {
            let name = catalog
                .get(id)
                .map_or_else(|| format!("Unknown ({id})"), |liquid| liquid.name.clone());
            format!("{name}: {percent:.1}%")
        })
        .collect::<Vec<_>>()
        .join("  ·  ");
    format!("{heading}\n{composition}")
}

fn child_text(node: &roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name() == name)
        .and_then(|child| child.text())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn valid_liquid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::parse_item_catalog;

    fn catalog() -> LiquidCatalog {
        LiquidCatalog::parse(
            r#"<liquids>
                <liquid id="water">
                    <name>Water</name><density_kg_per_liter>1.0</density_kg_per_liter>
                    <flammability>0</flammability><explosivity>0</explosivity><drinkable>true</drinkable>
                </liquid>
                <liquid id="diesel">
                    <name>Diesel</name><density_kg_per_liter>0.84</density_kg_per_liter>
                    <flammability>0.8</flammability><explosivity>0.3</explosivity>
                    <extreme_heat_threshold_c>250</extreme_heat_threshold_c><drinkable>false</drinkable>
                </liquid>
            </liquids>"#,
        )
    }

    #[test]
    fn liquid_catalog_parses_properties_and_skips_invalid_or_duplicate_rows() {
        let catalog = LiquidCatalog::parse(
            r#"<liquids>
                <liquid id="water">
                    <name>Water</name><density_kg_per_liter>1.0</density_kg_per_liter>
                    <flammability>0</flammability><explosivity>0</explosivity><drinkable>true</drinkable>
                </liquid>
                <liquid id="water">
                    <name>Wrong duplicate</name><density_kg_per_liter>1</density_kg_per_liter>
                    <flammability>0</flammability><explosivity>0</explosivity><drinkable>true</drinkable>
                </liquid>
                <liquid id="bad">
                    <name>Bad density</name><density_kg_per_liter>-1</density_kg_per_liter>
                    <flammability>0</flammability><explosivity>0</explosivity><drinkable>false</drinkable>
                </liquid>
            </liquids>"#,
        );
        assert_eq!(catalog.iter().count(), 1);
        let water = catalog.get("water").unwrap();
        assert_eq!(water.name, "Water");
        assert!(water.drinkable);
        assert_eq!(water.density_kg_per_liter, 1.0);
    }

    #[test]
    fn loads_repository_liquid_definitions() {
        let path = crate::inventory::discover_data_xml("liquids.xml")
            .expect("repository data/liquids.xml");
        let xml = std::fs::read_to_string(path).expect("read liquid definitions");
        let catalog = LiquidCatalog::parse(&xml);

        assert_eq!(catalog.iter().count(), 4);
        assert!(catalog.get("water").unwrap().drinkable);
        assert_eq!(catalog.get("diesel").unwrap().density_kg_per_liter, 0.84);
        assert!(
            catalog.get("petrol").unwrap().density_kg_per_liter
                < catalog.get("diesel").unwrap().density_kg_per_liter
        );
        assert!(!catalog.get("engine_oil").unwrap().drinkable);
    }

    #[test]
    fn containers_mix_liquids_measure_volume_percentages_and_calculate_mass() {
        let catalog = catalog();
        let mut container = LiquidContainer::new(200.0).unwrap();
        container.add_liquid("water", 26.0, &catalog).unwrap();
        container.add_liquid("diesel", 174.0, &catalog).unwrap();

        assert_eq!(container.total_liters(), 200.0);
        assert_eq!(container.fill_percent(), 100.0);
        assert_eq!(container.amount_liters("water"), 26.0);
        assert_eq!(container.amount_liters("diesel"), 174.0);
        let mixture = container.contents().collect::<Vec<_>>();
        assert!(
            mixture
                .iter()
                .any(|(id, _, percent)| *id == "water" && *percent == 13.0)
        );
        assert!(
            mixture
                .iter()
                .any(|(id, _, percent)| *id == "diesel" && *percent == 87.0)
        );
        assert!((container.total_mass_kg(15.0, &catalog).unwrap() - 187.16).abs() < 0.001);
    }

    #[test]
    fn container_rejects_unknown_liquids_invalid_volumes_and_over_capacity_fills() {
        let catalog = catalog();
        let mut container = LiquidContainer::new(10.0).unwrap();
        assert!(container.add_liquid("unknown", 1.0, &catalog).is_err());
        assert!(container.add_liquid("water", f32::NAN, &catalog).is_err());
        container.add_liquid("water", 10.0, &catalog).unwrap();
        assert!(container.add_liquid("diesel", 0.01, &catalog).is_err());
        assert_eq!(container.total_liters(), 10.0);
        assert!(container.remove_liquid("water", 11.0).is_err());
        container.remove_liquid("water", 10.0).unwrap();
        assert!(container.is_empty());
    }

    #[test]
    fn container_save_round_trip_keeps_mixture_and_rejects_overfill() {
        let mut container = LiquidContainer::new(200.0).unwrap();
        container.contents_liters.insert("water".to_string(), 26.0);
        container
            .contents_liters
            .insert("diesel".to_string(), 174.0);
        let restored =
            LiquidContainer::from_value(&container.to_value(), 200.0).expect("valid mixture");
        assert_eq!(restored, container);
        assert!(
            LiquidContainer::from_value(
                &serde_json::json!({"contents_liters": {"water": 201.0}}),
                200.0
            )
            .is_err()
        );
    }

    #[test]
    fn placed_item_capacity_registers_a_liquid_container() {
        let items = parse_item_catalog(
            r#"<items>
                <item><item_name>Barrel</item_name><item_id>9018</item_id><weight>15</weight>
                    <liquid_capacity_liters>200</liquid_capacity_liters></item>
            </items>"#,
        );
        let mut app = App::new();
        app.insert_resource(items)
            .add_systems(Update, register_placed_liquid_containers);
        let owner = app.world_mut().spawn_empty().id();
        let barrel = app
            .world_mut()
            .spawn(PlacedToolProp {
                item_id: 9018,
                owner,
                rotation_degrees: 0.0,
                head_angle_degrees: 0.0,
            })
            .id();

        app.update();

        assert_eq!(
            app.world()
                .get::<LiquidContainer>(barrel)
                .unwrap()
                .capacity_liters(),
            200.0
        );
    }

    #[test]
    fn changed_mixture_updates_holdable_and_physics_mass() {
        let liquid_catalog = catalog();
        let items = parse_item_catalog(
            r#"<items>
                <item><item_name>Oil Barrel</item_name><item_id>9018</item_id><weight>15</weight>
                    <hold_mass_kg>15</hold_mass_kg><liquid_capacity_liters>200</liquid_capacity_liters>
                    <placement_model>3D/misc/mtt_oil_barrel1.glb</placement_model></item>
            </items>"#,
        );
        let mut container = LiquidContainer::new(200.0).unwrap();
        container
            .add_liquid("water", 26.0, &liquid_catalog)
            .unwrap();
        container
            .add_liquid("diesel", 174.0, &liquid_catalog)
            .unwrap();

        let mut app = App::new();
        app.insert_resource(liquid_catalog)
            .insert_resource(items)
            .add_systems(Update, synchronize_liquid_container_mass);
        let owner = app.world_mut().spawn_empty().id();
        let barrel = app
            .world_mut()
            .spawn((
                PlacedToolProp {
                    item_id: 9018,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
                HoldableObject::new(0.25, 15.0, 2_000.0).unwrap(),
                Mass(15.0),
                container,
            ))
            .id();

        app.update();

        let expected_mass = 187.16;
        assert!(
            (app.world().get::<HoldableObject>(barrel).unwrap().mass_kg() - expected_mass).abs()
                < 0.001
        );
        assert!((app.world().get::<Mass>(barrel).unwrap().0 - expected_mass).abs() < 0.001);
    }

    #[test]
    fn liquid_hud_shows_capacity_and_mixture_percentages() {
        let catalog = catalog();
        let mut container = LiquidContainer::new(200.0).unwrap();
        container.add_liquid("water", 26.0, &catalog).unwrap();
        container.add_liquid("diesel", 174.0, &catalog).unwrap();
        let readout = liquid_readout_text("Oil Barrel", &container, &catalog);
        assert!(readout.contains("200.0 / 200.0 L (100%)"));
        assert!(readout.contains("Water: 13.0%"));
        assert!(readout.contains("Diesel: 87.0%"));
    }
}
