//! XML-backed Game3D shop and inventory purchases.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

use crate::editor::EditorState;
use crate::finance_menu::FinanceMenu;
use crate::inventory::{InventoryMenu, ItemCatalog, PlayerInventory, RadialMenu};
use crate::jobs::JobBoardMenu;
use crate::performance::PerformancePanel;
use crate::tool_placement::ToolPlacementState;
use crate::vehicle_menu::VehicleMenu;
use crate::wallet::{Account, CardKind, GAME3D_PLAYER_OWNER, Wallet};

const MAX_PRODUCT_PRICE: f64 = 1.0e15;

#[derive(Clone, Debug, PartialEq)]
pub struct ShopProduct {
    pub id: String,
    pub category: String,
    pub product_type: String,
    pub item_id: Option<i32>,
    pub name: Option<String>,
    pub price: f64,
}

#[derive(Resource, Clone, Debug, Default)]
pub struct ShopCatalog {
    products: Vec<ShopProduct>,
}

impl ShopCatalog {
    pub fn products(&self) -> &[ShopProduct] {
        &self.products
    }

    fn from_xml(xml: &str) -> Result<(Self, Vec<String>), String> {
        let document = roxmltree::Document::parse(xml)
            .map_err(|error| format!("could not parse shop XML: {error}"))?;
        let root = document.root_element();
        if root.tag_name().name() != "shop" {
            return Err("shop XML root element must be <shop>".to_string());
        }

        let mut products = Vec::new();
        let mut ids = BTreeSet::new();
        let mut warnings = Vec::new();
        for category in root
            .children()
            .filter(|node| node.is_element() && node.tag_name().name() == "category")
        {
            let Some(category_name) = category
                .attribute("label")
                .or_else(|| category.attribute("name"))
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                warnings.push("shop category without a label was skipped".to_string());
                continue;
            };
            for node in category
                .children()
                .filter(|node| node.is_element() && node.tag_name().name() == "product")
            {
                match parse_product(node, category_name) {
                    Ok(product) if ids.insert(product.id.clone()) => products.push(product),
                    Ok(product) => warnings.push(format!(
                        "duplicate shop product '{}'; later entry skipped",
                        product.id
                    )),
                    Err(error) => warnings.push(error),
                }
            }
        }
        Ok((Self { products }, warnings))
    }
}

fn parse_product(node: roxmltree::Node<'_, '_>, category: &str) -> Result<ShopProduct, String> {
    let id = node
        .attribute("id")
        .map(str::trim)
        .filter(|value| valid_id(value))
        .ok_or_else(|| format!("invalid shop product ID in category '{category}'"))?;
    let product_type = node
        .attribute("type")
        .map(str::trim)
        .filter(|value| valid_id(value))
        .ok_or_else(|| format!("shop product '{id}' has no valid type"))?;
    let item_id = node
        .attribute("item_id")
        .map(|value| {
            value
                .parse::<i32>()
                .map_err(|_| format!("shop product '{id}' has an invalid item_id"))
        })
        .transpose()?;
    if product_type == "item" && item_id.is_none() {
        return Err(format!("shop item '{id}' has no item_id"));
    }
    let price = node
        .attribute("price")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|price| price.is_finite() && (0.0..=MAX_PRODUCT_PRICE).contains(price))
        .ok_or_else(|| format!("shop product '{id}' has an invalid price"))?;
    let name = node
        .attribute("name")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    if product_type != "item" && name.is_none() {
        return Err(format!("shop product '{id}' needs a display name"));
    }
    Ok(ShopProduct {
        id: id.to_string(),
        category: category.to_string(),
        product_type: product_type.to_string(),
        item_id,
        name,
        price,
    })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_-.".contains(character))
}

