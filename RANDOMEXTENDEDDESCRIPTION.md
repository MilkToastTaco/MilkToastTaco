

# Welcome to the RANDOMEXTENDEDDESCRIPTION

otherwise known as **DAVE** (Not to be confused with the *crowbar killer snowman NPC* **DAVE** that inhabits MTTs sourcecode.)

This is just a kind of.. Braindump for MTT.

So plans for MIlk Toast Taco:

### Average Milk Toast Taco onboarding experience:

- Learn that MTT has a 1:1 scale map of australia. it takes you 40 real hours to cross.

- Install it (its probbably huge)

- Launch it

- Select Singleplayer -> Career mode

- wait 3 years for it to load

- load in. you are standing infront of a old caravan, in the middle of the bush.

- a snowman comes running out of nowhere, black suit and mask on, and begins beating the heck out of your snowman self with a rubber crowbar.

- you die

- the end.

Ooh there should also be random Road events.

Like Police pursuing sombody, you have to move over to let them pass.

Or an Ambulance flying through, you gotta clear out of the way.

Or a Car accident. Police, Ambos, etc on scene.

Or a slow moving vehicle (Tractor, Oversize load, etc)

Or road maintenence. Road works, detours, Verge mowing, verge spraying, pothole repairs, footpath repairs.

Or after severe weather, there could be trees/poles over the road, branches. Possibly electrical poles down, with live power. (Ability to report to authorities via your ingame phone? :O)

Oooh the player should also have diffrent values.

Like the normal ones, Health, Thirst, Energy, but also Tempreture (Too cold, energy drops fast, very very cold and you get hypothermia. If your too hot, energy drops, get very hot and you might pass out).

And you'd be able to buy thermal clothing, so you dont get as cold. Oh and things like Hot drinks etc should modertly heat you up?

Oh also, if you drink Coffee, you will become delusional. Because that is 100% realistic 😏

Oh yeah and like effects. like Delusional, Drunk, Poisened, etc. they might have diffrent modifiers of player properties too? (Like if your poisened, you will slowly lose health until death, unless you get an antidote maybe?)

Oh and NPCs should be able to call authorities. Like if they spot a player or another NPC that might be overheating (lol like a radiator?), they can call an ambulance. (Or if the player sees an NPC they can too?) (Or maybe just use a firstaid kit of they have one and its only a minor injury?)

And bassically everything in MTT should be configurable. The Options menu will be like a labrinth of endless options (Oooh maybe we should call it that? Instead of 'options menu' its 'da menu of endless options'! yesssss >:D)

**Googles Thoughts for 'Dirt Town' esque Terrain Deformation system thingy:**

Since you are using Rust + Bevy and already have chunking logic, your architecture maps directly onto Bevy’s Entity Component System (ECS) and AsyncComputeTaskPool.

1. Rust & Bevy Voxel Architecture

Instead of a 2D array of heights per chunk, each chunk entity should hold a flat 1D Vec (or fixed-size array like [Voxel; 32 * 32 * 32]) representing a 3D grid.

• Data Structure: Keep your voxel struct tiny (2 to 4 bytes) to stay cache-friendly. Store a density: i8 (or u8 / f16) and a material_id: u8.

• Meshing Crates: You do not need to write Marching Cubes or Surface Nets from scratch. Use the fast-surface-nets-rs or building-blocks ecosystem crates (specifically isosurface or block-mesh-rs). Surface Nets produces cleaner quads and handles sharp-ish edges better than standard Marching Cubes while being remarkably fast in Rust.

• Async Mesh Generation: When a bucket modifies voxels in a chunk, flag that chunk with a DirtyChunk component. Have a Bevy system spawn a task on AsyncComputeTaskPool to run Surface Nets on a cloned slice of the voxel data, then swap the Handle<Mesh> and physics collider on the main thread when finished.

