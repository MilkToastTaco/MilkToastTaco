use eframe::egui;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

const VEHICLE_BASE_SIZE: egui::Vec2 = egui::Vec2::new(180.0, 80.0);

#[derive(Debug)]
pub struct VehicleCreatorState {
    pub id: String,
    pub name: String,
    pub family: String,
    pub category: String,
    pub year: String,
    pub art_path: String,
    pub mass_kg: f32,
    pub top_speed_kmh: f32,
    pub acceleration: f32,
    pub braking: f32,
    pub sprite_scale: f32,
    pub sprite_rotation_deg: f32,
    pub collision_width: f32,
    pub collision_height: f32,
    pub engine_displacement_cc: f32,
    pub engine_cylinders: i32,
    pub compression_ratio: f32,
    pub boost_ratio: f32,
    pub redline_rpm: f32,
    pub part_enabled: bool,
    pub part_id: String,
    pub part_image: String,
    pub part_mount_x: f32,
    pub part_mount_y: f32,
    pub part_size_x: f32,
    pub part_size_y: f32,
    pub part_rotation_speed: f32,
    pub part_projectile_image: String,
    pub part_projectile_speed: f32,
    pub status: String,
}

impl Default for VehicleCreatorState {
    fn default() -> Self {
        Self {
            id: "new_vehicle".to_string(),
            name: "New Vehicle".to_string(),
            family: "custom".to_string(),
            category: "cars".to_string(),
            year: String::new(),
            art_path: String::new(),
            mass_kg: 1500.0,
            top_speed_kmh: 150.0,
            acceleration: 5.0,
            braking: 10.0,
            sprite_scale: 1.0,
            sprite_rotation_deg: 0.0,
            collision_width: 153.0,
            collision_height: 68.0,
            engine_displacement_cc: 2000.0,
            engine_cylinders: 4,
            compression_ratio: 10.0,
            boost_ratio: 1.0,
            redline_rpm: 6500.0,
            part_enabled: false,
            part_id: "turret".to_string(),
            part_image: String::new(),
            part_mount_x: 0.0,
            part_mount_y: 0.0,
            part_size_x: 100.0,
            part_size_y: 60.0,
            part_rotation_speed: 90.0,
            part_projectile_image: String::new(),
            part_projectile_speed: 600.0,
            status: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawingTool {
    Pen,
    Select,
}

#[derive(Debug)]
struct VectorStroke {
    points: Vec<egui::Pos2>,
    color: egui::Color32,
    width: f32,
}

#[derive(Debug)]
struct VectorLayer {
    name: String,
    visible: bool,
    strokes: Vec<VectorStroke>,
}

#[derive(Debug)]
pub struct VectorArtState {
    pub file_stem: String,
    pub width: u32,
    pub height: u32,
    pub overwrite: bool,
    layers: Vec<VectorLayer>,
    active_layer: usize,
    selected: Option<(usize, usize)>,
    tool: DrawingTool,
    color: egui::Color32,
    stroke_width: f32,
    status: String,
}

impl Default for VectorArtState {
    fn default() -> Self {
        Self {
            file_stem: "mtt_artwork".to_string(),
            width: 512,
            height: 512,
            overwrite: false,
            layers: vec![VectorLayer {
                name: "Layer 1".to_string(),
                visible: true,
                strokes: Vec::new(),
            }],
            active_layer: 0,
            selected: None,
            tool: DrawingTool::Pen,
            color: egui::Color32::WHITE,
            stroke_width: 5.0,
            status: String::new(),
        }
    }
}

pub fn show_vehicle_creator_window(
    ctx: &egui::Context,
    open: &mut bool,
    state: &mut VehicleCreatorState,
    workspace: &Path,
    theme: &mtt_theme::Theme,
) {
    if !*open {
        return;
    }
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("mtt-vehicle-creator"),
        egui::ViewportBuilder::default()
            .with_title("Milk Toast Taco — Vehicle Creator")
            .with_inner_size([900.0, 760.0])
            .with_min_inner_size([680.0, 560.0]),
        |ctx, class| {
            crate::theme_ui::apply(ctx, theme);
            if class == egui::ViewportClass::Embedded {
                egui::CentralPanel::default().show(ctx, |ui| {
                    vehicle_creator_contents(ui, ctx, state, workspace);
                });
                return;
            }
            if ctx.input(|input| input.viewport().close_requested()) {
                *open = false;
            }
            egui::CentralPanel::default().show(ctx, |ui| {
                vehicle_creator_contents(ui, ctx, state, workspace);
            });
        },
    );
}

fn vehicle_creator_contents(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut VehicleCreatorState,
    workspace: &Path,
) {
    let dropped = ctx.input(|input| input.raw.dropped_files.clone());
    if let Some(path) = dropped.iter().find_map(|file| file.path.as_ref()) {
        state.art_path = path.display().to_string();
    }
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.heading("Create a vehicle");
        ui.label("Drop a top-down PNG/JPEG on this window or enter its path.");
        ui.separator();
        ui.columns(2, |columns| {
            columns[0].label("Vehicle ID");
            columns[0].text_edit_singleline(&mut state.id);
            columns[0].label("Display name");
            columns[0].text_edit_singleline(&mut state.name);
            columns[0].label("Family folder");
            columns[0].text_edit_singleline(&mut state.family);
            columns[0].label("Category");
            columns[0].text_edit_singleline(&mut state.category);
            columns[0].label("Model year (optional)");
            columns[0].text_edit_singleline(&mut state.year);

            columns[1].label("Artwork file");
            columns[1].text_edit_singleline(&mut state.art_path);
            columns[1].add(egui::Slider::new(&mut state.sprite_scale, 0.2..=4.0).text("Art / collider scale"));
            columns[1].add(
                egui::Slider::new(&mut state.sprite_rotation_deg, -180.0..=180.0)
                    .text("Art rotation"),
            );
            columns[1].add(
                egui::Slider::new(&mut state.collision_width, 24.0..=720.0)
                    .text("Collision width"),
            );
            columns[1].add(
                egui::Slider::new(&mut state.collision_height, 24.0..=320.0)
                    .text("Collision height"),
            );
            vehicle_preview(
                &mut columns[1],
                state.sprite_scale,
                state.sprite_rotation_deg,
                egui::vec2(state.collision_width, state.collision_height),
            );
        });

        ui.separator();
        ui.heading("Driving and engine");
        ui.horizontal(|ui| {
            ui.add(egui::Slider::new(&mut state.mass_kg, 200.0..=30000.0).text("Mass (kg)"));
            ui.add(
                egui::Slider::new(&mut state.top_speed_kmh, 5.0..=400.0).text("Top speed (km/h)"),
            );
        });
        ui.horizontal(|ui| {
            ui.add(egui::Slider::new(&mut state.acceleration, 0.1..=20.0).text("Acceleration (m/s²)"));
            ui.add(egui::Slider::new(&mut state.braking, 1.0..=30.0).text("Braking (m/s²)"));
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::Slider::new(&mut state.engine_displacement_cc, 250.0..=20000.0)
                    .text("Displacement (cc)"),
            );
            ui.add(egui::Slider::new(&mut state.engine_cylinders, 1..=16).text("Cylinders"));
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::Slider::new(&mut state.compression_ratio, 4.0..=25.0)
                    .text("Compression"),
            );
            ui.add(egui::Slider::new(&mut state.boost_ratio, 0.5..=4.0).text("Boost ratio"));
            ui.add(egui::Slider::new(&mut state.redline_rpm, 1000.0..=12000.0).text("Redline"));
        });
        performance_preview(ui, state);