fn discover_shop_xml() -> Option<PathBuf> {
    if let Ok(mut directory) = std::env::current_dir() {
        loop {
            let candidate = directory.join("data").join("shop3d.xml");
            if candidate.is_file() {
                return Some(candidate);
            }
            if !directory.pop() {
                break;
            }
        }
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("data")
        .join("shop3d.xml");
    manifest.is_file().then_some(manifest)
}

fn load_shop_catalog(mut commands: Commands) {
    let catalog = match discover_shop_xml() {
        Some(path) => match std::fs::read_to_string(&path) {
            Ok(xml) => match ShopCatalog::from_xml(&xml) {
                Ok((catalog, warnings)) => {
                    for warning in warnings {
                        crate::logging::warning("shop", &warning);
                    }
                    catalog
                }
                Err(error) => {
                    crate::logging::warning("shop", &error);
                    ShopCatalog::default()
                }
            },
            Err(error) => {
                crate::logging::warning(
                    "shop",
                    &format!("Could not read shop catalog '{}': {error}", path.display()),
                );
                ShopCatalog::default()
            }
        },
        None => {
            crate::logging::warning("shop", "Could not locate data/shop3d.xml");
            ShopCatalog::default()
        }
    };
    crate::logging::note(
        "shop",
        &format!("Loaded {} shop products", catalog.products.len()),
    );
    commands.insert_resource(catalog);
}

#[derive(Resource, Default)]
pub(crate) struct ShopMenu {
    pub(crate) open: bool,
    status: Option<String>,
    pending_purchase: Option<String>,
    selected_account: String,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShopPlugin;

impl Plugin for ShopPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ShopMenu>()
            .init_resource::<ShopCatalog>()
            .add_systems(Startup, load_shop_catalog)
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_shop_menu, shop_menu).chain(),
            );
    }
}

#[allow(clippy::too_many_arguments)]
fn toggle_shop_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut menu: ResMut<ShopMenu>,
    inventory: ResMut<InventoryMenu>,
    radial: ResMut<RadialMenu>,
    editor: Res<EditorState>,
    finance: Res<FinanceMenu>,
    configuration: Res<crate::configuration::ConfigurationMenu>,
    performance: Res<PerformancePanel>,
    vehicles: Res<VehicleMenu>,
    jobs: Res<JobBoardMenu>,
    placement: Res<ToolPlacementState>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if !shop_toggle_requested(&keys, typing, menu.open) {
        return;
    }
    if menu.open {
        menu.open = false;
        menu.status = None;
        menu.pending_purchase = None;
        menu.selected_account.clear();
        return;
    }
    if editor.open
        || inventory.open
        || radial.open
        || finance.open
        || performance.open
        || configuration.open
        || vehicles.open
        || jobs.open
        || placement.active
    {
        return;
    }
    menu.open = true;
}

fn shop_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool, is_open: bool) -> bool {
    keys.just_pressed(KeyCode::KeyP) && (!typing || is_open)
}

fn purchase_item(
    product: &ShopProduct,
    item_catalog: &ItemCatalog,
    inventory: &mut PlayerInventory,
    wallet: &mut Wallet,
    account_id: &str,
) -> Result<(), String> {
    if product.product_type != "item" {
        return Err(format!(
            "{} purchases are not available yet",
            product.product_type
        ));
    }
    let item_id = product
        .item_id
        .ok_or_else(|| format!("shop product '{}' has no item ID", product.id))?;
    let item = item_catalog
        .get(item_id)
        .ok_or_else(|| format!("item {item_id} is missing from the item catalog"))?;
    if !inventory.can_add(item_catalog, item_id, 1) {
        return Err("That item would exceed your carry-weight limit.".to_string());
    }
    inventory.add(item_catalog, item_id, 1)?;
    match wallet.system_mut().pay_with_card(
        GAME3D_PLAYER_OWNER,
        account_id,
        product.price,
        &format!("Shop purchase: {}", item.name),
    ) {
        Ok(_) => Ok(()),
        Err(error) => undo_added_item(
            inventory,
            item_id,
            format!("Could not charge for {}: {error}", item.name),
        ),
    }
}

fn undo_added_item(
    inventory: &mut PlayerInventory,
    item_id: i32,
    error: String,
) -> Result<(), String> {
    if inventory.drop_from_storage(item_id) {
        Err(error)
    } else {
        Err(format!(
            "{error} The inventory could not roll back the added item."
        ))
    }
}

fn payment_account_label(account: &Account) -> String {
    match account.kind {
        CardKind::Debit => format!(
            "{} Debit ({}) - ${:.2} available",
            account.bank_id, account.number, account.balance
        ),
        CardKind::Credit => format!(
            "{} Credit ({}) - ${:.2} available, ${:.2} owed",
            account.bank_id,
            account.number,
            (account.credit_limit - account.debt).max(0.0),
            account.debt
        ),
    }
}

