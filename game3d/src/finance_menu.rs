//! Player and company finance screens, plus the 3D game's loan calendar.

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

use crate::companies::CompanySystem;
use crate::time_of_day::TimeOfDay;
use crate::wallet::{Account, BankDef, CardKind, PaySource, Wallet};

const PLAYER_OWNER: &str = "game3d:player_1";
const DAYS_PER_MONTH: u64 = 30;
const MONTHS_PER_YEAR: u64 = 12;

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum FinancePage {
    #[default]
    Personal,
    Companies,
}

#[derive(Resource)]
pub(crate) struct FinanceMenu {
    pub(crate) open: bool,
    page: FinancePage,
    selected_bank: String,
    account_kind: CardKind,
    transfer_source: String,
    transfer_destination: String,
    transfer_amount: f64,
    loan_bank: String,
    loan_principal: f64,
    loan_repayment: f64,
    repay_from_debit: bool,
    repayment_account: String,
    selected_credit_account: String,
    credit_payment: f64,
    company_name: String,
    company_starting_investment: f64,
    company_account: String,
    selected_company: String,
    company_investment: f64,
    company_withdrawal: f64,
    status: Option<MenuStatus>,
}

impl Default for FinanceMenu {
    fn default() -> Self {
        Self {
            open: false,
            page: FinancePage::default(),
            selected_bank: String::new(),
            account_kind: CardKind::Debit,
            transfer_source: String::new(),
            transfer_destination: String::new(),
            transfer_amount: 100.0,
            loan_bank: String::new(),
            loan_principal: 1_000.0,
            loan_repayment: 100.0,
            repay_from_debit: false,
            repayment_account: String::new(),
            selected_credit_account: String::new(),
            credit_payment: 100.0,
            company_name: String::new(),
            company_starting_investment: 0.0,
            company_account: String::new(),
            selected_company: String::new(),
            company_investment: 100.0,
            company_withdrawal: 100.0,
            status: None,
        }
    }
}

struct MenuStatus {
    message: String,
    is_error: bool,
}

#[derive(Resource, Default)]
struct FinanceCalendar {
    elapsed_game_days: f64,
    total_days: u64,
    wallet_watermark: Option<u64>,
}

impl FinanceCalendar {
    fn advance(&mut self, game_days: f64) {
        if game_days.is_finite() && game_days > 0.0 {
            self.elapsed_game_days = (self.elapsed_game_days + game_days).min(i64::MAX as f64);
            self.total_days = self.elapsed_game_days.floor() as u64;
        }
    }

    fn date(&self) -> (u64, u64, u64) {
        let month_index = self.total_days / DAYS_PER_MONTH;
        (
            month_index / MONTHS_PER_YEAR + 1,
            month_index % MONTHS_PER_YEAR + 1,
            self.total_days % DAYS_PER_MONTH + 1,
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FinancePlugin;

impl Plugin for FinancePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FinanceMenu>()
            .init_resource::<FinanceCalendar>()
            .add_systems(Update, advance_finance_calendar)
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_finance_menu, finance_menu).chain(),
            );
    }
}

fn advance_finance_calendar(
    time: Res<Time>,
    clock: Res<TimeOfDay>,
    mut calendar: ResMut<FinanceCalendar>,
    mut wallet: ResMut<Wallet>,
) {
    if clock.running {
        calendar.advance(game_days_for_tick(
            time.delta_secs(),
            clock.day_length_seconds,
        ));
    }

    if calendar.wallet_watermark == Some(calendar.total_days) {
        return;
    }
    let (year, month, _) = calendar.date();
    let payload = serde_json::json!({
        "total_days": calendar.total_days,
        "year": year,
        "month": month,
    });
    wallet
        .system_mut()
        .handle_bus_event("game.time_tick", &payload);
    calendar.wallet_watermark = Some(calendar.total_days);
}

fn game_days_for_tick(delta_seconds: f32, day_length_seconds: f32) -> f64 {
    if !delta_seconds.is_finite()
        || delta_seconds <= 0.0
        || !day_length_seconds.is_finite()
        || day_length_seconds <= 0.0
    {
        return 0.0;
    }
    f64::from(delta_seconds) / f64::from(day_length_seconds)
}

