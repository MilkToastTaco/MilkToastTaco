//! A bounded, batched dust-and-soil effect for slipping wheels on soft ground.

use std::collections::HashMap;
use std::path::Path;

use avian3d::prelude::PhysicsSystems;
use bevy::asset::RenderAssetUsages;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use bevy::render::mesh::{Indices, PrimitiveTopology};

use crate::configuration::GameConfiguration;
use crate::editor::EditorState;
use crate::maps::find_maps_dir;
use crate::terrain::TerrainChunk;
use crate::tire_tracks::{terrain_softness, SurfaceCache, TireTrackSet};
use crate::vehicle::{Vehicle, VehicleConfigComponent, VehicleState};
use crate::world_terrain::WorldTerrainChunk;

const GRAVITY_LIFT: f32 = 1.1;
const AIR_DRAG: f32 = 1.4;
const NORMAL_WHEEL_LOAD_FRACTION: f32 = 0.25;
const MAX_EMISSION_PER_WHEEL_TICK: usize = 4;
const BILLBOARD_SEGMENTS: usize = 8;

#[derive(Resource, Clone)]
struct DirtParticleConfig {
    minimum_slip_speed: f32,
    full_emission_slip_speed: f32,
    particles_per_second: f32,
    max_particles: usize,
    lifetime: f32,
    size: f32,
}

impl Default for DirtParticleConfig {
    fn default() -> Self {
        Self {
            minimum_slip_speed: 0.35,
            full_emission_slip_speed: 4.0,
            particles_per_second: 48.0,
            max_particles: 192,
            lifetime: 0.75,
            size: 0.22,
        }
    }
}

impl DirtParticleConfig {
    fn load() -> Self {
        let path = find_maps_dir()
            .parent()
            .unwrap_or_else(|| Path::new("data"))
            .join("dirt_particles3d.xml");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                crate::logging::warning(
                    "dirt_particles",
                    &format!("{}: {error}; using defaults", path.display()),
                );
                return Self::default();
            }
        };
        match dirt_particle_config_from_xml(&text) {
            Ok(config) => config,
            Err(error) => {
                crate::logging::warning(
                    "dirt_particles",
                    &format!("{}: {error}; using defaults", path.display()),
                );
                Self::default()
            }
        }
    }
}

fn dirt_particle_config_from_xml(xml: &str) -> Result<DirtParticleConfig, String> {
    let document = roxmltree::Document::parse(xml).map_err(|error| error.to_string())?;
    let root = document.root_element();
    if !root.has_tag_name("dirt_particles") {
        return Err("unexpected root element".to_string());
    }
    let mut config = DirtParticleConfig::default();
    macro_rules! float_field {
        ($name:ident, $min:expr, $max:expr) => {
            if let Some(raw) = root.attribute(stringify!($name)) {
                match raw.parse::<f32>() {
                    Ok(value) if value.is_finite() && ($min..=$max).contains(&value) => {
                        config.$name = value;
                    }
                    _ => crate::logging::warning(
                        "dirt_particles",
                        &format!("Invalid {}={raw}; using default", stringify!($name)),
                    ),
                }
            }
        };
    }
    float_field!(minimum_slip_speed, 0.05, 5.0);
    float_field!(full_emission_slip_speed, 0.1, 15.0);
    float_field!(particles_per_second, 1.0, 120.0);
    float_field!(lifetime, 0.2, 2.0);
    float_field!(size, 0.05, 0.8);
    if let Some(raw) = root.attribute("max_particles") {
        match raw
            .parse::<usize>()
            .ok()
            .filter(|value| (16..=512).contains(value))
        {
            Some(value) => config.max_particles = value,
            None => crate::logging::warning(
                "dirt_particles",
                &format!("Invalid max_particles={raw}; using default"),
            ),
        }
    }
    if config.full_emission_slip_speed <= config.minimum_slip_speed {
        crate::logging::warning(
            "dirt_particles",
            "full_emission_slip_speed must exceed minimum_slip_speed; using default",
        );
        let defaults = DirtParticleConfig::default();
        config.full_emission_slip_speed = defaults.full_emission_slip_speed;
        config.minimum_slip_speed = defaults.minimum_slip_speed;
    }
    Ok(config)
}

#[derive(Clone, Copy)]
struct DirtParticle {
    position: Vec3,
    velocity: Vec3,
    age: f32,
    lifetime: f32,
    size: f32,
    color: [f32; 3],
    opacity: f32,
}

