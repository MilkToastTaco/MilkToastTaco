//! Shared bank and wallet finance state for the 3D game.

use std::sync::Arc;

use bevy::prelude::*;
use serde_json::Value;
pub use mtt_game::gameplay::bank_wallet_system::bank_wallet_cards::{BankCard, CardKind};
pub use mtt_game::gameplay::bank_wallet_system::bank_wallet_defs::{
    BankDef, BankDefs, InterestSchedule,
};
pub use mtt_game::gameplay::bank_wallet_system::bank_wallet_loans::{Loan, LoanStatus};
pub use mtt_game::gameplay::bank_wallet_system::bank_wallet_system::{
    BANK_SAVE_KEY, BankWalletSystem, PaySource, TimeReport,
};
pub use mtt_game::gameplay::bank_wallet_system::{
    bank_wallet_cards, bank_wallet_defs, bank_wallet_loans,
};

pub const GAME3D_PLAYER_OWNER: &str = "game3d:player_1";

/// A player's bank account: debit or credit, issued by one bank.
pub type Account = BankCard;

/// The single finance API used by game3d systems. Owners are stable ids such
/// as `game3d:player_1`, allowing multiple players to share this resource.
#[derive(Resource)]
pub struct Wallet {
    system: BankWalletSystem,
}

impl Default for Wallet {
    fn default() -> Self {
        let defs = BankDefs::load_default();
        for warning in &defs.last_warnings {
            crate::logging::warning("wallet", warning);
        }
        let mut system = BankWalletSystem::with_defs(defs);
        system.set_warn_sink(Arc::new(|message| {
            crate::logging::warning("wallet", &message);
        }));
        Self { system }
    }
}

impl Wallet {
    /// Read the loaded XML-backed bank catalog.
    pub fn banks(&self) -> &BankDefs {
        self.system.defs()
    }

    /// Open one debit or credit account. Bank limits are snapshotted at issue.
    pub fn open_account(
        &mut self,
        owner: &str,
        bank_id: &str,
        kind: CardKind,
    ) -> Result<Account, String> {
        self.system.open_account(owner, bank_id, kind)
    }

    /// Active accounts held by one player.
    pub fn accounts(&self, owner: &str) -> Vec<Account> {
        self.system.list_cards(owner)
    }

    /// Cash carried by one player.
    pub fn balance(&self, owner: &str) -> f64 {
        self.system.get_cash(owner)
    }

    /// Add earnings or other incoming cash.
    pub fn credit(&mut self, owner: &str, amount: f64) -> Result<f64, String> {
        self.system.add_cash(owner, amount)
    }

    /// Remove cash when affordable. Returns `false` without changing money
    /// when the player's balance is too low.
    pub fn debit(&mut self, owner: &str, amount: f64) -> Result<bool, String> {
        self.system.deduct_cash(owner, amount)
    }

    /// Whether wallet cash can cover an amount.
    pub fn can_afford(&self, owner: &str, amount: f64) -> bool {
        self.system.can_afford(owner, amount)
    }

    /// Access the complete finance API for transfers, payments, loans,
    /// statements, time advancement and save snapshots.
    pub fn system(&self) -> &BankWalletSystem {
        &self.system
    }

    /// Mutably access the complete finance API.
    pub fn system_mut(&mut self) -> &mut BankWalletSystem {
        &mut self.system
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WalletPlugin;

impl Plugin for WalletPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Wallet>();
    }
}

pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    world
        .get_resource::<Wallet>()
        .map(|wallet| wallet.system().save_state())
        .ok_or_else(|| "wallet is not initialized".to_string())
}

pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    let mut wallet = world
        .get_resource_mut::<Wallet>()
        .ok_or_else(|| "wallet is not initialized".to_string())?;
    wallet.system_mut().load_state(state);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn different_players_keep_separate_cash_and_accounts() {
        let mut wallet = Wallet::default();
        wallet.credit("game3d:player_1", 500.0).unwrap();
        let account = wallet
            .open_account("game3d:player_1", "Westbank", CardKind::Debit)
            .unwrap();

        assert_eq!(wallet.balance("game3d:player_1"), 500.0);
        assert_eq!(wallet.balance("game3d:player_2"), 0.0);
        assert_eq!(account.kind, CardKind::Debit);
        assert_eq!(account.debit_limit, 15_000.0);
        assert!(wallet.accounts("game3d:player_2").is_empty());
    }

    #[test]
    fn only_the_requested_account_type_is_opened_and_repeat_is_idempotent() {
        let mut wallet = Wallet::default();
        let first = wallet
            .open_account("game3d:player_1", "Westbank", CardKind::Credit)
            .unwrap();
        let repeated = wallet
            .open_account("game3d:player_1", "westbank", CardKind::Credit)
            .unwrap();

        assert_eq!(first, repeated);
        assert_eq!(wallet.accounts("game3d:player_1"), vec![first]);
    }
}
