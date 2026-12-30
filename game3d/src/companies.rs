//! Session-scoped companies with independent balances backed by the shared wallet.

use std::path::PathBuf;

use bevy::prelude::*;
use serde_json::Value;

use crate::game_time::GameDateTime;
use crate::wallet::{CardKind, Loan, PaySource, Wallet};

const DEFAULT_REGISTRATION_FEE: f64 = 500.0;
const MAX_MONEY: f64 = 1.0e15;
const MAX_NAME_LENGTH: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq)]
/// A session-scoped business owned by one player.
pub struct Company {
    pub id: String,
    pub name: String,
    pub owner: String,
}

impl Company {
    /// Stable wallet identity used to keep company funds separate from players.
    pub fn wallet_owner(&self) -> String {
        format!("company:{}", self.id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompanyTransaction {
    pub(crate) company_id: String,
    pub(crate) category: String,
    pub(crate) description: String,
    /// Positive amounts add company funds; negative amounts remove them.
    pub(crate) amount: f64,
    pub(crate) balance_after: f64,
    pub(crate) timestamp: Option<GameDateTime>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CompanyOverview {
    pub(crate) current_balance: f64,
    pub(crate) total_debt: f64,
    pub(crate) all_time_revenue: f64,
    pub(crate) all_time_expenses: f64,
    pub(crate) transaction_count: usize,
    pub(crate) balance_history: Vec<f64>,
    pub(crate) monthly_cashflow: Vec<CompanyMonthlyCashflow>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CompanyMonthlyCashflow {
    pub(crate) label: String,
    pub(crate) revenue: f64,
    pub(crate) expenses: f64,
}

#[derive(Resource)]
/// Company registry and money-management operations for Game3D.
pub struct CompanySystem {
    companies: Vec<Company>,
    history: Vec<CompanyTransaction>,
    next_id: u64,
    registration_fee: f64,
}

impl Default for CompanySystem {
    fn default() -> Self {
        Self {
            companies: Vec::new(),
            history: Vec::new(),
            next_id: 1,
            registration_fee: load_registration_fee(),
        }
    }
}

impl CompanySystem {
    /// The non-refundable fee charged when registering a company.
    pub fn registration_fee(&self) -> f64 {
        self.registration_fee
    }

    pub(crate) fn save_state(&self) -> Value {
        serde_json::json!({
            "next_id": self.next_id,
            "companies": self.companies.iter().map(|company| serde_json::json!({
                "id": company.id,
                "name": company.name,
                "owner": company.owner,
            })).collect::<Vec<_>>(),
            "history": self.history.iter().map(|transaction| serde_json::json!({
                "company_id": transaction.company_id,
                "category": transaction.category,
                "description": transaction.description,
                "amount": transaction.amount,
                "balance_after": transaction.balance_after,
                "timestamp": transaction.timestamp.map(GameDateTime::to_value),
            })).collect::<Vec<_>>(),
        })
    }

    pub(crate) fn load_state(&mut self, state: &Value) -> Result<(), String> {
        let rows = state
            .get("companies")
            .and_then(Value::as_array)
            .ok_or_else(|| "company state has no companies list".to_string())?;
        let mut companies = Vec::new();
        let mut ids = std::collections::HashSet::new();
        for row in rows {
            let Some(id) = row.get("id").and_then(Value::as_str) else {
                crate::logging::warning("companies", "save contains a company without an id");
                continue;
            };
            let Some(name) = row.get("name").and_then(Value::as_str) else {
                crate::logging::warning(
                    "companies",
                    &format!("save contains company '{id}' without a name"),
                );
                continue;
            };
            let Some(owner) = row.get("owner").and_then(Value::as_str) else {
                crate::logging::warning(
                    "companies",
                    &format!("save contains company '{id}' without an owner"),
                );
                continue;
            };
            let name = match validate_name(name) {
                Ok(name) if !id.trim().is_empty() && !owner.trim().is_empty() => name,
                _ => {
                    crate::logging::warning(
                        "companies",
                        &format!("save contains invalid company '{id}', skipping"),
                    );
                    continue;
                }
            };
            if !ids.insert(id.to_string()) {
                crate::logging::warning(
                    "companies",
                    &format!("save contains duplicate company id '{id}', skipping"),
                );
                continue;
            }
            companies.push(Company {
                id: id.to_string(),
                name: name.to_string(),
                owner: owner.to_string(),
            });
        }
        let mut history = Vec::new();
        if let Some(saved_history) = state.get("history") {
            if let Some(rows) = saved_history.as_array() {
                for row in rows {
                    let Some(company_id) = row.get("company_id").and_then(Value::as_str) else {
                        crate::logging::warning(
                            "companies",
                            "save contains a transaction without a company id",
                        );
                        continue;
                    };
                    let Some(category) = row.get("category").and_then(Value::as_str) else {
                        crate::logging::warning(
                            "companies",
                            "save contains a transaction without a category",
                        );
                        continue;
                    };
                    let Some(description) = row.get("description").and_then(Value::as_str) else {
                        crate::logging::warning(
                            "companies",
                            "save contains a transaction without a description",
                        );
                        continue;
                    };
                    let Some(amount) = row.get("amount").and_then(Value::as_f64) else {
                        crate::logging::warning(
                            "companies",
                            "save contains a transaction without a valid amount",
                        );
                        continue;
                    };
                    let Some(balance_after) = row.get("balance_after").and_then(Value::as_f64)
                    else {
                        crate::logging::warning(
                            "companies",
                            "save contains a transaction without a valid balance",
                        );
                        continue;
                    };
                    if !ids.contains(company_id)
                        || category.trim().is_empty()
                        || description.trim().is_empty()
                        || category.chars().any(char::is_control)
                        || description.chars().any(char::is_control)
                        || !amount.is_finite()
                        || !balance_after.is_finite()
                        || balance_after < 0.0
                    {
                        crate::logging::warning(
                            "companies",
                            &format!(
                                "save contains an invalid transaction for company '{company_id}', skipping"
                            ),
                        );
                        continue;
                    }
                    let timestamp = row
                        .get("timestamp")
                        .filter(|value| !value.is_null())
                        .and_then(GameDateTime::from_value);
                    if row
                        .get("timestamp")
                        .is_some_and(|value| !value.is_null() && timestamp.is_none())
                    {
                        crate::logging::warning(
                            "companies",
                            &format!(
                                "save contains an invalid timestamp for company '{company_id}' history, keeping it unknown"
                            ),
                        );
                    }
                    history.push(CompanyTransaction {
                        company_id: company_id.to_string(),
                        category: category.to_string(),
                        description: description.to_string(),
                        amount,
                        balance_after,
                        timestamp,
                    });
                }
            } else {
                crate::logging::warning(
                    "companies",
                    "save contains an invalid company transaction history; skipping it",
                );
            }
        }
        let minimum_next_id = companies
            .iter()
            .filter_map(|company| company.id.strip_prefix("company_")?.parse::<u64>().ok())
            .max()
            .unwrap_or_default()
            .saturating_add(1)
            .max(1);
        self.next_id = state
            .get("next_id")
            .and_then(Value::as_u64)
            .filter(|next_id| *next_id >= minimum_next_id)
            .unwrap_or(minimum_next_id);
        self.companies = companies;
        self.history = history;
        Ok(())
    }

    /// Companies owned by the supplied player id.
    pub fn companies_for(&self, owner: &str) -> Vec<Company> {
        self.companies
            .iter()
            .filter(|company| company.owner == owner)
            .cloned()
            .collect()
    }

    /// Look up a company by its stable id.
    pub fn company(&self, id: &str) -> Option<&Company> {
        self.companies.iter().find(|company| company.id == id)
    }

    /// Transactions for one company, newest first.
    pub(crate) fn history_for(&self, company_id: &str) -> Vec<&CompanyTransaction> {
        self.history
            .iter()
            .rev()
            .filter(|transaction| transaction.company_id == company_id)
            .collect()
    }

    /// Append a completed company-balance change to the persistent history.
    fn record_transaction(
        &mut self,
        company_id: &str,
        category: &str,
        description: &str,
        amount: f64,
        balance_after: f64,
        timestamp: Option<GameDateTime>,
    ) {
        self.history.push(CompanyTransaction {
            company_id: company_id.to_string(),
            category: category.to_string(),
            description: description.to_string(),
            amount,
            balance_after,
            timestamp,
        });
    }

    /// Read a company's separate wallet balance.
    pub fn balance(&self, wallet: &Wallet, company_id: &str) -> Option<f64> {
        self.company(company_id)
            .map(|company| wallet.balance(&company.wallet_owner()))
    }

    /// Summarise recorded operating results, cash history and current debts.
    pub(crate) fn overview_for(
        &self,
        wallet: &Wallet,
        company_id: &str,
        current_date: GameDateTime,
    ) -> Option<CompanyOverview> {
        let company = self.company(company_id)?;
        let company_wallet = company.wallet_owner();
        let current_balance = wallet.balance(&company_wallet);
        let cards = wallet.accounts(&company_wallet);
        let card_debt: f64 = cards
            .iter()
            .filter(|card| card.kind == CardKind::Credit)
            .map(|card| card.debt)
            .sum();
        let loan_debt: f64 = wallet
            .system()
            .owner_loans(&company_wallet)
            .iter()
            .filter(|loan| loan.is_open())
            .map(|loan| loan.balance)
            .sum();
        let fee_arrears: f64 = wallet
            .system()
            .fee_arrears(&company_wallet)
            .values()
            .copied()
            .sum();
        let mut overview = CompanyOverview {
            current_balance,
            total_debt: card_debt + loan_debt + fee_arrears,
            ..CompanyOverview::default()
        };
        let current_month = month_index(current_date);
        let first_month = current_month.saturating_sub(5);
        for month in first_month..=current_month {
            overview.monthly_cashflow.push(CompanyMonthlyCashflow {
                label: month_label(month),
                ..CompanyMonthlyCashflow::default()
            });
        }

        let history: Vec<_> = self
            .history
            .iter()
            .filter(|transaction| transaction.company_id == company_id)
            .collect();
        overview.transaction_count = history.len();
        for transaction in &history {
            match transaction.category.as_str() {
                "Revenue" if transaction.amount > 0.0 => {
                    overview.all_time_revenue += transaction.amount;
                }
                "Expense" if transaction.amount < 0.0 => {
                    overview.all_time_expenses += transaction.amount.abs();
                }
                _ => {}
            }
            if let Some(timestamp) = transaction.timestamp {
                let month = month_index(timestamp);
                if (first_month..=current_month).contains(&month) {
                    let index = (month - first_month) as usize;
                    match transaction.category.as_str() {
                        "Revenue" if transaction.amount > 0.0 => {
                            overview.monthly_cashflow[index].revenue += transaction.amount;
                        }
                        "Expense" if transaction.amount < 0.0 => {
                            overview.monthly_cashflow[index].expenses += transaction.amount.abs();
                        }
                        _ => {}
                    }
                }
            }
        }
        overview.balance_history = history
            .iter()
            .map(|transaction| transaction.balance_after)
            .collect();
        if overview.balance_history.len() > 60 {
            let remove_count = overview.balance_history.len() - 60;
            overview.balance_history.drain(..remove_count);
        }
        if overview
            .balance_history
            .last()
            .is_none_or(|balance| (balance - current_balance).abs() > 0.005)
        {
            if overview.balance_history.len() >= 60 {
                overview.balance_history.remove(0);
            }
            overview.balance_history.push(current_balance);
        }
        Some(overview)
    }

    /// Credit company cash and classify it as operating revenue for reports.
    pub fn record_revenue_at(
        &mut self,
        wallet: &mut Wallet,
        company_id: &str,
        amount: f64,
        description: &str,
        timestamp: GameDateTime,
    ) -> Result<f64, String> {
        validate_money(amount, false)?;
        let description = validate_transaction_description(description)?;
        let company = self
            .company(company_id)
            .ok_or_else(|| format!("company '{company_id}' not found"))?;
        let company_wallet = company.wallet_owner();
        ensure_company_balance_can_grow(wallet, &company_wallet, amount)?;
        let balance = wallet.credit(&company_wallet, amount)?;
        self.record_transaction(
            company_id,
            "Revenue",
            description,
            amount,
            balance,
            Some(timestamp),
        );
        Ok(balance)
    }

    /// Pay an operating expense from company cash and add it to reports.
    pub fn record_expense_at(
        &mut self,
        wallet: &mut Wallet,
        company_id: &str,
        amount: f64,
        description: &str,
        timestamp: GameDateTime,
    ) -> Result<f64, String> {
        validate_money(amount, false)?;
        let description = validate_transaction_description(description)?;
        let company = self
            .company(company_id)
            .ok_or_else(|| format!("company '{company_id}' not found"))?;
        let company_wallet = company.wallet_owner();
        if !wallet.debit(&company_wallet, amount)? {
            return Err(format!(
                "company balance ${:.2} cannot cover expense ${amount:.2}",
                wallet.balance(&company_wallet)
            ));
        }
        let balance = wallet.balance(&company_wallet);
        self.record_transaction(
            company_id,
            "Expense",
            description,
            -amount,
            balance,
            Some(timestamp),
        );
        Ok(balance)
    }

    /// Register a company by charging its fee and initial investment to one
    /// of the player's active bank accounts.
    pub fn create_company(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        account_id: &str,
        name: &str,
        initial_investment: f64,
    ) -> Result<Company, String> {
        self.create_company_with_timestamp(
            wallet,
            owner,
            account_id,
            name,
            initial_investment,
            None,
        )
    }

    /// Register a company and timestamp its opening investment.
    pub fn create_company_at(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        account_id: &str,
        name: &str,
        initial_investment: f64,
        timestamp: GameDateTime,
    ) -> Result<Company, String> {
        self.create_company_with_timestamp(
            wallet,
            owner,
            account_id,
            name,
            initial_investment,
            Some(timestamp),
        )
    }

    fn create_company_with_timestamp(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        account_id: &str,
        name: &str,
        initial_investment: f64,
        timestamp: Option<GameDateTime>,
    ) -> Result<Company, String> {
        let name = validate_name(name)?;
        if owner.trim().is_empty() {
            return Err("company owner must not be empty".to_string());
        }
        validate_money(initial_investment, true)?;
        let total_charge = self.registration_fee + initial_investment;
        validate_money(total_charge, true)?;
        if wallet.system().find_card(owner, account_id).is_none() {
            return Err(format!("bank account '{account_id}' not found"));
        }

        if self
            .companies
            .iter()
            .any(|company| company.owner == owner && company.name.eq_ignore_ascii_case(name))
        {
            return Err(format!("you already own a company named '{name}'"));
        }

        let next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| "company id space is exhausted".to_string())?;
        let id = format!("company_{:06}", self.next_id);
        let company = Company {
            id,
            name: name.to_string(),
            owner: owner.to_string(),
        };
        let company_wallet = company.wallet_owner();

        if total_charge > 0.0 {
            wallet.system_mut().pay_with_card(
                owner,
                account_id,
                total_charge,
                "company registration and initial investment",
            )?;
        }
        if initial_investment > 0.0 {
            wallet
                .system_mut()
                .add_cash(&company_wallet, initial_investment)?;
            self.record_transaction(
                &company.id,
                "Opening investment",
                "Initial company investment",
                initial_investment,
                wallet.balance(&company_wallet),
                timestamp,
            );
        }

        self.next_id = next_id;
        self.companies.push(company.clone());
        Ok(company)
    }

    /// Add personal capital to a company using one of the owner's bank accounts.
    pub fn invest(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        company_id: &str,
        account_id: &str,
        amount: f64,
    ) -> Result<f64, String> {
        self.invest_with_timestamp(wallet, owner, company_id, account_id, amount, None)
    }

    /// Add personal capital to a company and timestamp the investment.
    pub fn invest_at(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        company_id: &str,
        account_id: &str,
        amount: f64,
        timestamp: GameDateTime,
    ) -> Result<f64, String> {
        self.invest_with_timestamp(
            wallet,
            owner,
            company_id,
            account_id,
            amount,
            Some(timestamp),
        )
    }

    fn invest_with_timestamp(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        company_id: &str,
        account_id: &str,
        amount: f64,
        timestamp: Option<GameDateTime>,
    ) -> Result<f64, String> {
        validate_money(amount, false)?;
        let company = self.owned_company(owner, company_id)?;
        let company_wallet = company.wallet_owner();
        ensure_company_balance_can_grow(wallet, &company_wallet, amount)?;

        wallet
            .system_mut()
            .pay_with_card(owner, account_id, amount, "company investment")?;
        let balance = wallet.system_mut().add_cash(&company_wallet, amount)?;
        self.record_transaction(
            company_id,
            "Investment",
            "Owner investment",
            amount,
            balance,
            timestamp,
        );
        Ok(balance)
    }

    /// Withdraw available company cash into its sole owner's wallet cash.
    pub fn withdraw(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        company_id: &str,
        amount: f64,
    ) -> Result<f64, String> {
        self.withdraw_with_timestamp(wallet, owner, company_id, amount, None)
    }

    /// Withdraw company cash and timestamp the transaction.
    pub fn withdraw_at(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        company_id: &str,
        amount: f64,
        timestamp: GameDateTime,
    ) -> Result<f64, String> {
        self.withdraw_with_timestamp(wallet, owner, company_id, amount, Some(timestamp))
    }

    fn withdraw_with_timestamp(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        company_id: &str,
        amount: f64,
        timestamp: Option<GameDateTime>,
    ) -> Result<f64, String> {
        validate_money(amount, false)?;
        let company = self.owned_company(owner, company_id)?;
        let company_wallet = company.wallet_owner();
        let balance = wallet.balance(&company_wallet);
        if balance + 1e-9 < amount {
            return Err(format!(
                "company balance ${balance:.2} cannot cover withdrawal ${amount:.2}"
            ));
        }
        validate_money(wallet.balance(owner) + amount, true)?;

        if !wallet.system_mut().deduct_cash(&company_wallet, amount)? {
            return Err("company balance changed before withdrawal".to_string());
        }
        wallet.system_mut().add_cash(owner, amount)?;
        let new_balance = wallet.balance(&company_wallet);
        self.record_transaction(
            company_id,
            "Withdrawal",
            "Transferred to owner's wallet",
            -amount,
            new_balance,
            timestamp,
        );
        Ok(new_balance)
    }

    /// Borrow through the company's separate wallet and record the proceeds.
    pub(crate) fn take_loan_at(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        company_id: &str,
        bank_id: &str,
        principal: f64,
        timestamp: GameDateTime,
    ) -> Result<Loan, String> {
        let company = self.owned_company(owner, company_id)?.clone();
        let company_wallet = company.wallet_owner();
        let loan =
            wallet
                .system_mut()
                .take_loan(&company_wallet, bank_id, principal, None, None)?;
        self.record_transaction(
            company_id,
            "Company loan",
            &format!("Loan from {}", loan.bank_id),
            loan.principal,
            wallet.balance(&company_wallet),
            Some(timestamp),
        );
        Ok(loan)
    }

    /// Repay a company-owned loan from company cash and record the payment.
    pub(crate) fn repay_company_loan_at(
        &mut self,
        wallet: &mut Wallet,
        owner: &str,
        company_id: &str,
        loan_id: &str,
        amount: f64,
        timestamp: GameDateTime,
    ) -> Result<f64, String> {
        let company = self.owned_company(owner, company_id)?.clone();
        let company_wallet = company.wallet_owner();
        let loan = wallet
            .system()
            .loan_info(loan_id)
            .ok_or_else(|| format!("unknown loan '{loan_id}'"))?;
        if loan.owner != company_wallet {
            return Err("loan belongs to a different owner".to_string());
        }
        let paid =
            wallet
                .system_mut()
                .repay_loan(&company_wallet, loan_id, amount, PaySource::Wallet)?;
        self.record_transaction(
            company_id,
            "Loan repayment",
            &format!("Payment on loan from {}", loan.bank_id),
            -paid,
            wallet.balance(&company_wallet),
            Some(timestamp),
        );
        Ok(paid)
    }

    fn owned_company(&self, owner: &str, company_id: &str) -> Result<&Company, String> {
        let company = self
            .company(company_id)
            .ok_or_else(|| format!("company '{company_id}' not found"))?;
        if company.owner != owner {
            return Err("only the company owner can manage its funds".to_string());
        }
        Ok(company)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
/// Registers and initializes the Game3D company resource.
pub struct CompanyPlugin;

impl Plugin for CompanyPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CompanySystem>();
    }
}

pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    world
        .get_resource::<CompanySystem>()
        .map(CompanySystem::save_state)
        .ok_or_else(|| "company system is not initialized".to_string())
}

pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    world
        .get_resource_mut::<CompanySystem>()
        .ok_or_else(|| "company system is not initialized".to_string())?
        .load_state(state)
}

fn validate_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_LENGTH {
        return Err(format!(
            "company name must be between 1 and {MAX_NAME_LENGTH} characters"
        ));
    }
    if name.chars().any(char::is_control) {
        return Err("company name cannot contain control characters".to_string());
    }
    Ok(name)
}

fn validate_transaction_description(description: &str) -> Result<&str, String> {
    let description = description.trim();
    if description.is_empty() || description.chars().any(char::is_control) {
        return Err(
            "transaction description must be non-empty and contain no control characters"
                .to_string(),
        );
    }
    Ok(description)
}

fn month_index(timestamp: GameDateTime) -> u128 {
    u128::from(timestamp.year.saturating_sub(1)) * 12
        + u128::from(timestamp.month.saturating_sub(1))
}

fn month_label(index: u128) -> String {
    format!("Y{} M{}", index / 12 + 1, index % 12 + 1)
}

fn validate_money(amount: f64, allow_zero: bool) -> Result<(), String> {
    if !amount.is_finite() {
        return Err("amount must be a finite number".to_string());
    }
    if if allow_zero {
        amount < 0.0
    } else {
        amount <= 0.0
    } {
        return Err(if allow_zero {
            "amount cannot be negative".to_string()
        } else {
            "amount must be greater than zero".to_string()
        });
    }
    if amount > MAX_MONEY {
        return Err("amount exceeds the $1,000,000,000,000,000 cap".to_string());
    }
    Ok(())
}

fn ensure_company_balance_can_grow(
    wallet: &Wallet,
    company_wallet: &str,
    amount: f64,
) -> Result<(), String> {
    let new_balance = wallet.balance(company_wallet) + amount;
    validate_money(new_balance, true)
}

fn load_registration_fee() -> f64 {
    let path = company_settings_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => {
            crate::logging::warning(
                "companies",
                &format!(
                    "{}: {error}; using ${DEFAULT_REGISTRATION_FEE:.0}",
                    path.display()
                ),
            );
            return DEFAULT_REGISTRATION_FEE;
        }
    };
    let document = match roxmltree::Document::parse(&text) {
        Ok(document) if document.root_element().has_tag_name("company_system") => document,
        _ => {
            crate::logging::warning(
                "companies",
                &format!(
                    "{}: invalid XML; using ${DEFAULT_REGISTRATION_FEE:.0}",
                    path.display()
                ),
            );
            return DEFAULT_REGISTRATION_FEE;
        }
    };
    let Some(raw_fee) = document.root_element().attribute("registration_fee") else {
        crate::logging::warning(
            "companies",
            &format!(
                "{}: missing registration_fee; using ${DEFAULT_REGISTRATION_FEE:.0}",
                path.display()
            ),
        );
        return DEFAULT_REGISTRATION_FEE;
    };
    match raw_fee.parse::<f64>() {
        Ok(fee) if fee.is_finite() && (0.0..=MAX_MONEY).contains(&fee) => fee,
        _ => {
            crate::logging::warning(
                "companies",
                &format!(
                    "{}: invalid registration_fee={raw_fee}; using ${DEFAULT_REGISTRATION_FEE:.0}",
                    path.display()
                ),
            );
            DEFAULT_REGISTRATION_FEE
        }
    }
}

