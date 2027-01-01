//! XML-backed Game3D shop and inventory purchases.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

use crate::editor::EditorState;
use crate::finance_menu::FinanceMenu;
use crate::game_time::{GameDateTime, GameTime};
use crate::inventory::{InventoryMenu, ItemCatalog, PlayerInventory, RadialMenu};
use crate::jobs::JobBoardMenu;
use crate::notifications::{NotificationCenter, NotificationLevel};
use crate::ownership::{OwnershipIdentity, OwnershipRegistry, PAPER_RECEIPT_ITEM_ID, PurchaseLine};
use crate::performance::PerformancePanel;
use crate::radio::WalkieTalkieState;
use crate::tool_placement::ToolPlacementState;
use crate::vehicle_menu::VehicleMenu;
use crate::wallet::{Account, CardKind, GAME3D_PLAYER_OWNER, Wallet};
use crate::wires::WireModeState;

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
    cart: BTreeMap<String, u32>,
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
    walkie_talkie: Option<Res<WalkieTalkieState>>,
    placement: Res<ToolPlacementState>,
    wire_mode: Option<Res<WireModeState>>,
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
        || walkie_talkie.as_ref().is_some_and(|radio| radio.open)
        || placement.active
        || wire_mode.as_ref().is_some_and(|state| state.active)
    {
        return;
    }
    menu.open = true;
}

fn shop_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool, is_open: bool) -> bool {
    keys.just_pressed(KeyCode::KeyP) && (!typing || is_open)
}

fn add_to_cart(cart: &mut BTreeMap<String, u32>, product_id: &str) -> Result<(), String> {
    let quantity = cart.entry(product_id.to_string()).or_default();
    *quantity = quantity
        .checked_add(1)
        .ok_or_else(|| "That cart item's quantity is already at its limit.".to_string())?;
    Ok(())
}

fn remove_from_cart(cart: &mut BTreeMap<String, u32>, product_id: &str) -> bool {
    let Some(quantity) = cart.get_mut(product_id) else {
        return false;
    };
    if *quantity > 1 {
        *quantity -= 1;
    } else {
        cart.remove(product_id);
    }
    true
}

fn cart_total(products: &[ShopProduct], cart: &BTreeMap<String, u32>) -> Result<f64, String> {
    cart.iter().try_fold(0.0, |total, (product_id, quantity)| {
        if *quantity == 0 {
            return Err("The cart contains an item with an invalid quantity.".to_string());
        }
        let product = products
            .iter()
            .find(|product| product.id == *product_id)
            .ok_or_else(|| format!("Shop product '{product_id}' is no longer available."))?;
        let total = total + product.price * f64::from(*quantity);
        if !total.is_finite() {
            return Err("The cart total is too large to process.".to_string());
        }
        Ok(total)
    })
}

struct PurchaseContext<'a> {
    ownership: &'a mut OwnershipRegistry,
    purchaser: OwnershipIdentity,
    purchased_at: GameDateTime,
}

#[derive(SystemParam)]
struct ShopPurchaseResources<'w> {
    wallet: Option<ResMut<'w, Wallet>>,
    ownership: ResMut<'w, OwnershipRegistry>,
    clock: Option<Res<'w, GameTime>>,
}

