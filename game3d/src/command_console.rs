//! Shared typed commands and the in-game Game3D command console.

use std::collections::{BTreeMap, VecDeque};

use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

use crate::player::UiKeyboardBlocked;

const COMMAND_HISTORY_LIMIT: usize = 50;
const VISIBLE_SUGGESTION_LIMIT: usize = 12;

/// A value passed to a registered Game3D command.
#[derive(Debug, Clone, PartialEq)]
pub enum CommandValue {
    String(String),
    Boolean(bool),
    Number(f64),
}

impl CommandValue {
    /// Return the value as a string when it was quoted or parsed as text.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            Self::Boolean(_) | Self::Number(_) => None,
        }
    }

    /// Return the value as a boolean when it was parsed as `true` or `false`.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Boolean(value) => Some(*value),
            Self::String(_) | Self::Number(_) => None,
        }
    }

    /// Return the value as a number when it was parsed as a finite number.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::String(_) | Self::Boolean(_) => None,
        }
    }
}

/// Function signature for commands registered by Game3D systems.
pub type CommandHandler = fn(&mut World, &[CommandValue]) -> Result<String, String>;

#[derive(Clone)]
struct RegisteredCommand {
    description: String,
    handler: CommandHandler,
}

/// Public information about a registered command, also used by console suggestions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSuggestion {
    pub name: String,
    pub description: String,
}

/// Registry shared by Game3D systems for registering and discovering commands.
#[derive(Resource, Default)]
pub struct CommandRegistry {
    commands: BTreeMap<String, RegisteredCommand>,
}

impl CommandRegistry {
    /// Register a command using a `system.command` name.
    ///
    /// Duplicate names and names with invalid path segments are rejected.
    pub fn register(
        &mut self,
        name: impl Into<String>,
        description: impl Into<String>,
        handler: CommandHandler,
    ) -> Result<(), String> {
        let name = name.into();
        let description = description.into();
        if !valid_command_name(&name) {
            return Err(format!(
                "command name '{name}' must use two lowercase system.command segments"
            ));
        }
        if description.trim().is_empty() {
            return Err(format!("command '{name}' needs a description"));
        }
        if self.commands.contains_key(&name) {
            return Err(format!("command '{name}' is already registered"));
        }
        self.commands.insert(
            name,
            RegisteredCommand {
                description,
                handler,
            },
        );
        Ok(())
    }

    /// Return registered commands whose names begin with the supplied prefix.
    pub fn suggestions(&self, prefix: &str) -> Vec<CommandSuggestion> {
        self.commands
            .iter()
            .filter(|(name, _)| name.starts_with(prefix))
            .take(VISIBLE_SUGGESTION_LIMIT)
            .map(|(name, command)| CommandSuggestion {
                name: name.clone(),
                description: command.description.clone(),
            })
            .collect()
    }

    /// Iterate over the registry's commands in stable name order.
    pub fn commands(&self) -> impl Iterator<Item = CommandSuggestion> + '_ {
        self.commands
            .iter()
            .map(|(name, command)| CommandSuggestion {
                name: name.clone(),
                description: command.description.clone(),
            })
    }
}

#[derive(Debug)]
struct ParsedToken {
    value: String,
    quoted: bool,
}

#[derive(Debug)]
struct CommandHistoryEntry {
    input: String,
    result: Result<String, String>,
}

#[derive(Resource, Default)]
pub(crate) struct CommandConsoleState {
    pub(crate) open: bool,
    input: String,
    pending_command: Option<String>,
    focus_requested: bool,
    history: VecDeque<CommandHistoryEntry>,
}

/// Installs the shared command registry, the F4 console, and built-in help.
pub struct CommandConsolePlugin;

impl Plugin for CommandConsolePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CommandRegistry>()
            .init_resource::<CommandConsoleState>()
            .init_resource::<UiKeyboardBlocked>()
            .add_systems(Update, execute_pending_command)
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_command_console, render_command_console).chain(),
            );

        if let Err(error) = app.world_mut().resource_mut::<CommandRegistry>().register(
            "game3d.list_commands",
            "List all registered Game3D commands.",
            list_commands,
        ) {
            crate::logging::error(
                "commands",
                &format!("Could not register built-in command: {error}"),
            );
        }
    }
}

impl CommandConsoleState {
    pub(crate) fn close(&mut self) {
        self.open = false;
        self.focus_requested = false;
    }
}

fn valid_command_name(name: &str) -> bool {
    let mut segments = name.split('.');
    let valid_segment = |segment: &str| {
        !segment.is_empty()
            && segment.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte)
            })
    };
    match (segments.next(), segments.next(), segments.next()) {
        (Some(system), Some(command), None) => valid_segment(system) && valid_segment(command),
        _ => false,
    }
}