fn company_settings_path() -> PathBuf {
    crate::maps::find_maps_dir()
        .parent()
        .unwrap_or_else(|| std::path::Path::new("data"))
        .join("company_system.xml")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallet::{CardKind, Wallet};

    fn funded_wallet(owner: &str, cash: f64) -> (Wallet, String) {
        let mut wallet = Wallet::default();
        wallet.credit(owner, cash).unwrap();
        let account = wallet
            .open_account(owner, "Westbank", CardKind::Debit)
            .unwrap();
        wallet
            .system_mut()
            .fund_card(owner, &account.card_id, cash)
            .unwrap();
        (wallet, account.card_id)
    }

    #[test]
    fn registration_fee_comes_from_the_company_xml() {
        assert_eq!(CompanySystem::default().registration_fee(), 500.0);
    }

    #[test]
    fn registration_charges_the_fee_and_keeps_initial_investment_separate() {
        let owner = "game3d:player_1";
        let (mut wallet, account_id) = funded_wallet(owner, 2_000.0);
        let mut companies = CompanySystem::default();

        let company = companies
            .create_company(&mut wallet, owner, &account_id, "  Acme Hauling  ", 800.0)
            .unwrap();

        assert_eq!(company.name, "Acme Hauling");
        assert_eq!(
            wallet
                .system()
                .find_card(owner, &account_id)
                .unwrap()
                .balance,
            700.0
        );
        assert_eq!(companies.balance(&wallet, &company.id), Some(800.0));
        assert!(companies.companies_for("game3d:player_2").is_empty());
    }

    #[test]
    fn failed_registration_does_not_charge_or_create_a_company() {
        let owner = "game3d:player_1";
        let (mut wallet, account_id) = funded_wallet(owner, 600.0);
        let mut companies = CompanySystem::default();

        assert!(
            companies
                .create_company(&mut wallet, owner, &account_id, "Short Funds", 200.0)
                .is_err()
        );
        assert_eq!(
            wallet
                .system()
                .find_card(owner, &account_id)
                .unwrap()
                .balance,
            600.0
        );
        assert!(companies.companies_for(owner).is_empty());
    }

    #[test]
    fn company_records_round_trip_and_keep_the_next_id_unique() {
        let mut original = CompanySystem::default();
        original.companies.push(Company {
            id: "company_000007".to_string(),
            name: "Acme Hauling".to_string(),
            owner: "game3d:player_1".to_string(),
        });
        original.next_id = 8;
        let saved = original.save_state();
        let mut restored = CompanySystem::default();

        restored.load_state(&saved).unwrap();

        assert_eq!(restored.companies, original.companies);
        assert_eq!(restored.next_id, 8);
    }

    #[test]
    fn overview_separates_operating_results_from_funding_and_tracks_debt() {
        let owner = "game3d:player_1";
        let (mut wallet, account_id) = funded_wallet(owner, 10_000.0);
        let mut companies = CompanySystem::default();
        let at = |month| GameDateTime {
            year: 1,
            month,
            day: 1,
            hour: 10,
            minute: 0,
            second: 0,
        };
        let company = companies
            .create_company_at(&mut wallet, owner, &account_id, "Acme", 200.0, at(1))
            .unwrap();
        companies
            .record_revenue_at(&mut wallet, &company.id, 900.0, "Contract", at(2))
            .unwrap();
        companies
            .record_expense_at(&mut wallet, &company.id, 300.0, "Fuel", at(3))
            .unwrap();
        let company_wallet = company.wallet_owner();
        wallet
            .open_account(&company_wallet, "Westbank", CardKind::Debit)
            .unwrap();
        let loan = companies
            .take_loan_at(&mut wallet, owner, &company.id, "Westbank", 5_000.0, at(3))
            .unwrap();

        let overview = companies.overview_for(&wallet, &company.id, at(3)).unwrap();

        assert_eq!(overview.current_balance, wallet.balance(&company_wallet));
        assert_eq!(overview.total_debt, loan.balance);
        assert_eq!(overview.all_time_revenue, 900.0);
        assert_eq!(overview.all_time_expenses, 300.0);
        assert_eq!(overview.transaction_count, 4);
        assert_eq!(overview.monthly_cashflow.len(), 3);
        assert_eq!(overview.monthly_cashflow[1].revenue, 900.0);
        assert_eq!(overview.monthly_cashflow[2].expenses, 300.0);
        assert_eq!(
            overview.balance_history.last(),
            Some(&overview.current_balance)
        );
    }

    #[test]
    fn overview_limits_balance_history_and_keeps_current_cash_visible() {
        let owner = "game3d:player_1";
        let (mut wallet, account_id) = funded_wallet(owner, 10_000.0);
        let mut companies = CompanySystem::default();
        let timestamp = GameDateTime {
            year: 1,
            month: 1,
            day: 1,
            hour: 10,
            minute: 0,
            second: 0,
        };
        let company = companies
            .create_company_at(&mut wallet, owner, &account_id, "Acme", 0.0, timestamp)
            .unwrap();
        for index in 0..65 {
            companies
                .record_revenue_at(
                    &mut wallet,
                    &company.id,
                    1.0,
                    &format!("Sale {index}"),
                    timestamp,
                )
                .unwrap();
        }
        wallet
            .credit(&company.wallet_owner(), 1.0)
            .expect("company wallet accepts the cash change");

        let overview = companies
            .overview_for(&wallet, &company.id, timestamp)
            .unwrap();

        assert_eq!(overview.balance_history.len(), 60);
        assert_eq!(overview.balance_history.first(), Some(&7.0));
        assert_eq!(overview.balance_history.last(), Some(&66.0));
    }

    #[test]
    fn company_transaction_history_tracks_balance_changes_and_round_trips() {
        let owner = "game3d:player_1";
        let (mut wallet, account_id) = funded_wallet(owner, 3_000.0);
        let mut companies = CompanySystem::default();
        let timestamp = GameDateTime {
            year: 2,
            month: 3,
            day: 4,
            hour: 5,
            minute: 6,
            second: 7,
        };
        let company = companies
            .create_company_at(&mut wallet, owner, &account_id, "Acme", 500.0, timestamp)
            .unwrap();
        companies
            .invest_at(
                &mut wallet,
                owner,
                &company.id,
                &account_id,
                300.0,
                timestamp,
            )
            .unwrap();
        companies
            .withdraw_at(&mut wallet, owner, &company.id, 200.0, timestamp)
            .unwrap();

        let history = companies.history_for(&company.id);
        assert_eq!(history.len(), 3);
        assert_eq!(history[0].category, "Withdrawal");
        assert_eq!(history[0].amount, -200.0);
        assert_eq!(history[0].balance_after, 600.0);
        assert_eq!(history[1].category, "Investment");
        assert_eq!(history[1].amount, 300.0);
        assert_eq!(history[2].category, "Opening investment");
        assert!(
            history
                .iter()
                .all(|transaction| transaction.timestamp == Some(timestamp))
        );

        let saved_history: Vec<CompanyTransaction> = history.into_iter().cloned().collect();
        let saved = companies.save_state();
        let mut restored = CompanySystem::default();
        restored.load_state(&saved).unwrap();
        assert_eq!(
            restored
                .history_for(&company.id)
                .into_iter()
                .cloned()
                .collect::<Vec<_>>(),
            saved_history
        );
    }

    #[test]
    fn company_loans_use_company_cash_and_persist_separately_from_owner_loans() {
        let owner = "game3d:player_1";
        let timestamp = GameDateTime::default();
        let (mut wallet, account_id) = funded_wallet(owner, 10_000.0);
        let mut companies = CompanySystem::default();
        let company = companies
            .create_company_at(&mut wallet, owner, &account_id, "Acme", 5_000.0, timestamp)
            .unwrap();
        let company_wallet = company.wallet_owner();
        let owner_account_balance = wallet
            .system()
            .find_card(owner, &account_id)
            .unwrap()
            .balance;

        assert!(
            companies
                .take_loan_at(
                    &mut wallet,
                    owner,
                    &company.id,
                    "Westbank",
                    5_000.0,
                    timestamp,
                )
                .is_err()
        );
        wallet
            .open_account(&company_wallet, "Westbank", CardKind::Debit)
            .unwrap();
        let company_cash_before_loan = wallet.balance(&company_wallet);

        let loan = companies
            .take_loan_at(
                &mut wallet,
                owner,
                &company.id,
                "Westbank",
                5_000.0,
                timestamp,
            )
            .unwrap();
        assert_eq!(
            wallet.balance(&company_wallet),
            company_cash_before_loan + 5_000.0
        );
        assert!(wallet.system().owner_loans(owner).is_empty());
        assert_eq!(wallet.system().owner_loans(&company_wallet).len(), 1);
        assert!(
            companies
                .repay_company_loan_at(
                    &mut wallet,
                    "game3d:player_2",
                    &company.id,
                    &loan.loan_id,
                    500.0,
                    timestamp,
                )
                .is_err()
        );
        assert_eq!(
            wallet.balance(&company_wallet),
            company_cash_before_loan + 5_000.0
        );

        assert_eq!(
            companies
                .repay_company_loan_at(
                    &mut wallet,
                    owner,
                    &company.id,
                    &loan.loan_id,
                    500.0,
                    timestamp,
                )
                .unwrap(),
            500.0
        );
        assert_eq!(
            wallet.balance(&company_wallet),
            company_cash_before_loan + 4_500.0
        );
        assert_eq!(
            wallet
                .system()
                .find_card(owner, &account_id)
                .unwrap()
                .balance,
            owner_account_balance
        );
        assert_eq!(
            wallet.system().loan_info(&loan.loan_id).unwrap().balance,
            4_500.0
        );

        let history = companies.history_for(&company.id);
        assert_eq!(history[0].category, "Loan repayment");
        assert_eq!(history[0].amount, -500.0);
        assert_eq!(history[1].category, "Company loan");
        assert_eq!(history[1].amount, 5_000.0);
        let saved_companies = companies.save_state();
        let mut restored_companies = CompanySystem::default();
        restored_companies.load_state(&saved_companies).unwrap();
        let restored_history = restored_companies.history_for(&company.id);
        assert_eq!(restored_history[0].category, "Loan repayment");
        assert_eq!(restored_history[1].category, "Company loan");

        let saved_wallet = wallet.system().save_state();
        let mut restored_wallet = Wallet::default();
        restored_wallet.system_mut().load_state(&saved_wallet);
        let restored_loans = restored_wallet.system().owner_loans(&company_wallet);
        assert_eq!(restored_loans.len(), 1);
        assert_eq!(restored_loans[0].balance, 4_500.0);
    }

    #[test]
    fn older_company_saves_without_history_still_load() {
        let state = serde_json::json!({
            "next_id": 2,
            "companies": [{
                "id": "company_000001",
                "name": "Acme",
                "owner": "game3d:player_1",
            }],
        });
        let mut companies = CompanySystem::default();

        companies.load_state(&state).unwrap();

        assert!(companies.history_for("company_000001").is_empty());
    }

    #[test]
    fn older_company_history_without_timestamps_loads_as_unknown() {
        let state = serde_json::json!({
            "companies": [{
                "id": "company_000001",
                "name": "Acme",
                "owner": "game3d:player_1",
            }],
            "history": [{
                "company_id": "company_000001",
                "category": "Investment",
                "description": "Owner investment",
                "amount": 100.0,
                "balance_after": 100.0,
            }],
        });
        let mut companies = CompanySystem::default();

        companies.load_state(&state).unwrap();

        assert_eq!(companies.history_for("company_000001")[0].timestamp, None);
    }

    #[test]
    fn owner_can_invest_and_withdraw_but_other_players_cannot_manage_funds() {
        let owner = "game3d:player_1";
        let (mut wallet, account_id) = funded_wallet(owner, 3_000.0);
        let mut companies = CompanySystem::default();
        let company = companies
            .create_company(&mut wallet, owner, &account_id, "Acme", 500.0)
            .unwrap();

        assert!(
            companies
                .invest(
                    &mut wallet,
                    "game3d:player_2",
                    &company.id,
                    &account_id,
                    100.0
                )
                .is_err()
        );
        assert!(
            companies
                .withdraw(&mut wallet, "game3d:player_2", &company.id, 100.0)
                .is_err()
        );
        assert_eq!(
            companies
                .invest(&mut wallet, owner, &company.id, &account_id, 300.0)
                .unwrap(),
            800.0
        );
        assert_eq!(
            companies
                .withdraw(&mut wallet, owner, &company.id, 200.0)
                .unwrap(),
            600.0
        );
        assert_eq!(wallet.balance(owner), 200.0);
    }
}
