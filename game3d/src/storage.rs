//! Persistent state for placed tools and storage container item-capacity rules.

use std::collections::BTreeMap;

use bevy::gltf::GltfAssetLabel;
use bevy::prelude::*;
use uuid::Uuid;

use crate::electrical::{CarBattery, SolarPanel};
use crate::inventory::ItemCatalog;
use crate::liquids::LiquidContainer;
use crate::tool_placement::PlacedToolProp;
use crate::world_interaction::{NetworkObjectId, OpenableHinge};

/// Inventory attached to one placed storage container.
#[derive(Component, Clone, Debug)]
pub(crate) struct StorageContainerInventory {
    item_id: i32,
    capacity_kg: f64,
    items: BTreeMap<i32, u32>,
}

impl StorageContainerInventory {
    pub(crate) fn new(item_id: i32, capacity_kg: f64) -> Self {
        Self {
            item_id,
            capacity_kg,
            items: BTreeMap::new(),
        }
    }

    pub(crate) fn item_id(&self) -> i32 {
        self.item_id
    }

    pub(crate) fn capacity_kg(&self) -> f64 {
        self.capacity_kg
    }

    pub(crate) fn items(&self) -> impl Iterator<Item = (i32, u32)> + '_ {
        self.items
            .iter()
            .map(|(item_id, quantity)| (*item_id, *quantity))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn weight_kg(&self, catalog: &ItemCatalog) -> f64 {
        self.items
            .iter()
            .filter_map(|(item_id, quantity)| {
                catalog
                    .get(*item_id)
                    .map(|item| item.weight_kg * f64::from(*quantity))
            })
            .sum()
    }

    pub(crate) fn add_one(&mut self, catalog: &ItemCatalog, item_id: i32) -> Result<(), String> {
        let item = catalog
            .get(item_id)
            .ok_or_else(|| format!("item {item_id} is not in the catalogue"))?;
        let quantity = self
            .items
            .get(&item_id)
            .copied()
            .unwrap_or_default()
            .checked_add(1)
            .ok_or_else(|| "storage container item quantity limit reached".to_string())?;
        if self.weight_kg(catalog) + item.weight_kg > self.capacity_kg + 1e-9 {
            return Err(format!(
                "That item would exceed the {:.0} kg storage limit.",
                self.capacity_kg
            ));
        }
        self.items.insert(item_id, quantity);
        Ok(())
    }

    pub(crate) fn remove_one(&mut self, item_id: i32) -> bool {
        let Some(quantity) = self.items.get_mut(&item_id) else {
            return false;
        };
        *quantity -= 1;
        if *quantity == 0 {
            self.items.remove(&item_id);
        }
        true
    }

    pub(crate) fn save_state(&self) -> serde_json::Value {
        let items = self
            .items
            .iter()
            .map(|(item_id, quantity)| (item_id.to_string(), serde_json::Value::from(*quantity)))
            .collect::<serde_json::Map<_, _>>();
        serde_json::json!({
            "item_id": self.item_id,
            "items": items,
        })
    }

    pub(crate) fn from_saved_state(
        catalog: &ItemCatalog,
        state: &serde_json::Value,
    ) -> Result<Self, String> {
        let item_id = state["item_id"]
            .as_i64()
            .and_then(|item_id| i32::try_from(item_id).ok())
            .ok_or_else(|| "storage container has an invalid item id".to_string())?;
        let capacity_kg = catalog
            .get(item_id)
            .and_then(|item| item.storage_capacity_kg)
            .filter(|capacity| capacity.is_finite() && *capacity > 0.0)
            .ok_or_else(|| format!("storage item {item_id} is no longer available"))?;
        let raw_items = state["items"]
            .as_object()
            .ok_or_else(|| "storage container has an invalid item list".to_string())?;
        let mut container = Self::new(item_id, capacity_kg);
        for (raw_id, raw_quantity) in raw_items {
            let item_id = raw_id
                .parse::<i32>()
                .map_err(|_| format!("storage container has invalid item id '{raw_id}'"))?;
            let quantity = raw_quantity
                .as_u64()
                .and_then(|quantity| u32::try_from(quantity).ok())
                .filter(|quantity| *quantity > 0)
                .ok_or_else(|| format!("storage item {item_id} has invalid quantity"))?;
            let item = catalog
                .get(item_id)
                .ok_or_else(|| format!("storage item {item_id} is no longer available"))?;
            let new_weight = container.weight_kg(catalog) + item.weight_kg * f64::from(quantity);
            if new_weight > capacity_kg + 1e-9 {
                return Err(format!(
                    "saved storage items exceed the {:.0} kg capacity",
                    capacity_kg
                ));
            }
            container.items.insert(item_id, quantity);
        }
        Ok(container)
    }
}

