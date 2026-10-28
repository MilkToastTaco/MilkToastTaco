//! Knockdowns (`downed`).
//!
//! What happens when a player runs out of health. The health itself lives
//! in [`crate::status`] (`PlayerStatus`); this module owns the *aftermath*:
//!
//! - A player at zero health goes **down**: they stop moving (the driving
//!   and walking systems skip them), the HUD shows a countdown, and the
//!   world announces it on the event bus (`player.downed`).
//! - They pay the **hospital fee** — but only what they can afford (no
//!   debt, ever: the wallet refuses an overdraft).
//! - After [`RESPAWN_SECONDS`] they come back at their own spawn point
//!   with full health (`player.respawned`).
//!
//! The whole thing is one component on the player entity ([`Downed`]), so
//! it follows the couch-coop rules like every other per-player state.

use crate::bus::BusResource;
use crate::drive::DriveState;
use crate::players::{Player, PlayerId};
use crate::status::PlayerStatus;
use crate::walk::WalkState;
use bevy::prelude::*;

// How long a player stays down before they come back.
pub const RESPAWN_SECONDS: f32 = 6.0;

// The hospital fee for a knockdown. Charged only if the player can afford
// it (the wallet never goes into debt).
pub const HOSPITAL_FEE: f64 = 50.0;

// The down state of one player. A component on the player entity.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Downed {
    // Seconds left before the respawn.
    pub timer: f32,
    // Where they come back to (their own spawn spot).
    pub home: Vec2,
    // The hospital fee that was actually charged (0 = they could not pay
    // it, so they were let off).
    pub fee: f64,
}

impl Downed {
    // A fresh knockdown at `home`.
    pub fn fresh(home: Vec2) -> Self {
        Downed {
            timer: RESPAWN_SECONDS,
            home,
            fee: 0.0,
        }
    }

    // The countdown for the HUD ("4s").
    pub fn seconds_left(&self) -> f32 {
        self.timer.max(0.0)
    }
}

// The knockdown plugin: owns the per-frame system.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DownedPlugin;

#[derive(SystemSet, Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DownedSet;

impl Plugin for DownedPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, downed_system.in_set(DownedSet));
    }
}

// The player bodies the knockdown loop reads.
type DownedPlayers<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static Player,
        &'static mut PlayerStatus,
        &'static mut DriveState,
        &'static mut WalkState,
        Option<&'static Downed>,
    ),
>;

// The knockdown loop: go down at zero health, count down, come back.
#[allow(clippy::type_complexity)]
fn downed_system(
    mut commands: Commands,
    time: Res<Time>,
    bus: Option<Res<BusResource>>,
    mut wallet: Option<ResMut<crate::wallet::Wallet>>,
    mut players: DownedPlayers,
) {
    let dt = time.delta_secs().max(0.0);
    let player_count = players.iter().count().max(1);
    for (entity, player, mut status, mut car, mut feet, downed) in &mut players {
        match downed {
            // Already down: count down, then come back.
            Some(downed) => {
                let mut downed = *downed;
                downed.timer -= dt;
                if downed.timer > 0.0 {
                    commands.entity(entity).insert(downed);
                    continue;
                }
                // Back up: full health, back at the spawn point, and the
                // car is parked (not rolling).
                status.health = status.max_health;
                car.pos = downed.home;
                car.vel = Vec2::ZERO;
                car.speed = 0.0;
                feet.pos = downed.home;
                commands.entity(entity).remove::<Downed>();
                emit(
                    bus.as_deref(),
                    "player.respawned",
                    player.id,
                    serde_json::json!({ "respawn_seconds": RESPAWN_SECONDS }),
                );
            }
            // Not down yet: zero health means going down.
            None => {
                if !status.is_down() {
                    continue;
                }
                let home = crate::players::spawn_pos(player.id.index(), player_count);
                car.speed = 0.0;
                car.vel = Vec2::ZERO;
                // The hospital fee: only what they can pay.
                let mut fee = 0.0;
                if let Some(wallet) = wallet.as_mut() {
                    if wallet.debit(player.id, HOSPITAL_FEE).unwrap_or(false) {
                        fee = HOSPITAL_FEE;
                    }
                }
                commands
                    .entity(entity)
                    .insert(Downed {
                        fee,
                        ..Downed::fresh(home)
                    });
                emit(
                    bus.as_deref(),
                    "player.downed",
                    player.id,
                    serde_json::json!({ "respawn_seconds": RESPAWN_SECONDS, "fee": fee }),
                );
            }
        }
    }
}

