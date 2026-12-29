//! Reusable, timed in-game notifications for Game3D systems.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

use crate::configuration::GameConfiguration;

const DEFAULT_DURATION: Duration = Duration::from_secs(5);
const MAX_VISIBLE_NOTIFICATIONS: usize = 5;
const MAX_FADE_DURATION: Duration = Duration::from_millis(800);
const MIN_NOTIFICATION_DURATION: Duration = Duration::from_millis(100);

/// Visual category used to distinguish notification messages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NotificationLevel {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl NotificationLevel {
    fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Success => "OK",
            Self::Warning => "WARNING",
            Self::Error => "ERROR",
        }
    }

    fn color(self) -> egui::Color32 {
        match self {
            Self::Info => egui::Color32::from_rgb(105, 190, 255),
            Self::Success => egui::Color32::from_rgb(115, 220, 145),
            Self::Warning => egui::Color32::from_rgb(255, 195, 85),
            Self::Error => egui::Color32::from_rgb(255, 115, 110),
        }
    }
}

#[derive(Debug)]
struct ActiveNotification {
    message: String,
    level: NotificationLevel,
    created_at: Instant,
    duration: Duration,
}

/// Resource for posting short notices from any Game3D system.
///
/// Use [`notify`](Self::notify) for a standard notice, or
/// [`notify_with_level`](Self::notify_with_level) to select its colour and
/// label. Notices are displayed newest first; the oldest is removed if the
/// five-slot stack is full.
#[derive(Debug, Resource)]
pub struct NotificationCenter {
    notifications: VecDeque<ActiveNotification>,
    default_duration: Duration,
}

impl Default for NotificationCenter {
    fn default() -> Self {
        Self {
            notifications: VecDeque::new(),
            default_duration: DEFAULT_DURATION,
        }
    }
}

impl NotificationCenter {
    /// Add an informational notification using the configured display time.
    pub fn notify(&mut self, message: impl Into<String>) {
        self.notify_with_level(NotificationLevel::Info, message);
    }

    /// Add a notification with an explicit visual level.
    pub fn notify_with_level(&mut self, level: NotificationLevel, message: impl Into<String>) {
        self.notify_for(level, message, self.default_duration);
    }

    /// Add a notification with its own lifetime instead of the F3 default.
    pub fn notify_for(
        &mut self,
        level: NotificationLevel,
        message: impl Into<String>,
        duration: Duration,
    ) {
        let message = message.into();
        if message.trim().is_empty() {
            return;
        }
        while self.notifications.len() >= MAX_VISIBLE_NOTIFICATIONS {
            self.notifications.pop_front();
        }
        self.notifications.push_back(ActiveNotification {
            message,
            level,
            created_at: Instant::now(),
            duration: duration.max(MIN_NOTIFICATION_DURATION),
        });
    }

    #[cfg(test)]
    pub(crate) fn contains_message(&self, message: &str) -> bool {
        self.notifications
            .iter()
            .any(|notification| notification.message == message)
    }

    #[cfg(test)]
    pub(crate) fn message_count(&self, message: &str) -> usize {
        self.notifications
            .iter()
            .filter(|notification| notification.message == message)
            .count()
    }

    fn set_default_duration(&mut self, duration: Duration) {
        self.default_duration = duration;
    }

    fn remove_expired(&mut self, now: Instant) {
        self.notifications.retain(|notification| {
            now.saturating_duration_since(notification.created_at) < notification.duration
        });
    }
}

/// Installs the notification display and synchronizes its default lifetime
/// with the player's saved F3 configuration.
pub struct NotificationPlugin;

impl Plugin for NotificationPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<NotificationCenter>()
            .add_systems(PreStartup, sync_notification_duration)
            .add_systems(Update, sync_notification_duration)
            .add_systems(EguiPrimaryContextPass, render_notifications);
    }
}

fn sync_notification_duration(
    configuration: Res<GameConfiguration>,
    mut notifications: ResMut<NotificationCenter>,
) {
    notifications.set_default_duration(Duration::from_secs(u64::from(
        configuration.notification_duration_seconds.clamp(1, 15),
    )));
}

// Expire old entries and draw the remaining notification stack in the egui UI pass.
fn render_notifications(mut contexts: EguiContexts, mut notifications: ResMut<NotificationCenter>) {
    let now = Instant::now();
    notifications.remove_expired(now);
    if notifications.notifications.is_empty() {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };

    egui::Area::new("mtt_game3d_notifications".into())
        .anchor(egui::Align2::RIGHT_TOP, [-12.0, 96.0])
        .interactable(false)
        .show(ctx, |ui| {
            ui.set_max_width(360.0);
            ui.vertical(|ui| {
                for notification in notifications.notifications.iter().rev() {
                    let age = now.saturating_duration_since(notification.created_at);
                    let opacity = notification_opacity(age, notification.duration);
                    let accent = faded_color(notification.level.color(), opacity);
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgba_unmultiplied(
                            20,
                            24,
                            32,
                            (220.0 * opacity).round() as u8,
                        ))
                        .stroke(egui::Stroke::new(1.0, accent))
                        .corner_radius(6)
                        .inner_margin(egui::Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    egui::RichText::new(notification.level.label())
                                        .strong()
                                        .color(accent),
                                );
                                ui.label(
                                    egui::RichText::new(&notification.message)
                                        .color(faded_color(egui::Color32::WHITE, opacity)),
                                );
                            });
                        });
                    ui.add_space(6.0);
                }
            });
        });
}

fn notification_opacity(age: Duration, duration: Duration) -> f32 {
    if age >= duration {
        return 0.0;
    }
    let fade_duration = Duration::from_secs_f32((duration.as_secs_f32() / 3.0).clamp(
        MIN_NOTIFICATION_DURATION.as_secs_f32(),
        MAX_FADE_DURATION.as_secs_f32(),
    ));
    let fade_start = duration.saturating_sub(fade_duration);
    if age <= fade_start {
        1.0
    } else {
        (1.0 - age.saturating_sub(fade_start).as_secs_f32() / fade_duration.as_secs_f32())
            .clamp(0.0, 1.0)
    }
}

fn faded_color(color: egui::Color32, opacity: f32) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (f32::from(color.a()) * opacity.clamp(0.0, 1.0)).round() as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_use_levels_custom_lifetimes_and_ignore_blank_messages() {
        let mut center = NotificationCenter::default();
        center.notify("hello");
        center.notify_for(NotificationLevel::Success, "saved", Duration::ZERO);
        center.notify("  ");

        assert_eq!(center.notifications.len(), 2);
        assert_eq!(center.notifications[0].level, NotificationLevel::Info);
        assert_eq!(center.notifications[0].duration, Duration::from_secs(5));
        assert_eq!(center.notifications[1].duration, MIN_NOTIFICATION_DURATION);
    }

    #[test]
    fn notification_stack_discards_oldest_and_fades_only_near_expiry() {
        let mut center = NotificationCenter::default();
        for index in 0..=MAX_VISIBLE_NOTIFICATIONS {
            center.notify(format!("message {index}"));
        }
        assert_eq!(center.notifications.len(), MAX_VISIBLE_NOTIFICATIONS);
        assert_eq!(center.notifications.front().unwrap().message, "message 1");

        let duration = Duration::from_secs(5);
        assert_eq!(notification_opacity(Duration::from_secs(3), duration), 1.0);
        assert!(notification_opacity(Duration::from_millis(4800), duration) < 0.5);
        assert_eq!(notification_opacity(duration, duration), 0.0);
    }
}
