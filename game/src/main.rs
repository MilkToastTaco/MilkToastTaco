#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
//! mtt_game egui UI — launched from `launcher/` after save selection.
//!
//! Sidebar-navigated layout (same dark chrome as the launcher):
//! slim session bar on top, fixed left nav rail, contextual right
//! details panel, dynamic center, status bar at the bottom.
//!
//! Views: Dashboard home, **Vehicle Configurator** (lineup / showcase /
//! workshop), plus Garage + Drive placeholders so the rail stays stable
//! while those bays are built. Configurator selections are preview-only
//! for now (no economy/save wiring yet); "Spawn test" proves the chosen
//! base vehicle spawns in the sim.

use eframe::egui;
use mtt_game::gameplay::vehicle_system::{
    vehicle_parts::PART_TYPES, vehicle_system::VehicleSystem,
};
use mtt_game::renderer as renderer_sys;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

// F1 command-console overlay (draggable egui window + input line).
mod console;
use console::DevConsole;

// Blocks shown as configurable options. Subset of PART_TYPES that players
// actually shop for; engine internals (starter/crankshaft/...) stay under
// the engine report instead of cluttering the picker list.
const CONFIGURABLE_BLOCKS: &[&str] = &[
    "engine",
    "transmission",
    "turbo",
    "drivetrain",
    "differential",
    "wheels",
    "tires",
    "suspension",
    "steering",
    "brakes",
    "fuel",
    "electrical",
];

#[derive(Debug, Clone, PartialEq)]
struct LaunchInfo {
    mode: String,
    profile_id: Option<u8>,
    save_slot: Option<u8>,
    /// `--windowed` skips fullscreen (dev convenience; default is fullscreen).
    windowed: bool,
}

impl LaunchInfo {
    fn from_args() -> Self {
        let mut mode = "career".to_string();
        let mut profile_id = None;
        let mut save_slot = None;
        let mut windowed = false;
        for arg in std::env::args().skip(1) {
            if let Some(v) = arg.strip_prefix("--mode=") {
                if !v.trim().is_empty() {
                    mode = v.trim().to_string();
                }
            } else if let Some(v) = arg.strip_prefix("--profile=") {
                if let Ok(id) = v.trim().parse::<u8>() {
                    profile_id = Some(id);
                }
            } else if let Some(v) = arg.strip_prefix("--save=") {
                if let Ok(slot) = v.trim().parse::<u8>() {
                    save_slot = Some(slot);
                }
            } else if arg == "--windowed" {
                windowed = true;
            }
        }
        Self {
            mode,
            profile_id,
            save_slot,
            windowed,
        }
    }

    fn subtitle(&self) -> String {
        match (self.profile_id, self.save_slot) {
            (Some(pid), Some(slot)) => {
                format!("{} · profile #{} · save {}", self.mode, pid, slot)
            }
            (Some(pid), None) => format!("{} · profile #{}", self.mode, pid),
            _ => format!("{} (no save selected)", self.mode),
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum GameView {
    MainMenu,
    VehicleConfigurator,
    Garage,
    Drive,
}

struct GameApp {
    launch: LaunchInfo,
    view: GameView,
    status_message: String,
    /// Current fullscreen state (starts fullscreen unless `--windowed`).
    /// Toggled with F11 or the session-bar button.
    fullscreen: bool,
    /// Startup `with_fullscreen(true)` only half-applies on some systems
    /// (borderless chrome at windowed size), and a single first-frame
    /// command can get lost while the window isn't ready/focused yet.
    /// So the fullscreen command is re-sent while this counts down to
    /// zero (with forced repaints so the frames actually happen).
    pending_startup_fullscreen_frames: u8,
    // --- vehicle system + configurator state ---
    system: VehicleSystem,
    defs: Vec<serde_json::Value>,
    filter_text: String,
    family_filter: String,
    selected_def: Option<String>,
    /// Chosen option parts per block for the currently selected vehicle.
    /// `block -> part key` ("stock" = fitted-from-def, i.e. no override).
    chosen: HashMap<String, String>,
    spawn_report: String,
    /// Set once the launcher has been re-spawned so `update` can close
    /// the game window on the next frame.
    pending_quit: bool,
    /// F1 command-console overlay (draggable window + input line;
    /// a future command system plugs into it via `set_external_handler`).
    console: DevConsole,
    /// Last "Test Renderer" launch note (also mirrored to `status_message`).
    /// Stays separate so the Drive bay can show it after navigation.
    renderer_status: String,
    /// Vehicle preview art: resolved once at startup
    /// (`game/assets/2D/vehicles_full/`), decoded on demand and cached
    /// per def id. `None` = art dir missing (previews show a text note).
    preview_dir: Option<PathBuf>,
    /// `def id -> (texture, art file)`. No path = placeholder fallback.
    vehicle_textures: HashMap<String, (egui::TextureHandle, Option<PathBuf>)>,
    placeholder_texture: Option<egui::TextureHandle>,
}

/// Locate the game root (the dir containing main_config.xml + saves/).
/// Mirrors the launcher's discovery so the game finds its sibling
/// `launcher/` binaries no matter the working directory.
fn game_root() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(root) = find_game_root(&cwd) {
            return root;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(root) = find_game_root(dir) {
                return root;
            }
        }
    }
    // Compile-time fallback: CARGO_MANIFEST_DIR is <root>/game.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(parent) = manifest.parent() {
        return parent.to_path_buf();
    }
    PathBuf::from(".")
}

