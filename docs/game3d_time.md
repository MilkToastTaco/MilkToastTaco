# Game3D Time

Game3D has one authoritative `GameTime` resource for the world clock and
calendar. The sky reads it for daylight and lighting, the Finances window
displays its date and time, and company-history entries capture it when a
company-balance transaction succeeds.

## Clock and calendar

A new world starts at 10:00 in Year 1, Month 1, Day 1. One in-game day takes
360 real seconds by default. The calendar uses twelve 30-day months per year;
crossing midnight advances the date, while pausing the clock pauses both time
and date. Changing the displayed hour does not itself advance the calendar.

`GameDateTime` is derived from the current whole-day count and fractional
clock hour. It includes a second-resolution timestamp for history and display.
The finance system forwards date-boundary updates to the shared bank-wallet
system using the current `total_days`, `year` and `month`, so interest and fees
follow the same calendar as the sky.

## Saves and older data

Named Game3D saves include the clock settings and `total_days`. A save created
before calendar dates were stored has no `total_days` field and loads at Year
1, Month 1, Day 1. Existing company-history entries without timestamps remain
visible and display an unknown date; new opening investments, investments and
withdrawals receive the current in-game timestamp.
