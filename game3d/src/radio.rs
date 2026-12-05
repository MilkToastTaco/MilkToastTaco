//! Game3D Walkie Talkie UI backed by the shared Rust radio network.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};
use mtt_game::gameplay::radio_system::radio_system::{RadioConfig, RadioSystem};

use crate::configuration::GameConfiguration;
use crate::inventory::{ItemRadialActionSelected, PlayerInventory};
use crate::player::Player;

const WALKIE_TALKIE_ITEM_ID: i32 = 9006;
const TURN_ON_WALKIE_TALKIE_ACTION: &str = "turn_on_walkie_talkie";
const CHAT_HISTORY_LIMIT: usize = 12;
const TRAFFIC_HISTORY_LIMIT: usize = 64;
const TRAFFIC_SAMPLE_INTERVAL_SECONDS: f32 = 0.1;

#[derive(Clone)]
struct ChatMessage {
    tx_id: u64,
    text: String,
    updated_at: Instant,
}

#[derive(Resource)]
pub(crate) struct WalkieTalkieState {
    pub(crate) open: bool,
    radio: RadioSystem,
    radios_by_player: HashMap<Entity, String>,
    active_player: Option<Entity>,
    message_input: String,
    messages: VecDeque<ChatMessage>,
    received_text: HashMap<u64, (String, String)>,
    traffic_history: VecDeque<f32>,
    traffic_level: f32,
    traffic_sample_elapsed: f32,
    status: Option<String>,
}

