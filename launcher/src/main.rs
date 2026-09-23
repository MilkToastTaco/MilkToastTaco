use eframe::egui;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_PROFILES: usize = 20;
const PROFILES_REL_PATH: &str = "saves/configuration/launcher_profiles.xml";
const MAX_PROFILE_NAME_LEN: usize = 32;

fn main() -> eframe::Result<()> {
    // Fixed-size, non-resizable / non-maximizable window.
    // Width slimmed ~15%: 720 -> 612. Height unchanged.
    let window_size = [612.0, 580.0];
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(window_size)
            .with_min_inner_size(window_size)
            .with_max_inner_size(window_size)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_maximized(false)
            .with_title("Milk Toast Taco - Launcher"),
        ..Default::default()
    };

    eframe::run_native(
        "Milk Toast Taco",
        options,
        Box::new(|cc| Box::new(LauncherApp::new(cc))),
    )
}

#[derive(PartialEq)]
enum ActiveView {
    Home,
    ModRepo,
    Plugins,
    Options,
    PatchNotes,
}

#[derive(Clone, Debug)]
struct LauncherProfile {
    id: u8, // 1..=20
    name: String,
}

struct LauncherApp {
    active_view: ActiveView,
    status_message: String,
    graphics_quality: String,
    fullscreen: bool,
    logo_texture: Option<egui::TextureHandle>,
    // --- Profiles ---
    profiles: Vec<LauncherProfile>,
    active_profile_id: Option<u8>,
    show_profile_menu: bool,
    new_profile_name: String,
    profile_error: String,
}

impl Default for LauncherApp {
    fn default() -> Self {
        Self {
            active_view: ActiveView::Home,
            status_message: "Ready to launch!".to_string(),
            graphics_quality: "High".to_string(),
            fullscreen: true,
            logo_texture: None,
            profiles: Vec::new(),
            active_profile_id: None,
            show_profile_menu: false,
            new_profile_name: String::new(),
            profile_error: String::new(),
        }
    }
}

impl LauncherApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut app = Self::default();
        app.logo_texture = load_logo_texture(&cc.egui_ctx);
        let (profiles, active_id) = load_launcher_profiles();
        app.profiles = profiles;
        app.active_profile_id = active_id;
        // If the saved active id no longer exists, clear it.
        if let Some(id) = app.active_profile_id {
            if !app.profiles.iter().any(|p| p.id == id) {
                app.active_profile_id = None;
            }
        }
        app
    }

    fn launch_game(&mut self, mode_arg: &str) {
        self.status_message = format!("Launching Milk Toast Taco ({})...", mode_arg);

        let result = Command::new("./milk_toast_taco")
            .arg(format!("--mode={}", mode_arg))
            .spawn();

        match result {
            Ok(_) => {
                self.status_message = format!("Game launched in {} mode!", mode_arg);
            }
            Err(e) => {
                self.status_message = format!("Failed to launch game executable: {}", e);
            }
        }
    }

    fn active_profile_name(&self) -> Option<String> {
        self.active_profile_id.and_then(|id| {
            self.profiles
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
        })
    }

    fn profile_button_label(&self) -> String {
        match self.active_profile_name() {
            Some(name) => format!("👤 {} ▾", name),
            None => "👤 Profiles ▾".to_string(),
        }
    }

    fn next_free_profile_id(&self) -> Option<u8> {
        for id in 1..=MAX_PROFILES as u8 {
            if !self.profiles.iter().any(|p| p.id == id) {
                return Some(id);
            }
        }
        None
    }

    fn persist_profiles(&mut self) {
        if let Err(e) = save_launcher_profiles(&self.profiles, self.active_profile_id) {
            self.profile_error = format!("Failed to save profiles: {}", e);
        }
    }

    fn create_profile(&mut self) {
        self.profile_error.clear();
        let name = self.new_profile_name.trim().to_string();
        if name.is_empty() {
            self.profile_error = "Please enter a name for the new profile.".to_string();
            return;
        }
        if name.len() > MAX_PROFILE_NAME_LEN {
            self.profile_error = format!(
                "Profile name is too long (max {} characters).",
                MAX_PROFILE_NAME_LEN
            );
            return;
        }
        if self.profiles.len() >= MAX_PROFILES {
            self.profile_error = format!(
                "Profile limit reached (max {} profiles). Delete one first.",
                MAX_PROFILES
            );
            return;
        }
        if self
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&name))
        {
            self.profile_error = "A profile with that name already exists.".to_string();
            return;
        }
        let Some(id) = self.next_free_profile_id() else {
            self.profile_error = format!(
                "Profile limit reached (max {} profiles). Delete one first.",
                MAX_PROFILES
            );
            return;
        };
        self.profiles.push(LauncherProfile { id, name });
        self.profiles.sort_by_key(|p| p.id);
        // Auto-select the first profile ever created.
        if self.active_profile_id.is_none() {
            self.active_profile_id = Some(id);
        }
        self.new_profile_name.clear();
        self.status_message = format!(
            "Profile #{} created (no gameplay effect yet).",
            id
        );
        self.persist_profiles();
    }

    fn select_profile(&mut self, id: u8) {
        self.active_profile_id = Some(id);
        self.profile_error.clear();
        self.persist_profiles();
    }

    fn delete_profile(&mut self, id: u8) {
        self.profiles.retain(|p| p.id != id);
        if self.active_profile_id == Some(id) {
            self.active_profile_id = self.profiles.first().map(|p| p.id);
        }
        self.profile_error.clear();
        self.persist_profiles();
    }
}

