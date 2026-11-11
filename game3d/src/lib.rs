//! `mtt_game3d` — Milk Toast Taco experimental 3D renderer.
//!
//! Proof-of-concept Bevy 3D window: one spinning cube on a ground plane
//! under a shadow-casting directional light + ambient fill. It proves the
//! 3D pipeline (meshes, materials, lights, shadows) works before any real
//! gameplay gets built on top of it.
//!
//! Launched from the `mtt_launcher` ("Play (Experimental 3D)" button,
//! which spawns the `mtt_game3d` binary), or directly via
//! `cargo run -p mtt_game3d`. `Esc` quits.
//!
//! [`run`] composes everything for the thin `src/main.rs` binary entry.
//!
//! The demo window pairs the spinning cube with three systems:
//! [`terrain`] (heightmap hills the sun + shadows prove out on),
//! [`player`] (a WASD walker glued to those hills with a follow camera),
//! and [`maps`] (the authored world both sample). [`editor`] opens an
//! in-game sculpt panel over the top of it all.

use bevy::light::GlobalAmbientLight;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use bevy_egui::EguiPlugin;

use editor::{EditorPlugin, EditorState};
use maps::MapsPlugin;
use player::PlayerPlugin;
use terrain::TerrainPlugin;
use world_terrain::{WorldTerrainPlugin, WorldTerrainSettings};

// The terrain + player + map + editor systems live in their own modules
// (config + height sources + mesher / walker + follow cam / authored map
// folders / sculpt panel), not inline here — they are meant to grow
// (smooth voxels, vehicles, editor tools, ...) without touching this file.
pub mod editor;
pub mod logging;
pub mod maps;
pub mod player;
pub mod terrain;
pub mod world_coords;
pub mod world_chunks;
pub mod world_terrain;

// How fast the demo cube spins (radians per second).
const SPIN_SPEED: f32 = 1.0;
// Sky-blue background (daylight `SkyBlue` #4196b8) so the window reads as
// day instead of apocalypse-black. Bevy renders `ClearColor` wherever no
// mesh covers the camera, so this one resource is the whole sky for now
// (a gradient skybox / sun disc can replace it later without touching
// anything else).
const SKY_BLUE: Color = Color::srgb(
    65.0 / 255.0,  // 0x41
    150.0 / 255.0, // 0x96
    184.0 / 255.0, // 0xB8
);


// Size of the demo cube (world units, 1x1x1).
const CUBE_SIZE: f32 = 1.5;
// Hover height of the demo cube: clears the default terrain peaks
// (`height_scale` 3.0) with room to spare.
const CUBE_HOVER_HEIGHT: f32 = 5.5;

// Marker on the demo cube so the spin system only turns that one mesh.
#[derive(Component)]
struct SpinningCube;

// Current spin angle of the demo cube (radians). Stored separately so the
// per-frame update can go through the tested `spin_step` helper below.
#[derive(Component)]
struct SpinAngle(f32);

// Advance a spin angle by `speed * dt`, wrapping back into 0..TAU so the
// value never grows without bound over long sessions. Pure (no Bevy) so
// it is unit-testable without opening a window.
fn spin_step(current: f32, speed: f32, dt: f32) -> f32 {
    (current + speed * dt) % std::f32::consts::TAU
}

// One-shot scene setup: shadow-casting sun, soft ambient fill, and the
// spinning cube landmark. The ground comes from the `TerrainPlugin`
// (heightmap hills) and the camera from the `PlayerPlugin` (follow cam) —
// the cube's shadow lands on real landscape, which is the lighting proof
// that matters.
fn setup_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    // Sun: warm directional light with shadow maps on (the cube's shadow
    // on the ground is the whole point of this demo).
    commands.spawn((
        DirectionalLight {
            illuminance: 3000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(6.0, 10.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    // Ambient fill so shadowed faces read instead of going pitch black.
    // (In Bevy 0.19 the scene-wide ambient is the `GlobalAmbientLight`
    // resource; per-camera `AmbientLight` components override it.)
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.6, 0.7, 1.0),
        brightness: 400.0,
        ..default()
    });
    // The star of the show: a warm-orange cube hovering over the hills.
    commands.spawn((
        SpinningCube,
        SpinAngle(0.0),
        Mesh3d(meshes.add(Cuboid::new(CUBE_SIZE, CUBE_SIZE, CUBE_SIZE))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.55, 0.15),
            ..default()
        })),
        Transform::from_xyz(0.0, CUBE_HOVER_HEIGHT, 0.0),
    ));
}