impl Default for WalkieTalkieState {
    fn default() -> Self {
        Self {
            open: false,
            radio: RadioSystem::new(),
            radios_by_player: HashMap::new(),
            active_player: None,
            message_input: String::new(),
            messages: VecDeque::new(),
            received_text: HashMap::new(),
            traffic_history: VecDeque::new(),
            traffic_level: 0.0,
            traffic_sample_elapsed: 0.0,
            status: None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RadioPlugin;

impl Plugin for RadioPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WalkieTalkieState>()
            .add_systems(
                Update,
                (activate_walkie_talkie, update_radio_network).chain(),
            )
            .add_systems(EguiPrimaryContextPass, walkie_talkie_window);
    }
}

fn radio_id_for_player(player: Entity) -> String {
    format!("game3d_walkie_{}_{}", player.index(), player.generation())
}

fn activate_walkie_talkie(
    mut actions: MessageReader<ItemRadialActionSelected>,
    mut state: ResMut<WalkieTalkieState>,
    players: Query<(&Transform, &PlayerInventory), With<Player>>,
) {
    for action in actions.read() {
        if action.item_id != WALKIE_TALKIE_ITEM_ID
            || action.action_id != TURN_ON_WALKIE_TALKIE_ACTION
        {
            continue;
        }
        let Ok((transform, inventory)) = players.get(action.player) else {
            continue;
        };
        let is_in_active_slot = inventory
            .active_slots()
            .get(action.active_slot)
            .and_then(Option::as_ref)
            .is_some_and(|stack| stack.item_id == WALKIE_TALKIE_ITEM_ID && stack.quantity > 0);
        if !is_in_active_slot {
            continue;
        }

        let radio_id = state
            .radios_by_player
            .entry(action.player)
            .or_insert_with(|| radio_id_for_player(action.player))
            .clone();
        if state.radio.get_radio(&radio_id).is_none() {
            let config = RadioConfig {
                radio_id: Some(radio_id.clone()),
                band: "uhf".to_string(),
                channel: Some(1),
                pos: transform.translation.to_array().map(f64::from),
                powered: false,
                ..default()
            };
            if let Err(error) = state.radio.create_radio(config) {
                crate::logging::error(
                    "radio",
                    &format!("Could not turn on Walkie Talkie: {error}"),
                );
                state.status = Some(format!("Could not turn on Walkie Talkie: {error}"));
                continue;
            }
        }
        if let Err(error) = state.radio.set_power(&radio_id, true) {
            crate::logging::error(
                "radio",
                &format!("Could not turn on Walkie Talkie: {error}"),
            );
            state.status = Some(format!("Could not turn on Walkie Talkie: {error}"));
            continue;
        }
        state.active_player = Some(action.player);
        state.open = true;
        state.status = None;
    }
}

fn update_radio_network(
    time: Res<Time>,
    configuration: Res<GameConfiguration>,
    mut state: ResMut<WalkieTalkieState>,
    players: Query<(Entity, &Transform), With<Player>>,
) {
    let delta = time.delta_secs().max(0.0);
    let positions: Vec<_> = players
        .iter()
        .filter_map(|(player, transform)| {
            state
                .radios_by_player
                .get(&player)
                .map(|radio_id| (radio_id.clone(), transform.translation))
        })
        .collect();
    for (radio_id, position) in positions {
        if let Err(error) = state
            .radio
            .set_pos(&radio_id, position.to_array().map(f64::from))
        {
            crate::logging::warning(
                "radio",
                &format!("Could not update Walkie Talkie position: {error}"),
            );
        }
    }

    state.radio.tick(f64::from(delta));
    let radio_ids: Vec<_> = state.radios_by_player.values().cloned().collect();
    let mut received_traffic = false;
    for radio_id in radio_ids {
        let events = match state.radio.listen(&radio_id, true) {
            Ok(result) => result["events"].as_array().cloned().unwrap_or_default(),
            Err(error) => {
                crate::logging::warning(
                    "radio",
                    &format!("Could not read radio messages: {error}"),
                );
                continue;
            }
        };
        for event in events {
            let tx_id = event["tx_id"].as_u64();
            let from_radio = event["from_radio"].as_str().unwrap_or("Unknown radio");
            match event["event"].as_str() {
                Some("word") => {
                    let (Some(tx_id), Some(word)) = (tx_id, event["word"].as_str()) else {
                        continue;
                    };
                    let entry = state
                        .received_text
                        .entry(tx_id)
                        .or_insert_with(|| (from_radio.to_string(), String::new()));
                    if !entry.1.is_empty() {
                        entry.1.push(' ');
                    }
                    entry.1.push_str(word);
                    let text = format!("{}: {}", entry.0, entry.1);
                    upsert_chat_message(&mut state.messages, tx_id, text, Instant::now());
                    received_traffic = true;
                }
                Some("dropout") => {
                    let Some(tx_id) = tx_id else {
                        continue;
                    };
                    if let Some((sender, text)) = state.received_text.get(&tx_id).cloned() {
                        upsert_chat_message(
                            &mut state.messages,
                            tx_id,
                            format!("{sender}: {text} [signal lost]"),
                            Instant::now(),
                        );
                    }
                    received_traffic = true;
                }
                _ => {}
            }
        }
    }

    let transmitting = state
        .radio
        .active_transmissions()
        .iter()
        .any(|transmission| {
            transmission["radio_id"]
                .as_str()
                .is_some_and(|radio_id| state.radios_by_player.values().any(|id| id == radio_id))
        });
    if transmitting {
        state.traffic_level = 1.0;
    } else {
        state.traffic_level = (state.traffic_level - delta * 0.8).max(0.0);
    }
    if received_traffic {
        state.traffic_level = state.traffic_level.max(0.8);
    }

    state.traffic_sample_elapsed += delta;
    while state.traffic_sample_elapsed >= TRAFFIC_SAMPLE_INTERVAL_SECONDS {
        state.traffic_sample_elapsed -= TRAFFIC_SAMPLE_INTERVAL_SECONDS;
        let traffic_level = state.traffic_level;
        state.traffic_history.push_back(traffic_level);
        while state.traffic_history.len() > TRAFFIC_HISTORY_LIMIT {
            state.traffic_history.pop_front();
        }
    }

    let message_lifetime = Duration::from_secs(u64::from(
        configuration.radio_message_duration_seconds.clamp(1, 15),
    ));
    let now = Instant::now();
    state
        .messages
        .retain(|message| now.saturating_duration_since(message.updated_at) < message_lifetime);
    let retained_ids: std::collections::HashSet<_> =
        state.messages.iter().map(|message| message.tx_id).collect();
    state
        .received_text
        .retain(|tx_id, _| retained_ids.contains(tx_id));
}

fn upsert_chat_message(
    messages: &mut VecDeque<ChatMessage>,
    tx_id: u64,
    text: String,
    now: Instant,
) {
    if let Some(message) = messages.iter_mut().find(|message| message.tx_id == tx_id) {
        message.text = text;
        message.updated_at = now;
        return;
    }
    while messages.len() >= CHAT_HISTORY_LIMIT {
        messages.pop_front();
    }
    messages.push_back(ChatMessage {
        tx_id,
        text,
        updated_at: now,
    });
}

fn transmit_message(
    state: &mut WalkieTalkieState,
    radio_id: &str,
    text: &str,
) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Type a message before sending.".to_string());
    }
    let result = state.radio.talk(radio_id, text)?;
    let tx_id = result["tx_id"]
        .as_u64()
        .ok_or_else(|| "The radio did not return a transmission ID.".to_string())?;
    upsert_chat_message(
        &mut state.messages,
        tx_id,
        format!("You: {text}"),
        Instant::now(),
    );
    state.traffic_level = 1.0;
    state.status = None;
    Ok(())
}