pub(crate) struct SavedPlacedTool {
    pub(crate) item_id: i32,
    pub(crate) network_id: Uuid,
    pub(crate) inventory: Option<StorageContainerInventory>,
    pub(crate) liquid_container: Option<LiquidContainer>,
    fuel_nozzle_vehicle_id: Option<u64>,
    battery: Option<CarBattery>,
    solar_panel: Option<SolarPanel>,
    transform: Transform,
    rotation_degrees: f32,
    head_angle_degrees: f32,
    open_angle_degrees: Option<f32>,
}

pub(crate) fn save_placed_tools(world: &World, owner: Entity) -> Result<serde_json::Value, String> {
    let mut tools = Vec::new();
    for entity in world.iter_entities() {
        let (Some(placed), Some(transform)) =
            (entity.get::<PlacedToolProp>(), entity.get::<Transform>())
        else {
            continue;
        };
        if placed.owner != owner {
            continue;
        }
        let storage = entity.get::<StorageContainerInventory>();
        if storage.is_some_and(|storage| placed.item_id != storage.item_id) {
            return Err(format!(
                "placed tool {} has mismatched storage-item data",
                entity.id()
            ));
        }
        if !transform.is_finite()
            || !transform.rotation.is_finite()
            || transform.rotation.length_squared() <= f32::EPSILON
            || !placed.rotation_degrees.is_finite()
            || !placed.head_angle_degrees.is_finite()
        {
            return Err(format!(
                "placed tool {} has invalid transform data",
                entity.id()
            ));
        }
        let saved_transform = match entity.get::<crate::drone::Drone>() {
            Some(drone)
                if world
                    .get_resource::<crate::drone::DroneFlightState>()
                    .is_some_and(|flight| flight.controls(entity.id())) =>
            {
                drone.grounded_transform(transform)
            }
            _ => *transform,
        };
        let mut saved_tool = serde_json::json!({
            "item_id": placed.item_id,
            "network_id": entity
                .get::<NetworkObjectId>()
                .map(|network_id| network_id.0.to_string())
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            "translation": [saved_transform.translation.x, saved_transform.translation.y, saved_transform.translation.z],
            "rotation": [saved_transform.rotation.x, saved_transform.rotation.y, saved_transform.rotation.z, saved_transform.rotation.w],
            "scale": [saved_transform.scale.x, saved_transform.scale.y, saved_transform.scale.z],
            "rotation_degrees": placed.rotation_degrees,
            "head_angle_degrees": placed.head_angle_degrees,
        });
        if let Some(hinge) = entity.get::<OpenableHinge>() {
            if !hinge.angle_degrees.is_finite() {
                return Err(format!(
                    "placed tool {} has an invalid openable angle",
                    entity.id()
                ));
            }
            saved_tool["open_angle_degrees"] = serde_json::Value::from(hinge.angle_degrees);
        }
        if let Some(storage) = storage {
            saved_tool["storage"] = storage.save_state();
        }
        if let Some(container) = entity.get::<LiquidContainer>() {
            saved_tool["liquid_container"] = container.to_value();
        }
        if let Some(vehicle_id) = crate::fuel_bowser::attached_vehicle_id(world, entity.id()) {
            saved_tool["fuel_nozzle_vehicle_id"] = serde_json::Value::from(vehicle_id);
        }
        if let Some(battery) = entity.get::<CarBattery>() {
            if placed.item_id != crate::electrical::CAR_BATTERY_ITEM_ID {
                return Err(format!(
                    "placed tool {} has battery data for a non-battery item",
                    entity.id()
                ));
            }
            saved_tool["battery"] = battery.to_value();
        }
        if let Some(panel) = entity.get::<SolarPanel>() {
            if placed.item_id != crate::electrical::SOLAR_PANEL_ITEM_ID {
                return Err(format!(
                    "placed tool {} has solar-panel data for a non-panel item",
                    entity.id()
                ));
            }
            saved_tool["solar_panel"] = panel.to_value();
        }
        tools.push(saved_tool);
    }
    Ok(serde_json::Value::Array(tools))
}