• Scaling for Large Maps: Because you want massive maps, store chunks in a HashMap<IVec3, Entity> resource. Only keep active chunks near players or machinery in RAM, and serialize untouched or far-away modified chunks to disk (using bincode or zstd compression) so memory stays flat regardless of world size.

2. Physics & Collision (bevy_rapier3d or avian3d)

Most Bevy projects use Avian (formerly bevy_xpbd) or Rapier.

• Dynamic Colliders: When your async task finishes generating the new visual mesh vertices and indices, pass those exact arrays directly into Collider::trimesh(vertices, indices) in the same background task. Building trimesh BVH (Bounding Volume Hierarchy) trees is expensive, so doing it off the main thread prevents frame spikes while digging.

• Multi-Material Blending: Pass the material_id into your mesh vertex attributes (e.g., vertex colors or custom UV channels). Your Bevy PBR shader can use those weights to blend textures (dirt, clay, gravel, asphalt) seamlessly across the voxel surface without needing separate meshes per material.

3. Loose Soil Particles (GPU Compute vs. ECS)

Simulating thousands of loose dirt particles inside standard Bevy ECS entities with full Rapier/Avian rigid bodies will bottleneck your CPU quickly. You have two scalable paths:

• Option A: GPU Compute Shaders (wgpu / Bevy Render Graph): Write a WGSL compute shader that simulates 50,000+ soil particles using a Spatial Hash Grid on the GPU. Particles collide against a simplified SDF (Signed Distance Field) or depth buffer of your voxel terrain. This gives you true Dirt Town fluid-like slumping and spilling at 120+ FPS.

• Option B: Lightweight Custom CPU Grid (Simpler Prototype): If you want to avoid custom wgpu pipelines early on, skip physics engine rigid bodies for dirt. Store loose dirt particles in a flat Vec<SoilParticle> inside a single Bevy Resource. Run a parallel rayon loop (or ComputeTaskPool) using simple sphere-to-sphere repulsion and check collisions directly against your 3D voxel array (world_pos_to_voxel()). Render them all in one draw call using Bevy's instanced rendering.

4. Bucket Cutting & Soil Mechanics

To get that heavy, tactile excavation feel in Rust:

• Voxel Sampling Volume: Represent your excavator bucket's cutting edge as an Oriented Bounding Box (OBB) or a grid of sample points.

• Force Feedback: Every physics tick (FixedUpdate), query the voxels overlapping the cutting edge. Sum the hardness of those voxels and apply an opposing impulse (ExternalImpulse in Avian/Rapier) to the excavator arm/chassis.

• Spawning & Baking: Subtract density from the overlapped voxels, convert that delta into newly spawned SoilParticles inside the bucket's volume, and add their combined mass to the bucket's rigid body. Once particles settle outside the bucket (velocity.length_squared() < threshold), delete them and add their density back into the target chunk's voxel array.

Recommended Migration Order

1. Swap Heightmap for Voxels: Implement chunked 3D voxel arrays + fast-surface-nets-rs + async trimesh colliders using your existing heightmap noise function to populate the initial voxel densities.

2. Add Brush Digging: Create a simple sphere-subtraction tool on mouse click to verify async chunk remeshing and multi-chunk boundary updates (remembering to pad chunks by 1 voxel on each border so Surface Nets stitches seams seamlessly).

3. Add Particle Spawning & Baking: Implement the Vec<SoilParticle> resource with instanced rendering, spawning particles when density is removed and re-baking them when they stop moving.

---

I think we should take this in a few big steps.

With the first one just implementing and refining the actual terrain (Surface Nets?) and making the World Editor/existing systems work with that.

Then for stage 2, we work on the physics side (Which we currently have none of. Maybe Avian would be good?) and the whole particle/voxel sleeping system and stuff.

Then for stage 3 (which is kind of MTT general, not really specific to *this* system but this system kind of relies on it anyway), we work on implementing vehicles.

