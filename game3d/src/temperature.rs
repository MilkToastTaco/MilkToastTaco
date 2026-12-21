//! Environmental temperature sampling and gradual player thermal response.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::generated_world::ActiveGeneratedWorld;
use crate::maps::TerrainHeights;
use crate::player::Player;
use crate::player_stats::PlayerStats;
use crate::terrain::HeightSource;
use crate::vehicle::Driving;
use crate::world_chunks::WorldChunkNeighborhood;
use crate::world_terrain::WorldTerrainSettings;

const DEFAULT_CLIMATE_WARMTH: f32 = 0.82;
const SEA_LEVEL_MIN_TEMPERATURE_C: f32 = -20.0;
const SEA_LEVEL_TEMPERATURE_RANGE_C: f32 = 50.0;
const ALTITUDE_LAPSE_RATE_C_PER_M: f32 = 0.0065;
const THERMAL_NEUTRAL_TEMPERATURE_C: f32 = 18.0;
const THERMAL_STATUS_PER_DEGREE: f32 = 2.5;
const THERMAL_STATUS_CHANGE_PER_SECOND: f32 = 0.25;

/// Per-player environment readings for systems that react to local conditions.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct PlayerTemperature {
    ambient_c: f32,
    altitude_m: f32,
}

impl PlayerTemperature {
    pub fn ambient_c(&self) -> f32 {
        self.ambient_c
    }

    /// Terrain elevation at the player's location, in metres above sea level.
    pub fn altitude_m(&self) -> f32 {
        self.altitude_m
    }
}

impl Default for PlayerTemperature {
    fn default() -> Self {
        Self {
            ambient_c: sea_level_temperature_c(DEFAULT_CLIMATE_WARMTH),
            altitude_m: 0.0,
        }
    }
}

#[derive(SystemParam)]
struct TemperatureEnvironment<'w> {
    terrain_heights: Option<Res<'w, TerrainHeights>>,
    world_settings: Option<Res<'w, WorldTerrainSettings>>,
    world_chunks: Option<Res<'w, WorldChunkNeighborhood>>,
    active_world: Option<Res<'w, ActiveGeneratedWorld>>,
}

/// Samples local climate and altitude for each player every frame.
pub struct TemperaturePlugin;

impl Plugin for TemperaturePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, update_player_temperature);
    }
}

/// Update environmental readings and move the saved thermal status towards local conditions.
fn update_player_temperature(
    time: Res<Time>,
    environment: TemperatureEnvironment,
    driving: Option<Res<Driving>>,
    mut players: Query<(&Transform, &mut PlayerTemperature, &mut PlayerStats), With<Player>>,
    vehicles: Query<&Transform, Without<Player>>,
) {
    let delta_seconds = time.delta_secs();
    if !delta_seconds.is_finite() || delta_seconds <= 0.0 {
        return;
    }

    let settings = environment.world_settings.as_deref();
    let world = environment
        .active_world
        .as_ref()
        .and_then(|active| active.0.as_ref());
    for (player_transform, mut temperature, mut stats) in &mut players {
        let position = driving
            .as_ref()
            .and_then(|driving| driving.vehicle)
            .and_then(|vehicle| vehicles.get(vehicle).ok())
            .copied()
            .unwrap_or(*player_transform);
        let altitude = sample_altitude(
            position.translation,
            settings,
            environment.world_chunks.as_deref(),
            environment.terrain_heights.as_deref(),
        );
        let warmth = climate_warmth(position.translation, settings, world);
        let ambient_c = ambient_temperature_c(warmth, altitude);

        temperature.ambient_c = ambient_c;
        temperature.altitude_m = altitude;

        if let Some(current) = stats.value("temperature") {
            let target = thermal_status_target(ambient_c);
            let next = approach_temperature_status(current, target, delta_seconds);
            if let Err(error) = stats.set_value("temperature", next) {
                crate::logging::warning("temperature", &error);
            }
        }
    }
}

fn sample_altitude(
    position: Vec3,
    settings: Option<&WorldTerrainSettings>,
    world_chunks: Option<&WorldChunkNeighborhood>,
    terrain_heights: Option<&TerrainHeights>,
) -> f32 {
    let world_mode = settings.is_some_and(|settings| settings.enabled);
    let sampled = if world_mode {
        world_chunks.and_then(|chunks| chunks.sample_render_height(position.x, position.z))
    } else {
        terrain_heights.map(|heights| heights.height(position.x, position.z))
    };
    sampled
        .filter(|height| height.is_finite())
        .unwrap_or(position.y)
}

fn climate_warmth(
    position: Vec3,
    settings: Option<&WorldTerrainSettings>,
    world: Option<&crate::generated_world::GeneratedWorld>,
) -> f32 {
    let (Some(settings), Some(world)) = (settings.filter(|settings| settings.enabled), world)
    else {
        return DEFAULT_CLIMATE_WARMTH;
    };
    let (origin_x, origin_z) = settings.center.world_origin_metres();
    let world_x = origin_x + 500.0 + f64::from(position.x);
    let world_z = origin_z + 500.0 + f64::from(position.z);
    world.climate(world_x, world_z, 0.0)[0]
}

