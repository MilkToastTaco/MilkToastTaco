<p align="center">
  <a href="#"><img height="300" alt="New MTT Banner" src="https://github.com/user-attachments/assets/115a990a-66ea-4a75-bbb4-bef63827d9e1" /></a>
</p>

<p align="center">
  <a href="#"><img width="250" alt="No Pull Requests will be accepted at this time." src="https://github.com/user-attachments/assets/a197dfe8-66b0-4bc6-96e2-1febaf3342e9" /></a>
</p>

<h1 align="center">Milk Toast Taco</h1>

<p align="center">
  <em>A simulation game where you do whatever your heart desires.</em>
</p>

> [!WARNING]
> **Milk Toast Taco is currently undergoing a major Rust rewrite.** Things will be broken, moved or missing while this happens.

Welcome to Milk Toast Taco! I honestly don't know how you found this... but you're obviously here, so you might as well find out what it is. :D

**Jump to:** [What is MTT?](#what-is-milk-toast-taco) · [Install](#install-windows) · [Roadmap](#roadmap) · [Contributing](#contributing) · [Story](#the-story) · [License](#license)

---

> [!IMPORTANT]
> **Milk Toast Taco is source-available, not open source.**
>
> The source code is publicly available for viewing, studying, and permitted development purposes. However, its use, modification, and redistribution are subject to the terms of the [Milk Toast Taco Source-Available License](LICENSE.md), which is included in this repository.
>
> Please read `LICENSE.md` before using or redistributing any part of this project.
>
> Note that user-created mods are somewhat exempt from this license. You are free to publish mods for MTT under any license you choose.
> Read the full user-created content terms [here](https://github.com/MilkToastTaco/MilkToastTaco?tab=License-1-ov-file#5-community-mods-and-user-created-content).
>
> **Publicly readable does not mean unrestricted use.**

## What is Milk Toast Taco?

Milk Toast Taco (MTT) is a **simulation game**. I haven't nailed down all the details yet, but think along the lines of [Rigs of Rods](https://github.com/RigsOfRods/rigs-of-rods) in terms of sandbox freedom and simulation depth.

I don't really have a hard goal like "done by X date". The aim isn't to beat Farming Simulator 22 or any big-budget Triple A title. It's to be **good enough at a lot of things** that it's fun to play and you can do whatever you like in it, and to make it easy for the community to bend, mod and build on.


## Current Status
**⏸️ 2D** - `Development Paused` *(This is the most complete instance of Milk Toast Taco currently, with 3D following closely behind.)*

**🚩 3D** - `Under Active Development`

## Roadmap

There's no formal roadmap, but [FEATURE_IDEAS.md](FEATURE_IDEAS.md) lists low priority, high priority and long-term ideas.

Got an idea? [Open an issue](https://github.com/FunnyTom777/MilkToastTaco/issues/new) with the `Feature Suggestion` label and I might add it to the list. Reading feature ideas I hadn't thought of is one of my favourite pastimes. :D

## Install (Windows)

> [!NOTE]
> This guide is for **Windows only**. On Mac or Linux you'll have to work it out yourself... for now.

### Option A: Download a ready-to-play release (when available)

If a Windows ZIP is available in GitHub Releases, download and extract it, then
double-click `mtt-launcher.exe`. Keep the extracted files together. You do not
need Rust or any development tools to play.

### Option B: Build from the source ZIP (no Git needed)

1. At the top of this page, click the big green **Code** button.

   <a href="#"><img width="586" alt="The green Code button" src="https://github.com/user-attachments/assets/443f9e5e-37e4-483b-8061-1ae7b51591f6" /></a>

2. At the bottom of the dropdown, click **Download ZIP**.

   <a href="#"><img width="515" alt="Download ZIP option" src="https://github.com/user-attachments/assets/fdbe6fb8-83ad-4eb4-a098-db6a039768e4" /></a>

3. Save it somewhere you'll remember (Desktop or Documents is fine). It'll be named something like `MilkToastTaco-main.zip`.
4. In File Explorer, right-click the ZIP and choose **Extract All**, then open the new folder.
5. Right-click an empty space inside the folder and choose **Open in Terminal**.

   <a href="#"><img width="340" alt="Open in Terminal" src="https://github.com/user-attachments/assets/be93958b-20d6-417c-9ae6-729bc9bd85ee" /></a>

6. Build it (this downloads dependencies and can take a while):

   ```text
   cargo build
   ```

7. Run it:

   ```text
   cargo run
   ```

The MTT launcher should pop up. **You're all done! 🎉**

**You'll need:** [Rust](https://rustup.rs/). Check if you already have it by running `cargo --version` in a terminal.

### Option C: Git

```text
git clone https://github.com/FunnyTom777/MilkToastTaco.git
cd MilkToastTaco
cargo run
```

Maintainers preparing a Windows release can follow the
[release-folder build guide](docs/windows_release_build.md).

### Something went wrong?

- `cargo` isn't recognised: close and reopen your terminal after installing Rust.
- Build errors: [open an issue](https://github.com/FunnyTom777/MilkToastTaco/issues/new) and include the full error text.

## Contributing

**No pull requests are being accepted at this time**, but issues are very welcome:

- 💡 **Feature ideas:** use the `Feature Suggestion` label
- 🎨 **Art style thoughts:** open an issue and tell me what you think
- 🐛 **Bugs:** open an issue with what happened and what you expected

I have zero experience running a public repository, so be patient with me. 🤣


## The Story

<details>
<summary><strong>Click to read how a farming game and a shopping trip led to MTT</strong></summary>

<p align="center">
  <img width="400" alt="MTT story time banner" src="https://github.com/user-attachments/assets/7e1952cf-27da-428d-a6b5-4c596406f726" />
</p>

Let's rewind 3 years.

I was driving into town to get takeout for dinner and thinking about games (my two favourite things: food and games 🤣). Specifically my all-time favourite, **Farming Simulator 22**. The funny part: I don't even like farming.

I pre-ordered the Xbox One version the moment I heard about it, played it for about a week, and it was fun, but farming was all it was. Then it sat in a drawer under my Xbox for a few weeks.

Until one day a YouTube video came up about Farming Simulator. "Boring farming video, skip." Then I realised they were doing... public works? Dump trucks! Excavators! Replacing pipes and traffic lights! I figured they'd got the title wrong, but the description said Farming Simulator 22, with a link to the Giants website. Confused doesn't cover it.

A few days later I dug the game out of the drawer and found "Downloadable Content" on the main menu. (Giants, why couldn't you just call it *mods*?)

Long story short: today I still play FS22 almost daily with about **1,200 mods** installed. I don't even mind that the weird mods from random websites crash the game every few hours. At least I know the crashes are my own doing.

Then FS25 was announced and I was so excited I stuck a sticky note with the release date on my bedroom door. I got it shortly after release (pre-orders always show up late anyway) and played it for a few hours. My verdict: FS22 is about 900% better. On my *very* expensive laptop, FS25 with no mods ran at roughly 30 FPS, which my Xbox One manages on FS22 with 1,200 mods. And the NPCs? I'm pretty sure Giants watched 30 psychological horror movies before designing them.

I got past the performance and the creepy NPCs eventually and started reinstalling my usual mods as they came out, only to find the game lagging with just a few installed.

...I'm getting carried away, aren't I?

The takeaway: FS22 is great, and it wouldn't be the game it is without its **community**. The mod makers, often working for nothing, are why it didn't stay in my drawer. That's the spirit I want for MTT.

**And the name?** Back to driving around town. I think I was working out what to buy at Woolies for the next day: *Milk* for drinks, *Toast* for breakfast, and *Tacos* if it's Taco Tuesday. That's roughly where Milk Toast Taco came from, at least as I remember it.

</details>

## License

Milk Toast Taco is source-available under the custom terms in [LICENSE.md](LICENSE.md); it is **not open source under the OSI definition**. You may view and study the project, but reuse, redistribution, and commercial exploitation of MTT's code and original assets are restricted unless the relevant copyright holder gives permission.

The license allows independent community mods under their creators' chosen terms, but that does not grant rights to reuse MTT's code or original assets. Third-party components may have separate licenses. Read [LICENSE.md](LICENSE.md) for the full terms.

© 2026 FunnyTom777 and the respective contributors. All rights reserved.