First cars i think, and we make it so that cars tires and weights will affect and deform terrain depending on mass/weight distrebution etc.

---

## Money + Companies n' stuff...

### Personal Finances

In MTT, every player has their own personal financial accounts, managed through the Wallet system.

Players can hold money in different bank accounts, transfer money between accounts, receive payments, take personal loans (where supported), and manage their personal finances.

Personal finances are kept separate from company finances.

### Companies

Players can establish their own companies in MTT.

Companies can consist of a single player or multiple players (particularly in eventual multiplayer).

Every company has its own independent **Company Balance**, which is separate from the personal finances of its owners and employees.

Creating a company requires an upfront **$500 registration fee**.

During registration, the player can also specify an initial company investment. This investment is transferred directly from one of the player's personal bank accounts into the newly created company's balance.

For example:

- Company registration fee: $500

- Initial investment: $10,000

- Total deducted from player's personal finances: $10,500

- Starting company balance: $10,000

The registration fee is non-refundable.

Companies can use their balance to purchase vehicles, machinery, equipment, property, hire employees, pay wages, purchase materials, and cover other business expenses.

### Company Ownership & Management

Companies can have one or multiple owners.

Depending on the company's ownership structure, owners may be able to:

- Invest additional personal money into the company.

- Withdraw available company profits.

- Purchase or sell ownership shares.

- Hire and dismiss employees.

- Appoint company directors and managers.

- Apply for company loans.

- Sell company-owned assets.

- Close down the company.

Company money belongs to the company itself, not directly to its owners.

Owners cannot simply withdraw money whenever they want if doing so would violate company financial obligations or leave the company unable to cover its expenses.

### Company Loans

Companies can apply for loans from banks.

These loans are generally tied to the company itself, **NOT** the personal finances of its owners.

Depending on the bank and loan agreement, loans can be either **Secured** or **Unsecured**.

**Unsecured Loans**

Unsecured loans do not require collateral.

If a company defaults on an unsecured loan, the bank cannot automatically repossess specific pledged assets, because no collateral was provided.

However, the company will still owe the outstanding debt, and the bank may pursue other permitted debt-recovery measures.

Unsecured loans have a maximum borrowing limit of $15,000, regardless of the bank. Individual banks may offer considerably lower limits.

**Secured Loans**

Secured loans require the company to pledge assets or property as collateral.

These assets act as security for the loan and can be repossessed and sold by the bank if the company defaults.

For example:

A company wants to purchase a $150,000 excavator.

The company applies for a $150,000 secured loan and pledges the excavator itself as collateral.

If the company subsequently defaults on the loan, the bank can repossess the excavator and sell it to recover the outstanding debt.

Different banks may have different loan limits, interest rates, repayment periods, and collateral requirements.

### Credit Ratings

Companies have their own independent credit ratings.

A company's credit rating represents its financial reliability and history of repaying debts.

Credit ratings can be affected by:

- Successfully repaying loans.

- Missing loan repayments.

- Defaulting on loans.

- Having collateral repossessed.

- Repeatedly accumulating unpaid debts.

- Maintaining a healthy financial position over time.

Banks use these ratings when evaluating loan applications.

Different banks have different **Credit Expectations**, meaning some banks are more willing to lend to companies with poor credit histories than others.

A company with a poor credit rating might still qualify for smaller loans, but banks will generally be hesitant to approve large loans.

### Company Bankruptcy & Insolvency

Companies in MTT can become financially insolvent and eventually go bankrupt.

A company is considered insolvent when it can no longer meet its financial obligations as they become due.

This can happen when a company:

- Runs out of available money.

- Cannot afford employee wages.

- Cannot make scheduled loan repayments.

- Accumulates more debt than it can realistically repay.

- Has insufficient income to cover its operating expenses.

**Financial Warnings**

Before a company reaches bankruptcy, it may receive financial warnings.

