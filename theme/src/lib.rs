//! Shared XML theme discovery, parsing, and selection for MTT user interfaces.
//!
//! egui versions differ between the Launcher and Game3D, so this crate keeps
//! theme data independent of egui. Each application maps the same theme data
//! to its own egui version.

use roxmltree::{Document, Node};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_THEME_ID: &str = "default";
const MAX_THEME_FILE_BYTES: u64 = 1024 * 1024;
const SETTINGS_FILE_NAME: &str = "theme_settings.xml";

/// One RGBA colour from a user-authored theme file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ThemeColor {
    fn from_hex(value: &str) -> Result<Self, String> {
        let hex = value
            .strip_prefix('#')
            .ok_or_else(|| "colour must start with '#'".to_string())?;
        if !hex.is_ascii() {
            return Err("colour must use ASCII hexadecimal digits".to_string());
        }
        if hex.len() != 6 && hex.len() != 8 {
            return Err("colour must use #RRGGBB or #RRGGBBAA".to_string());
        }
        let parse_pair = |offset| {
            u8::from_str_radix(&hex[offset..offset + 2], 16)
                .map_err(|_| "colour contains invalid hexadecimal digits".to_string())
        };
        Ok(Self {
            r: parse_pair(0)?,
            g: parse_pair(2)?,
            b: parse_pair(4)?,
            a: if hex.len() == 8 { parse_pair(6)? } else { 255 },
        })
    }
}

/// The palette values supported by the universal theme format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeColors {
    pub accent: ThemeColor,
    pub background: ThemeColor,
    pub panel: ThemeColor,
    pub widget: ThemeColor,
    pub widget_hovered: ThemeColor,
    pub widget_active: ThemeColor,
    pub text: ThemeColor,
    pub text_weak: ThemeColor,
    pub stroke: ThemeColor,
    pub selection: ThemeColor,
    pub hyperlink: ThemeColor,
    pub error: ThemeColor,
    pub warning: ThemeColor,
    pub success: ThemeColor,
}

impl Default for ThemeColors {
    fn default() -> Self {
        Self {
            accent: rgb(120, 180, 255),
            background: rgb(18, 18, 18),
            panel: rgb(28, 28, 28),
            widget: rgb(45, 45, 45),
            widget_hovered: rgb(60, 60, 60),
            widget_active: rgb(75, 75, 75),
            text: rgb(230, 230, 230),
            text_weak: rgb(160, 160, 160),
            stroke: rgb(75, 75, 75),
            selection: rgba(120, 180, 255, 64),
            hyperlink: rgb(100, 170, 255),
            error: rgb(255, 100, 100),
            warning: rgb(255, 180, 60),
            success: rgb(100, 210, 130),
        }
    }
}

/// Layout controls supported by the universal theme format.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeStyle {
    pub corner_radius: f32,
    pub window_rounding: f32,
    pub item_spacing_x: f32,
    pub item_spacing_y: f32,
}

impl Default for ThemeStyle {
    fn default() -> Self {
        Self {
            corner_radius: 6.0,
            window_rounding: 8.0,
            item_spacing_x: 8.0,
            item_spacing_y: 6.0,
        }
    }
}

/// Parsed theme metadata and its visual properties.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub description: String,
    pub dark: bool,
    pub builtin: bool,
    pub colors: ThemeColors,
    pub style: ThemeStyle,
}

impl Theme {
    /// Returns the built-in dark theme used when no custom theme is selected.
    pub fn default_theme() -> Self {
        Self {
            id: DEFAULT_THEME_ID.to_string(),
            name: "Default Dark".to_string(),
            author: "Milk Toast Taco".to_string(),
            version: "1".to_string(),
            description: "The standard dark appearance.".to_string(),
            dark: true,
            builtin: true,
            colors: ThemeColors::default(),
            style: ThemeStyle::default(),
        }
    }
}

/// Installed themes, the selected theme, and non-fatal discovery warnings.
#[derive(Clone, Debug)]
pub struct ThemeCatalog {
    pub themes: Vec<Theme>,
    pub active_id: String,
    pub warnings: Vec<String>,
    themes_directory: PathBuf,
}

impl Default for ThemeCatalog {
    fn default() -> Self {
        Self {
            themes: vec![Theme::default_theme()],
            active_id: DEFAULT_THEME_ID.to_string(),
            warnings: Vec::new(),
            themes_directory: PathBuf::new(),
        }
    }
}

