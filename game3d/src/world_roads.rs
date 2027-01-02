//! Seeded road routes and chunk-local road meshes for persistent worlds.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor};
use bevy::math::DVec2;
use bevy::prelude::*;
use bevy::render::mesh::PrimitiveTopology;
use serde::Deserialize;

use crate::generated_world::GeneratedWorld;
use crate::world_chunks::{CHUNK_SIZE_METRES, ChunkCoord, WorldChunk};

const DEFAULT_ROAD_TYPES: &str = include_str!("../../data/roads3d.xml");
const MAX_ROAD_TYPES: usize = 32;
const MAX_ROUTE_SAMPLES: usize = 20_000;
const ROUTE_SAMPLE_SPACING: f64 = 20.0;
const ROAD_SURFACE_OFFSET: f32 = 0.001;
const DEFAULT_SHOULDER_WIDTH: f32 = 1.25;
const DEFAULT_SHOULDER_BLEND_WIDTH: f32 = 0.35;
const DEFAULT_SHOULDER_TEXTURE_REPEAT: f32 = 3.0;
const DEFAULT_SHOULDER_TEXTURE: &str = "3D/textures/Dirt/Dirt_01-512x512.png";

/// A data-defined road class. Existing worlds keep their own copy of these
/// parameters, so tuning one class does not rewrite another world's roads.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub(crate) struct RoadType {
    pub(crate) id: String,
    pub(crate) width: f32,
    pub(crate) region_chunks: u32,
    pub(crate) path_spacing: f64,
    pub(crate) maximum_grade: f64,
    pub(crate) roughness_weight: f64,
    pub(crate) texture_repeat: f32,
    pub(crate) texture: String,
    pub(crate) shoulder_width: f32,
    pub(crate) shoulder_blend_width: f32,
    pub(crate) shoulder_texture_repeat: f32,
    pub(crate) shoulder_texture: String,
    pub(crate) region_weight: u32,
}

#[derive(Clone, Debug, Default, Resource)]
pub(crate) struct RoadTypes {
    types: BTreeMap<String, RoadType>,
}

impl RoadTypes {
    /// Load a world's road definitions, initializing new worlds from shared data.
    pub(crate) fn open(world_dir: &Path) -> (Self, Vec<String>) {
        let path = world_dir.join("roads.xml");
        let mut warnings = Vec::new();
        let xml = match fs::read_to_string(&path) {
            Ok(xml) => xml,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match OpenOptions::new().write(true).create_new(true).open(&path) {
                    Ok(mut file) => {
                        if let Err(error) = file.write_all(DEFAULT_ROAD_TYPES.as_bytes()) {
                            warnings
                                .push(format!("could not initialize {}: {error}", path.display()));
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => {
                        warnings.push(format!("could not initialize {}: {error}", path.display()))
                    }
                }
                match fs::read_to_string(&path) {
                    Ok(xml) => xml,
                    Err(error) => {
                        warnings.push(format!(
                            "could not read {}; using built-in road types: {error}",
                            path.display()
                        ));
                        DEFAULT_ROAD_TYPES.to_string()
                    }
                }
            }
            Err(error) => {
                warnings.push(format!(
                    "could not read {}; using built-in road types: {error}",
                    path.display()
                ));
                DEFAULT_ROAD_TYPES.to_string()
            }
        };
        let (road_types, mut parse_warnings) = Self::parse(&xml);
        warnings.append(&mut parse_warnings);
        (road_types, warnings)
    }

    fn parse(xml: &str) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let document = match roxmltree::Document::parse(xml) {
            Ok(document) => document,
            Err(error) => {
                return (
                    Self::fallback(),
                    vec![format!("invalid world road definitions: {error}")],
                );
            }
        };
        let root = document.root_element();
        if !root.has_tag_name("road_types") || root.attribute("version") != Some("1") {
            return (
                Self::fallback(),
                vec!["unsupported world road definitions; using the country road type".into()],
            );
        }
        let mut types = BTreeMap::new();
        for node in root
            .children()
            .filter(|node| node.has_tag_name("road_type"))
        {
            if types.len() >= MAX_ROAD_TYPES {
                warnings.push(format!("road type limit of {MAX_ROAD_TYPES} reached"));
                break;
            }
            let parsed = (|| {
                let id = node.attribute("id")?.trim();
                if id.is_empty()
                    || id.len() > 32
                    || !id.chars().all(|character| {
                        character.is_ascii_alphanumeric() || "_-".contains(character)
                    })
                {
                    return None;
                }
                let width = node.attribute("width")?.parse::<f32>().ok()?;
                let region_chunks = node.attribute("region_chunks")?.parse::<u32>().ok()?;
                let path_spacing = node.attribute("path_spacing")?.parse::<f64>().ok()?;
                let maximum_grade = node.attribute("maximum_grade")?.parse::<f64>().ok()?;
                let roughness_weight = node.attribute("roughness_weight")?.parse::<f64>().ok()?;
                let texture_repeat = node.attribute("texture_repeat")?.parse::<f32>().ok()?;
                let texture = node.attribute("texture")?.trim();
                let shoulder_width = node
                    .attribute("shoulder_width")
                    .map(str::parse::<f32>)
                    .transpose()
                    .ok()?
                    .unwrap_or(DEFAULT_SHOULDER_WIDTH);
                let shoulder_blend_width = node
                    .attribute("shoulder_blend_width")
                    .map(str::parse::<f32>)
                    .transpose()
                    .ok()?
                    .unwrap_or(DEFAULT_SHOULDER_BLEND_WIDTH.min(shoulder_width));
                let shoulder_texture_repeat = node
                    .attribute("shoulder_texture_repeat")
                    .map(str::parse::<f32>)
                    .transpose()
                    .ok()?
                    .unwrap_or(DEFAULT_SHOULDER_TEXTURE_REPEAT);
                let shoulder_texture = node
                    .attribute("shoulder_texture")
                    .unwrap_or(DEFAULT_SHOULDER_TEXTURE)
                    .trim();
                let region_weight = node
                    .attribute("region_weight")
                    .map(str::parse::<u32>)
                    .transpose()
                    .ok()?
                    .unwrap_or(if id == "country" { 3 } else { 1 });
                let region_size = f64::from(region_chunks) * CHUNK_SIZE_METRES;
                if !(2..=16).contains(&region_chunks)
                    || !(2.0..=30.0).contains(&width)
                    || !(50.0..=500.0).contains(&path_spacing)
                    || !(0.03..=0.5).contains(&maximum_grade)
                    || !(0.0..=100.0).contains(&roughness_weight)
                    || !(0.5..=64.0).contains(&texture_repeat)
                    || !(0.0..=8.0).contains(&shoulder_width)
                    || !(0.0..=shoulder_width).contains(&shoulder_blend_width)
                    || !(0.5..=64.0).contains(&shoulder_texture_repeat)
                    || !(1..=100).contains(&region_weight)
                    || texture.is_empty()
                    || texture.len() > 256
                    || shoulder_texture.is_empty()
                    || shoulder_texture.len() > 256
                    || !region_size.is_finite()
                    || (region_size / path_spacing).fract().abs() > 1e-8
                {
                    return None;
                }
                Some(RoadType {
                    id: id.to_string(),
                    width,
                    region_chunks,
                    path_spacing,
                    maximum_grade,
                    roughness_weight,
                    texture: texture.to_string(),
                    texture_repeat,
                    shoulder_width,
                    shoulder_blend_width,
                    shoulder_texture_repeat,
                    shoulder_texture: shoulder_texture.to_string(),
                    region_weight,
                })
            })();
            match parsed {
                Some(road_type) => {
                    if types.contains_key(&road_type.id) {
                        warnings.push("duplicate world road type skipped".to_string());
                    } else {
                        types.insert(road_type.id.clone(), road_type);
                    }
                }
                None => warnings.push("invalid world road type skipped".to_string()),
            }
        }
        if !types.contains_key("country") {
            warnings.push("country road type is missing; using the built-in definition".into());
            types.insert(
                "country".to_string(),
                Self::fallback().types.remove("country").unwrap(),
            );
        }
        if !types.contains_key("paved_country") {
            if types.len() < MAX_ROAD_TYPES {
                let country = types.get("country").unwrap();
                let mut paved_country = Self::fallback().types.remove("paved_country").unwrap();
                paved_country.width = (country.width * 1.05).min(30.0);
                paved_country.region_chunks = country.region_chunks;
                paved_country.path_spacing = country.path_spacing;
                paved_country.maximum_grade = country.maximum_grade;
                paved_country.roughness_weight = country.roughness_weight;
                paved_country.shoulder_width = country.shoulder_width;
                paved_country.shoulder_blend_width = country.shoulder_blend_width;
                paved_country.shoulder_texture_repeat = country.shoulder_texture_repeat;
                paved_country.shoulder_texture = country.shoulder_texture.clone();
                types.insert("paved_country".to_string(), paved_country);
            } else {
                warnings.push("road type limit reached; paved_country was not added".into());
            }
        }
        let country = types.get("country").unwrap();
        let incompatible: Vec<_> = types
            .values()
            .filter(|road_type| {
                road_type.region_chunks != country.region_chunks
                    || (road_type.path_spacing - country.path_spacing).abs() > f64::EPSILON
            })
            .map(|road_type| road_type.id.clone())
            .collect();
        for id in incompatible {
            warnings.push(format!(
                "road type '{id}' uses a different connected-region grid and was skipped"
            ));
            types.remove(&id);
        }
        (Self { types }, warnings)
    }

