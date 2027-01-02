//! Legal ownership records for individually registered Game3D assets.

use std::collections::{BTreeMap, HashSet};

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::game_time::GameDateTime;

pub const PAPER_RECEIPT_ITEM_ID: i32 = 9010;
pub const VIEW_RECEIPT_ACTION: &str = "view_receipt";
pub const OWNERSHIP_STATE_OWNED: &str = "Owned";
pub const OWNERSHIP_STATE_STOLEN: &str = "Stolen";
pub const OWNERSHIP_STATE_ABANDONED: &str = "Abandoned";
pub const OWNERSHIP_STATE_DISPUTED: &str = "Disputed";
const SAVE_VERSION: u64 = 2;
const MAX_UNITS_PER_PURCHASE: u64 = 100_000;

/// Extensible legal status; known states are constants and new systems can add values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OwnershipState(String);

impl OwnershipState {
    pub fn new(state: impl Into<String>) -> Result<Self, String> {
        let state = state.into();
        if state.trim().is_empty() {
            return Err("ownership state must not be empty".to_string());
        }
        Ok(Self(state))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for OwnershipState {
    fn default() -> Self {
        Self(OWNERSHIP_STATE_OWNED.to_string())
    }
}

/// Stable identity snapshot recorded on purchases and their receipts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnershipIdentity {
    pub id: String,
    pub name: String,
}

impl OwnershipIdentity {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Result<Self, String> {
        let identity = Self {
            id: id.into(),
            name: name.into(),
        };
        identity.validate()?;
        Ok(identity)
    }

    fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err("purchaser name and ID must not be empty".to_string());
        }
        Ok(())
    }
}

/// Generic product data used to register physical units from one purchase.
#[derive(Clone, Debug, PartialEq)]
pub struct PurchaseLine {
    pub asset_type: String,
    pub asset_type_id: String,
    pub display_name: String,
    pub shop_product_id: String,
    pub quantity: u32,
    pub unit_price: f64,
}

/// The immutable purchase facts attached to one registered physical unit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OriginalPurchase {
    pub receipt_id: String,
    pub purchaser: OwnershipIdentity,
    pub purchased_at: GameDateTime,
    pub shop_product_id: String,
    pub unit_price: f64,
}

/// One individually identifiable asset. Registered ownership and possession
/// are separate so a stolen or abandoned item keeps its legal owner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnedAsset {
    pub asset_id: String,
    pub asset_type: String,
    pub asset_type_id: String,
    pub display_name: String,
    pub registered_owner: String,
    pub physical_possessor: Option<String>,
    #[serde(default)]
    pub ownership_state: OwnershipState,
    #[serde(default)]
    pub state: BTreeMap<String, Value>,
    pub original_purchase: OriginalPurchase,
}

/// A non-authoritative document snapshot that points to registry entries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReceiptDocument {
    pub receipt_id: String,
    pub purchaser: OwnershipIdentity,
    pub purchased_at: GameDateTime,
    pub lines: Vec<ReceiptLine>,
    pub total_price: f64,
}

/// One product row on a receipt, including the IDs of its purchased units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReceiptLine {
    pub asset_type: String,
    pub asset_type_id: String,
    pub display_name: String,
    pub quantity: u32,
    pub unit_price: f64,
    pub total_price: f64,
    pub asset_ids: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct OwnershipSave {
    version: u64,
    assets: Vec<OwnedAsset>,
    receipts: Vec<ReceiptDocument>,
}

/// The canonical legal-ownership registry and its purchase documents.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct OwnershipRegistry {
    assets: BTreeMap<String, OwnedAsset>,
    receipts: BTreeMap<String, ReceiptDocument>,
}

impl OwnershipRegistry {
    pub fn asset(&self, asset_id: &str) -> Option<&OwnedAsset> {
        self.assets.get(asset_id)
    }

    pub fn registered_owner(&self, asset_id: &str) -> Option<&str> {
        self.asset(asset_id)
            .map(|asset| asset.registered_owner.as_str())
    }