fn toggle_finance_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut menu: ResMut<FinanceMenu>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if finance_toggle_requested(&keys, typing) {
        menu.open = !menu.open;
    }
}

fn finance_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool) -> bool {
    !typing && keys.just_pressed(KeyCode::KeyB)
}

fn finance_menu(
    mut contexts: EguiContexts,
    mut menu: ResMut<FinanceMenu>,
    mut wallet: ResMut<Wallet>,
    mut companies: ResMut<CompanySystem>,
    calendar: Res<FinanceCalendar>,
) {
    if !menu.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let mut open = menu.open;
    egui::Window::new("Finances (B)")
        .id("mtt_game3d_finances".into())
        .default_pos([36.0, 76.0])
        .default_width(650.0)
        .open(&mut open)
        .show(ctx, |ui| {
            let (year, month, day) = calendar.date();
            ui.label(format!(
                "Player 1  |  Wallet cash: ${:.2}  |  Game date: {year}/{month:02}/{day:02}",
                wallet.balance(PLAYER_OWNER)
            ));
            ui.horizontal(|ui| {
                ui.selectable_value(&mut menu.page, FinancePage::Personal, "Personal");
                ui.selectable_value(&mut menu.page, FinancePage::Companies, "Companies");
            });
            ui.separator();

            let banks: Vec<BankDef> = wallet.banks().iter().cloned().collect();
            match menu.page {
                FinancePage::Personal => {
                    personal_finances_ui(ui, &mut menu, &mut wallet, &banks);
                }
                FinancePage::Companies => {
                    company_finances_ui(ui, &mut menu, &mut wallet, &mut companies);
                }
            }
            if let Some(status) = &menu.status {
                ui.separator();
                ui.colored_label(
                    if status.is_error {
                        egui::Color32::LIGHT_RED
                    } else {
                        egui::Color32::LIGHT_GREEN
                    },
                    &status.message,
                );
            }
        });
    menu.open = open;
}