fn find_game_root(start: &Path) -> Option<PathBuf> {
    let mut cur = start.to_path_buf();
    loop {
        if cur.join("main_config.xml").is_file() {
            return Some(cur);
        }
        if cur.join("saves").is_dir() && cur.join("game").is_dir() {
            return Some(cur);
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

/// Locate the launcher executable so "Quit to launcher" can hand back.
fn find_launcher_binary() -> Option<PathBuf> {
    #[cfg(windows)]
    const EXE: &str = "mtt_launcher.exe";
    #[cfg(not(windows))]
    const EXE: &str = "mtt_launcher";
    let root = game_root();
    for rel in [
        format!("launcher/target/debug/{}", EXE),
        format!("launcher/target/release/{}", EXE),
    ] {
        let candidate = root.join(&rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Vehicle preview art (`game/assets/2D/vehicles_full/`).
//
// Resolution order per vehicle:
// 1. explicit `image="..."` attr from the def (`list_defs` -> "image"): a
//    path relative to the preview dir, or a bare stem to search for.
// 2. filename auto-match: first PNG whose stem contains the normalized
//    def id (e.g. def `hummer_h3_2006` -> `hummer_h3_2006_stock.png`).
// 3. the `no_image_placeholder_image1.png` fallback (or any
//    `*placeholder*.png` in the tree).
// New art = new files, no code changes; vehicles without art show the
// placeholder so the lineup never breaks.
// ---------------------------------------------------------------------------

/// Supported preview image extensions (checked in this order).
const PREVIEW_EXTS: &[&str] = &["png", "jpg", "jpeg"];

/// Locate `game/assets/2D/vehicles_full/` (tries `2D` then `2d` since the
/// folder has been referenced both ways). `None` = not found.
fn vehicle_preview_dir() -> Option<PathBuf> {
    let root = game_root();
    for seg in ["2D", "2d"] {
        let dir = root
            .join("game")
            .join("assets")
            .join(seg)
            .join("vehicles_full");
        if dir.is_dir() {
            return Some(dir);
        }
    }
    None
}

/// Normalize an id/stem for fuzzy matching: lowercase, `-` -> `_`.
fn normalize_vehicle_key(s: &str) -> String {
    s.trim().to_lowercase().replace('-', "_")
}

/// Recursively collect image files under `dir` (sorted by path for
/// deterministic picks).
fn collect_preview_images(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = match std::fs::read_dir(&d) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| PREVIEW_EXTS.contains(&e.to_lowercase().as_str()))
                    .unwrap_or(false)
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Resolve the explicit `image="..."` attr: a relative path under the
/// preview dir first, then a bare-stem search (`image="foo"` matches
/// `toyota/foo_stock.png`), with or without extension.
fn resolve_explicit_image(dir: &Path, attr: &str) -> Option<PathBuf> {
    let attr = attr.trim().replace('\\', "/");
    if attr.is_empty() {
        return None;
    }
    // Direct relative path (with extension).
    let direct = dir.join(&attr);
    if direct.is_file() {
        return Some(direct);
    }
    // Extensionless relative path: try each supported extension.
    if !attr.contains('.') {
        for ext in PREVIEW_EXTS {
            let with_ext = dir.join(format!("{attr}.{ext}"));
            if with_ext.is_file() {
                return Some(with_ext);
            }
        }
    }
    // Bare stem (no directory part): search the whole art tree.
    let stem = normalize_vehicle_key(
        Path::new(&attr)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&attr),
    );
    if stem.is_empty() {
        return None;
    }
    let mut hits: Vec<PathBuf> = collect_preview_images(dir)
        .into_iter()
        .filter(|p| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .map(|s| normalize_vehicle_key(s).contains(&stem))
                .unwrap_or(false)
        })
        .collect();
    hits.sort_by_key(|p| p.to_string_lossy().len());
    hits.into_iter().next()
}

/// Auto-match by def id: exact stem == id, then stem starts with id, then
/// stem contains id (each tier picks the shortest path = least-specific
/// variant, e.g. `_stock1` over `_offroad_spec_extreme1`).
fn find_vehicle_image_path(dir: &Path, def_id: &str, _family: &str) -> Option<PathBuf> {
    let want = normalize_vehicle_key(def_id);
    if want.is_empty() {
        return None;
    }
    let images = collect_preview_images(dir);
    let stem_of = |p: &PathBuf| {
        p.file_stem()
            .and_then(|s| s.to_str())
            .map(normalize_vehicle_key)
            .unwrap_or_default()
    };
    for tier in 0..3 {
        let mut hits: Vec<&PathBuf> = images
            .iter()
            .filter(|p| {
                let stem = stem_of(p);
                match tier {
                    0 => stem == want,
                    1 => stem.starts_with(&want),
                    _ => stem.contains(&want),
                }
            })
            .collect();
        if !hits.is_empty() {
            hits.sort_by_key(|p| p.to_string_lossy().len());
            return Some((*hits[0]).clone());
        }
    }
    None
}

/// Placeholder art: the checked-in `no_image_placeholder_image1.png`,
/// else any `*placeholder*.png` in the tree.
fn placeholder_image_path(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join("no_image_placeholder_image1.png");
    if direct.is_file() {
        return Some(direct);
    }
    let mut hits: Vec<PathBuf> = collect_preview_images(dir)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_lowercase().contains("placeholder"))
                .unwrap_or(false)
        })
        .collect();
    hits.sort();
    hits.into_iter().next()
}

/// Decode an image file into an egui texture. `tex_name` must be unique
/// per file (egui caches by name; reusing one name would show stale art).
fn load_preview_texture(
    ctx: &egui::Context,
    tex_name: &str,
    path: &Path,
) -> Option<egui::TextureHandle> {
    let img = image::open(path).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    if size[0] == 0 || size[1] == 0 {
        return None;
    }
    let color =
        egui::ColorImage::from_rgba_unmultiplied(size, img.as_flat_samples().as_slice());
    Some(ctx.load_texture(tex_name, color, egui::TextureOptions::LINEAR))
}

impl GameApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // Global 15% UI scale-up for readability (fonts, widgets,
        // hit-boxes). Window + rail widths below are bumped to match.
        cc.egui_ctx.set_pixels_per_point(1.15);
        let system = VehicleSystem::new();
        let defs = system.list_defs(None, None);
        let status = if defs.is_empty() {
            "Vehicle data not found — check data/vehicles/.".to_string()
        } else {
            format!("Loaded {} vehicle(s) from data/.", defs.len())
        };
        let selected_def = defs
            .first()
            .and_then(|d| d["id"].as_str())
            .map(|s| s.to_string());
        let launch = LaunchInfo::from_args();
        let fullscreen = !launch.windowed;
        Self {
            launch,
            view: GameView::MainMenu,
            status_message: status,
            fullscreen,
            // Windowed starts need no fix-up; fullscreen starts get the
            // repeated command in `update` (~0.5s worth of frames).
            pending_startup_fullscreen_frames: if fullscreen { 30 } else { 0 },
            system,
            defs,
            filter_text: String::new(),
            family_filter: String::new(),
            selected_def,
            chosen: HashMap::new(),
            spawn_report: String::new(),
            pending_quit: false,
            console: DevConsole::new(),
            renderer_status: String::new(),
            preview_dir: vehicle_preview_dir(),
            vehicle_textures: HashMap::new(),
            placeholder_texture: None,
        }
    }

    fn str_field(v: &serde_json::Value, key: &str) -> String {
        v.get(key)
            .map(|x| {
                if x.is_null() {
                    "—".to_string()
                } else if let Some(s) = x.as_str() {
                    s.to_string()
                } else {
                    x.to_string()
                }
            })
            .unwrap_or_else(|| "—".to_string())
    }

    fn num_field(v: &serde_json::Value, key: &str) -> String {
        v.get(key)
            .map(|x| {
                if x.is_null() {
                    "—".to_string()
                } else {
                    x.to_string()
                }
            })
            .unwrap_or_else(|| "—".to_string())
    }

    fn filtered_defs(&self) -> Vec<&serde_json::Value> {
        let q = self.filter_text.trim().to_lowercase();
        let fam = self.family_filter.trim().to_lowercase();
        self.defs
            .iter()
            .filter(|d| {
                if !fam.is_empty() {
                    let f = d
                        .get("family")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_lowercase();
                    if f != fam {
                        return false;
                    }
                }
                if q.is_empty() {
                    return true;
                }
                let hay = format!(
                    "{} {} {} {}",
                    Self::str_field(d, "id"),
                    Self::str_field(d, "name"),
                    Self::str_field(d, "family"),
                    Self::str_field(d, "category"),
                )
                .to_lowercase();
                hay.contains(&q)
            })
            .collect()
    }

    fn families(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .defs
            .iter()
            .filter_map(|d| d.get("family").and_then(|v| v.as_str()))
            .map(|s| s.to_string())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn select_vehicle(&mut self, id: &str) {
        self.selected_def = Some(id.to_string());
        self.chosen.clear();
        self.spawn_report.clear();
        self.status_message = format!("Selected {}.", id);
    }

    fn stock_part(&self, def_id: &str, block: &str) -> Option<String> {
        self.system
            .def(def_id)
            .and_then(|d| d.part_key(block))
    }

    /// Placeholder texture (lazy-loaded + cached). `None` when the art
    /// dir or placeholder file is missing.
    fn placeholder_tex(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        if let Some(tex) = &self.placeholder_texture {
            return Some(tex.clone());
        }
        let dir = self.preview_dir.clone()?;
        let path = placeholder_image_path(&dir)?;
        let tex = load_preview_texture(ctx, "vehicle-preview-placeholder", &path)?;
        self.placeholder_texture = Some(tex.clone());
        Some(tex)
    }

    /// Preview texture for a def: explicit `image` attr first, then
    /// filename auto-match. Cached per def id. Returns `(texture, art
    /// file)` — `art file` is `None` when the placeholder (or nothing)
    /// is shown, so callers can caption accordingly.
    fn texture_for_vehicle(
        &mut self,
        ctx: &egui::Context,
        def_id: &str,
        family: &str,
        image_attr: &str,
    ) -> (Option<egui::TextureHandle>, Option<PathBuf>) {
        if let Some((tex, path)) = self.vehicle_textures.get(def_id) {
            return (Some(tex.clone()), path.clone());
        }
        let dir = match self.preview_dir.clone() {
            Some(d) => d,
            None => return (None, None),
        };
        let path = if image_attr.trim().is_empty() {
            find_vehicle_image_path(&dir, def_id, family)
        } else {
            resolve_explicit_image(&dir, image_attr)
                .or_else(|| find_vehicle_image_path(&dir, def_id, family))
        };
        let Some(path) = path else {
            return (self.placeholder_tex(ctx), None);
        };
        let tex_name = format!("vehicle-preview-{def_id}");
        match load_preview_texture(ctx, &tex_name, &path) {
            Some(tex) => {
                self.vehicle_textures
                    .insert(def_id.to_string(), (tex.clone(), Some(path.clone())));
                (Some(tex), Some(path))
            }
            None => (self.placeholder_tex(ctx), None),
        }
    }

    /// Big centered preview for the showcase hero: keeps aspect, fits a
    /// 420x230 box, with a caption naming the art file (or noting the
    /// placeholder fallback so missing art is visible, not silent).
    fn show_vehicle_preview(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        def_id: &str,
        family: &str,
        image_attr: &str,
    ) {
        const MAX_W: f32 = 420.0;
        const MAX_H: f32 = 230.0;
        let (tex, art_path) = self.texture_for_vehicle(ctx, def_id, family, image_attr);
        let Some(tex) = tex else {
            ui.label(
                egui::RichText::new("No preview art (assets dir missing).")
                    .small()
                    .weak()
                    .italics(),
            );
            return;
        };
        let size = tex.size_vec2();
        let scale = ((MAX_W / size.x).min(MAX_H / size.y)).max(0.05);
        let caption = match art_path {
            Some(path) => {
                let rel = self
                    .preview_dir
                    .clone()
                    .and_then(|d| path.strip_prefix(d).ok().map(|p| p.to_path_buf()))
                    .unwrap_or(path);
                rel.to_string_lossy().replace('\\', "/")
            }
            None => "No preview art yet — placeholder.".to_string(),
        };
        ui.vertical_centered(|ui| {
            ui.image((tex.id(), egui::Vec2::new(size.x * scale, size.y * scale)));
            ui.label(
                egui::RichText::new(caption)
                    .small()
                    .weak()
                    .monospace()
                    .italics(),
            );
        });
    }

    /// Re-spawn the launcher and flag the game window for closing.
    /// Keeps the game open with a status message when no launcher
    /// binary is found (e.g. running standalone via `cargo run`).
    fn quit_to_launcher(&mut self) {
        match find_launcher_binary() {
            Some(exe) => {
                let result = Command::new(&exe).current_dir(game_root()).spawn();
                match result {
                    Ok(_) => {
                        self.status_message = "Back to launcher…".to_string();
                        self.pending_quit = true;
                    }
                    Err(e) => {
                        self.status_message =
                            format!("Could not re-open launcher ({}): {}", exe.display(), e);
                    }
                }
            }
            None => {
                self.status_message =
                    "Launcher binary not found (build launcher/ first).".to_string();
            }
        }
    }

    /// Spawn the standalone Bevy 2D renderer (`mtt_renderer` binary) as a
    /// detached process so its top-down freeroam window opens alongside the
    /// egui UI. Never blocks: both windows stay usable. Reports back via
    /// `renderer_status` + the shared status bar.
    fn launch_test_renderer(&mut self) {
        match renderer_sys::launch_renderer() {
            Ok(_) => {
                self.renderer_status =
                    "Renderer launching… (top-down freeroam window)".to_string();
                self.status_message = self.renderer_status.clone();
            }
            Err(e) => {
                self.renderer_status = format!("Could not launch renderer: {}", e);
                self.status_message = self.renderer_status.clone();
            }
        }
    }

    /// Spawn the renderer test-driving the currently selected vehicle: its
    /// preview art stem travels as `--vehicle` (see
    /// `game/systems/renderer/renderer_protocol.rs`). Falls back to the
    /// default truck when the rig has no art yet.
    fn launch_test_drive(&mut self, ctx: &egui::Context) {
        let stem = self.selected_vehicle_art_stem(ctx);
        let opts = renderer_sys::RendererLaunchOptions::default();
        let opts = match &stem {
            Some(s) => opts.with_vehicle(s),
            None => opts,
        };
        match renderer_sys::launch_renderer_with_options(&opts) {
            Ok(_) => {
                self.renderer_status = match stem {
                    Some(s) => format!(
                        "Renderer launching… (test-driving {} — art stem `{}`)",
                        self.selected_def.as_deref().unwrap_or("?"),
                        s,
                    ),
                    None => "Renderer launching… (default truck — no art yet for this rig)."
                        .to_string(),
                };
                self.status_message = self.renderer_status.clone();
            }
            Err(e) => {
                self.renderer_status = format!("Could not launch renderer: {}", e);
                self.status_message = self.renderer_status.clone();
            }
        }
    }

    /// Bare art stem (no extension) for the selected vehicle's preview art,
    /// e.g. `ram_2500_2025_stock_topdown`. Warms the texture cache as a
    /// side effect. `None` = no art (renderer falls back to its default).
    fn selected_vehicle_art_stem(&mut self, ctx: &egui::Context) -> Option<String> {
        let def_id = self.selected_def.clone()?;
        let summary = self
            .defs
            .iter()
            .find(|d| d.get("id").and_then(|v| v.as_str()) == Some(&def_id))?
            .clone();
        let family = summary
            .get("family")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let image_attr = summary
            .get("image")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let (_, art_path) = self.texture_for_vehicle(ctx, &def_id, family, image_attr);
        let path = art_path?;
        let stem = path.file_stem()?.to_str()?;
        renderer_sys::sanitize_vehicle_stem(stem)
    }

    fn spawn_test(&mut self) {
        let Some(def_id) = self.selected_def.clone() else {
            self.spawn_report = "Pick a vehicle first.".to_string();
            return;
        };
        match self.system.spawn(&def_id, None, 0.0) {
            Ok(view) => {
                let iid = view["instance_id"].as_str().unwrap_or("?");
                // Despawn right away — this is a config preview, not a world.
                let _ = self.system.despawn(iid);
                let overrides: Vec<String> = CONFIGURABLE_BLOCKS
                    .iter()
                    .filter_map(|b| self.chosen.get(*b).map(|p| format!("{}={}", b, p)))
                    .collect();
                self.spawn_report = if overrides.is_empty() {
                    format!("Spawn OK: {} ({} — stock config).", def_id, iid)
                } else {
                    format!(
                        "Spawn OK: {} ({} — stock sim, options preview: {}).",
                        def_id,
                        iid,
                        overrides.join(", ")
                    )
                };
                self.status_message = format!("Test spawn of {} succeeded.", def_id);
            }
            Err(e) => {
                self.spawn_report = format!("Spawn failed: {}", e);
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    // Fullscreen by default (launcher hand-off feels like a real game
    // launch); `--windowed` opts out for development.
    let start_fullscreen = !LaunchInfo::from_args().windowed;
    // Base 1024x640 + 15% readability scale-up (matches pixels_per_point).
    let window_size = [1178.0, 736.0];
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(window_size)
            .with_min_inner_size([920.0, 575.0])
            .with_fullscreen(start_fullscreen)
            .with_title("Milk Toast Taco"),
        ..Default::default()
    };
    eframe::run_native(
        "Milk Toast Taco",
        options,
        Box::new(|cc| Box::new(GameApp::new(cc))),
    )
}

impl eframe::App for GameApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.set_visuals(egui::Visuals::dark());

        // Launcher hand-off requested — close the game window.
        if self.pending_quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        // Startup fullscreen fix-up (see field docs): re-assert until the
        // countdown runs out so early/lost commands don't leave us in the
        // half-applied borderless-at-windowed-size state.
        if self.pending_startup_fullscreen_frames > 0 {
            self.pending_startup_fullscreen_frames -= 1;
            if self.fullscreen {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                // eframe is demand-driven: force frames so the countdown
                // actually ticks instead of stalling after frame 1.
                ctx.request_repaint();
            }
        }

        // F11 toggles fullscreen at runtime.
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }

        // F1 toggles the command-console overlay (works everywhere,
        // including while typing in the console's own input line).
        if ctx.input(|i| i.key_pressed(egui::Key::F1)) {
            self.console.toggle();
        }
        // Keep the console's `status` command honest.
        self.console.set_context(self.launch.subtitle());
        self.console.show(ctx);

        // Slim session bar: brand dot + session pill on the left,
        // display controls pinned right.
        egui::TopBottomPanel::top("session_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("● MTT")
                        .strong()
                        .color(egui::Color32::from_rgb(255, 180, 50)),
                );
                ui.label(
                    egui::RichText::new(self.launch.subtitle())
                        .small()
                        .weak()
                        .monospace(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Fullscreen toggle (mirrors F11).
                    let fs_label =
                        if self.fullscreen { "⛶ Windowed" } else { "⛶ Fullscreen" };
                    if ui.small_button(fs_label).clicked() {
                        self.fullscreen = !self.fullscreen;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                            self.fullscreen,
                        ));
                    }
                    // Console toggle (mirrors F1).
                    if ui.small_button("⌨ Console").clicked() {
                        self.console.toggle();
                    }
                    ui.label(
                        egui::RichText::new(match self.view {
                            GameView::MainMenu => "dashboard",
                            GameView::VehicleConfigurator => "configurator",
                            GameView::Garage => "garage",
                            GameView::Drive => "drive",
                        })
                        .small()
                        .weak()
                        .monospace(),
                    );
                });
            });
        });

        // Left nav rail: brand header, bay navigation, session card,
        // quit pinned to the bottom.
        egui::SidePanel::left("nav_rail")
            .resizable(false)
            .default_width(239.0)
            .show(ctx, |ui| {
                self.show_nav_rail(ctx, ui);
            });

        // Right details panel: contextual per view (session stats on the
        // dashboard, workshop + spawn report in the configurator).
        egui::SidePanel::right("details_rail")
            .resizable(false)
            .default_width(304.0)
            .show(ctx, |ui| {
                self.show_details_rail(ctx, ui);
            });

        // Status bar.
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Status:").strong());
                ui.label(&self.status_message);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new("F1 console · F11 fullscreen")
                            .small()
                            .weak()
                            .monospace(),
                    );
                });
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| match self.view {
            GameView::MainMenu => self.show_dashboard(ui),
            GameView::VehicleConfigurator => self.show_configurator(ctx, ui),
            GameView::Garage => self.show_garage(ui),
            GameView::Drive => self.show_drive(ui),
        });
    }
}

