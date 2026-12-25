//! Terrain-following wire placement, removal and named-save persistence.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;
use bevy::render::mesh::{Indices, PrimitiveTopology};
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use serde_json::Value;

use crate::electrical::{
    CarBattery, ElectricalEquipmentKind, ElectricalTerminalAttachment, SolarPanel,
    TerminalPolarity, terminal_world_position,
};
use crate::inventory::{ItemRadialActionSelected, PlayerInventory};
use crate::maps::TerrainHeights;
use crate::notifications::{NotificationCenter, NotificationLevel};
use crate::player::{FollowCamera, Player};
use crate::tool_placement::{PlacedToolProp, find_placement_point, terrain_height};
use crate::vehicle::Driving;
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;
use uuid::Uuid;

pub(crate) const WIRE_CABLE_ITEM_ID: i32 = 9011;
pub(crate) const WIRE_REMOVER_ITEM_ID: i32 = 9012;
pub(crate) const PLACE_WIRE_ACTION: &str = "place_wire";
pub(crate) const EQUIP_WIRE_REMOVER_ACTION: &str = "equip_wire_remover";
pub(crate) const UNEQUIP_WIRE_REMOVER_ACTION: &str = "unequip_wire_remover";

const NODE_SNAP_DISTANCE_METERS: f32 = 0.6;
const WIRE_PICK_DISTANCE_METERS: f32 = 0.35;
const TERRAIN_CLEARANCE_METERS: f32 = 0.08;
const MAX_TERRAIN_SAMPLES: usize = 512;
const CABLE_RADIUS_METERS: f32 = 0.025;
const CABLE_GROUND_GAP_METERS: f32 = 0.01;
const CABLE_SAMPLE_SPACING_METERS: f32 = 0.2;
const CABLE_RADIAL_SEGMENTS: usize = 8;
const BATTERY_TERMINAL_AIM_DISTANCE_METERS: f32 = 24.0;
const BATTERY_TERMINAL_AIM_RADIUS_METERS: f32 = 0.18;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WireColor {
    Red,
    Black,
    #[default]
    Green,
}

impl WireColor {
    fn as_str(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Black => "black",
            Self::Green => "green",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "red" => Some(Self::Red),
            "black" => Some(Self::Black),
            "green" => Some(Self::Green),
            _ => None,
        }
    }

    fn render(self) -> Color {
        match self {
            Self::Red => Color::srgb(0.95, 0.12, 0.10),
            Self::Black => Color::srgb(0.20, 0.22, 0.24),
            Self::Green => Color::srgb(0.12, 0.85, 0.25),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Black => "Black",
            Self::Green => "Green",
        }
    }
}

