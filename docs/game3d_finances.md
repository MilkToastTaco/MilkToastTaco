# Game3D Finances

Press `B` to open the Finances window. It has Personal and Companies sections;
press `Esc` to close it. All finance state is currently session-only.

## Personal finances

The Personal section shows wallet cash, debit and credit accounts, credit
payments, transfers between accounts, personal loans, and unpaid bank fees.
Accounts can be opened individually at any bank in `data/banks.xml`. Bank
limits and loan terms come from that catalog; loans require an account at the
selected bank.

Personal loans use the shared bank-wallet engine. The menu displays the
outstanding amount and minimum payment, lets the player borrow up to each
bank's limit, and supports repayments from wallet cash or a debit account.
Monthly interest, fees and missed-payment rules advance with the Game3D clock.
The finance calendar starts at year 1, month 1, day 1 and uses 30-day months
and 12-month years. Pausing the world clock pauses finance time; changing the
displayed hour does not skip finance days.

## Companies

The Companies section registers and lists the player's companies, shows each
separate company balance, and supports additional bank-funded investment or
withdrawal of available cash to the player's wallet. The registration fee is
read from `data/company_system.xml`.

This menu currently covers personal accounts and loans plus the
single-owner company foundation. Company loans, shared ownership, employee
management, property finance, and profile-save integration are future work.
