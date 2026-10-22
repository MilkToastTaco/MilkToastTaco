//! Wallet bridge (`wallet`).
//!
//! The money in the game lives in the reusable bank/wallet sim
//! (`game/systems/gameplay/bank_wallet_system/`): one balance per owner,
//! plus cards, loans and fees. This module is the Bevy side of it:
//!
//! - [`Wallet`] owns the sim and wires its event sink to the central bus
//!   (`bank.balance_changed` and the rest of the `bank.*` topics).
//! - [`wallet_owner`] maps a player slot to an owner id
//!   (`profile_1:player_1`) — the same shape the bank system, the save
//!   system and the future netplay owners use.
//! - Delivery payments land in the wallet (see [`crate::delivery`]), and
//!   the HUD shows the balance.
//!
//! It is deliberately the ONLY thing in the game that moves money, so
//! future systems (shops, fuel, wages, fines) call [`Wallet::credit`] /
//! [`Wallet::debit`] instead of growing their own money handling.

use crate::bus::{BusResource, bus_sink_for};
use crate::players::PlayerId;
use crate::bank_wallet_system::bank_wallet_defs::BankDefs;
use crate::bank_wallet_system::bank_wallet_system::BankWalletSystem;
use bevy::prelude::*;

// The profile id used for local players. The launcher passes a profile
// through the command line, but the game itself runs on profile 1 until
// save wiring lands.
pub const LOCAL_PROFILE: u8 = 1;

// The wallet (one instance per game session).
#[derive(Resource)]
pub struct Wallet {
    /// The reusable finance sim behind it.
    pub system: BankWalletSystem,
}

impl Default for Wallet {
    fn default() -> Self {
        Wallet {
            system: BankWalletSystem::with_defs(BankDefs::load_default()),
        }
    }
}

impl Wallet {
    /// The owner id of a player slot (`profile_1:player_2` for P2).
    pub fn owner_for(&self, player: PlayerId) -> String {
        BankWalletSystem::local_owner(LOCAL_PROFILE, player.index() as u32 + 1)
    }

    /// The player's wallet balance (0 for a player who never earned).
    pub fn balance(&self, player: PlayerId) -> f64 {
        self.system.get_cash(&self.owner_for(player))
    }

    /// Put money in a player's wallet (a completed delivery, a paycheck).
    /// Returns the new balance, or the reason it was refused (a bad
    /// amount never moves money).
    pub fn credit(&mut self, player: PlayerId, amount: f64) -> Result<f64, String> {
        let owner = self.owner_for(player);
        self.system.add_cash(&owner, amount)
    }

    /// Take money out of a player's wallet. `Ok(false)` means they cannot
    /// afford it (nothing was taken).
    pub fn debit(&mut self, player: PlayerId, amount: f64) -> Result<bool, String> {
        let owner = self.owner_for(player);
        self.system.deduct_cash(&owner, amount)
    }

    /// Whether the player can cover an amount.
    pub fn can_afford(&self, player: PlayerId, amount: f64) -> bool {
        self.system.can_afford(&self.owner_for(player), amount)
    }
}

// The wallet plugin: owns the sim, wires the bus sink, and keeps the
// bank catalog fresh.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WalletPlugin;

impl Plugin for WalletPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Wallet>()
            .add_systems(Startup, wire_wallet_bus);
    }
}

// Startup: hand the sim its bus sink so every balance change is
// announced on the central bus (`bank.balance_changed`).
fn wire_wallet_bus(mut wallet: ResMut<Wallet>, bus: Option<Res<BusResource>>) {
    if let Some(bus) = bus {
        wallet
            .system
            .set_event_sink(bus_sink_for(&bus.0, "bank_wallet"));
    }
    let warn: std::sync::Arc<dyn Fn(String) + Send + Sync> =
        std::sync::Arc::new(|msg| bevy::log::warn!("wallet: {msg}"));
    wallet.system.set_warn_sink(warn);
}

// A player's money, formatted for the HUD ("$1,250" / "-$40").
pub fn format_money(amount: f64) -> String {
    if !amount.is_finite() {
        return "$0".to_string();
    }
    let rounded = amount.round() as i64;
    let sign = if rounded < 0 { "-" } else { "" };
    let digits = rounded.unsigned_abs();
    let mut text = String::new();
    let digits = digits.to_string();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(ch);
    }
    format!("{sign}${text}")
}

#[cfg(test)]
mod wallet_tests {
    use super::*;

    #[test]
    fn owners_follow_the_save_owner_convention() {
        let wallet = Wallet::default();
        assert_eq!(wallet.owner_for(PlayerId(0)), "profile_1:player_1");
        assert_eq!(wallet.owner_for(PlayerId(1)), "profile_1:player_2");
    }

    #[test]
    fn credits_land_in_the_players_wallet() {
        let mut wallet = Wallet::default();
        assert_eq!(wallet.balance(PlayerId(0)), 0.0);
        wallet.credit(PlayerId(0), 250.0).expect("credit");
        assert_eq!(wallet.balance(PlayerId(0)), 250.0);
        // Players have their own wallets.
        assert_eq!(wallet.balance(PlayerId(1)), 0.0);
        wallet.credit(PlayerId(1), 10.0).expect("credit");
        assert_eq!(wallet.balance(PlayerId(0)), 250.0);
        assert_eq!(wallet.balance(PlayerId(1)), 10.0);
    }

    #[test]
    fn debits_respect_the_balance() {
        let mut wallet = Wallet::default();
        wallet.credit(PlayerId(0), 100.0).expect("credit");
        assert!(wallet.debit(PlayerId(0), 40.0).expect("debit"));
        assert_eq!(wallet.balance(PlayerId(0)), 60.0);
        // Too much: nothing is taken.
        assert!(!wallet.debit(PlayerId(0), 500.0).expect("debit"));
        assert_eq!(wallet.balance(PlayerId(0)), 60.0);
        assert!(!wallet.can_afford(PlayerId(0), 61.0));
        assert!(wallet.can_afford(PlayerId(0), 60.0));
    }

    #[test]
    fn garbage_amounts_never_move_money() {
        let mut wallet = Wallet::default();
        wallet.credit(PlayerId(0), 100.0).expect("credit");
        for bad in [f64::NAN, f64::INFINITY, -50.0] {
            assert!(wallet.credit(PlayerId(0), bad).is_err());
            assert!(wallet.debit(PlayerId(0), bad).is_err());
        }
        assert_eq!(wallet.balance(PlayerId(0)), 100.0);
    }

    #[test]
    fn money_formats_for_the_hud() {
        assert_eq!(format_money(0.0), "$0");
        assert_eq!(format_money(1250.0), "$1,250");
        assert_eq!(format_money(-40.0), "-$40");
        assert_eq!(format_money(12.4), "$12");
        assert_eq!(format_money(f64::NAN), "$0");
    }
}