impl ThemeCatalog {
    /// Loads installed XML themes and the globally selected theme.
    pub fn load() -> Result<Self, String> {
        Self::load_from(&app_data_directory()?)
    }

    fn load_from(app_data: &Path) -> Result<Self, String> {
        let themes_directory = app_data.join("themes");
        fs::create_dir_all(&themes_directory).map_err(|error| {
            format!(
                "Could not create themes directory '{}': {error}",
                themes_directory.display()
            )
        })?;

        let (themes, mut warnings) = scan_theme_directory(&themes_directory);
        let settings_path = app_data.join(SETTINGS_FILE_NAME);
        let active_id = match fs::read_to_string(&settings_path) {
            Ok(xml) => match active_id_from_xml(&xml) {
                Ok(id) => id,
                Err(error) => {
                    warnings.push(format!(
                        "Could not read theme selection '{}': {error}",
                        settings_path.display()
                    ));
                    DEFAULT_THEME_ID.to_string()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                DEFAULT_THEME_ID.to_string()
            }
            Err(error) => {
                warnings.push(format!(
                    "Could not read theme selection '{}': {error}",
                    settings_path.display()
                ));
                DEFAULT_THEME_ID.to_string()
            }
        };
        let active_id = if themes.iter().any(|theme| theme.id == active_id) {
            active_id
        } else {
            warnings.push(format!(
                "Selected theme '{active_id}' is not installed; using the default theme."
            ));
            DEFAULT_THEME_ID.to_string()
        };

        Ok(Self {
            themes,
            active_id,
            warnings,
            themes_directory,
        })
    }

    /// Returns the selected theme, falling back to the built-in theme.
    pub fn active_theme(&self) -> &Theme {
        self.themes
            .iter()
            .find(|theme| theme.id == self.active_id)
            .or_else(|| {
                self.themes
                    .iter()
                    .find(|theme| theme.id == DEFAULT_THEME_ID)
            })
            .expect("the built-in theme is always present")
    }

    /// Persists an installed theme selection for both the Launcher and Game3D.
    pub fn select_theme(&mut self, id: &str) -> Result<(), String> {
        if !self.themes.iter().any(|theme| theme.id == id) {
            return Err(format!("Theme '{id}' is not installed."));
        }
        let app_data = self
            .themes_directory
            .parent()
            .ok_or_else(|| "Themes directory has no user data parent.".to_string())?;
        fs::create_dir_all(app_data).map_err(|error| {
            format!(
                "Could not create user data directory '{}': {error}",
                app_data.display()
            )
        })?;
        let path = app_data.join(SETTINGS_FILE_NAME);
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<theme_settings active=\"{}\" />\n",
            escape_xml_attribute(id)
        );
        fs::write(&path, xml).map_err(|error| {
            format!(
                "Could not save theme selection '{}': {error}",
                path.display()
            )
        })?;
        self.active_id = id.to_string();
        Ok(())
    }

    /// Returns the install folder for opening from the Launcher.
    pub fn themes_directory(&self) -> &Path {
        &self.themes_directory
    }

    /// Re-scans the install folder and keeps the current selection when present.
    pub fn refresh(&mut self) -> Result<(), String> {
        let previous_id = self.active_id.clone();
        let app_data = if let Some(parent) = self.themes_directory.parent() {
            parent.to_path_buf()
        } else {
            app_data_directory()?
        };
        let themes_directory = app_data.join("themes");
        fs::create_dir_all(&themes_directory).map_err(|error| {
            format!(
                "Could not create themes directory '{}': {error}",
                themes_directory.display()
            )
        })?;
        let (themes, warnings) = scan_theme_directory(&themes_directory);
        self.active_id = if themes.iter().any(|theme| theme.id == previous_id) {
            previous_id
        } else {
            DEFAULT_THEME_ID.to_string()
        };
        self.themes = themes;
        self.warnings = warnings;
        self.themes_directory = themes_directory;
        Ok(())
    }
}

