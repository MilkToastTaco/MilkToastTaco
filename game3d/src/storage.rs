//! Placeable storage containers and their item-capacity rules.

use std::collections::BTreeMap;

use bevy::gltf::GltfAssetLabel;
use bevy::prelude::*;

use crate::inventory::ItemCatalog;
use crate::tool_placement::PlacedToolProp;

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

pub(crate) struct SavedStorageContainer {
    pub(crate) inventory: StorageContainerInventory,
    transform: Transform,
    rotation_degrees: f32,
    head_angle_degrees: f32,
}

pub(crate) fn save_placed_containers(
    world: &World,
    owner: Entity,
) -> Result<serde_json::Value, String> {
    let mut containers = Vec::new();
    for entity in world.iter_entities() {
        let (Some(storage), Some(placed), Some(transform)) = (
            entity.get::<StorageContainerInventory>(),
            entity.get::<PlacedToolProp>(),
            entity.get::<Transform>(),
        ) else {
            continue;
        };
        if placed.owner != owner {
            continue;
        }
        if placed.item_id != storage.item_id {
            return Err(format!(
                "storage container {} has mismatched placed-item data",
                entity.id()
            ));
        }
        if !transform.is_finite() {
            return Err(format!(
                "storage container {} has an invalid transform",
                entity.id()
            ));
        }
        containers.push(serde_json::json!({
            "storage": storage.save_state(),
            "translation": [transform.translation.x, transform.translation.y, transform.translation.z],
            "rotation": [transform.rotation.x, transform.rotation.y, transform.rotation.z, transform.rotation.w],
            "scale": [transform.scale.x, transform.scale.y, transform.scale.z],
            "rotation_degrees": placed.rotation_degrees,
            "head_angle_degrees": placed.head_angle_degrees,
        }));
    }
    Ok(serde_json::Value::Array(containers))
}

pub(crate) fn parse_saved_containers(
    catalog: &ItemCatalog,
    state: &serde_json::Value,
) -> Vec<SavedStorageContainer> {
    let Some(containers) = state.as_array() else {
        crate::logging::warning(
            "storage",
            "save contains an invalid storage containers list; skipping it",
        );
        return Vec::new();
    };
    containers
        .iter()
        .filter_map(|entry| match parse_saved_container(catalog, entry) {
            Ok(container) => Some(container),
            Err(error) => {
                crate::logging::warning(
                    "storage",
                    &format!("Skipping invalid saved storage container: {error}"),
                );
                None
            }
        })
        .collect()
}

fn parse_saved_container(
    catalog: &ItemCatalog,
    state: &serde_json::Value,
) -> Result<SavedStorageContainer, String> {
    let inventory = StorageContainerInventory::from_saved_state(catalog, &state["storage"])?;
    if catalog
        .get(inventory.item_id())
        .and_then(|item| item.placement_model.as_deref())
        .is_none()
    {
        return Err("container's placement model is unavailable".to_string());
    }
    let translation = value_f32_array::<3>(&state["translation"])
        .ok_or_else(|| "container has an invalid position".to_string())?;
    let rotation = value_f32_array::<4>(&state["rotation"])
        .ok_or_else(|| "container has an invalid rotation".to_string())?;
    let scale = value_f32_array::<3>(&state["scale"])
        .filter(|scale| scale.iter().all(|value| *value > 0.0))
        .ok_or_else(|| "container has an invalid scale".to_string())?;
    let rotation_degrees = state["rotation_degrees"]
        .as_f64()
        .map(|value| value as f32)
        .filter(|value| value.is_finite())
        .ok_or_else(|| "container has an invalid heading".to_string())?;
    let head_angle_degrees = state["head_angle_degrees"]
        .as_f64()
        .map(|value| value as f32)
        .filter(|value| value.is_finite())
        .ok_or_else(|| "container has an invalid head angle".to_string())?;
    let mut transform = Transform::from_xyz(translation[0], translation[1], translation[2]);
    transform.rotation = Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]);
    if !transform.rotation.is_finite() || transform.rotation.length_squared() <= f32::EPSILON {
        return Err("container has an invalid rotation".to_string());
    }
    transform.rotation = transform.rotation.normalize();
    transform.scale = Vec3::from_array(scale);
    if !transform.is_finite() {
        return Err("container has an invalid transform".to_string());
    }
    Ok(SavedStorageContainer {
        inventory,
        transform,
        rotation_degrees,
        head_angle_degrees,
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

pub(crate) fn restore_placed_containers(
    world: &mut World,
    owner: Entity,
    catalog: &ItemCatalog,
    containers: Vec<SavedStorageContainer>,
) -> Result<(), String> {
    if !containers.is_empty() && world.get_resource::<AssetServer>().is_none() {
        return Err("asset server is unavailable for restoring storage containers".to_string());
    }
    for container in &containers {
        let item_id = container.inventory.item_id();
        if catalog
            .get(item_id)
            .and_then(|item| item.placement_model.as_deref())
            .is_none()
        {
            return Err(format!("storage item {item_id} has no placement model"));
        }
    }
    let existing = world
        .iter_entities()
        .filter_map(|entity| {
            let placed = entity.get::<PlacedToolProp>()?;
            (placed.owner == owner && entity.contains::<StorageContainerInventory>())
                .then_some(entity.id())
        })
        .collect::<Vec<_>>();
    for entity in existing {
        world.despawn(entity);
    }
    if containers.is_empty() {
        return Ok(());
    }
    let asset_server = world.resource::<AssetServer>().clone();
    for container in containers {
        let item_id = container.inventory.item_id;
        let model_path = catalog
            .get(item_id)
            .and_then(|item| item.placement_model.as_deref())
            .ok_or_else(|| format!("storage item {item_id} has no placement model"))?;
        world.spawn((
            WorldAssetRoot(
                asset_server.load(GltfAssetLabel::Scene(0).from_asset(model_path.to_string())),
            ),
            container.transform,
            PlacedToolProp {
                item_id,
                owner,
                rotation_degrees: container.rotation_degrees,
                head_angle_degrees: container.head_angle_degrees,
            },
            container.inventory,
        ));
    }
    Ok(())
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
                    <storage_capacity_kg>150</storage_capacity_kg></item>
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