impl GameApp {
    /// Switch bays from the nav rail / dashboard cards, with a status note.
    fn goto(&mut self, view: GameView, note: &str) {
        self.view = view;
        self.status_message = note.to_string();
    }

    /// Fixed left rail: brand, bay navigation, session card, quit pinned low.
    fn show_nav_rail(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new("🚚 MILK TOAST TACO")
                    .strong()
                    .color(egui::Color32::from_rgb(255, 180, 50)),
            );
            ui.label(
                egui::RichText::new("Premier Simulation")
                    .italics()
                    .small()
                    .weak(),
            );
        });
        ui.add_space(4.0);
        ui.separator();
        ui.label(egui::RichText::new("BAYS").small().heading());
        // Full-width bay buttons; the active bay gets a warm fill so the
        // rail reads as navigation instead of a plain button stack.
        let nav_btn = |ui: &mut egui::Ui, active: bool, label: &str| {
            let btn = egui::Button::new(label);
            if active {
                ui.add_sized(
                    [202.0, 37.0],
                    btn.fill(egui::Color32::from_rgb(62, 46, 20)),
                )
                .clicked()
            } else {
                ui.add_sized([202.0, 37.0], btn).clicked()
            }
        };
        if nav_btn(ui, self.view == GameView::MainMenu, "🏠 Dashboard") {
            self.goto(GameView::MainMenu, "Dashboard opened.");
        }
        if nav_btn(
            ui,
            self.view == GameView::VehicleConfigurator,
            "🔧 Configurator",
        ) {
            self.goto(GameView::VehicleConfigurator, "Vehicle Configurator opened.");
        }
        if nav_btn(ui, self.view == GameView::Garage, "🏠 Garage") {
            self.goto(GameView::Garage, "Garage is coming soon.");
        }
        if nav_btn(ui, self.view == GameView::Drive, "🗺 Drive") {
            self.goto(GameView::Drive, "Drive is coming soon.");
        }
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("Garage + Drive unlock soon — rail stays put.")
                .small()
                .weak()
                .italics(),
        );
        ui.separator();
        ui.label(egui::RichText::new("SESSION").small().heading());
        ui.group(|ui| {
            ui.label(
                egui::RichText::new(format!("Mode  {}", self.launch.mode))
                    .small()
                    .monospace(),
            );
            ui.label(
                egui::RichText::new(format!(
                    "Profile  {}",
                    self.launch
                        .profile_id
                        .map(|p| format!("#{}", p))
                        .unwrap_or_else(|| "—".to_string())
                ))
                .small()
                .monospace(),
            );
            ui.label(
                egui::RichText::new(format!(
                    "Save  {}",
                    self.launch
                        .save_slot
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "—".to_string())
                ))
                .small()
                .monospace(),
            );
        });
        // Pin quit to the rail bottom without covering the session card.
        let avail = ui.available_height();
        if avail > 52.0 {
            ui.add_space(avail - 52.0);
        }
        ui.separator();
        if ui
            .add_sized(
                [202.0, 32.0],
                egui::Button::new("❌ Quit to launcher")
                    .fill(egui::Color32::from_rgb(120, 30, 30)),
            )
            .clicked()
        {
            self.quit_to_launcher();
        }
        let _ = ctx;
    }

    /// Contextual right rail: fleet/session stats on the dashboard,
    /// workshop controls + spawn report in the configurator.
    fn show_details_rail(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_source("details_rail_scroll")
            .show(ui, |ui| {
                match self.view {
                    GameView::MainMenu => {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new("FLEET").small().heading());
                        ui.group(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{} vehicles", self.defs.len()))
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} part types · {} families",
                                    PART_TYPES.len(),
                                    self.families().len()
                                ))
                                .small()
                                .weak(),
                            );
                        });
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("NEXT STEPS").small().heading());
                        ui.group(|ui| {
                            ui.label(
                                egui::RichText::new(
                                    "1. Open the Configurator from the rail.",
                                )
                                .small(),
                            );
                            ui.label(
                                egui::RichText::new("2. Pick a rig, try option parts.")
                                    .small(),
                            );
                            ui.label(
                                egui::RichText::new("3. Hit Spawn test in the workshop.")
                                    .small(),
                            );
                        });
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(
                                "Tip: search + family filter live in the configurator toolbar.",
                            )
                            .small()
                            .weak()
                            .italics(),
                        );
                    }
                    GameView::VehicleConfigurator => {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("WORKSHOP").small().heading());
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} override(s)",
                                            self.chosen.len()
                                        ))
                                        .small()
                                        .weak()
                                        .monospace(),
                                    );
                                },
                            );
                        });
                        if ui
                            .add_sized([267.0, 37.0], egui::Button::new("🧪 Spawn test"))
                            .clicked()
                        {
                            self.spawn_test();
                        }
                        if ui
                            .add_sized([267.0, 30.0], egui::Button::new("Reset options"))
                            .clicked()
                        {
                            self.chosen.clear();
                            self.spawn_report.clear();
                            self.status_message = "Options reset to stock.".to_string();
                        }
                        if !self.spawn_report.is_empty() {
                            ui.add_space(4.0);
                            ui.group(|ui| {
                                ui.label(
                                    egui::RichText::new(&self.spawn_report)
                                        .small()
                                        .monospace(),
                                );
                            });
                        }
                        ui.add_space(6.0);
                        ui.separator();
                        ui.label(egui::RichText::new("OPTIONS").small().heading());
                        ui.label(
                            egui::RichText::new("Preview-only — nothing saved yet.")
                                .small()
                                .weak()
                                .italics(),
                        );
                        let Some(def_id) = self.selected_def.clone() else {
                            ui.label("Pick a vehicle in the lineup first.");
                            return;
                        };
                        egui::ScrollArea::vertical()
                            .id_source("options_scroll")
                            .max_height(420.0)
                            .show(ui, |ui| {
                                for block in CONFIGURABLE_BLOCKS {
                                    self.option_row(ctx, ui, &def_id, block);
                                }
                            });
                    }
                    GameView::Garage | GameView::Drive => {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new("SOON").small().heading());
                        ui.group(|ui| {
                            ui.label(
                                egui::RichText::new(
                                    "This bay is still on the lift. Configurator stays open for now.",
                                )
                                .small(),
                            );
                        });
                        if ui.button("🔧 Open Configurator").clicked() {
                            self.goto(
                                GameView::VehicleConfigurator,
                                "Vehicle Configurator opened.",
                            );
                        }
                    }
                }
            });
    }

    /// Dashboard home: hero banner, stat strip, bay cards.
    fn show_dashboard(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        // Hero banner card.
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new("🚚 MILK TOAST TACO")
                            .strong()
                            .size(20.0)
                            .color(egui::Color32::from_rgb(255, 180, 50)),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "Welcome, driver! ({}) — pick a bay and roll out.",
                            self.launch.mode
                        ))
                        .italics()
                        .small(),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_sized([184.0, 41.0], egui::Button::new("🔧 Open Configurator"))
                        .clicked()
                    {
                        self.goto(GameView::VehicleConfigurator, "Vehicle Configurator opened.");
                    }
                });
            });
        });
        ui.add_space(8.0);
        // Stat strip: three tiles across.
        ui.horizontal(|ui| {
            for (big, small) in [
                (self.defs.len().to_string(), "vehicles in lineup"),
                (PART_TYPES.len().to_string(), "configurable part types"),
                (self.families().len().to_string(), "families in data/"),
            ] {
                ui.group(|ui| {
                    ui.set_min_width(138.0);
                    ui.label(egui::RichText::new(big).strong().size(18.0));
                    ui.label(egui::RichText::new(small).small().weak());
                });
            }
        });
        ui.add_space(8.0);
        ui.label(egui::RichText::new("BAYS").small().heading());
        ui.separator();
        ui.horizontal(|ui| {
            // Live bay.
            ui.group(|ui| {
                ui.set_min_width(207.0);
                ui.label(egui::RichText::new("🔧 Configurator").strong());
                ui.label(
                    egui::RichText::new("Lineup → showcase → workshop. Try option parts + Spawn test.")
                        .small()
                        .weak(),
                );
                ui.add_space(4.0);
                if ui.button("Open bay →").clicked() {
                    self.goto(GameView::VehicleConfigurator, "Vehicle Configurator opened.");
                }
            });
            // Renderer bay (live): opens the standalone Bevy 2D freeroam window.
            ui.group(|ui| {
                ui.set_min_width(207.0);
                ui.label(egui::RichText::new("🚚 Renderer").strong());
                ui.label(
                    egui::RichText::new("Bevy 2D top-down freeroam — drive the Ram 2500 in its own window.")
                        .small()
                        .weak(),
                );
                ui.add_space(4.0);
                if ui.button("🧪 Test Renderer →").clicked() {
                    self.launch_test_renderer();
                }
            });
            // Placeholder bays (disabled, but visible so the roadmap reads).
            ui.add_enabled_ui(false, |ui| {
                ui.group(|ui| {
                    ui.set_min_width(161.0);
                    ui.label(egui::RichText::new("🏠 Garage").strong());
                    ui.label(egui::RichText::new("Owned rigs live here.").small().weak());
                    let _ = ui.button("Soon");
                });
                ui.group(|ui| {
                    ui.set_min_width(161.0);
                    ui.label(egui::RichText::new("🗺 Drive").strong());
                    ui.label(egui::RichText::new("Hit the road here.").small().weak());
                    let _ = ui.button("Soon");
                });
            });
        });
        // Renderer launch feedback lives under the bays so it survives.
        if !self.renderer_status.is_empty() {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(&self.renderer_status)
                    .small()
                    .monospace(),
            );
        }
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new("Note: contains 0% milk, 0% toast, and 0% tacos.")
                .small()
                .weak()
                .italics(),
        );
    }

    fn show_garage(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.group(|ui| {
            ui.heading("🏠 Garage");
            ui.label(
                egui::RichText::new("Owned rigs will park here — still on the lift.")
                    .small()
                    .weak()
                    .italics(),
            );
        });
        ui.add_space(8.0);
        if ui.button("🔧 Open Configurator instead →").clicked() {
            self.goto(GameView::VehicleConfigurator, "Vehicle Configurator opened.");
        }
    }

    fn show_drive(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.group(|ui| {
            ui.heading("🗺 Drive");
            ui.label(
                egui::RichText::new("The open road arrives here — the 2D freeroam test is the first paved stretch.")
                    .small()
                    .weak()
                    .italics(),
            );
        });
        ui.add_space(8.0);
        // Bevy 2D renderer: freeroam window spawns as its own process so
        // the egui UI never blocks. Test-drive uses the selected rig's art.
        ui.group(|ui| {
            ui.label(egui::RichText::new("RENDERER").small().heading());
            ui.label(
                egui::RichText::new("Bevy 2D top-down freeroam — WASD/arrows, R resets, Esc quits.")
                    .small()
                    .weak(),
            );
            ui.add_space(4.0);
            // `show_drive` only gets `ui`, but the art-stem lookup warms
            // the egui texture cache, so borrow the context from the Ui.
            let ctx = ui.ctx().clone();
            let selected = self.selected_def.clone().unwrap_or_else(|| "—".to_string());
            ui.label(
                egui::RichText::new(format!("Selected rig: {}", selected))
                    .small()
                    .monospace(),
            );
            ui.add_space(2.0);
            if ui
                .add_sized(
                    [220.0, 37.0],
                    egui::Button::new("🚚 Test drive selected rig"),
                )
                .clicked()
            {
                self.launch_test_drive(&ctx);
            }
            if ui
                .add_sized([220.0, 30.0], egui::Button::new("🧪 Test Renderer"))
                .clicked()
            {
                self.launch_test_renderer();
            }
            if !self.renderer_status.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(&self.renderer_status)
                        .small()
                        .monospace(),
                );
            }
        });
        ui.add_space(8.0);
        if ui.button("🔧 Open Configurator instead →").clicked() {
            self.goto(GameView::VehicleConfigurator, "Vehicle Configurator opened.");
        }
    }

    fn show_configurator(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        // Breadcrumb + toolbar (filters live here; actions live in the
        // right workshop rail).
        ui.horizontal(|ui| {
            ui.heading("🔧 Vehicle Configurator");
            ui.label(
                egui::RichText::new(format!(
                    "{} shown / {} total",
                    self.filtered_defs().len(),
                    self.defs.len()
                ))
                .small()
                .weak()
                .monospace(),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Search:");
            ui.add(
                egui::TextEdit::singleline(&mut self.filter_text)
                    .hint_text("name / id / family…")
                    .desired_width(196.0),
            );
            ui.label("Family:");
            let families = self.families();
            egui::ComboBox::from_id_source("family_filter")
                .selected_text(if self.family_filter.is_empty() {
                    "All".to_string()
                } else {
                    self.family_filter.clone()
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.family_filter, String::new(), "All");
                    for f in families {
                        ui.selectable_value(&mut self.family_filter, f.clone(), f);
                    }
                });
        });
        ui.separator();

        ui.columns(2, |columns| {
            // ---- Left: garage lineup (cards, not bare labels) ----
            // NOTE: `ui.columns` gives every column the same `Ui` id, so
            // persistent-id widgets (ScrollArea, ComboBox, Grid, ...) must
            // be scoped with `push_id` + explicit `id_source`s, otherwise
            // egui reports duplicate widget IDs every frame.
            columns[0].push_id("lineup_col", |ui| {
                ui.vertical(|ui| {
                ui.label(egui::RichText::new("LINEUP").small().heading());
                // Full-height lineup: fill the central panel's remaining
                // height instead of a fixed 440px box, so more rigs fit
                // before scrolling kicks in.
                let lineup_h = (ui.available_height() - 4.0).max(200.0);
                egui::ScrollArea::vertical()
                    .id_source("lineup_scroll")
                    .auto_shrink([false, false])
                    .max_height(lineup_h)
                    .min_scrolled_height(lineup_h)
                    .show(ui, |ui| {
                        // Owned rows: `texture_for_vehicle` needs `&mut self`
                        // (texture cache), which would clash with the
                        // `filtered_defs()` borrow — so copy the card fields.
                        let rows: Vec<(String, String, String, String, String)> = self
                            .filtered_defs()
                            .iter()
                            .map(|d| {
                                (
                                    Self::str_field(d, "id"),
                                    Self::str_field(d, "name"),
                                    Self::str_field(d, "family"),
                                    Self::str_field(d, "year"),
                                    d.get("image")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                )
                            })
                            .collect();
                        let mut pick: Option<String> = None;
                        for (id, name, family, year, image_attr) in &rows {
                            let is_sel = self.selected_def.as_deref() == Some(id.as_str());
                            // Real art only in the lineup (placeholder would
                            // flood every card); the hero names the fallback.
                            let (thumb, art) =
                                self.texture_for_vehicle(ctx, id, family, image_attr);
                            let thumb = match (thumb, art) {
                                (Some(t), Some(_)) => Some(t),
                                _ => None,
                            };
                            let card = egui::Frame::group(ui.style())
                                .fill(if is_sel {
                                    egui::Color32::from_rgb(62, 46, 20)
                                } else {
                                    ui.visuals().faint_bg_color
                                })
                                .show(ui, |ui| {
                                    ui.set_min_width(207.0);
                                    ui.horizontal(|ui| {
                                        if let Some(thumb) = &thumb {
                                            let size = thumb.size_vec2();
                                            let h = 44.0;
                                            let w =
                                                (size.x / size.y * h).clamp(8.0, 88.0);
                                            ui.image((
                                                thumb.id(),
                                                egui::Vec2::new(w, h),
                                            ));
                                        }
                                        ui.label(
                                            egui::RichText::new(if is_sel { "●" } else { "○" })
                                                .color(if is_sel {
                                                    egui::Color32::from_rgb(255, 180, 50)
                                                } else {
                                                    egui::Color32::GRAY
                                                }),
                                        );
                                        ui.vertical(|ui| {
                                            ui.label(egui::RichText::new(name).strong().small());
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{} · {} · {}",
                                                    id, family, year,
                                                ))
                                                .small()
                                                .weak()
                                                .monospace(),
                                            );
                                        });
                                    });
                                });
                            if card.response.interact(egui::Sense::click()).clicked() {
                                pick = Some(id.clone());
                            }
                        }
                        if let Some(id) = pick {
                            self.select_vehicle(&id);
                        }
                    });
                });
            });

            // ---- Right: showcase (hero card + spec grid) ----
            // Options + spawn live in the right workshop rail now.
            // Full-height scroll to mirror the lineup column.
            columns[1].push_id("detail_col", |ui| {
                let showcase_h = (ui.available_height() - 4.0).max(200.0);
                egui::ScrollArea::vertical()
                    .id_source("showcase_scroll")
                    .auto_shrink([false, false])
                    .max_height(showcase_h)
                    .min_scrolled_height(showcase_h)
                    .show(ui, |ui| {
                ui.vertical(|ui| {
                let Some(def_id) = self.selected_def.clone() else {
                    ui.label("No vehicles found — check data/vehicles/.");
                    return;
                };
                let summary = self
                    .defs
                    .iter()
                    .find(|d| d.get("id").and_then(|v| v.as_str()) == Some(&def_id))
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);

                ui.group(|ui| {
                    ui.label(egui::RichText::new(Self::str_field(&summary, "name")).heading());
                    ui.label(
                        egui::RichText::new(format!(
                            "{} · {} · {} · {}",
                            Self::str_field(&summary, "id"),
                            Self::str_field(&summary, "family"),
                            Self::str_field(&summary, "category"),
                            Self::str_field(&summary, "year"),
                        ))
                        .small()
                        .weak()
                        .monospace(),
                    );
                    if let Some(desc) = self.system.def(&def_id).map(|d| d.description.clone()) {
                        if !desc.trim().is_empty() {
                            ui.label(egui::RichText::new(desc).small().italics());
                        }
                    }
                });
                ui.add_space(4.0);

                ui.label(egui::RichText::new("PREVIEW").small().heading());
                ui.group(|ui| {
                    // Owned copies first: `show_vehicle_preview` takes
                    // `&mut self` (texture cache) after the `summary`
                    // borrow ends.
                    let family = summary
                        .get("family")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let image_attr = summary
                        .get("image")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    self.show_vehicle_preview(ctx, ui, &def_id, &family, &image_attr);
                });
                ui.add_space(4.0);

                ui.label(egui::RichText::new("SPECS").small().heading());
                ui.group(|ui| {
                egui::Grid::new("spec_grid")
                    .num_columns(2)
                    .spacing([12.0, 2.0])
                    .show(ui, |ui| {
                        ui.label("Mass:");
                        ui.monospace(format!("{} kg", Self::num_field(&summary, "mass_kg")));
                        ui.end_row();
                        ui.label("Power:");
                        ui.monospace(format!("{} kW", Self::num_field(&summary, "power_kw")));
                        ui.end_row();
                        ui.label("Top speed:");
                        ui.monospace(format!(
                            "{} km/h",
                            Self::num_field(&summary, "top_speed_kmh")
                        ));
                        ui.end_row();
                        ui.label("Fuel:");
                        ui.monospace(format!(
                            "{} {} {}",
                            Self::num_field(&summary, "fuel_capacity"),
                            Self::str_field(&summary, "fuel_unit"),
                            Self::str_field(&summary, "fuel_type"),
                        ));
                        ui.end_row();
                        ui.label("Engine part:");
                        ui.monospace(Self::str_field(&summary, "engine_part"));
                        ui.end_row();
                        ui.label("Turbo part:");
                        ui.monospace(Self::str_field(&summary, "turbo_part"));
                        ui.end_row();
                        ui.label("Price:");
                        ui.monospace(format!(
                            "{} (v{})",
                            Self::num_field(&summary, "price"),
                            Self::num_field(&summary, "version"),
                        ));
                        ui.end_row();
                        ui.label("Depreciation:");
                        ui.monospace(format!(
                            "{}/100",
                            Self::num_field(&summary, "depreciation"),
                        ));
                        ui.end_row();
                    });
                });
                ui.add_space(4.0);
                ui.label(egui::RichText::new("PAPERWORK").small().heading());
                ui.group(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} — {} ({} cover)",
                            Self::str_field(&summary, "insurance_label"),
                            Self::num_field(&summary, "insured_value"),
                            Self::num_field(&summary, "insurance_type"),
                        ))
                        .small(),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "{} · {} · {} seat(s)",
                            Self::str_field(&summary, "roadworthy"),
                            Self::str_field(&summary, "emissions"),
                            Self::num_field(&summary, "seats"),
                        ))
                        .small()
                        .weak(),
                    );
                });
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("Tune it in the workshop rail → then Spawn test.")
                        .small()
                        .weak()
                        .italics(),
                );
                });
                    });
            });
        });
    }

    /// One subsystem option row: stock value + dropdown of fitting catalog parts.
    fn option_row(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        def_id: &str,
        block: &str,
    ) {
        let stock = self.stock_part(def_id, block);
        let current = self
            .chosen
            .get(block)
            .cloned()
            .or_else(|| stock.clone())
            .unwrap_or_else(|| "(inline)".to_string());
        // Canonical "no override" key: the fitted part, or "(inline)" when
        // the def carries inline/code-default stats for this block.
        let stock_key = stock.clone().unwrap_or_else(|| "(inline)".to_string());
        let mut options: Vec<(String, String)> = match self
            .system
            .compatible_parts(Some(def_id), None, block)
        {
            Ok(parts) => parts
                .into_iter()
                .map(|p| {
                    let label = if p.key == stock_key {
                        // The fitted part is also in the catalog — tag it
                        // instead of adding a second "Stock" row with the
                        // same key (which highlighted twice).
                        format!("{} ({}) [stock]", p.name, p.key)
                    } else {
                        format!("{} ({})", p.name, p.key)
                    };
                    (p.key, label)
                })
                .collect(),
            Err(e) => {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(block).strong().small());
                    ui.label(
                        egui::RichText::new(format!("query failed: {}", e))
                            .small()
                            .weak(),
                    );
                });
                return;
            }
        };
        // The fitted part isn't always in the compatible list (and inline
        // stats never are) — ensure stock stays selectable so the block can
        // always be reset. Selecting it clears the override.
        if !options.iter().any(|(k, _)| k == &stock_key) {
            let label = match &stock {
                Some(k) => format!("Stock — {}", k),
                None => "Stock — inline defaults".to_string(),
            };
            options.insert(0, (stock_key.clone(), label));
        }

        ui.vertical(|ui| {
            ui.label(egui::RichText::new(block).strong().small().monospace());
            // Find display label for current key.
            let current_label = options
                .iter()
                .find(|(k, _)| *k == current)
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| current.clone());
            egui::ComboBox::from_id_source(format!("opt_{}", block))
                .selected_text(current_label)
                .width(230.0)
                .show_ui(ui, |ui| {
                    for (key, label) in &options {
                        if ui
                            .selectable_label(current.as_str() == key.as_str(), label)
                            .clicked()
                        {
                            if key == &stock_key {
                                self.chosen.remove(block);
                            } else {
                                self.chosen.insert(block.to_string(), key.clone());
                            }
                            self.status_message =
                                format!("{} option → {} ({})", block, label, def_id);
                        }
                    }
                });
        });
        ui.add_space(2.0);
        // Keep ctx used explicitly (combo popups need it); silences warnings
        // if egui internals change.
        let _ = ctx;
    }
}