    pub(crate) fn fallback() -> Self {
        Self::parse(DEFAULT_ROAD_TYPES).0
    }

    pub(crate) fn get(&self, id: &str) -> Option<&RoadType> {
        self.types.get(id)
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &RoadType> {
        self.types.values()
    }

    pub(crate) fn for_region(&self, seed: u32, region_x: i64, region_z: i64) -> &RoadType {
        let total_weight: u64 = self
            .types
            .values()
            .map(|road_type| u64::from(road_type.region_weight))
            .sum();
        let mut selected = region_mix64(
            u64::from(seed)
                ^ (region_x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                ^ (region_z as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9),
        ) % total_weight;
        self.types
            .values()
            .find(|road_type| {
                let weight = u64::from(road_type.region_weight);
                if selected < weight {
                    true
                } else {
                    selected -= weight;
                    false
                }
            })
            .expect("validated road types have positive region weights")
    }
}

/// Distinguishes the opaque road deck from its fading terrain shoulder.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum RoadSurface {
    Road,
    Shoulder,
}

pub(crate) type RoadMeshKey = (ChunkCoord, String, RoadSurface);

#[derive(Resource, Default)]
pub(crate) struct RoadMaterials {
    road: BTreeMap<String, Handle<StandardMaterial>>,
    shoulder: BTreeMap<String, Handle<StandardMaterial>>,
}

#[derive(Component, Clone, Debug, Eq, PartialEq)]
pub(crate) struct WorldRoadChunk {
    pub(crate) coord: ChunkCoord,
    pub(crate) road_type: String,
    pub(crate) surface: RoadSurface,
}

pub(crate) fn road_material(
    road_type: &RoadType,
    surface: RoadSurface,
    asset_server: &AssetServer,
    materials: &mut Assets<StandardMaterial>,
    cache: &mut RoadMaterials,
) -> Handle<StandardMaterial> {
    let material_cache = match surface {
        RoadSurface::Road => &mut cache.road,
        RoadSurface::Shoulder => &mut cache.shoulder,
    };
    if let Some(material) = material_cache.get(&road_type.id) {
        return material.clone();
    }
    let texture = asset_server
        .load_builder()
        .with_settings(|settings: &mut ImageLoaderSettings| {
            settings.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                address_mode_u: ImageAddressMode::Repeat,
                address_mode_v: ImageAddressMode::Repeat,
                ..ImageSamplerDescriptor::linear()
            });
        })
        .load(match surface {
            RoadSurface::Road => road_type.texture.clone(),
            RoadSurface::Shoulder => road_type.shoulder_texture.clone(),
        });
    let material = materials.add(StandardMaterial {
        base_color_texture: Some(texture),
        alpha_mode: if surface == RoadSurface::Shoulder {
            AlphaMode::Blend
        } else {
            AlphaMode::Opaque
        },
        perceptual_roughness: 1.0,
        ..default()
    });
    material_cache.insert(road_type.id.clone(), material.clone());
    material
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct RegionCoord {
    x: i64,
    z: i64,
}

#[derive(Clone, Debug)]
struct RoadSpline {
    side: usize,
    points: Vec<DVec2>,
}

#[derive(Clone, Copy, Debug)]
struct RouteNode {
    index: usize,
    cost: f64,
    estimate: f64,
}

impl PartialEq for RouteNode {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
            && self.cost.to_bits() == other.cost.to_bits()
            && self.estimate.to_bits() == other.estimate.to_bits()
    }
}

impl Eq for RouteNode {}

impl PartialOrd for RouteNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for RouteNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .estimate
            .total_cmp(&self.estimate)
            .then_with(|| other.cost.total_cmp(&self.cost))
            .then_with(|| other.index.cmp(&self.index))
    }
}

/// Generate the roads intersecting each loaded chunk from stable world-space
/// regions, then clip their shared spline ribbons to that chunk's footprint.
pub(crate) fn build_neighborhood_meshes(
    chunks: &BTreeMap<ChunkCoord, WorldChunk>,
    world: &GeneratedWorld,
    road_types: &RoadTypes,
) -> (BTreeMap<RoadMeshKey, Mesh>, Vec<String>) {
    let mut cache = BTreeMap::<(String, RegionCoord), Vec<RoadSpline>>::new();
    let mut meshes = BTreeMap::new();
    let mut warnings = Vec::new();
    let region_chunks = road_types.get("country").unwrap().region_chunks;
    let region_size = f64::from(region_chunks) * CHUNK_SIZE_METRES;
    let margin = road_types
        .values()
        .map(|road_type| f64::from(road_type.width) * 0.5 + f64::from(road_type.shoulder_width))
        .fold(0.0, f64::max);
    for (coord, chunk) in chunks {
        let (origin_x, origin_z) = coord.world_origin_metres();
        let min_region_x = ((origin_x - margin) / region_size).floor() as i64;
        let max_region_x = ((origin_x + CHUNK_SIZE_METRES + margin) / region_size).floor() as i64;
        let min_region_z = ((origin_z - margin) / region_size).floor() as i64;
        let max_region_z = ((origin_z + CHUNK_SIZE_METRES + margin) / region_size).floor() as i64;
        let mut splines_by_type = BTreeMap::<String, Vec<RoadSpline>>::new();
        for region_z in min_region_z..=max_region_z {
            for region_x in min_region_x..=max_region_x {
                let region = RegionCoord {
                    x: region_x,
                    z: region_z,
                };
                let road_type = road_types.for_region(world.seed(), region.x, region.z);
                let key = (road_type.id.clone(), region);
                let region_splines = cache
                    .entry(key)
                    .or_insert_with(|| generate_region_splines(world, region, road_type));
                splines_by_type
                    .entry(road_type.id.clone())
                    .or_default()
                    .extend(region_splines.iter().cloned());
            }
        }
        for (road_type_id, splines) in splines_by_type {
            let Some(road_type) = road_types.get(&road_type_id) else {
                continue;
            };
            match build_chunk_meshes(chunk, &splines, road_type) {
                Ok((road_mesh, shoulder_mesh)) => {
                    if let Some(mesh) = road_mesh {
                        meshes.insert((*coord, road_type_id.clone(), RoadSurface::Road), mesh);
                    }
                    if let Some(mesh) = shoulder_mesh {
                        meshes.insert((*coord, road_type_id, RoadSurface::Shoulder), mesh);
                    }
                }
                Err(error) => warnings.push(format!(
                    "could not build {} road mesh for chunk ({}, {}): {error}",
                    road_type.id, coord.x, coord.z
                )),
            }
        }
    }
    (meshes, warnings)
}