fn purchase_cart(
    products: &[ShopProduct],
    cart: &BTreeMap<String, u32>,
    item_catalog: &ItemCatalog,
    inventory: &mut PlayerInventory,
    wallet: &mut Wallet,
    account_id: &str,
    context: PurchaseContext<'_>,
) -> Result<f64, String> {
    if cart.is_empty() {
        return Err("Your cart is empty.".to_string());
    }

    let total = cart_total(products, cart)?;
    // Stage every item before charging so a failed checkout cannot partially deliver the cart.
    let mut staged_inventory = inventory.clone();
    let mut purchase_lines = Vec::new();
    let mut purchased_items = Vec::new();
    for (product_id, quantity) in cart {
        let product = products
            .iter()
            .find(|product| product.id == *product_id)
            .ok_or_else(|| format!("Shop product '{product_id}' is no longer available."))?;
        if product.product_type != "item" {
            return Err(format!(
                "{} purchases are not available yet",
                product.product_type
            ));
        }
        let item_id = product
            .item_id
            .ok_or_else(|| format!("Shop product '{product_id}' has no item ID."))?;
        let item = item_catalog
            .get(item_id)
            .ok_or_else(|| format!("Item {item_id} is missing from the item catalog."))?;
        if !staged_inventory.can_add(item_catalog, item_id, *quantity) {
            return Err(format!(
                "{} would exceed your carry-weight limit.",
                item.name
            ));
        }
        staged_inventory.add(item_catalog, item_id, *quantity)?;
        purchased_items.push(format!("{} x{}", item.name, quantity));
        purchase_lines.push(PurchaseLine {
            asset_type: "inventory_item".to_string(),
            asset_type_id: item_id.to_string(),
            display_name: item.name.clone(),
            shop_product_id: product.id.clone(),
            quantity: *quantity,
            unit_price: product.price,
        });
    }

    staged_inventory.add(item_catalog, PAPER_RECEIPT_ITEM_ID, 1)?;
    let mut staged_ownership = context.ownership.clone();
    staged_ownership.register_purchase(
        &context.purchaser,
        context.purchased_at,
        &purchase_lines,
    )?;

    if total > 0.0 {
        wallet.system_mut().pay_with_card(
            GAME3D_PLAYER_OWNER,
            account_id,
            total,
            &format!("Shop cart: {}", purchased_items.join(", ")),
        )?;
    }
    *inventory = staged_inventory;
    *context.ownership = staged_ownership;
    Ok(total)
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
    mut notifications: Option<ResMut<NotificationCenter>>,
    shop: Option<Res<ShopCatalog>>,
    items: Option<Res<ItemCatalog>>,
    mut purchase_resources: ShopPurchaseResources<'_>,
    mut players: Query<&mut PlayerInventory, With<crate::player::Player>>,
) {
    if !menu.open {
        menu.selected_account.clear();
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let accounts = purchase_resources
        .wallet
        .as_deref()
        .map(|wallet| wallet.accounts(GAME3D_PLAYER_OWNER))
        .unwrap_or_default();
    let mut open = menu.open;
    let mut status = menu.status.clone();
    let mut cart = menu.cart.clone();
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
        .default_width(700.0)
        .default_height(650.0)
        .resizable(true)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(
                "Add items to your cart, then choose a payment account to check out. Debit cards spend their balance; credit cards add to debt.",
            );
            if accounts.is_empty() {
                ui.weak("Open a personal bank account from Finances before checking out.");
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
            egui::ScrollArea::vertical()
                .id_salt("mtt_game3d_shop_products")
                .max_height(240.0)
                .show(ui, |ui| {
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
                                    let supported =
                                        product.product_type == "item" && item.is_some();
                                    let button = ui
                                        .add_enabled(
                                            supported
                                                && cart.get(&product.id).copied()
                                                    != Some(u32::MAX),
                                            egui::Button::new("Add to Cart"),
                                        )
                                        .on_hover_text(if supported {
                                            "Add one of this item to your cart."
                                        } else {
                                            "This shop product is not available yet."
                                        });
                                    if button.clicked() {
                                        match add_to_cart(&mut cart, &product.id) {
                                            Ok(()) => {
                                                status = Some(format!("Added {name} to your cart."))
                                            }
                                            Err(error) => status = Some(error),
                                        }
                                    }
                                    if let Some(quantity) = cart.get(&product.id) {
                                        ui.weak(format!("In cart: {quantity}"));
                                    }
                                });
                            }
                        });
                }
            });

            ui.separator();
            ui.heading("Cart");
            if cart.is_empty() {
                ui.weak("Your cart is empty.");
            } else {
                let cart_rows: Vec<_> = cart
                    .iter()
                    .map(|(product_id, quantity)| (product_id.clone(), *quantity))
                    .collect();
                egui::ScrollArea::vertical()
                    .id_salt("mtt_game3d_shop_cart")
                    .max_height(150.0)
                    .show(ui, |ui| {
                        for (product_id, quantity) in cart_rows {
                            let product = shop
                                .products()
                                .iter()
                                .find(|product| product.id == product_id);
                            let item = product.and_then(|product| {
                                product.item_id.and_then(|id| items.get(id))
                            });
                            let name = item
                                .map(|item| item.name.as_str())
                                .or_else(|| {
                                    product.and_then(|product| product.name.as_deref())
                                })
                                .unwrap_or("Unavailable item");
                            ui.horizontal(|ui| {
                                ui.label(format!("{name} × {quantity}"));
                                if let Some(product) = product {
                                    ui.label(format!(
                                        "${:.2} each  |  ${:.2}",
                                        product.price,
                                        product.price * f64::from(quantity)
                                    ));
                                } else {
                                    ui.weak("No longer available");
                                }
                                if ui.button("Remove one").clicked() {
                                    remove_from_cart(&mut cart, &product_id);
                                    status = None;
                                }
                            });
                        }
                    });
            }

            let total = match cart_total(shop.products(), &cart) {
                Ok(total) => Some(total),
                Err(error) => {
                    ui.weak(error);
                    None
                }
            };
            ui.horizontal(|ui| {
                if let Some(total) = total {
                    ui.strong(format!("Total: ${total:.2}"));
                } else {
                    ui.strong("Total: unavailable");
                }
            });
            ui.horizontal(|ui| {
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
                let selected = accounts
                    .iter()
                    .find(|account| account.card_id == selected_account);
                let can_confirm = !cart.is_empty()
                    && total.is_some()
                    && selected.is_some()
                    && players.iter().next().is_some()
                    && purchase_resources.wallet.is_some();
                if ui
                    .add_enabled(can_confirm, egui::Button::new("Buy Cart"))
                    .clicked()
                {
                    let account = selected.cloned();
                    let item_count = cart
                        .values()
                        .map(|quantity| u64::from(*quantity))
                        .sum::<u64>();
                    let result = match (
                        players.iter_mut().next(),
                        purchase_resources.wallet.as_deref_mut(),
                        account,
                    ) {
                        (Some(mut inventory), Some(wallet), Some(account)) => purchase_cart(
                            shop.products(),
                            &cart,
                            items,
                            &mut inventory,
                            wallet,
                            &account.card_id,
                            PurchaseContext {
                                ownership: &mut purchase_resources.ownership,
                                purchaser: OwnershipIdentity {
                                    id: GAME3D_PLAYER_OWNER.to_string(),
                                    name: "Player".to_string(),
                                },
                                purchased_at: purchase_resources
                                    .clock
                                    .as_deref()
                                    .map(GameTime::date_time)
                                    .unwrap_or_default(),
                            },
                        )
                        .map(|amount| {
                            let item_word = if item_count == 1 { "item" } else { "items" };
                            format!(
                                "Bought {item_count} {item_word} for ${amount:.2} with {} {}.",
                                account.bank_id, account.kind
                            )
                        }),
                        _ => Err(
                            "The player inventory or selected bank account is unavailable."
                                .to_string(),
                        ),
                    };
                    match result {
                        Ok(message) => {
                            status = Some(message);
                            if let Some(notifications) = notifications.as_deref_mut() {
                                notifications.notify_with_level(
                                    NotificationLevel::Success,
                                    "Cart purchased successfully; items added to your inventory.",
                                );
                            }
                            cart.clear();
                        }
                        Err(error) => status = Some(error),
                    }
                }
            });
            if let Some(message) = &status {
                ui.separator();
                ui.label(message);
            }
        });
    if !open {
        selected_account.clear();
    }
    menu.open = open;
    menu.status = status;
    menu.cart = cart;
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
                <item><item_name>Generic Drone</item_name><item_id>9013</item_id>
                    <weight>0.8</weight><category>tool</category></item>
                <item><item_name>Paper Receipt</item_name><item_id>9010</item_id>
                    <weight>0</weight><category>document</category>
                    <radial_options><option id="view_receipt" label="View Receipt"/></radial_options>
                </item>
            </items>"#,
        )
    }

    fn purchase_context(ownership: &mut OwnershipRegistry) -> PurchaseContext<'_> {
        PurchaseContext {
            ownership,
            purchaser: OwnershipIdentity {
                id: GAME3D_PLAYER_OWNER.to_string(),
                name: "Player".to_string(),
            },
            purchased_at: GameDateTime::default(),
        }
    }

    fn cart_with(product_id: &str, quantity: u32) -> BTreeMap<String, u32> {
        BTreeMap::from([(product_id.to_string(), quantity)])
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
        assert_eq!(catalog.products.len(), 15);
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
        let walkie_talkie = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9006))
            .expect("walkie talkie product");
        assert_eq!(walkie_talkie.price, 130.0);
        let storage_container = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9007))
            .expect("storage container product");
        assert_eq!(storage_container.price, 250.0);
        let extinguisher = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9008))
            .expect("fire extinguisher product");
        assert_eq!(extinguisher.price, 299.0);
        let lighter = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9009))
            .expect("lighter product");
        assert_eq!(lighter.price, 199.0);
        let wire_cable = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9011))
            .expect("wire cable product");
        assert_eq!(wire_cable.price, 30.0);
        let wire_remover = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9012))
            .expect("wire remover product");
        assert_eq!(wire_remover.price, 15.0);
        let drone = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9013))
            .expect("generic drone product");
        assert_eq!(drone.price, 700.0);
        let map_device = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9014))
            .expect("GPS Map Device product");
        assert_eq!(map_device.price, 160.0);
        let battery = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9015))
            .expect("Car Battery product");
        assert_eq!(battery.price, 200.0);
        let solar_panel = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9016))
            .expect("Medium Solar Panel product");
        assert_eq!(solar_panel.price, 350.0);
        let door = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9017))
            .expect("wooden door product");
        assert_eq!(door.price, 800.0);
        let oil_barrel = catalog
            .products
            .iter()
            .find(|product| product.item_id == Some(9018))
            .expect("oil barrel product");
        assert_eq!(oil_barrel.price, 150.0);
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
        let mut ownership = OwnershipRegistry::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Debit)
            .unwrap();
        wallet.credit(GAME3D_PLAYER_OWNER, 1500.0).unwrap();
        wallet
            .system_mut()
            .fund_card(GAME3D_PLAYER_OWNER, &account.card_id, 1500.0)
            .unwrap();

        purchase_cart(
            std::slice::from_ref(&product),
            &cart_with(&product.id, 1),
            &item_catalog,
            &mut inventory,
            &mut wallet,
            &account.card_id,
            purchase_context(&mut ownership),
        )
        .unwrap();

        assert_eq!(wallet.balance(GAME3D_PLAYER_OWNER), 0.0);
        assert!((wallet.accounts(GAME3D_PLAYER_OWNER)[0].balance - 300.0).abs() < f64::EPSILON);
        assert_eq!(inventory.item_type_count(), 2);
        assert_eq!(
            inventory.general_items().collect::<Vec<_>>(),
            vec![(9003, 1), (9010, 1)]
        );
        assert_eq!(ownership.assets().count(), 1);
        assert_eq!(ownership.receipts().count(), 1);
        let receipt = ownership.receipts().next().unwrap();
        assert_eq!(receipt.purchaser.id, GAME3D_PLAYER_OWNER);
        assert_eq!(receipt.purchaser.name, "Player");
        assert_eq!(receipt.purchased_at, GameDateTime::default());
        assert_eq!(receipt.lines[0].display_name, "Surveyor's Total Station");
        assert_eq!(receipt.lines[0].asset_type_id, "9003");
        assert_eq!(receipt.lines[0].quantity, 1);
        assert_eq!(receipt.lines[0].unit_price, 1200.0);
        assert_eq!(receipt.lines[0].total_price, 1200.0);
        assert_eq!(receipt.lines[0].asset_ids.len(), 1);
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
        let mut ownership = OwnershipRegistry::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Credit)
            .unwrap();

        purchase_cart(
            std::slice::from_ref(&product),
            &cart_with(&product.id, 1),
            &item_catalog,
            &mut inventory,
            &mut wallet,
            &account.card_id,
            purchase_context(&mut ownership),
        )
        .unwrap();

        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].debt, product.price);
        assert_eq!(inventory.item_type_count(), 2);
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
        let mut ownership = OwnershipRegistry::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Credit)
            .unwrap();

        purchase_cart(
            std::slice::from_ref(&product),
            &cart_with(&product.id, 1),
            &item_catalog,
            &mut inventory,
            &mut wallet,
            &account.card_id,
            purchase_context(&mut ownership),
        )
        .unwrap();

        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].debt, 130.0);
        assert_eq!(
            inventory.general_items().collect::<Vec<_>>(),
            vec![(9004, 1), (9010, 1)]
        );
    }

    #[test]
    fn generic_drone_purchase_adds_it_to_inventory_for_700_dollars() {
        let item_catalog = item_catalog();
        let shop_path = discover_shop_xml().expect("repository data/shop3d.xml");
        let shop_xml = std::fs::read_to_string(shop_path).expect("read shop catalog");
        let product = ShopCatalog::from_xml(&shop_xml)
            .unwrap()
            .0
            .products
            .into_iter()
            .find(|product| product.item_id == Some(9013))
            .expect("generic drone product");
        let mut inventory = PlayerInventory::default();
        let mut wallet = Wallet::default();
        let mut ownership = OwnershipRegistry::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Credit)
            .unwrap();

        purchase_cart(
            std::slice::from_ref(&product),
            &cart_with(&product.id, 1),
            &item_catalog,
            &mut inventory,
            &mut wallet,
            &account.card_id,
            purchase_context(&mut ownership),
        )
        .unwrap();

        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].debt, 700.0);
        assert_eq!(
            inventory.general_items().collect::<Vec<_>>(),
            vec![(9010, 1), (9013, 1)]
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
        let mut ownership = OwnershipRegistry::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Debit)
            .unwrap();
        wallet.credit(GAME3D_PLAYER_OWNER, 1000.0).unwrap();

        assert!(
            purchase_cart(
                std::slice::from_ref(&product),
                &cart_with(&product.id, 1),
                &item_catalog,
                &mut inventory,
                &mut wallet,
                &account.card_id,
                purchase_context(&mut ownership),
            )
            .is_err()
        );
        assert_eq!(wallet.balance(GAME3D_PLAYER_OWNER), 1000.0);
        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].balance, 0.0);
        assert_eq!(inventory.item_type_count(), 0);
        assert_eq!(ownership.assets().count(), 0);
        assert_eq!(ownership.receipts().count(), 0);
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
        let mut ownership = OwnershipRegistry::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Credit)
            .unwrap();

        assert!(
            purchase_cart(
                std::slice::from_ref(&product),
                &cart_with(&product.id, 1),
                &heavy_catalog,
                &mut inventory,
                &mut wallet,
                &account.card_id,
                purchase_context(&mut ownership),
            )
            .is_err()
        );
        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].debt, 0.0);
        assert_eq!(inventory.item_type_count(), 0);
    }

    #[test]
    fn cart_tracks_quantities_and_removes_one_item_at_a_time() {
        let mut cart = BTreeMap::new();

        add_to_cart(&mut cart, "total_station").unwrap();
        add_to_cart(&mut cart, "total_station").unwrap();
        assert_eq!(cart.get("total_station"), Some(&2));

        assert!(remove_from_cart(&mut cart, "total_station"));
        assert_eq!(cart.get("total_station"), Some(&1));
        assert!(remove_from_cart(&mut cart, "total_station"));
        assert!(!cart.contains_key("total_station"));
        assert!(!remove_from_cart(&mut cart, "total_station"));
    }

    #[test]
    fn cart_total_multiplies_quantities_and_sums_products() {
        let products = ShopCatalog::from_xml(SHOP_XML).unwrap().0.products;
        let cart = BTreeMap::from([
            ("total_station".to_string(), 2),
            ("prism_pole".to_string(), 1),
        ]);

        assert_eq!(cart_total(&products, &cart).unwrap(), 2530.0);
    }

    #[test]
    fn cart_checkout_buys_all_quantities_with_one_payment() {
        let products = ShopCatalog::from_xml(SHOP_XML).unwrap().0.products;
        let item_catalog = item_catalog();
        let mut inventory = PlayerInventory::default();
        let mut wallet = Wallet::default();
        let mut ownership = OwnershipRegistry::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Debit)
            .unwrap();
        wallet.credit(GAME3D_PLAYER_OWNER, 3000.0).unwrap();
        wallet
            .system_mut()
            .fund_card(GAME3D_PLAYER_OWNER, &account.card_id, 3000.0)
            .unwrap();
        let cart = BTreeMap::from([
            ("total_station".to_string(), 2),
            ("prism_pole".to_string(), 1),
        ]);

        let total = purchase_cart(
            &products,
            &cart,
            &item_catalog,
            &mut inventory,
            &mut wallet,
            &account.card_id,
            purchase_context(&mut ownership),
        )
        .unwrap();

        assert_eq!(total, 2530.0);
        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].balance, 470.0);
        assert_eq!(
            inventory.general_items().collect::<Vec<_>>(),
            vec![(9003, 2), (9004, 1), (9010, 1)]
        );
        assert_eq!(ownership.assets().count(), 3);
        let receipt = ownership.receipts().next().unwrap();
        assert_eq!(receipt.total_price, 2530.0);
        assert_eq!(
            receipt
                .lines
                .iter()
                .map(|line| line.asset_ids.len())
                .sum::<usize>(),
            3
        );
        assert_eq!(
            receipt
                .lines
                .iter()
                .map(|line| line.total_price)
                .sum::<f64>(),
            receipt.total_price
        );
    }

    #[test]
    fn overweight_cart_checkout_preserves_payment_and_inventory() {
        let products = ShopCatalog::from_xml(SHOP_XML).unwrap().0.products;
        let heavy_catalog = parse_item_catalog(
            r#"<items>
                <item><item_name>Surveyor's Total Station</item_name><item_id>9003</item_id>
                    <weight>30</weight><category>tool</category></item>
                <item><item_name>Survey Prism Pole</item_name><item_id>9004</item_id>
                    <weight>25</weight><category>tool</category></item>
            </items>"#,
        );
        let mut inventory = PlayerInventory::default();
        let mut wallet = Wallet::default();
        let mut ownership = OwnershipRegistry::default();
        let account = wallet
            .open_account(GAME3D_PLAYER_OWNER, "Westbank", CardKind::Credit)
            .unwrap();
        let cart = BTreeMap::from([
            ("total_station".to_string(), 1),
            ("prism_pole".to_string(), 1),
        ]);

        assert!(
            purchase_cart(
                &products,
                &cart,
                &heavy_catalog,
                &mut inventory,
                &mut wallet,
                &account.card_id,
                purchase_context(&mut ownership),
            )
            .is_err()
        );

        assert_eq!(wallet.accounts(GAME3D_PLAYER_OWNER)[0].debt, 0.0);
        assert_eq!(inventory.item_type_count(), 0);
        assert_eq!(ownership.assets().count(), 0);
        assert_eq!(ownership.receipts().count(), 0);
    }
}