        ui.separator();
        ui.checkbox(&mut state.part_enabled, "Add an articulated moving part");
        if state.part_enabled {
            ui.horizontal(|ui| {
                ui.label("Part ID");
                ui.text_edit_singleline(&mut state.part_id);
                ui.label("Part image");
                ui.text_edit_singleline(&mut state.part_image);
            });
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut state.part_mount_x, -300.0..=300.0).text("Mount X"));
                ui.add(egui::Slider::new(&mut state.part_mount_y, -300.0..=300.0).text("Mount Y"));
                ui.add(egui::Slider::new(&mut state.part_size_x, 8.0..=400.0).text("Width"));
                ui.add(egui::Slider::new(&mut state.part_size_y, 8.0..=400.0).text("Height"));
            });
            ui.horizontal(|ui| {
                ui.add(
                    egui::Slider::new(&mut state.part_rotation_speed, 1.0..=360.0)
                        .text("Aim speed °/s"),
                );
                ui.add(
                    egui::Slider::new(&mut state.part_projectile_speed, 50.0..=2000.0)
                        .text("Projectile speed"),
                );
            });
            ui.label("Turret control uses the right stick; fire uses the action key.");
            ui.text_edit_singleline(&mut state.part_projectile_image);
        }

        ui.separator();
        if ui.button("Create vehicle files").clicked() {
            state.status = match save_vehicle(state, workspace) {
                Ok(path) => format!("Created {}", path.display()),
                Err(error) => format!("Could not create vehicle: {error}"),
            };
        }
        if !state.status.is_empty() {
            ui.label(&state.status);
        }
        ui.small(
            "The preview outlines the game’s scale-based collision box. Output is written to data/vehicles/<family>/ and referenced artwork is copied into assets/.",
        );
    });
}