fn personal_finances_ui(
    ui: &mut egui::Ui,
    menu: &mut FinanceMenu,
    wallet: &mut Wallet,
    banks: &[BankDef],
) {
    let accounts = wallet.accounts(PLAYER_OWNER);
    let loans = wallet.system().owner_loans(PLAYER_OWNER);
    ui.collapsing("Bank accounts", |ui| {
        if accounts.is_empty() {
            ui.weak("You do not have any bank accounts yet.");
        } else {
            egui::Grid::new("mtt_finance_accounts")
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("Bank");
                    ui.strong("Type");
                    ui.strong("Balance / debt");
                    ui.strong("Limit");
                    ui.end_row();
                    for account in &accounts {
                        ui.label(&account.bank_id);
                        ui.label(account.kind.to_string());
                        match account.kind {
                            CardKind::Debit => {
                                ui.label(format!("${:.2}", account.balance));
                                ui.label(format!("${:.2} / transaction", account.debit_limit));
                            }
                            CardKind::Credit => {
                                ui.label(format!("${:.2} owed", account.debt));
                                ui.label(format!("${:.2} credit", account.credit_limit));
                            }
                        }
                        ui.end_row();
                    }
                });
        }

        ui.separator();
        ui.label("Open a bank account");
        if let Some(bank) = bank_selector(ui, "New account bank", &mut menu.selected_bank, banks) {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut menu.account_kind, CardKind::Debit, "Debit");
                ui.selectable_value(&mut menu.account_kind, CardKind::Credit, "Credit");
                if ui.button("Open account").clicked() {
                    match wallet.open_account(PLAYER_OWNER, &bank.id, menu.account_kind) {
                        Ok(account) => set_success(
                            menu,
                            format!("{} {} account is ready.", account.bank_id, account.kind),
                        ),
                        Err(error) => set_error(menu, error),
                    }
                }
            });
        } else {
            ui.weak("No banks are available.");
        }

        if accounts.len() >= 2 {
            ui.separator();
            ui.label("Transfer between bank accounts");
            account_selector(
                ui,
                "Transfer from",
                &mut menu.transfer_source,
                &accounts,
                AccountFilter::Any,
            );
            account_selector(
                ui,
                "Transfer to",
                &mut menu.transfer_destination,
                &accounts,
                AccountFilter::Any,
            );
            ui.add(
                egui::DragValue::new(&mut menu.transfer_amount)
                    .speed(10.0)
                    .prefix("$"),
            );
            if ui.button("Transfer").clicked() {
                match wallet.system_mut().transfer_between_cards(
                    PLAYER_OWNER,
                    &menu.transfer_source,
                    &menu.transfer_destination,
                    menu.transfer_amount,
                ) {
                    Ok(_) => set_success(menu, "Transfer complete.".to_string()),
                    Err(error) => set_error(menu, error),
                }
            }
        }
    });

    ui.collapsing("Credit card payments", |ui| {
        let credit_accounts: Vec<Account> = accounts
            .iter()
            .filter(|account| account.kind == CardKind::Credit && account.debt > 0.0)
            .cloned()
            .collect();
        if credit_accounts.is_empty() {
            ui.weak("You have no credit card debt.");
            return;
        }
        account_selector(
            ui,
            "Credit account",
            &mut menu.selected_credit_account,
            &credit_accounts,
            AccountFilter::Any,
        );
        ui.add(
            egui::DragValue::new(&mut menu.credit_payment)
                .speed(10.0)
                .prefix("$"),
        );
        if ui.button("Pay from wallet cash").clicked() {
            match wallet.system_mut().pay_credit(
                PLAYER_OWNER,
                &menu.selected_credit_account,
                menu.credit_payment,
                PaySource::Wallet,
            ) {
                Ok(amount) => set_success(
                    menu,
                    format!("Paid ${amount:.2} toward the credit account."),
                ),
                Err(error) => set_error(menu, error),
            }
        }
    });

    ui.collapsing("Personal loans", |ui| {
        if let Some(bank) = bank_selector(ui, "Loan bank", &mut menu.loan_bank, banks) {
            ui.label(format!(
                "{}: {:.2}% APR, up to ${:.0}, default term {} months.",
                bank.display, bank.loan_apr, bank.loan_limit, bank.loan_term_months
            ));
            ui.add(
                egui::DragValue::new(&mut menu.loan_principal)
                    .speed(100.0)
                    .prefix("Borrow $"),
            );
            if ui.button("Take loan").clicked() {
                match wallet.system_mut().take_loan(
                    PLAYER_OWNER,
                    &bank.id,
                    menu.loan_principal,
                    None,
                    None,
                ) {
                    Ok(loan) => {
                        set_success(menu, format!("Loan of ${:.2} received.", loan.principal))
                    }
                    Err(error) => set_error(menu, error),
                }
            }
        }
        if loans.iter().all(|loan| !loan.is_open()) {
            ui.weak("You have no open loans.");
        }
        let debit_accounts: Vec<Account> = accounts
            .iter()
            .filter(|account| account.kind == CardKind::Debit)
            .cloned()
            .collect();
        for loan in loans.iter().filter(|loan| loan.is_open()) {
            ui.separator();
            ui.label(format!(
                "{} - {}: ${:.2} owed, {:.2}% APR, minimum payment ${:.2} ({})",
                loan.bank_id,
                loan.status.label(),
                loan.balance,
                loan.annual_apr,
                loan.min_payment_due(),
                loan.schedule
            ));
            ui.add(
                egui::DragValue::new(&mut menu.loan_repayment)
                    .speed(10.0)
                    .prefix("Repay $"),
            );
            ui.checkbox(&mut menu.repay_from_debit, "Pay from a debit account");
            if menu.repay_from_debit {
                account_selector(
                    ui,
                    "Repayment account",
                    &mut menu.repayment_account,
                    &debit_accounts,
                    AccountFilter::Debit,
                );
            }
            if ui.button("Make payment").clicked() {
                let source = if menu.repay_from_debit {
                    PaySource::DebitCard(menu.repayment_account.clone())
                } else {
                    PaySource::Wallet
                };
                match wallet.system_mut().repay_loan(
                    PLAYER_OWNER,
                    &loan.loan_id,
                    menu.loan_repayment,
                    source,
                ) {
                    Ok(amount) => set_success(menu, format!("Loan payment of ${amount:.2} made.")),
                    Err(error) => set_error(menu, error),
                }
            }
        }
    });

    let mut arrears: Vec<(String, f64)> = wallet
        .system()
        .fee_arrears(PLAYER_OWNER)
        .into_iter()
        .collect();
    arrears.sort_by(|left, right| left.0.cmp(&right.0));
    if !arrears.is_empty() {
        ui.collapsing("Unpaid bank fees", |ui| {
            for (bank, amount) in &arrears {
                ui.horizontal(|ui| {
                    ui.label(format!("{bank}: ${amount:.2}"));
                    if ui.button("Pay from wallet cash").clicked() {
                        match wallet
                            .system_mut()
                            .pay_fee_arrears(PLAYER_OWNER, bank, *amount)
                        {
                            Ok(_) => set_success(menu, format!("Paid fees owed to {bank}.")),
                            Err(error) => set_error(menu, error),
                        }
                    }
                });
            }
        });
    }
}

