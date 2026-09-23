use eframe::egui;
use std::process::Command;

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

struct LauncherApp {
    active_view: ActiveView,
    status_message: String,
    graphics_quality: String,
    fullscreen: bool,
    logo_texture: Option<egui::TextureHandle>,
}

impl Default for LauncherApp {
    fn default() -> Self {
        Self {
            active_view: ActiveView::Home,
            status_message: "Ready to launch!".to_string(),
            graphics_quality: "High".to_string(),
            fullscreen: true,
            logo_texture: None,
        }
    }
}

impl LauncherApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut app = Self::default();
        app.logo_texture = load_logo_texture(&cc.egui_ctx);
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
                            ui.heading("Welcome");
                            ui.label("Select a mode on the left to jump directly into the simulator!");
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