fn sea_level_temperature_c(climate_warmth: f32) -> f32 {
    let warmth = if climate_warmth.is_finite() {
        climate_warmth.clamp(0.0, 1.0)
    } else {
        DEFAULT_CLIMATE_WARMTH
    };
    SEA_LEVEL_MIN_TEMPERATURE_C + SEA_LEVEL_TEMPERATURE_RANGE_C * warmth
}

fn ambient_temperature_c(climate_warmth: f32, altitude_m: f32) -> f32 {
    let altitude = if altitude_m.is_finite() {
        altitude_m
    } else {
        0.0
    };
    sea_level_temperature_c(climate_warmth) - altitude * ALTITUDE_LAPSE_RATE_C_PER_M
}

fn thermal_status_target(ambient_c: f32) -> f32 {
    (50.0 + (ambient_c - THERMAL_NEUTRAL_TEMPERATURE_C) * THERMAL_STATUS_PER_DEGREE)
        .clamp(0.0, 100.0)
}

fn approach_temperature_status(current: f32, target: f32, delta_seconds: f32) -> f32 {
    let max_change = THERMAL_STATUS_CHANGE_PER_SECOND * delta_seconds.max(0.0);
    current + (target - current).clamp(-max_change, max_change)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use super::*;
    use crate::world_chunks::{ChunkCoord, WorldChunk};
    use bevy::time::TimeUpdateStrategy;

    #[test]
    fn ambient_temperature_uses_regional_climate_and_cools_with_altitude() {
        let sea_level = ambient_temperature_c(0.82, 0.0);
        let mountain = ambient_temperature_c(0.82, 1_000.0);
        let colder_region = ambient_temperature_c(0.4, 0.0);

        assert!((sea_level - 21.0).abs() < 0.001);
        assert!((sea_level - mountain - 6.5).abs() < 0.001);
        assert!(colder_region < sea_level);
    }

    #[test]
    fn generated_world_temperature_varies_by_region() {
        let world =
            crate::generated_world::GeneratedWorld::parse(include_str!("../../data/world3d.xml"))
                .unwrap();
        let settings = WorldTerrainSettings {
            enabled: true,
            ..default()
        };
        let equatorial_warmth = climate_warmth(Vec3::ZERO, Some(&settings), Some(&world));
        let colder_latitude_warmth = climate_warmth(
            Vec3::new(0.0, 0.0, 5_500_000.0),
            Some(&settings),
            Some(&world),
        );

        assert!(colder_latitude_warmth < equatorial_warmth);
        assert!(
            ambient_temperature_c(colder_latitude_warmth, 0.0)
                < ambient_temperature_c(equatorial_warmth, 0.0)
        );
    }

    #[test]
    fn temperature_plugin_updates_the_player_reading_and_saved_status_bar() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs(10)))
            .add_plugins(TemperaturePlugin);
        let player = app
            .world_mut()
            .spawn((
                Player,
                Transform::from_xyz(0.0, 1_000.0, 0.0),
                PlayerTemperature::default(),
                PlayerStats::default(),
            ))
            .id();

        app.update();
        app.update();

        let temperature = app.world().get::<PlayerTemperature>(player).unwrap();
        assert_eq!(temperature.altitude_m(), 1_000.0);
        assert!((temperature.ambient_c() - 14.5).abs() < 0.001);
        let stats = app.world().get::<PlayerStats>(player).unwrap();
        let status = stats.value("temperature").unwrap();
        assert!((49.0..50.0).contains(&status));
    }

    #[test]
    fn altitude_uses_the_world_surface_height() {
        let coord = ChunkCoord::new(0, 0);
        let mut chunk = WorldChunk::blank(coord, 2).unwrap();
        chunk.heights.fill(850.0);
        let neighborhood = WorldChunkNeighborhood {
            center: coord,
            radius: 0,
            chunks: BTreeMap::from([(coord, chunk)]),
            warnings: Vec::new(),
        };
        let settings = WorldTerrainSettings {
            enabled: true,
            ..default()
        };

        assert_eq!(
            sample_altitude(
                Vec3::new(0.0, 900.0, 0.0),
                Some(&settings),
                Some(&neighborhood),
                None,
            ),
            850.0
        );
    }

    #[test]
    fn thermal_status_moves_towards_the_environmental_target_gradually() {
        assert_eq!(thermal_status_target(18.0), 50.0);
        assert!(thermal_status_target(0.0) < 50.0);
        assert!(thermal_status_target(36.0) > 50.0);
        assert_eq!(approach_temperature_status(50.0, 0.0, 2.0), 49.5);
        assert_eq!(approach_temperature_status(50.0, 100.0, 2.0), 50.5);
    }
}
