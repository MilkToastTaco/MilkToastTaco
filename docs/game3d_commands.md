# Game3D Commands

Press `F4` to open the Game3D Command Console. It lists command suggestions as
you type, runs a command with **Run** or **Enter**, and keeps the latest
commands and their results in the console history. Press `Esc` or close the
window to dismiss it. The Performance panel is now on `F5`.

Commands use a `system.command` name followed by zero or more values:

```text
vehicle.spawn_vehicle 'kei_truck'
vehicle.spawn_vehicle 'ford_f150'
vehicle.spawn_vehicle 'excavator'
vehicle.spawn_vehicle 'another_catalog_vehicle_id'
game3d.list_commands
```

Unquoted `true` and `false` values are booleans; finite numeric values are
numbers. Other values are strings. Put strings in single or double quotes when
they contain spaces or should remain strings even when they look like a boolean
or number. Quoted strings support backslash escaping.

## Registering commands

Game3D systems register commands in the shared `CommandRegistry` resource.
Handlers receive the Bevy `World` and parsed values, then return a user-facing
result or error:

```rust,ignore
registry.register(
    "my_system.set_value",
    "Set an example value.",
    |world, arguments| {
        let [value] = arguments else {
            return Err("usage: my_system.set_value <value>".to_string());
        };
        let value = value
            .as_number()
            .ok_or_else(|| "expected a number".to_string())?;
        // Update this system's resource using `world`.
        Ok(format!("Value set to {value}."))
    },
)?;
```

The command registry is initialized by `CommandConsolePlugin` and is also
available before Startup systems run. Commands should be registered during
plugin setup or Startup, and command names must contain exactly two lowercase
segments separated by a period. Duplicate names are rejected and logged by
registering systems. The vehicle command accepts `kei_truck`, `excavator`, and
IDs from catalog definitions that have a supported runtime. The current
catalog runtime supports `ford_f150`; multiple catalog instances can be
requested, and each is assigned to the local player.

Mod-provided commands and `.mml` script execution are not connected yet.