fn shop_menu(
    mut contexts: EguiContexts,
    mut menu: ResMut<ShopMenu>,
    shop: Option<Res<ShopCatalog>>,
    items: Option<Res<ItemCatalog>>,
    mut wallet: Option<ResMut<Wallet>>,
    mut players: Query<&mut PlayerInventory, With<crate::player::Player>>,
) {
    if !menu.open {
        menu.pending_purchase = None;
        menu.selected_account.clear();
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let accounts = wallet
        .as_deref()
        .map(|wallet| wallet.accounts(GAME3D_PLAYER_OWNER))
        .unwrap_or_default();
    let mut open = menu.open;
    let mut status = menu.status.clone();
    let mut pending_purchase = menu.pending_purchase.clone();
    let mut selected_account = menu.selected_account.clone();
    if !accounts
        .iter()
        .any(|account| account.card_id == selected_account)
    {
        selected_account.clear();
    }
    egui::Window::new("Shop (P)")
        .id("mtt_game3d_shop".into())
        .default_pos([80.0, 100.0])
        .default_width(620.0)
        .default_height(500.0)
        .resizable(true)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(
                "Choose a bank account at checkout. Debit cards spend their balance; credit cards add to debt.",
            );
            if accounts.is_empty() {
                ui.weak("Open a personal bank account from Finances before buying.");
            }
            ui.separator();

            let Some(shop) = shop.as_deref() else {
                ui.weak("The shop catalog is still loading.");
                return;
            };
            let Some(items) = items.as_deref() else {
                ui.weak("The item catalog is still loading.");
                return;
            };
            let categories = shop.products().iter().cloned().fold(
                BTreeMap::<String, Vec<ShopProduct>>::new(),
                |mut groups, product| {
                    groups
                        .entry(product.category.clone())
                        .or_default()
                        .push(product);
                    groups
                },
            );
            egui::ScrollArea::vertical().show(ui, |ui| {
                if categories.is_empty() {
                    ui.weak("There are no items for sale right now.");
                }
                for (category, products) in categories {
                    egui::CollapsingHeader::new(category)
                        .default_open(true)
                        .show(ui, |ui| {
                            for product in products {
                                let item = product.item_id.and_then(|id| items.get(id));
                                let name = item
                                    .map(|item| item.name.as_str())
                                    .or(product.name.as_deref())
                                    .unwrap_or("Unavailable item");
                                ui.horizontal(|ui| {
                                    ui.label(name);
                                    ui.label(format!("${:.2}", product.price));
                                    let supported = product.product_type == "item"
                                        && item.is_some()
                                        && players.iter().next().is_some()
                                        && wallet.is_some();
                                    let button = ui
                                        .add_enabled(supported, egui::Button::new("Buy"))
                                        .on_hover_text(if supported {
                                            "Choose a bank account to pay for this item."
                                        } else {
                                            "This shop product is not available yet."
                                        });
                                    if button.clicked() {
                                        pending_purchase = Some(product.id.clone());
                                        selected_account.clear();
                                        status = None;
                                    }
                                });
                            }
                        });
                }
            });
            if let Some(product_id) = pending_purchase.clone() {
                if let Some(product) = shop
                    .products()
                    .iter()
                    .find(|product| product.id == product_id)
                {
                    let item = product.item_id.and_then(|id| items.get(id));
                    let name = item
                        .map(|item| item.name.as_str())
                        .or(product.name.as_deref())
                        .unwrap_or("Unavailable item");
                    ui.separator();
                    ui.heading("Choose a payment account");
                    ui.label(format!("{} - ${:.2}", name, product.price));
                    if accounts.is_empty() {
                        ui.weak("No personal bank accounts are available.");
                    } else {
                        let selected_label = accounts
                            .iter()
                            .find(|account| account.card_id == selected_account)
                            .map(payment_account_label)
                            .unwrap_or_else(|| "Select an account".to_string());
                        egui::ComboBox::from_id_salt("mtt_game3d_shop_payment_account")
                            .selected_text(selected_label)
                            .show_ui(ui, |ui| {
                                for account in &accounts {
                                    ui.selectable_value(
                                        &mut selected_account,
                                        account.card_id.clone(),
                                        payment_account_label(account),
                                    );
                                }
                            });
                    }
                    ui.horizontal(|ui| {
                        let selected = accounts
                            .iter()
                            .find(|account| account.card_id == selected_account);
                        let can_confirm = selected.is_some()
                            && players.iter().next().is_some()
                            && wallet.is_some();
                        if ui
                            .add_enabled(can_confirm, egui::Button::new("Confirm purchase"))
                            .clicked()
                        {
                            let account = selected.cloned();
                            let result = match (
                                players.iter_mut().next(),
                                wallet.as_deref_mut(),
                                account,
                            ) {
                                (Some(mut inventory), Some(wallet), Some(account)) => {
                                    purchase_item(
                                        product,
                                        items,
                                        &mut inventory,
                                        wallet,
                                        &account.card_id,
                                    )
                                    .map(|()| {
                                        format!(
                                            "Bought {} with {} {}.",
                                            name, account.bank_id, account.kind
                                        )
                                    })
                                }
                                _ => Err(
                                    "The player inventory or selected bank account is unavailable."
                                        .to_string(),
                                ),
                            };
                            match result {
                                Ok(message) => {
                                    status = Some(message);
                                    pending_purchase = None;
                                    selected_account.clear();
                                }
                                Err(error) => status = Some(error),
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            pending_purchase = None;
                            selected_account.clear();
                            status = None;
                        }
                    });
                } else {
                    status = Some("The selected shop product is no longer available.".to_string());
                    pending_purchase = None;
                    selected_account.clear();
                }
            }
            if let Some(message) = &status {
                ui.separator();
                ui.label(message);
            }
        });
    if !open {
        pending_purchase = None;
        selected_account.clear();
    }
    menu.open = open;
    menu.status = status;
    menu.pending_purchase = pending_purchase;
    menu.selected_account = selected_account;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::parse_item_catalog;

    const SHOP_XML: &str = r#"<shop>
        <category id="tools" label="Tools">
            <product id="total_station" type="item" item_id="9003" price="1200"/>
            <product id="prism_pole" type="item" item_id="9004" price="130"/>
        </category>
    </shop>"#;

    fn item_catalog() -> ItemCatalog {
        parse_item_catalog(
            r#"<items>
                <item><item_name>Surveyor's Total Station</item_name><item_id>9003</item_id>
                    <weight>4</weight><category>tool</category></item>
                <item><item_name>Survey Prism Pole</item_name><item_id>9004</item_id>
                    <weight>2</weight><category>tool</category></item>
            </items>"#,
        )
    }

    #[test]
    fn shop_shortcut_is_ignored_while_typing_but_can_close_the_shop() {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::KeyP);
        assert!(shop_toggle_requested(&keys, false, false));
        assert!(!shop_toggle_requested(&keys, true, false));
        assert!(shop_toggle_requested(&keys, true, true));
    }

    #[test]
    fn parses_shop_categories_and_prices_from_xml() {
        let (catalog, warnings) = ShopCatalog::from_xml(SHOP_XML).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(catalog.products.len(), 2);
        assert_eq!(catalog.products[0].category, "Tools");
        assert_eq!(catalog.products[0].item_id, Some(9003));
        assert_eq!(catalog.products[0].price, 1200.0);
        assert_eq!(catalog.products[1].item_id, Some(9004));
        assert_eq!(catalog.products[1].price, 130.0);
    }

    #[test]
    fn repository_shop_lists_surveying_tools_at_their_requested_prices() {
        let path = discover_shop_xml().expect("repository data/shop3d.xml");
        let xml = std::fs::read_to_string(path).expect("read shop catalog");
        let (catalog, warnings) = ShopCatalog::from_xml(&xml).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(catalog.products.len(), 3);
        let total_station = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9003))
            .expect("total station product");
        assert_eq!(total_station.price, 1200.0);
        let prism_pole = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9004))
            .expect("prism pole product");
        assert_eq!(prism_pole.price, 130.0);
        let surveyor_peg = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9005))
            .expect("surveyor peg product");
        assert_eq!(surveyor_peg.price, 10.0);
    }

    #[test]
    fn shop_loader_skips_invalid_and_duplicate_products() {
        let (catalog, warnings) = ShopCatalog::from_xml(
            r#"<shop><category label="Tools">
                <product id="same" type="item" item_id="9003" price="1200"/>
                <product id="same" type="item" item_id="9003" price="1300"/>
                <product id="bad" type="item" item_id="9003" price="-1"/>
            </category></shop>"#,
        )
        .unwrap();
        assert_eq!(catalog.products.len(), 1);
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn purchase_uses_selected_debit_account_and_adds_item_to_inventory() {
        let item_catalog = item_catalog();
        let product = ShopCatalog::from_xml(SHOP_XML)
            .unwrap()
            .0
            .products
            .remove(0);
        let mut inventory = PlayerInventory::default();
        let mut wallet = Wallet::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Debit)
            .unwrap();
        wallet.credit(GAME3D_PLAYER_OWNER, 1500.0).unwrap();
        wallet
            .system_mut()
            .fund_card(GAME3D_PLAYER_OWNER, &account.card_id, 1500.0)
            .unwrap();

        purchase_item(
            &product,
            &item_catalog,
            &mut inventory,
            &mut wallet,
            &account.card_id,
        )
        .unwrap();

        assert_eq!(wallet.balance(GAME3D_PLAYER_OWNER), 0.0);
        assert!((wallet.accounts(GAME3D_PLAYER_OWNER)[0].balance - 300.0).abs() < f64::EPSILON);
        assert_eq!(inventory.item_type_count(), 1);
    }

    #[test]
    fn purchase_from_credit_account_records_card_debt() {
        let item_catalog = item_catalog();
        let product = ShopCatalog::from_xml(SHOP_XML)
            .unwrap()
            .0
            .products
            .remove(0);
        let mut inventory = PlayerInventory::default();
        let mut wallet = Wallet::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Credit)
            .unwrap();

        purchase_item(
            &product,
            &item_catalog,
            &mut inventory,
            &mut wallet,
            &account.card_id,
        )
        .unwrap();

        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].debt, product.price);
        assert_eq!(inventory.item_type_count(), 1);
    }

    #[test]
    fn prism_pole_purchase_adds_it_to_inventory_for_130_dollars() {
        let item_catalog = item_catalog();
        let product = ShopCatalog::from_xml(SHOP_XML)
            .unwrap()
            .0
            .products
            .into_iter()
            .find(|product| product.item_id == Some(9004))
            .expect("prism pole product");
        let mut inventory = PlayerInventory::default();
        let mut wallet = Wallet::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Credit)
            .unwrap();

        purchase_item(
            &product,
            &item_catalog,
            &mut inventory,
            &mut wallet,
            &account.card_id,
        )
        .unwrap();

        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].debt, 130.0);
        assert_eq!(
            inventory.general_items().collect::<Vec<_>>(),
            vec![(9004, 1)]
        );
    }

    #[test]
    fn unfunded_account_purchase_preserves_wallet_cash_and_inventory() {
        let item_catalog = item_catalog();
        let product = ShopCatalog::from_xml(SHOP_XML)
            .unwrap()
            .0
            .products
            .remove(0);
        let mut inventory = PlayerInventory::default();
        let mut wallet = Wallet::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Debit)
            .unwrap();
        wallet.credit(GAME3D_PLAYER_OWNER, 1000.0).unwrap();

        assert!(
            purchase_item(
                &product,
                &item_catalog,
                &mut inventory,
                &mut wallet,
                &account.card_id,
            )
            .is_err()
        );
        assert_eq!(wallet.balance(GAME3D_PLAYER_OWNER), 1000.0);
        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].balance, 0.0);
        assert_eq!(inventory.item_type_count(), 0);
    }

    #[test]
    fn overweight_purchase_preserves_cash_and_inventory() {
        let heavy_catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Surveyor's Total Station</item_name><item_id>9003</item_id>
                    <weight>60</weight><category>tool</category></item>
            </items>"#,
        );
        let product = ShopCatalog::from_xml(SHOP_XML)
            .unwrap()
            .0
            .products
            .remove(0);
        let mut inventory = PlayerInventory::default();
        let mut wallet = Wallet::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Credit)
            .unwrap();

        assert!(
            purchase_item(
                &product,
                &heavy_catalog,
                &mut inventory,
                &mut wallet,
                &account.card_id,
            )
            .is_err()
        );
        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].debt, 0.0);
        assert_eq!(inventory.item_type_count(), 0);
    }
}