/// Parses one theme file, using the file stem as its stable selection ID.
pub fn parse_theme(xml: &str, id: &str) -> Result<Theme, String> {
    let document = Document::parse(xml).map_err(|error| error.to_string())?;
    let root = document.root_element();
    if !root.has_tag_name("Theme") {
        return Err("root element must be <Theme>".to_string());
    }
    if id.is_empty() || id.eq_ignore_ascii_case(DEFAULT_THEME_ID) {
        return Err("theme file name is empty or reserved".to_string());
    }
    let defaults = Theme::default_theme();
    let dark = match root.attribute("dark") {
        None => true,
        Some("true") => true,
        Some("false") => false,
        Some(_) => return Err("'dark' must be 'true' or 'false'".to_string()),
    };
    let colors = root
        .children()
        .find(|node| node.has_tag_name("Colors"))
        .map(|node| parse_colors(node, defaults.colors))
        .transpose()?
        .unwrap_or(defaults.colors);
    let style = root
        .children()
        .find(|node| node.has_tag_name("Style"))
        .map(parse_style)
        .transpose()?
        .unwrap_or(defaults.style);

    Ok(Theme {
        id: id.to_string(),
        name: nonempty_attribute(root, "name").unwrap_or_else(|| id.to_string()),
        author: root.attribute("author").unwrap_or_default().to_string(),
        version: root.attribute("version").unwrap_or("1").to_string(),
        description: root
            .attribute("description")
            .unwrap_or_default()
            .to_string(),
        dark,
        builtin: false,
        colors,
        style,
    })
}

fn scan_theme_directory(directory: &Path) -> (Vec<Theme>, Vec<String>) {
    let mut themes = vec![Theme::default_theme()];
    let mut warnings = Vec::new();
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            warnings.push(format!(
                "Could not scan themes directory '{}': {error}",
                directory.display()
            ));
            return (themes, warnings);
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry)
                if entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("xml")) =>
            {
                paths.push(entry.path());
            }
            Ok(_) => {}
            Err(error) => warnings.push(format!("Could not inspect a theme file: {error}")),
        }
    }
    paths.sort_by_key(|path| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
    });

    for path in paths {
        let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
            warnings.push(format!(
                "Skipping theme with an invalid file name: '{}'.",
                path.display()
            ));
            continue;
        };
        if id.eq_ignore_ascii_case(DEFAULT_THEME_ID) {
            warnings.push(format!(
                "Skipping '{}': the file name 'default' is reserved.",
                path.display()
            ));
            continue;
        }
        match fs::metadata(&path) {
            Ok(metadata) if metadata.len() > MAX_THEME_FILE_BYTES => {
                warnings.push(format!(
                    "Skipping '{}': theme files must be at most 1 MiB.",
                    path.display()
                ));
                continue;
            }
            Err(error) => {
                warnings.push(format!("Could not inspect '{}': {error}", path.display()));
                continue;
            }
            _ => {}
        }
        match fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|xml| parse_theme(&xml, id))
        {
            Ok(theme) => themes.push(theme),
            Err(error) => warnings.push(format!(
                "Skipping invalid theme '{}': {error}",
                path.display()
            )),
        }
    }
    (themes, warnings)
}

fn parse_colors(node: Node<'_, '_>, mut colors: ThemeColors) -> Result<ThemeColors, String> {
    macro_rules! read_color {
        ($attribute:literal, $field:ident) => {
            if let Some(value) = node.attribute($attribute) {
                colors.$field = ThemeColor::from_hex(value)
                    .map_err(|error| format!("invalid '{}' colour: {error}", $attribute))?;
            }
        };
    }
    read_color!("accent", accent);
    read_color!("background", background);
    read_color!("panel", panel);
    read_color!("widget", widget);
    read_color!("widgetHovered", widget_hovered);
    read_color!("widgetActive", widget_active);
    read_color!("text", text);
    read_color!("textWeak", text_weak);
    read_color!("stroke", stroke);
    read_color!("selection", selection);
    read_color!("hyperlink", hyperlink);
    read_color!("error", error);
    read_color!("warning", warning);
    read_color!("success", success);
    Ok(colors)
}

fn parse_style(node: Node<'_, '_>) -> Result<ThemeStyle, String> {
    let mut style = ThemeStyle::default();
    style.corner_radius = bounded_number(node, "cornerRadius", style.corner_radius)?;
    style.window_rounding = bounded_number(node, "windowRounding", style.window_rounding)?;
    style.item_spacing_x = bounded_number(node, "itemSpacingX", style.item_spacing_x)?;
    style.item_spacing_y = bounded_number(node, "itemSpacingY", style.item_spacing_y)?;
    Ok(style)
}

fn bounded_number(node: Node<'_, '_>, name: &str, default: f32) -> Result<f32, String> {
    let Some(value) = node.attribute(name) else {
        return Ok(default);
    };
    let value = value
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite() && (0.0..=32.0).contains(value))
        .ok_or_else(|| format!("'{name}' must be a number from 0 to 32"))?;
    Ok(value)
}