pub(crate) fn parse_saved_placed_tools(
    catalog: &ItemCatalog,
    state: &serde_json::Value,
) -> Vec<SavedPlacedTool> {
    let Some(tools) = state.as_array() else {
        crate::logging::warning(
            "storage",
            "save contains an invalid placed tools list; skipping it",
        );
        return Vec::new();
    };
    tools
        .iter()
        .filter_map(|entry| match parse_saved_placed_tool(catalog, entry) {
            Ok(tool) => Some(tool),
            Err(error) => {
                crate::logging::warning(
                    "storage",
                    &format!("Skipping invalid saved placed tool: {error}"),
                );
                None
            }
        })
        .collect()
}

fn parse_saved_placed_tool(
    catalog: &ItemCatalog,
    state: &serde_json::Value,
) -> Result<SavedPlacedTool, String> {
    let item_id = state
        .get("item_id")
        .or_else(|| {
            state
                .get("storage")
                .and_then(|storage| storage.get("item_id"))
        })
        .and_then(serde_json::Value::as_i64)
        .and_then(|item_id| i32::try_from(item_id).ok())
        .ok_or_else(|| "placed tool has an invalid item id".to_string())?;
    let network_id = match state.get("network_id") {
        None => Uuid::new_v4(),
        Some(value) => value
            .as_str()
            .ok_or_else(|| "placed tool has an invalid network id".to_string())
            .and_then(|value| {
                Uuid::parse_str(value)
                    .map_err(|_| "placed tool has an invalid network id".to_string())
            })?,
    };
    let item = catalog
        .get(item_id)
        .filter(|item| item.placement_model.is_some())
        .ok_or_else(|| format!("placed item {item_id} has no placement model"))?;
    let inventory = match (item.storage_capacity_kg, state.get("storage")) {
        (Some(_), Some(storage_state)) => {
            let inventory = StorageContainerInventory::from_saved_state(catalog, storage_state)?;
            if inventory.item_id() != item_id {
                return Err("storage contents belong to a different item".to_string());
            }
            Some(inventory)
        }
        (Some(capacity), None) if capacity.is_finite() && capacity > 0.0 => {
            Some(StorageContainerInventory::new(item_id, capacity))
        }
        (Some(_), None) => {
            return Err("storage item has an invalid capacity".to_string());
        }
        (None, Some(_)) => {
            return Err("non-storage item contains saved storage data".to_string());
        }
        (None, None) => None,
    };
    let liquid_container = match (item.liquid_capacity_liters, state.get("liquid_container")) {
        (Some(capacity), Some(saved_container)) => {
            Some(LiquidContainer::from_value(saved_container, capacity)?)
        }
        (Some(capacity), None) => Some(LiquidContainer::new(capacity)?),
        (None, Some(_)) => {
            return Err("non-liquid item contains saved liquid data".to_string());
        }
        (None, None) => None,
    };
    let fuel_nozzle_vehicle_id = match state.get("fuel_nozzle_vehicle_id") {
        Some(value) if item.fuel_bowser.is_some() => Some(
            value
                .as_u64()
                .filter(|id| *id > 0)
                .ok_or_else(|| "fuel nozzle has an invalid vehicle id".to_string())?,
        ),
        Some(_) => return Err("non-bowser item contains fuel nozzle data".to_string()),
        None => None,
    };
    let battery = match (item.battery_capacity_ah, state.get("battery")) {
        (Some(capacity), Some(saved_battery)) => {
            Some(CarBattery::from_value(saved_battery, capacity)?)
        }
        (Some(capacity), None) => Some(CarBattery::new(capacity)?),
        (None, Some(_)) => {
            return Err("non-battery item contains saved battery data".to_string());
        }
        (None, None) => None,
    };
    let solar_panel = match (item.solar_output_ah_per_game_hour, state.get("solar_panel")) {
        (Some(output), Some(saved_panel)) => Some(SolarPanel::from_value(saved_panel, output)?),
        (Some(output), None) => Some(SolarPanel::new(output)?),
        (None, Some(_)) => {
            return Err("non-panel item contains saved solar-panel data".to_string());
        }
        (None, None) => None,
    };
    let translation = value_f32_array::<3>(&state["translation"])
        .ok_or_else(|| "placed tool has an invalid position".to_string())?;
    let rotation = value_f32_array::<4>(&state["rotation"])
        .ok_or_else(|| "placed tool has an invalid rotation".to_string())?;
    let scale = value_f32_array::<3>(&state["scale"])
        .filter(|scale| scale.iter().all(|value| *value > 0.0))
        .ok_or_else(|| "placed tool has an invalid scale".to_string())?;
    let rotation_degrees = saved_angle(state, "rotation_degrees")?;
    let head_angle_degrees = saved_angle(state, "head_angle_degrees")?;
    let open_angle_degrees = if item.openable_node.is_some() {
        let angle = saved_angle(state, "open_angle_degrees")?;
        let min = item.openable_min_angle_degrees.unwrap_or(-90.0);
        let max = item.openable_max_angle_degrees.unwrap_or(90.0);
        if !(min..=max).contains(&angle) {
            return Err("placed tool has an out-of-range openable angle".to_string());
        }
        Some(angle)
    } else if state.get("open_angle_degrees").is_some() {
        return Err("non-openable item contains openable angle data".to_string());
    } else {
        None
    };
    let mut transform = Transform::from_xyz(translation[0], translation[1], translation[2]);
    transform.rotation = Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]);
    if !transform.rotation.is_finite() || transform.rotation.length_squared() <= f32::EPSILON {
        return Err("placed tool has an invalid rotation".to_string());
    }
    transform.rotation = transform.rotation.normalize();
    transform.scale = Vec3::from_array(scale);
    if !transform.is_finite() {
        return Err("placed tool has an invalid transform".to_string());
    }
    Ok(SavedPlacedTool {
        item_id,
        network_id,
        inventory,
        liquid_container,
        fuel_nozzle_vehicle_id,
        battery,
        solar_panel,
        transform,
        rotation_degrees,
        head_angle_degrees,
        open_angle_degrees,
    })
}