#[derive(Clone, Debug)]
enum PendingWirePoint {
    Existing(u64),
    New(Vec3),
    ElectricalTerminal {
        position: Vec3,
        attachment: ElectricalTerminalAttachment,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct WirePoint {
    position: Vec3,
    attachment: Option<ElectricalTerminalAttachment>,
}

#[derive(Clone, Copy, Debug)]
struct WireSegment {
    start: u64,
    end: u64,
    color: WireColor,
}

/// Keeps the mesh assets associated with the route section they render.
#[derive(Component)]
struct WireMeshVisual {
    segment_id: u64,
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
}

/// Stores the world points and independently removable connections between them.
#[derive(Resource, Clone, Debug)]
pub(crate) struct WireNetwork {
    points: BTreeMap<u64, WirePoint>,
    segments: BTreeMap<u64, WireSegment>,
    next_point_id: u64,
    next_segment_id: u64,
}

impl Default for WireNetwork {
    fn default() -> Self {
        Self {
            points: BTreeMap::new(),
            segments: BTreeMap::new(),
            next_point_id: 1,
            next_segment_id: 1,
        }
    }
}

impl WireNetwork {
    fn point(&self, id: u64) -> Option<Vec3> {
        self.points.get(&id).map(|point| point.position)
    }

    fn point_attachment(&self, id: u64) -> Option<ElectricalTerminalAttachment> {
        self.points.get(&id).and_then(|point| point.attachment)
    }

    pub(crate) fn has_attached_cable(&self, equipment_id: Uuid) -> bool {
        self.segments.values().any(|segment| {
            [segment.start, segment.end].into_iter().any(|point_id| {
                self.point_attachment(point_id)
                    .is_some_and(|attachment| attachment.equipment_id == equipment_id)
            })
        })
    }

    pub(crate) fn has_matching_terminal_circuit(
        &self,
        solar_panel_id: Uuid,
        battery_id: Uuid,
    ) -> bool {
        let panel_positive = self.terminal_points(
            solar_panel_id,
            ElectricalEquipmentKind::SolarPanel,
            TerminalPolarity::Positive,
        );
        let panel_negative = self.terminal_points(
            solar_panel_id,
            ElectricalEquipmentKind::SolarPanel,
            TerminalPolarity::Negative,
        );
        let battery_positive = self.terminal_points(
            battery_id,
            ElectricalEquipmentKind::Battery,
            TerminalPolarity::Positive,
        );
        let battery_negative = self.terminal_points(
            battery_id,
            ElectricalEquipmentKind::Battery,
            TerminalPolarity::Negative,
        );
        if panel_positive.is_empty()
            || panel_negative.is_empty()
            || battery_positive.is_empty()
            || battery_negative.is_empty()
        {
            return false;
        }

        panel_positive.iter().any(|panel_positive| {
            let positive_component = self.connected_component(*panel_positive);
            let positive_matches = battery_positive
                .iter()
                .any(|battery_positive| positive_component.contains(battery_positive));
            let negative_short = panel_negative
                .iter()
                .chain(&battery_negative)
                .any(|point| positive_component.contains(point));
            positive_matches
                && !negative_short
                && panel_negative.iter().any(|panel_negative| {
                    let negative_component = self.connected_component(*panel_negative);
                    battery_negative
                        .iter()
                        .any(|battery_negative| negative_component.contains(battery_negative))
                        && !battery_positive
                            .iter()
                            .any(|battery_positive| negative_component.contains(battery_positive))
                })
        })
    }

    fn terminal_points(
        &self,
        equipment_id: Uuid,
        equipment: ElectricalEquipmentKind,
        terminal: TerminalPolarity,
    ) -> Vec<u64> {
        self.points
            .iter()
            .filter_map(|(id, point)| {
                point
                    .attachment
                    .filter(|attachment| {
                        attachment.equipment_id == equipment_id
                            && attachment.equipment == equipment
                            && attachment.terminal == terminal
                    })
                    .map(|_| *id)
            })
            .collect()
    }

    fn connected_component(&self, start: u64) -> BTreeSet<u64> {
        let mut connected = BTreeSet::from([start]);
        let mut pending = vec![start];
        while let Some(point_id) = pending.pop() {
            for segment in self.segments.values() {
                let neighbor = if segment.start == point_id {
                    Some(segment.end)
                } else if segment.end == point_id {
                    Some(segment.start)
                } else {
                    None
                };
                if let Some(neighbor) = neighbor {
                    if connected.insert(neighbor) {
                        pending.push(neighbor);
                    }
                }
            }
        }
        connected
    }

    fn nearest_point(&self, position: Vec3, max_distance: f32) -> Option<u64> {
        self.points
            .iter()
            .filter_map(|(id, point)| {
                let distance_squared = horizontal_distance_squared(point.position, position);
                (distance_squared <= max_distance.powi(2)).then_some((*id, distance_squared))
            })
            .min_by(|left, right| left.1.total_cmp(&right.1))
            .map(|(id, _)| id)
    }

    fn nearest_segment(&self, position: Vec3, max_distance: f32) -> Option<u64> {
        self.segments
            .iter()
            .filter_map(|(id, segment)| {
                let start = self.point(segment.start)?;
                let end = self.point(segment.end)?;
                let distance_squared = point_segment_distance_squared_xz(position, start, end);
                (distance_squared <= max_distance.powi(2)).then_some((*id, distance_squared))
            })
            .min_by(|left, right| left.1.total_cmp(&right.1))
            .map(|(id, _)| id)
    }

    /// Stage the new nodes and sections so a malformed path never leaves half a wire behind.
    fn add_path(&mut self, path: &[PendingWirePoint], colors: &[WireColor]) -> Result<(), String> {
        if path.len() < 2 || colors.len() != path.len() - 1 {
            return Err("a wire needs at least two points and one color per section".to_string());
        }

        let mut staged = self.clone();
        let mut point_ids = Vec::with_capacity(path.len());
        for point in path {
            let id = match point {
                PendingWirePoint::Existing(id) if staged.points.contains_key(id) => *id,
                PendingWirePoint::Existing(_) => {
                    return Err("a selected wire point is no longer available".to_string());
                }
                PendingWirePoint::New(position) if position.is_finite() => {
                    let id = staged.next_point_id;
                    staged.next_point_id = id
                        .checked_add(1)
                        .ok_or_else(|| "wire point IDs are exhausted".to_string())?;
                    staged.points.insert(
                        id,
                        WirePoint {
                            position: *position,
                            attachment: None,
                        },
                    );
                    id
                }
                PendingWirePoint::ElectricalTerminal {
                    position,
                    attachment,
                } if position.is_finite() => {
                    let id = staged.next_point_id;
                    staged.next_point_id = id
                        .checked_add(1)
                        .ok_or_else(|| "wire point IDs are exhausted".to_string())?;
                    staged.points.insert(
                        id,
                        WirePoint {
                            position: *position,
                            attachment: Some(*attachment),
                        },
                    );
                    id
                }
                PendingWirePoint::New(_) | PendingWirePoint::ElectricalTerminal { .. } => {
                    return Err("wire points must have finite positions".to_string());
                }
            };
            if point_ids.last() == Some(&id) {
                return Err("a wire section cannot connect a point to itself".to_string());
            }
            point_ids.push(id);
        }

        for (index, pair) in point_ids.windows(2).enumerate() {
            let id = staged.next_segment_id;
            staged.next_segment_id = id
                .checked_add(1)
                .ok_or_else(|| "wire section IDs are exhausted".to_string())?;
            staged.segments.insert(
                id,
                WireSegment {
                    start: pair[0],
                    end: pair[1],
                    color: colors[index],
                },
            );
        }
        *self = staged;
        Ok(())
    }

    fn remove_segment(&mut self, id: u64) -> bool {
        let Some(segment) = self.segments.remove(&id) else {
            return false;
        };
        for point_id in [segment.start, segment.end] {
            let is_battery_terminal = self.point_attachment(point_id).is_some();
            let still_connected = self
                .segments
                .values()
                .any(|segment| segment.start == point_id || segment.end == point_id);
            if is_battery_terminal && !still_connected {
                self.points.remove(&point_id);
            }
        }
        true
    }

    fn to_value(&self) -> Value {
        let points = self
            .points
            .iter()
            .map(|(id, position)| {
                serde_json::json!({
                    "id": id,
                    "position": [position.position.x, position.position.y, position.position.z],
                    "attachment": position.attachment.map(ElectricalTerminalAttachment::to_value),
                })
            })
            .collect::<Vec<_>>();
        let segments = self
            .segments
            .iter()
            .map(|(id, segment)| {
                serde_json::json!({
                    "id": id,
                    "start": segment.start,
                    "end": segment.end,
                    "color": segment.color.as_str(),
                })
            })
            .collect::<Vec<_>>();
        serde_json::json!({ "version": 1, "points": points, "segments": segments })
    }

    /// Restore valid nodes and connections while skipping damaged individual entries.
    fn from_value(state: &Value) -> Result<Self, String> {
        if !state.is_object() {
            return Err("wire save section must be an object".to_string());
        }

        let mut network = Self::default();
        if let Some(points) = state.get("points").and_then(Value::as_array) {
            for point in points {
                let parsed = point
                    .get("id")
                    .and_then(Value::as_u64)
                    .filter(|id| *id > 0 && *id < u64::MAX)
                    .zip(point.get("position").and_then(parse_vec3));
                let Some((id, position)) = parsed else {
                    crate::logging::warning("wires", "Skipped an invalid saved wire point");
                    continue;
                };
                let attachment = match point.get("attachment") {
                    Some(value) if value.is_null() => None,
                    Some(value) => match ElectricalTerminalAttachment::from_value(value) {
                        Ok(attachment) => Some(attachment),
                        Err(error) => {
                            crate::logging::warning(
                                "wires",
                                &format!("Skipped saved wire point {id}: {error}"),
                            );
                            continue;
                        }
                    },
                    None => None,
                };
                if network.points.contains_key(&id) {
                    crate::logging::warning(
                        "wires",
                        &format!("Skipped duplicate saved wire point {id}"),
                    );
                    continue;
                }
                network.points.insert(
                    id,
                    WirePoint {
                        position,
                        attachment,
                    },
                );
            }
        }

        if let Some(segments) = state.get("segments").and_then(Value::as_array) {
            for segment in segments {
                let parsed = segment
                    .get("id")
                    .and_then(Value::as_u64)
                    .filter(|id| *id > 0 && *id < u64::MAX)
                    .zip(segment.get("start").and_then(Value::as_u64))
                    .zip(segment.get("end").and_then(Value::as_u64))
                    .zip(
                        segment
                            .get("color")
                            .and_then(Value::as_str)
                            .and_then(WireColor::parse),
                    )
                    .map(|(((id, start), end), color)| (id, start, end, color));
                let Some((id, start, end, color)) = parsed else {
                    crate::logging::warning("wires", "Skipped an invalid saved wire section");
                    continue;
                };
                if start == end
                    || !network.points.contains_key(&start)
                    || !network.points.contains_key(&end)
                {
                    crate::logging::warning(
                        "wires",
                        &format!("Skipped saved wire section {id} with missing endpoints"),
                    );
                    continue;
                }
                if network.segments.contains_key(&id) {
                    crate::logging::warning(
                        "wires",
                        &format!("Skipped duplicate saved wire section {id}"),
                    );
                    continue;
                }
                network
                    .segments
                    .insert(id, WireSegment { start, end, color });
            }
        }

        network.next_point_id = network
            .points
            .keys()
            .next_back()
            .and_then(|id| id.checked_add(1))
            .unwrap_or(1);
        network.next_segment_id = network
            .segments
            .keys()
            .next_back()
            .and_then(|id| id.checked_add(1))
            .unwrap_or(1);
        Ok(network)
    }
}

fn parse_vec3(value: &Value) -> Option<Vec3> {
    let coordinates = value.as_array()?;
    if coordinates.len() != 3 {
        return None;
    }
    let position = Vec3::new(
        coordinates[0].as_f64()? as f32,
        coordinates[1].as_f64()? as f32,
        coordinates[2].as_f64()? as f32,
    );
    position.is_finite().then_some(position)
}

fn horizontal_distance_squared(left: Vec3, right: Vec3) -> f32 {
    Vec2::new(left.x - right.x, left.z - right.z).length_squared()
}

fn point_segment_distance_squared_xz(point: Vec3, start: Vec3, end: Vec3) -> f32 {
    let point = Vec2::new(point.x, point.z);
    let start = Vec2::new(start.x, start.z);
    let end = Vec2::new(end.x, end.z);
    let section = end - start;
    let fraction = if section.length_squared() <= f32::EPSILON {
        0.0
    } else {
        ((point - start).dot(section) / section.length_squared()).clamp(0.0, 1.0)
    };
    point.distance_squared(start + section * fraction)
}

fn aimed_equipment_terminal(
    camera: &Transform,
    batteries: &Query<(Entity, &CarBattery, &GlobalTransform), With<PlacedToolProp>>,
    panels: &Query<(Entity, &SolarPanel, &GlobalTransform), With<PlacedToolProp>>,
    root_children: &Query<&Children>,
    nodes: &Query<(Option<&Name>, Option<&Children>, Option<&GlobalTransform>)>,
) -> Option<(Vec3, ElectricalTerminalAttachment)> {
    let origin = camera.translation;
    let direction = camera.forward().as_vec3();
    let mut targets = Vec::new();
    for (entity, battery, _) in batteries {
        for terminal in [TerminalPolarity::Positive, TerminalPolarity::Negative] {
            push_aimed_terminal(
                &mut targets,
                entity,
                ElectricalTerminalAttachment {
                    equipment_id: battery.id(),
                    equipment: ElectricalEquipmentKind::Battery,
                    terminal,
                },
                origin,
                direction,
                root_children,
                nodes,
            );
        }
    }
    for (entity, panel, _) in panels {
        for terminal in [TerminalPolarity::Positive, TerminalPolarity::Negative] {
            push_aimed_terminal(
                &mut targets,
                entity,
                ElectricalTerminalAttachment {
                    equipment_id: panel.id(),
                    equipment: ElectricalEquipmentKind::SolarPanel,
                    terminal,
                },
                origin,
                direction,
                root_children,
                nodes,
            );
        }
    }
    targets
        .into_iter()
        .min_by(|left, right| left.2.total_cmp(&right.2))
        .map(|(position, attachment, _)| (position, attachment))
}

fn push_aimed_terminal(
    targets: &mut Vec<(Vec3, ElectricalTerminalAttachment, f32)>,
    entity: Entity,
    attachment: ElectricalTerminalAttachment,
    origin: Vec3,
    direction: Vec3,
    root_children: &Query<&Children>,
    nodes: &Query<(Option<&Name>, Option<&Children>, Option<&GlobalTransform>)>,
) {
    let Some(position) = terminal_world_position(entity, attachment, root_children, nodes) else {
        return;
    };
    let offset = position - origin;
    let distance = offset.dot(direction);
    let miss = (offset - direction * distance).length_squared();
    if distance > 0.0
        && distance <= BATTERY_TERMINAL_AIM_DISTANCE_METERS
        && miss <= BATTERY_TERMINAL_AIM_RADIUS_METERS.powi(2)
    {
        targets.push((position, attachment, distance));
    }
}

/// Active placement preview and the player's equipped wire-removal tool.
#[derive(Resource, Default)]
pub(crate) struct WireModeState {
    pub(crate) active: bool,
    pub(crate) finish_requested: bool,
    player: Option<Entity>,
    active_slot: Option<usize>,
    points: Vec<PendingWirePoint>,
    section_colors: Vec<WireColor>,
    current_color: WireColor,
    preview_position: Option<Vec3>,
    snapped_node: Option<u64>,
    target_segment: Option<u64>,
    remover_player: Option<Entity>,
    remover_slot: Option<usize>,
}

impl WireModeState {
    pub(crate) fn remover_equipped_for(&self, player: Entity) -> bool {
        self.remover_player == Some(player) && self.remover_slot.is_some()
    }

    fn clear_placement(&mut self) {
        self.active = false;
        self.finish_requested = false;
        self.player = None;
        self.active_slot = None;
        self.points.clear();
        self.section_colors.clear();
        self.current_color = WireColor::Green;
        self.preview_position = None;
        self.snapped_node = None;
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WirePlugin;

impl Plugin for WirePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WireModeState>()
            .init_resource::<WireNetwork>()
            .add_systems(
                Update,
                (
                    handle_wire_actions,
                    update_wire_mode,
                    sync_wire_meshes,
                    draw_wire_previews,
                )
                    .chain(),
            )
            .add_systems(EguiPrimaryContextPass, wire_mode_controls);
    }
}

/// Start placement or equip the remover only while the matching item is active.
fn handle_wire_actions(
    mut actions: MessageReader<ItemRadialActionSelected>,
    mut state: ResMut<WireModeState>,
    players: Query<&PlayerInventory, With<Player>>,
    mut notifications: Option<ResMut<NotificationCenter>>,
) {
    for action in actions.read() {
        let active_stack = players
            .get(action.player)
            .ok()
            .and_then(|inventory| inventory.active_slots().get(action.active_slot))
            .and_then(Option::as_ref);
        let matches =
            active_stack.is_some_and(|stack| stack.item_id == action.item_id && stack.quantity > 0);
        if !matches {
            crate::logging::warning(
                "wires",
                "Ignored a radial action because its item is no longer in the selected slot",
            );
            continue;
        }

        match (action.item_id, action.action_id.as_str()) {
            (WIRE_CABLE_ITEM_ID, PLACE_WIRE_ACTION) if !state.active => {
                state.clear_placement();
                state.active = true;
                state.player = Some(action.player);
                state.active_slot = Some(action.active_slot);
                if let Some(notifications) = notifications.as_deref_mut() {
                    notifications.notify_with_level(
                        NotificationLevel::Info,
                        "Wire mode: left-click to add points, or right-click an electrical terminal to attach a cable end.",
                    );
                }
            }
            (WIRE_REMOVER_ITEM_ID, EQUIP_WIRE_REMOVER_ACTION) => {
                state.remover_player = Some(action.player);
                state.remover_slot = Some(action.active_slot);
                if let Some(notifications) = notifications.as_deref_mut() {
                    notifications.notify_with_level(
                        NotificationLevel::Success,
                        "Wire Remover equipped. Aim at a wire section and right-click to remove it.",
                    );
                }
            }
            (WIRE_REMOVER_ITEM_ID, UNEQUIP_WIRE_REMOVER_ACTION)
                if state.remover_equipped_for(action.player) =>
            {
                state.remover_player = None;
                state.remover_slot = None;
            }
            _ => {}
        }
    }
}

/// Track the terrain aim point, accept wire points, and handle equipped-tool removal.
#[allow(clippy::too_many_arguments)]
fn update_wire_mode(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    driving: Res<Driving>,
    mut state: ResMut<WireModeState>,
    mut network: ResMut<WireNetwork>,
    mut players: Query<(&Transform, &mut PlayerInventory), With<Player>>,
    cameras: Query<&Transform, With<FollowCamera>>,
    batteries: Query<(Entity, &CarBattery, &GlobalTransform), With<PlacedToolProp>>,
    panels: Query<(Entity, &SolarPanel, &GlobalTransform), With<PlacedToolProp>>,
    battery_root_children: Query<&Children>,
    battery_nodes: Query<(Option<&Name>, Option<&Children>, Option<&GlobalTransform>)>,
    cursors: Query<&CursorOptions, With<PrimaryWindow>>,
    heights: Option<Res<TerrainHeights>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    settings: Option<Res<WorldTerrainSettings>>,
    mut notifications: Option<ResMut<NotificationCenter>>,
) {
    let camera = cameras.single().ok();
    let terrain_target = camera.and_then(|camera| {
        heights.as_deref().and_then(|heights| {
            find_placement_point(camera, heights, chunks.as_deref(), settings.as_deref())
        })
    });
    let terminal_target = camera.and_then(|camera| {
        aimed_equipment_terminal(
            camera,
            &batteries,
            &panels,
            &battery_root_children,
            &battery_nodes,
        )
    });
    let target = terminal_target
        .map(|(position, _)| position)
        .or(terrain_target);

    if state.active {
        state.target_segment = None;
        let (Some(player), Some(active_slot)) = (state.player, state.active_slot) else {
            crate::logging::warning("wires", "Wire mode lost its player or active slot");
            state.clear_placement();
            return;
        };
        let Ok((_, mut inventory)) = players.get_mut(player) else {
            crate::logging::warning("wires", "Wire mode ended because its player is unavailable");
            state.clear_placement();
            return;
        };

        if let Some((position, attachment)) = terminal_target {
            state.preview_position = Some(position);
            state.snapped_node = None;
            if mouse.just_pressed(MouseButton::Right)
                && cursors
                    .single()
                    .is_ok_and(|cursor| cursor.grab_mode == CursorGrabMode::Locked)
            {
                if state.points.is_empty() {
                    state.points.push(PendingWirePoint::ElectricalTerminal {
                        position,
                        attachment,
                    });
                    if let Some(notifications) = notifications.as_deref_mut() {
                        notifications.notify_with_level(
                            NotificationLevel::Info,
                            "Wire start attached to an electrical terminal. Aim at a second terminal or point to continue.",
                        );
                    }
                } else {
                    let available_cables = inventory
                        .active_slots()
                        .get(active_slot)
                        .and_then(Option::as_ref)
                        .filter(|stack| stack.item_id == WIRE_CABLE_ITEM_ID)
                        .map(|stack| stack.quantity)
                        .unwrap_or_default();
                    if state.section_colors.len() >= available_cables as usize {
                        if let Some(notifications) = notifications.as_deref_mut() {
                            notifications.notify_with_level(
                                NotificationLevel::Warning,
                                "No Wire Cable remains in the active slot.",
                            );
                        }
                    } else if state.points.iter().any(|point| {
                        matches!(
                            point,
                            PendingWirePoint::ElectricalTerminal {
                                attachment: existing,
                                ..
                            } if *existing == attachment
                        )
                    }) {
                        if let Some(notifications) = notifications.as_deref_mut() {
                            notifications.notify_with_level(
                                NotificationLevel::Warning,
                                "This terminal is already connected in the active wire path.",
                            );
                        }
                    } else {
                        let current_color = state.current_color;
                        state.section_colors.push(current_color);
                        state.points.push(PendingWirePoint::ElectricalTerminal {
                            position,
                            attachment,
                        });
                        finish_wire_mode(
                            &mut state,
                            &mut network,
                            Some(&mut inventory),
                            notifications.as_deref_mut(),
                        );
                        return;
                    }
                }
            }
        } else if let Some(target) = terrain_target {
            let snapped = network.nearest_point(target, NODE_SNAP_DISTANCE_METERS);
            state.preview_position = Some(
                snapped
                    .and_then(|id| {
                        network
                            .point(id)
                            .map(|point| Vec3::new(point.x, target.y, point.z))
                    })
                    .unwrap_or(target),
            );
            state.snapped_node = snapped;
        } else {
            state.preview_position = None;
            state.snapped_node = None;
        }

        if keys.just_pressed(KeyCode::Digit1) || keys.just_pressed(KeyCode::Numpad1) {
            state.current_color = WireColor::Red;
        } else if keys.just_pressed(KeyCode::Digit2) || keys.just_pressed(KeyCode::Numpad2) {
            state.current_color = WireColor::Black;
        } else if keys.just_pressed(KeyCode::Digit3) || keys.just_pressed(KeyCode::Numpad3) {
            state.current_color = WireColor::Green;
        }

        if state.finish_requested
            || keys.just_pressed(KeyCode::Enter)
            || keys.just_pressed(KeyCode::NumpadEnter)
        {
            finish_wire_mode(
                &mut state,
                &mut network,
                Some(&mut inventory),
                notifications.as_deref_mut(),
            );
            return;
        }

        if mouse.just_pressed(MouseButton::Left) {
            if terminal_target.is_some() {
                return;
            }
            let Some(position) = state.preview_position else {
                return;
            };
            let available_cables = inventory
                .active_slots()
                .get(active_slot)
                .and_then(Option::as_ref)
                .filter(|stack| stack.item_id == WIRE_CABLE_ITEM_ID)
                .map(|stack| stack.quantity)
                .unwrap_or_default();
            let snapped_node = state.snapped_node;
            if state.points.is_empty() {
                state.points.push(
                    snapped_node
                        .map(PendingWirePoint::Existing)
                        .unwrap_or(PendingWirePoint::New(position)),
                );
            } else {
                if state.section_colors.len() >= available_cables as usize {
                    if let Some(notifications) = notifications.as_deref_mut() {
                        notifications.notify_with_level(
                            NotificationLevel::Warning,
                            "No Wire Cable remains in the active slot.",
                        );
                    }
                    return;
                }
                if snapped_node.is_some()
                    && state.points.last().is_some_and(|last| {
                        matches!(last, PendingWirePoint::Existing(id) if Some(*id) == snapped_node)
                    })
                {
                    return;
                }
                let current_color = state.current_color;
                state.section_colors.push(current_color);
                state.points.push(
                    snapped_node
                        .map(PendingWirePoint::Existing)
                        .unwrap_or(PendingWirePoint::New(position)),
                );
            }
        }
        return;
    }

    state.preview_position = target;
    state.snapped_node = None;
    state.target_segment = None;
    let (Some(player), Some(slot)) = (state.remover_player, state.remover_slot) else {
        return;
    };
    if driving.vehicle.is_some() {
        return;
    }
    let Ok((_, inventory)) = players.get_mut(player) else {
        state.remover_player = None;
        state.remover_slot = None;
        return;
    };
    let remover_is_active = inventory
        .active_slots()
        .get(slot)
        .and_then(Option::as_ref)
        .is_some_and(|stack| stack.item_id == WIRE_REMOVER_ITEM_ID && stack.quantity > 0);
    if !remover_is_active {
        state.remover_player = None;
        state.remover_slot = None;
        return;
    }
    let Some(target) = target else {
        return;
    };
    state.target_segment = network.nearest_segment(target, WIRE_PICK_DISTANCE_METERS);
    let cursor_is_locked = cursors
        .single()
        .is_ok_and(|cursor| cursor.grab_mode == CursorGrabMode::Locked);
    if mouse.just_pressed(MouseButton::Right) && cursor_is_locked {
        if let Some(segment) = state.target_segment.take() {
            if network.remove_segment(segment) {
                if let Some(notifications) = notifications.as_deref_mut() {
                    notifications
                        .notify_with_level(NotificationLevel::Success, "Wire section removed.");
                }
            }
        }
    }
}

/// Commit a complete route and its cable cost together, or leave both unchanged.
fn finish_wire_mode(
    state: &mut WireModeState,
    network: &mut WireNetwork,
    inventory: Option<&mut PlayerInventory>,
    notifications: Option<&mut NotificationCenter>,
) {
    let edge_count = state.section_colors.len();
    let result = if edge_count == 0 {
        Ok("No wire sections placed.".to_string())
    } else if state.points.len() != edge_count + 1 {
        Err("The wire path is incomplete.".to_string())
    } else if let Some(inventory) = inventory {
        let Some(slot) = state.active_slot else {
            state.clear_placement();
            return;
        };
        let mut staged_inventory = inventory.clone();
        let stack_matches = staged_inventory
            .active_slots()
            .get(slot)
            .and_then(Option::as_ref)
            .is_some_and(|stack| {
                stack.item_id == WIRE_CABLE_ITEM_ID && stack.quantity >= edge_count as u32
            });
        if !stack_matches {
            Err("The active slot no longer has enough Wire Cable.".to_string())
        } else {
            let mut staged_network = network.clone();
            match staged_network.add_path(&state.points, &state.section_colors) {
                Ok(()) => {
                    let consumed = (0..edge_count).all(|_| staged_inventory.drop_from_active(slot));
                    if !consumed {
                        Err("Could not consume Wire Cable from the active slot.".to_string())
                    } else {
                        *inventory = staged_inventory;
                        *network = staged_network;
                        Ok(format!(
                            "Placed {} wire section{}.",
                            edge_count,
                            if edge_count == 1 { "" } else { "s" }
                        ))
                    }
                }
                Err(error) => Err(error),
            }
        }
    } else {
        Err("The player inventory is unavailable; the wire was not placed.".to_string())
    };

    if let Some(notifications) = notifications {
        match result {
            Ok(message) => notifications.notify_with_level(NotificationLevel::Success, &message),
            Err(message) => notifications.notify_with_level(NotificationLevel::Warning, &message),
        }
    } else if let Err(message) = result {
        crate::logging::warning("wires", &message);
    }
    state.clear_placement();
}

/// Update persisted tube meshes only when the route or sampled terrain changes.
#[allow(clippy::too_many_arguments)]
fn sync_wire_meshes(
    mut commands: Commands,
    network: Res<WireNetwork>,
    heights: Option<Res<TerrainHeights>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    settings: Option<Res<WorldTerrainSettings>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    visuals: Query<(Entity, &WireMeshVisual)>,
) {
    let terrain_changed = heights.as_ref().is_some_and(Res::is_changed)
        || chunks.as_ref().is_some_and(Res::is_changed)
        || settings.as_ref().is_some_and(Res::is_changed);
    if !network.is_changed() && !terrain_changed {
        return;
    }

    let mut existing = BTreeMap::new();
    for (entity, visual) in &visuals {
        existing.insert(visual.segment_id, (entity, visual));
    }

    for (id, segment) in &network.segments {
        let (Some(start), Some(end)) = (network.point(segment.start), network.point(segment.end))
        else {
            continue;
        };
        let start_attached = network.point_attachment(segment.start).is_some();
        let end_attached = network.point_attachment(segment.end).is_some();
        let mesh = cable_mesh(
            start,
            end,
            start_attached,
            end_attached,
            heights.as_deref(),
            chunks.as_deref(),
            settings.as_deref(),
        );
        if let Some((_, visual)) = existing.remove(id) {
            if let Some(mut asset) = meshes.get_mut(&visual.mesh) {
                *asset = mesh;
            } else {
                crate::logging::warning(
                    "wires",
                    &format!("Cable mesh for section {id} is no longer available"),
                );
            }
            if let Some(mut material) = materials.get_mut(&visual.material) {
                material.base_color = segment.color.render();
            } else {
                crate::logging::warning(
                    "wires",
                    &format!("Cable material for section {id} is no longer available"),
                );
            }
        } else {
            let material = materials.add(StandardMaterial {
                base_color: segment.color.render(),
                perceptual_roughness: 0.62,
                metallic: 0.08,
                ..default()
            });
            let mesh = meshes.add(mesh);
            commands.spawn((
                Name::new(format!("Wire cable {id}")),
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material.clone()),
                WireMeshVisual {
                    segment_id: *id,
                    mesh,
                    material,
                },
            ));
        }
    }

    for (_, (entity, visual)) in existing {
        commands.entity(entity).despawn();
        meshes.remove(visual.mesh.id());
        materials.remove(visual.material.id());
    }
}

/// Build a round, terrain-conforming cable mesh with a small ground clearance.
fn cable_mesh(
    start: Vec3,
    end: Vec3,
    start_attached: bool,
    end_attached: bool,
    heights: Option<&TerrainHeights>,
    chunks: Option<&WorldChunkNeighborhood>,
    settings: Option<&WorldTerrainSettings>,
) -> Mesh {
    let horizontal_length = Vec2::new(end.x - start.x, end.z - start.z).length();
    let sample_count = (horizontal_length / CABLE_SAMPLE_SPACING_METERS)
        .ceil()
        .max(1.0) as usize;
    let sample_count = sample_count.min(MAX_TERRAIN_SAMPLES);
    let mut centers = Vec::with_capacity(sample_count + 1);
    for sample in 0..=sample_count {
        let fraction = sample as f32 / sample_count as f32;
        let route_point = start.lerp(end, fraction);
        let ground = heights
            .and_then(|heights| {
                crate::tool_placement::terrain_height(
                    heights,
                    chunks,
                    settings,
                    route_point.x,
                    route_point.z,
                )
            })
            .filter(|height| height.is_finite())
            .unwrap_or(route_point.y);
        let center = Vec3::new(
            route_point.x,
            ground + CABLE_RADIUS_METERS + CABLE_GROUND_GAP_METERS,
            route_point.z,
        );
        centers.push(if sample == 0 && start_attached {
            start
        } else if sample == sample_count && end_attached {
            end
        } else {
            center
        });
    }

    let mut positions = Vec::with_capacity(centers.len() * CABLE_RADIAL_SEGMENTS);
    let mut normals = Vec::with_capacity(positions.capacity());
    let mut uvs = Vec::with_capacity(positions.capacity());
    for (index, center) in centers.iter().enumerate() {
        let previous = centers[index.saturating_sub(1)];
        let next = centers[(index + 1).min(centers.len() - 1)];
        let tangent = (next - previous).normalize_or_zero();
        let tangent = if tangent.length_squared() > f32::EPSILON {
            tangent
        } else {
            Vec3::X
        };
        let reference = if tangent.dot(Vec3::Y).abs() > 0.95 {
            Vec3::X
        } else {
            Vec3::Y
        };
        let axis_a = tangent.cross(reference).normalize_or_zero();
        let axis_b = tangent.cross(axis_a).normalize_or_zero();

        for radial in 0..CABLE_RADIAL_SEGMENTS {
            let angle = std::f32::consts::TAU * radial as f32 / CABLE_RADIAL_SEGMENTS as f32;
            let normal = axis_a * angle.cos() + axis_b * angle.sin();
            positions.push((*center + normal * CABLE_RADIUS_METERS).to_array());
            normals.push(normal.to_array());
            uvs.push([
                radial as f32 / CABLE_RADIAL_SEGMENTS as f32,
                index as f32 / sample_count as f32,
            ]);
        }
    }

    let mut indices = Vec::with_capacity(sample_count * CABLE_RADIAL_SEGMENTS * 6);
    for ring in 0..sample_count {
        let current = (ring * CABLE_RADIAL_SEGMENTS) as u32;
        let next = current + CABLE_RADIAL_SEGMENTS as u32;
        for radial in 0..CABLE_RADIAL_SEGMENTS {
            let around = (radial + 1) % CABLE_RADIAL_SEGMENTS;
            let a = current + radial as u32;
            let b = current + around as u32;
            let c = next + around as u32;
            let d = next + radial as u32;
            indices.extend_from_slice(&[a, b, d, b, c, d]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// Draw the active route and hover feedback; completed cables use tube meshes.
fn draw_wire_previews(
    mut gizmos: Gizmos,
    network: Res<WireNetwork>,
    state: Res<WireModeState>,
    heights: Option<Res<TerrainHeights>>,
    chunks: Option<Res<WorldChunkNeighborhood>>,
    settings: Option<Res<WorldTerrainSettings>>,
) {
    if let Some(segment) = state
        .target_segment
        .and_then(|id| network.segments.get(&id))
    {
        if let (Some(start), Some(end)) = (network.point(segment.start), network.point(segment.end))
        {
            draw_ground_following_line(
                &mut gizmos,
                start,
                end,
                Color::srgb(1.0, 0.95, 0.1),
                heights.as_deref(),
                chunks.as_deref(),
                settings.as_deref(),
            );
        }
    }

    if !state.active {
        return;
    }
    let pending_positions = state
        .points
        .iter()
        .filter_map(|point| match point {
            PendingWirePoint::Existing(id) => network.point(*id),
            PendingWirePoint::New(position) => Some(*position),
            PendingWirePoint::ElectricalTerminal { position, .. } => Some(*position),
        })
        .collect::<Vec<_>>();
    for (index, pair) in pending_positions.windows(2).enumerate() {
        draw_ground_following_line(
            &mut gizmos,
            pair[0],
            pair[1],
            state
                .section_colors
                .get(index)
                .copied()
                .unwrap_or(state.current_color)
                .render(),
            heights.as_deref(),
            chunks.as_deref(),
            settings.as_deref(),
        );
    }
    for point in &pending_positions {
        draw_wire_point(
            &mut gizmos,
            ground_position(
                *point,
                heights.as_deref(),
                chunks.as_deref(),
                settings.as_deref(),
            ),
            Color::srgb(1.0, 0.9, 0.2),
        );
    }
    if let (Some(start), Some(end)) = (pending_positions.last().copied(), state.preview_position) {
        draw_ground_following_line(
            &mut gizmos,
            start,
            end,
            state.current_color.render(),
            heights.as_deref(),
            chunks.as_deref(),
            settings.as_deref(),
        );
    }
    if let Some(position) = state.preview_position {
        draw_wire_point(
            &mut gizmos,
            position + Vec3::Y * TERRAIN_CLEARANCE_METERS,
            Color::srgb(0.1, 1.0, 0.2),
        );
    }
}

fn ground_position(
    position: Vec3,
    heights: Option<&TerrainHeights>,
    chunks: Option<&WorldChunkNeighborhood>,
    settings: Option<&WorldTerrainSettings>,
) -> Vec3 {
    let y = heights
        .and_then(|heights| terrain_height(heights, chunks, settings, position.x, position.z))
        .unwrap_or(position.y);
    Vec3::new(position.x, y + TERRAIN_CLEARANCE_METERS, position.z)
}

fn draw_ground_following_line(
    gizmos: &mut Gizmos,
    start: Vec3,
    end: Vec3,
    color: Color,
    heights: Option<&TerrainHeights>,
    chunks: Option<&WorldChunkNeighborhood>,
    settings: Option<&WorldTerrainSettings>,
) {
    let horizontal_length = Vec2::new(end.x - start.x, end.z - start.z).length();
    let sample_count = (horizontal_length.ceil() as usize).clamp(1, MAX_TERRAIN_SAMPLES);
    let mut previous = ground_position(start, heights, chunks, settings);
    for sample in 1..=sample_count {
        let fraction = sample as f32 / sample_count as f32;
        let point = start.lerp(end, fraction);
        let next = ground_position(point, heights, chunks, settings);
        gizmos.line(previous, next, color);
        previous = next;
    }
}

fn draw_wire_point(gizmos: &mut Gizmos, position: Vec3, color: Color) {
    let half_width = 0.12;
    gizmos.line(
        position - Vec3::X * half_width,
        position + Vec3::X * half_width,
        color,
    );
    gizmos.line(
        position - Vec3::Z * half_width,
        position + Vec3::Z * half_width,
        color,
    );
}

fn wire_mode_controls(
    mut contexts: EguiContexts,
    state: Res<WireModeState>,
    network: Res<WireNetwork>,
    players: Query<&PlayerInventory, With<Player>>,
) {
    if !state.active && state.remover_player.is_none() {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    egui::Area::new("mtt_game3d_wire_controls".into())
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -26.0])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                if state.active {
                    let cable_count = state
                        .player
                        .and_then(|player| players.get(player).ok())
                        .and_then(|inventory| {
                            state.active_slot.and_then(|slot| {
                                inventory.active_slots().get(slot).and_then(Option::as_ref)
                            })
                        })
                        .filter(|stack| stack.item_id == WIRE_CABLE_ITEM_ID)
                        .map(|stack| stack.quantity)
                        .unwrap_or_default();
                    ui.label(format!(
                        "WIRE MODE  |  {}  |  {} cable(s) left  |  Left-click: point  |  Right-click: electrical terminal  |  1/2/3: colour  |  Enter: finish",
                        state.current_color.label(),
                        cable_count.saturating_sub(state.section_colors.len() as u32),
                    ));
                    ui.label(format!("Points: {}  |  Existing points: {}", state.points.len(), network.points.len()));
                } else {
                    ui.label("WIRE REMOVER  |  Aim at a section and right-click to remove it.");
                }
            });
        });
}

