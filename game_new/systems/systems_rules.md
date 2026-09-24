# System's Rules:


### Naming Scheme:

For large systems, create a sub folder under `systems/`, with a name of the system (EG. `vehicle_system/`)
There can NOT be any sub folders beneath that.
Also do not use generic names in sub folders (Eg. 'manager.rs', 'helper.rs', etc).
Use descriptive names like `vehicle_manager.rs`, `vehicle_helpers.rs`, etc.
Try to include the name of the general system at the start of system sub files, like this: `vehicle_[system_name]`, replacing vehicle with the name of the general system and the system name with whatever purpose this part of the general system serves.