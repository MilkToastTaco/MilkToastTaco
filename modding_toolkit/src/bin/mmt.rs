//! Standalone visual MML editor prototype.

use eframe::egui;
use mtt_modding_toolkit::fs_converter::{convert_fs22, ConversionReport, SourceGame};
use mtt_modding_toolkit::mml::{
    generate_mml, parse_mml, starter_graph, Connection, MmlGraph, NodeDefinition, NodeLibrary,
    NodePosition, PinDefinition, PinDirection, PinType, NODE_DEFINITIONS_XML,
};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

const NODE_WIDTH: f32 = 230.0;
const NODE_HEADER: f32 = 38.0;
const PIN_ROW: f32 = 23.0;
const GRAPH_HISTORY_LIMIT: usize = 100;
const MAX_PROJECT_ENTRIES: usize = 5000;
const MAX_PROJECT_DEPTH: usize = 24;

fn converter_log_color(line: &str) -> Option<egui::Color32> {
    let color = if line.starts_with("ERROR:") || line.starts_with("Conversion failed:") {
        egui::Color32::from_rgb(245, 105, 105)
    } else if line.starts_with("WARNING:")
        || line.starts_with("FS25 conversion is work in progress.")
    {
        egui::Color32::from_rgb(255, 170, 70)
    } else if line.starts_with("Scanned:") {
        egui::Color32::from_rgb(100, 170, 255)
    } else if line.starts_with("Checked") {
        egui::Color32::from_rgb(80, 201, 190)
    } else if line.starts_with("Copied unchanged:")
        || line.starts_with("Installed converted mod at")
        || line.starts_with("Conversion finished:")
    {
        egui::Color32::from_rgb(130, 200, 130)
    } else if line.starts_with("Output folder:") {
        egui::Color32::from_rgb(180, 180, 195)
    } else if line.starts_with("Starting FS22 conversion") {
        egui::Color32::from_rgb(190, 150, 240)
    } else {
        return None;
    };
    Some(color)
}

fn main() -> eframe::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let open_converter = args
        .iter()
        .any(|argument| argument.to_string_lossy() == "--fs-converter");
    let initial_path = args
        .into_iter()
        .find(|argument| argument.to_string_lossy() != "--fs-converter")
        .map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([900.0, 620.0])
            .with_title("Milk Toast Taco Modding Toolkit"),
        ..Default::default()
    };
    eframe::run_native(
        "Milk Toast Taco Modding Toolkit",
        options,
        Box::new(move |_cc| Box::new(MmtApp::new_with_page(initial_path, open_converter))),
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ToolkitPage {
    #[default]
    MmlEditor,
    FsConverter,
}

enum ConverterMessage {
    Log(String),
    Finished(ConversionReport),
}

#[derive(Clone, PartialEq, Eq)]
struct PinReference {
    node_id: u64,
    pin_id: String,
    direction: PinDirection,
    label: String,
}

struct PinGesture {
    pin: PinReference,
    origin: egui::Pos2,
    dragged: bool,
}

struct NodeDrag {
    node_id: u64,
    origin: egui::Pos2,
    position: NodePosition,
    graph_before: MmlGraph,
}

struct QuickAddPopup {
    screen_position: egui::Pos2,
    graph_position: NodePosition,
    search: String,
    needs_focus: bool,
}

struct ProjectEntry {
    relative_path: PathBuf,
    depth: usize,
    is_directory: bool,
    is_mml_script: bool,
}

#[derive(Default)]
struct ProjectScan {
    root: PathBuf,
    entries: Vec<ProjectEntry>,
    scripts: Vec<PathBuf>,
    warnings: Vec<String>,
    truncated: bool,
}

#[derive(Default)]
struct NewModDraft {
    name: String,
    author: String,
    version: String,
    description: String,
    required_mtt_version: String,
    release_date: String,
    license: String,
    error: Option<String>,
}

#[derive(Default)]
struct GraphHistory {
    undo: Vec<MmlGraph>,
    redo: Vec<MmlGraph>,
}

impl GraphHistory {
    fn record_change(&mut self, before: MmlGraph, after: &MmlGraph) {
        if before == *after {
            return;
        }
        self.undo.push(before);
        if self.undo.len() > GRAPH_HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn undo(&mut self, graph: &mut MmlGraph) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(graph, previous));
        true
    }

    fn redo(&mut self, graph: &mut MmlGraph) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(graph, next));
        true
    }

    fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

enum CanvasHit {
    Pin(PinReference),
    Node(u64, NodePosition),
}

struct MmtApp {
    active_page: ToolkitPage,
    library: Option<NodeLibrary>,
    graph: MmlGraph,
    selected_node: Option<u64>,
    connecting_from: Option<PinReference>,
    pin_gesture: Option<PinGesture>,
    node_drag: Option<NodeDrag>,
    quick_add: Option<QuickAddPopup>,
    history: GraphHistory,
    node_search: String,
    file_path: String,
    show_welcome: bool,
    project_root: Option<PathBuf>,
    project_entries: Vec<ProjectEntry>,
    new_script_dialog_open: bool,
    new_script_needs_focus: bool,
    new_script_name: String,
    new_script_error: Option<String>,
    new_mod_dialog_open: bool,
    new_mod_needs_focus: bool,
    new_mod_draft: NewModDraft,
    save_blocked: bool,
    status: String,
    source_preview: String,
    converter_source: String,
    converter_game: SourceGame,
    converter_log: Vec<String>,
    converter_receiver: Option<Receiver<ConverterMessage>>,
    converter_running: bool,
    converter_report: Option<ConversionReport>,
}

impl MmtApp {
    #[cfg(test)]
    fn new(initial_path: Option<PathBuf>) -> Self {
        Self::new_with_page(initial_path, false)
    }

    fn new_with_page(initial_path: Option<PathBuf>, open_converter: bool) -> Self {
        let (library, graph, mut status) = match NodeLibrary::from_xml(NODE_DEFINITIONS_XML) {
            Ok(library) => match starter_graph(&library) {
                Ok(graph) => (Some(library), graph, "Sample graph ready.".to_string()),
                Err(error) => (Some(library), MmlGraph::default(), error),
            },
            Err(error) => (None, MmlGraph::default(), error),
        };
        let mut app = Self {
            active_page: if open_converter {
                ToolkitPage::FsConverter
            } else {
                ToolkitPage::MmlEditor
            },
            library,
            graph,
            selected_node: None,
            connecting_from: None,
            pin_gesture: None,
            node_drag: None,
            quick_add: None,
            history: GraphHistory::default(),
            node_search: String::new(),
            file_path: String::new(),
            show_welcome: initial_path.is_none() && !open_converter,
            project_root: None,
            project_entries: Vec::new(),
            new_script_dialog_open: false,
            new_script_needs_focus: false,
            new_script_name: "new_script".to_string(),
            new_script_error: None,
            new_mod_dialog_open: false,
            new_mod_needs_focus: false,
            new_mod_draft: NewModDraft {
                version: "1.0.0".to_string(),
                ..Default::default()
            },
            save_blocked: false,
            status: std::mem::take(&mut status),
            source_preview: String::new(),
            converter_source: String::new(),
            converter_game: SourceGame::Fs22,
            converter_log: Vec::new(),
            converter_receiver: None,
            converter_running: false,
            converter_report: None,
        };
        if let Some(path) = initial_path {
            if path.is_dir() {
                app.open_mod_project(path);
            } else {
                app.open_script_file(path);
            }
        }
        app
    }