    pub fn ownership_state(&self, asset_id: &str) -> Option<&OwnershipState> {
        self.asset(asset_id).map(|asset| &asset.ownership_state)
    }

    /// Checks the registry's recorded owner without conflating ownership and possession.
    pub fn player_owns_asset(&self, player_id: &str, asset_id: &str) -> bool {
        self.registered_owner(asset_id) == Some(player_id)
    }

    pub fn assets(&self) -> impl Iterator<Item = &OwnedAsset> {
        self.assets.values()
    }

    pub fn receipt(&self, receipt_id: &str) -> Option<&ReceiptDocument> {
        self.receipts.get(receipt_id)
    }

    pub fn receipts(&self) -> impl Iterator<Item = &ReceiptDocument> {
        self.receipts.values()
    }

    /// Register a complete shop purchase atomically, one registry entry per
    /// physical unit, and return the ID of its receipt document.
    pub fn register_purchase(
        &mut self,
        purchaser: &OwnershipIdentity,
        purchased_at: GameDateTime,
        lines: &[PurchaseLine],
    ) -> Result<String, String> {
        purchaser.validate()?;
        validate_date_time(purchased_at)?;
        if lines.is_empty() {
            return Err("a purchase must contain at least one product".to_string());
        }

        let units = lines.iter().try_fold(0_u64, |total, line| {
            validate_purchase_line(line)?;
            total
                .checked_add(u64::from(line.quantity))
                .ok_or_else(|| "purchase contains too many item units".to_string())
        })?;
        if units > MAX_UNITS_PER_PURCHASE {
            return Err(format!(
                "a single purchase cannot register more than {MAX_UNITS_PER_PURCHASE} units"
            ));
        }

        let mut staged = self.clone();
        let receipt_id = staged.allocate_receipt_id()?;
        let mut receipt_lines = Vec::with_capacity(lines.len());
        let mut total_price = 0.0;

        for line in lines {
            let line_total = line.unit_price * f64::from(line.quantity);
            total_price += line_total;
            if !line_total.is_finite() || !total_price.is_finite() {
                return Err("purchase total is too large to record".to_string());
            }

            let mut asset_ids = Vec::with_capacity(line.quantity as usize);
            for _ in 0..line.quantity {
                let asset_id = staged.allocate_asset_id()?;
                let original_purchase = OriginalPurchase {
                    receipt_id: receipt_id.clone(),
                    purchaser: purchaser.clone(),
                    purchased_at,
                    shop_product_id: line.shop_product_id.clone(),
                    unit_price: line.unit_price,
                };
                staged.assets.insert(
                    asset_id.clone(),
                    OwnedAsset {
                        asset_id: asset_id.clone(),
                        asset_type: line.asset_type.clone(),
                        asset_type_id: line.asset_type_id.clone(),
                        display_name: line.display_name.clone(),
                        registered_owner: purchaser.id.clone(),
                        physical_possessor: Some(purchaser.id.clone()),
                        ownership_state: OwnershipState::default(),
                        state: BTreeMap::new(),
                        original_purchase,
                    },
                );
                asset_ids.push(asset_id);
            }

            receipt_lines.push(ReceiptLine {
                asset_type: line.asset_type.clone(),
                asset_type_id: line.asset_type_id.clone(),
                display_name: line.display_name.clone(),
                quantity: line.quantity,
                unit_price: line.unit_price,
                total_price: line_total,
                asset_ids,
            });
        }

        staged.receipts.insert(
            receipt_id.clone(),
            ReceiptDocument {
                receipt_id: receipt_id.clone(),
                purchaser: purchaser.clone(),
                purchased_at,
                lines: receipt_lines,
                total_price,
            },
        );
        *self = staged;
        Ok(receipt_id)
    }

