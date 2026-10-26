# Launcher onboarding + `main_config.xml`

`main.py` owns a small launcher config file, `main_config.xml`, stored next to
`main.py`. It is created automatically with defaults on first run.

## File layout

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!-- Milk Toast Taco launcher config. Edit by hand or re-run onboarding. -->
<main_config>
    <onboarding_run>false</onboarding_run>
    <has_numpad>unknown</has_numpad>
    <mod_support_enabled>false</mod_support_enabled>
    <multiplayer_enabled>false</multiplayer_enabled>
    <main_profile_username></main_profile_username>
    <controller_support>unknown</controller_support>
    <send_crash_reports>false</send_crash_reports>
</main_config>
```

- Booleans are `"true"`/`"false"`. `has_numpad` / `controller_support` also
  accept `"unknown"` (user chose Skip).
- Empty `main_profile_username` means unset (multiplayer off / never picked).

## Flow

1. `main()` calls `maybe_run_startup_onboarding()`, which ensures the file
   exists and runs `run_onboarding()` if `onboarding_run != "true"`.
2. Welcome prompt (Yes / Skip). Skip saves defaults, marks
   `onboarding_run=true`, and goes to the menu (no nag loop).
3. Questions: numpad → mod support → multiplayer (+ username validation
   `^[A-Za-z0-9]{1,30}$` with retry) → controller → crash reports (No default).
4. Completion panel: "You have completed onboarding! Settings saved to
   `main_config.xml`", then the normal main menu.
5. "Re-run onboarding" menu entry calls `run_onboarding(force=True)`, which
   jumps straight into the questions.

## For developers

- `load_main_config()` / `save_main_config()` / `ensure_main_config()` all take
  an optional `path` override so tests can use a temp file.
- Loading never raises: missing/corrupt files and unknown values fall back to
  `DEFAULT_MAIN_CONFIG` per key.
- Aborting a prompt (Ctrl+C → `None`) resolves to safe defaults (Skip/No)
  instead of crashing.