#[derive(Resource)]
struct DirtParticleState {
    particles: Vec<DirtParticle>,
    emission_remainders: HashMap<(Entity, usize), f32>,
    mesh: Option<Handle<Mesh>>,
    mesh_entity: Option<Entity>,
    random_state: u32,
    surface_error_reported: bool,
}

impl Default for DirtParticleState {
    fn default() -> Self {
        Self {
            particles: Vec::with_capacity(192),
            emission_remainders: HashMap::new(),
            mesh: None,
            mesh_entity: None,
            random_state: 0x6d74_7433,
            surface_error_reported: false,
        }
    }
}

pub(crate) struct DirtParticlePlugin;

impl Plugin for DirtParticlePlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(DirtParticleConfig::load())
            .init_resource::<DirtParticleState>()
            .add_systems(Startup, spawn_particle_batch)
            .add_systems(
                FixedPostUpdate,
                advance_particles
                    .after(TireTrackSet)
                    .before(PhysicsSystems::StepSimulation),
            )
            .add_systems(PostUpdate, update_particle_mesh);
    }
}

fn spawn_particle_batch(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut state: ResMut<DirtParticleState>,
    particle_config: Res<DirtParticleConfig>,
) {
    let mesh = meshes.add(particle_mesh(particle_config.max_particles));
    let material = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        alpha_mode: AlphaMode::Blend,
        cull_mode: None,
        unlit: true,
        ..default()
    });
    let entity = commands
        .spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material),
            Transform::default(),
            NotShadowCaster,
            Visibility::Hidden,
        ))
        .id();
    state.mesh = Some(mesh);
    state.mesh_entity = Some(entity);
}

