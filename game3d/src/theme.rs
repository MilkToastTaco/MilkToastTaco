//! egui 0.36 adapter and startup loader for the shared MTT theme format.

use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts};
use mtt_theme::{Theme, ThemeCatalog, ThemeColor};

/// The theme loaded once at startup and applied to all Game3D egui widgets.
#[derive(Resource, Clone)]
pub struct ActiveTheme(pub Theme);

/// Loads the shared theme selection, falling back visibly to egui's dark style.
pub fn load_active_theme() -> Theme {
    match ThemeCatalog::load() {
        Ok(catalog) => {
            for warning in &catalog.warnings {
                crate::logging::warning("themes", warning);
            }
            let theme = catalog.active_theme().clone();
            crate::logging::note("themes", &format!("Using '{}'", theme.name));
            theme
        }
        Err(error) => {
            crate::logging::warning("themes", &error);
            Theme::default_theme()
        }
    }
}

/// Applies theme colors inside the primary egui pass, before game panels draw.
pub fn apply_active_theme(mut contexts: EguiContexts, theme: Res<ActiveTheme>) {
    let Ok(context) = contexts.ctx_mut() else {
        return;
    };
    apply(context, &theme.0);
}

fn apply(context: &egui::Context, theme: &Theme) {
    let mode = if theme.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    let mut style = mode.default_style();
    let visuals = &mut style.visuals;
    if !theme.builtin {
        let colors = theme.colors;
        let color = to_egui;
        visuals.dark_mode = theme.dark;
        visuals.window_fill = color(colors.panel);
        visuals.panel_fill = color(colors.background);
        visuals.extreme_bg_color = color(colors.background);
        visuals.faint_bg_color = color(colors.panel);
        visuals.code_bg_color = color(colors.widget);
        visuals.override_text_color = Some(color(colors.text));
        visuals.weak_text_color = Some(color(colors.text_weak));
        visuals.hyperlink_color = color(colors.hyperlink);
        visuals.warn_fg_color = color(colors.warning);
        visuals.error_fg_color = color(colors.error);
        visuals.selection.bg_fill = color(colors.selection);
        visuals.selection.stroke.color = color(colors.accent);
        visuals.window_stroke.color = color(colors.stroke);

        set_widget(
            &mut visuals.widgets.noninteractive,
            color(colors.panel),
            color(colors.stroke),
            color(colors.text_weak),
            theme.style.corner_radius,
        );
        set_widget(
            &mut visuals.widgets.inactive,
            color(colors.widget),
            color(colors.stroke),
            color(colors.text),
            theme.style.corner_radius,
        );
        set_widget(
            &mut visuals.widgets.hovered,
            color(colors.widget_hovered),
            color(colors.accent),
            color(colors.text),
            theme.style.corner_radius,
        );
        set_widget(
            &mut visuals.widgets.active,
            color(colors.widget_active),
            color(colors.accent),
            color(colors.accent),
            theme.style.corner_radius,
        );
        visuals.widgets.open = visuals.widgets.hovered;
        visuals.window_corner_radius =
            egui::CornerRadius::same(theme.style.window_rounding.round().clamp(0.0, 255.0) as u8);
        style.spacing.item_spacing =
            egui::vec2(theme.style.item_spacing_x, theme.style.item_spacing_y);
    }
    context.set_style_of(mode, style);
    context.set_theme(mode);
}

fn to_egui(color: ThemeColor) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(color.r, color.g, color.b, color.a)
}

fn set_widget(
    widget: &mut egui::style::WidgetVisuals,
    background: egui::Color32,
    border: egui::Color32,
    text: egui::Color32,
    radius: f32,
) {
    widget.bg_fill = background;
    widget.weak_bg_fill = background;
    widget.bg_stroke = egui::Stroke::new(1.0_f32, border);
    widget.fg_stroke = egui::Stroke::new(1.0_f32, text);
    widget.corner_radius = egui::CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_theme_to_game3d_egui_style() {
        let context = egui::Context::default();
        let mut theme = Theme::default_theme();
        theme.builtin = false;
        theme.colors.accent = ThemeColor {
            r: 12,
            g: 34,
            b: 56,
            a: 255,
        };
        theme.style.item_spacing_y = 9.0;

        apply(&context, &theme);

        let style = context.style_of(egui::Theme::Dark);
        assert_eq!(
            style.visuals.selection.stroke.color,
            egui::Color32::from_rgb(12, 34, 56)
        );
        assert_eq!(style.spacing.item_spacing.y, 9.0);
    }
}