fn message_opacity(age: Duration, lifetime: Duration) -> f32 {
    if age >= lifetime || lifetime.is_zero() {
        return 0.0;
    }
    let fade_duration = Duration::from_secs_f32((lifetime.as_secs_f32() / 3.0).max(0.1));
    let fade_start = lifetime.saturating_sub(fade_duration);
    if age <= fade_start {
        1.0
    } else {
        (1.0 - age.saturating_sub(fade_start).as_secs_f32() / fade_duration.as_secs_f32())
            .clamp(0.0, 1.0)
    }
}

fn draw_traffic_graph(ui: &mut egui::Ui, history: &[f32]) {
    let (response, painter) =
        ui.allocate_painter(egui::vec2(ui.available_width(), 72.0), egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_rgb(18, 24, 28));
    let inner = rect.shrink(7.0);
    painter.line_segment(
        [
            egui::pos2(inner.left(), inner.bottom()),
            egui::pos2(inner.right(), inner.bottom()),
        ],
        egui::Stroke::new(1.0, egui::Color32::from_gray(90)),
    );
    if history.is_empty() {
        return;
    }
    let width_per_sample = inner.width() / history.len() as f32;
    for (index, sample) in history.iter().enumerate() {
        let x = inner.left() + (index as f32 + 0.5) * width_per_sample;
        let level = sample.clamp(0.0, 1.0);
        let y = inner.bottom() - level * inner.height();
        painter.line_segment(
            [egui::pos2(x, inner.bottom()), egui::pos2(x, y)],
            egui::Stroke::new(
                width_per_sample.max(1.0),
                egui::Color32::from_rgb(95, 220, 145),
            ),
        );
    }
}