fn vehicle_preview(ui: &mut egui::Ui, scale: f32, rotation: f32, collision_size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(280.0, 140.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(25));
    let center = rect.center();
    let angle = rotation.to_radians();
    let display_scale = ((rect.width() - 24.0) / (VEHICLE_BASE_SIZE.x * scale))
        .min((rect.height() - 36.0) / (VEHICLE_BASE_SIZE.y * scale))
        .max(0.01);
    let body_half = VEHICLE_BASE_SIZE * (scale * display_scale * 0.5);
    let collision_half = collision_size * (scale * display_scale * 0.5);
    let corners = [
        egui::vec2(-body_half.x, -body_half.y),
        egui::vec2(body_half.x, -body_half.y),
        egui::vec2(body_half.x, body_half.y),
        egui::vec2(-body_half.x, body_half.y),
    ];
    let points: Vec<_> = corners
        .iter()
        .map(|point| {
            let rotated = egui::vec2(
                point.x * angle.cos() - point.y * angle.sin(),
                point.x * angle.sin() + point.y * angle.cos(),
            );
            center + rotated
        })
        .collect();
    painter.add(egui::Shape::convex_polygon(
        points.clone(),
        egui::Color32::from_rgb(90, 130, 165),
        egui::Stroke::new(1.0_f32, egui::Color32::TRANSPARENT),
    ));
    let collision_corners = [
        egui::vec2(-collision_half.x, -collision_half.y),
        egui::vec2(collision_half.x, -collision_half.y),
        egui::vec2(collision_half.x, collision_half.y),
        egui::vec2(-collision_half.x, collision_half.y),
    ];
    let collision_points: Vec<_> = collision_corners
        .iter()
        .map(|point| center + *point)
        .collect();
    for pair in collision_points
        .iter()
        .zip(collision_points.iter().cycle().skip(1))
        .take(4)
    {
        painter.line_segment(
            [*pair.0, *pair.1],
            egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(255, 170, 45)),
        );
    }
    painter.text(
        rect.left_bottom() + egui::vec2(6.0, -6.0),
        egui::Align2::LEFT_BOTTOM,
        "Orange = collision footprint",
        egui::FontId::proportional(11.0),
        egui::Color32::LIGHT_GRAY,
    );
}

fn performance_preview(ui: &mut egui::Ui, state: &VehicleCreatorState) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(440.0, 150.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    for fraction in [0.25, 0.5, 0.75] {
        let y = rect.top() + rect.height() * fraction;
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(50)),
        );
    }
    let peak = (state.engine_displacement_cc * state.boost_ratio / state.mass_kg.max(1.0))
        .clamp(0.0, 35.0);
    let points: Vec<_> = (0..=32)
        .map(|step| {
            let x = step as f32 / 32.0;
            let normalized_rpm = 0.25 + 0.75 * x;
            let torque_shape = (1.0 - (normalized_rpm - 0.55).abs() * 0.8).max(0.1);
            egui::pos2(
                rect.left() + x * rect.width(),
                rect.bottom() - torque_shape * (peak / 35.0) * (rect.height() - 24.0) - 12.0,
            )
        })
        .collect();
    for pair in points.windows(2) {
        painter.line_segment(
            [pair[0], pair[1]],
            egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(100, 210, 150)),
        );
    }
    painter.text(
        rect.left_top() + egui::vec2(8.0, 6.0),
        egui::Align2::LEFT_TOP,
        format!(
            "Illustrative torque profile · redline {:.0} RPM",
            state.redline_rpm
        ),
        egui::FontId::proportional(11.0),
        egui::Color32::LIGHT_GRAY,
    );
    let speed_ms = state.top_speed_kmh / 3.6;
    let stopping_distance_m = speed_ms * speed_ms / (2.0 * state.braking.max(0.1));
    painter.text(
        rect.left_bottom() + egui::vec2(8.0, -6.0),
        egui::Align2::LEFT_BOTTOM,
        format!("Estimated full-stop distance: {stopping_distance_m:.1} m"),
        egui::FontId::proportional(11.0),
        egui::Color32::LIGHT_GRAY,
    );
}

