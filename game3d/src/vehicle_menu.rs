//! In-game garage menu for spawning the available Game3D vehicles.

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

use crate::command_console::{CommandRegistry, CommandValue};
use crate::excavator::Excavator;
use crate::player::UiKeyboardBlocked;
use crate::vehicle::{FordF150, KeiTruck};

#[derive(Resource, Default)]
pub(crate) struct VehicleMenu {
    pub(crate) open: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VehicleKind {
    KeiTruck,
    FordF150,
    Excavator,
}

#[derive(Clone, Copy, Debug, Message, PartialEq, Eq)]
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
        "Request a Kei Truck, Ford F-150, or excavator spawn.",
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
        return Err("usage: vehicle.spawn_vehicle 'kei_truck'|'ford_f150'|'excavator'".to_string());
    };
    let (kind, label) = match vehicle.as_str() {
        "kei_truck" => (VehicleKind::KeiTruck, "Kei Truck"),
        "ford_f150" => (VehicleKind::FordF150, "Ford F-150"),
        "excavator" => (VehicleKind::Excavator, "excavator"),
        _ => {
            return Err(format!(
                "unknown vehicle '{vehicle}'; choose 'kei_truck', 'ford_f150', or 'excavator'"
            ));
        }
    };
    world.write_message(VehicleSpawnRequested(kind));
    Ok(format!("Requested a {label} spawn."))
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

fn vehicle_menu(
    mut contexts: EguiContexts,
    mut menu: ResMut<VehicleMenu>,
    mut requests: MessageWriter<VehicleSpawnRequested>,
    kei_trucks: Query<(), With<KeiTruck>>,
    ford_f150s: Query<(), With<FordF150>>,
    excavators: Query<(), With<Excavator>>,
) {
    if !menu.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let has_kei_truck = !kei_trucks.is_empty();
    let has_ford_f150 = !ford_f150s.is_empty();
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
                .add_enabled(!has_ford_f150, egui::Button::new("Spawn Ford F-150"))
                .clicked()
            {
                requests.write(VehicleSpawnRequested(VehicleKind::FordF150));
            }
            if has_ford_f150 {
                ui.weak("The Ford F-150 is already in the world.");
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
        assert!(spawn_vehicle_command(
            &mut world,
            &[CommandValue::String("pickup_truck".to_string())],
        )
        .is_err());
        assert!(spawn_vehicle_command(&mut world, &[CommandValue::Boolean(true)]).is_err());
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
