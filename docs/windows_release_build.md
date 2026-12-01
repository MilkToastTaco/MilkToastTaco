# Building a Windows release folder

`build_release.ps1` builds the complete Rust workspace and prepares a
`mtt-release/` folder that can be zipped for GitHub Releases.

Run it from a Git checkout on Windows with Rust/Cargo and Git installed:

```powershell
.\build_release.ps1
```

The folder contains `mtt-launcher.exe`, the 2D game, the Modding Toolkit, the
experimental 3D demo, the runtime assets and data, player-facing patch notes,
credits, and the licence. Players can extract the ZIP and open
`mtt-launcher.exe`; they do not need Rust, Cargo, or the Microsoft Visual C++
runtime installed separately.

Only Git-tracked runtime files are copied; stage any new assets or data files
before building. This keeps untracked local mods and maps out of the release.
Local saves, `main_config.xml`, plugin enablement state, Blender source and
backup files, build outputs, and logs are not included. The builder creates a
clean default launcher config in the release folder. If `mtt-release/` already
exists, the script asks before replacing it because that folder may contain
local saves from testing the build.

The 3D executable is included as a separate experimental demo and is not
launched from the main launcher.
