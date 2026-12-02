# Game3D Companies

Game3D companies are single-owner businesses with cash balances held separately
from player finances. Company balances use the shared bank/wallet engine under
a stable `company:<id>` owner key. Company records, balances, loans and loan
history are included in named saves.

## Starting a company

`data/company_system.xml` configures the non-refundable registration fee. The
default fee is $500. A player must have an active debit or credit account to
register a company. Registration charges the fee and optional initial
investment to that account; the investment becomes the new company's starting
balance. Bank account limits still apply to this transaction.

Company names are trimmed, limited to 48 characters, and unique per owner
(case-insensitive). The registering player is the sole owner in this
foundation.

## Managing funds

`CompanySystem` exposes APIs to list a player's companies, inspect a balance,
invest more money from an owner's bank account, and withdraw available company
cash into the owner's wallet cash. Only the recorded owner can manage company
funds. Invalid amounts, insufficient funds, and unknown accounts fail without
creating a company or moving funds.

## Company overview

The Overview panel is the first tab in the `B` Finances menu's Companies
section. It shows the company's current wallet balance, debt from open loans,
credit-card balances and fee arrears, and the balance remaining after debt.
All-time and six-month revenue/expense figures come from recorded operating
transactions; investments and loan proceeds are not revenue, and withdrawals
or loan repayments are not operating expenses. The charts show monthly
operating results and up to 60 recent balance points, including current cash.
Operating totals will remain empty until gameplay systems record company
revenue and expenses.

## Company loans

Owners can take out loans in the company's name from the Company Loans panel
in the `B` Finances menu. The company must first open a debit account at the
selected bank; any account membership fee comes from company funds. Loan
proceeds and repayments use the company's separate wallet, and interest,
minimum payments and loan terms follow the selected bank's settings and the
shared Game3D clock. Loan disbursements and repayments appear in company
history. Multi-owner shares, employees, collateral, credit ratings and
bankruptcy are not implemented.
