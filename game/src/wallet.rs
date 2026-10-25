//! Wallet bridge (`wallet`).
//!
//! The money in the game lives in the reusable bank/wallet sim
//! (`game/src/gameplay/bank_wallet_system/`): one balance per owner,
//! plus cards, loans and fees. This module is the Bevy side of it:
//!
//! - [`Wallet`] owns the sim and wires its event sink to the central bus
//!   (`bank.balance_changed` and the rest of the `bank.*` topics).
//! - [`wallet_owner`] maps a player slot to an owner id
//!   (`profile_<id>:player_<n>`) — the same shape the bank and save systems
//!   use.
//! - Delivery payments land in the wallet (see [`crate::delivery`]), and
//!   the HUD shows the balance.
//!
//! It is deliberately the ONLY thing in the game that moves money, so
//! future systems (shops, fuel, wages, fines) call [`Wallet::credit`] /
//! [`Wallet::debit`] instead of growing their own money handling.

use crate::bank_wallet_system::bank_wallet_defs::BankDefs;
use crate::bank_wallet_system::bank_wallet_system::{BankWalletSystem, BANK_SAVE_KEY};
use crate::bus::{bus_sink_for, BusResource};
use crate::engine::engine_save_manager::{default_manager, SaveError, SaveManager};
use crate::engine::engine_save_registry::SaveRegistry;
use crate::players::PlayerId;
use bevy::prelude::*;

// The fallback profile for direct game launches without launcher arguments.
pub const LOCAL_PROFILE: u8 = 1;

// The wallet (one instance per game session).
#[derive(Resource)]
pub struct Wallet {
    /// The reusable finance sim behind it.
    pub system: BankWalletSystem,
    /// The profile selected by the launcher for this game session.
    pub profile_id: u8,
}

impl Default for Wallet {
    fn default() -> Self {
        Wallet {
            system: BankWalletSystem::with_defs(BankDefs::load_default()),
            profile_id: LOCAL_PROFILE,
        }
    }
}

impl Wallet {
    /// The owner id of a player slot (`profile_1:player_2` for P2).
    pub fn owner_for(&self, player: PlayerId) -> String {
        BankWalletSystem::local_owner(self.profile_id, player.index() as u32 + 1)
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
            .add_systems(
                Startup,
                (load_profile_wallet_at_start, wire_wallet_bus).chain(),
            )
            .add_systems(Last, save_profile_wallet_on_exit);
    }
}

fn load_profile_wallet_at_start(
    mut wallet: ResMut<Wallet>,
    args: Option<Res<crate::scene::RendererArgs>>,
) {
    if let Some(args) = args {
        wallet.profile_id = args.profile_id;
    }
    match load_profile_wallet(&mut wallet, &default_manager()) {
        Ok(true) => info!("Loaded wallet for profile {}.", wallet.profile_id),
        Ok(false) => {}
        Err(error) => warn!(
            "Could not load wallet for profile {}: {error}",
            wallet.profile_id
        ),
    }
}

fn save_profile_wallet_on_exit(mut exits: MessageReader<AppExit>, wallet: Res<Wallet>) {
    if exits.read().count() == 0 {
        return;
    }
    match save_profile_wallet(&wallet, &default_manager()) {
        Ok(path) => info!(
            "Saved wallet for profile {} to {}.",
            wallet.profile_id,
            path.display()
        ),
        Err(error) => warn!(
            "Could not save wallet for profile {}: {error}",
            wallet.profile_id
        ),
    }
}

/// Restore the bank/wallet state from the selected profile save, if present.
pub fn load_profile_wallet(wallet: &mut Wallet, manager: &SaveManager) -> Result<bool, SaveError> {
    let Some(states) = manager.peek(wallet.profile_id)? else {
        return Ok(false);
    };
    let state = [
        BANK_SAVE_KEY,
        "wallet",
        "economy",
        "bank_wallet",
        "bank_cards",
    ]
    .iter()
    .find_map(|key| states.get(*key));
    let Some(state) = state else {
        return Ok(false);
    };
    wallet.system.load_state(state);
    Ok(true)
}

/// Save the wallet under the canonical bank section without changing the
/// profile's displayed save name.
pub fn save_profile_wallet(
    wallet: &Wallet,
    manager: &SaveManager,
) -> Result<std::path::PathBuf, SaveError> {
    let info = manager.save_info(wallet.profile_id)?;
    let name = if info.exists && !info.name.trim().is_empty() {
        info.name
    } else {
        format!("Player {}", wallet.profile_id)
    };
    let state = wallet.system.save_state();
    let mut registry = SaveRegistry::new();
    registry
        .register_fns(BANK_SAVE_KEY, move || Ok(state.clone()), |_| Ok(()), vec![])
        .map_err(SaveError::Io)?;
    manager.save(wallet.profile_id, &name, &registry, None)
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
    fn profile_argument_selects_profile_and_invalid_values_are_ignored() {
        let args = |value: &str| vec!["mtt_game".to_string(), format!("--profile={value}")];
        assert_eq!(
            crate::scene::RendererArgs::from_args(&args("7")).profile_id,
            7
        );
        assert_eq!(
            crate::scene::RendererArgs::from_args(&args("0")).profile_id,
            1
        );
        assert_eq!(
            crate::scene::RendererArgs::from_args(&args("21")).profile_id,
            1
        );
        assert_eq!(
            crate::scene::RendererArgs::from_args(&args("not-a-number")).profile_id,
            1
        );
    }

    #[test]
    fn profile_save_restores_the_selected_players_wallets() {
        let root = std::env::temp_dir().join(format!(
            "mtt_wallet_profile_save_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock")
                .as_nanos()
        ));
        let manager = SaveManager::new(root.clone());
        let mut wallet = Wallet {
            profile_id: 7,
            ..default()
        };
        wallet
            .credit(PlayerId(0), 1250.0)
            .expect("credit player one");
        wallet.credit(PlayerId(1), 40.0).expect("credit player two");
        save_profile_wallet(&wallet, &manager).expect("save wallet");

        let mut loaded = Wallet {
            profile_id: 7,
            ..default()
        };
        assert!(load_profile_wallet(&mut loaded, &manager).expect("load wallet"));
        assert_eq!(loaded.balance(PlayerId(0)), 1250.0);
        assert_eq!(loaded.balance(PlayerId(1)), 40.0);
        assert!(!root.join("profile_1").exists());
        assert!(root.join("profile_7").join("save.xml").is_file());

        std::fs::remove_dir_all(root).expect("clean temporary save root");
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