    /// Record a paid service or consumable without inventing a physical asset.
    pub fn register_service_receipt(
        &mut self,
        purchaser: &OwnershipIdentity,
        purchased_at: GameDateTime,
        service_id: &str,
        display_name: &str,
        total_price: f64,
    ) -> Result<String, String> {
        purchaser.validate()?;
        validate_date_time(purchased_at)?;
        if service_id.trim().is_empty() || display_name.trim().is_empty() {
            return Err("service receipt is missing identifying data".to_string());
        }
        if !total_price.is_finite() || total_price < 0.0 {
            return Err("service receipt has an invalid total".to_string());
        }

        let mut staged = self.clone();
        let receipt_id = staged.allocate_receipt_id()?;
        let receipt = ReceiptDocument {
            receipt_id: receipt_id.clone(),
            purchaser: purchaser.clone(),
            purchased_at,
            lines: vec![ReceiptLine {
                asset_type: "service".to_string(),
                asset_type_id: service_id.to_string(),
                display_name: display_name.to_string(),
                quantity: 1,
                unit_price: total_price,
                total_price,
                asset_ids: Vec::new(),
            }],
            total_price,
        };
        validate_receipt(&receipt)?;
        staged.receipts.insert(receipt_id.clone(), receipt);
        *self = staged;
        Ok(receipt_id)
    }

    /// Change the legal status while retaining the registered owner and possessor.
    pub fn set_ownership_state(
        &mut self,
        asset_id: &str,
        state: impl Into<String>,
    ) -> Result<(), String> {
        let state = OwnershipState::new(state)?;
        let asset = self
            .assets
            .get_mut(asset_id)
            .ok_or_else(|| format!("asset '{asset_id}' is not registered"))?;
        asset.ownership_state = state;
        Ok(())
    }

    /// Update physical possession without changing registered legal ownership.
    pub fn set_possessor(
        &mut self,
        asset_id: &str,
        possessor: Option<String>,
    ) -> Result<(), String> {
        if possessor
            .as_deref()
            .is_some_and(|possessor| possessor.trim().is_empty())
        {
            return Err("physical possessor ID must not be empty".to_string());
        }
        let asset = self
            .assets
            .get_mut(asset_id)
            .ok_or_else(|| format!("asset '{asset_id}' is not registered"))?;
        asset.physical_possessor = possessor;
        Ok(())
    }

    /// Store extensible state on a registered asset without changing its owner.
    pub fn set_asset_state(
        &mut self,
        asset_id: &str,
        key: impl Into<String>,
        value: Value,
    ) -> Result<(), String> {
        let key = key.into();
        if key.trim().is_empty() {
            return Err("asset state key must not be empty".to_string());
        }
        let asset = self
            .assets
            .get_mut(asset_id)
            .ok_or_else(|| format!("asset '{asset_id}' is not registered"))?;
        asset.state.insert(key, value);
        Ok(())
    }

    fn allocate_asset_id(&mut self) -> Result<String, String> {
        loop {
            let asset_id = format!("asset-{}", Uuid::new_v4());
            if !self.assets.contains_key(&asset_id) {
                return Ok(asset_id);
            }
        }
    }

    fn allocate_receipt_id(&mut self) -> Result<String, String> {
        loop {
            let receipt_id = format!("receipt-{}", Uuid::new_v4());
            if !self.receipts.contains_key(&receipt_id) {
                return Ok(receipt_id);
            }
        }
    }

    fn save_state(&self) -> Result<Value, String> {
        serde_json::to_value(OwnershipSave {
            version: SAVE_VERSION,
            assets: self.assets.values().cloned().collect(),
            receipts: self.receipts.values().cloned().collect(),
        })
        .map_err(|error| format!("could not encode ownership registry: {error}"))
    }