Banks may restrict further borrowing, suppliers may demand upfront payments, and employees may leave if wages cannot be paid.

Owners can attempt to save a struggling company by investing additional personal money, selling company assets, reducing expenses, or negotiating with creditors.

**Bankruptcy**

If a company cannot recover financially, bankruptcy proceedings may begin.

During bankruptcy:

- The company's operations may be suspended.

- Company-owned assets may be seized and liquidated.

- Secured creditors can claim their pledged collateral.

- Remaining available funds are distributed to creditors according to applicable debt priorities.

- Outstanding debts are handled according to the bankruptcy process.

Once the bankruptcy process is completed, the company is closed permanently.

Its company balance is cleared, its assets are liquidated, and its business registration is revoked.

**Personal Liability**

Company bankruptcy does not automatically make its owners personally responsible for company debts.

However, personal guarantees, fraudulent activity, or other exceptional circumstances may result in personal liability.

For example, if a player personally guarantees a company's $50,000 loan, they may become responsible for repaying that debt if the company defaults.

Company bankruptcy also damages the company's credit history, making future borrowing considerably more difficult.

### Company Closure

Companies can also be voluntarily closed by their owners.

Before closure, outstanding debts and financial obligations must be addressed.

Remaining company assets can be sold, and any remaining funds can be distributed to the owners according to their ownership shares.

A voluntarily closed company is different from a bankrupt company, as it does not necessarily indicate financial failure.

## Official MTT Modding Framework

MTT should have a dedicated modding/ directory inside the main repository.

This directory will contain the Official MTT Modding Framework, developed as its own subsystem alongside game3d/.

The framework should be developed independently of the game wherever possible. It should not depend directly on game3d/; instead, game3d/ will eventually integrate with and implement the runtime interfaces provided by the framework.

This allows the modding framework to be developed, tested, documented and improved separately from the game itself, while remaining part of the same MTT repository.

The framework should eventually provide:

    Mod loading and management: Installing, uninstalling, enabling, disabling and updating mods.
    Mod metadata and manifests: A standard format describing each mod, its version, author, contents and dependencies.
    Dependency management: Checking required dependencies, resolving compatible versions and determining mod load order.
    Asset support: Registering vehicles, machinery, buildings, maps, textures, sounds, objects and other game content.
    Configuration support: XML-based definitions for vehicles, engines, transmissions, economy, objects and other content.
    Scripting API: Lua scripting for custom gameplay, vehicle behaviour, jobs, businesses, interactions and other extensions.
    Mod validation: Tools to inspect mod packages, validate their manifests and definitions, and identify missing or incompatible content.
    Developer tools: Utilities for creating, testing, validating and packaging mods.

The framework should be capable of inspecting and validating mods without launching the game.
Example Mod Structure

An example MTT mod could use a directory structure like this:
MyFirstVehicle/
├── mod.xml
├── assets/
│   ├── vehicles/
│   │   └── truck.glb
│   └── textures/
├── definitions/
│   └── vehicle.xml
├── scripts/
│   └── vehicle.lua
└── README.md

A mod manifest (mod.xml) could contain information such as:

    Unique mod ID.
    Mod name and description.
    Author.
    Version.
    MTT compatibility requirements.
    Dependencies.
    Content definitions and entry points.

The exact manifest specification and supported content types should be established as the framework develops.
Development Independence

The modding/ subsystem should have its own documentation, tests, development roadmap and Rust crates where appropriate.

The game should consume the framework through defined interfaces rather than having modding functionality scattered throughout game3d/.

Eventually, the framework should support the wider MTT ecosystem, including official content, community mods, community plugins and external mod creation tools.
Suggested Development Roadmap

    Establish the mod directory and package specification.
    Implement XML metadata and manifest parsing.
    Implement mod validation.
    Implement dependency resolution and load ordering.
    Implement the mod registry and loading infrastructure.
    Add asset registration interfaces.
    Integrate the framework with game3d/.
    Add Lua scripting support.
    Develop mod management and creation tools.
    Prepare for community distribution through mttmods.com.