fn save_vehicle(state: &VehicleCreatorState, workspace: &Path) -> Result<PathBuf, String> {
    validate_slug(&state.id, "vehicle ID")?;
    validate_slug(&state.family, "family")?;
    if state.name.trim().is_empty() {
        return Err("display name cannot be empty".to_string());
    }
    if !state
        .category
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return Err("category may contain only letters, numbers, and underscores".to_string());
    }
    let year = if state.year.trim().is_empty() {
        None
    } else {
        let year = state
            .year
            .trim()
            .parse::<u16>()
            .map_err(|_| "model year must be a number".to_string())?;
        if !(1886..=2100).contains(&year) {
            return Err("model year must be between 1886 and 2100".to_string());
        }
        Some(year)
    };
    if !state.mass_kg.is_finite()
        || state.mass_kg <= 0.0
        || !state.top_speed_kmh.is_finite()
        || state.top_speed_kmh <= 0.0
        || !state.acceleration.is_finite()
        || state.acceleration < 0.0
        || !state.braking.is_finite()
        || state.braking < 0.0
    {
        return Err(
            "mass, speed, acceleration, and braking must be valid positive values".to_string(),
        );
    }
    if state.part_enabled && (state.part_id.trim().is_empty() || state.part_image.trim().is_empty())
    {
        return Err("moving parts need an ID and artwork path".to_string());
    }
    if state.part_enabled {
        validate_slug(state.part_id.trim(), "moving part ID")?;
    }
    if state.part_enabled && state.part_projectile_image.trim().is_empty() {
        return Err("moving parts need projectile artwork".to_string());
    }

    let output = workspace
        .join("data")
        .join("vehicles")
        .join(state.family.trim())
        .join(format!("{}.xml", state.id.trim()));
    if output.exists() {
        return Err(format!(
            "{} already exists; choose a different ID",
            output.display()
        ));
    }
    let art = resolve_art(&state.art_path, workspace, &state.family)?;
    let (part_image, projectile_image) = if state.part_enabled {
        (
            resolve_game_asset(
                &state.part_image,
                workspace,
                &state.family,
                state.part_id.trim(),
            )?,
            resolve_game_asset(
                &state.part_projectile_image,
                workspace,
                &state.family,
                &format!("{}_projectile", state.part_id.trim()),
            )?,
        )
    } else {
        (String::new(), String::new())
    };
    let max_forward = state.top_speed_kmh / 0.30;
    let max_reverse = max_forward * 0.326;
    let arcade_accel = state.acceleration * 68.0;
    let arcade_brake = state.braking * 62.0;
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<vehicle id=\"{}\" name=\"{}\" category=\"{}\" image=\"{}\"",
        xml_escape(state.id.trim()),
        xml_escape(state.name.trim()),
        xml_escape(state.category.trim()),
        xml_escape(&art)
    );
    if let Some(year) = year {
        xml.push_str(&format!(" year=\"{year}\""));
    }
    xml.push_str(&format!(
        ">\n    <physics mass_kg=\"{:.1}\" top_speed_kmh=\"{:.1}\" accel_ms2=\"{:.2}\" brake_ms2=\"{:.2}\" />\n    <engine displacement_cc=\"{:.0}\" cylinders=\"{}\" compression_ratio=\"{:.2}\" fuel_type=\"petrol\" boost_ratio=\"{:.2}\" idle_rpm=\"700\" redline_rpm=\"{:.0}\" />\n    <arcade max_forward=\"{max_forward:.1}\" max_reverse=\"{max_reverse:.1}\" accel=\"{arcade_accel:.1}\" brake=\"{arcade_brake:.1}\" rolling_drag=\"60\" speed_drag=\"1.8\" sprite_scale=\"{:.2}\" sprite_rotation_deg=\"{:.1}\" collision_width_px=\"{:.1}\" collision_height_px=\"{:.1}\" />\n",
        state.mass_kg,
        state.top_speed_kmh,
        state.acceleration,
        state.braking,
        state.engine_displacement_cc,
        state.engine_cylinders,
        state.compression_ratio,
        state.boost_ratio,
        state.redline_rpm,
        state.sprite_scale,
        state.sprite_rotation_deg,
        state.collision_width,
        state.collision_height,
    ));
    if state.part_enabled {
        xml.push_str(&format!(
            "    <articulated_parts>\n        <part id=\"{}\" image=\"{}\" mount_x=\"{:.1}\" mount_y=\"{:.1}\" size_x=\"{:.1}\" size_y=\"{:.1}\" pivot_x=\"0.5\" pivot_y=\"0.5\" control=\"right_stick\" rotation_speed_deg_s=\"{:.1}\" muzzle_x=\"{:.1}\" projectile_image=\"{}\" projectile_speed=\"{:.1}\" projectile_damage=\"25\" fire_interval_s=\"0.8\" />\n    </articulated_parts>\n",
            xml_escape(state.part_id.trim()),
            xml_escape(&part_image),
            state.part_mount_x,
            state.part_mount_y,
            state.part_size_x,
            state.part_size_y,
            state.part_rotation_speed,
            state.part_size_x * 0.5,
            xml_escape(&projectile_image),
            state.part_projectile_speed,
        ));
    }
    xml.push_str("</vehicle>\n");

    fs::create_dir_all(output.parent().expect("vehicle output has a parent"))
        .map_err(|error| error.to_string())?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&output)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!("{} already exists; choose a different ID", output.display())
            } else {
                error.to_string()
            }
        })?;
    if let Err(error) = file.write_all(xml.as_bytes()) {
        let _ = fs::remove_file(&output);
        return Err(error.to_string());
    }
    Ok(output)
}

fn resolve_art(input: &str, workspace: &Path, family: &str) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("drop or select a top-down vehicle image first".to_string());
    }
    let supplied = PathBuf::from(input);
    if supplied.is_absolute() {
        if !supplied.is_file() {
            return Err("the selected artwork file does not exist".to_string());
        }
        let filename = supplied
            .file_name()
            .ok_or_else(|| "artwork path has no filename".to_string())?;
        let filename = filename.to_string_lossy();
        validate_image_extension(&filename)?;
        let destination = workspace
            .join("assets")
            .join("2D")
            .join("vehicles_full")
            .join(family)
            .join(filename.as_ref());
        copy_new_file(&supplied, &destination)?;
        return Ok(format!(
            "2D/vehicles_full/{family}/{}",
            filename.replace('\\', "/")
        ));
    }

    let normalized = input.trim().replace('\\', "/");
    let relative = normalized.strip_prefix("assets/").unwrap_or(&normalized);
    let vehicle_art = if relative.starts_with("2D/") {
        relative.to_string()
    } else {
        format!("2D/vehicles_full/{relative}")
    };
    resolve_relative_asset(&vehicle_art, workspace)
}

