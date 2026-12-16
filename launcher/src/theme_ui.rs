//! egui 0.27 adapter for the shared MTT theme format.

use eframe::egui;
use mtt_theme::{Theme, ThemeColor};

/// Applies the shared theme to Launcher widgets and window chrome.
pub fn apply(context: &egui::Context, theme: &Theme) {
    let mut style = egui::Style::default();
    let mut visuals = if theme.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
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
        visuals.window_rounding = egui::Rounding::same(theme.style.window_rounding);
        style.spacing.item_spacing =
            egui::vec2(theme.style.item_spacing_x, theme.style.item_spacing_y);
    }
    style.visuals = visuals;
    context.set_style(style);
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
    widget.rounding = egui::Rounding::same(radius);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_custom_palette_and_spacing() {
        let context = egui::Context::default();
        let mut theme = Theme::default_theme();
        theme.builtin = false;
        theme.colors.accent = ThemeColor {
            r: 12,
            g: 34,
            b: 56,
            a: 255,
        };
        theme.style.item_spacing_x = 11.0;

        apply(&context, &theme);

        let style = context.style();
        assert_eq!(
            style.visuals.selection.stroke.color,
            egui::Color32::from_rgb(12, 34, 56)
        );
        assert_eq!(style.spacing.item_spacing.x, 11.0);
    }
}
