//! Mesher: the "turn heights into a renderable grid" half of terrain.
//!
//! [`build_terrain_mesh`] samples any [`HeightSource`] on a regular grid
//! and emits a Bevy mesh with smooth analytic normals (sampled from the
//! source gradient, not the triangles), per-vertex height/slope colours,
//! and planar UVs. Smooth normals are what make the grid read as rolling
//! smooth-voxel land instead of blocky steps.
//!
//! The future density / marching-cubes approach will live *beside* this
//! file as another mesher — this one stays untouched.

use bevy::prelude::*;
use bevy::render::mesh::{Indices, PrimitiveTopology};

use super::height_source::HeightSource;
use super::{TerrainConfig, MIN_RESOLUTION, MAX_RESOLUTION};
use crate::world_chunks::{
    ChunkCoord, WorldChunk, CHUNK_SIZE_METRES,
};

const MAX_WORLD_MESH_RESOLUTION: u32 = 128;

// Landscape paint bands (sRGB): keep ordinary hills green, with rock and
// snow reserved for the upper part of the terrain's full height range.
const SAND: [f32; 3] = [0.76, 0.70, 0.50];
const GRASS: [f32; 3] = [0.29, 0.60, 0.23];
const ROCK: [f32; 3] = [0.45, 0.43, 0.40];
const SNOW: [f32; 3] = [0.92, 0.93, 0.96];

// Blend two sRGB triplets with eased endpoints to avoid abrupt-looking bands.
fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    let t = t * t * (3.0 - 2.0 * t);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

// Pick a ground colour for normalised height h01 (0 = valley, 1 = peak).
// Pure so tests can pin the palette without building a mesh.
fn color_for_height(h01: f32) -> [f32; 3] {
    let h = h01.clamp(0.0, 1.0);
    if h < 0.18 {
        blend(SAND, GRASS, h / 0.18)
    } else if h < 0.68 {
        GRASS
    } else if h < 0.84 {
        blend(GRASS, ROCK, (h - 0.68) / 0.16)
    } else {
        blend(ROCK, SNOW, (h - 0.84) / 0.16)
    }
}

/// Smooth surface normal at (x, z) from the source's own gradient
/// (central differences). Analytic-ish normals like these shade smoothly
/// across the whole grid — the "smooth" in smooth voxels.
pub fn sample_normal(source: &dyn HeightSource, x: f32, z: f32, eps: f32) -> Vec3 {
    let e = eps.max(0.0001);
    let dx = source.height(x + e, z) - source.height(x - e, z);
    let dz = source.height(x, z + e) - source.height(x, z - e);
    // Heightfield normal: slope in x/z tilts the up vector over.
    Vec3::new(-dx / (2.0 * e), 1.0, -dz / (2.0 * e)).normalize()
}

/// How many chunk tiles per axis (1x1 minimum — zeros clamp up, so a
/// half-filled config still draws the whole footprint as one chunk).
pub fn chunk_count(config: &TerrainConfig) -> UVec2 {
    UVec2::new(config.chunks.x.max(1), config.chunks.y.max(1))
}

/// World-space footprint of one chunk tile.
pub fn chunk_size(config: &TerrainConfig) -> Vec2 {
    let count = chunk_count(config).as_vec2();
    Vec2::new(config.size.x / count.x, config.size.y / count.y)
}

/// World-space min corner of chunk `coord` (`(0, 0)` = min-x/min-z tile).
/// Neighbouring chunks derive their shared edge from this same arithmetic
/// over the same global source, so edge vertices coincide and heights,
/// normals, and paint all agree — that shared sampling is what makes seams
/// invisible (no stitching pass needed).
pub fn chunk_origin(config: &TerrainConfig, coord: IVec2) -> Vec2 {
    let size = chunk_size(config);
    Vec2::new(
        coord.x as f32 * size.x - config.size.x * 0.5,
        coord.y as f32 * size.y - config.size.y * 0.5,
    )
}