fn company_finances_ui(
    ui: &mut egui::Ui,
    menu: &mut FinanceMenu,
    wallet: &mut Wallet,
    companies: &mut CompanySystem,
) {
    let owned = companies.companies_for(PLAYER_OWNER);
    ui.collapsing("Start a company", |ui| {
        ui.label(format!(
            "Non-refundable registration fee: ${:.2}",
            companies.registration_fee()
        ));
        ui.label("Company name");
        ui.text_edit_singleline(&mut menu.company_name);
        ui.add(
            egui::DragValue::new(&mut menu.company_starting_investment)
                .speed(100.0)
                .prefix("Starting investment $"),
        );
        let accounts = wallet.accounts(PLAYER_OWNER);
        if accounts.is_empty() {
            ui.weak("Open a bank account before registering a company.");
        }
        account_selector(
            ui,
            "Startup account",
            &mut menu.company_account,
            &accounts,
            AccountFilter::Any,
        );
        if ui.button("Register company").clicked() {
            match companies.create_company(
                wallet,
                PLAYER_OWNER,
                &menu.company_account,
                &menu.company_name,
                menu.company_starting_investment,
            ) {
                Ok(company) => {
                    menu.selected_company = company.id;
                    menu.company_name.clear();
                    set_success(menu, "Company registered.".to_string());
                }
                Err(error) => set_error(menu, error),
            }
        }
    });

    if owned.is_empty() {
        ui.weak("You do not own any companies yet.");
        return;
    }
    if !owned
        .iter()
        .any(|company| company.id == menu.selected_company)
    {
        menu.selected_company = owned[0].id.clone();
    }
    egui::ComboBox::from_id_salt("mtt_finance_company")
        .selected_text(
            owned
                .iter()
                .find(|company| company.id == menu.selected_company)
                .map_or("Select a company", |company| company.name.as_str()),
        )
        .show_ui(ui, |ui| {
            for company in &owned {
                ui.selectable_value(
                    &mut menu.selected_company,
                    company.id.clone(),
                    &company.name,
                );
            }
        });

    let Some(company) = companies.company(&menu.selected_company) else {
        ui.weak("Select one of your companies to manage its funds.");
        return;
    };
    let Some(balance) = companies.balance(wallet, &company.id) else {
        ui.colored_label(egui::Color32::LIGHT_RED, "Company funds are unavailable.");
        return;
    };
    ui.heading(&company.name);
    ui.label(format!("Company balance: ${balance:.2}"));

    ui.separator();
    ui.label("Invest from a personal bank account");
    let accounts = wallet.accounts(PLAYER_OWNER);
    account_selector(
        ui,
        "Investment account",
        &mut menu.company_account,
        &accounts,
        AccountFilter::Any,
    );
    ui.add(
        egui::DragValue::new(&mut menu.company_investment)
            .speed(100.0)
            .prefix("$"),
    );
    if ui.button("Invest in company").clicked() {
        match companies.invest(
            wallet,
            PLAYER_OWNER,
            &company.id,
            &menu.company_account,
            menu.company_investment,
        ) {
            Ok(balance) => set_success(menu, format!("Company balance is now ${balance:.2}.")),
            Err(error) => set_error(menu, error),
        }
    }

    ui.separator();
    ui.label("Withdraw available cash to your wallet");
    ui.add(
        egui::DragValue::new(&mut menu.company_withdrawal)
            .speed(100.0)
            .prefix("$"),
    );
    if ui.button("Withdraw").clicked() {
        match companies.withdraw(wallet, PLAYER_OWNER, &company.id, menu.company_withdrawal) {
            Ok(balance) => set_success(menu, format!("Company balance is now ${balance:.2}.")),
            Err(error) => set_error(menu, error),
        }
    }
}