fn resolve_game_asset(
    input: &str,
    workspace: &Path,
    family: &str,
    asset_prefix: &str,
) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("moving-part artwork path cannot be empty".to_string());
    }
    validate_image_extension(input)?;
    let supplied = PathBuf::from(input);
    if !supplied.is_absolute() {
        return resolve_relative_asset(input, workspace);
    }
    if !supplied.is_file() {
        return Err("the selected moving-part image does not exist".to_string());
    }
    let filename = supplied
        .file_name()
        .ok_or_else(|| "moving-part image path has no filename".to_string())?
        .to_string_lossy();
    let filename = format!("{asset_prefix}_{filename}");
    let destination = workspace
        .join("assets")
        .join("2D")
        .join("user_art")
        .join("vehicle_parts")
        .join(family)
        .join(&filename);
    copy_new_file(&supplied, &destination)?;
    Ok(format!("2D/user_art/vehicle_parts/{family}/{filename}"))
}

fn resolve_relative_asset(input: &str, workspace: &Path) -> Result<String, String> {
    let normalized = input.trim().replace('\\', "/");
    let relative = normalized.strip_prefix("assets/").unwrap_or(&normalized);
    let relative_path = Path::new(relative);
    if relative.is_empty()
        || relative_path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("artwork path must stay inside the assets folder".to_string());
    }
    let source = workspace
        .join("assets")
        .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
    if !source.is_file() {
        return Err("artwork path must be absolute or relative to assets/".to_string());
    }
    validate_image_extension(relative)?;
    Ok(relative.to_string())
}

fn copy_new_file(source: &Path, destination: &Path) -> Result<(), String> {
    let bytes = fs::read(source).map_err(|error| error.to_string())?;
    if destination.exists() {
        if fs::read(destination).map_err(|error| error.to_string())? == bytes {
            return Ok(());
        }
        return Err(format!(
            "{} already exists with different artwork",
            destination.display()
        ));
    }
    fs::create_dir_all(destination.parent().expect("copied asset has a parent"))
        .map_err(|error| error.to_string())?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!("{} was created by another writer", destination.display())
            } else {
                error.to_string()
            }
        })?;
    if let Err(error) = output.write_all(&bytes) {
        let _ = fs::remove_file(destination);
        return Err(error.to_string());
    }
    Ok(())
}

fn validate_image_extension(path: &str) -> Result<(), String> {
    match Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png" | "jpg" | "jpeg") => Ok(()),
        _ => Err("artwork must be a PNG or JPEG file".to_string()),
    }
}

fn validate_slug(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty()
        || !value.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
        })
    {
        return Err(format!(
            "{label} must use lowercase letters, numbers, and underscores"
        ));
    }
    Ok(())
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&apos;")
}

pub fn show_vector_art_window(
    ctx: &egui::Context,
    open: &mut bool,
    state: &mut VectorArtState,
    workspace: &Path,
    theme: &mtt_theme::Theme,
) {
    if !*open {
        return;
    }
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("mtt-vector-art"),
        egui::ViewportBuilder::default()
            .with_title("Milk Toast Taco — Vector Art Studio")
            .with_inner_size([940.0, 780.0])
            .with_min_inner_size([680.0, 560.0]),
        |ctx, class| {
            crate::theme_ui::apply(ctx, theme);
            if class == egui::ViewportClass::Embedded {
                egui::CentralPanel::default().show(ctx, |ui| {
                    vector_art_contents(ui, ctx, state, workspace);
                });
                return;
            }
            if ctx.input(|input| input.viewport().close_requested()) {
                *open = false;
            }
            egui::CentralPanel::default().show(ctx, |ui| {
                vector_art_contents(ui, ctx, state, workspace);
            });
        },
    );
}

fn vector_art_contents(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut VectorArtState,
    workspace: &Path,
) {
    egui::TopBottomPanel::top("vector_tools").show_inside(ui, |ui| {
        ui.horizontal(|ui| {
            ui.heading("Vector Art Studio");
            ui.selectable_value(&mut state.tool, DrawingTool::Pen, "Pen");
            ui.selectable_value(&mut state.tool, DrawingTool::Select, "Select / Move");
            ui.color_edit_button_srgba(&mut state.color);
            ui.add(egui::Slider::new(&mut state.stroke_width, 1.0..=48.0).text("Stroke"));
        });
        ui.horizontal(|ui| {
            ui.label("Canvas");
            ui.add(egui::Slider::new(&mut state.width, 64..=2048).text("Width"));
            ui.add(egui::Slider::new(&mut state.height, 64..=2048).text("Height"));
            ui.label("Output name");
            ui.text_edit_singleline(&mut state.file_stem);
        });
    });

    egui::SidePanel::left("vector_layers")
        .default_width(190.0)
        .show_inside(ui, |ui| {
            ui.heading("Layers");
            if ui.button("+ Add layer").clicked() {
                state.layers.push(VectorLayer {
                    name: format!("Layer {}", state.layers.len() + 1),
                    visible: true,
                    strokes: Vec::new(),
                });
                state.active_layer = state.layers.len() - 1;
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                let active_layer = state.active_layer;
                let can_remove = state.layers.len() > 1;
                let mut selected_layer = None;
                let mut removed_layer = None;
                for index in 0..state.layers.len() {
                    let mut activate = false;
                    let layer = &mut state.layers[index];
                    ui.horizontal(|ui| {
                        if ui.selectable_label(active_layer == index, "").clicked() {
                            activate = true;
                        }
                        ui.checkbox(&mut layer.visible, "");
                        ui.text_edit_singleline(&mut layer.name);
                        if ui.small_button("×").clicked() && can_remove {
                            removed_layer = Some(index);
                        }
                    });
                    if activate {
                        selected_layer = Some(index);
                    }
                }
                if let Some(index) = selected_layer {
                    state.active_layer = index;
                }
                if let Some(index) = removed_layer {
                    state.layers.remove(index);
                    state.active_layer = state.active_layer.min(state.layers.len() - 1);
                    state.selected = None;
                }
            });
            ui.separator();
            if ui.button("Delete selected stroke").clicked() {
                if let Some((layer, stroke)) = state.selected.take() {
                    if let Some(layer) = state.layers.get_mut(layer) {
                        if stroke < layer.strokes.len() {
                            layer.strokes.remove(stroke);
                        }
                    }
                }
            }
            ui.checkbox(&mut state.overwrite, "Overwrite existing exports");
        });

    egui::CentralPanel::default().show_inside(ui, |ui| {
        ui.label("Draw freehand paths with Pen. Choose Select / Move, then drag a path to reposition it.");
        egui::ScrollArea::both().show(ui, |ui| {
            draw_vector_canvas(ui, ctx, state);
        });
        ui.horizontal(|ui| {
            if ui.button("Export SVG + game-ready PNG").clicked() {
                state.status = match export_vector_art(state, workspace) {
                    Ok(path) => format!("Exported SVG and PNG to {}", path.display()),
                    Err(error) => format!("Could not export artwork: {error}"),
                };
            }
            if !state.status.is_empty() {
                ui.label(&state.status);
            }
        });
        ui.small("SVG keeps the editable vector source; the matching transparent PNG can be loaded by the game.");
    });
}