// ---------------------------------------------------------------------------
// Profiles persistence: saves/configuration/launcher_profiles.xml
// Format:
// <?xml version="1.0" encoding="UTF-8"?>
// <launcher_profiles active_id="1">
//     <profile id="1" name="Player1" />
//     ...
// </launcher_profiles>
// ---------------------------------------------------------------------------

fn profiles_save_path() -> PathBuf {
    // Always the root-level saves/ folder (repo root), never launcher/saves/.
    game_root().join(PROFILES_REL_PATH)
}

/// Locate the game root (the dir containing main_config.xml + saves/ + launcher/).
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
    // Compile-time fallback: CARGO_MANIFEST_DIR is <root>/launcher.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(parent) = manifest.parent() {
        return parent.to_path_buf();
    }
    PathBuf::from(".")
}

fn find_game_root(start: &Path) -> Option<PathBuf> {
    let mut cur = start.to_path_buf();
    loop {
        // Strong marker: root-level main_config.xml.
        if cur.join("main_config.xml").is_file() {
            return Some(cur);
        }
        // Secondary marker: dir with both saves/ and launcher/.
        if cur.join("saves").is_dir() && cur.join("launcher").is_dir() {
            return Some(cur);
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

fn profiles_load_candidates() -> Vec<PathBuf> {
    let mut out = vec![profiles_save_path()];
    // Legacy / fallback locations (e.g. files created when cwd was
    // launcher/ -> launcher/saves/...). First existing file wins, so
    // old profiles are still found and then re-saved to the root path.
    out.push(PathBuf::from(PROFILES_REL_PATH));
    out.push(Path::new(env!("CARGO_MANIFEST_DIR")).join(PROFILES_REL_PATH));
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join(PROFILES_REL_PATH));
            let mut cur = dir.to_path_buf();
            for _ in 0..5 {
                out.push(cur.join(PROFILES_REL_PATH));
                if !cur.pop() {
                    break;
                }
            }
        }
    }
    // De-duplicate while preserving order.
    let mut seen = std::collections::HashSet::new();
    out.into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

fn load_launcher_profiles() -> (Vec<LauncherProfile>, Option<u8>) {
    for candidate in profiles_load_candidates() {
        if candidate.exists() {
            match std::fs::read_to_string(&candidate) {
                Ok(text) => return parse_launcher_profiles(&text),
                Err(_) => continue,
            }
        }
    }
    (Vec::new(), None)
}

fn save_launcher_profiles(
    profiles: &[LauncherProfile],
    active_id: Option<u8>,
) -> std::io::Result<()> {
    let path = profiles_save_path();
    if let Some(parent) = path.parent() {
        if !parent.exists() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<!-- Milk Toast Taco launcher profiles. IDs 1-20, max 20 profiles. -->\n");
    match active_id {
        Some(id) => xml.push_str(&format!("<launcher_profiles active_id=\"{}\">\n", id)),
        None => xml.push_str("<launcher_profiles>\n"),
    }
    let mut sorted: Vec<&LauncherProfile> = profiles.iter().collect();
    sorted.sort_by_key(|p| p.id);
    for p in sorted {
        xml.push_str(&format!(
            "    <profile id=\"{}\" name=\"{}\" />\n",
            p.id,
            xml_escape(&p.name)
        ));
    }
    xml.push_str("</launcher_profiles>\n");
    std::fs::write(&path, xml)
}

fn parse_launcher_profiles(text: &str) -> (Vec<LauncherProfile>, Option<u8>) {
    let mut profiles = Vec::new();
    let active_id = parse_root_active_id(text);
    // Find each <profile ... /> (or <profile ...>) tag.
    let mut rest = text;
    while let Some(start) = rest.find("<profile") {
        let tag = &rest[start..];
        let end = match tag.find('>') {
            Some(i) => i,
            None => break,
        };
        let tag_text = &tag[..=end];
        if let Some(id) = parse_attr_u8(tag_text, "id") {
            if (1..=MAX_PROFILES as u8).contains(&id) {
                if let Some(raw_name) = parse_attr_str(tag_text, "name") {
                    let name = xml_unescape(&raw_name);
                    let name = name.trim().to_string();
                    if !name.is_empty()
                        && !profiles.iter().any(|p: &LauncherProfile| p.id == id)
                        && profiles.len() < MAX_PROFILES
                    {
                        profiles.push(LauncherProfile { id, name });
                    }
                }
            }
        }
        rest = &tag[end + 1..];
    }
    profiles.sort_by_key(|p| p.id);
    // Drop an active_id that doesn't point at a real profile.
    let active_id = active_id.filter(|id| profiles.iter().any(|p| &p.id == id));
    (profiles, active_id)
}

fn parse_root_active_id(text: &str) -> Option<u8> {
    let start = text.find("<launcher_profiles")?;
    let tag = &text[start..];
    let end = tag.find('>')?;
    parse_attr_u8(&tag[..=end], "active_id")
}

/// Parse `key="value"` (double or single quotes) from a small XML tag slice.
fn parse_attr_str(tag: &str, key: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{}={}", key, quote);
        if let Some(start) = tag.find(&needle) {
            let value_start = start + needle.len();
            let rest = &tag[value_start..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

fn parse_attr_u8(tag: &str, key: &str) -> Option<u8> {
    parse_attr_str(tag, key)?.parse::<u8>().ok()
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[allow(dead_code)]
fn profiles_config_dir() -> PathBuf {
    game_root().join("saves/configuration")
}

/// Load the embedded MilkToastTaco logo PNG into an egui texture.
///
/// Embedded at compile time so the launcher works regardless of working dir.
fn load_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bytes = include_bytes!("../../game/assets/logos/MilkToastTacoLogo2.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color_image =
        egui::ColorImage::from_rgba_unmultiplied(size, img.as_flat_samples().as_slice());
    Some(ctx.load_texture(
        "mtt-logo",
        color_image,
        egui::TextureOptions::LINEAR,
    ))
}

impl eframe::App for LauncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.set_visuals(egui::Visuals::dark());

        // Very top bar: profile button pinned to the top-right corner.
        egui::TopBottomPanel::top("profile_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(self.profile_button_label()).clicked() {
                        self.show_profile_menu = !self.show_profile_menu;
                        self.profile_error.clear();
                    }
                });
            });
        });

        // Header Panel
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                if let Some(logo) = &self.logo_texture {
                    let tex_size = logo.size_vec2();
                    let max_width = 360.0;
                    let scale = max_width / tex_size.x;
                    let display_size = egui::Vec2::new(max_width, tex_size.y * scale);
                    ui.image((logo.id(), display_size));
                } else {
                    // Fallback if logo failed to load
                    ui.heading(
                        egui::RichText::new("WELCOME TO MILK TOAST TACO")
                            .size(22.0)
                            .strong()
                            .color(egui::Color32::from_rgb(255, 180, 50)),
                    );
                }
                ui.label(
                    egui::RichText::new("The Premier Simulation Experience")
                        .italics()
                        .small(),
                );
            });
            ui.add_space(8.0);
        });

        // Profile popup menu.
        if self.show_profile_menu {
            let mut close_menu = false;
            let mut select: Option<u8> = None;
            let mut delete: Option<u8> = None;
            let mut create = false;

            egui::Window::new("👤 Launcher Profiles")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "{}/{} profiles (IDs 1–{})",
                        self.profiles.len(),
                        MAX_PROFILES,
                        MAX_PROFILES
                    ));
                    ui.separator();

                    if self.profiles.is_empty() {
                        ui.label("No profiles yet — create your first one below!");
                    } else {
                        egui::ScrollArea::vertical()
                            .max_height(180.0)
                            .show(ui, |ui| {
                                for p in self.profiles.clone() {
                                    ui.horizontal(|ui| {
                                        let is_active = Some(p.id) == self.active_profile_id;
                                        let marker = if is_active { "●" } else { "○" };
                                        ui.label(format!(
                                            "{} #{} — {}",
                                            marker, p.id, p.name
                                        ));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.small_button("Delete").clicked() {
                                                    delete = Some(p.id);
                                                }
                                                if is_active {
                                                    ui.add_enabled(
                                                        false,
                                                        egui::Button::new("Active").small(),
                                                    );
                                                } else if ui.small_button("Select").clicked() {
                                                    select = Some(p.id);
                                                }
                                            },
                                        );
                                    });
                                }
                            });
                    }

                    ui.separator();
                    ui.label("Create new profile:");
                    ui.horizontal(|ui| {
                        let name_response = ui.add(
                            egui::TextEdit::singleline(&mut self.new_profile_name)
                                .hint_text("Profile name…")
                                .desired_width(180.0),
                        );
                        let can_create = self.profiles.len() < MAX_PROFILES;
                        if ui
                            .add_enabled(can_create, egui::Button::new("Create"))
                            .clicked()
                        {
                            create = true;
                        }
                        if name_response.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            create = true;
                        }
                    });
                    if self.profiles.len() >= MAX_PROFILES {
                        ui.label(format!(
                            "Profile limit reached (max {}).",
                            MAX_PROFILES
                        ));
                    }
                    if !self.profile_error.is_empty() {
                        ui.label(
                            egui::RichText::new(&self.profile_error)
                                .color(egui::Color32::from_rgb(255, 120, 120))
                                .small(),
                        );
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Close").clicked() {
                            close_menu = true;
                        }
                        if let Some(name) = self.active_profile_name() {
                            ui.label(
                                egui::RichText::new(format!("Active: {}", name))
                                    .small()
                                    .italics(),
                            );
                        }
                    });
                    ui.label(
                        egui::RichText::new("Profiles have no gameplay effect yet.")
                            .small()
                            .weak(),
                    );
                });

            if let Some(id) = select {
                self.select_profile(id);
            }
            if let Some(id) = delete {
                self.delete_profile(id);
            }
            if create {
                self.create_profile();
            }
            if close_menu {
                self.show_profile_menu = false;
                self.profile_error.clear();
            }
        }

        // Bottom Status Bar
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Status:").strong());
                ui.label(&self.status_message);
            });
        });

        // Central Panel
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.columns(2, |columns| {
                // Left Column: Navigation & Action Menu
                columns[0].vertical(|ui| {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new("GAME MODES").heading().small());
                    ui.separator();

                    if ui
                        .add_sized([220.0, 32.0], egui::Button::new("Play Career Mode"))
                        .clicked()
                    {
                        self.launch_game("career");
                    }
                    if ui
                        .add_sized([220.0, 32.0], egui::Button::new("Play Sandbox Mode"))
                        .clicked()
                    {
                        self.launch_game("sandbox");
                    }
                    if ui
                        .add_sized([220.0, 32.0], egui::Button::new("Play Multiplayer Mode"))
                        .clicked()
                    {
                        self.launch_game("multiplayer");
                    }
                    if ui
                        .add_sized(
                            [220.0, 32.0],
                            egui::Button::new("Play Military Campaigns"),
                        )
                        .clicked()
                    {
                        self.launch_game("military");
                    }

                    ui.add_space(15.0);
                    ui.label(egui::RichText::new("SETTINGS & COMMUNITY").heading().small());
                    ui.separator();

                    if ui
                        .add_sized([220.0, 28.0], egui::Button::new("Mod Repository"))
                        .clicked()
                    {
                        self.active_view = ActiveView::ModRepo;
                    }
                    if ui
                        .add_sized([220.0, 28.0], egui::Button::new("Plugins"))
                        .clicked()
                    {
                        self.active_view = ActiveView::Plugins;
                    }
                    if ui
                        .add_sized([220.0, 28.0], egui::Button::new("Options"))
                        .clicked()
                    {
                        self.active_view = ActiveView::Options;
                    }
                    if ui
                        .add_sized([220.0, 28.0], egui::Button::new("Patchnotes + Updates"))
                        .clicked()
                    {
                        self.active_view = ActiveView::PatchNotes;
                    }

                    ui.add_space(20.0);
                    ui.separator();
                    if ui
                        .add_sized(
                            [220.0, 30.0],
                            egui::Button::new("❌ Quit").fill(egui::Color32::from_rgb(120, 30, 30)),
                        )
                        .clicked()
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });

                // Right Column: Dynamic Content Panel
                columns[1].vertical(|ui| {
                    ui.add_space(10.0);
                    match self.active_view {
                        ActiveView::Home => {
                            ui.heading("Welcome to Milk Toast Taco!");
                            ui.label("Select a mode on the left to jump directly into the game!");
                            if let Some(name) = self.active_profile_name() {
                                if let Some(id) = self.active_profile_id {
                                    ui.label(format!(
                                        "Active profile: #{} — {}",
                                        id, name
                                    ));
                                }
                            } else {
                                ui.label(
                                    "No profile selected — click the profile button (top right) to create one.",
                                );
                            }
                            ui.add_space(10.0);
                            ui.label("Note: Contains 0% Milk, 0% Toast, and 0% Tacos.");
                        }
                        ActiveView::ModRepo => {
                            ui.heading("Mod Repository");
                            ui.separator();
                            ui.label("Browse and manage installed community modifications.");
                            ui.checkbox(&mut true, "Enable Custom Assets");
                            ui.checkbox(&mut false, "Allow Unverified Mods");
                        }
                        ActiveView::Plugins => {
                            ui.heading("Plugins");
                            ui.separator();
                            ui.label("Active API Plugins:");
                            ui.label("• Simulator Physics Core v2.1");
                            ui.label("• Advanced AI Director v1.0");
                        }
                        ActiveView::Options => {
                            ui.heading("Launcher & Game Options");
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("Graphics:");
                                egui::ComboBox::from_label("")
                                    .selected_text(&self.graphics_quality)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut self.graphics_quality, "Low".into(), "Low");
                                        ui.selectable_value(&mut self.graphics_quality, "Medium".into(), "Medium");
                                        ui.selectable_value(&mut self.graphics_quality, "High".into(), "High");
                                        ui.selectable_value(&mut self.graphics_quality, "Ultra".into(), "Ultra");
                                    });
                            });
                            ui.checkbox(&mut self.fullscreen, "Run Fullscreen");
                        }
                        ActiveView::PatchNotes => {
                            ui.heading("Patchnotes & Updates");
                            ui.separator();
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                ui.strong("v1.0.4 Update");
                                ui.label("• Fixed simulator stability issues.");
                                ui.label("• Improved Military Campaign pathfinding.");
                                ui.add_space(10.0);
                                ui.strong("v1.0.0 Release");
                                ui.label("• Initial release of Milk Toast Taco Simulator!");
                            });
                        }
                    }
                });
            });
        });
    }
}