fn value_f32_array<const N: usize>(value: &serde_json::Value) -> Option<[f32; N]> {
    let values = value.as_array()?;
    if values.len() != N {
        return None;
    }
    let parsed = values
        .iter()
        .map(|value| {
            let value = value.as_f64()? as f32;
            value.is_finite().then_some(value)
        })
        .collect::<Option<Vec<_>>>()?;
    parsed.try_into().ok()
}

fn saved_angle(state: &serde_json::Value, name: &str) -> Result<f32, String> {
    state.get(name).map_or(Ok(0.0), |value| {
        value
            .as_f64()
            .map(|value| value as f32)
            .filter(|value| value.is_finite())
            .ok_or_else(|| format!("placed tool has an invalid {name}"))
    })
}

pub(crate) fn restore_placed_tools(
    world: &mut World,
    owner: Entity,
    catalog: &ItemCatalog,
    tools: Vec<SavedPlacedTool>,
) -> Result<(), String> {
    if !tools.is_empty() && world.get_resource::<AssetServer>().is_none() {
        return Err("asset server is unavailable for restoring placed tools".to_string());
    }
    for tool in &tools {
        if catalog
            .get(tool.item_id)
            .and_then(|item| item.placement_model.as_deref())
            .is_none()
        {
            return Err(format!(
                "placed item {} has no placement model",
                tool.item_id
            ));
        }
    }
    let existing = world
        .iter_entities()
        .filter_map(|entity| {
            let placed = entity.get::<PlacedToolProp>()?;
            (placed.owner == owner).then_some(entity.id())
        })
        .collect::<Vec<_>>();
    for entity in existing {
        world.despawn(entity);
    }
    if tools.is_empty() {
        return Ok(());
    }
    for tool in tools {
        restore_placed_tool(world, owner, catalog, tool)?;
    }
    Ok(())
}

