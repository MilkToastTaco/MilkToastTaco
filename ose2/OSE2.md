<p align="center">
    <img src="../assets/OSE2/repo/ose2_logo2.png" width="300">
</p>

# Open Source Engine 2
**The Open Source Engine 2** (Or **OSE2**) is a Game engine, loosly inspired by the likes of **Valve**'s [Source 2 Engine](https://en.wikipedia.org/wiki/Source_2) but with many additions.

*So bassically its nothing like Source 2...*


**License:** [GPL v3](LICENSE)


## Technical
**OSE2** uses **Rust**, alongwith the [*wgpu*](https://wgpu.rs/) and [*egui*](https://www.egui.rs/) libraries to name a few.   
**OSE2** is also designed to be as **Data Driven** as possible, using **XML** and **CSV** extensivly.

Game and mod scripting is done entirely by `.mml` scripts. For more information on `.mml` scripts, go [here](../docs/what_is_mml.md).


> [!NOTE]
> OSE2 by itself is **NOT** a game. You *Must* install a `.ose2pack` (Game) in order to play. By default, a `sandbox.ose2pack` is included.

To launch or edit a game in **OSE2**, simply place your games `.ose2pack` file into your **OSE2**s installation locations `pack/` folder. 

> [!NOTE]
> If you have more than 1 `.ose2pack` file in your `pack/` directory, OSE2 will ask you which game to launch on startup.


You can also install **OSE 2 Mods**, by placing compatible `.ose2mod` files into your OSE installations `mods/` folder.   
A OSE2 Game can depend on cirtain mods, Mods can also depend on other mods. Mods *can not* depend on *games*.




## Stuff for me:
- OSE2 should NOT rely on **Bevy**!