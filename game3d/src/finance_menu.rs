//! Player and company finance screens, connected to the shared Game3D clock.

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

use crate::companies::{Company, CompanySystem};
use crate::game_time::{clock_label, GameDateTime, GameTime};
use crate::wallet::{Account, BankDef, CardKind, PaySource, Wallet};

const PLAYER_OWNER: &str = "game3d:player_1";

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy, Hash)]
enum FinancePage {
    #[default]
    Personal,
    Companies,
}

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy, Hash)]
enum PersonalPanel {
    #[default]
    Accounts,
    Transfers,
    Credit,
    Loans,
    Fees,
}

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy, Hash)]
enum CompanyPanel {
    #[default]
    Manage,
    History,
    Loans,
    Start,
}

#[derive(Resource)]
pub(crate) struct FinanceMenu {
    pub(crate) open: bool,
    page: FinancePage,
    personal_panel: PersonalPanel,
    company_panel: CompanyPanel,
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
    company_loan_bank: String,
    company_loan_principal: f64,
    company_loan_repayment: f64,
    status: Option<MenuStatus>,
}

impl Default for FinanceMenu {
    fn default() -> Self {
        Self {
            open: false,
            page: FinancePage::default(),
            personal_panel: PersonalPanel::default(),
            company_panel: CompanyPanel::default(),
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
            company_loan_bank: String::new(),
            company_loan_principal: 10_000.0,
            company_loan_repayment: 100.0,
            status: None,
        }
    }
}

struct MenuStatus {
    message: String,
    is_error: bool,
}

#[derive(Resource, Default)]
struct FinanceWalletTimeWatermark(Option<u64>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FinancePlugin;

impl Plugin for FinancePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FinanceMenu>()
            .init_resource::<FinanceWalletTimeWatermark>()
            .add_systems(Update, sync_finance_wallet_time)
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_finance_menu, finance_menu).chain(),
            );
    }
}

fn sync_finance_wallet_time(
    game_time: Res<GameTime>,
    mut watermark: ResMut<FinanceWalletTimeWatermark>,
    mut wallet: ResMut<Wallet>,
) {
    sync_wallet_time(&game_time, &mut watermark, &mut wallet);
}