    fn show_startup_screen(&mut self, ctx: &egui::Context) {
        let mut open_file = false;
        let mut open_mod = false;
        let mut new_graph = false;
        let mut new_mod = false;
        let mut open_converter = false;
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(70.0);
                ui.heading("Welcome to the MTT Modding Toolkit");
                ui.add_space(10.0);
                ui.label("Open a script or start exploring an MTT mod.");
                ui.add_space(24.0);
                open_file = ui
                    .add_sized(
                        [280.0, 40.0],
                        egui::Button::new("Open an individual MML file"),
                    )
                    .clicked();
                ui.add_space(8.0);
                open_mod = ui
                    .add_sized([280.0, 40.0], egui::Button::new("Open an MTT Mod folder"))
                    .clicked();
                ui.add_space(8.0);
                new_mod = ui
                    .add_sized([280.0, 40.0], egui::Button::new("Create new Mod"))
                    .clicked();
                ui.add_space(8.0);
                open_converter = ui
                    .add_sized(
                        [280.0, 40.0],
                        egui::Button::new("Convert a Farming Simulator Mod"),
                    )
                    .clicked();
                ui.add_space(8.0);
                new_graph = ui.button("Start with a blank graph").clicked();
                ui.add_space(20.0);
                ui.label(&self.status);
            });
        });
        if open_file {
            self.choose_script_file();
        }
        if open_mod {
            self.choose_mod_folder();
        }
        if new_mod {
            self.begin_new_mod_dialog();
        }
        if open_converter {
            self.show_welcome = false;
            self.active_page = ToolkitPage::FsConverter;
        }
        if new_graph {
            self.show_welcome = false;
            self.graph = MmlGraph::default();
            self.history.clear();
            self.save_blocked = false;
            self.status = "New graph. Add an event node to begin.".to_string();
        }
        self.show_new_mod_dialog(ctx);
    }

    fn choose_fs_mod_folder(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Choose an extracted Farming Simulator mod folder")
            .pick_folder()
        {
            self.converter_source = path.display().to_string();
            self.converter_report = None;
        }
    }

    fn choose_fs_mod_zip(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Choose a Farming Simulator mod ZIP")
            .add_filter("Farming Simulator mod archives", &["zip"])
            .pick_file()
        {
            self.converter_source = path.display().to_string();
            self.converter_report = None;
        }
    }

    fn start_fs_conversion(&mut self) {
        if self.converter_game != SourceGame::Fs22 {
            self.converter_log
                .push("FS25 conversion is work in progress.".to_string());
            return;
        }
        let source = self.converter_source.trim();
        if source.is_empty() {
            self.converter_log
                .push("ERROR: Choose an FS22 mod folder or ZIP first.".to_string());
            return;
        }
        let source = PathBuf::from(source);
        let mods_root = match mtt_modding::mods_dir() {
            Ok(directory) => directory,
            Err(error) => {
                self.converter_log
                    .push(format!("ERROR: Cannot find the MTT mods folder: {error}"));
                return;
            }
        };

        self.converter_log.clear();
        self.converter_report = None;
        self.converter_log
            .push(format!("Output folder: {}", mods_root.display()));
        let (sender, receiver) = mpsc::channel();
        self.converter_receiver = Some(receiver);
        self.converter_running = true;
        let worker = thread::Builder::new()
            .name("mtt-fs22-converter".to_string())
            .spawn(move || {
                let report = convert_fs22(&source, &mods_root, |line| {
                    let _ = sender.send(ConverterMessage::Log(line));
                });
                let _ = sender.send(ConverterMessage::Finished(report));
            });
        if let Err(error) = worker {
            self.converter_running = false;
            self.converter_receiver = None;
            self.converter_log
                .push(format!("ERROR: Could not start conversion: {error}"));
        }
    }

    fn poll_fs_conversion(&mut self) {
        let mut finished = false;
        if let Some(receiver) = &self.converter_receiver {
            // Drain in batches so a large package cannot monopolize one UI frame.
            for _ in 0..2000 {
                match receiver.try_recv() {
                    Ok(ConverterMessage::Log(line)) => self.converter_log.push(line),
                    Ok(ConverterMessage::Finished(report)) => {
                        self.converter_report = Some(report);
                        self.converter_running = false;
                        finished = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.converter_log
                            .push("ERROR: Conversion worker stopped unexpectedly.".to_string());
                        self.converter_running = false;
                        finished = true;
                        break;
                    }
                }
            }
        }
        if finished {
            self.converter_receiver = None;
        }
    }

    fn show_fs_converter(&mut self, ctx: &egui::Context) {
        let mut show_mml = false;
        let mut choose_folder = false;
        let mut choose_zip = false;
        let mut start_conversion = false;
        egui::TopBottomPanel::top("fs_converter_toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("MTT Modding Toolkit");
                ui.separator();
                ui.label("FS Mod Converter");
                if ui.button("MML Editor").clicked() {
                    show_mml = true;
                }
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Convert a Farming Simulator Mod");
            ui.label(
                "The converter creates a native MTT mod folder, translates descriptor metadata, and preserves the original package files.",
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("Source game:");
                ui.selectable_value(
                    &mut self.converter_game,
                    SourceGame::Fs22,
                    "Farming Simulator 22",
                );
                ui.selectable_value(
                    &mut self.converter_game,
                    SourceGame::Fs25,
                    "Farming Simulator 25",
                );
            });
            if self.converter_game == SourceGame::Fs25 {
                ui.colored_label(
                    egui::Color32::from_rgb(240, 190, 90),
                    "FS25 conversion is work in progress. Choose FS22 to convert a mod.",
                );
            } else {
                ui.label("FS22 is currently supported. FS25 is work in progress.");
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Selected mod:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.converter_source)
                        .desired_width(f32::INFINITY)
                        .hint_text("Choose an extracted mod folder or .zip"),
                );
            });
            ui.horizontal(|ui| {
                choose_folder = ui.button("Choose Folder").clicked();
                choose_zip = ui.button("Choose ZIP").clicked();
                let can_convert = !self.converter_running
                    && self.converter_game == SourceGame::Fs22
                    && !self.converter_source.trim().is_empty();
                start_conversion = ui
                    .add_enabled(can_convert, egui::Button::new("Convert to MTT Mod"))
                    .clicked();
            });
            let mods_directory = mtt_modding::mods_dir()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|error| format!("Unavailable: {error}"));
            ui.label(format!("Converted mods are installed in: {mods_directory}"));
            ui.add_space(8.0);
            if self.converter_running {
                ui.label("Conversion is running; progress appears below.");
            }
            if let Some(report) = &self.converter_report {
                let outcome = if report.success {
                    "Conversion completed"
                } else {
                    "Conversion failed"
                };
                ui.heading(outcome);
                ui.label(format!(
                    "{} file(s) scanned · {} copied · {} warning(s) · {} error(s)",
                    report.files_scanned, report.files_copied, report.warnings, report.errors
                ));
                if let Some(output) = &report.output_dir {
                    ui.label(format!("Installed at: {}", output.display()));
                }
            }
            ui.separator();
            let log_count = self.converter_log.len();
            ui.horizontal(|ui| {
                ui.label("Conversion activity");
                ui.with_layout(
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        if ui
                            .add_enabled(log_count > 0, egui::Button::new("Copy output"))
                            .on_hover_text("Copy the full conversion log to the clipboard")
                            .clicked()
                        {
                            ui.ctx().copy_text(self.converter_log.join("\n"));
                        }
                    },
                );
            });
            let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show_rows(ui, row_height, log_count, |ui, row_range| {
                    for row in row_range {
                        let line = &self.converter_log[row];
                        let color =
                            converter_log_color(line).unwrap_or_else(|| ui.visuals().text_color());
                        ui.add(
                            egui::Label::new(egui::RichText::new(line).monospace().color(color))
                                .wrap(false),
                        );
                    }
                });
        });
        if choose_folder {
            self.choose_fs_mod_folder();
        }
        if choose_zip {
            self.choose_fs_mod_zip();
        }
        if start_conversion {
            self.start_fs_conversion();
        }
        if show_mml {
            self.active_page = ToolkitPage::MmlEditor;
        }
    }

    fn open_script_file(&mut self, path: PathBuf) {
        self.show_welcome = false;
        self.project_root = None;
        self.project_entries.clear();
        self.file_path = path.display().to_string();
        self.load_script();
    }

    fn open_project_script(&mut self, path: PathBuf) {
        self.show_welcome = false;
        self.file_path = path.display().to_string();
        self.load_script();
    }

    fn choose_script_file(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("MML scripts", &["mml"])
            .pick_file()
        {
            self.open_script_file(path);
        }
    }

    fn choose_mod_folder(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open MTT Mod Folder")
            .pick_folder()
        {
            self.open_mod_project(path);
        }
    }

    fn open_mod_project(&mut self, folder: PathBuf) {
        let scan = match scan_mod_project(&folder) {
            Ok(scan) => scan,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        let project_root = scan.root.clone();
        let first_script = scan.scripts.first().map(|path| project_root.join(path));
        let scan_warnings = scan.warnings.clone();
        let scan_truncated = scan.truncated;
        self.project_root = Some(project_root);
        self.project_entries = scan.entries;
        self.show_welcome = false;
        if let Some(path) = first_script {
            self.open_project_script(path);
        } else {
            self.file_path.clear();
            self.graph = MmlGraph::default();
            self.history.clear();
            self.selected_node = None;
            self.connecting_from = None;
            self.pin_gesture = None;
            self.node_drag = None;
            self.save_blocked = false;
            self.status = "Mod opened. No MML scripts were found.".to_string();
        }
        self.append_project_scan_warnings(&scan_warnings, scan_truncated);
    }

    fn append_project_scan_warnings(&mut self, warnings: &[String], truncated: bool) {
        let mut notices: Vec<String> = warnings.iter().take(3).cloned().collect();
        if warnings.len() > notices.len() {
            notices.push(format!(
                "{} additional project entries could not be read",
                warnings.len() - notices.len()
            ));
        }
        if truncated {
            notices.push(format!(
                "file listing was limited to {MAX_PROJECT_ENTRIES} entries or {MAX_PROJECT_DEPTH} folder levels"
            ));
        }
        if !notices.is_empty() {
            self.status = format!("{} Project Explorer: {}", self.status, notices.join("; "));
        }
    }

    fn begin_new_script_dialog(&mut self) {
        self.new_script_name = "new_script".to_string();
        self.new_script_error = None;
        self.new_script_dialog_open = true;
        self.new_script_needs_focus = true;
    }

    fn create_project_script(&mut self) {
        let Some(project_root) = self.project_root.clone() else {
            self.new_script_error = Some("Open an MTT Mod before creating a script.".to_string());
            return;
        };
        let file_name = match mml_script_file_name(&self.new_script_name) {
            Ok(file_name) => file_name,
            Err(error) => {
                self.status = error.clone();
                self.new_script_error = Some(error);
                return;
            }
        };
        let scripts_folder = project_root.join("scripts");
        if let Err(error) = fs::create_dir_all(&scripts_folder) {
            let message = format!(
                "Could not create the mod's scripts folder '{}': {error}",
                scripts_folder.display()
            );
            self.status = message.clone();
            self.new_script_error = Some(message);
            return;
        }
        let path = scripts_folder.join(file_name);
        let file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let message = format!("A script named '{}' already exists.", path.display());
                self.status = message.clone();
                self.new_script_error = Some(message);
                return;
            }
            Err(error) => {
                let message = format!("Could not create '{}': {error}", path.display());
                self.status = message.clone();
                self.new_script_error = Some(message);
                return;
            }
        };
        drop(file);
        self.new_script_dialog_open = false;
        self.new_script_needs_focus = false;
        self.new_script_error = None;
        self.open_project_script(path.clone());
        if self.save_blocked {
            return;
        }
        match self.refresh_project_explorer() {
            Ok(()) => self.status = format!("Created and opened '{}'.", path.display()),
            Err(error) => {
                self.status = format!(
                    "Created and opened '{}', but could not refresh Project Explorer: {error}",
                    path.display()
                );
            }
        }
    }

    fn refresh_project_explorer(&mut self) -> Result<(), String> {
        let Some(root) = self.project_root.clone() else {
            return Ok(());
        };
        let scan = scan_mod_project(&root)?;
        self.project_root = Some(scan.root.clone());
        self.project_entries = scan.entries;
        self.append_project_scan_warnings(&scan.warnings, scan.truncated);
        Ok(())
    }

    fn show_new_script_dialog(&mut self, ctx: &egui::Context) {
        if !self.new_script_dialog_open {
            return;
        }
        let mut open = true;
        let mut create = false;
        let mut cancel = false;
        let mut request_focus = self.new_script_needs_focus;
        egui::Window::new("New MML Script")
            .id(egui::Id::new("new_mml_script_dialog"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label("The script will be created in this mod's scripts folder.");
                ui.horizontal(|ui| {
                    ui.label("Name");
                    let name = ui.add(
                        egui::TextEdit::singleline(&mut self.new_script_name)
                            .desired_width(220.0)
                            .hint_text("my_script"),
                    );
                    if request_focus {
                        name.request_focus();
                        request_focus = false;
                    }
                    if !self
                        .new_script_name
                        .trim()
                        .to_ascii_lowercase()
                        .ends_with(".mml")
                    {
                        ui.label(".mml");
                    }
                    if name.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                        create = true;
                    }
                });
                if let Some(error) = &self.new_script_error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                }
                ui.horizontal(|ui| {
                    create |= ui.button("Create").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        self.new_script_dialog_open = open && !cancel;
        self.new_script_needs_focus = request_focus;
        if create && self.new_script_dialog_open {
            self.create_project_script();
        }
    }

    fn begin_new_mod_dialog(&mut self) {
        self.new_mod_draft = NewModDraft {
            version: "1.0.0".to_string(),
            ..Default::default()
        };
        self.new_mod_dialog_open = true;
        self.new_mod_needs_focus = true;
    }

    fn create_new_mod(&mut self) {
        let mods_root = match mtt_modding::mods_dir() {
            Ok(path) => path,
            Err(error) => {
                self.new_mod_draft.error =
                    Some(format!("Could not find the user mods folder: {error}"));
                return;
            }
        };
        let folder = match create_mod_project(&mods_root, &self.new_mod_draft) {
            Ok(folder) => folder,
            Err(error) => {
                self.status = error.clone();
                self.new_mod_draft.error = Some(error);
                return;
            }
        };
        let name = self.new_mod_draft.name.trim().to_string();
        self.new_mod_dialog_open = false;
        self.new_mod_needs_focus = false;
        self.open_mod_project(folder.clone());
        self.status = format!("Created '{name}' in '{}'.", folder.display());
    }

    fn show_new_mod_dialog(&mut self, ctx: &egui::Context) {
        if !self.new_mod_dialog_open {
            return;
        }
        let mut open = true;
        let mut create = false;
        let mut cancel = false;
        egui::Window::new("Create New Mod")
            .id(egui::Id::new("new_mod_dialog"))
            .collapsible(false)
            .resizable(true)
            .default_width(460.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label("The mod will be created in your Milk Toast Taco mods folder.");
                if let Ok(path) = mtt_modding::mods_dir() {
                    ui.small(path.display().to_string());
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(500.0)
                    .show(ui, |ui| {
                        ui.label("Name *");
                        let name = ui.add(
                            egui::TextEdit::singleline(&mut self.new_mod_draft.name)
                                .desired_width(f32::INFINITY)
                                .hint_text("My Mod"),
                        );
                        if self.new_mod_needs_focus {
                            name.request_focus();
                            self.new_mod_needs_focus = false;
                        }
                        if let Ok(folder_name) = mod_folder_name(&self.new_mod_draft.name) {
                            ui.small(format!("Folder and mod ID: {folder_name}"));
                        }

                        ui.add_space(8.0);
                        ui.label("Author *");
                        ui.text_edit_singleline(&mut self.new_mod_draft.author);

                        ui.add_space(8.0);
                        ui.label("Version *");
                        ui.text_edit_singleline(&mut self.new_mod_draft.version);

                        ui.add_space(8.0);
                        ui.label("Description");
                        ui.add(
                            egui::TextEdit::multiline(&mut self.new_mod_draft.description)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );

                        ui.add_space(8.0);
                        ui.label("Required MTT version (optional)");
                        ui.text_edit_singleline(&mut self.new_mod_draft.required_mtt_version);

                        ui.add_space(8.0);
                        ui.label("Release date (optional)");
                        ui.text_edit_singleline(&mut self.new_mod_draft.release_date);

                        ui.add_space(8.0);
                        ui.label("Licence (optional)");
                        ui.text_edit_singleline(&mut self.new_mod_draft.license);
                    });
                if let Some(error) = &self.new_mod_draft.error {
                    ui.add_space(8.0);
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    create = ui.button("Create Mod").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        self.new_mod_dialog_open = open && !cancel;
        if create && self.new_mod_dialog_open {
            self.create_new_mod();
        }
    }

    fn load_script(&mut self) {
        let path = PathBuf::from(self.file_path.trim());
        if self.file_path.trim().is_empty() {
            self.status = "Enter the path to an .mml file first.".to_string();
            return;
        }
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) => {
                self.save_blocked = true;
                self.status = format!("Could not read '{}': {error}", path.display());
                return;
            }
        };
        let Some(library) = self.library.as_ref() else {
            self.status = "Node definitions could not be loaded.".to_string();
            return;
        };
        match parse_mml(&source, library) {
            Ok(graph) => {
                self.graph = graph;
                self.history.clear();
                self.selected_node = None;
                self.connecting_from = None;
                self.pin_gesture = None;
                self.node_drag = None;
                self.save_blocked = false;
                self.status = format!("Loaded '{}'.", path.display());
            }
            Err(error) => {
                self.save_blocked = true;
                self.status = format!("Could not import '{}': {error}", path.display());
            }
        }
    }

    fn save_script(&mut self) {
        if self.save_blocked {
            self.status =
                "This file could not be imported. Start a new graph or load a supported file before saving."
                    .to_string();
            return;
        }
        let path = if self.file_path.trim().is_empty() {
            let Some(path) = rfd::FileDialog::new()
                .add_filter("MML scripts", &["mml"])
                .set_file_name("new_script.mml")
                .save_file()
            else {
                return;
            };
            self.file_path = path.display().to_string();
            path
        } else {
            PathBuf::from(self.file_path.trim())
        };
        let Some(library) = self.library.as_ref() else {
            self.status = "Node definitions could not be loaded.".to_string();
            return;
        };
        let source = match generate_mml(&self.graph, library) {
            Ok(source) => source,
            Err(error) => {
                self.status = format!("Cannot save yet: {error}");
                return;
            }
        };
        match fs::write(&path, source.as_bytes()) {
            Ok(()) => self.status = format!("Saved '{}'.", path.display()),
            Err(error) => {
                self.status = format!("Could not write '{}': {error}", path.display());
            }
        }
    }

    fn add_node(&mut self, definition_id: &str) {
        let index = self.graph.nodes.len();
        let position = NodePosition {
            x: 45.0 + (index % 3) as f32 * 55.0,
            y: 45.0 + (index / 3) as f32 * 125.0,
        };
        self.add_node_at(definition_id, position);
    }

    fn add_node_at(&mut self, definition_id: &str, position: NodePosition) {
        let before = self.graph.clone();
        let Some(library) = self.library.as_ref() else {
            return;
        };
        match self.graph.add_node(library, definition_id, position) {
            Ok(id) => {
                self.record_graph_change(before);
                self.selected_node = Some(id);
                self.status = "Node added. Drag it into place and connect its pins.".to_string();
            }
            Err(error) => self.status = error,
        }
    }

    fn confirm_quick_add(&mut self) {
        let Some(popup) = self.quick_add.as_ref() else {
            return;
        };
        let Some(library) = self.library.as_ref() else {
            return;
        };
        let Some(definition_id) = filtered_node_definitions(library, &popup.search)
            .first()
            .map(|definition| definition.id.clone())
        else {
            self.status = "No nodes match that search.".to_string();
            return;
        };
        let position = popup.graph_position;
        self.quick_add = None;
        self.add_node_at(&definition_id, position);
    }

    fn show_quick_add(&mut self, ctx: &egui::Context) {
        let Some(mut popup) = self.quick_add.take() else {
            return;
        };
        let mut selected_definition = None;
        let mut enter_requested = false;
        let library = self.library.as_ref();
        egui::Area::new(egui::Id::new("quick_add_popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(popup.screen_position)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(260.0);
                    ui.label("Add a node");
                    let search = ui.add(
                        egui::TextEdit::singleline(&mut popup.search)
                            .desired_width(f32::INFINITY)
                            .hint_text("Search nodes..."),
                    );
                    if popup.needs_focus {
                        search.request_focus();
                        popup.needs_focus = false;
                    }
                    ui.separator();

                    let definitions = library
                        .map(|library| filtered_node_definitions(library, &popup.search))
                        .unwrap_or_default();
                    if definitions.is_empty() {
                        ui.weak("No nodes match that search.");
                    } else {
                        egui::ScrollArea::vertical()
                            .max_height(280.0)
                            .show(ui, |ui| {
                                for definition in definitions {
                                    let color = category_color(&definition.category);
                                    let response = ui.add_sized(
                                        [ui.available_width(), 26.0],
                                        egui::Button::new(
                                            egui::RichText::new(format!(
                                                "{}  ·  {}",
                                                definition.title, definition.category
                                            ))
                                            .color(color),
                                        )
                                        .fill(color.gamma_multiply(0.16)),
                                    );
                                    if response.clicked() {
                                        selected_definition = Some(definition.id.clone());
                                    }
                                    response.on_hover_text(&definition.description);
                                }
                            });
                        if selected_definition.is_none()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        {
                            enter_requested = true;
                        }
                    }
                });
            });
        if enter_requested {
            self.quick_add = Some(popup);
            self.confirm_quick_add();
        } else if let Some(definition_id) = selected_definition {
            let position = popup.graph_position;
            self.add_node_at(&definition_id, position);
        } else {
            self.quick_add = Some(popup);
        }
    }

    fn connect_pins(&mut self, first: &PinReference, second: &PinReference) {
        let (source, target) = match (first.direction, second.direction) {
            (PinDirection::Output, PinDirection::Input) => (first, second),
            (PinDirection::Input, PinDirection::Output) => (second, first),
            _ => {
                self.status = "Wires must connect an output pin to an input pin.".to_string();
                return;
            }
        };
        let Some(library) = self.library.as_ref() else {
            return;
        };
        let before = self.graph.clone();
        match self.graph.connect(
            library,
            source.node_id,
            &source.pin_id,
            target.node_id,
            &target.pin_id,
        ) {
            Ok(()) => {
                self.record_graph_change(before);
                self.status = format!("Connected to '{}'.", target.label);
            }
            Err(error) => self.status = error,
        }
    }

    fn record_graph_change(&mut self, before: MmlGraph) {
        self.history.record_change(before, &self.graph);
    }

    fn undo_graph_change(&mut self) {
        if self.history.undo(&mut self.graph) {
            self.selected_node = None;
            self.connecting_from = None;
            self.pin_gesture = None;
            self.node_drag = None;
            self.status = "Undid the last change.".to_string();
        }
    }

    fn redo_graph_change(&mut self) {
        if self.history.redo(&mut self.graph) {
            self.selected_node = None;
            self.connecting_from = None;
            self.pin_gesture = None;
            self.node_drag = None;
            self.status = "Redid the last change.".to_string();
        }
    }

    fn apply_history_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let action = ctx.input_mut(|input| {
            let modifiers = input.modifiers;
            if !input.key_pressed(egui::Key::Z) || !(modifiers.ctrl || modifiers.mac_cmd) {
                return None;
            }
            input.consume_key(egui::Modifiers::NONE, egui::Key::Z);
            Some(modifiers.shift)
        });
        match action {
            Some(true) => self.redo_graph_change(),
            Some(false) => self.undo_graph_change(),
            None => {}
        }
    }

    fn canvas_hit(&self, canvas_rect: egui::Rect, pos: egui::Pos2) -> Option<CanvasHit> {
        if !canvas_rect.contains(pos) {
            return None;
        }
        let library = self.library.as_ref()?;
        // Reverse paint order so an overlapping node obscures the nodes underneath.
        for node in self.graph.nodes.iter().rev() {
            let Some(definition) = library.get(&node.definition_id) else {
                continue;
            };
            let node_min = canvas_rect.min + egui::vec2(node.position.x, node.position.y);
            for pin in &definition.pins {
                let center = pin_screen_position(node_min, definition, pin);
                if egui::Rect::from_center_size(center, egui::vec2(22.0, 22.0)).contains(pos) {
                    return Some(CanvasHit::Pin(PinReference {
                        node_id: node.instance_id,
                        pin_id: pin.id.clone(),
                        direction: pin.direction,
                        label: pin.label.clone(),
                    }));
                }
            }
            if egui::Rect::from_min_size(node_min, node_size(definition)).contains(pos) {
                return Some(CanvasHit::Node(node.instance_id, node.position));
            }
        }
        None
    }

    fn handle_canvas_input(&mut self, ui: &egui::Ui, canvas_rect: egui::Rect) {
        let (pos, pressed, released, down, secondary_pressed) = ui.input(|input| {
            (
                input.pointer.interact_pos(),
                input.pointer.button_pressed(egui::PointerButton::Primary),
                input.pointer.button_released(egui::PointerButton::Primary),
                input.pointer.primary_down(),
                input.pointer.button_pressed(egui::PointerButton::Secondary),
            )
        });
        if secondary_pressed {
            if let Some(pos) = pos {
                if canvas_rect.contains(pos) && self.canvas_hit(canvas_rect, pos).is_none() {
                    let graph_position = pos - canvas_rect.min;
                    self.quick_add = Some(QuickAddPopup {
                        screen_position: pos,
                        graph_position: NodePosition {
                            x: graph_position.x.max(0.0),
                            y: graph_position.y.max(0.0),
                        },
                        search: String::new(),
                        needs_focus: true,
                    });
                    self.connecting_from = None;
                    self.selected_node = None;
                }
            }
        }
        if pressed {
            if let Some(pos) = pos {
                if canvas_rect.contains(pos) {
                    match self.canvas_hit(canvas_rect, pos) {
                        Some(CanvasHit::Pin(pin)) => {
                            self.selected_node = Some(pin.node_id);
                            self.pin_gesture = Some(PinGesture {
                                pin,
                                origin: pos,
                                dragged: false,
                            });
                        }
                        Some(CanvasHit::Node(node_id, position)) => {
                            self.selected_node = Some(node_id);
                            self.node_drag = Some(NodeDrag {
                                node_id,
                                origin: pos,
                                position,
                                graph_before: self.graph.clone(),
                            });
                        }
                        None => {
                            self.selected_node = None;
                            self.connecting_from = None;
                        }
                    }
                }
            }
        }
        if let Some(pos) = pos {
            if let Some(gesture) = &mut self.pin_gesture {
                gesture.dragged |= gesture.origin.distance(pos) > 4.0;
            }
            if let Some(drag) = &self.node_drag {
                if let Some(node) = self.graph.node_mut(drag.node_id) {
                    let delta = pos - drag.origin;
                    node.position.x = (drag.position.x + delta.x).max(0.0);
                    node.position.y = (drag.position.y + delta.y).max(0.0);
                }
            }
        }
        let completed_drag = if released || !down {
            self.node_drag.take()
        } else {
            None
        };
        if released {
            if let Some(gesture) = self.pin_gesture.take() {
                if gesture.dragged {
                    self.connecting_from = None;
                    match pos.and_then(|pos| self.canvas_hit(canvas_rect, pos)) {
                        Some(CanvasHit::Pin(target)) => self.connect_pins(&gesture.pin, &target),
                        _ => {
                            self.status = "Wire cancelled; release on a pin to connect.".to_string()
                        }
                    }
                } else if let Some(first) = self.connecting_from.take() {
                    if first == gesture.pin {
                        self.status = "Wire cancelled.".to_string();
                    } else {
                        self.connect_pins(&first, &gesture.pin);
                    }
                } else {
                    self.status = format!("Choose a compatible pin for '{}'.", gesture.pin.label);
                    self.connecting_from = Some(gesture.pin);
                }
            }
        } else if !down {
            self.pin_gesture = None;
        }
        if let Some(drag) = completed_drag {
            self.record_graph_change(drag.graph_before);
        }
    }

    fn draw_canvas(&mut self, ui: &mut egui::Ui) {
        let (canvas_rect, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        self.handle_canvas_input(ui, canvas_rect);
        let Some(library) = self.library.as_ref() else {
            ui.painter_at(canvas_rect).text(
                canvas_rect.center(),
                egui::Align2::CENTER_CENTER,
                &self.status,
                egui::FontId::proportional(14.0),
                egui::Color32::LIGHT_RED,
            );
            return;
        };

        let painter = ui.painter_at(canvas_rect);
        painter.rect_filled(canvas_rect, 0.0, egui::Color32::from_rgb(24, 27, 34));
        draw_grid(&painter, canvas_rect);

        for wire in &self.graph.connections {
            draw_connection(&painter, canvas_rect.min, &self.graph, library, wire);
        }

        for node in &self.graph.nodes {
            let Some(definition) = library.get(&node.definition_id) else {
                continue;
            };
            let size = node_size(definition);
            let node_rect = egui::Rect::from_min_size(
                canvas_rect.min + egui::vec2(node.position.x, node.position.y),
                size,
            );
            let is_selected = self.selected_node == Some(node.instance_id);
            painter.rect_filled(
                node_rect,
                7.0,
                if is_selected {
                    egui::Color32::from_rgb(51, 60, 76)
                } else {
                    egui::Color32::from_rgb(39, 44, 54)
                },
            );
            painter.rect_stroke(
                node_rect,
                7.0,
                egui::Stroke::new(
                    if is_selected { 2.0_f32 } else { 1.0_f32 },
                    if is_selected {
                        egui::Color32::from_rgb(92, 161, 255)
                    } else {
                        egui::Color32::from_rgb(82, 91, 106)
                    },
                ),
            );
            painter.rect_filled(
                egui::Rect::from_min_size(node_rect.min, egui::vec2(size.x, NODE_HEADER)),
                7.0,
                category_color(&definition.category),
            );
            painter.text(
                node_rect.min + egui::vec2(12.0, NODE_HEADER / 2.0),
                egui::Align2::LEFT_CENTER,
                &definition.title,
                egui::FontId::proportional(14.0),
                egui::Color32::WHITE,
            );

            for pin in &definition.pins {
                let pin_position = pin_screen_position(node_rect.min, definition, pin);
                let color = pin_color(pin.pin_type);
                painter.circle_filled(pin_position, 6.0, color);
                painter.circle_stroke(
                    pin_position,
                    6.0,
                    egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(19, 21, 26)),
                );
                let (label_position, alignment) = match pin.direction {
                    PinDirection::Input => (
                        pin_position + egui::vec2(12.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                    ),
                    PinDirection::Output => (
                        pin_position - egui::vec2(12.0, 0.0),
                        egui::Align2::RIGHT_CENTER,
                    ),
                };
                painter.text(
                    label_position,
                    alignment,
                    &pin.label,
                    egui::FontId::proportional(12.0),
                    egui::Color32::from_rgb(219, 224, 232),
                );
            }
        }

        let pending_pin = self
            .pin_gesture
            .as_ref()
            .map(|gesture| &gesture.pin)
            .or(self.connecting_from.as_ref());
        if let Some(source) = pending_pin {
            if let Some(node) = self
                .graph
                .nodes
                .iter()
                .find(|node| node.instance_id == source.node_id)
            {
                if let Some(definition) = library.get(&node.definition_id) {
                    if let Some(pin) = definition.pins.iter().find(|pin| pin.id == source.pin_id) {
                        let start = pin_screen_position(
                            canvas_rect.min + egui::vec2(node.position.x, node.position.y),
                            definition,
                            pin,
                        );
                        if let Some(pointer) = ui.ctx().pointer_hover_pos() {
                            painter.line_segment(
                                [start, pointer],
                                egui::Stroke::new(2.0_f32, pin_color(pin.pin_type)),
                            );
                        }
                    }
                }
            }
        }
    }
}

