# GMC Sierra Denali 3500 HD & Mack Anthem 2018 — 30/09/2026

Added full vehicle definitions and OEM parts catalogs for the newly added artwork: the 2025 GMC Sierra Denali 3500 HD Dually pickup and the 2018 Mack Anthem Sleeper Cab heavy-duty tractor unit, fully authored per `docs/vehicle_authoring.md`.

## Vehicles

- `data/vehicles/gmc_sierra_denali_3500_hd/2025_gmc_sierra_denali_3500_hd.xml`:
  - **Model**: GMC Sierra Denali 3500 HD (2025), luxury 1-ton dually pickup.
  - **Art**: `gmc/gmc_sierra_denali_3500_hd_2025_dually_stock1.png` (scale 1.15, rotation -180° nose-at-minus-X).
  - **Drive & Physics**: Kinematic bicycle tuning with 190 px wheelbase, 8.5 lateral grip, 32° steering lock, 510 px/s top forward speed.
  - **Cargo & Towing**: 8-foot dually flatbed (4.2 m³, 2,400 kg payload), 16,000 kg towing capacity.
  - **Subsystems**: Duramax 6.6L V8 Turbo-Diesel, Allison 10-speed transmission, 3.42 limited-slip axle, 4x4 drivetrain with 6 wheels, Michelin LTX A/T2 dually tires, 136 L diesel fuel capacity.
  - **Meta blocks**: Economy (88,000 credits, tax class D), Insurance (Commercial class 2, 85,000 credit valuation), Compliance (EPA, License B).

- `data/vehicles/mack_anthem/2018_mack_anthem.xml`:
  - **Model**: Mack Anthem (2018), Class 8 highway tractor unit with 70-inch stand-up sleeper cab.
  - **Art**: `mack/mack_anthem_truck_sleeper_cab_2018_stock_top_down1.png` (scale 1.4, rotation -180° nose-at-minus-X).
  - **Drive & Physics**: Kinematic bicycle tuning with 220 px wheelbase, 10.0 lateral grip, 30° steering lock, 380 px/s top forward speed.
  - **Cargo & Towing**: Heavy 5th-wheel/flatbed coupling (25 m³, 22,000 kg payload), 45,000 kg towing capacity.
  - **Subsystems**: Mack MP8 13L diesel (505 hp / 1,860 lb-ft), Mack mDRIVE 12-speed automated transmission, Mack C150 3.08 tandem axles, 6x4 drivetrain with 10 wheels, air suspension, 900 L dual diesel tanks.
  - **Meta blocks**: Economy (155,000 credits, tax class D), Insurance (Commercial class 2, 150,000 credit valuation), Compliance (EPA, License C).

## Parts

### GMC OEM Parts (`data/vehicle_parts/gmc/`)
- `engines/duramax_6_6.xml` — Duramax 6.6L V8 Turbo-Diesel (L5P, 6600 cc, 8 cylinders, 16.0 CR, 2.5 boost ratio, 3400 RPM redline).
- `transmissions/allison_10l1000.xml` — Allison 10-speed heavy-duty automatic transmission.
- `differentials/gmc_3500_342.xml` — Heavy-duty 3.42 limited-slip rear axle (`fits_family="gmc_sierra_denali_3500_hd"`).
- `tires/gmc_at.xml` — Michelin LTX A/T2 commercial all-terrain dually tires (`fits_family="gmc_sierra_denali_3500_hd"`).

### Mack OEM Parts (`data/vehicle_parts/mack/`)
- `engines/mack_mp8.xml` — Mack MP8 505C 12.8L inline-6 turbo-diesel engine (12800 cc, 6 cylinders, 17.0 CR, 2.7 boost ratio).
- `transmissions/mdrive_12.xml` — Mack mDRIVE 12-speed automated manual transmission.
- `differentials/mack_c150_308.xml` — Mack C150 3.08 highway tandem drive axles (`fits_family="mack_anthem"`).
- `tires/mack_longhaul.xml` — Mack Highway Long-Haul 295/75R22.5 commercial radials (`fits_family="mack_anthem"`).

## Verification

- `cargo test -p mtt_game real_data_has_no_errors`: Passes with 0 errors and 0 warnings across all data files.
- `cargo test -p mtt_game new_art_rigs_spawn_and_report_sane_power`: Passes; both rigs spawn, crank, produce realistic power ratings (250–450 kW), and despawn cleanly.
- `cargo test -p mtt_game vehicles_tests`: Passes; confirms both vehicles load into the catalog, link properly to their PNG assets without fallback, and have valid kinematic bicycle parameters.
