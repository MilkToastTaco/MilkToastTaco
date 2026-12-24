//! Bevy presentation and interaction bridge for the delivery-job core.

use crate::avatar::AvatarMode;
use crate::bus::BusResource;
use crate::delivery_system::{DeliveryLocationKind, DeliveryManager};
use crate::input::interact_for;
use crate::map_editor::{EditorMode, EditorState};
use crate::players::{Player, PlayerId, PlayerInputSource};
use crate::walk::WalkState;
use bevy::input::gamepad::Gamepad;
use bevy::math::Isometry2d;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};
use serde_json::json;

pub const INTERACTION_RADIUS: f32 = 150.0;

#[derive(Debug, Clone)]
struct DeliveryMenu {
    player: PlayerId,
    pickup_id: String,
}

#[derive(Resource, Default)]
pub struct DeliveryRuntime {
    manager: DeliveryManager,
    map_generation: Option<(u64, bool)>,
    menu: Option<DeliveryMenu>,
    notice: Option<String>,
}

impl DeliveryRuntime {
    pub fn active_destination(&self, player: u8) -> Option<(&str, Vec2)> {
        self.manager
            .active_job(player)
            .map(|job| (job.dropoff.name.as_str(), job.dropoff.pos))
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryPlugin;

impl Plugin for DeliveryPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DeliveryRuntime>()
            .add_systems(
                Update,
                (
                    sync_delivery_locations,
                    delivery_interaction_system,
                    delivery_marker_gizmo_system,
                )
                    .chain(),
            )
            .add_systems(EguiPrimaryContextPass, delivery_ui_system);
    }
}