fn region_mix64(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

fn generate_region_splines(
    world: &GeneratedWorld,
    region: RegionCoord,
    road_type: &RoadType,
) -> Vec<RoadSpline> {
    let spacing = road_type.path_spacing;
    let cells = (f64::from(road_type.region_chunks) * CHUNK_SIZE_METRES / spacing) as usize;
    let side = cells + 1;
    let origin = DVec2::new(
        region.x as f64 * f64::from(road_type.region_chunks) * CHUNK_SIZE_METRES,
        region.z as f64 * f64::from(road_type.region_chunks) * CHUNK_SIZE_METRES,
    );
    let mut heights = Vec::with_capacity(side * side);
    for z in 0..side {
        for x in 0..side {
            heights
                .push(world.height(origin.x + x as f64 * spacing, origin.y + z as f64 * spacing));
        }
    }
    let midpoint = cells / 2;
    let endpoints = [
        ((0, midpoint), (1, midpoint)),
        ((cells, midpoint), (cells - 1, midpoint)),
        ((midpoint, 0), (midpoint, 1)),
        ((midpoint, cells), (midpoint, cells - 1)),
    ];
    endpoints
        .into_iter()
        .enumerate()
        .filter_map(|(spoke_side, ((edge_x, edge_z), (inside_x, inside_z)))| {
            let mut path = find_route(
                &heights,
                side,
                inside_z * side + inside_x,
                midpoint * side + midpoint,
                RouteSettings {
                    spacing,
                    preferred_grade: road_type.maximum_grade,
                    roughness_weight: road_type.roughness_weight,
                },
            )?;
            path.insert(0, edge_z * side + edge_x);
            let points = path
                .into_iter()
                .map(|index| {
                    let x = index % side;
                    let z = index / side;
                    DVec2::new(origin.x + x as f64 * spacing, origin.y + z as f64 * spacing)
                })
                .collect();
            Some(RoadSpline {
                side: spoke_side,
                points,
            })
        })
        .collect()
}

#[derive(Clone, Copy)]
struct RouteSettings {
    spacing: f64,
    preferred_grade: f64,
    roughness_weight: f64,
}

fn find_route(
    heights: &[f64],
    side: usize,
    start: usize,
    goal: usize,
    settings: RouteSettings,
) -> Option<Vec<usize>> {
    let mut grade_limits = vec![
        settings.preferred_grade,
        (settings.preferred_grade * 1.5).min(1.0),
        (settings.preferred_grade * 2.5).min(1.0),
        1.0,
    ];
    grade_limits.sort_by(f64::total_cmp);
    grade_limits.dedup_by(|left, right| (*left - *right).abs() < f64::EPSILON);
    grade_limits.into_iter().find_map(|grade_limit| {
        find_route_with_grade_limit(heights, side, start, goal, settings, grade_limit)
    })
}

fn find_route_with_grade_limit(
    heights: &[f64],
    side: usize,
    start: usize,
    goal: usize,
    settings: RouteSettings,
    grade_limit: f64,
) -> Option<Vec<usize>> {
    if heights.len() != side.checked_mul(side)? || start >= heights.len() || goal >= heights.len() {
        return None;
    }
    let local_roughness = heights
        .iter()
        .enumerate()
        .map(|(index, height)| {
            let x = index % side;
            let z = index / side;
            let mut minimum = *height;
            let mut maximum = *height;
            for dz in -1_i32..=1 {
                for dx in -1_i32..=1 {
                    let nx = x as i32 + dx;
                    let nz = z as i32 + dz;
                    if nx >= 0 && nz >= 0 && nx < side as i32 && nz < side as i32 {
                        let nearby = heights[nz as usize * side + nx as usize];
                        minimum = minimum.min(nearby);
                        maximum = maximum.max(nearby);
                    }
                }
            }
            (maximum - minimum) / settings.spacing
        })
        .collect::<Vec<_>>();

    let mut costs = vec![f64::INFINITY; heights.len()];
    let mut previous = vec![None; heights.len()];
    let mut open = BinaryHeap::new();
    costs[start] = 0.0;
    let heuristic = |index: usize| {
        let x = (index % side) as f64;
        let z = (index / side) as f64;
        let gx = (goal % side) as f64;
        let gz = (goal / side) as f64;
        ((gx - x).hypot(gz - z)) * settings.spacing
    };
    open.push(RouteNode {
        index: start,
        cost: 0.0,
        estimate: heuristic(start),
    });
    const DIRECTIONS: [(i32, i32); 8] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ];
    while let Some(current) = open.pop() {
        if current.index == goal {
            let mut route = vec![goal];
            let mut cursor = goal;
            while cursor != start {
                cursor = previous[cursor]?;
                route.push(cursor);
            }
            route.reverse();
            return Some(route);
        }
        if current.cost > costs[current.index] {
            continue;
        }
        let x = (current.index % side) as i32;
        let z = (current.index / side) as i32;
        for (dx, dz) in DIRECTIONS {
            let nx = x + dx;
            let nz = z + dz;
            if nx < 0 || nz < 0 || nx >= side as i32 || nz >= side as i32 {
                continue;
            }
            let next = nz as usize * side + nx as usize;
            let distance = settings.spacing * f64::from(dx * dx + dz * dz).sqrt();
            let grade = (heights[next] - heights[current.index]).abs() / distance;
            if grade > grade_limit {
                continue;
            }
            let roughness = (local_roughness[next] + local_roughness[current.index]) * 0.5;
            let grade_ratio = grade / settings.preferred_grade;
            let multiplier = 1.0
                + 2.5 * grade_ratio * grade_ratio
                + settings.roughness_weight * roughness * roughness;
            let candidate = current.cost + distance * multiplier;
            if candidate < costs[next] {
                costs[next] = candidate;
                previous[next] = Some(current.index);
                open.push(RouteNode {
                    index: next,
                    cost: candidate,
                    estimate: candidate + heuristic(next),
                });
            }
        }
    }
    None
}

#[derive(Clone, Copy)]
struct RoadSample {
    position: DVec2,
    distance: f64,
}

fn sample_spline(spline: &RoadSpline) -> Option<Vec<RoadSample>> {
    if spline.points.len() < 2 {
        return None;
    }
    let mut samples = Vec::new();
    for segment in 0..spline.points.len() - 1 {
        let p0 = spline.points[segment.saturating_sub(1)];
        let p1 = spline.points[segment];
        let p2 = spline.points[segment + 1];
        let p3 = spline.points[(segment + 2).min(spline.points.len() - 1)];
        let steps = (p1.distance(p2) / ROUTE_SAMPLE_SPACING).ceil().max(1.0) as usize;
        if steps > MAX_ROUTE_SAMPLES || samples.len().saturating_add(steps + 1) > MAX_ROUTE_SAMPLES
        {
            return None;
        }
        for step in 0..=steps {
            if segment > 0 && step == 0 {
                continue;
            }
            let t = step as f64 / steps as f64;
            let position = 0.5
                * ((2.0 * p1)
                    + (-p0 + p2) * t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
                    + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t * t * t);
            if samples
                .last()
                .is_none_or(|last: &RoadSample| last.position.distance_squared(position) > 1e-8)
            {
                let distance = samples.last().map_or(0.0, |last: &RoadSample| {
                    last.distance + last.position.distance(position)
                });
                samples.push(RoadSample { position, distance });
            }
        }
    }
    Some(samples)
}

/// A sampled regional road spoke for traffic routing. Points run from the
/// region edge into its hub and use the same seed-derived spline as rendering.
#[derive(Clone, Debug)]
pub(crate) struct TrafficRoadSpoke {
    pub(crate) region_x: i64,
    pub(crate) region_z: i64,
    pub(crate) side: usize,
    pub(crate) width: f32,
    pub(crate) points: Vec<DVec2>,
}

pub(crate) fn traffic_region_size(road_types: &RoadTypes) -> Option<f64> {
    road_types
        .get("country")
        .map(|road_type| f64::from(road_type.region_chunks) * CHUNK_SIZE_METRES)
}

