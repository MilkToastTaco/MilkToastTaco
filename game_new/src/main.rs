//! game_new binary entry (egui UI lives here eventually).
//!
//! Launched from `launcher/` per `game_new/game_new.md`.

use game_new::engine::engine_event_bus as bus;

fn main() {
    // Smoke-check the ported event bus so `cargo run` proves wiring works.
    let bus = bus::EventBus::new();
    bus.emit(
        "game.tick",
        serde_json::json!({ "dt": 0.016 }),
        "system",
        false,
    )
    .expect("emit game.tick");
    println!(
        "game_new booted — bus history holds {} event(s).",
        bus.history("**", 50, 0).unwrap_or_default().len()
    );
}