#[cfg(test)]
mod launch_info_tests {
    use super::LaunchInfo;

    fn info_from(args: &[&str]) -> LaunchInfo {
        // Mirror from_args parsing without touching process args.
        let mut mode = "career".to_string();
        let mut profile_id = None;
        let mut save_slot = None;
        let mut windowed = false;
        for arg in args {
            if let Some(v) = arg.strip_prefix("--mode=") {
                if !v.trim().is_empty() {
                    mode = v.trim().to_string();
                }
            } else if let Some(v) = arg.strip_prefix("--profile=") {
                if let Ok(id) = v.trim().parse::<u8>() {
                    profile_id = Some(id);
                }
            } else if let Some(v) = arg.strip_prefix("--save=") {
                if let Ok(slot) = v.trim().parse::<u8>() {
                    save_slot = Some(slot);
                }
            } else if *arg == "--windowed" {
                windowed = true;
            }
        }
        LaunchInfo {
            mode,
            profile_id,
            save_slot,
            windowed,
        }
    }

    #[test]
    fn parses_launcher_args() {
        let info = info_from(&["--mode=career", "--profile=2", "--save=4"]);
        assert_eq!(info.mode, "career");
        assert_eq!(info.profile_id, Some(2));
        assert_eq!(info.save_slot, Some(4));
    }