fn sync_wallet_time(
    game_time: &GameTime,
    watermark: &mut FinanceWalletTimeWatermark,
    wallet: &mut Wallet,
) -> Option<crate::wallet::TimeReport> {
    if watermark.0 == Some(game_time.total_days) {
        return None;
    }
    let date_time = game_time.date_time();
    let payload = serde_json::json!({
        "total_days": game_time.total_days,
        "year": date_time.year.min(i32::MAX as u64) as i32,
        "month": date_time.month,
    });
    let report = wallet
        .system_mut()
        .handle_bus_event("game.time_tick", &payload);
    watermark.0 = Some(game_time.total_days);
    Some(report)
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
    game_time: Res<GameTime>,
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
        .default_width(700.0)
        .default_height(560.0)
        .open(&mut open)
        .show(ctx, |ui| {
            let date_time = game_time.date_time();
            ui.label(format!(
                "Player 1  |  Wallet cash: ${:.2}  |  {}  {}",
                wallet.balance(PLAYER_OWNER),
                date_time.date_label(),
                clock_label(game_time.hours)
            ));
            ui.weak("Personal and company finances are stored in named saves.");
            let previous_panel = (menu.page, menu.personal_panel, menu.company_panel);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut menu.page, FinancePage::Personal, "Personal");
                ui.selectable_value(&mut menu.page, FinancePage::Companies, "Companies");
            });
            ui.separator();
            let banks: Vec<BankDef> = wallet.banks().iter().cloned().collect();
            match menu.page {
                FinancePage::Personal => ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(
                        &mut menu.personal_panel,
                        PersonalPanel::Accounts,
                        "Accounts",
                    );
                    ui.selectable_value(
                        &mut menu.personal_panel,
                        PersonalPanel::Transfers,
                        "Transfers",
                    );
                    ui.selectable_value(
                        &mut menu.personal_panel,
                        PersonalPanel::Credit,
                        "Credit payments",
                    );
                    ui.selectable_value(&mut menu.personal_panel, PersonalPanel::Loans, "Loans");
                    ui.selectable_value(&mut menu.personal_panel, PersonalPanel::Fees, "Bank fees");
                }),
                FinancePage::Companies => ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(
                        &mut menu.company_panel,
                        CompanyPanel::Manage,
                        "My companies",
                    );
                    ui.selectable_value(&mut menu.company_panel, CompanyPanel::History, "History");
                    ui.selectable_value(&mut menu.company_panel, CompanyPanel::Loans, "Loans");
                    ui.selectable_value(
                        &mut menu.company_panel,
                        CompanyPanel::Start,
                        "Start a company",
                    );
                }),
            };
            if previous_panel != (menu.page, menu.personal_panel, menu.company_panel) {
                menu.status = None;
            }
            ui.separator();
            if let Some(status) = &menu.status {
                ui.colored_label(
                    if status.is_error {
                        egui::Color32::LIGHT_RED
                    } else {
                        egui::Color32::LIGHT_GREEN
                    },
                    &status.message,
                );
                ui.separator();
            }
            egui::ScrollArea::vertical()
                .id_salt((menu.page, menu.personal_panel, menu.company_panel))
                .auto_shrink([false, false])
                .show(ui, |ui| match menu.page {
                    FinancePage::Personal => {
                        personal_finances_ui(ui, &mut menu, &mut wallet, &banks)
                    }
                    FinancePage::Companies => {
                        company_finances_ui(
                            ui,
                            &mut menu,
                            &mut wallet,
                            &mut companies,
                            date_time,
                            &banks,
                        )
                    }
                });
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
    match menu.personal_panel {
        PersonalPanel::Accounts => {
            ui.label("Debit accounts hold your money. Credit accounts let you borrow up to a limit; borrowed money becomes debt.");
            ui.columns(2, |columns| {
                columns[0].group(|ui| {
                    ui.heading(format!("Your accounts ({})", accounts.len()));
                    if accounts.is_empty() {
                        ui.weak("You do not have any bank accounts yet.");
                    } else {
                        for account in &accounts {
                            ui.group(|ui| {
                                ui.strong(format!("{} {}", account.bank_id, account.kind));
                                match account.kind {
                                    CardKind::Debit => {
                                        ui.label(format!("Balance: ${:.2}", account.balance));
                                        ui.label(format!(
                                            "Transaction limit: ${:.2}",
                                            account.debit_limit
                                        ));
                                    }
                                    CardKind::Credit => {
                                        ui.label(format!("Debt: ${:.2}", account.debt));
                                        ui.label(format!(
                                            "Credit limit: ${:.2}",
                                            account.credit_limit
                                        ));
                                    }
                                }
                            });
                        }
                    }
                });

                columns[1].group(|ui| {
                    ui.heading("Open a new account");
                    ui.label("You can have one debit and one credit account at each bank.");
                    if banks.is_empty() {
                        ui.weak("No banks are available.");
                        return;
                    }
                    if !banks.iter().any(|bank| bank.id == menu.selected_bank) {
                        menu.selected_bank = banks[0].id.clone();
                    }
                    let selected_bank = banks.iter().find(|bank| bank.id == menu.selected_bank);
                    egui::ComboBox::from_id_salt("mtt_finance_open_account_bank")
                        .selected_text(selected_bank.map_or("Choose a bank", |bank| &bank.display))
                        .show_ui(ui, |ui| {
                            for bank in banks {
                                ui.selectable_value(
                                    &mut menu.selected_bank,
                                    bank.id.clone(),
                                    &bank.display,
                                );
                            }
                        });
                    if let Some(bank) = banks.iter().find(|bank| bank.id == menu.selected_bank) {
                        if !bank.description.is_empty() {
                            ui.label(&bank.description);
                        }
                        ui.label(format!(
                            "Membership fee: ${:.2} per month.",
                            bank.subscription_fee
                        ));
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut menu.account_kind, CardKind::Debit, "Debit");
                            ui.selectable_value(&mut menu.account_kind, CardKind::Credit, "Credit");
                        });
                        ui.label(match menu.account_kind {
                            CardKind::Debit => format!(
                                "Spend your balance, up to ${:.2} per transaction.",
                                bank.debit_limit
                            ),
                            CardKind::Credit => format!(
                                "Borrow up to ${:.2}; debt has {:.2}% yearly interest (APR).",
                                bank.credit_limit, bank.apr
                            ),
                        });
                        if ui.button("Open account").clicked() {
                            match wallet.open_account(PLAYER_OWNER, &bank.id, menu.account_kind) {
                                Ok(account) => set_success(
                                    menu,
                                    format!(
                                        "{} {} account is ready.",
                                        account.bank_id, account.kind
                                    ),
                                ),
                                Err(error) => set_error(menu, error),
                            }
                        }
                    }
                });
            });
        }
        PersonalPanel::Transfers => {
            ui.heading("Transfer between accounts");
            ui.label("Move money between your accounts. Using credit as the source increases your debt; sending money to credit pays its debt.");
            if accounts.len() < 2 {
                ui.weak("Open at least two bank accounts to make a transfer.");
                return;
            }
            account_selector(ui, "From", &mut menu.transfer_source, &accounts);
            account_selector(ui, "To", &mut menu.transfer_destination, &accounts);
            ui.add(
                egui::DragValue::new(&mut menu.transfer_amount)
                    .speed(10.0)
                    .prefix("Transfer $"),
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
        PersonalPanel::Credit => {
            ui.heading("Credit payments");
            ui.label("Pay credit debt using cash in your wallet. Paying reduces what you owe and frees up credit.");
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
            );
            ui.add(
                egui::DragValue::new(&mut menu.credit_payment)
                    .speed(10.0)
                    .prefix("Pay $"),
            );
            if ui.button("Pay from wallet cash").clicked() {
                match pay_credit_from_wallet(
                    wallet,
                    &menu.selected_credit_account,
                    menu.credit_payment,
                ) {
                    Ok(remaining) => set_success(
                        menu,
                        format!("Payment complete. Credit debt remaining: ${remaining:.2}."),
                    ),
                    Err(error) => set_error(menu, error),
                }
            }
        }
        PersonalPanel::Loans => {
            ui.heading("Personal loans");
            ui.label("A loan gives you wallet cash now, which you repay over time. You need an account with the bank before borrowing.");
            ui.label("APR (annual percentage rate) is the yearly interest rate on the amount you still owe. Interest is added on the bank's schedule, so your balance can grow until it is repaid.");
            ui.label("The minimum payment is the amount expected each month. Missed payments can lead to late fees or default.");
            ui.separator();
            ui.heading("Take out a loan");
            if let Some(bank) = bank_selector(ui, "Loan bank", &mut menu.loan_bank, banks) {
                ui.label(format!(
                    "{}: {:.2}% APR, up to ${:.0}, repayment term {} months; interest {}.",
                    bank.display,
                    bank.loan_apr,
                    bank.loan_limit,
                    bank.loan_term_months,
                    bank.interest_schedule
                ));
                ui.label(format!(
                    "Late fee for a missed payment: ${:.2}.",
                    bank.late_fee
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
            } else {
                ui.weak("No banks are available.");
            }
            ui.separator();
            ui.heading("Your loans");
            let loans = wallet.system().owner_loans(PLAYER_OWNER);
            if loans.iter().all(|loan| !loan.is_open()) {
                ui.weak("You have no open loans.");
            }
            let debit_accounts: Vec<Account> = accounts
                .iter()
                .filter(|account| account.kind == CardKind::Debit)
                .cloned()
                .collect();
            for loan in loans.iter().filter(|loan| loan.is_open()) {
                ui.push_id(&loan.loan_id, |ui| {
                    ui.separator();
                    ui.label(format!(
                        "{} - {}: ${:.2} owed, {:.2}% APR, minimum payment ${:.2} per month (interest {})",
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
                            Ok(amount) => {
                                set_success(menu, format!("Loan payment of ${amount:.2} made."))
                            }
                            Err(error) => set_error(menu, error),
                        }
                    }
                });
            }
        }
        PersonalPanel::Fees => {
            ui.heading("Unpaid bank fees");
            ui.label("Bank fees that could not be collected are owed as arrears. Pay them from your wallet when you have enough cash.");
            let mut arrears: Vec<(String, f64)> = wallet
                .system()
                .fee_arrears(PLAYER_OWNER)
                .into_iter()
                .collect();
            arrears.sort_by(|left, right| left.0.cmp(&right.0));
            if arrears.is_empty() {
                ui.weak("You have no unpaid bank fees.");
            } else {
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
            }
        }
    }
}

fn company_finances_ui(
    ui: &mut egui::Ui,
    menu: &mut FinanceMenu,
    wallet: &mut Wallet,
    companies: &mut CompanySystem,
    timestamp: GameDateTime,
    banks: &[BankDef],
) {
    let owned = companies.companies_for(PLAYER_OWNER);
    if menu.company_panel == CompanyPanel::Start {
        ui.heading("Start a company");
        ui.label(
            "Your company has its own money, separate from your wallet and personal bank accounts.",
        );
        ui.label("The registration fee is not returned. Your starting investment goes into the company and is available to withdraw later.");
        ui.label(format!(
            "Registration fee: ${:.2}",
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
        account_selector(ui, "Startup account", &mut menu.company_account, &accounts);
        if ui.button("Register company").clicked() {
            match companies.create_company_at(
                wallet,
                PLAYER_OWNER,
                &menu.company_account,
                &menu.company_name,
                menu.company_starting_investment,
                timestamp,
            ) {
                Ok(company) => {
                    menu.selected_company = company.id;
                    menu.company_name.clear();
                    menu.company_panel = CompanyPanel::Manage;
                    set_success(menu, "Company registered.".to_string());
                }
                Err(error) => set_error(menu, error),
            }
        }
        return;
    }

    let showing_history = menu.company_panel == CompanyPanel::History;
    let showing_loans = menu.company_panel == CompanyPanel::Loans;
    ui.heading(if showing_history {
        "Company history"
    } else if showing_loans {
        "Company loans"
    } else {
        "My companies"
    });
    if !showing_history && !showing_loans {
        ui.label("Invest from a personal account or withdraw company money into your wallet.");
    }
    if owned.is_empty() {
        ui.weak("You do not own any companies yet. Choose Start a company to register one.");
        return;
    }
    if !owned
        .iter()
        .any(|company| company.id == menu.selected_company)
    {
        menu.selected_company = owned[0].id.clone();
    }
    ui.label("Select a company:");
    for company in &owned {
        ui.selectable_value(
            &mut menu.selected_company,
            company.id.clone(),
            &company.name,
        );
    }

    let Some(company) = companies.company(&menu.selected_company).cloned() else {
        ui.weak("Select one of your companies to manage its funds.");
        return;
    };
    let Some(balance) = companies.balance(wallet, &company.id) else {
        ui.colored_label(egui::Color32::LIGHT_RED, "Company funds are unavailable.");
        return;
    };
    if showing_loans {
        ui.heading(&company.name);
        ui.label(format!("Company balance: ${balance:.2}"));
        company_loans_ui(ui, menu, wallet, companies, &company, banks, timestamp);
        return;
    }
    if showing_history {
        ui.heading(&company.name);
        ui.label(format!("Current company balance: ${balance:.2}"));
        ui.separator();
        let history = companies.history_for(&company.id);
        if history.is_empty() {
            ui.weak("No company transactions have been recorded yet.");
            return;
        }
        egui::Grid::new(("mtt_company_history", &company.id))
            .striped(true)
            .show(ui, |ui| {
                ui.strong("Date and time");
                ui.strong("Type");
                ui.strong("Details");
                ui.strong("Amount");
                ui.strong("Balance after");
                ui.end_row();
                for transaction in history {
                    ui.label(
                        transaction.timestamp.map_or_else(
                            || "Unknown".to_string(),
                            |timestamp| timestamp.to_string(),
                        ),
                    );
                    ui.label(&transaction.category);
                    ui.label(&transaction.description);
                    if transaction.amount >= 0.0 {
                        ui.colored_label(
                            egui::Color32::LIGHT_GREEN,
                            format!("+${:.2}", transaction.amount),
                        );
                    } else {
                        ui.colored_label(
                            egui::Color32::LIGHT_RED,
                            format!("-${:.2}", transaction.amount.abs()),
                        );
                    }
                    ui.label(format!("${:.2}", transaction.balance_after));
                    ui.end_row();
                }
            });
        return;
    }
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
    );
    ui.add(
        egui::DragValue::new(&mut menu.company_investment)
            .speed(100.0)
            .prefix("$"),
    );
    if ui.button("Invest in company").clicked() {
        match companies.invest_at(
            wallet,
            PLAYER_OWNER,
            &company.id,
            &menu.company_account,
            menu.company_investment,
            timestamp,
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
        match companies.withdraw_at(
            wallet,
            PLAYER_OWNER,
            &company.id,
            menu.company_withdrawal,
            timestamp,
        ) {
            Ok(balance) => set_success(menu, format!("Company balance is now ${balance:.2}.")),
            Err(error) => set_error(menu, error),
        }
    }
}

fn company_loans_ui(
    ui: &mut egui::Ui,
    menu: &mut FinanceMenu,
    wallet: &mut Wallet,
    companies: &mut CompanySystem,
    company: &Company,
    banks: &[BankDef],
    timestamp: GameDateTime,
) {
    let company_wallet = company.wallet_owner();
    ui.label("Company loans are separate from personal loans. Interest accrues on the bank's schedule; repayments come from company funds.");
    ui.separator();
    ui.heading("Borrow from a bank");
    if let Some(bank) = bank_selector(ui, "Lender", &mut menu.company_loan_bank, banks) {
        ui.label(format!(
            "{}: {:.2}% APR, up to ${:.0}, repayment term {} months; interest {}.",
            bank.display,
            bank.loan_apr,
            bank.loan_limit,
            bank.loan_term_months,
            bank.interest_schedule
        ));
        ui.label(format!(
            "Late fee for a missed payment: ${:.2}.",
            bank.late_fee
        ));
        let has_bank_account = wallet
            .accounts(&company_wallet)
            .iter()
            .any(|account| account.bank_id == bank.id);
        if has_bank_account {
            ui.add(
                egui::DragValue::new(&mut menu.company_loan_principal)
                    .speed(100.0)
                    .prefix("Borrow $"),
            );
            if ui.button("Take company loan").clicked() {
                match companies.take_loan_at(
                    wallet,
                    PLAYER_OWNER,
                    &company.id,
                    &bank.id,
                    menu.company_loan_principal,
                    timestamp,
                ) {
                    Ok(loan) => set_success(
                        menu,
                        format!("Company loan of ${:.2} received.", loan.principal),
                    ),
                    Err(error) => set_error(menu, error),
                }
            }
        } else {
            ui.weak(
                "Open a company debit account at this bank before borrowing. Its membership fee is charged to company funds.",
            );
            if ui.button("Open company debit account").clicked() {
                match wallet.open_account(&company_wallet, &bank.id, CardKind::Debit) {
                    Ok(_) => set_success(
                        menu,
                        format!("{} debit account opened for {}.", bank.display, company.name),
                    ),
                    Err(error) => set_error(menu, error),
                }
            }
        }
    } else {
        ui.weak("No banks are available.");
    }

    ui.separator();
    ui.heading("Open company loans");
    ui.label("The minimum payment is expected each month. Missed payments can lead to late fees or default.");
    let loans = wallet.system().owner_loans(&company_wallet);
    if loans.iter().all(|loan| !loan.is_open()) {
        ui.weak("This company has no open loans.");
    }
    for loan in loans.iter().filter(|loan| loan.is_open()) {
        ui.push_id(&loan.loan_id, |ui| {
            ui.separator();
            ui.label(format!(
                "{} - {}: ${:.2} owed, {:.2}% APR, minimum payment ${:.2} per month (interest {})",
                loan.bank_id,
                loan.status.label(),
                loan.balance,
                loan.annual_apr,
                loan.min_payment_due(),
                loan.schedule
            ));
            ui.add(
                egui::DragValue::new(&mut menu.company_loan_repayment)
                    .speed(10.0)
                    .prefix("Repay $"),
            );
            if ui.button("Pay from company balance").clicked() {
                match companies.repay_company_loan_at(
                    wallet,
                    PLAYER_OWNER,
                    &company.id,
                    &loan.loan_id,
                    menu.company_loan_repayment,
                    timestamp,
                ) {
                    Ok(amount) => {
                        set_success(menu, format!("Company loan payment of ${amount:.2} made."))
                    }
                    Err(error) => set_error(menu, error),
                }
            }
        });
    }
}

fn account_selector(ui: &mut egui::Ui, label: &str, selected: &mut String, accounts: &[Account]) {
    if !accounts.iter().any(|account| account.card_id == *selected) {
        *selected = accounts
            .first()
            .map_or_else(String::new, |account| account.card_id.clone());
    }
    ui.group(|ui| {
        ui.label(label);
        if accounts.is_empty() {
            ui.weak("No matching accounts.");
        }
        for account in accounts {
            ui.selectable_value(selected, account.card_id.clone(), account_label(account));
        }
    });
}

fn account_label(account: &Account) -> String {
    let balance = match account.kind {
        CardKind::Debit => format!("${:.2} available", account.balance),
        CardKind::Credit => format!("${:.2} owed", account.debt),
    };
    format!(
        "{} {} {} - {balance}",
        account.bank_id, account.kind, account.number
    )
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
    ui.group(|ui| {
        ui.label(label);
        for bank in banks {
            ui.selectable_value(selected, bank.id.clone(), &bank.display);
        }
    });
    banks.iter().find(|bank| bank.id == *selected)
}

// The shared engine deducts the requested amount before capping credit debt.
fn pay_credit_from_wallet(
    wallet: &mut Wallet,
    account_id: &str,
    amount: f64,
) -> Result<f64, String> {
    let account = wallet
        .accounts(PLAYER_OWNER)
        .into_iter()
        .find(|account| account.card_id == account_id && account.kind == CardKind::Credit)
        .ok_or_else(|| "Select a credit account.".to_string())?;
    if !amount.is_finite() || amount <= 0.0 {
        return Err("Enter a positive payment amount.".to_string());
    }
    if amount > account.debt {
        return Err(format!(
            "Payment cannot exceed the ${:.2} owed.",
            account.debt
        ));
    }
    wallet
        .system_mut()
        .pay_credit(PLAYER_OWNER, account_id, amount, PaySource::Wallet)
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
    fn shared_calendar_ticks_wallet_once_per_day_with_date_boundaries() {
        let mut wallet = Wallet::default();
        let mut game_time = GameTime::default();
        let mut watermark = FinanceWalletTimeWatermark::default();

        let first = sync_wallet_time(&game_time, &mut watermark, &mut wallet).unwrap();
        assert_eq!(first.days, 0);
        assert!(sync_wallet_time(&game_time, &mut watermark, &mut wallet).is_none());

        game_time.total_days = 30;
        let next_month = sync_wallet_time(&game_time, &mut watermark, &mut wallet).unwrap();
        assert_eq!(next_month.days, 30);
        assert_eq!(next_month.months, 1);
        assert!(sync_wallet_time(&game_time, &mut watermark, &mut wallet).is_none());
    }

    #[test]
    fn credit_payment_rejects_overpayment_without_losing_cash() {
        let mut wallet = Wallet::default();
        let debit = wallet
            .open_account(PLAYER_OWNER, "Westbank", CardKind::Debit)
            .unwrap();
        let credit = wallet
            .open_account(PLAYER_OWNER, "Westbank", CardKind::Credit)
            .unwrap();
        wallet
            .system_mut()
            .transfer_between_cards(PLAYER_OWNER, &credit.card_id, &debit.card_id, 50.0)
            .unwrap();
        wallet.credit(PLAYER_OWNER, 100.0).unwrap();

        assert!(pay_credit_from_wallet(&mut wallet, &credit.card_id, 60.0).is_err());
        assert_eq!(wallet.balance(PLAYER_OWNER), 100.0);
        assert_eq!(
            pay_credit_from_wallet(&mut wallet, &credit.card_id, 20.0).unwrap(),
            30.0
        );
        assert_eq!(wallet.balance(PLAYER_OWNER), 80.0);
    }

    #[test]
    fn account_choices_preserve_valid_selection_and_recover_missing_selection() {
        let mut wallet = Wallet::default();
        let first = wallet
            .open_account(PLAYER_OWNER, "Westbank", CardKind::Debit)
            .unwrap();
        let second = wallet
            .open_account(PLAYER_OWNER, "Westbank", CardKind::Credit)
            .unwrap();
        let accounts = wallet.accounts(PLAYER_OWNER);
        let mut selected = second.card_id.clone();
        let context = egui::Context::default();

        context
            .run_ui(Default::default(), |ui| {
                account_selector(ui, "Account", &mut selected, &accounts);
            })
            .drop_without_applying_deltas();
        assert_eq!(selected, second.card_id);

        selected = "removed account".to_string();
        context
            .run_ui(Default::default(), |ui| {
                account_selector(ui, "Account", &mut selected, std::slice::from_ref(&first));
            })
            .drop_without_applying_deltas();
        assert_eq!(selected, first.card_id);
    }
}
