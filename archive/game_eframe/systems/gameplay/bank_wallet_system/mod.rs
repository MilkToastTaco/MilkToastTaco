//! MTT bank + wallet system module root
//! (`game/systems/gameplay/bank_wallet_system/`).
//!
//! The single owner of player finances: wallet cash, multi-bank debit +
//! credit cards, term loans with scheduled interest, and monthly membership
//! fees — driven by game time through the event bus.
//!
//! ```rust,no_run
//! use mtt_game::gameplay::bank_wallet_system::bank_wallet_system::BankWalletSystem;
//! let mut bank = BankWalletSystem::new();
//! let owner = BankWalletSystem::local_owner(1, 1);
//! bank.add_cash(&owner, 2000.0).unwrap();
//! bank.join_bank(&owner, "Westbank").unwrap();
//! ```
//!
//! ## Wiring (game loop)
//!
//! ```ignore
//! // Subscribe once at startup (needs `use std::sync::{Arc, Mutex}`):
//! let bank = Arc::new(Mutex::new(BankWalletSystem::new()));
//! for topic in ["game.time_tick", "game.time_skipped"] {
//!     let b = Arc::clone(&bank);
//!     bus.subscribe(topic, move |e| {
//!         b.lock().unwrap().handle_bus_event(&e.topic, &e.payload);
//!     }, 0, false).unwrap();
//! }
//! // Save integration (store under BankWalletSystem::BANK_SAVE_KEY):
//! let b = Arc::clone(&bank);
//! registry.register_fns("bank",
//!     move || Ok(b.lock().unwrap().save_state()),
//!     move |v| { b.lock().unwrap().load_state(v); Ok(()) },
//!     vec![]).unwrap();
//! ```
//!
//! Per `systems_rules.md`: no sub-folders below this directory; every file
//! is prefixed with `bank_wallet_`.
//!
//! Currently houses:
//! - [`bank_wallet_defs`] — `data/banks.xml` catalog (banks, loan terms, APRs)
//! - [`bank_wallet_cards`] — debit / credit card data + display helpers
//! - [`bank_wallet_loans`] — term-loan data + pure interest math
//! - [`bank_wallet_system`] — [`bank_wallet_system::BankWalletSystem`] (API,
//!   bus time hook, save/load, statements)
//! - [`bank_wallet_validate`] — strict authoring-time checks for `banks.xml`

pub mod bank_wallet_cards;
pub mod bank_wallet_defs;
pub mod bank_wallet_loans;
pub mod bank_wallet_system;
pub mod bank_wallet_validate;

// Convenient re-exports for the most common types.
pub use bank_wallet_defs::{BankDef, BankDefs, InterestSchedule};
pub use bank_wallet_loans::{Loan, LoanStatus};
pub use bank_wallet_system::{BankWalletSystem, PaySource, BANK_SAVE_KEY};