    #[test]
    fn defaults_to_career_without_save() {
        let info = info_from(&[]);
        assert_eq!(info.mode, "career");
        assert_eq!(info.profile_id, None);
        assert_eq!(info.save_slot, None);
        assert!(!info.windowed);
    }

    #[test]
    fn windowed_flag_opts_out_of_fullscreen() {
        let info = info_from(&["--windowed"]);
        assert!(info.windowed);
    }
}

#[cfg(test)]
mod vehicle_preview_tests {
    use super::*;

    fn art_dir() -> PathBuf {
        // CARGO_MANIFEST_DIR is `<root>/game`; art lives one level down.
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let upper = manifest.join("assets").join("2D").join("vehicles_full");
        if upper.is_dir() {
            return upper;
        }
        manifest.join("assets").join("2d").join("vehicles_full")
    }

    #[test]
    fn preview_dir_and_placeholder_exist() {
        let dir = art_dir();
        assert!(dir.is_dir(), "missing {}", dir.display());
        assert!(placeholder_image_path(&dir).is_some());
    }

    #[test]
    fn normalize_vehicle_key_folds_case_and_dashes() {
        assert_eq!(normalize_vehicle_key("Hummer-H3_2006 "), "hummer_h3_2006");
    }

    #[test]
    fn auto_match_finds_stock_variant() {
        let dir = art_dir();
        let hit =
            find_vehicle_image_path(&dir, "hummer_h3_2006", "hummer").expect("hummer art");
        assert_eq!(
            hit.file_name().and_then(|s| s.to_str()),
            Some("hummer_h3_2006_stock.png")
        );
        // Unknown ids match nothing (caller shows the placeholder).
        assert!(find_vehicle_image_path(&dir, "sim_sedan", "sim_sedan").is_none());
    }