impl eframe::App for MmtApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.show_welcome {
            self.show_startup_screen(ctx);
            return;
        }
        self.poll_fs_conversion();
        if self.converter_running {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if self.active_page == ToolkitPage::FsConverter {
            self.show_fs_converter(ctx);
            return;
        }
        self.apply_history_shortcuts(ctx);
        if !ctx.wants_keyboard_input() && ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            if self.quick_add.take().is_some() {
                self.status = "Node search closed.".to_string();
            } else {
                self.connecting_from = None;
                self.pin_gesture = None;
                self.node_drag = None;
                self.status = "Wire cancelled.".to_string();
            }
        }
        if !ctx.wants_keyboard_input() && ctx.input(|input| input.key_pressed(egui::Key::Delete)) {
            if let Some(id) = self.selected_node.take() {
                let before = self.graph.clone();
                self.graph.remove_node(id);
                self.record_graph_change(before);
                self.connecting_from = None;
                self.pin_gesture = None;
                self.node_drag = None;
                self.status = "Node removed.".to_string();
            }
        }

        let mut load = false;
        let mut save = false;
        let mut new_graph = false;
        let mut open_file = false;
        let mut open_mod = false;
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("MTT Modding Toolkit");
                ui.separator();
                if ui
                    .selectable_label(self.active_page == ToolkitPage::MmlEditor, "MML Editor")
                    .clicked()
                {
                    self.active_page = ToolkitPage::MmlEditor;
                }
                if ui
                    .selectable_label(
                        self.active_page == ToolkitPage::FsConverter,
                        "FS Mod Converter",
                    )
                    .clicked()
                {
                    self.active_page = ToolkitPage::FsConverter;
                }
                ui.separator();
                open_file = ui.button("Open File").clicked();
                open_mod = ui.button("Open Mod").clicked();
                ui.separator();
                ui.label("MML file");
                ui.add(
                    egui::TextEdit::singleline(&mut self.file_path)
                        .desired_width(350.0)
                        .hint_text("path/to/script.mml"),
                );
                load = ui.button("Load").clicked();
                save = ui.button("Save").clicked();
                new_graph = ui.button("New").clicked();
            });
            ui.label(&self.status);
        });
        if open_file {
            self.choose_script_file();
        }
        if open_mod {
            self.choose_mod_folder();
        }
        if load {
            self.load_script();
        }
        if save {
            self.save_script();
        }
        if new_graph {
            let before = self.graph.clone();
            self.graph = MmlGraph::default();
            self.record_graph_change(before);
            self.selected_node = None;
            self.connecting_from = None;
            self.pin_gesture = None;
            self.node_drag = None;
            self.file_path.clear();
            self.save_blocked = false;
            self.status = "New graph. Add an event node to begin.".to_string();
        }

        self.source_preview = self
            .library
            .as_ref()
            .map(|library| match generate_mml(&self.graph, library) {
                Ok(source) => source,
                Err(error) => format!("# Cannot generate yet: {error}"),
            })
            .unwrap_or_default();
        egui::TopBottomPanel::bottom("source_preview")
            .resizable(true)
            .default_height(150.0)
            .show(ctx, |ui| {
                ui.label("Generated MML preview");
                ui.add(
                    egui::TextEdit::multiline(&mut self.source_preview)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(5)
                        .interactive(false)
                        .desired_width(f32::INFINITY),
                );
            });

        let mut add_definition = None;
        egui::SidePanel::left("node_palette")
            .resizable(true)
            .default_width(245.0)
            .show(ctx, |ui| {
                ui.heading("Node Library");
                ui.add(
                    egui::TextEdit::singleline(&mut self.node_search)
                        .desired_width(f32::INFINITY)
                        .hint_text("Search nodes..."),
                );
                ui.separator();
                if let Some(library) = &self.library {
                    let definitions = filtered_node_definitions(library, &self.node_search);
                    ui.label(format!(
                        "{} of {} nodes",
                        definitions.len(),
                        library.definitions.len()
                    ));
                    egui::ScrollArea::vertical()
                        .id_source("node-library-list")
                        .show(ui, |ui| {
                            let mut categories = BTreeMap::new();
                            for definition in definitions {
                                categories
                                    .entry(definition.category.clone())
                                    .or_insert_with(Vec::new)
                                    .push(definition);
                            }
                            if categories.is_empty() {
                                ui.weak("No nodes match that search.");
                            }
                            for (category, definitions) in categories {
                                let color = category_color(&category);
                                egui::CollapsingHeader::new(
                                    egui::RichText::new(format!(
                                        "{}  ({})",
                                        category,
                                        definitions.len()
                                    ))
                                    .color(color),
                                )
                                .id_source(("node-category", &category))
                                .default_open(true)
                                .show(ui, |ui| {
                                    for definition in definitions {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new("●").color(color).size(12.0),
                                            );
                                            let width = (ui.available_width() - 2.0).max(0.0);
                                            let response = ui.add_sized(
                                                [width, 28.0],
                                                egui::Button::new(&definition.title)
                                                    .fill(color.gamma_multiply(0.18))
                                                    .stroke(egui::Stroke::new(
                                                        1.0_f32,
                                                        color.gamma_multiply(0.45),
                                                    )),
                                            );
                                            if response.clicked() {
                                                add_definition = Some(definition.id.clone());
                                            }
                                            response.on_hover_text(&definition.description);
                                        });
                                    }
                                });
                            }
                        });
                }
                ui.separator();
                ui.label("Click a node to add it, then drag it into place.");
                ui.label("Drag between matching pins, or click each pin to connect.");
                ui.label("Press Escape or click empty space to cancel a wire.");
                ui.label("Select a node and press Delete to remove it.");
            });
        if let Some(definition_id) = add_definition {
            self.add_node(&definition_id);
        }

        let library = self.library.as_ref();
        let project_root = self.project_root.as_ref();
        let project_entries = &self.project_entries;
        let current_path = PathBuf::from(self.file_path.trim());
        let graph_before_properties = self.graph.clone();
        let graph = &mut self.graph;
        let selected_node = self.selected_node;
        let mut open_project_script = None;
        let mut start_new_script = false;
        egui::SidePanel::right("node_properties")
            .resizable(true)
            .default_width(225.0)
            .show(ctx, |ui| {
                if let Some(root) = project_root {
                    ui.horizontal(|ui| {
                        ui.heading("Project Explorer");
                        ui.menu_button("+", |ui| {
                            if ui.button("New MML Script").clicked() {
                                start_new_script = true;
                                ui.close_menu();
                            }
                        });
                    });
                    ui.small(root.display().to_string());
                    ui.separator();
                    if project_entries.is_empty() {
                        ui.weak("This mod folder is empty.");
                    } else {
                        egui::ScrollArea::vertical()
                            .id_source("mod-project-files")
                            .max_height(280.0)
                            .show(ui, |ui| {
                                for entry in project_entries {
                                    ui.horizontal(|ui| {
                                        ui.add_space(entry.depth as f32 * 12.0);
                                        let name = entry
                                            .relative_path
                                            .file_name()
                                            .unwrap_or_default()
                                            .to_string_lossy();
                                        let prefix = if entry.is_directory {
                                            "[Folder]"
                                        } else if entry.is_mml_script {
                                            "[MML]"
                                        } else {
                                            "[File]"
                                        };
                                        if entry.is_mml_script {
                                            let path = root.join(&entry.relative_path);
                                            let selected = path == current_path;
                                            if ui
                                                .selectable_label(
                                                    selected,
                                                    format!("{prefix} {name}"),
                                                )
                                                .clicked()
                                            {
                                                open_project_script = Some(path);
                                            }
                                        } else {
                                            ui.label(format!("{prefix} {name}"));
                                        }
                                    });
                                }
                            });
                    }
                    ui.separator();
                }
                ui.heading("Details");
                ui.separator();
                let Some(id) = selected_node else {
                    ui.label("Select a node to edit its values.");
                    return;
                };
                let Some(library) = library else {
                    return;
                };
                let Some(node) = graph.node_mut(id) else {
                    return;
                };
                let Some(definition) = library.get(&node.definition_id) else {
                    return;
                };
                ui.strong(&definition.title);
                ui.label(&definition.description);
                for property in &definition.properties {
                    ui.add_space(8.0);
                    ui.label(&property.label);
                    let value = node
                        .properties
                        .entry(property.id.clone())
                        .or_insert_with(|| property.default.clone());
                    ui.text_edit_singleline(value);
                }
            });
        self.record_graph_change(graph_before_properties);
        if let Some(path) = open_project_script {
            self.open_project_script(path);
        }
        if start_new_script {
            self.begin_new_script_dialog();
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            self.draw_canvas(ui);
        });
        self.show_quick_add(ctx);
        self.show_new_script_dialog(ctx);
    }
}