fn nonempty_attribute(node: Node<'_, '_>, name: &str) -> Option<String> {
    node.attribute(name)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn active_id_from_xml(xml: &str) -> Result<String, String> {
    let document = Document::parse(xml).map_err(|error| error.to_string())?;
    let root = document.root_element();
    if !root.has_tag_name("theme_settings") {
        return Err("root element must be <theme_settings>".to_string());
    }
    Ok(root
        .attribute("active")
        .filter(|id| !id.is_empty())
        .unwrap_or(DEFAULT_THEME_ID)
        .to_string())
}

fn app_data_directory() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| {
        std::env::var_os("USERPROFILE")
            .map(|home| PathBuf::from(home).join("AppData").join("Roaming"))
    });

    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));

    root.map(|path| path.join("MilkToastTaco"))
        .ok_or_else(|| "No user data directory is available for themes.".to_string())
}

fn escape_xml_attribute(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&apos;")
}

fn rgb(r: u8, g: u8, b: u8) -> ThemeColor {
    rgba(r, g, b, 255)
}

fn rgba(r: u8, g: u8, b: u8, a: u8) -> ThemeColor {
    ThemeColor { r, g, b, a }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MILK_GREEN: &str = r##"
        <Theme name="Milk Green" author="FunnyTom777" dark="true">
            <Colors accent="#DBFF90" widgetActive="#DBFF9040" />
            <Style cornerRadius="6" itemSpacingX="8" itemSpacingY="6" />
        </Theme>
    "##;

    #[test]
    fn parses_theme_colors_and_layout_controls() {
        let theme = parse_theme(MILK_GREEN, "milk_green").unwrap();
        assert_eq!(theme.name, "Milk Green");
        assert_eq!(
            theme.colors.accent,
            ThemeColor {
                r: 219,
                g: 255,
                b: 144,
                a: 255,
            }
        );
        assert_eq!(theme.colors.widget_active.a, 64);
        assert_eq!(theme.style.item_spacing_y, 6.0);
    }

    #[test]
    fn malformed_colors_and_out_of_range_style_values_are_rejected() {
        assert!(parse_theme(r##"<Theme><Colors accent="#12GG00" /></Theme>"##, "broken").is_err());
        assert!(parse_theme(r#"<Theme><Style windowRounding="40" /></Theme>"#, "broken").is_err());
    }

    #[test]
    fn rejects_reserved_default_file_id_and_non_theme_root() {
        assert!(parse_theme("<Theme />", "default").is_err());
        assert!(parse_theme("<not_a_theme />", "custom").is_err());
    }

    #[test]
    fn active_theme_settings_parse_and_escape_selection_ids() {
        assert_eq!(
            active_id_from_xml(r#"<theme_settings active="milk_green" />"#).unwrap(),
            "milk_green"
        );
        assert_eq!(escape_xml_attribute("custom&theme"), "custom&amp;theme");
    }

    #[test]
    fn scan_keeps_valid_themes_and_warns_for_corrupt_files() {
        let directory = std::env::temp_dir().join(format!(
            "mtt-themes-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("milk_green.xml"), MILK_GREEN).unwrap();
        fs::write(
            directory.join("broken.xml"),
            "<Theme><Colors accent='bad' /></Theme>",
        )
        .unwrap();

        let (themes, warnings) = scan_theme_directory(&directory);
        assert_eq!(themes.len(), 2);
        assert_eq!(themes[1].id, "milk_green");
        assert_eq!(warnings.len(), 1);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn catalog_reads_and_persists_the_shared_selection() {
        let directory = std::env::temp_dir().join(format!(
            "mtt-theme-selection-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let themes_dir = directory.join("themes");
        fs::create_dir_all(&themes_dir).unwrap();
        fs::write(themes_dir.join("milk_green.xml"), MILK_GREEN).unwrap();
        fs::write(
            directory.join(SETTINGS_FILE_NAME),
            r#"<theme_settings active="milk_green" />"#,
        )
        .unwrap();

        let mut catalog = ThemeCatalog::load_from(&directory).unwrap();
        assert_eq!(catalog.active_theme().name, "Milk Green");
        catalog.select_theme(DEFAULT_THEME_ID).unwrap();
        let saved = fs::read_to_string(directory.join(SETTINGS_FILE_NAME)).unwrap();
        assert!(saved.contains("active=\"default\""));
        fs::remove_dir_all(directory).unwrap();
    }
}