    fn from_saved_state(state: &Value) -> Result<Self, String> {
        if !state.is_object() {
            return Err("ownership save data is not an object".to_string());
        }
        let version = state
            .get("version")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        if version != SAVE_VERSION {
            crate::logging::warning(
                "ownership",
                &format!("ownership save version {version} is being loaded leniently"),
            );
        }

        let mut restored = Self::default();

        if let Some(assets) = state.get("assets").and_then(Value::as_array) {
            for raw_asset in assets {
                match serde_json::from_value::<OwnedAsset>(raw_asset.clone()).and_then(|asset| {
                    validate_asset(&asset)
                        .map_err(serde::de::Error::custom)
                        .map(|()| asset)
                }) {
                    Ok(asset) if !restored.assets.contains_key(&asset.asset_id) => {
                        restored.assets.insert(asset.asset_id.clone(), asset);
                    }
                    Ok(asset) => crate::logging::warning(
                        "ownership",
                        &format!(
                            "save contains duplicate asset ID '{}'; later record skipped",
                            asset.asset_id
                        ),
                    ),
                    Err(error) => crate::logging::warning(
                        "ownership",
                        &format!("save contains an invalid asset record; skipping: {error}"),
                    ),
                }
            }
        } else if state.get("assets").is_some() {
            crate::logging::warning(
                "ownership",
                "save contains an invalid asset list; starting with no asset records",
            );
        }

        if let Some(receipts) = state.get("receipts").and_then(Value::as_array) {
            let mut referenced_assets = HashSet::new();
            for raw_receipt in receipts {
                let parsed = serde_json::from_value::<ReceiptDocument>(raw_receipt.clone())
                    .map_err(|error| error.to_string())
                    .and_then(|receipt| {
                        validate_receipt(&receipt)?;
                        if restored.receipts.contains_key(&receipt.receipt_id) {
                            return Err(format!("duplicate receipt ID '{}'", receipt.receipt_id));
                        }
                        let mut receipt_assets = Vec::new();
                        for asset_id in receipt.lines.iter().flat_map(|line| &line.asset_ids) {
                            let Some(asset) = restored.assets.get(asset_id) else {
                                return Err(format!(
                                    "receipt '{}' references missing asset '{asset_id}'",
                                    receipt.receipt_id
                                ));
                            };
                            if asset.original_purchase.receipt_id != receipt.receipt_id {
                                return Err(format!(
                                    "asset '{asset_id}' points to a different receipt"
                                ));
                            }
                            if referenced_assets.contains(asset_id)
                                || receipt_assets.contains(asset_id)
                            {
                                return Err(format!(
                                    "asset '{asset_id}' is referenced by multiple receipt lines"
                                ));
                            }
                            receipt_assets.push(asset_id.clone());
                        }
                        Ok((receipt, receipt_assets))
                    });
                match parsed {
                    Ok((receipt, receipt_assets)) => {
                        referenced_assets.extend(receipt_assets);
                        restored
                            .receipts
                            .insert(receipt.receipt_id.clone(), receipt);
                    }
                    Err(error) => crate::logging::warning(
                        "ownership",
                        &format!("save contains an invalid receipt; skipping: {error}"),
                    ),
                }
            }
        } else if state.get("receipts").is_some() {
            crate::logging::warning(
                "ownership",
                "save contains an invalid receipt list; starting with no receipt documents",
            );
        }

        Ok(restored)
    }
}

fn validate_purchase_line(line: &PurchaseLine) -> Result<(), String> {
    if line.asset_type.trim().is_empty()
        || line.asset_type_id.trim().is_empty()
        || line.display_name.trim().is_empty()
        || line.shop_product_id.trim().is_empty()
        || line.quantity == 0
    {
        return Err("purchase line has missing identifying data or quantity".to_string());
    }
    if !line.unit_price.is_finite() || line.unit_price < 0.0 {
        return Err(format!(
            "purchase line '{}' has an invalid unit price",
            line.display_name
        ));
    }
    Ok(())
}

fn validate_date_time(date_time: GameDateTime) -> Result<(), String> {
    if date_time.year == 0
        || !(1..=12).contains(&date_time.month)
        || !(1..=30).contains(&date_time.day)
        || date_time.hour >= 24
        || date_time.minute >= 60
        || date_time.second >= 60
    {
        return Err("purchase has an invalid in-game date or time".to_string());
    }
    Ok(())
}