fn node_size(definition: &NodeDefinition) -> egui::Vec2 {
    let input_count = definition
        .pins
        .iter()
        .filter(|pin| pin.direction == PinDirection::Input)
        .count();
    let output_count = definition
        .pins
        .iter()
        .filter(|pin| pin.direction == PinDirection::Output)
        .count();
    let rows = input_count.max(output_count);
    egui::vec2(NODE_WIDTH, NODE_HEADER + rows as f32 * PIN_ROW + 12.0)
}

fn pin_screen_position(
    node_min: egui::Pos2,
    definition: &NodeDefinition,
    pin: &PinDefinition,
) -> egui::Pos2 {
    let index = definition
        .pins
        .iter()
        .filter(|candidate| candidate.direction == pin.direction)
        .position(|candidate| candidate.id == pin.id)
        .unwrap_or_default();
    let x = match pin.direction {
        PinDirection::Input => node_min.x,
        PinDirection::Output => node_min.x + NODE_WIDTH,
    };
    egui::pos2(x, node_min.y + NODE_HEADER + 10.0 + index as f32 * PIN_ROW)
}

fn draw_grid(painter: &egui::Painter, rect: egui::Rect) {
    let grid_color = egui::Color32::from_rgb(39, 44, 52);
    let spacing = 24.0;
    let mut x = rect.left() + spacing;
    while x < rect.right() {
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            egui::Stroke::new(1.0_f32, grid_color),
        );
        x += spacing;
    }
    let mut y = rect.top() + spacing;
    while y < rect.bottom() {
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            egui::Stroke::new(1.0_f32, grid_color),
        );
        y += spacing;
    }
}

