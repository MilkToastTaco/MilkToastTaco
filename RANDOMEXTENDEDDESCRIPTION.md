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