/// Parse and execute one command line against the registry in `world`.
pub fn execute_command(world: &mut World, input: &str) -> Result<String, String> {
    let tokens = tokenize(input)?;
    let Some(command_token) = tokens.first() else {
        return Err("enter a command name".to_string());
    };
    if command_token.quoted || !valid_command_name(&command_token.value) {
        return Err("command names must use the form system.command".to_string());
    }

    let arguments = tokens[1..]
        .iter()
        .map(parse_value)
        .collect::<Result<Vec<_>, _>>()?;
    let handler = {
        let registry = world
            .get_resource::<CommandRegistry>()
            .ok_or_else(|| "the Game3D command registry is not initialized".to_string())?;
        registry
            .commands
            .get(&command_token.value)
            .map(|command| command.handler)
            .ok_or_else(|| {
                let hints = registry
                    .suggestions(&command_token.value)
                    .into_iter()
                    .map(|suggestion| suggestion.name)
                    .collect::<Vec<_>>();
                if hints.is_empty() {
                    format!("unknown command '{}'", command_token.value)
                } else {
                    format!(
                        "unknown command '{}'; suggestions: {}",
                        command_token.value,
                        hints.join(", ")
                    )
                }
            })?
    };

    handler(world, &arguments)
}

fn tokenize(input: &str) -> Result<Vec<ParsedToken>, String> {
    let mut tokens = Vec::new();
    let mut value = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut token_started = false;
    let mut quoted = false;

    for character in input.chars() {
        if escaped {
            value.push(character);
            escaped = false;
            token_started = true;
            continue;
        }

        match quote {
            Some(_) if character == '\\' => escaped = true,
            Some(delimiter) if character == delimiter => quote = None,
            Some(_) => value.push(character),
            None if character.is_whitespace() => {
                if token_started {
                    tokens.push(ParsedToken {
                        value: std::mem::take(&mut value),
                        quoted,
                    });
                    token_started = false;
                    quoted = false;
                }
            }
            None if character == '\'' || character == '"' => {
                quote = Some(character);
                quoted = true;
                token_started = true;
            }
            None => {
                value.push(character);
                token_started = true;
            }
        }
    }

    if escaped {
        return Err("command ends with an incomplete escape sequence".to_string());
    }
    if quote.is_some() {
        return Err("command contains an unmatched quote".to_string());
    }
    if token_started {
        tokens.push(ParsedToken { value, quoted });
    }
    Ok(tokens)
}

fn parse_value(token: &ParsedToken) -> Result<CommandValue, String> {
    if token.quoted {
        return Ok(CommandValue::String(token.value.clone()));
    }
    if token.value.eq_ignore_ascii_case("true") {
        return Ok(CommandValue::Boolean(true));
    }
    if token.value.eq_ignore_ascii_case("false") {
        return Ok(CommandValue::Boolean(false));
    }
    match token.value.parse::<f64>() {
        Ok(number) if number.is_finite() => Ok(CommandValue::Number(number)),
        Ok(_) => Err(format!("number '{}' must be finite", token.value)),
        Err(_) => Ok(CommandValue::String(token.value.clone())),
    }
}

fn list_commands(world: &mut World, arguments: &[CommandValue]) -> Result<String, String> {
    if !arguments.is_empty() {
        return Err("usage: game3d.list_commands".to_string());
    }
    let registry = world
        .get_resource::<CommandRegistry>()
        .ok_or_else(|| "the Game3D command registry is not initialized".to_string())?;
    Ok(registry
        .commands()
        .map(|command| format!("{} — {}", command.name, command.description))
        .collect::<Vec<_>>()
        .join("\n"))
}

fn execute_pending_command(world: &mut World) {
    let input = world
        .resource_mut::<CommandConsoleState>()
        .pending_command
        .take();
    let Some(input) = input else {
        return;
    };

    let result = execute_command(world, &input);
    let mut console = world.resource_mut::<CommandConsoleState>();
    while console.history.len() >= COMMAND_HISTORY_LIMIT {
        console.history.pop_front();
    }
    console
        .history
        .push_back(CommandHistoryEntry { input, result });
}

fn toggle_command_console(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut console: ResMut<CommandConsoleState>,
    mut keyboard_blocked: ResMut<UiKeyboardBlocked>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|context| context.egui_wants_keyboard_input())
        .unwrap_or(true);
    if command_console_toggle_requested(&keys, typing) {
        console.open = !console.open;
        console.focus_requested = console.open;
    }
    keyboard_blocked.0 = console.open || typing;
}

fn command_console_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool) -> bool {
    !typing && keys.just_pressed(KeyCode::F4)
}

