# MML reader and runtime

The `mtt_modding::mml` module provides an engine-independent reader and
interpreter for mod scripts. It does not depend on Bevy or Game3D, so a future
host can connect game APIs without changing how scripts are discovered or
parsed.

## Script discovery

`load_installed_mod_scripts()` resolves the normal per-user mods folder;
`load_mod_scripts(path)` accepts an explicit mods folder for callers and tests.
Both functions consider only valid installed mods recognized by
`scan_mods`. Folder mods are read recursively below `scripts/`. ZIP mods are
read in place below their own `scripts/` directory; files are never extracted.
Other files, unrecognized folders, and MML files outside those directories are
ignored. A script that cannot be read is skipped with a warning while other
scripts continue to load.

Each script is limited to 1 MiB. The loader rejects invalid UTF-8, skips
symbolic links, and reports per-file or per-mod errors rather than aborting the
whole scan.

## Parsing and execution

`MmlProgram::parse` parses source into an AST without running it.
`MmlRuntime::execute_script` runs a script's top-level statements and records
its event handlers. `dispatch_event` runs matching handlers and returns any
source-located errors. `execute_installed` is a convenience for scanning and
executing every recognized mod under one mods folder; it returns how many
scripts ran and all discovery or execution errors.

The current language slice follows the baseline's syntax for:

- `let`, `set`, `const`, named functions, and `return`
- numbers, strings, booleans, `nil`, arrays, maps, member access, and indexing
- arithmetic, comparisons, `and`, `or`, `not`, and `??`
- `if`/`else`, `while`, `for`/`in`, `break`, and `continue`
- `on event.name(parameters) { ... }` handlers
- `print`, `log.*`, basic conversions, range, string helpers, and common math
  helpers

Host functions are registered by name with `MmlRuntime::register_function`.
For example, the future game host could register `vehicle.spawn` and
`player.get_local`. A script call to an unregistered function fails with a
source-located error; it never silently does nothing. Host functions own their
permission checks and game-specific validation. Scripts have no ambient file,
network, or engine access.

Execution is bounded to 100,000 interpreter steps per script or event handler,
64 nested function calls, and 10,000 values returned by `range`. The parser
also limits source size, token count, and nesting depth. Runtime strings are
limited to 1 MiB, nested values to 4 MiB, and log output is capped so a script
cannot grow strings or output without bound.

## Not wired in yet

This runtime is not automatically started by the launcher and has no Game3D
integration. A host must choose when to execute scripts, register the
functions it permits, and dispatch game events. Anonymous function values,
`try`/`catch`, waiting, timers, and the proposed player/vehicle/world APIs are
not implemented as built-ins; hosts can add supported APIs explicitly as they
are designed.