fn draw_vector_canvas(ui: &mut egui::Ui, ctx: &egui::Context, state: &mut VectorArtState) {
    let scale = 1.0;
    let canvas_size = egui::vec2(state.width as f32 * scale, state.height as f32 * scale);
    let (rect, response) = ui.allocate_exact_size(canvas_size, egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, egui::Color32::from_gray(30));
    painter.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.0_f32, egui::Color32::from_gray(100)),
    );

    if response.drag_started() {
        if let Some(pointer) = ctx.input(|input| input.pointer.interact_pos()) {
            let local = pointer - rect.min;
            if state.tool == DrawingTool::Pen {
                if let Some(layer) = state.layers.get_mut(state.active_layer) {
                    if layer.visible {
                        layer.strokes.push(VectorStroke {
                            points: vec![egui::pos2(local.x, local.y)],
                            color: state.color,
                            width: state.stroke_width,
                        });
                        state.selected = Some((state.active_layer, layer.strokes.len() - 1));
                    }
                }
            } else {
                state.selected = nearest_stroke(state, local);
            }
        }
    }
    if response.dragged() {
        let delta = ctx.input(|input| input.pointer.delta());
        match state.tool {
            DrawingTool::Pen => {
                if let Some(pointer) = ctx.input(|input| input.pointer.interact_pos()) {
                    let local = pointer - rect.min;
                    if let Some((layer_index, stroke_index)) = state.selected {
                        if let Some(stroke) = state
                            .layers
                            .get_mut(layer_index)
                            .and_then(|layer| layer.strokes.get_mut(stroke_index))
                        {
                            let local_position = egui::pos2(local.x, local.y);
                            if stroke
                                .points
                                .last()
                                .is_none_or(|last| last.distance(local_position) >= 1.5)
                            {
                                stroke.points.push(local_position);
                            }
                        }
                    }
                }
            }
            DrawingTool::Select => {
                if let Some((layer_index, stroke_index)) = state.selected {
                    if let Some(stroke) = state
                        .layers
                        .get_mut(layer_index)
                        .and_then(|layer| layer.strokes.get_mut(stroke_index))
                    {
                        for point in &mut stroke.points {
                            *point += delta;
                        }
                    }
                }
            }
        }
    }

    for (layer_index, layer) in state.layers.iter().enumerate() {
        if !layer.visible {
            continue;
        }
        for (stroke_index, stroke) in layer.strokes.iter().enumerate() {
            let selected = state.selected == Some((layer_index, stroke_index));
            let color = if selected {
                egui::Color32::YELLOW
            } else {
                stroke.color
            };
            for pair in stroke.points.windows(2) {
                painter.line_segment(
                    [rect.min + pair[0].to_vec2(), rect.min + pair[1].to_vec2()],
                    egui::Stroke::new(stroke.width, color),
                );
            }
            if stroke.points.len() == 1 {
                painter.circle_filled(
                    rect.min + stroke.points[0].to_vec2(),
                    stroke.width * 0.5,
                    color,
                );
            }
        }
    }
}