    #[test]
    fn explicit_attr_resolves_relative_path_and_stem() {
        let dir = art_dir();
        let rel = resolve_explicit_image(&dir, "toyota/toyota_hilux_1983_dualcab_stock1.png")
            .expect("relative path");
        assert!(rel.is_file());
        let stem =
            resolve_explicit_image(&dir, "suzuki_carry_stock_1993").expect("stem");
        assert!(stem.is_file());
        assert!(resolve_explicit_image(&dir, "no_such_art_xyz").is_none());
    }

    #[test]
    fn every_def_image_attr_resolves_to_a_file() {
        let dir = art_dir();
        let system = VehicleSystem::new();
        let mut with_art = 0;
        for def in system.list_defs(None, None) {
            let id = def.get("id").and_then(|v| v.as_str()).unwrap_or("?");
            let attr = def.get("image").and_then(|v| v.as_str()).unwrap_or("");
            if attr.trim().is_empty() {
                continue;
            }
            let path = resolve_explicit_image(&dir, attr);
            assert!(
                path.map(|p| p.is_file()).unwrap_or(false),
                "def '{id}' image='{attr}' resolves to nothing under {}",
                dir.display()
            );
            with_art += 1;
        }
        // The 8 new rigs all pin art; guards against silent renames.
        assert!(with_art >= 8, "expected >= 8 defs with art, got {with_art}");
    }

    #[test]
    fn checked_in_art_decodes() {
        let dir = art_dir();
        let images = collect_preview_images(&dir);
        assert!(!images.is_empty(), "no preview art found");
        for img in images {
            assert!(
                image::open(&img).is_ok(),
                "undecodable preview: {}",
                img.display()
            );
        }
    }
}
