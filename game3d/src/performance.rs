//! Session frame-rate statistics and a bounded recent-history display.

use std::collections::VecDeque;

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

const HISTORY_SECONDS: f64 = 60.0;
const SAMPLE_SECONDS: f64 = 1.0;
const LOW_FPS_THRESHOLD: f64 = 15.0;

#[derive(Clone, Copy)]
struct FpsSample {
    time: f64,
    average: f64,
    lowest: f64,
}

#[derive(Resource, Default)]
struct PerformanceStats {
    frames: u64,
    duration: f64,
    shortest_frame: Option<f64>,
    longest_frame: Option<f64>,
    bucket_start: f64,
    bucket_frames: u64,
    bucket_duration: f64,
    bucket_longest: f64,
    history: VecDeque<FpsSample>,
}

impl PerformanceStats {
    fn record(&mut self, elapsed: f64, delta: f64) -> bool {
        if !elapsed.is_finite() || !delta.is_finite() || delta <= 0.0 {
            return false;
        }
        self.frames += 1;
        self.duration += delta;
        self.shortest_frame = Some(self.shortest_frame.map_or(delta, |old| old.min(delta)));
        self.longest_frame = Some(self.longest_frame.map_or(delta, |old| old.max(delta)));
        self.bucket_frames += 1;
        self.bucket_duration += delta;
        self.bucket_longest = self.bucket_longest.max(delta);

        let completed_sample = elapsed - self.bucket_start >= SAMPLE_SECONDS;
        if completed_sample {
            self.history.push_back(FpsSample {
                time: elapsed,
                average: self.bucket_frames as f64 / self.bucket_duration,
                lowest: 1.0 / self.bucket_longest,
            });
            self.bucket_start = elapsed;
            self.bucket_frames = 0;
            self.bucket_duration = 0.0;
            self.bucket_longest = 0.0;
        }
        while self
            .history
            .front()
            .is_some_and(|sample| sample.time < elapsed - HISTORY_SECONDS)
        {
            self.history.pop_front();
        }
        completed_sample
    }

    fn average(&self) -> Option<f64> {
        (self.frames > 0).then(|| self.frames as f64 / self.duration)
    }

    fn lowest(&self) -> Option<f64> {
        self.longest_frame.map(|delta| 1.0 / delta)
    }

    fn highest(&self) -> Option<f64> {
        self.shortest_frame.map(|delta| 1.0 / delta)
    }
}

#[derive(Default)]
struct LowFpsMonitor {
    below_threshold: bool,
}

impl LowFpsMonitor {
    fn should_warn(&mut self, average_fps: f64) -> bool {
        if average_fps >= LOW_FPS_THRESHOLD {
            self.below_threshold = false;
            return false;
        }
        if self.below_threshold {
            return false;
        }
        self.below_threshold = true;
        true
    }
}

#[derive(Resource, Default)]
pub(crate) struct PerformancePanel {
    pub(crate) open: bool,
}

pub(crate) struct PerformancePlugin;

impl Plugin for PerformancePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PerformanceStats>()
            .init_resource::<PerformancePanel>()
            .add_systems(Update, record_frame)
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_panel, performance_panel).chain(),
            );
    }
}

fn record_frame(
    time: Res<Time<Real>>,
    mut stats: ResMut<PerformanceStats>,
    mut low_fps: Local<LowFpsMonitor>,
) {
    if stats.record(time.elapsed_secs_f64(), time.delta_secs_f64()) {
        if let Some(sample) = stats.history.back() {
            if low_fps.should_warn(sample.average) {
                crate::logging::warning(
                    "performance",
                    &format!(
                        "Average frame rate fell below {LOW_FPS_THRESHOLD:.0} FPS: {:.1} FPS over the previous second.",
                        sample.average
                    ),
                );
            }
        }
    }
}

fn toggle_panel(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut panel: ResMut<PerformancePanel>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(false);
    if performance_toggle_requested(&keys, typing) {
        panel.open = !panel.open;
    }
}

fn performance_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool) -> bool {
    !typing && keys.just_pressed(KeyCode::F4)
}

fn display_fps(value: Option<f64>) -> String {
    value.map_or_else(|| "--".to_string(), |fps| format!("{fps:.1}"))
}

fn performance_panel(
    mut contexts: EguiContexts,
    mut panel: ResMut<PerformancePanel>,
    stats: Res<PerformanceStats>,
    time: Res<Time<Real>>,
    diagnostics: Res<DiagnosticsStore>,
) {
    if !panel.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let current = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|diagnostic| diagnostic.smoothed());
    egui::Window::new("Performance (F4)")
        .id("mtt_game3d_performance".into())
        .default_pos([24.0, 60.0])
        .default_width(510.0)
        .open(&mut panel.open)
        .show(ctx, |ui| {
            ui.label(format!("Current FPS: {}", display_fps(current)));
            ui.label(format!(
                "Session average: {} FPS",
                display_fps(stats.average())
            ));
            ui.label(format!(
                "Session lowest: {} FPS",
                display_fps(stats.lowest())
            ));
            ui.label(format!(
                "Session highest: {} FPS",
                display_fps(stats.highest())
            ));
            ui.separator();
            ui.label("Last 60 seconds");
            ui.horizontal(|ui| {
                ui.colored_label(egui::Color32::LIGHT_GREEN, "Average FPS");
                ui.colored_label(egui::Color32::LIGHT_RED, "Lowest frame each second");
            });
            fps_graph(ui, &stats.history, time.elapsed_secs_f64());
        });
}