fn draw_connection(
    painter: &egui::Painter,
    canvas_min: egui::Pos2,
    graph: &MmlGraph,
    library: &NodeLibrary,
    wire: &Connection,
) {
    let Some(from_node) = graph
        .nodes
        .iter()
        .find(|node| node.instance_id == wire.from_node)
    else {
        return;
    };
    let Some(to_node) = graph
        .nodes
        .iter()
        .find(|node| node.instance_id == wire.to_node)
    else {
        return;
    };
    let Some(from_definition) = library.get(&from_node.definition_id) else {
        return;
    };
    let Some(to_definition) = library.get(&to_node.definition_id) else {
        return;
    };
    let Some(from_pin) = from_definition
        .pins
        .iter()
        .find(|pin| pin.id == wire.from_pin)
    else {
        return;
    };
    let Some(to_pin) = to_definition.pins.iter().find(|pin| pin.id == wire.to_pin) else {
        return;
    };
    let start = pin_screen_position(
        canvas_min + egui::vec2(from_node.position.x, from_node.position.y),
        from_definition,
        from_pin,
    );
    let end = pin_screen_position(
        canvas_min + egui::vec2(to_node.position.x, to_node.position.y),
        to_definition,
        to_pin,
    );
    let middle_x = (start.x + end.x) * 0.5;
    painter.add(egui::Shape::line(
        vec![
            start,
            egui::pos2(middle_x, start.y),
            egui::pos2(middle_x, end.y),
            end,
        ],
        egui::Stroke::new(2.5_f32, pin_color(from_pin.pin_type)),
    ));
}

fn pin_color(pin_type: PinType) -> egui::Color32 {
    match pin_type {
        PinType::Exec => egui::Color32::from_rgb(225, 228, 233),
        PinType::String => egui::Color32::from_rgb(92, 190, 128),
        PinType::Number => egui::Color32::from_rgb(91, 159, 235),
        PinType::Boolean => egui::Color32::from_rgb(215, 91, 125),
        PinType::Object => egui::Color32::from_rgb(190, 139, 227),
    }
}