## MTT Installation Manager & Modular Installation

MTT should eventually use a modular installation system, allowing players to choose which parts of the MTT ecosystem they want installed.

Rather than requiring every player to download and install every available MTT component, the MTT installer and launcher should allow players to customise their installation.

This is particularly important as MTT grows to include large numbers of official and community mods, plugins, maps, tools and other downloadable content.
Custom Installation

During installation, players should be able to select individual components.

Possible installation options include:

    MTT Base Game: The core game files and essential assets. This is required.
    Official Modding Framework: The official mod loading infrastructure, APIs and dependency management systems.
    Recommended Community Plugins: Useful community-developed extensions and plugins.
    Official Mods: Additional content developed and maintained by Wilgul Studios.
    Recommended Community Mods: Community-created vehicles, machinery, buildings, maps, gameplay additions and other content.
    Mod Creation Tools: Official tools for creating, editing, validating and packaging MTT mods.
    Additional World Data: Optional regions, maps and other large world-content packages.
    Experimental Features: Optional experimental systems and unfinished content.

The exact categories and available components may change as MTT develops.
Installation Size Estimates

The installer should display the estimated download size and installed disk-space requirement for each component.

It should also calculate the total estimated installation size as the player selects or deselects components.

For example, a recommended community content package could be enormous — potentially 50 GB or more — so players should be able to see the storage requirements before installing it.

Download size and installed size should be displayed separately where they differ.

The installer should also check available disk space before beginning installation.
Changing an Installation Later

Players should not have to reinstall MTT to change their selected components.

The launcher should provide an Installation Manager where players can:

    Install additional components.
    Uninstall components they no longer want.
    Update individual components.
    Repair missing or corrupted files.
    View installed component versions.
    View the disk space used by each component.
    Change installation locations where supported.

The launcher should resolve dependencies automatically. For example, installing an official mod that requires the Official Modding Framework should also install that framework if it is not already present.

Required components should not be accidentally removed while other installed components depend on them.
Package Registry

MTT should eventually have a package registry describing all available installable components.

A possible repository structure:
MilkToastTaco/
├── launcher/
├── game/
├── game3d/
├── modding/
├── installer/
├── package_registry/
│   ├── schemas/
│   ├── official/
│   ├── community/
│   └── manifests/
└── docs/

The package registry should contain machine-readable manifests describing each component.

For example:
<?xml version="1.0" encoding="UTF-8"?>
<package>
    <id>mtt.official.modding</id>
    <name>Official Modding Framework</name>
    <version>1.0.0</version>

    <size>
        <download>850MB</download>
        <installed>2.4GB</installed>
    </size>

    <dependencies>
        <package>mtt.base</package>
    </dependencies>
</package>

These values are illustrative. Actual package sizes, versions and dependencies will be determined when the components exist.

The launcher should read package manifests to determine what is available, what is already installed, what needs updating and which dependencies are required.
Separate Game Files & User Data

The game installation should be kept separate from player-owned content and user data.

For example:
MTT/
├── game/
├── framework/
├── official_mods/
└── tools/

MTT_UserData/
├── mods/
├── plugins/
├── worlds/
├── profiles/
└── cache/

This separation should help prevent game updates, repairs or reinstalls from accidentally deleting a player's installed community mods, custom worlds or profiles.

The system could eventually support multiple MTT installations sharing the same user mod library, where compatible.
The Launcher as the MTT Ecosystem Manager

The MTT launcher should eventually become the central application for managing the entire MTT ecosystem.