#[derive(Clone, Copy)]
enum AccountFilter {
    Any,
    Debit,
}

fn account_selector(
    ui: &mut egui::Ui,
    label: &str,
    selected: &mut String,
    accounts: &[Account],
    filter: AccountFilter,
) {
    let matches = |account: &&Account| match filter {
        AccountFilter::Any => true,
        AccountFilter::Debit => account.kind == CardKind::Debit,
    };
    let options: Vec<&Account> = accounts.iter().filter(matches).collect();
    if !options.iter().any(|account| account.card_id == *selected) {
        *selected = options
            .first()
            .map_or_else(String::new, |account| account.card_id.clone());
    }
    let selected_text = options
        .iter()
        .find(|account| account.card_id == *selected)
        .map_or("No matching account".to_string(), |account| {
            account_label(account)
        });
    egui::ComboBox::from_id_salt(label)
        .selected_text(selected_text)
        .show_ui(ui, |ui| {
            for account in options {
                ui.selectable_value(selected, account.card_id.clone(), account_label(account));
            }
        });
}

fn account_label(account: &Account) -> String {
    format!("{} {} {}", account.bank_id, account.kind, account.number)
}

fn bank_selector<'a>(
    ui: &mut egui::Ui,
    label: &str,
    selected: &mut String,
    banks: &'a [BankDef],
) -> Option<&'a BankDef> {
    if !banks.iter().any(|bank| bank.id == *selected) {
        *selected = banks.first()?.id.clone();
    }
    let selected_bank = banks.iter().find(|bank| bank.id == *selected)?;
    egui::ComboBox::from_id_salt(label)
        .selected_text(&selected_bank.display)
        .show_ui(ui, |ui| {
            for bank in banks {
                ui.selectable_value(selected, bank.id.clone(), &bank.display);
            }
        });
    banks.iter().find(|bank| bank.id == *selected)
}

fn set_success(menu: &mut FinanceMenu, message: String) {
    menu.status = Some(MenuStatus {
        message,
        is_error: false,
    });
}

fn set_error(menu: &mut FinanceMenu, message: String) {
    menu.status = Some(MenuStatus {
        message,
        is_error: true,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finance_menu_uses_b_without_toggling_while_typing() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyB);
        assert!(finance_toggle_requested(&keys, false));
        assert!(!finance_toggle_requested(&keys, true));
    }

    #[test]
    fn finance_calendar_uses_thirty_day_months() {
        let mut calendar = FinanceCalendar::default();
        calendar.advance(29.5);
        assert_eq!(calendar.date(), (1, 1, 30));

        calendar.advance(0.5);
        assert_eq!(calendar.date(), (1, 2, 1));

        calendar.advance(330.0);
        assert_eq!(calendar.date(), (2, 1, 1));
    }

    #[test]
    fn finance_calendar_ignores_invalid_elapsed_time() {
        let mut calendar = FinanceCalendar::default();
        calendar.advance(f64::NAN);
        calendar.advance(-1.0);
        assert_eq!(calendar.date(), (1, 1, 1));
    }

    #[test]
    fn world_day_length_maps_to_one_finance_day() {
        assert_eq!(game_days_for_tick(360.0, 360.0), 1.0);
        assert_eq!(game_days_for_tick(1.0, 0.0), 0.0);
    }
}