fn particle_mesh(max_particles: usize) -> Mesh {
    let vertex_count = max_particles * (BILLBOARD_SEGMENTS + 1);
    let positions = vec![[0.0, 0.0, 0.0]; vertex_count];
    let normals = vec![[0.0, 1.0, 0.0]; vertex_count];
    let mut uvs = Vec::with_capacity(vertex_count);
    let colors = vec![[0.0, 0.0, 0.0, 0.0]; vertex_count];
    let mut indices = Vec::with_capacity(max_particles * BILLBOARD_SEGMENTS * 3);
    for particle_index in 0..max_particles {
        let center_index = (particle_index * (BILLBOARD_SEGMENTS + 1)) as u32;
        uvs.push([0.5, 0.5]);
        for segment in 0..BILLBOARD_SEGMENTS {
            let angle = std::f32::consts::TAU * segment as f32 / BILLBOARD_SEGMENTS as f32;
            uvs.push([0.5 + angle.cos() * 0.5, 0.5 + angle.sin() * 0.5]);
            indices.extend_from_slice(&[
                center_index,
                center_index + segment as u32 + 1,
                center_index + (segment as u32 + 1) % BILLBOARD_SEGMENTS as u32 + 1,
            ]);
        }
    }
    // Keep an allocated, fixed-size mesh from startup; inactive fan vertices
    // collapse to the same point so they produce no fragments.
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// Advances the small CPU pool and emits only from loaded wheels on soft terrain.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn advance_particles(
    time: Res<Time<Fixed>>,
    game_config: Res<GameConfiguration>,
    particle_config: Res<DirtParticleConfig>,
    editor: Res<EditorState>,
    mut state: ResMut<DirtParticleState>,
    mut surfaces: ResMut<SurfaceCache>,
    vehicles: Query<(Entity, &VehicleState, &Transform, &VehicleConfigComponent), With<Vehicle>>,
    terrain: Query<(&Mesh3d, &Transform), Or<(With<TerrainChunk>, With<WorldTerrainChunk>)>>,
    meshes: Res<Assets<Mesh>>,
) {
    if !game_config.dirt_particles_enabled {
        state.particles.clear();
        state.emission_remainders.clear();
        return;
    }

    let dt = time.delta_secs().clamp(0.0, 0.05);
    for particle in &mut state.particles {
        particle.age += dt;
        particle.position += particle.velocity * dt;
        particle.velocity.y += GRAVITY_LIFT * dt;
        particle.velocity *= (-AIR_DRAG * dt).exp();
    }
    state
        .particles
        .retain(|particle| particle.age < particle.lifetime);
    if editor.open {
        state.emission_remainders.clear();
        return;
    }

    let mut live_wheels = Vec::new();
    for (entity, vehicle_state, transform, vehicle_config) in &vehicles {
        let forward = transform.rotation * Vec3::NEG_Z;
        let right = transform.rotation * Vec3::X;
        for (index, contact) in vehicle_state.contacts.iter().enumerate() {
            let Some(contact) = contact else {
                continue;
            };
            if contact.load <= 0.0 || contact.slip_speed.abs() < particle_config.minimum_slip_speed
            {
                continue;
            }
            let key = (entity, index);
            live_wheels.push(key);
            let Ok((handle, terrain_transform)) = terrain.get(contact.entity) else {
                continue;
            };
            let Some(mesh) = meshes.get(&handle.0) else {
                continue;
            };
            let softness = match terrain_softness(
                &mut surfaces,
                contact.entity,
                mesh,
                handle,
                terrain_transform,
                contact.point,
            ) {
                Ok(Some(softness)) => softness,
                Ok(None) => 0.0,
                Err(error) => {
                    if !state.surface_error_reported {
                        crate::logging::warning("dirt_particles", &error);
                        state.surface_error_reported = true;
                    }
                    continue;
                }
            };
            if softness <= 0.0 {
                continue;
            }

            let normal_load = (vehicle_config.0.mass * 9.81 * NORMAL_WHEEL_LOAD_FRACTION).max(1.0);
            let load_factor = (contact.load / normal_load).clamp(0.0, 1.0);
            let rate = emission_rate(
                &particle_config,
                contact.slip_speed.abs(),
                softness,
                load_factor,
            );
            let remainder = state.emission_remainders.entry(key).or_default();
            *remainder += rate * dt;
            let count = (*remainder as usize).min(MAX_EMISSION_PER_WHEEL_TICK);
            *remainder -= count as f32;
            for _ in 0..count {
                if state.particles.len() >= particle_config.max_particles {
                    break;
                }
                let lateral = random_unit(&mut state.random_state) * 2.0 - 1.0;
                let lift = 0.45 + random_unit(&mut state.random_state) * 0.9;
                let drift = random_unit(&mut state.random_state) * 0.45;
                let shade = 0.82 + random_unit(&mut state.random_state) * 0.36;
                let opacity = 0.36 + random_unit(&mut state.random_state) * 0.2;
                let lifetime =
                    particle_config.lifetime * (0.75 + random_unit(&mut state.random_state) * 0.5);
                let size =
                    particle_config.size * (0.75 + random_unit(&mut state.random_state) * 0.5);
                state.particles.push(DirtParticle {
                    position: contact.point
                        + Vec3::Y * 0.06
                        + right * (lateral * 0.14 + drift * 0.14),
                    velocity: -forward * (0.25 + contact.slip_speed.abs() * 0.12)
                        + right * (lateral * 0.55)
                        + Vec3::Y * lift,
                    age: 0.0,
                    lifetime,
                    size,
                    color: [0.42 * shade, 0.29 * shade, 0.17 * shade],
                    opacity,
                });
            }
        }
    }
    state
        .emission_remainders
        .retain(|key, _| live_wheels.contains(key));
}

fn emission_rate(
    config: &DirtParticleConfig,
    slip_speed: f32,
    softness: f32,
    load_fraction: f32,
) -> f32 {
    let slip_range = (config.full_emission_slip_speed - config.minimum_slip_speed).max(0.01);
    let slip_fraction = ((slip_speed - config.minimum_slip_speed) / slip_range).clamp(0.0, 1.0);
    let slip_factor = slip_fraction * slip_fraction * (3.0 - 2.0 * slip_fraction);
    config.particles_per_second
        * slip_factor
        * softness.clamp(0.0, 1.0)
        * load_fraction.clamp(0.0, 1.0)
}

fn random_unit(state: &mut u32) -> f32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    (*state >> 8) as f32 / (u32::MAX >> 8) as f32
}