Potential launcher sections include:

    Game Launcher: Launch MTT and select available game modes or experimental versions.
    Installation Manager: Install, uninstall, repair and update MTT components.
    Mod Browser: Browse, download, install and manage community mods.
    Plugin Browser: Discover and manage community plugins.
    World Manager: Download, manage and remove additional regions and maps.
    Mod Creator: Open the official MTT mod creation tools.
    Update Manager: View and manage updates for individual components.
    Storage Manager: See how much disk space MTT, its components, mods, plugins and worlds are using.

The launcher and package registry should make it possible for players to build an MTT installation suited to their available hardware and storage.

A player with limited storage should be able to install only the base game and a few selected additions, while a player with several terabytes available could install a much larger collection of official and community content.

The overall goal is for MTT to be a modular platform: players choose which parts of the wider MTT ecosystem they want, and can change those choices whenever they like.





## Maps & The MTT World:

Maps in Milk Toast Taco are the world. A map is not necessarily a predefined rectangle with a fixed number of chunks. Instead, an MTT world can expand as the player explores it.

A newly created world may initially contain only a relatively small explored area. As the player travels towards the edges of the known world, MTT generates additional terrain and environment around them. Over a long playthrough, a world could grow from a small starting region into an enormous region containing thousands or potentially tens of thousands of square kilometres.

The world should feel continuous and geographically coherent rather than like a collection of disconnected Minecraft-style biomes. Natural environments should transition gradually based on factors such as elevation, climate, terrain, water and biome rules.

### **Procedural World Generation**

MTT should procedurally generate the natural world as it is explored.

Generated environments could include:

- Large forests and varied vegetation.
- Mountain ranges, hills, valleys and plains.
- Rivers, lakes, wetlands and coastlines.
- Grasslands, deserts and other climate regions.
- Natural rock formations, cliffs and other geographical features.
- Other environmental details needed to make the world feel believable and varied.

World generation should be deterministic. Each world has a seed, and the same world coordinates should produce the same generated environment when revisited or regenerated. This allows chunks to be unloaded to save memory and recreated later without changing the underlying world.

Generation should create convincing geographical relationships and gradual environmental transitions, rather than abruptly switching between isolated, simplistic biome types.

### **Handcrafted Content & The World Editor**

Procedural generation should work alongside handcrafted content.

Not everything in the world needs to be generated. World creators should be able to use the MTT World Editor to create and place handcrafted content such as:

- Towns and cities.
- Roads, highways and railway networks.
- Airports, ports and industrial facilities.
- Buildings, infrastructure and landmarks.
- Other deliberately designed locations and environments.

Handcrafted content should exist in the same world as procedurally generated terrain and natural environments. A creator should be able to generate a mountain range, build a town in a valley, place roads through the surrounding landscape and add infrastructure without needing a separate map system.

### **A Persistent, Editable World**

The world should be permanently editable.

Players should be able to modify the world through normal gameplay or through the World Editor. Both methods should use the same underlying world modification and persistence systems.

Examples of player changes include:

- Placing, moving and removing objects.
- Building roads, driveways, fences, workshops and other structures.
- Cutting down trees and clearing vegetation.
- Planting trees and adding other objects.
- Digging, excavating, flattening and otherwise modifying terrain.
- Constructing facilities and changing the surrounding environment.

Changes made through gameplay must persist in exactly the same way as equivalent changes made through the World Editor. For example, a tree placed manually by a player and a tree placed in the editor should both become persistent world objects.

The generated environment should act as the baseline, while player and editor changes are saved as persistent modifications to that baseline. When a chunk is loaded again, MTT should recreate its deterministic generated environment and apply the saved modifications, including object placements, object removals and terrain changes.

Generated objects should have stable identities so that saved changes continue to refer to the correct objects when a chunk is regenerated. World-generation versions and migration strategies should also be considered so that updates do not unexpectedly invalidate existing worlds.

### **Three-Dimensional Cubic Chunks**

MTT worlds should use a genuinely three-dimensional chunk grid.