// Announce a knockdown / respawn on the central bus.
fn emit(bus: Option<&BusResource>, topic: &str, player: PlayerId, payload: serde_json::Value) {
    let Some(bus) = bus else {
        return;
    };
    let mut payload = payload;
    if let Some(map) = payload.as_object_mut() {
        map.insert("player_id".to_string(), serde_json::json!(player.0));
    }
    if let Err(error) = bus.0.emit(topic, payload, "downed", false) {
        bevy::log::warn!("downed: could not emit {topic}: {error}");
    }
}

#[cfg(test)]
mod downed_tests {
    use super::*;
    use crate::wallet::Wallet;

    fn player_with_health(health: f32) -> (App, Entity) {
        let mut app = App::new();
        app.add_plugins(bevy::MinimalPlugins);
        app.add_plugins(DownedPlugin);
        app.init_resource::<Wallet>();
        let entity = app
            .world_mut()
            .spawn((
                Player { id: PlayerId(0) },
                PlayerStatus {
                    health,
                    max_health: 100.0,
                },
                DriveState::default(),
                WalkState::default(),
            ))
            .id();
        (app, entity)
    }

    #[test]
    fn a_player_at_zero_health_goes_down() {
        let (mut app, entity) = player_with_health(0.0);
        app.update();
        let downed = app.world().get::<Downed>(entity).expect("downed");
        assert!(downed.seconds_left() > 0.0);
        assert!(downed.seconds_left() <= RESPAWN_SECONDS);
    }

    #[test]
    fn a_healthy_player_is_untouched() {
        let (mut app, entity) = player_with_health(100.0);
        app.update();
        assert!(app.world().get::<Downed>(entity).is_none());
    }

    #[test]
    fn the_hospital_fee_is_charged_when_they_can_pay() {
        let (mut app, entity) = player_with_health(0.0);
        {
            let mut wallet = app.world_mut().resource_mut::<Wallet>();
            wallet.credit(PlayerId(0), 100.0).expect("credit");
        }
        app.update();
        let downed = app.world().get::<Downed>(entity).expect("downed");
        assert!((downed.fee - HOSPITAL_FEE).abs() < 1e-9);
        assert!(
            (app.world().resource::<Wallet>().balance(PlayerId(0)) - 50.0).abs() < 1e-9,
            "the fee should have been taken"
        );
    }

    #[test]
    fn a_broke_player_is_not_charged_into_debt() {
        let (mut app, entity) = player_with_health(0.0);
        app.update();
        let downed = app.world().get::<Downed>(entity).expect("downed");
        assert_eq!(downed.fee, 0.0, "no money, no fee, no debt");
        assert_eq!(app.world().resource::<Wallet>().balance(PlayerId(0)), 0.0);
    }

    #[test]
    fn the_respawn_restores_health_and_the_spawn_point() {
        let (mut app, entity) = player_with_health(0.0);
        app.update();
        // Wind the countdown down to the last moment.
        let home = Vec2::new(120.0, -40.0);
        {
            let mut downed = *app.world().get::<Downed>(entity).expect("downed");
            downed.timer = 0.001;
            downed.home = home;
            app.world_mut().entity_mut(entity).insert(downed);
        }
        app.update();
        app.update();
        assert!(app.world().get::<Downed>(entity).is_none(), "still down");
        let status = app.world().get::<PlayerStatus>(entity).expect("status");
        assert_eq!(status.health, 100.0, "health restored");
        let car = app.world().get::<DriveState>(entity).expect("car");
        assert_eq!(car.pos, home, "back at the spawn point");
        assert_eq!(car.speed, 0.0, "parked, not rolling");
    }
}