fn category_color(category: &str) -> egui::Color32 {
    match category {
        "Collections" => egui::Color32::from_rgb(179, 145, 67),
        "Events" => egui::Color32::from_rgb(78, 123, 190),
        "Flow" => egui::Color32::from_rgb(204, 130, 61),
        "Logic" => egui::Color32::from_rgb(215, 91, 125),
        "Math" => egui::Color32::from_rgb(57, 140, 196),
        "Strings" => egui::Color32::from_rgb(70, 161, 165),
        "Values" => egui::Color32::from_rgb(68, 160, 119),
        "Variables" => egui::Color32::from_rgb(160, 105, 193),
        _ => egui::Color32::from_rgb(75, 82, 96),
    }
}

fn filtered_node_definitions<'a>(library: &'a NodeLibrary, query: &str) -> Vec<&'a NodeDefinition> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    let mut definitions: Vec<&NodeDefinition> = library
        .definitions
        .iter()
        .filter(|definition| {
            let searchable = format!(
                "{} {} {} {}",
                definition.id, definition.title, definition.category, definition.description
            )
            .to_ascii_lowercase();
            terms.iter().all(|term| searchable.contains(term))
        })
        .collect();
    definitions.sort_by(|left, right| {
        left.category
            .to_ascii_lowercase()
            .cmp(&right.category.to_ascii_lowercase())
            .then_with(|| {
                left.title
                    .to_ascii_lowercase()
                    .cmp(&right.title.to_ascii_lowercase())
            })
            .then_with(|| left.id.cmp(&right.id))
    });
    definitions
}

fn scan_mod_project(folder: &Path) -> Result<ProjectScan, String> {
    let root = folder
        .canonicalize()
        .map_err(|error| format!("Could not open mod folder '{}': {error}", folder.display()))?;
    if !root.is_dir() {
        return Err(format!("'{}' is not a mod folder.", root.display()));
    }
    let mut scan = ProjectScan {
        root: root.clone(),
        ..Default::default()
    };
    scan_project_directory(&root, &root, 0, true, &mut scan)?;
    Ok(scan)
}

fn scan_project_directory(
    root: &Path,
    directory: &Path,
    depth: usize,
    is_root: bool,
    scan: &mut ProjectScan,
) -> Result<(), String> {
    if scan.entries.len() >= MAX_PROJECT_ENTRIES {
        scan.truncated = true;
        return Ok(());
    }
    if depth >= MAX_PROJECT_DEPTH {
        scan.truncated = true;
        return Ok(());
    }
    let contents = match fs::read_dir(directory) {
        Ok(contents) => contents,
        Err(error) if is_root => {
            return Err(format!(
                "Could not read mod folder '{}': {error}",
                directory.display()
            ))
        }
        Err(error) => {
            scan.warnings.push(format!(
                "Could not read folder '{}': {error}",
                directory.display()
            ));
            return Ok(());
        }
    };
    let mut children = Vec::new();
    for child in contents {
        match child {
            Ok(child) => children.push(child),
            Err(error) => scan.warnings.push(format!(
                "Could not read an entry in '{}': {error}",
                directory.display()
            )),
        }
    }
    children.sort_by(|left, right| {
        left.file_name()
            .to_string_lossy()
            .to_ascii_lowercase()
            .cmp(&right.file_name().to_string_lossy().to_ascii_lowercase())
    });

    for child in children {
        if scan.entries.len() >= MAX_PROJECT_ENTRIES {
            scan.truncated = true;
            break;
        }
        let name = child.file_name();
        if name.to_string_lossy().eq_ignore_ascii_case(".git") {
            continue;
        }
        let child_path = child.path();
        let file_type = match child.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                scan.warnings.push(format!(
                    "Could not inspect '{}': {error}",
                    child_path.display()
                ));
                continue;
            }
        };
        let relative_path = child_path
            .strip_prefix(root)
            .unwrap_or(&child_path)
            .to_path_buf();
        let is_directory = file_type.is_dir();
        // Do not follow symlinks, so project browsing stays inside the chosen mod folder.
        let is_mml_script = !file_type.is_symlink()
            && file_type.is_file()
            && child_path
                .extension()
                .and_then(|extension| extension.to_str())
                .map(|extension| extension.eq_ignore_ascii_case("mml"))
                .unwrap_or(false);
        scan.entries.push(ProjectEntry {
            relative_path: relative_path.clone(),
            depth,
            is_directory,
            is_mml_script,
        });
        if is_mml_script {
            scan.scripts.push(relative_path);
        }
        if is_directory {
            scan_project_directory(root, &child_path, depth + 1, false, scan)?;
        }
        if scan.truncated {
            break;
        }
    }
    Ok(())
}

fn mml_script_file_name(input: &str) -> Result<String, String> {
    let name = input.trim();
    if name.is_empty() {
        return Err("Enter a name for the new MML script.".to_string());
    }
    if name == "." || name == ".." {
        return Err("Choose a valid script name.".to_string());
    }
    if name.chars().any(|character| {
        character.is_control()
            || matches!(
                character,
                '<' | '>' | '"' | ':' | '|' | '?' | '*' | '/' | '\\'
            )
    }) {
        return Err(
            "Use a file name without folder separators or reserved characters.".to_string(),
        );
    }
    if name.ends_with('.') {
        return Err("A script name cannot end with a period.".to_string());
    }
    let file_name = if name.to_ascii_lowercase().ends_with(".mml") {
        name.to_string()
    } else {
        format!("{name}.mml")
    };
    let stem = file_name
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(&file_name);
    if stem.is_empty() {
        return Err("Enter a name for the new MML script.".to_string());
    }
    if stem.ends_with('.') || stem.ends_with(' ') {
        return Err("A script name cannot end with a period or space.".to_string());
    }
    let device_name = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
        device_name
            .strip_prefix(prefix)
            .and_then(|number| number.parse::<u8>().ok())
            .map(|number| (1..=9).contains(&number))
            .unwrap_or(false)
    });
    if ["CON", "PRN", "AUX", "NUL"].contains(&device_name.as_str()) || numbered_device {
        return Err("That name is reserved by Windows.".to_string());
    }
    Ok(file_name)
}

fn create_mod_project(mods_root: &Path, draft: &NewModDraft) -> Result<PathBuf, String> {
    let name = draft.name.trim();
    let author = draft.author.trim();
    let version = draft.version.trim();
    for (label, value, required) in [
        ("mod name", name, true),
        ("mod author", author, true),
        ("mod version", version, true),
        ("description", draft.description.trim(), false),
        (
            "required MTT version",
            draft.required_mtt_version.trim(),
            false,
        ),
        ("release date", draft.release_date.trim(), false),
        ("licence", draft.license.trim(), false),
    ] {
        validate_manifest_text(label, value, required)?;
    }

    let folder_name = mod_folder_name(name)?;
    fs::create_dir_all(mods_root).map_err(|error| {
        format!(
            "Could not create the user mods folder '{}': {error}",
            mods_root.display()
        )
    })?;
    let project_root = mods_root.join(&folder_name);
    fs::create_dir(&project_root).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            format!(
                "A mod folder named '{folder_name}' already exists in '{}'. Choose a different name.",
                mods_root.display()
            )
        } else {
            format!(
                "Could not create mod folder '{}': {error}",
                project_root.display()
            )
        }
    })?;

    let create_contents = || -> Result<(), String> {
        for directory in ["assets", "data", "scripts", "vehicles"] {
            fs::create_dir(project_root.join(directory)).map_err(|error| {
                format!("Could not create the mod's '{directory}' folder: {error}")
            })?;
        }

        let mut manifest = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<moddata>\n");
        append_manifest_element(&mut manifest, "id", &folder_name);
        append_manifest_element(&mut manifest, "name", name);
        append_manifest_element(&mut manifest, "version", version);
        append_manifest_element(&mut manifest, "author", author);
        append_manifest_element(&mut manifest, "description", draft.description.trim());
        append_manifest_element(
            &mut manifest,
            "required_mtt_version",
            draft.required_mtt_version.trim(),
        );
        append_manifest_element(&mut manifest, "release_date", draft.release_date.trim());
        append_manifest_element(&mut manifest, "license", draft.license.trim());
        manifest.push_str("</moddata>\n");

        let manifest_path = project_root.join("moddata.xml");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&manifest_path)
            .map_err(|error| {
                format!(
                    "Could not create mod manifest '{}': {error}",
                    manifest_path.display()
                )
            })?;
        file.write_all(manifest.as_bytes()).map_err(|error| {
            format!(
                "Could not write mod manifest '{}': {error}",
                manifest_path.display()
            )
        })?;
        Ok(())
    };

    if let Err(error) = create_contents() {
        return match fs::remove_dir_all(&project_root) {
            Ok(()) => Err(error),
            Err(cleanup_error) => Err(format!(
                "{error}; could not remove the incomplete mod folder '{}': {cleanup_error}",
                project_root.display()
            )),
        };
    }

    Ok(project_root)
}

fn validate_manifest_text(label: &str, value: &str, required: bool) -> Result<(), String> {
    if required && value.is_empty() {
        return Err(format!("Enter a {label} for the new mod."));
    }
    if value
        .chars()
        .any(|character| !is_valid_xml_character(character))
    {
        return Err(format!(
            "The {label} contains a character that XML cannot store."
        ));
    }
    Ok(())
}

fn is_valid_xml_character(character: char) -> bool {
    matches!(character, '\u{9}' | '\u{A}' | '\u{D}')
        || ('\u{20}'..='\u{D7FF}').contains(&character)
        || ('\u{E000}'..='\u{FFFD}').contains(&character)
        || ('\u{10000}'..='\u{10FFFF}').contains(&character)
}

fn mod_folder_name(name: &str) -> Result<String, String> {
    let mut folder_name = String::new();
    let mut pending_separator = false;
    for character in name.trim().chars() {
        if character.is_alphanumeric() {
            if pending_separator && !folder_name.is_empty() {
                folder_name.push('_');
            }
            folder_name.extend(character.to_lowercase());
            pending_separator = false;
        } else {
            pending_separator = true;
        }
    }
    if folder_name.is_empty() {
        return Err(
            "The mod name must include a letter or number for its folder name.".to_string(),
        );
    }
    let device_name = folder_name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let numbered_device = ["COM", "LPT"].iter().any(|prefix| {
        device_name
            .strip_prefix(prefix)
            .and_then(|number| number.parse::<u8>().ok())
            .map(|number| (1..=9).contains(&number))
            .unwrap_or(false)
    });
    if ["CON", "PRN", "AUX", "NUL"].contains(&device_name.as_str()) || numbered_device {
        return Err("That mod name would use a folder name reserved by Windows.".to_string());
    }
    Ok(folder_name)
}

