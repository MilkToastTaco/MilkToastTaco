<p align="center">
    <img src="../assets/OSE2/repo/ose2_logo2.png" width="300">
</p>

# Open Source Engine 2

OSE2 is an ambitious game-engine and simulation-platform idea: a deep, highly moddable toolkit for making all sorts of indie games, from vehicle simulators and combat games to arcadey or gloriously janky experiments.

It takes a little inspiration from Source 2, then imagines an editor where Hammer, Unreal Engine, Godot, and BeamNG's world editor all had a rather overcomplicated baby.

*So basically, it's nothing like Source 2...*

> [!IMPORTANT]
> OSE2 is at the concept stage. The editor, engine features, package formats, and tools described here are goals, not features you can use today. The plan will evolve as development gets underway.

## What OSE2 is for

OSE2 is envisioned as both a game platform and a simulation framework, with modders and the people making games at its heart. The goal is not to do everything differently, but to offer a distinctive, flexible way to build games and extend them with mods.

The engine should provide a broad set of building blocks. Mods could add systems on top of those foundations—such as a reusable combat system—and a game could combine that mod with its own content and rules. That should make it possible to build far beyond the features included in the engine itself.

OSE2 should be useful for all kinds of independent projects, not just one genre. It is not intended to become a Roblox-style platform: no microtransactions, payment-driven features, or overly gamified systems. Creators should remain free to build their own games.

## The editor

The editor is meant to be a big part of the experience: a place to make mods, edit maps, write scripts, manage projects, and test changes without constantly switching tools.

The long-term plan is to have different editor modes—such as mapping, modding, and game creation—with tools tailored to each job. A prominent Play button would launch the current map, mod, or game for testing inside OSE2.

Some planned editor ideas:

- **World editing:** terrain, roads, object placement, lighting, and physics setup.
- **Live Mode:** make a limited set of changes while the game is running, such as adjusting physics; switch it off to access the full set of editing tools.
- **Visual tools:** MML scripting and terrain editing are key goals. Visual material and vehicle editors are possibilities for later.
- **Command menu:** a searchable, VS Code-style menu at the top of the editor, with built-in help as a possible future addition.
- **Data editing:** editor tools should make working with formats such as XML and CSV approachable without requiring creators to leave the editor.

OSE2 is meant to be deep and complicated, with a steep learning curve—but visual tools, context-specific modes, and useful search should help make particular jobs easier.

## Games, mods, and sharing

The planned `.ose2pack` and `.ose2mod` formats are ZIP-based packages that can contain things such as scripts, assets, and other data. A game pack should be usable as a game and editable as a project. Mods should be reusable building blocks: a game might use several mods, and one mod might depend on another.

Modding is intended to be extensive. Mods could add vehicles, tools, gameplay changes, standalone scripts, or collections of content and scripts. Players should also be able to save and share “dupes”—reusable setups they can spawn again—with optional MML scripts included.

MML is intended to be both approachable for beginners and useful to experienced creators. Scripts should only be able to do things the engine deliberately exposes, rather than having unrestricted access to the computer. MML is also used by Milk Toast Taco; see [What is MML?](../docs/what_is_mml.md).

An in-app mod browser is a long-term goal. It might connect to a universal Workshop shared with MTT, but that is still an idea rather than a settled plan. OSE2 and MTT should share a community and use MML; sharing content between them would be exciting if it proves practical, but is not guaranteed.

The included `sandbox.ose2pack` is envisioned as a Garry's Mod-style sandbox: a place to experiment, use a spawn menu, test content, and simply play around.

## Long-term goals

- **Multiplayer:** start with a modest number of players—around 5–10 would be a meaningful goal—and aim further ahead at LAN play, dedicated servers, and larger player counts.
- **Platforms:** focus on Windows first, with Linux as a possible later target.
- **Technology:** build OSE2 without relying on Bevy.

These are ambitions, not promises about what is currently implemented or when it will be available.

## License

OSE2 is identified as GPL v3. See the [GNU General Public License, version 3](https://www.gnu.org/licenses/gpl-3.0.html).