fn nearest_stroke(state: &VectorArtState, point: egui::Vec2) -> Option<(usize, usize)> {
    let mut nearest = None;
    let mut nearest_distance = 16.0_f32;
    for (layer_index, layer) in state.layers.iter().enumerate() {
        if !layer.visible {
            continue;
        }
        for (stroke_index, stroke) in layer.strokes.iter().enumerate() {
            for pair in stroke.points.windows(2) {
                let start = pair[0].to_vec2();
                let segment = pair[1] - pair[0];
                let denominator = segment.length_sq();
                let t = if denominator > 0.0 {
                    ((point - start).dot(segment) / denominator).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let distance = (point - (start + segment * t)).length();
                if distance < nearest_distance {
                    nearest_distance = distance;
                    nearest = Some((layer_index, stroke_index));
                }
            }
            if stroke.points.len() == 1 {
                let distance = (point - stroke.points[0].to_vec2()).length();
                if distance < nearest_distance {
                    nearest_distance = distance;
                    nearest = Some((layer_index, stroke_index));
                }
            }
        }
    }
    nearest
}

fn export_vector_art(state: &VectorArtState, workspace: &Path) -> Result<PathBuf, String> {
    validate_slug(&state.file_stem, "artwork name")?;
    let output_dir = workspace.join("assets").join("2D").join("user_art");
    fs::create_dir_all(&output_dir).map_err(|error| error.to_string())?;
    let svg_path = output_dir.join(format!("{}.svg", state.file_stem));
    let png_path = output_dir.join(format!("{}.png", state.file_stem));
    if !state.overwrite && (svg_path.exists() || png_path.exists()) {
        return Err(
            "an SVG or PNG with this name already exists; enable overwrite to replace it"
                .to_string(),
        );
    }
    fs::write(&svg_path, render_svg(state)).map_err(|error| error.to_string())?;
    render_png(state)
        .save(&png_path)
        .map_err(|error| error.to_string())?;
    Ok(svg_path)
}

fn render_svg(state: &VectorArtState) -> String {
    let mut svg = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\">\n",
        state.width, state.height, state.width, state.height
    );
    for layer in &state.layers {
        if !layer.visible {
            continue;
        }
        svg.push_str(&format!("  <g id=\"{}\">\n", xml_escape(&layer.name)));
        for stroke in &layer.strokes {
            let color = stroke.color;
            let points = stroke
                .points
                .iter()
                .map(|point| format!("{:.1},{:.1}", point.x, point.y))
                .collect::<Vec<_>>()
                .join(" ");
            if points.is_empty() {
                continue;
            }
            svg.push_str(&format!(
                "    <polyline points=\"{points}\" fill=\"none\" stroke=\"#{:02x}{:02x}{:02x}\" stroke-opacity=\"{:.3}\" stroke-width=\"{:.2}\" stroke-linecap=\"round\" stroke-linejoin=\"round\" />\n",
                color.r(),
                color.g(),
                color.b(),
                color.a() as f32 / 255.0,
                stroke.width
            ));
        }
        svg.push_str("  </g>\n");
    }
    svg.push_str("</svg>\n");
    svg
}

fn render_png(state: &VectorArtState) -> image::RgbaImage {
    let mut image = image::RgbaImage::new(state.width, state.height);
    for layer in &state.layers {
        if !layer.visible {
            continue;
        }
        for stroke in &layer.strokes {
            let color = image::Rgba(stroke.color.to_array());
            if stroke.points.len() == 1 {
                draw_brush(
                    &mut image,
                    stroke.points[0].x.round() as i32,
                    stroke.points[0].y.round() as i32,
                    stroke.width,
                    color,
                );
            }
            for pair in stroke.points.windows(2) {
                draw_line(&mut image, pair[0], pair[1], stroke.width, color);
            }
        }
    }
    image
}

fn draw_line(
    image: &mut image::RgbaImage,
    start: egui::Pos2,
    end: egui::Pos2,
    width: f32,
    color: image::Rgba<u8>,
) {
    let start = [start.x.round() as i32, start.y.round() as i32];
    let end = [end.x.round() as i32, end.y.round() as i32];
    let steps = (end[0] - start[0])
        .abs()
        .max((end[1] - start[1]).abs())
        .max(1);
    for step in 0..=steps {
        let fraction = step as f32 / steps as f32;
        let x = (start[0] as f32 + (end[0] - start[0]) as f32 * fraction).round() as i32;
        let y = (start[1] as f32 + (end[1] - start[1]) as f32 * fraction).round() as i32;
        draw_brush(image, x, y, width, color);
    }
}