fn append_manifest_element(manifest: &mut String, tag: &str, value: &str) {
    if !value.is_empty() {
        manifest.push_str("  <");
        manifest.push_str(tag);
        manifest.push('>');
        manifest.push_str(&escape_xml_text(value));
        manifest.push_str("</");
        manifest.push_str(tag);
        manifest.push_str(">\n");
    }
}

fn escape_xml_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn converter_log_colors_operations_and_reserves_warm_colors_for_issues() {
        let scanned = converter_log_color("Scanned: modDesc.xml.").unwrap();
        let checked = converter_log_color("Checked path and size: modDesc.xml.").unwrap();
        let copied = converter_log_color("Copied unchanged: modDesc.xml.").unwrap();
        let warning = converter_log_color("WARNING: Unmapped sections were preserved.").unwrap();
        let error = converter_log_color("ERROR: Invalid mod descriptor.").unwrap();

        assert_ne!(scanned, checked);
        assert_ne!(checked, copied);
        assert_ne!(scanned, copied);
        assert_eq!(warning, egui::Color32::from_rgb(255, 170, 70));
        assert_eq!(error, egui::Color32::from_rgb(245, 105, 105));
        assert_eq!(converter_log_color("Uncategorized progress."), None);
    }

    #[test]
    fn editor_starts_with_welcome_menu_and_converter_opens_directly() {
        let editor = MmtApp::new(None);
        assert!(editor.show_welcome);
        assert_eq!(editor.active_page, ToolkitPage::MmlEditor);

        let converter = MmtApp::new_with_page(None, true);
        assert!(!converter.show_welcome);
        assert_eq!(converter.active_page, ToolkitPage::FsConverter);
    }

    struct TempProject(PathBuf);

    impl TempProject {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("mtt-mmt-project-{}-{unique}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempProject {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn frame(ctx: &egui::Context, app: &mut MmtApp, events: Vec<egui::Event>) -> egui::Pos2 {
        let mut canvas_min = egui::Pos2::ZERO;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                canvas_min = ui.cursor().min;
                app.draw_canvas(ui);
            });
        });
        canvas_min
    }

    fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn click(ctx: &egui::Context, app: &mut MmtApp, pos: egui::Pos2) {
        frame(ctx, app, pointer(pos, true));
        frame(ctx, app, pointer(pos, false));
    }

    fn drag(ctx: &egui::Context, app: &mut MmtApp, from: egui::Pos2, to: egui::Pos2) {
        frame(ctx, app, pointer(from, true));
        frame(ctx, app, vec![egui::Event::PointerMoved(to)]);
        frame(ctx, app, pointer(to, false));
    }

    fn secondary_click(ctx: &egui::Context, app: &mut MmtApp, pos: egui::Pos2) {
        frame(
            ctx,
            app,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }

    fn pin_pos(app: &MmtApp, canvas_min: egui::Pos2, node_id: u64, pin_id: &str) -> egui::Pos2 {
        let node = app
            .graph
            .nodes
            .iter()
            .find(|node| node.instance_id == node_id)
            .unwrap();
        let definition = app
            .library
            .as_ref()
            .unwrap()
            .get(&node.definition_id)
            .unwrap();
        let pin = definition.pins.iter().find(|pin| pin.id == pin_id).unwrap();
        pin_screen_position(
            canvas_min + egui::vec2(node.position.x, node.position.y),
            definition,
            pin,
        )
    }

    #[test]
    fn drag_connects_execution_and_data_in_either_direction() {
        let ctx = egui::Context::default();
        let mut app = MmtApp::new(None);
        app.graph.connections.clear();
        let canvas = frame(&ctx, &mut app, vec![]);
        let event = pin_pos(&app, canvas, 0, "then");
        let exec = pin_pos(&app, canvas, 1, "exec_in");
        drag(&ctx, &mut app, event, exec);
        let message = pin_pos(&app, canvas, 1, "message");
        let text = pin_pos(&app, canvas, 2, "value");
        drag(&ctx, &mut app, message, text);

        assert_eq!(app.graph.connections.len(), 2);
        assert_eq!(app.graph.connections[0].from_node, 0);
        assert_eq!(app.graph.connections[0].to_pin, "exec_in");
        assert_eq!(app.graph.connections[1].from_node, 2);
        assert_eq!(app.graph.connections[1].to_pin, "message");
        assert_eq!(
            generate_mml(&app.graph, app.library.as_ref().unwrap()).unwrap(),
            "on mod.load {\n    print(\"Hello from MTT!\")\n}"
        );
    }

    #[test]
    fn clicks_connect_and_cancel_without_moving_nodes() {
        let ctx = egui::Context::default();
        let mut app = MmtApp::new(None);
        app.graph.connections.clear();
        let canvas = frame(&ctx, &mut app, vec![]);
        let event = pin_pos(&app, canvas, 0, "then");
        let exec = pin_pos(&app, canvas, 1, "exec_in");
        let original = app.graph.nodes[0].position;
        click(&ctx, &mut app, event);
        assert!(app.connecting_from.is_some());
        click(&ctx, &mut app, exec);
        assert_eq!(app.graph.connections.len(), 1);
        assert_eq!(app.graph.nodes[0].position, original);
        click(&ctx, &mut app, event);
        click(&ctx, &mut app, canvas + egui::vec2(700.0, 400.0));
        assert!(app.connecting_from.is_none());
    }

    #[test]
    fn invalid_or_abandoned_drags_preserve_existing_connections() {
        let ctx = egui::Context::default();
        let mut app = MmtApp::new(None);
        let canvas = frame(&ctx, &mut app, vec![]);
        let before = app.graph.connections.clone();
        let event = pin_pos(&app, canvas, 0, "then");
        let message = pin_pos(&app, canvas, 1, "message");
        drag(&ctx, &mut app, event, message);
        assert_eq!(app.graph.connections, before);
        assert!(app.status.contains("cannot connect"));
        drag(&ctx, &mut app, event, canvas + egui::vec2(700.0, 400.0));
        assert_eq!(app.graph.connections, before);
        assert!(app.connecting_from.is_none());
        assert!(app.status.contains("cancelled"));
    }

    #[test]
    fn dragging_to_connected_input_replaces_its_wire() {
        let ctx = egui::Context::default();
        let mut app = MmtApp::new(None);
        let id = app
            .graph
            .add_node(
                app.library.as_ref().unwrap(),
                "value.text",
                NodePosition { x: 40.0, y: 300.0 },
            )
            .unwrap();
        let canvas = frame(&ctx, &mut app, vec![]);
        let new_text = pin_pos(&app, canvas, id, "value");
        let message = pin_pos(&app, canvas, 1, "message");
        drag(&ctx, &mut app, new_text, message);
        assert_eq!(app.graph.connections.len(), 2);
        assert!(app
            .graph
            .connections
            .iter()
            .any(|wire| wire.from_node == id && wire.to_node == 1 && wire.to_pin == "message"));
        assert!(!app.graph.connections.iter().any(|wire| wire.from_node == 2));
    }

    #[test]
    fn dragging_node_body_moves_node_not_wire() {
        let ctx = egui::Context::default();
        let mut app = MmtApp::new(None);
        let canvas = frame(&ctx, &mut app, vec![]);
        let before = app.graph.connections.clone();
        let start = canvas + egui::vec2(60.0, 65.0);
        drag(&ctx, &mut app, start, start + egui::vec2(25.0, 40.0));
        assert_eq!(
            app.graph.nodes[0].position,
            NodePosition { x: 65.0, y: 95.0 }
        );
        assert_eq!(app.graph.connections, before);
        assert!(app.connecting_from.is_none());
    }

    #[test]
    fn node_library_search_is_case_insensitive_and_alphabetically_grouped() {
        let app = MmtApp::new(None);
        let library = app.library.as_ref().unwrap();
        let all = filtered_node_definitions(library, "");
        assert!(all.len() >= 60);
        assert!(all.windows(2).all(|pair| {
            (
                pair[0].category.to_ascii_lowercase(),
                pair[0].title.to_ascii_lowercase(),
            ) <= (
                pair[1].category.to_ascii_lowercase(),
                pair[1].title.to_ascii_lowercase(),
            )
        }));

        let matching = filtered_node_definitions(library, "TEXT UPPER");
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0].id, "value.text_upper");
        assert!(filtered_node_definitions(library, "no matching nodes").is_empty());
    }

    #[test]
    fn node_categories_have_distinct_browser_colors() {
        let categories = [
            "Collections",
            "Events",
            "Flow",
            "Logic",
            "Math",
            "Strings",
            "Values",
            "Variables",
        ];
        let colors: std::collections::HashSet<_> = categories
            .iter()
            .map(|category| category_color(category))
            .collect();
        assert_eq!(colors.len(), categories.len());
    }

    #[test]
    fn undo_redo_shortcuts_restore_graph_edits() {
        let ctx = egui::Context::default();
        let mut app = MmtApp::new(None);
        let starter = app.graph.clone();
        app.add_node("value.number");
        let edited = app.graph.clone();

        let undo_input = egui::RawInput {
            modifiers: egui::Modifiers::CTRL,
            events: vec![egui::Event::Key {
                key: egui::Key::Z,
                physical_key: Some(egui::Key::Z),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
            ..Default::default()
        };
        let _ = ctx.run(undo_input, |ctx| app.apply_history_shortcuts(ctx));
        assert_eq!(app.graph, starter);

        let release_input = egui::RawInput {
            modifiers: egui::Modifiers::CTRL,
            events: vec![egui::Event::Key {
                key: egui::Key::Z,
                physical_key: Some(egui::Key::Z),
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
            ..Default::default()
        };
        let _ = ctx.run(release_input, |_| {});

        let redo_input = egui::RawInput {
            modifiers: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            events: vec![egui::Event::Key {
                key: egui::Key::Z,
                physical_key: Some(egui::Key::Z),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            }],
            ..Default::default()
        };
        let _ = ctx.run(redo_input, |ctx| app.apply_history_shortcuts(ctx));
        assert_eq!(app.graph, edited);
    }

    #[test]
    fn new_graph_edit_after_undo_clears_redo_history() {
        let mut app = MmtApp::new(None);
        app.add_node("value.number");
        app.undo_graph_change();
        app.add_node("value.boolean");

        assert!(!app.history.redo(&mut app.graph));
        assert_eq!(
            app.graph.nodes.last().unwrap().definition_id,
            "value.boolean"
        );
    }

    #[test]
    fn right_click_search_adds_first_match_at_pointer_position() {
        let ctx = egui::Context::default();
        let mut app = MmtApp::new(None);
        let canvas = frame(&ctx, &mut app, vec![]);
        let click_position = canvas + egui::vec2(700.0, 400.0);
        secondary_click(&ctx, &mut app, click_position);

        let popup = app.quick_add.as_mut().unwrap();
        assert_eq!(popup.graph_position, NodePosition { x: 700.0, y: 400.0 });
        popup.search = "TEXT UPPER".to_string();
        app.confirm_quick_add();

        let added = app.graph.nodes.last().unwrap();
        assert_eq!(added.definition_id, "value.text_upper");
        assert_eq!(added.position, NodePosition { x: 700.0, y: 400.0 });
        assert!(app.quick_add.is_none());
    }

    #[test]
    fn quick_add_enter_adds_the_top_search_result() {
        let ctx = egui::Context::default();
        let mut app = MmtApp::new(None);
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0));
        app.quick_add = Some(QuickAddPopup {
            screen_position: egui::pos2(200.0, 180.0),
            graph_position: NodePosition { x: 420.0, y: 240.0 },
            search: "TEXT UPPER".to_string(),
            needs_focus: true,
        });
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                ..Default::default()
            },
            |ctx| app.show_quick_add(ctx),
        );
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen_rect),
                events: vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: Some(egui::Key::Enter),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| app.show_quick_add(ctx),
        );

        let added = app.graph.nodes.last().unwrap();
        assert_eq!(added.definition_id, "value.text_upper");
        assert_eq!(added.position, NodePosition { x: 420.0, y: 240.0 });
        assert!(app.quick_add.is_none());
    }

    #[test]
    fn project_scan_lists_files_and_finds_nested_mml_scripts_case_insensitively() {
        let project = TempProject::new();
        let scripts = project.0.join("scripts");
        fs::create_dir_all(scripts.join("Nested")).unwrap();
        fs::create_dir_all(project.0.join(".git")).unwrap();
        fs::write(project.0.join("moddata.xml"), "<mod />").unwrap();
        fs::write(project.0.join("README.md"), "A mod").unwrap();
        fs::write(scripts.join("zeta.MML"), "on mod.load {}").unwrap();
        fs::write(scripts.join("alpha.mml"), "on mod.load {}").unwrap();
        fs::write(scripts.join("Nested").join("inside.mml"), "on mod.load {}").unwrap();
        fs::write(project.0.join(".git").join("HEAD"), "internal").unwrap();

        let scan = scan_mod_project(&project.0).unwrap();
        let expected_scripts = vec![
            Path::new("scripts").join("alpha.mml"),
            Path::new("scripts").join("Nested").join("inside.mml"),
            Path::new("scripts").join("zeta.MML"),
        ];
        assert_eq!(scan.scripts, expected_scripts);
        assert!(scan.entries.iter().any(|entry| {
            entry.relative_path == Path::new("README.md") && !entry.is_mml_script
        }));
        assert!(!scan
            .entries
            .iter()
            .any(|entry| entry.relative_path.starts_with(".git")));
    }

    #[test]
    fn opening_a_mod_loads_its_first_script_and_keeps_project_context() {
        let project = TempProject::new();
        let scripts = project.0.join("scripts");
        fs::create_dir_all(&scripts).unwrap();
        fs::write(
            scripts.join("first.mml"),
            "on mod.load {\n    print(\"First script\")\n}",
        )
        .unwrap();
        fs::write(
            scripts.join("second.mml"),
            "on mod.load {\n    print(\"Second script\")\n}",
        )
        .unwrap();

        let mut app = MmtApp::new(None);
        assert!(app.show_welcome);
        app.open_mod_project(project.0.clone());

        let root = fs::canonicalize(&project.0).unwrap();
        assert!(!app.show_welcome);
        assert_eq!(app.project_root.as_ref(), Some(&root));
        assert_eq!(
            PathBuf::from(&app.file_path),
            root.join("scripts").join("first.mml")
        );
        let source = generate_mml(&app.graph, app.library.as_ref().unwrap()).unwrap();
        assert!(source.contains("First script"));
        assert!(!source.contains("Second script"));
    }

    #[test]
    fn opening_a_mod_without_scripts_starts_an_empty_project_graph() {
        let project = TempProject::new();
        fs::write(project.0.join("moddata.xml"), "<mod />").unwrap();
        let mut app = MmtApp::new(None);

        app.open_mod_project(project.0.clone());

        assert!(app.project_root.is_some());
        assert!(app.graph.nodes.is_empty());
        assert!(app.file_path.is_empty());
        assert!(app.status.contains("No MML scripts"));
    }

    #[test]
    fn new_script_creation_creates_opens_and_lists_the_script() {
        let project = TempProject::new();
        let root = fs::canonicalize(&project.0).unwrap();
        let mut app = MmtApp::new(None);
        app.project_root = Some(root.clone());
        app.new_script_name = "starter".to_string();

        app.create_project_script();

        let script = root.join("scripts").join("starter.mml");
        assert!(script.is_file());
        assert_eq!(PathBuf::from(&app.file_path), script);
        assert!(app.graph.nodes.is_empty());
        assert!(app.project_entries.iter().any(|entry| {
            entry.relative_path == Path::new("scripts").join("starter.mml") && entry.is_mml_script
        }));
        assert!(!app.new_script_dialog_open);
        assert!(app.status.contains("Created and opened"));
    }

    #[test]
    fn new_script_creation_never_overwrites_an_existing_file() {
        let project = TempProject::new();
        let scripts = project.0.join("scripts");
        fs::create_dir_all(&scripts).unwrap();
        let existing = scripts.join("occupied.mml");
        fs::write(&existing, "keep this script").unwrap();
        let mut app = MmtApp::new(None);
        app.project_root = Some(fs::canonicalize(&project.0).unwrap());
        app.new_script_name = "occupied".to_string();
        app.new_script_dialog_open = true;

        app.create_project_script();

        assert_eq!(fs::read_to_string(existing).unwrap(), "keep this script");
        assert!(app.new_script_dialog_open);
        assert!(app.new_script_error.is_some());
    }

    #[test]
    fn new_script_names_get_an_extension_and_reject_invalid_paths() {
        assert_eq!(mml_script_file_name("  starter  ").unwrap(), "starter.mml");
        assert_eq!(mml_script_file_name("starter.MML").unwrap(), "starter.MML");
        assert!(mml_script_file_name("").is_err());
        assert!(mml_script_file_name("..\\outside").is_err());
        assert!(mml_script_file_name("bad:name").is_err());
        assert!(mml_script_file_name("CON").is_err());
    }

    #[test]
    fn new_mod_creation_writes_manifest_and_standard_folders() {
        let mods_root = TempProject::new();
        let draft = NewModDraft {
            name: "  Cozy & Useful  ".to_string(),
            author: "Taco <Maker>".to_string(),
            version: "1.2.0".to_string(),
            description: "Adds <things> & fun.".to_string(),
            required_mtt_version: "0.2.0".to_string(),
            release_date: "02/12/2026".to_string(),
            license: "MIT".to_string(),
            error: None,
        };

        let project_root = create_mod_project(&mods_root.0, &draft).unwrap();
        assert_eq!(project_root.file_name().unwrap(), "cozy_useful");
        for directory in ["assets", "data", "scripts", "vehicles"] {
            assert!(project_root.join(directory).is_dir());
        }
        let manifest = fs::read_to_string(project_root.join("moddata.xml")).unwrap();
        assert!(manifest.contains("<id>cozy_useful</id>"));
        assert!(manifest.contains("<name>Cozy &amp; Useful</name>"));
        assert!(manifest.contains("<author>Taco &lt;Maker&gt;</author>"));
        assert!(manifest.contains("<description>Adds &lt;things&gt; &amp; fun.</description>"));

        let (mods, warnings) = mtt_modding::scan_mods(&mods_root.0);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].manifest.name, "Cozy & Useful");
        assert_eq!(mods[0].manifest.author, "Taco <Maker>");
        assert_eq!(mods[0].manifest.required_mtt_version, "0.2.0");
    }

    #[test]
    fn new_mod_creation_requires_name_author_and_version() {
        let mods_root = TempProject::new();
        let mut draft = NewModDraft::default();

        assert!(create_mod_project(&mods_root.0, &draft)
            .unwrap_err()
            .contains("Enter a mod name"));
        draft.name = "Mod".to_string();
        assert!(create_mod_project(&mods_root.0, &draft)
            .unwrap_err()
            .contains("Enter a mod author"));
        draft.author = "Taco".to_string();
        assert!(create_mod_project(&mods_root.0, &draft)
            .unwrap_err()
            .contains("Enter a mod version"));
        assert!(fs::read_dir(&mods_root.0).unwrap().next().is_none());
        assert!(mod_folder_name("CON").is_err());
        assert!(mod_folder_name("***").is_err());
    }

    #[test]
    fn new_mod_creation_rejects_characters_that_make_invalid_xml() {
        let mods_root = TempProject::new();
        let draft = NewModDraft {
            name: "Mod".to_string(),
            author: "Taco".to_string(),
            version: "1.0.0".to_string(),
            description: "Invalid \u{FFFE} character".to_string(),
            ..Default::default()
        };

        assert!(create_mod_project(&mods_root.0, &draft)
            .unwrap_err()
            .contains("XML cannot store"));
        assert!(fs::read_dir(&mods_root.0).unwrap().next().is_none());
    }

    #[test]
    fn new_mod_creation_never_overwrites_an_existing_folder() {
        let mods_root = TempProject::new();
        let existing = mods_root.0.join("sample_mod");
        fs::create_dir(&existing).unwrap();
        fs::write(existing.join("keep.txt"), "keep this").unwrap();
        let draft = NewModDraft {
            name: "Sample Mod".to_string(),
            author: "Taco".to_string(),
            version: "1.0.0".to_string(),
            ..Default::default()
        };

        let error = create_mod_project(&mods_root.0, &draft).unwrap_err();
        assert!(error.contains("already exists"));
        assert_eq!(
            fs::read_to_string(existing.join("keep.txt")).unwrap(),
            "keep this"
        );
    }
}