pub(crate) fn traffic_road_spokes(
    world: &GeneratedWorld,
    road_types: &RoadTypes,
    region_x: i64,
    region_z: i64,
) -> Vec<TrafficRoadSpoke> {
    let road_type = road_types.for_region(world.seed(), region_x, region_z);
    generate_region_splines(
        world,
        RegionCoord {
            x: region_x,
            z: region_z,
        },
        road_type,
    )
    .into_iter()
    .filter_map(|spline| {
        Some(TrafficRoadSpoke {
            region_x,
            region_z,
            side: spline.side,
            width: road_type.width,
            points: sample_spline(&spline)?
                .into_iter()
                .map(|sample| sample.position)
                .collect(),
        })
    })
    .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoadsideDepotCandidate {
    pub(crate) position: DVec2,
    pub(crate) yaw: f32,
    pub(crate) road_edge_distance_m: f32,
}

/// Make stable roadside site candidates from the same generated splines used
/// to render roads, with room for callers to reject rough terrain.
pub(crate) fn roadside_depot_candidates(
    world: &GeneratedWorld,
    road_type: &RoadType,
    region_x: i64,
    region_z: i64,
) -> Vec<RoadsideDepotCandidate> {
    const REGION_CHANCE: f64 = 0.35;
    const ATTEMPTS: usize = 16;
    const MIN_EDGE_DISTANCE_M: f64 = 12.0;
    const MAX_EDGE_DISTANCE_M: f64 = 44.0;

    let region_hash = depot_region_hash(world.seed(), road_type, region_x, region_z);
    if depot_hash_unit(region_hash, 0) >= REGION_CHANCE {
        return Vec::new();
    }

    let splines = generate_region_splines(
        world,
        RegionCoord {
            x: region_x,
            z: region_z,
        },
        road_type,
    );
    let routes = splines
        .iter()
        .filter_map(sample_spline)
        .filter(|samples| samples.len() > 1)
        .collect::<Vec<_>>();
    if routes.is_empty() {
        return Vec::new();
    }

    let mut candidates = Vec::with_capacity(ATTEMPTS);
    for attempt in 0..ATTEMPTS {
        let salt = attempt as u64;
        let route_index = (depot_mix64(region_hash ^ salt.wrapping_mul(0x9e37_79b9_7f4a_7c15))
            as usize)
            % routes.len();
        let samples = &routes[route_index];
        let Some(last) = samples.last() else {
            continue;
        };
        if last.distance <= f64::EPSILON {
            continue;
        }
        let target_distance = depot_hash_unit(region_hash, salt + 1) * last.distance;
        let end_index = samples
            .partition_point(|sample| sample.distance < target_distance)
            .clamp(1, samples.len() - 1);
        let start = samples[end_index - 1];
        let end = samples[end_index];
        let segment_length = end.distance - start.distance;
        if segment_length <= f64::EPSILON {
            continue;
        }
        let amount = (target_distance - start.distance) / segment_length;
        let road_position = start.position.lerp(end.position, amount);
        let tangent = (end.position - start.position).normalize_or_zero();
        if tangent == DVec2::ZERO {
            continue;
        }
        let side = if depot_hash_unit(region_hash, salt + 2) < 0.5 {
            -1.0
        } else {
            1.0
        };
        let normal = DVec2::new(-tangent.y, tangent.x) * side;
        let edge_distance = MIN_EDGE_DISTANCE_M
            + depot_hash_unit(region_hash, salt + 3) * (MAX_EDGE_DISTANCE_M - MIN_EDGE_DISTANCE_M);
        let position = road_position + normal * (f64::from(road_type.width) * 0.5 + edge_distance);
        let toward_road = -normal;
        candidates.push(RoadsideDepotCandidate {
            position,
            yaw: toward_road.x.atan2(toward_road.y) as f32,
            road_edge_distance_m: edge_distance as f32,
        });
    }
    candidates
}

fn depot_region_hash(seed: u32, road_type: &RoadType, region_x: i64, region_z: i64) -> u64 {
    let mut hash = u64::from(seed)
        ^ (region_x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (region_z as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    for byte in road_type.id.bytes() {
        hash = depot_mix64(hash ^ u64::from(byte));
    }
    depot_mix64(hash)
}

fn depot_hash_unit(hash: u64, salt: u64) -> f64 {
    let bits = depot_mix64(hash ^ salt.wrapping_mul(0x94d0_49bb_1331_11eb)) >> 11;
    bits as f64 / (1_u64 << 53) as f64
}

fn depot_mix64(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

#[derive(Clone, Copy)]
struct RibbonVertex {
    position: DVec2,
    distance: f64,
    across: f64,
    alpha: f64,
}

impl RibbonVertex {
    fn interpolate(self, other: Self, amount: f64) -> Self {
        Self {
            position: self.position.lerp(other.position, amount),
            distance: self.distance + (other.distance - self.distance) * amount,
            across: self.across + (other.across - self.across) * amount,
            alpha: self.alpha + (other.alpha - self.alpha) * amount,
        }
    }
}

fn clip_polygon(
    mut polygon: Vec<RibbonVertex>,
    axis: usize,
    boundary: f64,
    keep_greater: bool,
) -> Vec<RibbonVertex> {
    if polygon.is_empty() {
        return polygon;
    }
    let coordinate = |vertex: RibbonVertex| {
        if axis == 0 {
            vertex.position.x
        } else {
            vertex.position.y
        }
    };
    let inside = |vertex: RibbonVertex| {
        if keep_greater {
            coordinate(vertex) >= boundary
        } else {
            coordinate(vertex) <= boundary
        }
    };
    let input = std::mem::take(&mut polygon);
    let mut previous = *input.last().unwrap();
    for current in input {
        let previous_inside = inside(previous);
        let current_inside = inside(current);
        if previous_inside != current_inside {
            let denominator = coordinate(current) - coordinate(previous);
            if denominator.abs() > f64::EPSILON {
                let amount = (boundary - coordinate(previous)) / denominator;
                polygon.push(previous.interpolate(current, amount));
            }
        }
        if current_inside {
            polygon.push(current);
        }
        previous = current;
    }
    polygon
}

fn clip_triangle_to_chunk(
    triangle: [RibbonVertex; 3],
    min: DVec2,
    max: DVec2,
) -> Vec<RibbonVertex> {
    let polygon = triangle.to_vec();
    let polygon = clip_polygon(polygon, 0, min.x, true);
    let polygon = clip_polygon(polygon, 0, max.x, false);
    let polygon = clip_polygon(polygon, 1, min.y, true);
    clip_polygon(polygon, 1, max.y, false)
}

fn clip_polygon_to_diagonal(
    polygon: Vec<RibbonVertex>,
    boundary: f64,
    keep_greater: bool,
) -> Vec<RibbonVertex> {
    if polygon.is_empty() {
        return polygon;
    }
    let signed_distance = |vertex: RibbonVertex| vertex.position.x + vertex.position.y - boundary;
    let inside = |vertex: RibbonVertex| {
        let distance = signed_distance(vertex);
        if keep_greater {
            distance >= 0.0
        } else {
            distance <= 0.0
        }
    };
    let input = polygon;
    let mut output = Vec::new();
    let mut previous = *input.last().unwrap();
    for current in input {
        let previous_inside = inside(previous);
        let current_inside = inside(current);
        if previous_inside != current_inside {
            let previous_distance = signed_distance(previous);
            let current_distance = signed_distance(current);
            let amount = previous_distance / (previous_distance - current_distance);
            output.push(previous.interpolate(current, amount));
        }
        if current_inside {
            output.push(current);
        }
        previous = current;
    }
    output
}

#[derive(Default)]
struct RoadMeshBuffers {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

impl RoadMeshBuffers {
    fn append_surface_polygon(
        &mut self,
        polygon: &[RibbonVertex],
        chunk: &WorldChunk,
        origin_x: f64,
        origin_z: f64,
        texture_repeat: f32,
    ) -> Result<(), String> {
        if polygon.len() < 3 {
            return Ok(());
        }
        for fan_index in 1..polygon.len() - 1 {
            for vertex in [polygon[0], polygon[fan_index], polygon[fan_index + 1]] {
                let local_x = vertex.position.x - origin_x;
                let local_z = vertex.position.y - origin_z;
                let height = chunk.sample_render_surface(local_x, local_z)?;
                let epsilon = 2.0;
                let left = chunk.sample_render_surface(
                    (local_x - epsilon).clamp(0.0, CHUNK_SIZE_METRES),
                    local_z,
                )?;
                let right = chunk.sample_render_surface(
                    (local_x + epsilon).clamp(0.0, CHUNK_SIZE_METRES),
                    local_z,
                )?;
                let south = chunk.sample_render_surface(
                    local_x,
                    (local_z - epsilon).clamp(0.0, CHUNK_SIZE_METRES),
                )?;
                let north = chunk.sample_render_surface(
                    local_x,
                    (local_z + epsilon).clamp(0.0, CHUNK_SIZE_METRES),
                )?;
                let normal =
                    Vec3::new(left - right, 2.0 * epsilon as f32, south - north).normalize();
                self.positions.push([
                    local_x as f32 - CHUNK_SIZE_METRES as f32 * 0.5,
                    height + ROAD_SURFACE_OFFSET,
                    local_z as f32 - CHUNK_SIZE_METRES as f32 * 0.5,
                ]);
                self.normals.push(normal.to_array());
                self.uvs.push([
                    vertex.across as f32,
                    (vertex.distance / f64::from(texture_repeat)) as f32,
                ]);
                self.colors.push([1.0, 1.0, 1.0, vertex.alpha as f32]);
                self.indices.push((self.positions.len() - 1) as u32);
            }
        }
        Ok(())
    }

    fn into_mesh(self) -> Option<Mesh> {
        if self.indices.is_empty() {
            return None;
        }
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors);
        mesh.insert_indices(bevy::mesh::Indices::U32(self.indices));
        Some(mesh)
    }
}

struct RoadMeshBuilder<'a> {
    chunk: &'a WorldChunk,
    origin_x: f64,
    origin_z: f64,
    min: DVec2,
    max: DVec2,
    surface_resolution: usize,
    surface_spacing: f64,
}

impl RoadMeshBuilder<'_> {
    fn append_triangle(
        &self,
        buffers: &mut RoadMeshBuffers,
        triangle: [RibbonVertex; 3],
        texture_repeat: f32,
    ) -> Result<(), String> {
        let polygon = clip_triangle_to_chunk(triangle, self.min, self.max);
        if polygon.len() < 3 {
            return Ok(());
        }
        let min_x = polygon
            .iter()
            .map(|vertex| vertex.position.x)
            .fold(f64::INFINITY, f64::min);
        let max_x = polygon
            .iter()
            .map(|vertex| vertex.position.x)
            .fold(f64::NEG_INFINITY, f64::max);
        let min_z = polygon
            .iter()
            .map(|vertex| vertex.position.y)
            .fold(f64::INFINITY, f64::min);
        let max_z = polygon
            .iter()
            .map(|vertex| vertex.position.y)
            .fold(f64::NEG_INFINITY, f64::max);
        let min_cell_x = (((min_x - self.origin_x) / self.surface_spacing).floor() as usize)
            .min(self.surface_resolution - 1);
        let max_cell_x = (((max_x - self.origin_x) / self.surface_spacing).floor() as usize)
            .min(self.surface_resolution - 1);
        let min_cell_z = (((min_z - self.origin_z) / self.surface_spacing).floor() as usize)
            .min(self.surface_resolution - 1);
        let max_cell_z = (((max_z - self.origin_z) / self.surface_spacing).floor() as usize)
            .min(self.surface_resolution - 1);
        for cell_z in min_cell_z..=max_cell_z {
            for cell_x in min_cell_x..=max_cell_x {
                let cell_min_x = self.origin_x + cell_x as f64 * self.surface_spacing;
                let cell_min_z = self.origin_z + cell_z as f64 * self.surface_spacing;
                let cell_max_x = cell_min_x + self.surface_spacing;
                let cell_max_z = cell_min_z + self.surface_spacing;
                let cell_polygon = clip_polygon(polygon.clone(), 0, cell_min_x, true);
                let cell_polygon = clip_polygon(cell_polygon, 0, cell_max_x, false);
                let cell_polygon = clip_polygon(cell_polygon, 1, cell_min_z, true);
                let cell_polygon = clip_polygon(cell_polygon, 1, cell_max_z, false);
                let diagonal = cell_min_x + cell_min_z + self.surface_spacing;
                let first_triangle =
                    clip_polygon_to_diagonal(cell_polygon.clone(), diagonal, false);
                buffers.append_surface_polygon(
                    &first_triangle,
                    self.chunk,
                    self.origin_x,
                    self.origin_z,
                    texture_repeat,
                )?;
                let second_triangle = clip_polygon_to_diagonal(cell_polygon, diagonal, true);
                buffers.append_surface_polygon(
                    &second_triangle,
                    self.chunk,
                    self.origin_x,
                    self.origin_z,
                    texture_repeat,
                )?;
            }
        }
        Ok(())
    }
}

fn build_chunk_meshes(
    chunk: &WorldChunk,
    splines: &[RoadSpline],
    road_type: &RoadType,
) -> Result<(Option<Mesh>, Option<Mesh>), String> {
    chunk.validate()?;
    let (origin_x, origin_z) = chunk.coord.world_origin_metres();
    let min = DVec2::new(origin_x, origin_z);
    let max = min + DVec2::splat(CHUNK_SIZE_METRES);
    let surface_resolution = chunk
        .resolution
        .min(crate::terrain::mesh::MAX_WORLD_MESH_RESOLUTION);
    let surface_spacing = CHUNK_SIZE_METRES / f64::from(surface_resolution);
    let builder = RoadMeshBuilder {
        chunk,
        origin_x,
        origin_z,
        min,
        max,
        surface_resolution: surface_resolution as usize,
        surface_spacing,
    };
    let mut road_buffers = RoadMeshBuffers::default();
    let mut shoulder_buffers = RoadMeshBuffers::default();
    for spline in splines {
        let Some(samples) = sample_spline(spline) else {
            continue;
        };
        let half_width = f64::from(road_type.width) * 0.5;
        let shoulder_width = f64::from(road_type.shoulder_width);
        for index in 0..samples.len().saturating_sub(1) {
            let start = samples[index];
            let end = samples[index + 1];
            let segment_margin = half_width + shoulder_width;
            let segment_min = start.position.min(end.position) - DVec2::splat(segment_margin);
            let segment_max = start.position.max(end.position) + DVec2::splat(segment_margin);
            if segment_max.x < min.x
                || segment_min.x > max.x
                || segment_max.y < min.y
                || segment_min.y > max.y
            {
                continue;
            }
            let tangent = (end.position - start.position).normalize_or_zero();
            if tangent == DVec2::ZERO {
                continue;
            }
            let side = DVec2::new(tangent.y, -tangent.x);
            let left_start = RibbonVertex {
                position: start.position + side * half_width,
                distance: start.distance,
                across: 0.0,
                alpha: 1.0,
            };
            let right_start = RibbonVertex {
                position: start.position - side * half_width,
                distance: start.distance,
                across: 1.0,
                alpha: 1.0,
            };
            let left_end = RibbonVertex {
                position: end.position + side * half_width,
                distance: end.distance,
                across: 0.0,
                alpha: 1.0,
            };
            let right_end = RibbonVertex {
                position: end.position - side * half_width,
                distance: end.distance,
                across: 1.0,
                alpha: 1.0,
            };
            for triangle in [
                [left_start, right_start, right_end],
                [left_start, right_end, left_end],
            ] {
                builder.append_triangle(&mut road_buffers, triangle, road_type.texture_repeat)?;
            }

            if shoulder_width > 0.0 {
                let fade_start = shoulder_width - f64::from(road_type.shoulder_blend_width);
                let scale = f64::from(road_type.shoulder_texture_repeat);
                for side_sign in [-1.0, 1.0] {
                    let strip = ShoulderStrip {
                        start,
                        end,
                        side,
                        side_sign,
                        half_width,
                    };
                    for band in [
                        ShoulderBand {
                            inner: ShoulderEdge {
                                offset: 0.0,
                                across: 0.0,
                                alpha: 1.0,
                            },
                            outer: ShoulderEdge {
                                offset: fade_start,
                                across: fade_start / scale,
                                alpha: 1.0,
                            },
                        },
                        ShoulderBand {
                            inner: ShoulderEdge {
                                offset: fade_start,
                                across: fade_start / scale,
                                alpha: 1.0,
                            },
                            outer: ShoulderEdge {
                                offset: shoulder_width,
                                across: shoulder_width / scale,
                                alpha: 0.0,
                            },
                        },
                    ] {
                        if band.outer.offset - band.inner.offset <= f64::EPSILON {
                            continue;
                        }
                        append_shoulder_band(
                            &builder,
                            &mut shoulder_buffers,
                            strip,
                            band,
                            road_type.shoulder_texture_repeat,
                        )?;
                    }
                }
            }
        }
        for index in 1..samples.len().saturating_sub(1) {
            append_corner_join(
                &builder,
                &mut road_buffers,
                &mut shoulder_buffers,
                samples[index - 1],
                samples[index],
                samples[index + 1],
                road_type,
            )?;
        }
    }
    Ok((road_buffers.into_mesh(), shoulder_buffers.into_mesh()))
}

#[derive(Clone, Copy)]
struct ShoulderStrip {
    start: RoadSample,
    end: RoadSample,
    side: DVec2,
    side_sign: f64,
    half_width: f64,
}

#[derive(Clone, Copy)]
struct ShoulderEdge {
    offset: f64,
    across: f64,
    alpha: f64,
}

#[derive(Clone, Copy)]
struct ShoulderBand {
    inner: ShoulderEdge,
    outer: ShoulderEdge,
}

fn append_shoulder_band(
    builder: &RoadMeshBuilder<'_>,
    buffers: &mut RoadMeshBuffers,
    strip: ShoulderStrip,
    band: ShoulderBand,
    texture_repeat: f32,
) -> Result<(), String> {
    let vertex = |sample: RoadSample, edge: ShoulderEdge| RibbonVertex {
        position: sample.position + strip.side * (strip.half_width + edge.offset) * strip.side_sign,
        distance: sample.distance,
        across: edge.across,
        alpha: edge.alpha,
    };
    let inner_start = vertex(strip.start, band.inner);
    let outer_start = vertex(strip.start, band.outer);
    let inner_end = vertex(strip.end, band.inner);
    let outer_end = vertex(strip.end, band.outer);
    let triangles = if strip.side_sign > 0.0 {
        [
            [outer_start, inner_start, inner_end],
            [outer_start, inner_end, outer_end],
        ]
    } else {
        [
            [inner_start, outer_start, outer_end],
            [inner_start, outer_end, inner_end],
        ]
    };
    for triangle in triangles {
        builder.append_triangle(buffers, triangle, texture_repeat)?;
    }
    Ok(())
}

fn append_corner_join(
    builder: &RoadMeshBuilder<'_>,
    road_buffers: &mut RoadMeshBuffers,
    shoulder_buffers: &mut RoadMeshBuffers,
    before: RoadSample,
    corner: RoadSample,
    after: RoadSample,
    road_type: &RoadType,
) -> Result<(), String> {
    let incoming = (corner.position - before.position).normalize_or_zero();
    let outgoing = (after.position - corner.position).normalize_or_zero();
    let turn = incoming.perp_dot(outgoing);
    if incoming == DVec2::ZERO || outgoing == DVec2::ZERO || turn.abs() < 1e-5 {
        return Ok(());
    }

    let turn_side = turn.signum();
    let incoming_side = DVec2::new(incoming.y, -incoming.x);
    let outgoing_side = DVec2::new(outgoing.y, -outgoing.x);
    let half_width = f64::from(road_type.width) * 0.5;
    let (outer_incoming, outer_outgoing, across) = if turn_side > 0.0 {
        (incoming_side, outgoing_side, 0.0)
    } else {
        (-incoming_side, -outgoing_side, 1.0)
    };
    let road_center = RibbonVertex {
        position: corner.position,
        distance: corner.distance,
        across: 0.5,
        alpha: 1.0,
    };
    let road_incoming = RibbonVertex {
        position: corner.position + outer_incoming * half_width,
        distance: corner.distance,
        across,
        alpha: 1.0,
    };
    let road_outgoing = RibbonVertex {
        position: corner.position + outer_outgoing * half_width,
        distance: corner.distance,
        across,
        alpha: 1.0,
    };
    let road_triangle = if turn_side > 0.0 {
        [road_center, road_outgoing, road_incoming]
    } else {
        [road_center, road_incoming, road_outgoing]
    };
    builder.append_triangle(road_buffers, road_triangle, road_type.texture_repeat)?;

    let shoulder_width = f64::from(road_type.shoulder_width);
    if shoulder_width <= 0.0 {
        return Ok(());
    }
    let fade_start = shoulder_width - f64::from(road_type.shoulder_blend_width);
    let repeat = f64::from(road_type.shoulder_texture_repeat);
    for band in [
        ShoulderBand {
            inner: ShoulderEdge {
                offset: 0.0,
                across: 0.0,
                alpha: 1.0,
            },
            outer: ShoulderEdge {
                offset: fade_start,
                across: fade_start / repeat,
                alpha: 1.0,
            },
        },
        ShoulderBand {
            inner: ShoulderEdge {
                offset: fade_start,
                across: fade_start / repeat,
                alpha: 1.0,
            },
            outer: ShoulderEdge {
                offset: shoulder_width,
                across: shoulder_width / repeat,
                alpha: 0.0,
            },
        },
    ] {
        if band.outer.offset - band.inner.offset <= f64::EPSILON {
            continue;
        }
        let edge_vertex = |side: DVec2, edge: ShoulderEdge| RibbonVertex {
            position: corner.position + side * (half_width + edge.offset),
            distance: corner.distance,
            across: edge.across,
            alpha: edge.alpha,
        };
        let inner_incoming = edge_vertex(outer_incoming, band.inner);
        let outer_incoming = edge_vertex(outer_incoming, band.outer);
        let inner_outgoing = edge_vertex(outer_outgoing, band.inner);
        let outer_outgoing = edge_vertex(outer_outgoing, band.outer);
        let triangles = if turn_side > 0.0 {
            [
                [outer_incoming, inner_incoming, inner_outgoing],
                [outer_incoming, inner_outgoing, outer_outgoing],
            ]
        } else {
            [
                [inner_incoming, outer_incoming, outer_outgoing],
                [inner_incoming, outer_outgoing, inner_outgoing],
            ]
        };
        for triangle in triangles {
            builder.append_triangle(
                shoulder_buffers,
                triangle,
                road_type.shoulder_texture_repeat,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::mesh::VertexAttributeValues;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_world(seed: u32) -> GeneratedWorld {
        let xml = format!(
            r#"<world version="4" seed="{seed}" resolution="16" height_scale="1800" continent_wavelength="120000" mountain_wavelength="18000" detail_wavelength="2500" biome_wavelength="16000" surface_detail_wavelength="420" surface_detail_amplitude="36" />"#
        );
        GeneratedWorld::parse(&xml).unwrap()
    }

    fn country_type() -> RoadType {
        RoadTypes::fallback().get("country").unwrap().clone()
    }

    fn mesh_contains_xz(mesh: &Mesh, point: DVec2) -> bool {
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        positions.chunks_exact(3).any(|triangle| {
            let a = DVec2::new(f64::from(triangle[0][0]), f64::from(triangle[0][2]));
            let b = DVec2::new(f64::from(triangle[1][0]), f64::from(triangle[1][2]));
            let c = DVec2::new(f64::from(triangle[2][0]), f64::from(triangle[2][2]));
            let ab = (b - a).perp_dot(point - a);
            let bc = (c - b).perp_dot(point - b);
            let ca = (a - c).perp_dot(point - c);
            (ab >= -1e-5 && bc >= -1e-5 && ca >= -1e-5) || (ab <= 1e-5 && bc <= 1e-5 && ca <= 1e-5)
        })
    }

    #[test]
    fn road_definitions_are_copied_once_and_then_world_local() {
        let directory = std::env::temp_dir().join(format!(
            "mtt-road-types-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let (initial, warnings) = RoadTypes::open(&directory);
        assert!(warnings.is_empty());
        assert_eq!(initial.get("country").unwrap().width, 5.5);
        assert_eq!(initial.get("paved_country").unwrap().width, 5.775);
        let path = directory.join("roads.xml");
        let local = fs::read_to_string(&path)
            .unwrap()
            .replace("width=\"5.5\"", "width=\"7\"");
        fs::write(&path, local).unwrap();
        let (reopened, warnings) = RoadTypes::open(&directory);
        assert!(warnings.is_empty());
        assert_eq!(reopened.get("country").unwrap().width, 7.0);
        assert_eq!(reopened.get("paved_country").unwrap().width, 5.775);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn legacy_country_profile_gets_a_matching_paved_profile() {
        let xml = r#"<road_types version="1">
            <road_type id="country" width="7" region_chunks="4" path_spacing="100"
                maximum_grade="0.12" roughness_weight="8" texture_repeat="8"
                texture="country.png" />
        </road_types>"#;
        let (road_types, warnings) = RoadTypes::parse(xml);
        assert!(warnings.is_empty());
        let country = road_types.get("country").unwrap();
        let paved_country = road_types.get("paved_country").unwrap();
        assert!((paved_country.width - 7.35).abs() < 1e-5);
        assert_eq!(paved_country.region_chunks, country.region_chunks);
        assert_eq!(paved_country.path_spacing, country.path_spacing);
        assert_eq!(country.shoulder_width, DEFAULT_SHOULDER_WIDTH);
        assert_eq!(
            country.shoulder_texture,
            DEFAULT_SHOULDER_TEXTURE.to_string()
        );
        assert_eq!(paved_country.shoulder_width, country.shoulder_width);
    }

    #[test]
    fn road_profiles_can_configure_shoulder_width_fade_and_texture() {
        let xml = r#"<road_types version="1">
            <road_type id="country" width="7" region_chunks="4" path_spacing="100"
                maximum_grade="0.12" roughness_weight="8" texture_repeat="8"
                texture="country.png" shoulder_width="2.0" shoulder_blend_width="0.5"
                shoulder_texture_repeat="4" shoulder_texture="shoulder.png" />
        </road_types>"#;
        let (road_types, warnings) = RoadTypes::parse(xml);

        assert!(warnings.is_empty());
        let country = road_types.get("country").unwrap();
        assert_eq!(country.shoulder_width, 2.0);
        assert_eq!(country.shoulder_blend_width, 0.5);
        assert_eq!(country.shoulder_texture_repeat, 4.0);
        assert_eq!(country.shoulder_texture, "shoulder.png");
    }

    #[test]
    fn road_profiles_are_validated_and_keep_the_country_fallback() {
        let xml = r#"<road_types version="1">
            <road_type id="country" width="5.5" region_chunks="4" path_spacing="100"
                maximum_grade="0.12" roughness_weight="8" texture_repeat="8"
                texture="3D/textures/Dirt/Dirt_05-512x512.png" />
            <road_type id="bad" width="0" region_chunks="4" path_spacing="100"
                maximum_grade="0.12" roughness_weight="8" texture_repeat="8" texture="x" />
            <road_type id="wide_shoulder" width="5.5" region_chunks="4" path_spacing="100"
                maximum_grade="0.12" roughness_weight="8" texture_repeat="8" texture="x"
                shoulder_width="9" />
        </road_types>"#;
        let (profiles, warnings) = RoadTypes::parse(xml);
        assert!(profiles.get("country").is_some());
        assert!(profiles.get("paved_country").is_some());
        assert!(profiles.get("bad").is_none());
        assert!(profiles.get("wide_shoulder").is_none());
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn connected_regions_choose_a_stable_weighted_road_type() {
        let road_types = RoadTypes::fallback();
        let mut selected = 0;
        for z in 0..256 {
            for x in 0..256 {
                if road_types.for_region(1337, x, z).id == "paved_country" {
                    selected += 1;
                }
            }
        }
        assert!((15_000..=18_000).contains(&selected));
        assert_eq!(
            road_types.for_region(1337, -4, 7).id,
            road_types.for_region(1337, -4, 7).id
        );
    }

    #[test]
    fn route_finds_a_gentler_way_around_a_steep_ridge() {
        let side = 9;
        let heights = (0..side * side)
            .map(|index| {
                let x = index % side;
                let z = index / side;
                if (3..=5).contains(&x) && (2..=6).contains(&z) {
                    30.0
                } else {
                    0.0
                }
            })
            .collect::<Vec<_>>();
        let path = find_route(
            &heights,
            side,
            4 * side,
            4 * side + 8,
            RouteSettings {
                spacing: 100.0,
                preferred_grade: 0.12,
                roughness_weight: 8.0,
            },
        )
        .unwrap();
        assert!(
            path.iter()
                .all(|index| !(3..=5).contains(&(index % side))
                    || !(2..=6).contains(&(index / side)))
        );
    }

    #[test]
    fn adjacent_road_regions_share_exact_boundary_anchor_points() {
        let world = test_world(1337);
        let road_types = RoadTypes::fallback();
        let region_size = f64::from(country_type().region_chunks) * CHUNK_SIZE_METRES;
        let (left_region, right_region) = (-20..20)
            .find_map(|x| {
                let left_region = RegionCoord { x, z: 3 };
                let right_region = RegionCoord { x: x + 1, z: 3 };
                (road_types
                    .for_region(world.seed(), left_region.x, left_region.z)
                    .id
                    != road_types
                        .for_region(world.seed(), right_region.x, right_region.z)
                        .id)
                    .then_some((left_region, right_region))
            })
            .unwrap();
        let left_type = road_types.for_region(world.seed(), left_region.x, left_region.z);
        let right_type = road_types.for_region(world.seed(), right_region.x, right_region.z);
        let left = generate_region_splines(&world, left_region, left_type);
        let right = generate_region_splines(&world, right_region, right_type);
        let anchor = DVec2::new(
            (left_region.x + 1) as f64 * region_size,
            (left_region.z as f64 + 0.5) * region_size,
        );
        let left_edge = left
            .iter()
            .find(|spline| spline.points.first() == Some(&anchor))
            .unwrap();
        let right_edge = right
            .iter()
            .find(|spline| spline.points.first() == Some(&anchor))
            .unwrap();
        assert_eq!(left_edge.points.first(), right_edge.points.first());
    }

    #[test]
    fn traffic_spokes_reuse_stable_seeded_road_splines() {
        let world = test_world(1337);
        let road_types = RoadTypes::fallback();
        let first = traffic_road_spokes(&world, &road_types, 0, 0);
        let second = traffic_road_spokes(&world, &road_types, 0, 0);

        assert_eq!(first.len(), 4);
        assert_eq!(
            first
                .iter()
                .map(|spoke| (spoke.side, spoke.points.clone()))
                .collect::<Vec<_>>(),
            second
                .iter()
                .map(|spoke| (spoke.side, spoke.points.clone()))
                .collect::<Vec<_>>()
        );
        assert!(first.iter().all(|spoke| spoke.points.len() > 2));
    }

    #[test]
    fn roadside_depot_candidates_are_seeded_and_stay_near_road_edges() {
        let world = test_world(1337);
        let road_type = country_type();
        let mut site = None;
        for region_z in -4..=4 {
            for region_x in -4..=4 {
                let candidates = roadside_depot_candidates(&world, &road_type, region_x, region_z);
                if !candidates.is_empty() {
                    site = Some((region_x, region_z, candidates));
                    break;
                }
            }
            if site.is_some() {
                break;
            }
        }
        let (region_x, region_z, candidates) =
            site.expect("the test world should produce roadside depot sites");
        assert_eq!(
            candidates,
            roadside_depot_candidates(&world, &road_type, region_x, region_z)
        );
        assert!(
            candidates
                .iter()
                .all(|candidate| (12.0..=44.0).contains(&candidate.road_edge_distance_m))
        );
    }

    #[test]
    fn chunk_road_mesh_is_clipped_and_follows_its_saved_terrain() {
        let world = test_world(1337);
        let coord = ChunkCoord::new(1, 1);
        let mut chunk = WorldChunk::blank(coord, 4).unwrap();
        chunk.heights.fill(25.0);
        let region = generate_region_splines(&world, RegionCoord { x: 0, z: 0 }, &country_type());
        let mesh = build_chunk_meshes(&chunk, &region, &country_type())
            .unwrap()
            .0
            .unwrap();
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        assert!(!positions.is_empty());
        for position in positions {
            assert!((-500.0..=500.0).contains(&position[0]));
            assert!((25.0..=25.0 + ROAD_SURFACE_OFFSET + 1e-5).contains(&position[1]));
            assert!((-500.0..=500.0).contains(&position[2]));
        }
    }

    #[test]
    fn road_mesh_triangles_match_the_rendered_terrain_surface() {
        let road_type = country_type();
        let spline = RoadSpline {
            side: 0,
            points: vec![DVec2::new(420.0, 420.0), DVec2::new(580.0, 580.0)],
        };
        let mut chunk = WorldChunk::blank(ChunkCoord::new(0, 0), 4).unwrap();
        chunk.heights = vec![
            0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 0.0, 8.0, 0.0, 0.0, 0.0, 0.0, 0.0, 12.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ];
        let mesh = build_chunk_meshes(&chunk, &[spline], &road_type)
            .unwrap()
            .0
            .unwrap();
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        for triangle in positions.chunks_exact(3) {
            let centroid_x = triangle.iter().map(|position| position[0]).sum::<f32>() / 3.0;
            let centroid_z = triangle.iter().map(|position| position[2]).sum::<f32>() / 3.0;
            let centroid_height = triangle.iter().map(|position| position[1]).sum::<f32>() / 3.0
                - ROAD_SURFACE_OFFSET;
            let terrain_height = chunk
                .sample_render_surface(
                    f64::from(centroid_x + CHUNK_SIZE_METRES as f32 * 0.5),
                    f64::from(centroid_z + CHUNK_SIZE_METRES as f32 * 0.5),
                )
                .unwrap();
            assert!((centroid_height - terrain_height).abs() < 1e-4);
        }
    }

    #[test]
    fn sharp_corner_joins_cover_road_and_shoulder_wedges_in_both_directions() {
        let chunk = WorldChunk::blank(ChunkCoord::new(0, 0), 4).unwrap();
        let road_type = country_type();
        let origin = DVec2::splat(500.0);
        for (turn_side, outer) in [(1.0, DVec2::new(1.0, -1.0)), (-1.0, DVec2::new(1.0, 1.0))] {
            let incoming = DVec2::X;
            let outgoing = DVec2::new(0.0, turn_side);
            let before = RoadSample {
                position: origin - incoming * 100.0,
                distance: 0.0,
            };
            let corner = RoadSample {
                position: origin,
                distance: 100.0,
            };
            let after = RoadSample {
                position: origin + outgoing * 100.0,
                distance: 200.0,
            };
            let builder = RoadMeshBuilder {
                chunk: &chunk,
                origin_x: 0.0,
                origin_z: 0.0,
                min: DVec2::ZERO,
                max: DVec2::splat(CHUNK_SIZE_METRES),
                surface_resolution: 4,
                surface_spacing: CHUNK_SIZE_METRES / 4.0,
            };
            let mut road_buffers = RoadMeshBuffers::default();
            let mut shoulder_buffers = RoadMeshBuffers::default();
            append_corner_join(
                &builder,
                &mut road_buffers,
                &mut shoulder_buffers,
                before,
                corner,
                after,
                &road_type,
            )
            .unwrap();

            let road_mesh = road_buffers.into_mesh().unwrap();
            let shoulder_mesh = shoulder_buffers.into_mesh().unwrap();
            let outer_road_point = origin + outer * (f64::from(road_type.width) * 0.2);
            let outer_shoulder_point =
                origin + outer * ((f64::from(road_type.width) * 0.5 + 0.5) * 0.5);
            assert!(mesh_contains_xz(&road_mesh, outer_road_point - origin));
            assert!(mesh_contains_xz(
                &shoulder_mesh,
                outer_shoulder_point - origin
            ));
        }
    }

    #[test]
    fn road_ribbon_vertices_match_on_adjacent_chunk_edges() {
        let road_type = country_type();
        let spline = RoadSpline {
            side: 0,
            points: vec![DVec2::new(-10.0, 500.0), DVec2::new(10.0, 500.0)],
        };
        let west = WorldChunk::blank(ChunkCoord::new(-1, 0), 4).unwrap();
        let east = WorldChunk::blank(ChunkCoord::new(0, 0), 4).unwrap();
        let west_mesh = build_chunk_meshes(&west, std::slice::from_ref(&spline), &road_type)
            .unwrap()
            .0
            .unwrap();
        let east_mesh = build_chunk_meshes(&east, std::slice::from_ref(&spline), &road_type)
            .unwrap()
            .0
            .unwrap();
        let edge_coordinates = |mesh: &Mesh, edge_x: f32| {
            let mut coordinates = mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap()
                .iter()
                .filter(|position| (position[0] - edge_x).abs() < 1e-5)
                .map(|position| position[2])
                .collect::<Vec<_>>();
            coordinates.sort_by(f32::total_cmp);
            coordinates.dedup_by(|left, right| (*left - *right).abs() < 1e-5);
            coordinates
        };
        let west_edge = edge_coordinates(&west_mesh, 500.0);
        let east_edge = edge_coordinates(&east_mesh, -500.0);
        assert_eq!(west_edge.len(), east_edge.len());
        for (west, east) in west_edge.iter().zip(east_edge) {
            assert!((west - east).abs() < 1e-5);
        }
    }

    #[test]
    fn shoulder_mesh_adds_configured_width_and_fades_into_terrain() {
        let mut road_type = country_type();
        road_type.shoulder_width = 1.5;
        road_type.shoulder_blend_width = 0.5;
        let spline = RoadSpline {
            side: 0,
            points: vec![DVec2::new(420.0, 500.0), DVec2::new(580.0, 500.0)],
        };
        let chunk = WorldChunk::blank(ChunkCoord::new(0, 0), 4).unwrap();
        let (road, shoulder) = build_chunk_meshes(&chunk, &[spline], &road_type).unwrap();
        let shoulder = shoulder.unwrap();

        let road_positions = road
            .unwrap()
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap()
            .to_vec();
        let shoulder_positions = shoulder
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        let Some(VertexAttributeValues::Float32x4(shoulder_colors)) =
            shoulder.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("shoulder mesh should contain vertex alpha values");
        };
        let road_span = road_positions
            .iter()
            .map(|position| position[2])
            .fold(f32::NEG_INFINITY, f32::max)
            - road_positions
                .iter()
                .map(|position| position[2])
                .fold(f32::INFINITY, f32::min);
        let shoulder_span = shoulder_positions
            .iter()
            .map(|position| position[2])
            .fold(f32::NEG_INFINITY, f32::max)
            - shoulder_positions
                .iter()
                .map(|position| position[2])
                .fold(f32::INFINITY, f32::min);

        assert!((shoulder_span - road_span - 3.0).abs() < 1e-3);
        assert!(shoulder_colors.iter().any(|color| color[3] == 0.0));
        assert!(shoulder_colors.iter().any(|color| color[3] == 1.0));

        road_type.shoulder_width = 0.0;
        road_type.shoulder_blend_width = 0.0;
        let (_, shoulder) = build_chunk_meshes(
            &WorldChunk::blank(ChunkCoord::new(0, 0), 4).unwrap(),
            &[RoadSpline {
                side: 0,
                points: vec![DVec2::new(420.0, 500.0), DVec2::new(580.0, 500.0)],
            }],
            &road_type,
        )
        .unwrap();
        assert!(shoulder.is_none());
    }
}