fn render_command_console(
    mut contexts: EguiContexts,
    registry: Res<CommandRegistry>,
    mut console: ResMut<CommandConsoleState>,
    mut keyboard_blocked: ResMut<UiKeyboardBlocked>,
) {
    if !console.open {
        return;
    }
    let Ok(context) = contexts.ctx_mut() else {
        return;
    };

    let mut input = std::mem::take(&mut console.input);
    let mut window_open = console.open;
    let mut submit = false;
    let mut selected_suggestion = None;
    let focus_requested = std::mem::take(&mut console.focus_requested);
    let command_prefix = input.trim();
    let suggestions =
        if command_prefix.is_empty() || !command_prefix.chars().any(char::is_whitespace) {
            registry.suggestions(command_prefix)
        } else {
            Vec::new()
        };

    egui::Window::new("Command Console (F4)")
        .id("mtt_game3d_command_console".into())
        .default_pos([24.0, 60.0])
        .default_width(560.0)
        .open(&mut window_open)
        .show(context, |ui| {
            ui.label("Enter a system.command and optional string, boolean, or number values.");
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut input)
                        .hint_text("system.command 'text value' true 1.5")
                        .desired_width(f32::INFINITY),
                );
                if focus_requested {
                    response.request_focus();
                }
                let enter_pressed =
                    response.has_focus() && ui.input(|state| state.key_pressed(egui::Key::Enter));
                let run_clicked = ui.button("Run").clicked();
                submit = enter_pressed || run_clicked;
            });

            if !suggestions.is_empty() {
                ui.label("Suggestions");
                for suggestion in &suggestions {
                    if ui
                        .selectable_label(false, &suggestion.name)
                        .on_hover_text(&suggestion.description)
                        .clicked()
                    {
                        selected_suggestion = Some(suggestion.name.clone());
                    }
                }
            }

            ui.separator();
            ui.label("Recent commands");
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for entry in console.history.iter().rev() {
                        ui.monospace(format!("> {}", entry.input));
                        match &entry.result {
                            Ok(output) if !output.is_empty() => {
                                ui.label(output);
                            }
                            Ok(_) => {
                                ui.weak("Command completed.");
                            }
                            Err(error) => {
                                ui.colored_label(egui::Color32::LIGHT_RED, error);
                            }
                        }
                        ui.add_space(4.0);
                    }
                });
        });

    console.open = window_open;
    if let Some(command) = selected_suggestion {
        input = command;
        console.focus_requested = true;
    }
    if submit {
        let command = input.trim();
        if !command.is_empty() {
            console.pending_command = Some(command.to_string());
        }
        input.clear();
    }
    console.input = input;
    if !console.open {
        keyboard_blocked.0 = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Resource, Default)]
    struct CapturedArguments(Vec<CommandValue>);

    fn capture_arguments(world: &mut World, arguments: &[CommandValue]) -> Result<String, String> {
        world.resource_mut::<CapturedArguments>().0 = arguments.to_vec();
        Ok("captured".to_string())
    }

    fn test_world() -> World {
        let mut world = World::new();
        let mut registry = CommandRegistry::default();
        registry
            .register(
                "test.capture",
                "Capture typed arguments.",
                capture_arguments,
            )
            .unwrap();
        world.insert_resource(registry);
        world.insert_resource(CapturedArguments::default());
        world
    }

    #[test]
    fn registry_requires_unique_two_segment_names() {
        let mut registry = CommandRegistry::default();
        assert!(
            registry
                .register("vehicle", "Invalid name.", capture_arguments)
                .is_err()
        );
        assert!(
            registry
                .register("Vehicle.spawn", "Invalid casing.", capture_arguments)
                .is_err()
        );
        assert!(
            registry
                .register("vehicle..spawn", "Empty segment.", capture_arguments)
                .is_err()
        );

        registry
            .register("vehicle.spawn", "Spawn a vehicle.", capture_arguments)
            .unwrap();
        assert!(
            registry
                .register("vehicle.spawn", "Duplicate.", capture_arguments)
                .is_err()
        );
    }

    #[test]
    fn execute_command_parses_quoted_strings_booleans_and_numbers() {
        let mut world = test_world();
        assert_eq!(
            execute_command(&mut world, "test.capture 'hello world' true FALSE 12 -3.5").unwrap(),
            "captured"
        );
        assert_eq!(
            world.resource::<CapturedArguments>().0,
            vec![
                CommandValue::String("hello world".to_string()),
                CommandValue::Boolean(true),
                CommandValue::Boolean(false),
                CommandValue::Number(12.0),
                CommandValue::Number(-3.5),
            ]
        );
    }

    #[test]
    fn execute_command_reports_unknown_names_unmatched_quotes_and_non_finite_numbers() {
        let mut world = test_world();
        assert!(execute_command(&mut world, "test.unknown").is_err());
        assert!(execute_command(&mut world, "test.capture 'unfinished").is_err());
        assert!(execute_command(&mut world, "test.capture 1e999").is_err());
    }

    #[test]
    fn suggestions_are_prefix_matched_in_stable_order() {
        let mut registry = CommandRegistry::default();
        registry
            .register("vehicle.spawn", "Spawn a vehicle.", capture_arguments)
            .unwrap();
        registry
            .register("vehicle.remove", "Remove a vehicle.", capture_arguments)
            .unwrap();

        assert_eq!(
            registry
                .suggestions("vehicle.s")
                .into_iter()
                .map(|suggestion| suggestion.name)
                .collect::<Vec<_>>(),
            vec!["vehicle.spawn"]
        );
    }

    #[test]
    fn f4_opens_the_console_only_when_egui_does_not_own_keyboard_input() {
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::F4);
        assert!(command_console_toggle_requested(&keys, false));
        assert!(!command_console_toggle_requested(&keys, true));

        keys.reset_all();
        keys.press(KeyCode::F5);
        assert!(!command_console_toggle_requested(&keys, false));
    }
}