fn sync_delivery_locations(
    state: Res<EditorState>,
    editor: Option<Res<EditorMode>>,
    mut runtime: ResMut<DeliveryRuntime>,
) {
    let editing = editor.as_ref().is_some_and(|mode| mode.active);
    // Only the LOCATIONS layer matters here: dragging a prop or a road
    // point must not rebuild the delivery network (that was editor lag).
    let key = (state.locations_revision, editing);
    if runtime.map_generation == Some(key) {
        return;
    }
    let locations = if editing {
        state.map.delivery_locations.clone()
    } else if let Some(path) = crate::map_data::default_map_path().filter(|path| path.is_file()) {
        match crate::map_data::MapData::load_from_file(&path) {
            Ok(map) => map.delivery_locations,
            Err(error) => {
                bevy::log::warn!("delivery: could not load map locations: {error}");
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    runtime.manager.set_locations(locations);
    runtime.map_generation = Some(key);
    if runtime.menu.as_ref().is_some_and(|menu| {
        !runtime
            .manager
            .locations()
            .iter()
            .any(|location| location.id == menu.pickup_id)
    }) {
        runtime.menu = None;
    }
}

fn delivery_interaction_system(
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<(Entity, &Gamepad)>,
    editor: Option<Res<EditorMode>>,
    mut contexts: EguiContexts,
    mut runtime: ResMut<DeliveryRuntime>,
    bus: Option<Res<BusResource>>,
    mut wallet: Option<ResMut<crate::wallet::Wallet>>,
    players: Query<(&Player, &PlayerInputSource, &AvatarMode, &WalkState)>,
) {
    if editor.as_ref().is_some_and(|mode| mode.active) || runtime.menu.is_some() {
        return;
    }
    let typing = crate::input::typing_in_text_field(&mut contexts);
    for (player, source, mode, walker) in &players {
        if !mode.on_foot() || !interact_for(*source, &keys, typing, &gamepads) {
            continue;
        }
        if let Some(job) = runtime.manager.active_job(player.id.0) {
            let target = job.dropoff.clone();
            if walker.pos.distance(target.pos) <= INTERACTION_RADIUS {
                match runtime.manager.complete(player.id.0, &target.id) {
                    Ok(completed) => {
                        emit_job_event(
                            bus.as_deref(),
                            "delivery.job_completed",
                            player.id.0,
                            &completed,
                        );
                        // The payout lands in the player's wallet (the one
                        // place in the game that moves money).
                        let mut paid = 0u32;
                        if let Some(wallet) = wallet.as_mut() {
                            match wallet.credit(player.id, f64::from(completed.payment)) {
                                Ok(_) => paid = completed.payment,
                                Err(error) => {
                                    bevy::log::warn!("delivery: payout refused: {error}");
                                }
                            }
                        }
                        runtime.notice = Some(format!(
                            "Delivery complete: +${} · {} → {}",
                            paid, completed.pickup.name, completed.dropoff.name
                        ));
                    }
                    Err(error) => {
                        runtime.notice = Some(error);
                    }
                }
            } else {
                runtime.notice = Some(format!("Take this delivery to {}.", target.name));
            }
            continue;
        }
        let pickup = runtime
            .manager
            .locations()
            .iter()
            .filter(|location| location.kind == DeliveryLocationKind::Pickup)
            .filter_map(|location| {
                let distance = walker.pos.distance(location.pos);
                (distance <= INTERACTION_RADIUS).then_some((location, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(location, _)| location.clone());
        if let Some(pickup) = pickup {
            runtime.menu = Some(DeliveryMenu {
                player: player.id,
                pickup_id: pickup.id,
            });
        }
    }
}

fn delivery_marker_gizmo_system(
    runtime: Res<DeliveryRuntime>,
    editor: Option<Res<EditorMode>>,
    mut gizmos: Gizmos,
) {
    if editor.as_ref().is_some_and(|mode| mode.active) {
        return;
    }
    for location in runtime.manager.locations() {
        let color = match location.kind {
            DeliveryLocationKind::Pickup => Color::srgb_u8(255, 190, 65),
            DeliveryLocationKind::Dropoff => Color::srgb_u8(80, 200, 235),
        };
        gizmos.circle_2d(Isometry2d::from_translation(location.pos), 28.0, color);
        gizmos.circle_2d(Isometry2d::from_translation(location.pos), 7.0, color);
        gizmos.line_2d(
            location.pos + Vec2::new(-14.0, 0.0),
            location.pos + Vec2::new(14.0, 0.0),
            color,
        );
        gizmos.line_2d(
            location.pos + Vec2::new(0.0, -14.0),
            location.pos + Vec2::new(0.0, 14.0),
            color,
        );
    }
}

fn emit_job_event(
    bus: Option<&BusResource>,
    topic: &str,
    player_id: u8,
    job: &crate::delivery_system::DeliveryJob,
) {
    let Some(bus) = bus else {
        return;
    };
    if let Err(error) = bus.0.emit(
        topic,
        json!({
            "player_id": player_id,
            "job_id": job.id,
            "pickup_id": job.pickup.id,
            "dropoff_id": job.dropoff.id,
            "distance": job.distance,
            "payment": job.payment,
        }),
        "delivery",
        false,
    ) {
        bevy::log::warn!("delivery: could not emit {topic}: {error}");
    }
}

fn delivery_ui_system(
    mut contexts: EguiContexts,
    editor: Option<Res<EditorMode>>,
    players: Query<(&Player, &AvatarMode, &WalkState)>,
    mut runtime: ResMut<DeliveryRuntime>,
    bus: Option<Res<BusResource>>,
) -> Result {
    if editor.as_ref().is_some_and(|mode| mode.active) {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let menu = runtime.menu.clone();
    let mut open = menu.is_some();
    let mut accepted: Option<(u8, String)> = None;
    if let Some(menu) = menu {
        let offers = runtime.manager.offers_from(&menu.pickup_id);
        let pickup_name = runtime
            .manager
            .locations()
            .iter()
            .find(|location| location.id == menu.pickup_id)
            .map(|location| location.name.as_str())
            .unwrap_or("Pickup");
        egui::Window::new(format!("Available jobs · P{}", menu.player.index() + 1))
            .id(egui::Id::new("mtt_delivery_offers"))
            .default_width(440.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.heading("Delivery board");
                ui.label(format!("Pickup location: {pickup_name}"));
                ui.small(format!(
                    "{} route(s) · ${} earned from deliveries",
                    offers.len(),
                    runtime.manager.total_earned(menu.player.0)
                ));
                ui.separator();
                if offers.is_empty() {
                    ui.label("No delivery routes are available yet.");
                    ui.small("Add a Dropoff in the World Editor to create a route.");
                }
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for offer in offers {
                            ui.group(|ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.strong(format!("To {}", offer.dropoff.name));
                                        ui.small(format!(
                                            "Route · {:.0} map units",
                                            offer.distance
                                        ));
                                        ui.small(format!(
                                            "Estimated rate · ${:.2} per map unit",
                                            offer.payment as f32 / offer.distance.max(1.0)
                                        ));
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .button(format!("Accept · ${}", offer.payment))
                                                .clicked()
                                            {
                                                accepted = Some((menu.player.0, offer.id.clone()));
                                            }
                                        },
                                    );
                                });
                            });
                            ui.add_space(4.0);
                        }
                    });
            });
        if !open {
            runtime.menu = None;
        }
    }
    if let Some((player, job_id)) = accepted {
        match runtime.manager.accept(player, &job_id) {
            Ok(job) => {
                emit_job_event(bus.as_deref(), "delivery.job_accepted", player, &job);
                runtime.notice = Some(format!(
                    "Delivery accepted: {} → {} · ${}",
                    job.pickup.name, job.dropoff.name, job.payment
                ));
                runtime.menu = None;
            }
            Err(error) => runtime.notice = Some(error),
        }
    }

    let prompts: Vec<(PlayerId, String)> = players
        .iter()
        .filter_map(|(player, mode, walker)| {
            if let Some(job) = runtime.manager.active_job(player.id.0) {
                return Some((
                    player.id,
                    format!(
                        "Deliver to {} · ${} · F at dropoff",
                        job.dropoff.name, job.payment
                    ),
                ));
            }
            if !mode.on_foot() {
                return None;
            }
            runtime
                .manager
                .locations()
                .iter()
                .filter(|location| location.kind == DeliveryLocationKind::Pickup)
                .filter_map(|location| {
                    let distance = walker.pos.distance(location.pos);
                    (distance <= INTERACTION_RADIUS).then_some((location, distance))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(location, _)| {
                    (
                        player.id,
                        format!("F · Browse delivery jobs at {}", location.name),
                    )
                })
        })
        .collect();
    if !prompts.is_empty() || runtime.notice.is_some() {
        egui::Area::new("mtt_delivery_status".into())
            .fixed_pos(ctx.viewport_rect().left_bottom() + egui::vec2(12.0, -12.0))
            .pivot(egui::Align2::LEFT_BOTTOM)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(egui::Color32::from_black_alpha(190))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(9))
                    .show(ui, |ui| {
                        for (player, text) in &prompts {
                            ui.label(format!("P{} · {text}", player.index() + 1));
                        }
                        if let Some(notice) = runtime.notice.as_deref() {
                            ui.label(notice);
                        }
                    });
            });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delivery_system::{DeliveryLocation, DeliveryLocationKind};

    #[test]
    fn job_offer_is_accepted_from_pickup_and_shown_for_player() {
        let mut runtime = DeliveryRuntime::default();
        runtime.manager.set_locations(vec![
            DeliveryLocation::new("pickup", "Depot", DeliveryLocationKind::Pickup, Vec2::ZERO),
            DeliveryLocation::new(
                "dropoff",
                "Store",
                DeliveryLocationKind::Dropoff,
                Vec2::new(500.0, 0.0),
            ),
        ]);
        runtime
            .manager
            .accept(1, "pickup->dropoff")
            .expect("offer exists");
        assert_eq!(
            runtime
                .manager
                .active_job(1)
                .map(|job| job.dropoff.name.as_str()),
            Some("Store")
        );
    }
}