/// Build the terrain mesh for `config`, sampling `source`.
///
/// Single grid centred on the origin covering the whole footprint, y-up,
/// `resolution` quads per side (clamped to [`MIN_RESOLUTION`]
/// ..=[`MAX_RESOLUTION`] so a wild config can't allocate the moon).
/// Vertex colours carry the landscape paint (Bevy's PBR multiplies them
/// over the material automatically) with steeper slopes darkened for extra
/// relief. Kept for tests and one-shot previews; the game tiles
/// [`build_chunk_mesh`] instead.
pub fn build_terrain_mesh(config: &TerrainConfig, source: &dyn HeightSource) -> Mesh {
    build_grid(
        Vec2::new(-config.size.x * 0.5, -config.size.y * 0.5),
        config.size,
        config.resolution,
        config.height_scale,
        source,
    )
}

/// Build one chunk tile's mesh: same grid as [`build_terrain_mesh`] but
/// covering just `coord`'s tile of the footprint (see [`chunk_origin`]).
/// Because every tile samples the same global source at shared edge
/// coordinates, neighbouring tiles meet seamlessly.
pub fn build_chunk_mesh(
    config: &TerrainConfig,
    source: &dyn HeightSource,
    coord: IVec2,
) -> Mesh {
    build_grid(
        chunk_origin(config, coord),
        chunk_size(config),
        config.resolution,
        config.height_scale,
        source,
    )
}