/// Snapshot the wire graph for the active Game3D named save.
pub(crate) fn save_state(world: &World) -> Result<Value, String> {
    world
        .get_resource::<WireNetwork>()
        .map(WireNetwork::to_value)
        .ok_or_else(|| "wire network is not initialized".to_string())
}

/// Replace the current wire graph with the valid entries from a save section.
pub(crate) fn load_state(world: &mut World, state: &Value) -> Result<(), String> {
    let network = WireNetwork::from_value(state)?;
    let mut current = world
        .get_resource_mut::<WireNetwork>()
        .ok_or_else(|| "wire network is not initialized".to_string())?;
    *current = network;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::parse_item_catalog;
    use crate::maps::{HeightGrid, HeightsKind};

    fn cable_catalog() -> crate::inventory::ItemCatalog {
        parse_item_catalog(
            r#"<items>
                <item><item_name>Wire Cable</item_name><item_id>9011</item_id>
                    <weight>0.2</weight><category>tool</category></item>
            </items>"#,
        )
    }

    fn sample_path() -> (Vec<PendingWirePoint>, Vec<WireColor>) {
        (
            vec![
                PendingWirePoint::New(Vec3::new(1.0, 0.0, 2.0)),
                PendingWirePoint::New(Vec3::new(4.0, 0.0, 2.0)),
                PendingWirePoint::New(Vec3::new(4.0, 0.0, 6.0)),
            ],
            vec![WireColor::Red, WireColor::Green],
        )
    }

    #[test]
    fn wire_paths_create_independent_sections_and_remove_only_the_target() {
        let mut network = WireNetwork::default();
        let (path, colors) = sample_path();
        network.add_path(&path, &colors).unwrap();
        assert_eq!(network.points.len(), 3);
        assert_eq!(network.segments.len(), 2);
        let removed = network
            .nearest_segment(Vec3::new(2.0, 0.0, 2.1), 0.2)
            .unwrap();
        assert!(network.remove_segment(removed));
        assert_eq!(network.segments.len(), 1);
        assert_eq!(network.points.len(), 3);
    }

    #[test]
    fn cable_mesh_is_a_round_tube_that_tracks_sloped_terrain() {
        let heights = TerrainHeights {
            kind: HeightsKind::Grid(HeightGrid {
                origin: Vec2::ZERO,
                cell: 1.0,
                nx: 2,
                ny: 2,
                heights: vec![0.0, 1.0, 0.0, 1.0],
            }),
        };
        let mesh = cable_mesh(
            Vec3::new(0.0, 20.0, 0.0),
            Vec3::new(1.0, -20.0, 0.0),
            false,
            false,
            Some(&heights),
            None,
            None,
        );
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        assert_eq!(positions.len(), 6 * CABLE_RADIAL_SEGMENTS);

        for (ring, vertices) in positions.chunks_exact(CABLE_RADIAL_SEGMENTS).enumerate() {
            let center_x = ring as f32 / 5.0;
            let center_y =
                vertices.iter().map(|vertex| vertex[1]).sum::<f32>() / CABLE_RADIAL_SEGMENTS as f32;
            assert!(
                (center_y - center_x - CABLE_RADIUS_METERS - CABLE_GROUND_GAP_METERS).abs() < 0.001
            );
            for vertex in vertices {
                let radial_distance =
                    Vec3::from_array(*vertex).distance(Vec3::new(center_x, center_y, 0.0));
                assert!((radial_distance - CABLE_RADIUS_METERS).abs() < 0.001);
            }
        }
        assert!(matches!(mesh.indices(), Some(Indices::U32(_))));
    }

    #[test]
    fn attached_cable_endpoint_stays_at_the_terminal_height() {
        let endpoint = Vec3::new(0.0, 0.75, 0.0);
        let mesh = cable_mesh(
            endpoint,
            Vec3::new(1.0, 0.0, 0.0),
            true,
            false,
            None,
            None,
            None,
        );
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        let average_height = positions[..CABLE_RADIAL_SEGMENTS]
            .iter()
            .map(|vertex| vertex[1])
            .sum::<f32>()
            / CABLE_RADIAL_SEGMENTS as f32;
        assert!((average_height - endpoint.y).abs() < 0.001);
    }

    #[test]
    fn wire_path_addition_is_atomic_for_invalid_points() {
        let mut network = WireNetwork::default();
        let invalid = vec![
            PendingWirePoint::New(Vec3::ZERO),
            PendingWirePoint::Existing(999),
        ];
        assert!(network.add_path(&invalid, &[WireColor::Black]).is_err());
        assert!(network.points.is_empty());
        assert!(network.segments.is_empty());
    }

    #[test]
    fn wire_saves_round_trip_and_skip_bad_sections() {
        let (path, colors) = sample_path();
        let mut network = WireNetwork::default();
        network.add_path(&path, &colors).unwrap();
        let mut state = network.to_value();
        state["segments"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "id": 99,
                "start": 404,
                "end": 405,
                "color": "blue",
            }));

        let restored = WireNetwork::from_value(&state).unwrap();
        assert_eq!(restored.points, network.points);
        assert_eq!(restored.segments.len(), 2);
        assert_eq!(restored.next_point_id, network.next_point_id);

        let mut world = World::new();
        world.insert_resource(restored);
        let saved = save_state(&world).unwrap();
        world.insert_resource(WireNetwork::default());
        load_state(&mut world, &saved).unwrap();
        assert_eq!(
            world.resource::<WireNetwork>().segments.len(),
            network.segments.len()
        );
    }

    #[test]
    fn terminal_attachments_round_trip_and_prevent_orphaned_batteries() {
        let battery_id = Uuid::new_v4();
        let attachment = ElectricalTerminalAttachment {
            equipment_id: battery_id,
            equipment: ElectricalEquipmentKind::Battery,
            terminal: TerminalPolarity::Positive,
        };
        let mut network = WireNetwork::default();
        network
            .add_path(
                &[
                    PendingWirePoint::ElectricalTerminal {
                        position: Vec3::new(1.0, 0.4, 2.0),
                        attachment,
                    },
                    PendingWirePoint::New(Vec3::new(4.0, 0.0, 2.0)),
                ],
                &[WireColor::Red],
            )
            .unwrap();
        assert!(network.has_attached_cable(battery_id));

        let restored = WireNetwork::from_value(&network.to_value()).unwrap();
        assert_eq!(restored.points, network.points);
        assert_eq!(restored.segments.len(), network.segments.len());
        assert_eq!(restored.point_attachment(1), Some(attachment));
        assert!(restored.has_attached_cable(battery_id));

        let mut disconnected = restored;
        assert!(disconnected.remove_segment(1));
        assert!(!disconnected.has_attached_cable(battery_id));
    }

    #[test]
    fn charging_requires_matching_positive_and_negative_cable_paths() {
        let panel_id = Uuid::new_v4();
        let battery_id = Uuid::new_v4();
        let terminal = |equipment_id, equipment, terminal| PendingWirePoint::ElectricalTerminal {
            position: Vec3::ZERO,
            attachment: ElectricalTerminalAttachment {
                equipment_id,
                equipment,
                terminal,
            },
        };
        let mut network = WireNetwork::default();
        network
            .add_path(
                &[
                    terminal(
                        panel_id,
                        ElectricalEquipmentKind::SolarPanel,
                        TerminalPolarity::Positive,
                    ),
                    PendingWirePoint::New(Vec3::new(1.0, 0.0, 0.0)),
                    terminal(
                        battery_id,
                        ElectricalEquipmentKind::Battery,
                        TerminalPolarity::Positive,
                    ),
                ],
                &[WireColor::Red, WireColor::Red],
            )
            .unwrap();
        network
            .add_path(
                &[
                    terminal(
                        panel_id,
                        ElectricalEquipmentKind::SolarPanel,
                        TerminalPolarity::Negative,
                    ),
                    PendingWirePoint::New(Vec3::new(1.0, 0.0, 1.0)),
                    terminal(
                        battery_id,
                        ElectricalEquipmentKind::Battery,
                        TerminalPolarity::Negative,
                    ),
                ],
                &[WireColor::Black, WireColor::Black],
            )
            .unwrap();
        assert!(network.has_matching_terminal_circuit(panel_id, battery_id));

        let mut crossed_wires = WireNetwork::default();
        crossed_wires
            .add_path(
                &[
                    terminal(
                        panel_id,
                        ElectricalEquipmentKind::SolarPanel,
                        TerminalPolarity::Positive,
                    ),
                    terminal(
                        battery_id,
                        ElectricalEquipmentKind::Battery,
                        TerminalPolarity::Negative,
                    ),
                ],
                &[WireColor::Red],
            )
            .unwrap();
        crossed_wires
            .add_path(
                &[
                    terminal(
                        panel_id,
                        ElectricalEquipmentKind::SolarPanel,
                        TerminalPolarity::Negative,
                    ),
                    terminal(
                        battery_id,
                        ElectricalEquipmentKind::Battery,
                        TerminalPolarity::Positive,
                    ),
                ],
                &[WireColor::Black],
            )
            .unwrap();
        assert!(!crossed_wires.has_matching_terminal_circuit(panel_id, battery_id));
    }

    #[test]
    fn confirming_a_path_consumes_one_cable_per_section() {
        let catalog = cable_catalog();
        let mut inventory = PlayerInventory::default();
        inventory.add(&catalog, WIRE_CABLE_ITEM_ID, 3).unwrap();
        for _ in 0..3 {
            assert!(inventory.move_to_active(WIRE_CABLE_ITEM_ID, 0));
        }
        let mut state = WireModeState {
            active: true,
            active_slot: Some(0),
            ..default()
        };
        (state.points, state.section_colors) = sample_path();
        let mut network = WireNetwork::default();

        finish_wire_mode(&mut state, &mut network, Some(&mut inventory), None);

        assert!(!state.active);
        assert_eq!(network.segments.len(), 2);
        assert_eq!(
            inventory.active_slots()[0]
                .as_ref()
                .map(|stack| stack.quantity),
            Some(1)
        );
    }
}