fn validate_asset(asset: &OwnedAsset) -> Result<(), String> {
    if asset.asset_id.trim().is_empty()
        || asset.asset_type.trim().is_empty()
        || asset.asset_type_id.trim().is_empty()
        || asset.display_name.trim().is_empty()
        || asset.registered_owner.trim().is_empty()
        || asset.ownership_state.as_str().trim().is_empty()
        || asset.original_purchase.receipt_id.trim().is_empty()
        || asset.original_purchase.shop_product_id.trim().is_empty()
    {
        return Err("asset record has missing identifying data".to_string());
    }
    if asset
        .physical_possessor
        .as_deref()
        .is_some_and(|possessor| possessor.trim().is_empty())
    {
        return Err("asset record has an empty physical possessor".to_string());
    }
    asset.original_purchase.purchaser.validate()?;
    validate_date_time(asset.original_purchase.purchased_at)?;
    if !asset.original_purchase.unit_price.is_finite() || asset.original_purchase.unit_price < 0.0 {
        return Err("asset record has an invalid purchase price".to_string());
    }
    if asset.state.keys().any(|key| key.trim().is_empty()) {
        return Err("asset record has an empty state key".to_string());
    }
    Ok(())
}

fn validate_receipt(receipt: &ReceiptDocument) -> Result<(), String> {
    if receipt.receipt_id.trim().is_empty() || receipt.lines.is_empty() {
        return Err("receipt has no ID or product lines".to_string());
    }
    receipt.purchaser.validate()?;
    validate_date_time(receipt.purchased_at)?;
    if !receipt.total_price.is_finite() || receipt.total_price < 0.0 {
        return Err("receipt has an invalid total".to_string());
    }
    let mut total = 0.0;
    for line in &receipt.lines {
        if line.asset_type.trim().is_empty()
            || line.asset_type_id.trim().is_empty()
            || line.display_name.trim().is_empty()
            || line.quantity == 0
            || (!line.asset_ids.is_empty() && line.asset_ids.len() != line.quantity as usize)
        {
            return Err("receipt has an invalid product line".to_string());
        }
        if !line.unit_price.is_finite()
            || line.unit_price < 0.0
            || !line.total_price.is_finite()
            || line.total_price < 0.0
            || (line.unit_price * f64::from(line.quantity) - line.total_price).abs() > 1e-6
        {
            return Err("receipt product line has invalid prices".to_string());
        }
        total += line.total_price;
    }
    if !total.is_finite() || (total - receipt.total_price).abs() > 1e-6 {
        return Err("receipt total does not match its product lines".to_string());
    }
    Ok(())
}

pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    world
        .get_resource::<OwnershipRegistry>()
        .ok_or_else(|| "ownership registry is not initialized".to_string())?
        .save_state()
}

pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    let restored = OwnershipRegistry::from_saved_state(state)?;
    let mut registry = world
        .get_resource_mut::<OwnershipRegistry>()
        .ok_or_else(|| "ownership registry is not initialized".to_string())?;
    *registry = restored;
    Ok(())
}

/// Small inventory action opens the saved receipt documents for inspection.
#[derive(Resource, Default)]
pub(crate) struct ReceiptViewer {
    pub(crate) open: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OwnershipPlugin;

impl Plugin for OwnershipPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OwnershipRegistry>()
            .init_resource::<ReceiptViewer>()
            .add_systems(EguiPrimaryContextPass, receipt_window);
    }
}

