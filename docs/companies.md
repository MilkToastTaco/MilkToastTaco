# Game3D Companies

The Game3D company foundation provides session-only, single-owner companies
with cash balances held separately from player finances. Company balances use
the shared bank/wallet engine under a stable `company:<id>` owner key, keeping
the balance separate while leaving room for future company-specific loans.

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
cash into the owner's wallet cash. Only the recorded owner can invest or
withdraw. Invalid amounts, insufficient funds, and unknown accounts fail
without creating a company or moving funds.

The resource and balances are currently session-only because Game3D does not
yet have profile-save integration. Multi-owner shares, employees, company
loans, collateral, credit ratings, and bankruptcy are not part of this
foundation.
