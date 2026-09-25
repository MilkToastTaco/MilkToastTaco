#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
//! mtt_game egui UI — launched from `launcher/` after save selection.
//!
//! Layout mirrors `launcher/src/main.rs` on purpose:
//! fixed chrome (top bar + header + status bar) with a dynamic center.
//!
//! For now the game menu has a single working entry:
//! **Vehicle Configurator** — pick a vehicle from the lineup
//! (`VehicleSystem::list_defs`) and select option parts per subsystem
//! block (`VehicleSystem::compatible_parts`). Selections are preview-only
//! for now (no economy/save wiring yet); "Spawn test" proves the chosen
//! base vehicle spawns in the sim.

use eframe::egui;
use mtt_game::gameplay::vehicle_system::{
    vehicle_parts::PART_TYPES, vehicle_system::VehicleSystem,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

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

#[derive(PartialEq)]
enum GameView {
    MainMenu,
    VehicleConfigurator,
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

impl GameApp {
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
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
    let window_size = [1024.0, 640.0];
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(window_size)
            .with_min_inner_size([800.0, 500.0])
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

        // Top bar: session context + back button.
        egui::TopBottomPanel::top("session_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if self.view != GameView::MainMenu {
                    if ui.button("⬅ Menu").clicked() {
                        self.view = GameView::MainMenu;
                    }
                }
                // Fullscreen toggle (mirrors F11).
                let fs_label = if self.fullscreen { "⛶ Windowed" } else { "⛶ Fullscreen" };
                if ui.small_button(fs_label).clicked() {
                    self.fullscreen = !self.fullscreen;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(self.launch.subtitle())
                            .small()
                            .weak()
                            .monospace(),
                    );
                });
            });
        });

        // Header.
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.vertical_centered(|ui| {
                ui.heading("🚚 MILK TOAST TACO");
                ui.label(
                    egui::RichText::new("The Premier Simulation Experience")
                        .italics()
                        .small(),
                );
            });
            ui.add_space(6.0);
        });

        // Status bar.
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Status:").strong());
                ui.label(&self.status_message);
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| match self.view {
            GameView::MainMenu => self.show_main_menu(ui),
            GameView::VehicleConfigurator => self.show_configurator(ctx, ui),
        });
    }
}