pub(crate) fn restore_placed_tool(
    world: &mut World,
    owner: Entity,
    catalog: &ItemCatalog,
    tool: SavedPlacedTool,
) -> Result<Entity, String> {
    let model_path = catalog
        .get(tool.item_id)
        .and_then(|item| item.placement_model.as_deref())
        .ok_or_else(|| format!("placed item {} has no placement model", tool.item_id))?;
    let asset_server = world
        .get_resource::<AssetServer>()
        .ok_or_else(|| "asset server is unavailable for restoring placed tools".to_string())?
        .clone();
    let entity = world
        .spawn((
            WorldAssetRoot(
                asset_server.load(GltfAssetLabel::Scene(0).from_asset(model_path.to_string())),
            ),
            NetworkObjectId(tool.network_id),
            tool.transform,
            PlacedToolProp {
                item_id: tool.item_id,
                owner,
                rotation_degrees: tool.rotation_degrees,
                head_angle_degrees: tool.head_angle_degrees,
            },
        ))
        .id();
    if let Some(angle_degrees) = tool.open_angle_degrees {
        world
            .entity_mut(entity)
            .insert(OpenableHinge::with_angle(angle_degrees));
    }
    if let Some(battery) = tool.battery {
        world.entity_mut(entity).insert(battery);
    }
    if let Some(panel) = tool.solar_panel {
        world.entity_mut(entity).insert(panel);
    }
    if let Some(inventory) = tool.inventory {
        world.entity_mut(entity).insert(inventory);
    }
    if let Some(container) = tool.liquid_container {
        world.entity_mut(entity).insert(container);
    }
    if let Some(vehicle_id) = tool.fuel_nozzle_vehicle_id {
        world
            .entity_mut(entity)
            .insert(crate::fuel_bowser::PendingFuelNozzleAttachment(vehicle_id));
    }
    Ok(entity)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StoragePlugin;

impl Plugin for StoragePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, add_storage_to_placed_containers);
    }
}

type NewlyPlacedStorageProps<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static PlacedToolProp),
    (Added<PlacedToolProp>, Without<StorageContainerInventory>),
>;