fn fps_graph(ui: &mut egui::Ui, history: &VecDeque<FpsSample>, now: f64) {
    let size = egui::vec2(ui.available_width().max(160.0), 190.0);
    let (rect, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let rect = rect.rect;
    let graph = egui::Rect::from_min_max(
        rect.min + egui::vec2(48.0, 8.0),
        rect.max - egui::vec2(8.0, 24.0),
    );
    let highest = history
        .iter()
        .map(|sample| sample.average)
        .fold(60.0_f64, f64::max);
    let scale = (highest / 30.0).ceil() * 30.0;
    let grid = egui::Color32::from_gray(75);
    for fraction in [0.0_f32, 0.5, 1.0] {
        let y = graph.bottom() - graph.height() * fraction;
        painter.line_segment(
            [egui::pos2(graph.left(), y), egui::pos2(graph.right(), y)],
            egui::Stroke::new(1.0, grid),
        );
        painter.text(
            egui::pos2(graph.left() - 6.0, y),
            egui::Align2::RIGHT_CENTER,
            format!("{:.0}", scale * f64::from(fraction)),
            egui::FontId::proportional(11.0),
            egui::Color32::GRAY,
        );
    }
    for (fraction, label) in [(0.0, "-60s"), (0.5, "-30s"), (1.0, "now")] {
        let x = graph.left() + graph.width() * fraction;
        painter.text(
            egui::pos2(x, graph.bottom() + 6.0),
            egui::Align2::CENTER_TOP,
            label,
            egui::FontId::proportional(11.0),
            egui::Color32::GRAY,
        );
    }
    let position = |sample: &FpsSample, fps: f64| {
        let x = ((sample.time - (now - HISTORY_SECONDS)) / HISTORY_SECONDS).clamp(0.0, 1.0) as f32;
        let y = (fps / scale).clamp(0.0, 1.0) as f32;
        egui::pos2(
            graph.left() + graph.width() * x,
            graph.bottom() - graph.height() * y,
        )
    };
    for (show_lowest, color) in [
        (false, egui::Color32::LIGHT_GREEN),
        (true, egui::Color32::LIGHT_RED),
    ] {
        let mut previous = None;
        for sample in history {
            let fps = if show_lowest {
                sample.lowest
            } else {
                sample.average
            };
            let point = position(sample, fps);
            if let Some(previous) = previous {
                painter.line_segment([previous, point], egui::Stroke::new(1.5, color));
            } else {
                painter.circle_filled(point, 2.0, color);
            }
            previous = Some(point);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn performance_shortcut_is_f4_and_ignored_while_typing() {
        let mut f4 = ButtonInput::<KeyCode>::default();
        f4.press(KeyCode::F4);
        assert!(performance_toggle_requested(&f4, false));
        assert!(!performance_toggle_requested(&f4, true));

        let mut p = ButtonInput::<KeyCode>::default();
        p.press(KeyCode::KeyP);
        assert!(!performance_toggle_requested(&p, false));
    }

    #[test]
    fn session_statistics_use_frame_time_and_ignore_invalid_samples() {
        let mut stats = PerformanceStats::default();
        stats.record(0.0, 0.0);
        stats.record(0.5, f64::NAN);
        assert!(stats.average().is_none());
        stats.record(0.1, 0.1);
        stats.record(0.3, 0.2);
        assert!((stats.average().unwrap() - 2.0 / 0.3).abs() < 1e-10);
        assert_eq!(stats.lowest(), Some(5.0));
        assert_eq!(stats.highest(), Some(10.0));
    }

    #[test]
    fn history_retains_recent_frame_drops_and_expires_old_samples() {
        let mut stats = PerformanceStats::default();
        for second in 1..=62 {
            stats.record(second as f64 - 0.9, 0.9);
            stats.record(second as f64, 0.1);
        }
        assert!(stats.history.len() <= 61);
        assert!(stats.history.front().unwrap().time >= 2.0);
        assert!((stats.history.back().unwrap().lowest - 1.0 / 0.9).abs() < 1e-10);
        assert!((stats.history.back().unwrap().average - 2.0).abs() < 1e-10);
    }

    #[test]
    fn a_single_slow_frame_is_visible_in_the_graph_bucket() {
        let mut stats = PerformanceStats::default();
        for frame in 1..=54 {
            stats.record(frame as f64 / 60.0, 1.0 / 60.0);
        }
        stats.record(1.0, 0.1);
        let sample = stats.history.back().unwrap();
        assert!((sample.average - 55.0).abs() < 1e-8);
        assert_eq!(sample.lowest, 10.0);
    }

    #[test]
    fn low_fps_warning_is_once_per_period_and_rearms_after_recovery() {
        let mut monitor = LowFpsMonitor::default();
        assert!(monitor.should_warn(14.9));
        assert!(!monitor.should_warn(10.0));
        assert!(!monitor.should_warn(15.0));
        assert!(monitor.should_warn(12.0));
    }
}
