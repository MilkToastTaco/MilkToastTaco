//! In-game garage menu for spawning the available Game3D vehicles.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

use crate::command_console::{CommandRegistry, CommandValue};
use crate::excavator::Excavator;
use crate::player::UiKeyboardBlocked;
use crate::trailer::{TrailerCatalog, TrailerSpawnRequested};
use crate::vehicle::{KeiTruck, VehicleInstance};
use crate::vehicle_definitions::{VehicleCatalog, VehicleDefinition};

#[derive(Resource, Default)]
pub(crate) struct VehicleMenu {
    pub(crate) open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VehicleKind {
    KeiTruck,
    Excavator,
    Definition(String),
}

#[derive(Clone, Debug, Message, PartialEq, Eq)]
pub(crate) struct VehicleSpawnRequested(pub(crate) VehicleKind);

pub(crate) struct VehicleMenuPlugin;

impl Plugin for VehicleMenuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<VehicleMenu>()
            .init_resource::<CommandRegistry>()
            .add_message::<VehicleSpawnRequested>()
            .add_systems(Startup, register_vehicle_commands)
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_vehicle_menu, vehicle_menu).chain(),
            );
    }
}

fn register_vehicle_commands(mut registry: ResMut<CommandRegistry>) {
    if let Err(error) = registry.register(
        "vehicle.spawn_vehicle",
        "Request a legacy vehicle or a catalog vehicle spawn.",
        spawn_vehicle_command,
    ) {
        crate::logging::error(
            "commands",
            &format!("Could not register vehicle.spawn_vehicle: {error}"),
        );
    }
}

fn spawn_vehicle_command(world: &mut World, arguments: &[CommandValue]) -> Result<String, String> {
    let [CommandValue::String(vehicle)] = arguments else {
        return Err(
            "usage: vehicle.spawn_vehicle 'kei_truck'|'excavator'|<catalog_vehicle_id>".to_string(),
        );
    };
    let (kind, label) = match vehicle.as_str() {
        "kei_truck" => (VehicleKind::KeiTruck, "Kei Truck".to_string()),
        "ford_f150" => (
            VehicleKind::Definition("ford_f150".to_string()),
            "Ford F-150".to_string(),
        ),
        "excavator" => (VehicleKind::Excavator, "excavator".to_string()),
        id if world
            .get_resource::<VehicleCatalog>()
            .is_some_and(|catalog| {
                catalog
                    .vehicles
                    .iter()
                    .any(|definition| definition.id == id && supports_vehicle_spawning(definition))
            }) =>
        {
            (VehicleKind::Definition(id.to_string()), id.to_string())
        }
        _ => {
            return Err(format!(
                "unknown or unsupported vehicle '{vehicle}'; choose a legacy vehicle or a catalog vehicle id"
            ));
        }
    };
    world.write_message(VehicleSpawnRequested(kind));
    Ok(format!("Requested a {label} spawn."))
}

pub(crate) fn supports_vehicle_spawning(definition: &VehicleDefinition) -> bool {
    definition.runtime.as_ref().is_some_and(|runtime| {
        runtime.vehicle_type == "wheeled" && !runtime.model.asset.trim().is_empty()
    })
}

fn toggle_vehicle_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut menu: ResMut<VehicleMenu>,
    mut keyboard_blocked: ResMut<UiKeyboardBlocked>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if vehicle_menu_toggle_requested(&keys, typing) {
        menu.open = !menu.open;
        keyboard_blocked.0 = menu.open || typing;
    }
}

// Ignore the shortcut when a text field owns keyboard input.
fn vehicle_menu_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool) -> bool {
    !typing && keys.just_pressed(KeyCode::KeyV)
}

