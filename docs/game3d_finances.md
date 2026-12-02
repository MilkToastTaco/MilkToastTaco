# Game3D Finances

Press `B` to open the Finances window. Choose Personal or Companies, then
choose a panel for the task you want. Banks, accounts and companies are
selected directly from visible lists, and the panel scrolls when necessary.
Press `Esc` to close it. Personal accounts, wallet balances, loans, fees and
company records persist in Game3D named saves.

## Personal finances

The Personal section has separate Accounts, Transfers, Credit payments,
Loans and Bank fees panels. It shows wallet cash, debit and credit accounts,
credit payments, transfers between accounts, personal loans, and unpaid bank fees.
The Accounts panel keeps existing accounts on the left and account-opening
options on the right. Accounts can be opened individually at any bank in
`data/banks.xml`. Bank
limits and loan terms come from that catalog; loans require an account at the
selected bank. The account panel explains the selected bank's limits, credit
interest and membership fee. Credit payments cannot exceed the debt owed.

Personal loans use the shared bank-wallet engine. The menu displays the
outstanding amount and minimum payment, lets the player borrow up to each
bank's limit, and supports repayments from wallet cash or a debit account.
Monthly interest, fees and missed-payment rules advance with the shared
Game3D clock. Its calendar starts at year 1, month 1, day 1 and uses 30-day
months and 12-month years. Pausing the world clock pauses finance time;
changing the displayed hour does not skip finance days. The finance window
shows the same date and time used by the sky and saved games. The loan panel
explains APR, minimum payments and the consequences of missed payments.

## Companies

The Companies section starts with an Overview panel showing a selected
company's current balance, outstanding debt, cash after debt, and all-time
recorded operating revenue and expenses. Graphs show monthly revenue and
expenses for the last six game months and recent company cash balances. These
operating totals exclude owner investments, loan proceeds, withdrawals, and
loan repayments. See [Game3D Companies](companies.md) for what is included in
the totals.

The My companies panel lists the player's companies and supports additional
bank-funded investment or withdrawal of available cash to the player's wallet.
The History panel lists company balance changes newest first, including
opening investments, later investments, withdrawals, and company loan
disbursements and repayments, with the resulting balance and in-game
date/time. Entries from older saves that predate timestamps display an unknown
date. Company history is saved with the company records.

The Loans panel lets the owner borrow in the company's name and repay from
company funds. A company needs its own debit account at the selected lender;
opening it charges any membership fee to company funds. Loan terms, interest
and minimum payments follow the selected bank and shared Game3D clock. Company
loans and their balances are saved with the wallet. The company registration
fee is read from `data/company_system.xml`.

This menu covers personal accounts and loans plus single-owner companies.
Shared ownership, employee management, and property finance are future work.