impl GameApp {
    fn show_main_menu(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        ui.vertical_centered(|ui| {
            ui.heading(format!("Welcome, driver! ({})", self.launch.mode));
            ui.label(format!(
                "Loaded {} vehicle(s) · {} part type(s)",
                self.defs.len(),
                PART_TYPES.len()
            ));
        });
        ui.add_space(16.0);
        ui.columns(2, |columns| {
            columns[0].vertical(|ui| {
                ui.label(egui::RichText::new("GARAGE").heading().small());
                ui.separator();
                if ui
                    .add_sized([240.0, 36.0], egui::Button::new("🔧 Vehicle Configurator"))
                    .clicked()
                {
                    self.view = GameView::VehicleConfigurator;
                    self.status_message = "Vehicle Configurator opened.".to_string();
                }
                ui.add_enabled_ui(false, |ui| {
                    let _ = ui.add_sized([240.0, 30.0], egui::Button::new("🏠 Garage (soon)"));
                    let _ = ui.add_sized([240.0, 30.0], egui::Button::new("🗺 Drive (soon)"));
                });
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("More options coming soon.")
                        .small()
                        .weak()
                        .italics(),
                );
            });
            columns[1].vertical(|ui| {
                ui.label(egui::RichText::new("SESSION").heading().small());
                ui.separator();
                ui.label(format!("Mode: {}", self.launch.mode));
                ui.label(format!(
                    "Profile: {}",
                    self.launch
                        .profile_id
                        .map(|p| format!("#{}", p))
                        .unwrap_or_else(|| "—".to_string())
                ));
                ui.label(format!(
                    "Save slot: {}",
                    self.launch
                        .save_slot
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| "—".to_string())
                ));
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(
                        "Tip: pick a vehicle, try option parts, then Spawn test.",
                    )
                    .small()
                    .weak(),
                );
                if ui.button("❌ Quit to launcher").clicked() {
                    self.quit_to_launcher();
                }
            });
        });
    }

    fn show_configurator(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        // Toolbar.
        ui.horizontal(|ui| {
            ui.heading("🔧 Vehicle Configurator");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Reset options").clicked() {
                    self.chosen.clear();
                    self.spawn_report.clear();
                    self.status_message = "Options reset to stock.".to_string();
                }
                if ui.button("Spawn test").clicked() {
                    self.spawn_test();
                }
            });
        });
        ui.separator();

        // Filter row.
        ui.horizontal(|ui| {
            ui.label("Search:");
            ui.add(
                egui::TextEdit::singleline(&mut self.filter_text)
                    .hint_text("name / id / family…")
                    .desired_width(180.0),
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
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{} shown / {} total",
                        self.filtered_defs().len(),
                        self.defs.len()
                    ))
                    .small()
                    .weak(),
                );
            });
        });
        ui.separator();

        ui.columns(2, |columns| {
            // ---- Left: vehicle lineup ----
            // NOTE: `ui.columns` gives every column the same `Ui` id, so
            // persistent-id widgets (ScrollArea, ComboBox, Grid, ...) must
            // be scoped with `push_id` + explicit `id_source`s, otherwise
            // egui reports duplicate widget IDs every frame.
            columns[0].push_id("lineup_col", |ui| {
                ui.vertical(|ui| {
                ui.label(egui::RichText::new("LINEUP").small().heading());
                egui::ScrollArea::vertical()
                    .id_source("lineup_scroll")
                    .max_height(400.0)
                    .show(ui, |ui| {
                        let mut pick: Option<String> = None;
                        for d in self.filtered_defs() {
                            let id = Self::str_field(d, "id");
                            let name = Self::str_field(d, "name");
                            let is_sel = self.selected_def.as_deref() == Some(&id);
                            let label = format!(
                                "{} — {} ({} {})",
                                if is_sel { "●" } else { "○" },
                                name,
                                Self::str_field(d, "family"),
                                Self::str_field(d, "year"),
                            );
                            if ui.selectable_label(is_sel, label).clicked() {
                                pick = Some(id.clone());
                            }
                        }
                        if let Some(id) = pick {
                            self.select_vehicle(&id);
                        }
                    });
                });
            });

            // ---- Right: details + options ----
            columns[1].push_id("detail_col", |ui| {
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
                ui.separator();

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
                        ui.label("Insurance:");
                        ui.monospace(format!(
                            "{} — {} ({} cover)",
                            Self::str_field(&summary, "insurance_label"),
                            Self::num_field(&summary, "insured_value"),
                            Self::num_field(&summary, "insurance_type"),
                        ));
                        ui.end_row();
                        ui.label("Roadworthy:");
                        ui.monospace(format!(
                            "{} · {} · {} seat(s)",
                            Self::str_field(&summary, "roadworthy"),
                            Self::str_field(&summary, "emissions"),
                            Self::num_field(&summary, "seats"),
                        ));
                        ui.end_row();
                    });
                ui.separator();

                ui.label(egui::RichText::new("OPTIONS").small().heading());
                ui.label(
                    egui::RichText::new("Pick a part per block — preview only for now.")
                        .small()
                        .weak(),
                );
                egui::ScrollArea::vertical()
                    .id_source("options_scroll")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        for block in CONFIGURABLE_BLOCKS {
                            self.option_row(ctx, ui, &def_id, block);
                        }
                    });

                if !self.spawn_report.is_empty() {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(&self.spawn_report)
                            .small()
                            .monospace(),
                    );
                }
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

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(block).strong().small().monospace());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Find display label for current key.
                let current_label = options
                    .iter()
                    .find(|(k, _)| *k == current)
                    .map(|(_, label)| label.clone())
                    .unwrap_or_else(|| current.clone());
                egui::ComboBox::from_id_source(format!("opt_{}", block))
                    .selected_text(current_label)
                    .width(220.0)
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
        });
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