fn add_storage_to_placed_containers(
    mut commands: Commands,
    catalog: Option<Res<ItemCatalog>>,
    placed: NewlyPlacedStorageProps<'_, '_>,
) {
    let Some(catalog) = catalog.as_deref() else {
        return;
    };
    for (entity, prop) in &placed {
        let Some(capacity_kg) = catalog
            .get(prop.item_id)
            .and_then(|item| item.storage_capacity_kg)
        else {
            continue;
        };
        commands
            .entity(entity)
            .insert(StorageContainerInventory::new(prop.item_id, capacity_kg));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::parse_item_catalog;

    fn catalog() -> ItemCatalog {
        parse_item_catalog(
            r#"<items>
                <item><item_name>Light part</item_name><item_id>1</item_id><weight>50</weight></item>
                <item><item_name>Heavy part</item_name><item_id>2</item_id><weight>100.01</weight></item>
                <item><item_name>Storage Container</item_name><item_id>9007</item_id><weight>10</weight>
                    <storage_capacity_kg>150</storage_capacity_kg>
                    <placement_model>3D/misc/mtt_storage_crate_military_green1.glb</placement_model></item>
                <item><item_name>Car Battery</item_name><item_id>9015</item_id><weight>18</weight>
                    <battery_capacity_ah>100</battery_capacity_ah>
                    <placement_model>3D/misc/mtt_generic_car_battery_with_terminals.glb</placement_model></item>
                <item><item_name>Medium Solar Panel</item_name><item_id>9016</item_id><weight>25</weight>
                    <solar_output_ah_per_game_hour>2</solar_output_ah_per_game_hour>
                    <placement_model>3D/misc/mtt_generic_solar_panel_medium.glb</placement_model></item>
                <item><item_name>Oil Barrel</item_name><item_id>9018</item_id><weight>15</weight>
                    <hold_mass_kg>15</hold_mass_kg><liquid_capacity_liters>200</liquid_capacity_liters>
                    <placement_model>3D/misc/mtt_oil_barrel1.glb</placement_model></item>
            </items>"#,
        )
    }

    #[test]
    fn storage_container_enforces_capacity_and_round_trips_contents() {
        let catalog = catalog();
        let mut container = StorageContainerInventory::new(9007, 150.0);
        container.add_one(&catalog, 1).unwrap();
        container.add_one(&catalog, 1).unwrap();
        container.add_one(&catalog, 1).unwrap();
        assert_eq!(container.weight_kg(&catalog), 150.0);
        assert!(container.add_one(&catalog, 1).is_err());
        assert!(container.add_one(&catalog, 2).is_err());

        let mut restored =
            StorageContainerInventory::from_saved_state(&catalog, &container.save_state()).unwrap();
        assert_eq!(restored.items().collect::<Vec<_>>(), vec![(1, 3)]);
        assert!(restored.remove_one(1));
        assert_eq!(restored.weight_kg(&catalog), 100.0);
    }

    #[test]
    fn loading_rejects_unknown_items_and_overweight_saved_contents() {
        let catalog = catalog();
        let base = serde_json::json!({
            "item_id": 9007,
            "capacity_kg": 150.0,
            "items": { "2": 2 }
        });
        assert!(StorageContainerInventory::from_saved_state(&catalog, &base).is_err());
        let unknown = serde_json::json!({
            "item_id": 9007,
            "capacity_kg": 150.0,
            "items": { "999": 1 }
        });
        assert!(StorageContainerInventory::from_saved_state(&catalog, &unknown).is_err());
    }

    #[test]
    fn legacy_storage_container_records_load_as_placed_tools() {
        let legacy = serde_json::json!([{
            "storage": { "item_id": 9007, "items": { "1": 1 } },
            "translation": [1.0, 0.0, 2.0],
            "rotation": [0.0, 0.0, 0.258819, 0.965926],
            "scale": [1.0, 1.0, 1.0],
            "rotation_degrees": 30.0,
            "head_angle_degrees": 0.0
        }]);

        let placed = parse_saved_placed_tools(&catalog(), &legacy);

        assert_eq!(placed.len(), 1);
        assert_eq!(placed[0].item_id, 9007);
        assert_eq!(placed[0].rotation_degrees, 30.0);
        assert_eq!(
            placed[0]
                .inventory
                .as_ref()
                .unwrap()
                .items()
                .collect::<Vec<_>>(),
            vec![(1, 1)]
        );
        assert!(!placed[0].network_id.is_nil());
    }

    #[test]
    fn placed_tool_save_preserves_its_network_identity() {
        let catalog = catalog();
        let mut world = World::new();
        let owner = world.spawn_empty().id();
        let network_id = Uuid::new_v4();
        world.spawn((
            Transform::from_xyz(2.0, 0.0, 3.0),
            NetworkObjectId(network_id),
            PlacedToolProp {
                item_id: 9007,
                owner,
                rotation_degrees: 30.0,
                head_angle_degrees: 0.0,
            },
        ));

        let saved = save_placed_tools(&world, owner).unwrap();
        assert_eq!(saved[0]["network_id"], network_id.to_string());
        let restored = parse_saved_placed_tools(&catalog, &saved);
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].network_id, network_id);
    }

    #[test]
    fn placed_battery_save_keeps_its_unique_identity() {
        let catalog = catalog();
        let mut world = World::new();
        let owner = world.spawn_empty().id();
        let battery = CarBattery::new(100.0).unwrap();
        let battery_id = battery.id();
        world.spawn((
            Transform::from_xyz(2.0, 0.0, 3.0),
            PlacedToolProp {
                item_id: crate::electrical::CAR_BATTERY_ITEM_ID,
                owner,
                rotation_degrees: 0.0,
                head_angle_degrees: 0.0,
            },
            battery,
        ));

        let state = save_placed_tools(&world, owner).unwrap();
        let restored = parse_saved_placed_tools(&catalog, &state);

        assert_eq!(restored.len(), 1);
        assert_eq!(
            restored[0].battery.as_ref().map(CarBattery::id),
            Some(battery_id)
        );
        assert_eq!(
            restored[0].battery.as_ref().map(CarBattery::charge_percent),
            Some(0.0)
        );
    }

    #[test]
    fn placed_solar_panel_save_keeps_its_unique_identity() {
        let catalog = catalog();
        let mut world = World::new();
        let owner = world.spawn_empty().id();
        let panel = SolarPanel::new(2.0).unwrap();
        let panel_id = panel.id();
        world.spawn((
            Transform::from_xyz(2.0, 0.0, 3.0),
            PlacedToolProp {
                item_id: crate::electrical::SOLAR_PANEL_ITEM_ID,
                owner,
                rotation_degrees: 0.0,
                head_angle_degrees: 0.0,
            },
            panel,
        ));

        let state = save_placed_tools(&world, owner).unwrap();
        let restored = parse_saved_placed_tools(&catalog, &state);

        assert_eq!(restored.len(), 1);
        assert_eq!(
            restored[0].solar_panel.as_ref().map(SolarPanel::id),
            Some(panel_id)
        );
        assert_eq!(
            restored[0]
                .solar_panel
                .as_ref()
                .map(SolarPanel::output_ah_per_game_hour),
            Some(2.0)
        );
    }

    #[test]
    fn bowser_attachment_survives_placed_object_snapshot() {
        let catalog = parse_item_catalog(include_str!("../../data/items.xml"));
        let mut world = World::new();
        let owner = world.spawn_empty().id();
        world.spawn((
            Transform::default(),
            PlacedToolProp {
                item_id: 9019,
                owner,
                rotation_degrees: 0.0,
                head_angle_degrees: 0.0,
            },
            crate::fuel_bowser::PendingFuelNozzleAttachment(42),
        ));

        let saved = save_placed_tools(&world, owner).unwrap();
        let restored = parse_saved_placed_tools(&catalog, &saved);
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].fuel_nozzle_vehicle_id, Some(42));
    }

    #[test]
    fn placed_liquid_mixture_survives_world_save_and_load_parsing() {
        let catalog = catalog();
        let mut world = World::new();
        let owner = world.spawn_empty().id();
        let container = LiquidContainer::from_value(
            &serde_json::json!({
                "contents_liters": { "water": 26.0, "diesel": 174.0 }
            }),
            200.0,
        )
        .unwrap();
        world.spawn((
            Transform::from_xyz(2.0, 0.0, 3.0),
            PlacedToolProp {
                item_id: 9018,
                owner,
                rotation_degrees: 0.0,
                head_angle_degrees: 0.0,
            },
            container,
        ));

        let saved = save_placed_tools(&world, owner).unwrap();
        let restored = parse_saved_placed_tools(&catalog, &saved);

        assert_eq!(restored.len(), 1);
        let container = restored[0]
            .liquid_container
            .as_ref()
            .expect("saved liquid container");
        assert_eq!(container.amount_liters("water"), 26.0);
        assert_eq!(container.amount_liters("diesel"), 174.0);
    }

    #[test]
    fn placed_openable_angle_survives_save_and_load_parsing() {
        let catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Door</item_name><item_id>9017</item_id><weight>25</weight>
                    <placement_model>3D/misc/door.glb</placement_model>
                    <openable_node>door</openable_node><openable_rotation_axis>y</openable_rotation_axis>
                    <openable_min_angle_degrees>-90</openable_min_angle_degrees>
                    <openable_max_angle_degrees>90</openable_max_angle_degrees>
                    <openable_drag_degrees_per_pixel>0.5</openable_drag_degrees_per_pixel>
                </item>
            </items>"#,
        );
        let mut world = World::new();
        let owner = world.spawn_empty().id();
        world.spawn((
            Transform::default(),
            PlacedToolProp {
                item_id: 9017,
                owner,
                rotation_degrees: 0.0,
                head_angle_degrees: 0.0,
            },
            OpenableHinge::with_angle(42.5),
        ));

        let saved = save_placed_tools(&world, owner).unwrap();
        assert_eq!(saved[0]["open_angle_degrees"], 42.5);
        let restored = parse_saved_placed_tools(&catalog, &saved);
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].open_angle_degrees, Some(42.5));
    }

    #[test]
    fn placed_storage_containers_get_capacity_from_the_item_catalog() {
        let mut app = App::new();
        app.insert_resource(catalog()).add_plugins(StoragePlugin);
        let owner = app.world_mut().spawn_empty().id();
        let container = app
            .world_mut()
            .spawn((
                Transform::default(),
                PlacedToolProp {
                    item_id: 9007,
                    owner,
                    rotation_degrees: 0.0,
                    head_angle_degrees: 0.0,
                },
            ))
            .id();

        app.update();

        let storage = app
            .world()
            .get::<StorageContainerInventory>(container)
            .expect("placed storage container is initialized");
        assert_eq!(storage.capacity_kg(), 150.0);
        assert!(storage.is_empty());
    }
}