fn walkie_talkie_window(
    mut contexts: EguiContexts,
    mut state: ResMut<WalkieTalkieState>,
    configuration: Res<GameConfiguration>,
) {
    if !state.open {
        return;
    }
    let Some(player) = state.active_player else {
        state.open = false;
        return;
    };
    let Some(radio_id) = state.radios_by_player.get(&player).cloned() else {
        state.open = false;
        return;
    };
    let Some(radio_info) = state.radio.get_radio(&radio_id) else {
        state.open = false;
        return;
    };
    let Some(ctx) = contexts.ctx_mut().ok() else {
        return;
    };

    let current_band = radio_info["band_id"].as_str().unwrap_or("uhf").to_string();
    let current_channel = radio_info["channel"].as_i64().unwrap_or(1) as i32;
    let frequency = radio_info["freq_mhz"].as_f64().unwrap_or_default();
    let powered = radio_info["powered"].as_bool().unwrap_or(false);
    let bands: Vec<_> = {
        let mut bands: Vec<_> = state
            .radio
            .radio_defs()
            .bands
            .values()
            .map(|band| {
                (
                    band.id.clone(),
                    band.name.clone(),
                    band.channels
                        .iter()
                        .map(|channel| (channel.number, channel.mhz, channel.tag.clone()))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        bands.sort_by(|left, right| left.0.cmp(&right.0));
        bands
    };
    let mut selected_band = current_band.clone();
    let mut selected_channel = current_channel;
    let history: Vec<_> = state.traffic_history.iter().copied().collect();
    let lifetime = Duration::from_secs(u64::from(
        configuration.radio_message_duration_seconds.clamp(1, 15),
    ));
    let now = Instant::now();
    let messages: Vec<_> = state
        .messages
        .iter()
        .map(|message| {
            (
                message.text.clone(),
                message_opacity(now.saturating_duration_since(message.updated_at), lifetime),
            )
        })
        .collect();
    let mut message_input = std::mem::take(&mut state.message_input);
    let status = state.status.clone();
    let mut is_open = state.open;
    let mut pending_tune: Option<(String, i32)> = None;
    let mut power_change = None;
    let mut send_requested = false;
    let mut turn_off_requested = false;

    egui::Window::new("Walkie Talkie")
        .id("mtt_game3d_walkie_talkie".into())
        .default_pos([150.0, 100.0])
        .default_width(430.0)
        .resizable(true)
        .open(&mut is_open)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.strong(if powered { "POWER ON" } else { "POWER OFF" });
                ui.label(format!("{frequency:.4} MHz"));
            });
            ui.horizontal(|ui| {
                ui.label("Band");
                egui::ComboBox::from_id_salt("mtt_walkie_band")
                    .selected_text(
                        bands
                            .iter()
                            .find(|band| band.0 == selected_band)
                            .map(|band| band.1.as_str())
                            .unwrap_or("No radio bands"),
                    )
                    .show_ui(ui, |ui| {
                        for (band_id, name, _) in &bands {
                            ui.selectable_value(&mut selected_band, band_id.clone(), name);
                        }
                    });
            });
            if selected_band != current_band {
                if let Some((_, _, channels)) = bands.iter().find(|band| band.0 == selected_band) {
                    if let Some((number, _, _)) = channels.first() {
                        selected_channel = *number;
                    }
                }
            }
            if let Some((_, _, channels)) = bands.iter().find(|band| band.0 == selected_band) {
                ui.horizontal(|ui| {
                    ui.label("Channel");
                    egui::ComboBox::from_id_salt("mtt_walkie_channel")
                        .selected_text(
                            channels
                                .iter()
                                .find(|channel| channel.0 == selected_channel)
                                .map(|channel| {
                                    if channel.2.is_empty() {
                                        format!("Channel {}", channel.0)
                                    } else {
                                        format!("Channel {} ({})", channel.0, channel.2)
                                    }
                                })
                                .unwrap_or_else(|| "No channels".to_string()),
                        )
                        .show_ui(ui, |ui| {
                            for (number, mhz, tag) in channels {
                                let label = if tag.is_empty() {
                                    format!("Channel {number} - {mhz:.4} MHz")
                                } else {
                                    format!("Channel {number} ({tag}) - {mhz:.4} MHz")
                                };
                                ui.selectable_value(&mut selected_channel, *number, label);
                            }
                        });
                });
                if selected_band != current_band || selected_channel != current_channel {
                    pending_tune = Some((selected_band.clone(), selected_channel));
                }
            } else {
                ui.weak("No radio channels are available.");
            }

            ui.label("Frequency activity");
            draw_traffic_graph(ui, &history);
            ui.separator();
            ui.heading("Radio chat");
            egui::ScrollArea::vertical()
                .id_salt("mtt_walkie_chat")
                .max_height(160.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if messages.is_empty() {
                        ui.weak("No recent messages.");
                    }
                    for (message, opacity) in &messages {
                        let alpha = (opacity * 255.0).round() as u8;
                        ui.label(
                            egui::RichText::new(message)
                                .color(egui::Color32::from_rgba_unmultiplied(230, 238, 244, alpha)),
                        );
                    }
                });
            ui.horizontal(|ui| {
                let response = ui.add_sized(
                    [ui.available_width() - 54.0, 26.0],
                    egui::TextEdit::singleline(&mut message_input)
                        .hint_text("Type a message and press Enter"),
                );
                send_requested |=
                    response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                send_requested |= ui.button("Send").clicked();
            });
            ui.horizontal(|ui| {
                if powered {
                    if ui.button("Turn Off Walkie Talkie").clicked() {
                        power_change = Some(false);
                        turn_off_requested = true;
                    }
                } else if ui.button("Turn On Walkie Talkie").clicked() {
                    power_change = Some(true);
                }
                if let Some(message) = &status {
                    ui.weak(message);
                }
            });
        });

    if turn_off_requested {
        is_open = false;
    }
    state.open = is_open;
    state.message_input = message_input;
    state.status = status;
    if let Some((band, channel)) = pending_tune {
        if let Err(error) = state
            .radio
            .tune_radio(&radio_id, Some(&band), Some(channel), None)
        {
            state.status = Some(format!("Could not tune Walkie Talkie: {error}"));
        }
    }
    if let Some(powered) = power_change {
        if let Err(error) = state.radio.set_power(&radio_id, powered) {
            state.status = Some(format!("Could not change Walkie Talkie power: {error}"));
        } else if !powered {
            state.open = false;
        }
    }
    if send_requested {
        let text = state.message_input.clone();
        match transmit_message(&mut state, &radio_id, &text) {
            Ok(()) => state.message_input.clear(),
            Err(error) => state.status = Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_opacity_fades_during_the_final_third_of_its_lifetime() {
        let lifetime = Duration::from_secs(3);

        assert_eq!(message_opacity(Duration::from_secs(1), lifetime), 1.0);
        assert!(message_opacity(Duration::from_millis(2800), lifetime) < 0.5);
        assert_eq!(message_opacity(lifetime, lifetime), 0.0);
    }

    #[test]
    fn walkie_message_uses_the_shared_radio_network() {
        let mut state = WalkieTalkieState::default();
        let sender = "game3d_walkie_sender";
        let receiver = "game3d_walkie_receiver";
        for (radio_id, x) in [(sender, 0.0), (receiver, 1.0)] {
            state
                .radio
                .create_radio(RadioConfig {
                    radio_id: Some(radio_id.to_string()),
                    band: "uhf".to_string(),
                    channel: Some(1),
                    pos: [x, 0.0, 0.0],
                    ..default()
                })
                .expect("radio should be created");
        }

        transmit_message(&mut state, sender, "Hello survey team").unwrap();
        state.radio.tick(2.0);
        let received = state
            .radio
            .listen(receiver, true)
            .expect("receiver should hear the message");

        assert_eq!(received["text"], "Hello survey team");
        assert_eq!(
            state.messages.back().unwrap().text,
            "You: Hello survey team"
        );
        assert_eq!(state.traffic_level, 1.0);
    }
}