fn receipt_window(
    mut contexts: EguiContexts,
    mut viewer: ResMut<ReceiptViewer>,
    registry: Res<OwnershipRegistry>,
) {
    if !viewer.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let mut open = viewer.open;
    egui::Window::new("Paper Receipts")
        .id("mtt_game3d_receipts".into())
        .default_width(430.0)
        .default_height(360.0)
        .open(&mut open)
        .show(ctx, |ui| {
            if registry.receipts.is_empty() {
                ui.label("There are no purchase receipts to show.");
                return;
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                for receipt in registry.receipts.values().rev() {
                    egui::CollapsingHeader::new(format!(
                        "{} · {}",
                        receipt.purchased_at, receipt.receipt_id
                    ))
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.label(format!(
                            "Purchased by {} ({})",
                            receipt.purchaser.name, receipt.purchaser.id
                        ));
                        for line in &receipt.lines {
                            if line.asset_ids.is_empty() {
                                ui.label(format!(
                                    "{} · ${:.2}",
                                    line.display_name, line.total_price
                                ));
                            } else {
                                ui.label(format!(
                                    "{} · {} × {} · ${:.2} each · ${:.2}",
                                    line.display_name,
                                    line.asset_type_id,
                                    line.quantity,
                                    line.unit_price,
                                    line.total_price
                                ));
                                ui.label(format!("Asset IDs: {}", line.asset_ids.join(", ")));
                            }
                        }
                        ui.separator();
                        ui.strong(format!("Total: ${:.2}", receipt.total_price));
                    });
                }
            });
        });
    viewer.open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buyer() -> OwnershipIdentity {
        OwnershipIdentity::new("game3d:player_1", "Player").unwrap()
    }

    fn lines() -> Vec<PurchaseLine> {
        vec![PurchaseLine {
            asset_type: "inventory_item".to_string(),
            asset_type_id: "9003".to_string(),
            display_name: "Survey Total Station".to_string(),
            shop_product_id: "total_station".to_string(),
            quantity: 2,
            unit_price: 1200.0,
        }]
    }

    #[test]
    fn purchase_registers_unique_units_and_a_linked_receipt() {
        let mut registry = OwnershipRegistry::default();
        let purchased_at = GameDateTime {
            year: 2,
            month: 3,
            day: 4,
            hour: 5,
            minute: 6,
            second: 7,
        };

        let receipt_id = registry
            .register_purchase(&buyer(), purchased_at, &lines())
            .unwrap();
        let receipt = registry.receipt(&receipt_id).unwrap();
        let assets = receipt.lines[0].asset_ids.clone();

        assert_eq!(registry.assets.len(), 2);
        assert_ne!(assets[0], assets[1]);
        assert_eq!(
            registry.asset(&assets[0]).unwrap().display_name,
            "Survey Total Station"
        );
        assert_eq!(receipt.lines[0].quantity, 2);
        assert_eq!(receipt.lines[0].unit_price, 1200.0);
        assert_eq!(receipt.total_price, 2400.0);
        assert_eq!(
            registry.asset(&assets[0]).unwrap().registered_owner,
            buyer().id
        );
        assert_eq!(
            registry
                .asset(&assets[0])
                .unwrap()
                .original_purchase
                .purchased_at,
            purchased_at
        );
        assert_eq!(
            registry.ownership_state(&assets[0]).unwrap().as_str(),
            OWNERSHIP_STATE_OWNED
        );

        let mut another_registry = OwnershipRegistry::default();
        let another_receipt = another_registry
            .register_purchase(&buyer(), purchased_at, &lines())
            .unwrap();
        let another_asset_id =
            &another_registry.receipt(&another_receipt).unwrap().lines[0].asset_ids[0];
        assert_ne!(assets[0].as_str(), another_asset_id.as_str());
        assert_ne!(receipt_id, another_receipt);
    }

    #[test]
    fn service_receipts_round_trip_without_creating_owned_assets() {
        let mut registry = OwnershipRegistry::default();
        let receipt_id = registry
            .register_service_receipt(
                &buyer(),
                GameDateTime::default(),
                "fuel",
                "Petrol · 20.00 L at $2.00/L",
                40.0,
            )
            .unwrap();
        let receipt = registry.receipt(&receipt_id).unwrap().clone();

        assert_eq!(receipt.total_price, 40.0);
        assert!(receipt.lines[0].asset_ids.is_empty());
        assert_eq!(registry.assets().count(), 0);
        let restored =
            OwnershipRegistry::from_saved_state(&registry.save_state().unwrap()).unwrap();
        assert_eq!(restored.receipt(&receipt_id), Some(&receipt));
    }

    #[test]
    fn possession_and_ownership_state_do_not_change_registered_owner() {
        let mut registry = OwnershipRegistry::default();
        let receipt_id = registry
            .register_purchase(&buyer(), GameDateTime::default(), &lines())
            .unwrap();
        let asset_id = registry.receipt(&receipt_id).unwrap().lines[0].asset_ids[0].clone();

        registry
            .set_possessor(&asset_id, Some("game3d:player_2".to_string()))
            .unwrap();
        registry
            .set_asset_state(&asset_id, "condition", serde_json::json!("worn"))
            .unwrap();
        registry
            .set_ownership_state(&asset_id, OWNERSHIP_STATE_STOLEN)
            .unwrap();

        assert!(registry.player_owns_asset("game3d:player_1", &asset_id));
        assert_eq!(
            registry.registered_owner(&asset_id),
            Some("game3d:player_1")
        );
        assert_eq!(
            registry.ownership_state(&asset_id).unwrap().as_str(),
            OWNERSHIP_STATE_STOLEN
        );

        registry
            .set_ownership_state(&asset_id, "UnderReview")
            .unwrap();
        assert_eq!(
            registry.ownership_state(&asset_id).unwrap().as_str(),
            "UnderReview"
        );
        assert!(registry.player_owns_asset("game3d:player_1", &asset_id));
        let asset = registry.asset(&asset_id).unwrap();
        assert_eq!(asset.registered_owner, "game3d:player_1");
        assert_eq!(asset.physical_possessor.as_deref(), Some("game3d:player_2"));
        assert_eq!(asset.state["condition"], "worn");
    }

    #[test]
    fn save_load_preserves_records_and_skips_duplicate_asset_ids() {
        let mut registry = OwnershipRegistry::default();
        registry
            .register_purchase(&buyer(), GameDateTime::default(), &lines())
            .unwrap();
        let mut saved = registry.save_state().unwrap();
        let duplicate = saved["assets"][0].clone();
        saved["assets"].as_array_mut().unwrap().push(duplicate);

        let restored = OwnershipRegistry::from_saved_state(&saved).unwrap();

        assert_eq!(restored.assets.len(), 2);
        assert_eq!(restored.receipts.len(), 1);
        assert_eq!(
            restored.save_state().unwrap()["receipts"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn older_records_default_to_owned_and_custom_states_persist() {
        let mut registry = OwnershipRegistry::default();
        let receipt_id = registry
            .register_purchase(&buyer(), GameDateTime::default(), &lines())
            .unwrap();
        let asset_id = registry.receipt(&receipt_id).unwrap().lines[0].asset_ids[0].clone();
        registry
            .set_ownership_state(&asset_id, "UnderReview")
            .unwrap();

        let mut saved = registry.save_state().unwrap();
        saved["version"] = Value::from(1);
        for asset in saved["assets"].as_array_mut().unwrap() {
            asset.as_object_mut().unwrap().remove("ownership_state");
        }
        let restored = OwnershipRegistry::from_saved_state(&saved).unwrap();
        assert_eq!(
            restored.ownership_state(&asset_id).unwrap().as_str(),
            OWNERSHIP_STATE_OWNED
        );

        let current_save = registry.save_state().unwrap();
        let restored = OwnershipRegistry::from_saved_state(&current_save).unwrap();
        assert_eq!(
            restored.ownership_state(&asset_id).unwrap().as_str(),
            "UnderReview"
        );
    }

    #[test]
    fn loading_a_saved_registry_replaces_state_without_duplicate_receipts() {
        let mut registry = OwnershipRegistry::default();
        registry
            .register_purchase(&buyer(), GameDateTime::default(), &lines())
            .unwrap();
        let mut world = World::new();
        world.insert_resource(registry);
        let saved = save_state(&world).unwrap();
        world
            .resource_mut::<OwnershipRegistry>()
            .register_purchase(&buyer(), GameDateTime::default(), &lines())
            .unwrap();

        load_state(&mut world, &saved).unwrap();
        load_state(&mut world, &saved).unwrap();

        let restored = world.resource::<OwnershipRegistry>();
        assert_eq!(restored.assets().count(), 2);
        assert_eq!(restored.receipts().count(), 1);
    }

    #[test]
    fn failed_purchase_registration_is_atomic() {
        let mut registry = OwnershipRegistry::default();
        let mut invalid = lines();
        invalid[0].unit_price = f64::NAN;

        assert!(registry
            .register_purchase(&buyer(), GameDateTime::default(), &invalid)
            .is_err());
        assert!(registry.assets.is_empty());
        assert!(registry.receipts.is_empty());
    }
}