fn draw_brush(
    image: &mut image::RgbaImage,
    center_x: i32,
    center_y: i32,
    width: f32,
    color: image::Rgba<u8>,
) {
    let radius = (width * 0.5).ceil() as i32;
    let radius_squared = (width * 0.5).powi(2);
    for y in (center_y - radius)..=(center_y + radius) {
        for x in (center_x - radius)..=(center_x + radius) {
            if (x - center_x).pow(2) as f32 + (y - center_y).pow(2) as f32 > radius_squared {
                continue;
            }
            if x >= 0 && y >= 0 && x < image.width() as i32 && y < image.height() as i32 {
                image.put_pixel(x as u32, y as u32, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_workspace(label: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let workspace =
            std::env::temp_dir().join(format!("mtt-{label}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&workspace).expect("temporary workspace");
        workspace
    }

    fn write_test_png(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("test image parent");
        }
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255]))
            .save(path)
            .expect("test image");
    }

    #[test]
    fn vehicle_creator_writes_a_game_ready_definition_and_copies_art() {
        let workspace = temporary_workspace("vehicle-tool");
        let art = workspace.join("source.png");
        write_test_png(&art);
        let mut state = VehicleCreatorState::default();
        state.id = "test_tank".to_string();
        state.name = "Tank & Tractor".to_string();
        state.family = "test_family".to_string();
        state.art_path = art.display().to_string();
        state.part_enabled = true;
        state.part_image = art.display().to_string();
        state.part_projectile_image = art.display().to_string();
        state.collision_width = 210.0;
        state.collision_height = 72.0;

        let output = save_vehicle(&state, &workspace).expect("generated vehicle");
        let xml = fs::read_to_string(&output).expect("vehicle XML");
        let document = roxmltree::Document::parse(&xml).expect("valid XML");
        let root = document.root_element();
        assert_eq!(root.attribute("id"), Some("test_tank"));
        assert_eq!(root.attribute("name"), Some("Tank & Tractor"));
        let arcade = root
            .children()
            .find(|node| node.has_tag_name("arcade"))
            .expect("arcade tuning");
        assert_eq!(arcade.attribute("max_forward"), Some("500.0"));
        assert_eq!(arcade.attribute("collision_width_px"), Some("210.0"));
        assert_eq!(arcade.attribute("collision_height_px"), Some("72.0"));
        let part = root
            .descendants()
            .find(|node| node.has_tag_name("part"))
            .expect("articulated part");
        assert_eq!(part.attribute("control"), Some("right_stick"));
        assert!(workspace
            .join("assets")
            .join(root.attribute("image").expect("vehicle image"))
            .is_file());
        assert!(workspace
            .join("assets")
            .join(part.attribute("image").expect("part image"))
            .is_file());
        assert!(workspace
            .join("assets")
            .join(
                part.attribute("projectile_image")
                    .expect("projectile image")
            )
            .is_file());
        fs::remove_dir_all(workspace).expect("remove test workspace");
    }

    #[test]
    fn vehicle_art_paths_cannot_escape_the_assets_directory() {
        let workspace = temporary_workspace("vehicle-path");
        assert!(resolve_relative_asset("../outside.png", &workspace).is_err());
        assert!(resolve_relative_asset("2D/../../outside.png", &workspace).is_err());
        fs::remove_dir_all(workspace).expect("remove test workspace");
    }

    #[test]
    fn vehicle_creator_resolves_art_relative_to_the_assets_root() {
        let workspace = temporary_workspace("vehicle-relative-art");
        let art = workspace
            .join("assets")
            .join("2D")
            .join("vehicles_full")
            .join("custom")
            .join("relative.png");
        write_test_png(&art);
        let mut state = VehicleCreatorState::default();
        state.id = "relative_vehicle".to_string();
        state.family = "custom".to_string();
        state.art_path = "assets/2D/vehicles_full/custom/relative.png".to_string();

        let output = save_vehicle(&state, &workspace).expect("generated vehicle");
        let xml = fs::read_to_string(output).expect("vehicle XML");
        assert!(xml.contains("image=\"2D/vehicles_full/custom/relative.png\""));
        fs::remove_dir_all(workspace).expect("remove test workspace");
    }

    #[test]
    fn vector_export_keeps_layers_and_escapes_layer_names() {
        let mut state = VectorArtState::default();
        state.layers[0].name = "body & trim".to_string();
        state.layers[0].strokes.push(VectorStroke {
            points: vec![egui::pos2(1.0, 2.0), egui::pos2(3.0, 4.0)],
            color: egui::Color32::WHITE,
            width: 2.0,
        });
        let svg = render_svg(&state);
        assert!(svg.contains("id=\"body &amp; trim\""));
        assert!(svg.contains("points=\"1.0,2.0 3.0,4.0\""));
    }

    #[test]
    fn png_export_renders_strokes_with_alpha() {
        let mut state = VectorArtState::default();
        state.width = 16;
        state.height = 16;
        state.layers[0].strokes.push(VectorStroke {
            points: vec![egui::pos2(2.0, 8.0), egui::pos2(13.0, 8.0)],
            color: egui::Color32::RED,
            width: 3.0,
        });
        let png = render_png(&state);
        assert_eq!(png.get_pixel(8, 8).0, [255, 0, 0, 255]);
        assert_eq!(png.get_pixel(0, 0).0, [0, 0, 0, 0]);
    }

    #[test]
    fn vector_export_writes_both_formats_and_requires_overwrite_consent() {
        let workspace = temporary_workspace("vector-tool");
        let mut state = VectorArtState::default();
        state.file_stem = "test_art".to_string();
        state.width = 16;
        state.height = 16;
        state.layers[0].strokes.push(VectorStroke {
            points: vec![egui::pos2(2.0, 8.0), egui::pos2(13.0, 8.0)],
            color: egui::Color32::RED,
            width: 3.0,
        });
        let svg = export_vector_art(&state, &workspace).expect("export artwork");
        let png = svg.with_extension("png");
        assert!(svg.is_file());
        assert!(png.is_file());
        assert!(export_vector_art(&state, &workspace).is_err());
        state.overwrite = true;
        export_vector_art(&state, &workspace).expect("explicit overwrite");
        fs::remove_dir_all(workspace).expect("remove test workspace");
    }
}