fn update_particle_mesh(
    camera: Query<&GlobalTransform, With<Camera3d>>,
    particle_config: Res<DirtParticleConfig>,
    mut state: ResMut<DirtParticleState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut visibility: Query<&mut Visibility>,
) {
    let (Some(mesh_handle), Some(entity)) = (state.mesh.as_ref(), state.mesh_entity) else {
        return;
    };
    if state.particles.is_empty() {
        if let Ok(mut visibility) = visibility.get_mut(entity) {
            *visibility = Visibility::Hidden;
        }
        return;
    }
    let Some(camera) = camera.iter().next() else {
        if let Ok(mut visibility) = visibility.get_mut(entity) {
            *visibility = Visibility::Hidden;
        }
        return;
    };
    let Some(mut mesh) = meshes.get_mut(mesh_handle) else {
        return;
    };
    if let Ok(mut visibility) = visibility.get_mut(entity) {
        *visibility = Visibility::Visible;
    }
    let camera_position = camera.translation();
    let rotation = camera.rotation();
    let right = rotation * Vec3::X;
    let up = rotation * Vec3::Y;
    let normal = rotation * Vec3::Z;
    state.particles.sort_unstable_by(|a, b| {
        b.position
            .distance_squared(camera_position)
            .total_cmp(&a.position.distance_squared(camera_position))
    });
    let particles = &state.particles;
    let vertex_count = particle_config.max_particles * (BILLBOARD_SEGMENTS + 1);
    let mut positions = vec![particles[0].position.to_array(); vertex_count];
    let normals = vec![normal.to_array(); vertex_count];
    let mut colors = vec![[0.0, 0.0, 0.0, 0.0]; vertex_count];
    for (particle_index, particle) in particles.iter().enumerate() {
        let progress = (particle.age / particle.lifetime).clamp(0.0, 1.0);
        let radius = particle.size * (0.6 + progress * 0.8);
        let alpha = particle.opacity * (1.0 - progress).powi(2);
        let base_vertex = particle_index * (BILLBOARD_SEGMENTS + 1);
        positions[base_vertex] = particle.position.to_array();
        colors[base_vertex] = [
            particle.color[0],
            particle.color[1],
            particle.color[2],
            alpha,
        ];
        for segment in 0..BILLBOARD_SEGMENTS {
            let angle = std::f32::consts::TAU * segment as f32 / BILLBOARD_SEGMENTS as f32;
            let offset = right * angle.cos() * radius + up * angle.sin() * radius;
            let vertex = base_vertex + segment + 1;
            positions[vertex] = (particle.position + offset).to_array();
            colors[vertex] = [particle.color[0], particle.color[1], particle.color[2], 0.0];
        }
    }
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particle_configuration_loads_valid_values_and_defaults_invalid_fields() {
        let shipped =
            dirt_particle_config_from_xml(include_str!("../../data/dirt_particles3d.xml")).unwrap();
        assert_eq!(shipped.max_particles, 192);
        assert_eq!(shipped.particles_per_second, 48.0);

        let config = dirt_particle_config_from_xml(
            r#"<dirt_particles minimum_slip_speed="0.5" full_emission_slip_speed="5" particles_per_second="bad" max_particles="999" lifetime="1.2" />"#,
        )
        .unwrap();
        assert_eq!(config.minimum_slip_speed, 0.5);
        assert_eq!(config.full_emission_slip_speed, 5.0);
        assert_eq!(config.particles_per_second, 48.0);
        assert_eq!(config.max_particles, 192);
        assert_eq!(config.lifetime, 1.2);
        assert!(dirt_particle_config_from_xml("<settings />").is_err());
    }

    #[test]
    fn particles_need_slip_softness_and_wheel_load() {
        let config = DirtParticleConfig::default();
        assert_eq!(emission_rate(&config, 0.2, 1.0, 1.0), 0.0);
        assert_eq!(emission_rate(&config, 4.0, 0.0, 1.0), 0.0);
        assert_eq!(emission_rate(&config, 4.0, 1.0, 0.0), 0.0);
        assert_eq!(emission_rate(&config, 4.0, 1.0, 1.0), 48.0);
    }

    #[test]
    fn random_values_are_bounded_and_repeatable() {
        let mut first = 7;
        let mut second = 7;
        let a = random_unit(&mut first);
        let b = random_unit(&mut second);
        assert_eq!(a, b);
        assert!((0.0..=1.0).contains(&a));
    }

    #[test]
    fn particle_mesh_keeps_a_fixed_valid_batch_for_the_gpu() {
        let mesh = particle_mesh(16);
        assert_eq!(mesh.indices().unwrap().len(), 16 * BILLBOARD_SEGMENTS * 3);
        assert_eq!(
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap()
                .len(),
            16 * (BILLBOARD_SEGMENTS + 1)
        );
    }
}