#[allow(clippy::too_many_arguments)]
fn vehicle_menu(
    mut contexts: EguiContexts,
    mut menu: ResMut<VehicleMenu>,
    mut requests: MessageWriter<VehicleSpawnRequested>,
    catalog: Option<Res<VehicleCatalog>>,
    kei_trucks: Query<(), With<KeiTruck>>,
    vehicle_instances: Query<&VehicleInstance>,
    excavators: Query<(), With<Excavator>>,
    trailer_catalog: Option<Res<TrailerCatalog>>,
    mut trailer_requests: Option<MessageWriter<TrailerSpawnRequested>>,
) {
    if !menu.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let has_kei_truck = !kei_trucks.is_empty();
    let has_excavator = !excavators.is_empty();
    let mut open = menu.open;
    egui::Window::new("Vehicles (V)")
        .id("mtt_game3d_vehicles".into())
        .default_pos([36.0, 76.0])
        .default_width(300.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label("Choose a vehicle to add to the world.");
            ui.separator();
            if ui
                .add_enabled(!has_kei_truck, egui::Button::new("Spawn Kei Truck"))
                .clicked()
            {
                requests.write(VehicleSpawnRequested(VehicleKind::KeiTruck));
            }
            if has_kei_truck {
                ui.weak("The Kei Truck is already in the world.");
            }
            if ui
                .add_enabled(!has_excavator, egui::Button::new("Spawn Excavator"))
                .clicked()
            {
                requests.write(VehicleSpawnRequested(VehicleKind::Excavator));
            }
            if has_excavator {
                ui.weak("The excavator is already in the world.");
            }
            if let Some(catalog) = catalog.as_deref() {
                for definition in catalog
                    .vehicles
                    .iter()
                    .filter(|definition| supports_vehicle_spawning(definition))
                {
                    let count = vehicle_instances
                        .iter()
                        .filter(|instance| instance.definition_id == definition.id)
                        .count();
                    if ui.button(format!("Spawn {}", definition.name)).clicked() {
                        requests.write(VehicleSpawnRequested(VehicleKind::Definition(
                            definition.id.clone(),
                        )));
                    }
                    if count > 0 {
                        ui.weak(format!(
                            "{} {} in the world.",
                            count,
                            if count == 1 { "vehicle" } else { "vehicles" }
                        ));
                    }
                }
            }
            if let Some(catalog) = trailer_catalog.as_deref() {
                ui.separator();
                ui.collapsing("Trailers", |ui| {
                    ui.label("Back up to a hitch and press G to connect or disconnect.");
                    if let Some(requests) = trailer_requests.as_mut() {
                        for definition in catalog.definitions() {
                            if ui.button(format!("Spawn {}", definition.name)).clicked() {
                                requests.write(TrailerSpawnRequested {
                                    definition_id: definition.id.clone(),
                                    owner_player_id: None,
                                });
                            }
                        }
                    }
                });
            }
        });
    menu.open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_command_accepts_only_supported_vehicle_names() {
        let mut world = World::new();
        world.init_resource::<Messages<VehicleSpawnRequested>>();

        assert_eq!(
            spawn_vehicle_command(&mut world, &[CommandValue::String("kei_truck".to_string())],)
                .unwrap(),
            "Requested a Kei Truck spawn."
        );
        assert_eq!(
            spawn_vehicle_command(&mut world, &[CommandValue::String("ford_f150".to_string())],)
                .unwrap(),
            "Requested a Ford F-150 spawn."
        );
        assert!(
            spawn_vehicle_command(
                &mut world,
                &[CommandValue::String("pickup_truck".to_string())],
            )
            .is_err()
        );
        assert!(spawn_vehicle_command(&mut world, &[CommandValue::Boolean(true)]).is_err());
    }

    #[test]
    fn only_catalog_wheeled_vehicles_with_a_model_are_spawnable() {
        let package = std::path::Path::new("vehicle");
        let (wheeled, _) = crate::vehicle_definitions::parse_vehicle_data(
            r#"<vehicle id="car" name="Car">
                <runtime type="wheeled"><model asset="3D/car.glb" /></runtime>
            </vehicle>"#,
            package,
        )
        .unwrap();
        let (unsupported, _) = crate::vehicle_definitions::parse_vehicle_data(
            r#"<vehicle id="boat" name="Boat">
                <runtime type="watercraft"><model asset="3D/boat.glb" /></runtime>
            </vehicle>"#,
            package,
        )
        .unwrap();
        let (missing_model, _) = crate::vehicle_definitions::parse_vehicle_data(
            r#"<vehicle id="incomplete" name="Incomplete">
                <runtime type="wheeled" />
            </vehicle>"#,
            package,
        )
        .unwrap();

        assert!(supports_vehicle_spawning(&wheeled));
        assert!(!supports_vehicle_spawning(&unsupported));
        assert!(!supports_vehicle_spawning(&missing_model));
    }

    #[test]
    fn v_toggles_the_vehicle_menu_only_when_keyboard_is_free() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyV);
        assert!(vehicle_menu_toggle_requested(&keys, false));
        assert!(!vehicle_menu_toggle_requested(&keys, true));

        keys.reset_all();
        keys.press(KeyCode::KeyC);
        assert!(!vehicle_menu_toggle_requested(&keys, false));
    }
}