// Turn the demo cube a frame's worth of spin (frame-rate independent via
// the `Time` delta), reusing the tested `spin_step` helper.
fn spin_cube(time: Res<Time>, mut query: Query<(&mut Transform, &mut SpinAngle), With<SpinningCube>>) {
    for (mut transform, mut angle) in query.iter_mut() {
        angle.0 = spin_step(angle.0, SPIN_SPEED, time.delta_secs());
        transform.rotation = Quat::from_rotation_y(angle.0);
    }
}

// `Esc` walks a stack: captured mouse first, then the open editor, then
// quit (matches the 2D game's quit key). Click captures the mouse for
// first/third-person looking, so the first `Esc` always gives it back.
fn quit_on_esc(
    keys: Res<ButtonInput<KeyCode>>,
    mut exit: MessageWriter<AppExit>,
    mut editor: ResMut<EditorState>,
    mut cursors: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        if let Ok(mut cursor) = cursors.single_mut() {
            if cursor.grab_mode != CursorGrabMode::None {
                cursor.grab_mode = CursorGrabMode::None;
                cursor.visible = true;
                return;
            }
        }
        if editor.open {
            editor.open = false;
            editor.sculpting = false;
        } else {
            logging::note("lifecycle", "Game exit requested");
            exit.write(AppExit::Success);
        }
    }
}

// Entry point shared by the binary: 3D Bevy window (titled as the
// experimental renderer) + authored map + terrain land + walker + demo
// cube + spin + first/third-person cam + in-game sculpt editor +
// Esc-to-quit. `--map=<id>` picks the world, `WASD`/arrows walk
// (camera-relative), `Shift` sprints, `Space` jumps, click captures the
// mouse for looking, `V` flips first/third person, `E` sculpts, `T`
// regrows procedural land. Blocking — `main` is the only caller.
pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let log_path = logging::path();
    mtt_logging::install_panic_hook_at("Game3D", log_path.clone());
    logging::note("startup", "Experimental 3D game starting");
    let world_settings = match WorldTerrainSettings::from_args(&args) {
        Ok(settings) => settings,
        Err(error) => {
            logging::error("world", &format!("Invalid world terrain arguments: {error}"));
            WorldTerrainSettings::default()
        }
    };
    logging::note(
        "startup",
        &format!("Writing Markdown diagnostics to {}", log_path.display()),
    );
    App::new()
        .insert_resource(world_settings)
        .insert_resource(ClearColor(SKY_BLUE))
        .add_plugins(
            DefaultPlugins
                .set(bevy::log::LogPlugin {
                    custom_layer: |_| {
                        Some(Box::new(mtt_logging::MarkdownLogLayer::at_path(
                            "Game3D",
                            logging::LOG_PATH,
                        )))
                    },
                    ..default()
                })
                // 3D assets live in the repository-level assets folder.
                .set(bevy::asset::AssetPlugin {
                    file_path: "../assets".to_string(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Milk Toast Taco — Experimental 3D".to_string(),
                        ..default()
                    }),
                    ..default()
                }),
        )
        // Maps first: it inserts MapDef + TerrainConfig + TerrainHeights in
        // build(), before terrain/player startup systems run.
        .add_plugins((
            MapsPlugin,
            WorldTerrainPlugin,
            TerrainPlugin,
            PlayerPlugin,
        ))
        .add_plugins((EguiPlugin::default(), EditorPlugin))
        .add_systems(Startup, setup_scene)
        .add_systems(Update, (spin_cube, quit_on_esc))
        .add_systems(Startup, log_game_ready)
        .run();
}

fn log_game_ready() {
    logging::note("startup", "Game3D startup systems are ready");
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spin advances proportionally to speed * dt.
    #[test]
    fn spin_advances_with_speed_and_dt() {
        let got = spin_step(0.0, 1.0, 0.5);
        assert!((got - 0.5).abs() < 1e-6);
    }

    // Spin wraps at TAU instead of growing forever.
    #[test]
    fn spin_wraps_at_full_turn() {
        let tau = std::f32::consts::TAU;
        let got = spin_step(tau - 0.1, 1.0, 0.2);
        assert!(got >= 0.0 && got < tau);
        assert!((got - 0.1).abs() < 1e-6);
    }

    // Zero dt means no movement (paused frame stays put).
    #[test]
    fn spin_still_with_zero_dt() {
        assert!((spin_step(1.23, SPIN_SPEED, 0.0) - 1.23).abs() < 1e-6);
    }
}