Each standard MTT chunk is approximately **1 km × 1 km × 1 km** (1,000 metres on each axis). Chunks are arranged along the X, Y and Z axes, rather than each horizontal chunk extending through the entire height and depth of the world.

This means a world is divided into cubic spatial regions. Chunks can exist above and below other chunks, allowing the world to extend a very long way vertically as well as horizontally.

For example, chunk coordinates identify a chunk in all three dimensions:

- `(0, 0, 0)`
- `(0, 1, 0)`
- `(0, 2, 0)`
- `(1, 0, 0)`
- `(1, 1, 0)`
- `(0, 0, 1)`

The cubic chunk system is a spatial organisation and streaming system. It does **not** mean that all terrain must be made from visible cubes or block-based voxels. MTT should retain the freedom to use continuous terrain meshes, heightfields, procedural geometry and other suitable representations within its chunks. The final terrain technology and any specialised representation for caves, overhangs or fully destructible terrain can be decided as those systems are developed.

Three-dimensional chunking should allow MTT to load and unload underground, surface and elevated areas independently, rather than requiring an entire vertical column to be loaded whenever one part of it is needed.

### **World Streaming, Exploration & Limits**

Chunks should be generated and loaded when needed, based on player locations and other relevant activity. Chunks that are no longer needed can be unloaded from memory.

Generated, explored, loaded and modified chunks should be treated as distinct concepts:

- **Generated:** The environment for the chunk has been created from the world seed and generation rules.
- **Explored:** The player has visited or meaningfully discovered the area.
- **Loaded:** The chunk is currently active in memory for rendering, gameplay or simulation.
- **Modified:** The chunk contains persistent changes that must be saved.

Unloading a chunk must not delete its persistent modifications. Unmodified procedural content can be regenerated from the seed, while saved changes must be reapplied.

Although the world can expand as the player explores, MTT should support configurable maximum world limits. These limits could be based on total generated or explored area, maximum chunk count, or other storage and performance considerations. This prevents a world from growing without practical bounds and consuming unlimited disk space.

The maximum should be a world policy or configuration setting rather than a fundamental restriction built into the chunk-coordinate system. This leaves room for larger worlds in the future without requiring the entire world architecture to be redesigned.

The engine should also avoid keeping every generated chunk in memory. Only chunks needed for nearby players, vehicles, machinery, rendering or simulation should be active. Far-away chunks should be unloaded, with persistent modifications stored on disk.

### **World Storage & Save Separation**

Worlds should be saved to the user's `AppData\\Roaming\\MilkToastTaco\\maps\\` directory.

A map contains its world definition, generation seed and settings, terrain, handcrafted content, generated-world modification data and persistent world objects such as roads, trees and buildings.

A map does **not** contain player career progress, company finances, inventory or other save-specific information. Those belong to the relevant game save.

The exact on-disk chunk format and division between generated data, cached data and persistent modifications can be established as the world-generation and persistence systems are implemented.


















## Milk Toast Taco Multiplayer:

Milk Toast Taco multiplayer will be located under `game3d/src/networking/`, and it will use a *server-authoritative* architecture.
As part of the First Stage of MTT Multiplayer, it will be *LAN Only* (So local network multiplayer only...)

And so the workflow should go like this:
1. Player opens the MTT Launcher, and selects under the 'Tools' section, to 'Launch Multiplayer Dedicated Server'.
2. This will then open the **Milk Toast Taco Dedicated Server** Tool. In this tool, they will be able to configure things about their server (server name, max players, etc), and then click 'Start Server'.
3. Once the server is running, the Dedicated Server tool will show current players, their names, current server load, server performance, and other handy stats.
4. For a player to connect, they can open the MTT Launcher, and there will be a new play option for 'Play Multiplayer'. If they click this, it will show them a list of avalible local MTT Servers on there Local network.
5. They can then select the server they would like to join and click 'Join'.
6. They will load into `game3d/` and they will be able to see the other players, and they are officially in Multiplayer!