/// Build one persistent world chunk from its stored height samples.
///
/// The returned mesh is centred on the chunk midpoint (local x/z from
/// -500..=500 m). Loaded neighbours provide the outside samples used for
/// central-difference normals, so both sides of a shared edge shade alike.
pub fn build_world_chunk_mesh(
    chunk: &WorldChunk,
    chunks: &std::collections::BTreeMap<ChunkCoord, WorldChunk>,
    height_range: (f32, f32),
) -> Result<Mesh, String> {
    chunk.validate()?;
    let resolution = chunk.resolution.min(MAX_WORLD_MESH_RESOLUTION) as usize;
    let side = resolution + 1;
    let spacing = (CHUNK_SIZE_METRES / resolution as f64) as f32;
    let local_position = |index: usize| index as f64 * CHUNK_SIZE_METRES / resolution as f64;
    let sample = |source: &WorldChunk, ix: usize, iz: usize| {
        source.sample_height(local_position(ix), local_position(iz))
    };
    let neighbor = |dx: i32, dz: i32| {
        let coord = ChunkCoord::new(
            chunk.coord.x.checked_add(dx)?,
            chunk.coord.z.checked_add(dz)?,
        );
        chunks
            .get(&coord)
            .filter(|neighbor| neighbor.resolution == chunk.resolution)
    };
    for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        if let Some(neighbor) = neighbor(dx, dz) {
            neighbor.validate()?;
        }
    }
    if !height_range.0.is_finite() || !height_range.1.is_finite() {
        return Err("terrain mesh height range must be finite".to_string());
    }

    let mut positions = Vec::with_capacity(side * side);
    let mut normals = Vec::with_capacity(side * side);
    let mut uvs = Vec::with_capacity(side * side);
    let mut colors = Vec::with_capacity(side * side);
    let (min_height, max_height) = height_range;
    let height_span = (max_height - min_height).max(f32::EPSILON);

    for iz in 0..side {
        for ix in 0..side {
            let local_x = local_position(ix);
            let local_z = local_position(iz);
            let height = sample(chunk, ix, iz)?;
            let left = if ix > 0 {
                sample(chunk, ix - 1, iz)?
            } else if let Some(west) = neighbor(-1, 0) {
                west.sample_height(CHUNK_SIZE_METRES - spacing as f64, local_z)?
            } else {
                height
            };
            let right = if ix < resolution {
                sample(chunk, ix + 1, iz)?
            } else if let Some(east) = neighbor(1, 0) {
                east.sample_height(spacing as f64, local_z)?
            } else {
                height
            };
            let south = if iz > 0 {
                sample(chunk, ix, iz - 1)?
            } else if let Some(south) = neighbor(0, -1) {
                south.sample_height(local_x, CHUNK_SIZE_METRES - spacing as f64)?
            } else {
                height
            };
            let north = if iz < resolution {
                sample(chunk, ix, iz + 1)?
            } else if let Some(north) = neighbor(0, 1) {
                north.sample_height(local_x, spacing as f64)?
            } else {
                height
            };
            let dx_span = if ix > 0 && ix < resolution
                || ix == 0 && neighbor(-1, 0).is_some()
                || ix == resolution && neighbor(1, 0).is_some()
            {
                spacing * 2.0
            } else {
                spacing
            };
            let dz_span = if iz > 0 && iz < resolution
                || iz == 0 && neighbor(0, -1).is_some()
                || iz == resolution && neighbor(0, 1).is_some()
            {
                spacing * 2.0
            } else {
                spacing
            };
            let normal = Vec3::new(
                -(right - left) / dx_span,
                1.0,
                -(north - south) / dz_span,
            )
            .normalize();
            let h01 = ((height - min_height) / height_span).clamp(0.0, 1.0);
            let shade = 0.7 + 0.3 * normal.y.clamp(0.0, 1.0);
            let paint = color_for_height(h01);
            let linear = Color::srgb(
                (paint[0] * shade).clamp(0.0, 1.0),
                (paint[1] * shade).clamp(0.0, 1.0),
                (paint[2] * shade).clamp(0.0, 1.0),
            )
            .to_linear()
            .to_f32_array();

            positions.push([
                ix as f32 * spacing - CHUNK_SIZE_METRES as f32 * 0.5,
                height,
                iz as f32 * spacing - CHUNK_SIZE_METRES as f32 * 0.5,
            ]);
            normals.push(normal.to_array());
            uvs.push([
                ix as f32 / resolution as f32,
                iz as f32 / resolution as f32,
            ]);
            colors.push(linear);
        }
    }

    let mut indices = Vec::with_capacity(resolution * resolution * 6);
    for iz in 0..resolution {
        for ix in 0..resolution {
            let a = (iz * side + ix) as u32;
            let b = a + 1;
            let c = a + side as u32;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    Ok(mesh)
}

// Shared grid builder: `origin` is the tile's min corner, `size` its
// footprint, `resolution` its quads per side. Everything (positions,
// heights, normals, paint) derives from sampling `source` at world
// coordinates, so any two tiles covering the same point agree exactly.
fn build_grid(
    origin: Vec2,
    size: Vec2,
    resolution: u32,
    height_scale: f32,
    source: &dyn HeightSource,
) -> Mesh {
    let res = resolution.clamp(MIN_RESOLUTION, MAX_RESOLUTION) as usize;
    let n = res + 1; // verts per side
    let cell_x = size.x / res as f32;
    let cell_z = size.y / res as f32;

    let mut positions = Vec::with_capacity(n * n);
    let mut normals = Vec::with_capacity(n * n);
    let mut uvs = Vec::with_capacity(n * n);
    let mut colors = Vec::with_capacity(n * n);

    for iz in 0..n {
        for ix in 0..n {
            // World-space sample point inside this tile.
            let x = origin.x + ix as f32 * cell_x;
            let z = origin.y + iz as f32 * cell_z;
            let h = source.height(x, z);
            let normal = sample_normal(source, x, z, cell_x.min(cell_z));
            // Normalised height for paint (guard a zero-scale config).
            let h01 = if height_scale > 0.0 {
                (h / height_scale).clamp(0.0, 1.0)
            } else {
                0.0
            };
            // Steep faces read darker (normal.y drops as slope rises).
            let shade = 0.7 + 0.3 * normal.y.clamp(0.0, 1.0);
            let paint = color_for_height(h01);
            let linear = Color::srgb(
                (paint[0] * shade).clamp(0.0, 1.0),
                (paint[1] * shade).clamp(0.0, 1.0),
                (paint[2] * shade).clamp(0.0, 1.0),
            )
            .to_linear()
            .to_f32_array();

            positions.push([x, h, z]);
            normals.push(normal.to_array());
            uvs.push([ix as f32 / res as f32, iz as f32 / res as f32]);
            colors.push(linear);
        }
    }

    // Two up-facing (+Y) triangles per quad. Winding (a, c, b) / (b, c, d)
    // puts the front face on top (see comment in tests: the naive order
    // faces the ground).
    let mut indices = Vec::with_capacity(res * res * 6);
    for iz in 0..res {
        for ix in 0..res {
            let a = (iz * n + ix) as u32;
            let b = a + 1;
            let c = a + n as u32;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

#[cfg(test)]
mod tests {
    use super::super::height_source::FlatHeightSource;
    use super::*;
    use bevy::render::mesh::{MeshVertexAttribute, VertexAttributeValues};

    fn flat_config() -> TerrainConfig {
        TerrainConfig {
            size: Vec2::new(10.0, 10.0),
            resolution: 4,
            height_scale: 5.0,
            ..TerrainConfig::default()
        }
    }

    // Vertex/index counts follow the grid math exactly.
    #[test]
    fn grid_counts_are_exact() {
        let mesh = build_terrain_mesh(&flat_config(), &FlatHeightSource { height: 1.0 });
        let pos = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        assert_eq!(pos.len(), 5 * 5);
        let idx = mesh.indices().unwrap();
        assert_eq!(idx.len(), 4 * 4 * 6);
        // Every index points at a real vertex.
        for i in idx.iter() {
            assert!(i < 25, "index {} out of range", i);
        }
    }

    // Flat land shades flat: every normal points straight up.
    #[test]
    fn flat_land_normals_point_up() {
        let mesh = build_terrain_mesh(&flat_config(), &FlatHeightSource { height: 2.0 });
        let normals = mesh.attribute(Mesh::ATTRIBUTE_NORMAL).unwrap();
        for n in normals.as_float3().unwrap().iter() {
            assert!((n[0]).abs() < 1e-5);
            assert!((n[1] - 1.0).abs() < 1e-5);
            assert!((n[2]).abs() < 1e-5);
        }
    }

    // Mesh heights agree with the source being sampled.
    #[test]
    fn heights_match_source() {
        use super::super::height_source::NoiseHeightSource;
        let config = flat_config();
        let src = NoiseHeightSource { height_scale: 5.0, seed: 42, octaves: 3 };
        let mesh = build_terrain_mesh(&config, &src);
        let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        for p in positions.as_float3().unwrap().iter() {
            let expected = src.height(p[0], p[2]);
            assert!((p[1] - expected).abs() < 1e-5);
        }
    }

    // Low terrain stays green; rock and snow blend in gradually near peaks.
    #[test]
    fn palette_keeps_hills_green_and_snow_on_peaks() {
        let sand = color_for_height(0.0);
        let hill = color_for_height(0.55);
        let highland = color_for_height(0.78);
        let upper_peak = color_for_height(0.94);
        let snow = color_for_height(1.0);
        assert!(sand[0] > sand[2], "valley should be sandy, got {:?}", sand);
        assert!(hill[1] > hill[0], "hills should stay green, got {:?}", hill);
        assert!(
            highland[1] > highland[0],
            "upper hills should retain green, got {:?}",
            highland
        );
        assert!(upper_peak[0] > ROCK[0] && upper_peak[0] < SNOW[0]);
        assert!(
            snow[0] > 0.9 && snow[1] > 0.9,
            "peak should be snowy, got {:?}",
            snow
        );
    }

    // A wild resolution can't blow up allocation (clamped, still valid).
    #[test]
    fn wild_resolution_is_clamped() {
        let mut config = flat_config();
        config.resolution = 100_000;
        let mesh = build_terrain_mesh(&config, &FlatHeightSource { height: 0.0 });
        let pos = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        assert_eq!(pos.len(), (MAX_RESOLUTION as usize + 1).pow(2));
    }

    fn chunked_config() -> TerrainConfig {
        TerrainConfig {
            size: Vec2::new(10.0, 10.0),
            chunks: UVec2::new(2, 2),
            resolution: 4,
            height_scale: 5.0,
            ..TerrainConfig::default()
        }
    }

    // Read one attribute row (position/normal) out of a mesh.
    fn attr_row(mesh: &Mesh, attr: MeshVertexAttribute, vert: usize) -> [f32; 3] {
        mesh.attribute(attr).unwrap().as_float3().unwrap()[vert]
    }

    // Neighbouring chunk tiles share their edge exactly: same positions,
    // same normals, same paint — no visible seam. The whole tiling stands
    // on this test (heights come from one global source, sampled at shared
    // edge coordinates, so both sides must agree).
    #[test]
    fn neighbour_chunks_share_seamless_edges() {
        use super::super::height_source::NoiseHeightSource;
        let config = chunked_config();
        let src = NoiseHeightSource { height_scale: 5.0, seed: 42, octaves: 3 };
        let n = config.resolution as usize + 1;
        // West/east neighbours: left tile's max-x column vs right tile's
        // min-x column, row by row.
        let west = build_chunk_mesh(&config, &src, IVec2::new(0, 0));
        let east = build_chunk_mesh(&config, &src, IVec2::new(1, 0));
        for row in 0..n {
            let a = row * n + (n - 1); // west tile, right column
            let b = row * n; // east tile, left column
            for attr in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_NORMAL] {
                let pa = attr_row(&west, attr, a);
                let pb = attr_row(&east, attr, b);
                for k in 0..3 {
                    assert!(
                        (pa[k] - pb[k]).abs() < 1e-4,
                        "seam row {} attr {:?} differs: {:?} vs {:?}",
                        row, attr, pa, pb
                    );
                }
            }
            // Paint agrees too (colour is float4).
            let ca = mesh_attr4(&west, Mesh::ATTRIBUTE_COLOR, a);
            let cb = mesh_attr4(&east, Mesh::ATTRIBUTE_COLOR, b);
            for k in 0..4 {
                assert!(
                    (ca[k] - cb[k]).abs() < 1e-4,
                    "seam row {} colour differs: {:?} vs {:?}",
                    row, ca, cb
                );
            }
        }
        // South/north neighbours, same deal along z.
        let south = build_chunk_mesh(&config, &src, IVec2::new(0, 0));
        let north = build_chunk_mesh(&config, &src, IVec2::new(0, 1));
        for col in 0..n {
            let a = (n - 1) * n + col; // south tile, far-z row
            let b = col; // north tile, near-z row
            let pa = attr_row(&south, Mesh::ATTRIBUTE_POSITION, a);
            let pb = attr_row(&north, Mesh::ATTRIBUTE_POSITION, b);
            for k in 0..3 {
                assert!(
                    (pa[k] - pb[k]).abs() < 1e-4,
                    "z-seam col {} differs: {:?} vs {:?}",
                    col, pa, pb
                );
            }
        }
    }

    // Read one float4 attribute row (vertex colours) out of a mesh.
    fn mesh_attr4(mesh: &Mesh, attr: MeshVertexAttribute, vert: usize) -> [f32; 4] {
        match mesh.attribute(attr).unwrap() {
            VertexAttributeValues::Float32x4(rows) => rows[vert],
            other => panic!("expected Float32x4 colours, got {:?}", other),
        }
    }

    // Chunk tiles cover the footprint exactly: origins step by one chunk
    // size, and the far tile's far edge lands on the footprint edge.
    #[test]
    fn chunk_tiling_covers_footprint() {
        let config = chunked_config();
        assert_eq!(chunk_count(&config), UVec2::new(2, 2));
        assert_eq!(chunk_size(&config), Vec2::new(5.0, 5.0));
        assert_eq!(chunk_origin(&config, IVec2::new(0, 0)), Vec2::new(-5.0, -5.0));
        assert_eq!(chunk_origin(&config, IVec2::new(1, 1)), Vec2::new(0.0, 0.0));
        // Far edge of the far tile == footprint edge.
        let far = chunk_origin(&config, IVec2::new(1, 1)) + chunk_size(&config);
        assert_eq!(far, Vec2::new(5.0, 5.0));
    }

    // Zero chunk counts clamp up to a single tile (no divide-by-zero).
    #[test]
    fn zero_chunks_clamp_to_one() {
        let mut config = chunked_config();
        config.chunks = UVec2::ZERO;
        assert_eq!(chunk_count(&config), UVec2::ONE);
        let mesh = build_chunk_mesh(&config, &FlatHeightSource { height: 1.0 }, IVec2::ZERO);
        assert_eq!(mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().len(), 5 * 5);
    }

    #[test]
    fn persistent_chunk_meshes_share_height_and_normal_at_seams() {
        use crate::world_chunks::{ChunkCoord, WorldChunk};
        use std::collections::BTreeMap;

        let west_coord = ChunkCoord::new(4, -2);
        let east_coord = ChunkCoord::new(5, -2);
        let mut west = WorldChunk::blank(west_coord, 2).unwrap();
        let mut east = WorldChunk::blank(east_coord, 2).unwrap();
        west.heights = vec![0.0, 5.0, 10.0, 0.0, 5.0, 10.0, 0.0, 5.0, 10.0];
        east.heights = vec![10.0, 15.0, 20.0, 10.0, 15.0, 20.0, 10.0, 15.0, 20.0];
        let chunks = BTreeMap::from([(west_coord, west.clone()), (east_coord, east.clone())]);

        let west_mesh = build_world_chunk_mesh(&west, &chunks, (0.0, 20.0)).unwrap();
        let east_mesh = build_world_chunk_mesh(&east, &chunks, (0.0, 20.0)).unwrap();
        let side = west.resolution as usize + 1;
        for row in 0..side {
            let west_edge = row * side + side - 1;
            let east_edge = row * side;
            let west_position = attr_row(&west_mesh, Mesh::ATTRIBUTE_POSITION, west_edge);
            let east_position = attr_row(&east_mesh, Mesh::ATTRIBUTE_POSITION, east_edge);
            assert_eq!(west_position[0], 500.0);
            assert_eq!(east_position[0], -500.0);
            assert_eq!(west_position[1], east_position[1]);
            let west_normal = attr_row(&west_mesh, Mesh::ATTRIBUTE_NORMAL, west_edge);
            let east_normal = attr_row(&east_mesh, Mesh::ATTRIBUTE_NORMAL, east_edge);
            for axis in 0..3 {
                assert!((west_normal[axis] - east_normal[axis]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn persistent_chunk_mesh_renders_stored_heightmap() {
        use crate::world_chunks::{ChunkCoord, WorldChunk};

        let mut chunk = WorldChunk::blank(ChunkCoord::new(-8, 3), 2).unwrap();
        chunk.heights = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0];
        let chunks = std::collections::BTreeMap::from([(chunk.coord, chunk.clone())]);
        let mesh = build_world_chunk_mesh(&chunk, &chunks, (1.0, 9.0)).unwrap();
        let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        let heights: Vec<f32> = positions
            .as_float3()
            .unwrap()
            .iter()
            .map(|position| position[1])
            .collect();
        assert_eq!(heights, chunk.heights);
        assert_eq!(
            positions.as_float3().unwrap()[0],
            [-500.0, 1.0, -500.0]
        );
        assert_eq!(
            positions.as_float3().unwrap()[8],
            [500.0, 9.0, 500.0]
        );
    }

    #[test]
    fn persistent_chunk_mesh_caps_render_resolution() {
        use crate::world_chunks::{ChunkCoord, WorldChunk};

        let resolution = MAX_WORLD_MESH_RESOLUTION + 1;
        let chunk = WorldChunk {
            coord: ChunkCoord::new(0, 0),
            resolution,
            heights: vec![2.0; (resolution as usize + 1).pow(2)],
            objects: Vec::new(),
        };
        let chunks = std::collections::BTreeMap::from([(chunk.coord, chunk.clone())]);
        let mesh = build_world_chunk_mesh(&chunk, &chunks, (2.0, 2.0)).unwrap();
        let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        let side = MAX_WORLD_MESH_RESOLUTION as usize + 1;
        assert_eq!(positions.len(), side * side);
        assert_eq!(
            mesh.indices().unwrap().len(),
            MAX_WORLD_MESH_RESOLUTION as usize * MAX_WORLD_MESH_RESOLUTION as usize * 6
        );
    }
}
