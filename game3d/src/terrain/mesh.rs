//! Heightfield meshes for map tiles and persistent world chunks.

use bevy::prelude::*;
use bevy::render::mesh::{Indices, PrimitiveTopology};

use super::height_source::HeightSource;
use super::{TerrainConfig, MAX_RESOLUTION, MIN_RESOLUTION};
use crate::generated_world::GeneratedWorld;
use crate::world_chunks::{ChunkCoord, WorldChunk, CHUNK_SIZE_METRES};

pub(crate) const MAX_WORLD_MESH_RESOLUTION: u32 = 128;

// One texture tile covers about 2.86 world metres, roughly 29% smaller than
// the previous 4 m scale. 350 tiles fit each 1 km world chunk exactly.
const TERRAIN_TEXTURE_SCALE: f32 = 0.35;

// Texture blend weights are packed as sand, dirt, grass, and rock channels.
fn surface_weights(height: f32) -> [f32; 4] {
    let h = height.clamp(0.0, 1.0);
    if h < 0.08 {
        [1.0, 0.0, 0.0, 0.0]
    } else if h < 0.18 {
        let t = smooth_blend((h - 0.08) / 0.10);
        [1.0 - t, t, 0.0, 0.0]
    } else if h < 0.30 {
        let t = smooth_blend((h - 0.18) / 0.12);
        [0.0, 1.0 - t, t, 0.0]
    } else if h < 0.68 {
        [0.0, 0.0, 1.0, 0.0]
    } else if h < 0.88 {
        let t = smooth_blend((h - 0.68) / 0.20);
        [0.0, 0.0, 1.0 - t, t]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn smooth_blend(value: f32) -> f32 {
    let t = value.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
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
/// normals, and texture weights all agree — that shared sampling is what
/// makes seams invisible (no stitching pass needed).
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
/// Vertex colour channels carry sand/dirt/grass/rock blend weights; planar
/// UVs use world-space coordinates and UV1 carries neutral climate, keeping
/// authored-map textures unchanged. Gameplay tiles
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
pub fn build_chunk_mesh(config: &TerrainConfig, source: &dyn HeightSource, coord: IVec2) -> Mesh {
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
/// Its colour weights distinguish low ground, grass and exposed rock.
pub fn build_world_chunk_mesh(
    chunk: &WorldChunk,
    chunks: &std::collections::BTreeMap<ChunkCoord, WorldChunk>,
    height_range: (f32, f32),
) -> Result<Mesh, String> {
    build_world_chunk_mesh_with_climate(chunk, chunks, height_range, None)
}

pub(crate) fn build_world_chunk_mesh_with_climate(
    chunk: &WorldChunk,
    chunks: &std::collections::BTreeMap<ChunkCoord, WorldChunk>,
    height_range: (f32, f32),
    climate: Option<&GeneratedWorld>,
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
    let west = neighbor(-1, 0);
    let east = neighbor(1, 0);
    let south = neighbor(0, -1);
    let north = neighbor(0, 1);
    let mut heights = Vec::with_capacity(side * side);
    for iz in 0..side {
        for ix in 0..side {
            heights.push(sample(chunk, ix, iz)?);
        }
    }

    let mut positions = Vec::with_capacity(side * side);
    let mut normals = Vec::with_capacity(side * side);
    let mut uvs = Vec::with_capacity(side * side);
    let mut climate_uvs = Vec::with_capacity(side * side);
    let mut colors = Vec::with_capacity(side * side);
    let (min_height, max_height) = height_range;
    let height_span = (max_height - min_height).max(f32::EPSILON);

    for iz in 0..side {
        for ix in 0..side {
            let index = iz * side + ix;
            let local_x = local_position(ix);
            let local_z = local_position(iz);
            let height = heights[index];
            let left = if ix > 0 {
                heights[index - 1]
            } else if let Some(west) = west {
                west.sample_height(CHUNK_SIZE_METRES - spacing as f64, local_z)?
            } else {
                height
            };
            let right = if ix < resolution {
                heights[index + 1]
            } else if let Some(east) = east {
                east.sample_height(spacing as f64, local_z)?
            } else {
                height
            };
            let south_height = if iz > 0 {
                heights[index - side]
            } else if let Some(south) = south {
                south.sample_height(local_x, CHUNK_SIZE_METRES - spacing as f64)?
            } else {
                height
            };
            let north_height = if iz < resolution {
                heights[index + side]
            } else if let Some(north) = north {
                north.sample_height(local_x, spacing as f64)?
            } else {
                height
            };
            let dx_span = if ix > 0 && ix < resolution
                || ix == 0 && west.is_some()
                || ix == resolution && east.is_some()
            {
                spacing * 2.0
            } else {
                spacing
            };
            let dz_span = if iz > 0 && iz < resolution
                || iz == 0 && south.is_some()
                || iz == resolution && north.is_some()
            {
                spacing * 2.0
            } else {
                spacing
            };
            let normal = Vec3::new(
                -(right - left) / dx_span,
                1.0,
                -(north_height - south_height) / dz_span,
            )
            .normalize();
            let h01 = ((height - min_height) / height_span).clamp(0.0, 1.0);
            let world_x = chunk.coord.x as f64 * CHUNK_SIZE_METRES + local_x;
            let world_z = chunk.coord.z as f64 * CHUNK_SIZE_METRES + local_z;
            positions.push([
                ix as f32 * spacing - CHUNK_SIZE_METRES as f32 * 0.5,
                height,
                iz as f32 * spacing - CHUNK_SIZE_METRES as f32 * 0.5,
            ]);
            normals.push(normal.to_array());
            uvs.push([
                local_x as f32 * TERRAIN_TEXTURE_SCALE,
                local_z as f32 * TERRAIN_TEXTURE_SCALE,
            ]);
            climate_uvs.push(climate.map_or([1.0, 0.0], |world| {
                world.climate(world_x, world_z, f64::from(height))
            }));
            colors.push(world_surface_weights(h01, normal.y));
        }
    }

    Ok(build_grid_mesh(
        positions,
        normals,
        uvs,
        climate_uvs,
        colors,
        resolution,
    ))
}

fn world_surface_weights(height: f32, normal_y: f32) -> [f32; 4] {
    let h = height.clamp(0.0, 1.0);
    let slope = 1.0 - normal_y.clamp(0.0, 1.0);
    let rock = smooth_blend((h - 0.58) / 0.24).max(smooth_blend((slope - 0.08) / 0.28));
    let sand = smooth_blend((0.055 - h) / 0.04) * (1.0 - rock);
    let remaining = (1.0 - rock - sand).max(0.0);
    let dirt = 0.18 * remaining;
    let grass = remaining - dirt;
    [sand, dirt, grass, rock]
}

// Shared grid builder: `origin` is the tile's min corner, `size` its
// footprint, `resolution` its quads per side. Geometry comes from `source`;
// UVs come from world coordinates so neighbouring tiles stay aligned.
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

    // On square cells, each interior normal sample is already a mesh vertex.
    // Cache those heights once and only sample outside the grid at its edges.
    let cached_heights = (cell_x == cell_z && cell_x >= 0.0001).then(|| {
        let mut heights = Vec::with_capacity(n * n);
        for iz in 0..n {
            for ix in 0..n {
                let x = origin.x + ix as f32 * cell_x;
                let z = origin.y + iz as f32 * cell_z;
                heights.push(source.height(x, z));
            }
        }
        heights
    });

    let mut positions = Vec::with_capacity(n * n);
    let mut normals = Vec::with_capacity(n * n);
    let mut uvs = Vec::with_capacity(n * n);
    let mut colors = Vec::with_capacity(n * n);

    for iz in 0..n {
        for ix in 0..n {
            // World-space sample point inside this tile.
            let x = origin.x + ix as f32 * cell_x;
            let z = origin.y + iz as f32 * cell_z;
            let index = iz * n + ix;
            let h = cached_heights
                .as_ref()
                .map_or_else(|| source.height(x, z), |heights| heights[index]);
            let normal = if let Some(heights) = &cached_heights {
                let left = if ix > 0 {
                    heights[index - 1]
                } else {
                    source.height(x - cell_x, z)
                };
                let right = if ix < res {
                    heights[index + 1]
                } else {
                    source.height(x + cell_x, z)
                };
                let down = if iz > 0 {
                    heights[index - n]
                } else {
                    source.height(x, z - cell_z)
                };
                let up = if iz < res {
                    heights[index + n]
                } else {
                    source.height(x, z + cell_z)
                };
                Vec3::new(
                    -(right - left) / (2.0 * cell_x),
                    1.0,
                    -(up - down) / (2.0 * cell_z),
                )
                .normalize()
            } else {
                sample_normal(source, x, z, cell_x.min(cell_z))
            };
            let height01 = if height_scale > 0.0 {
                h / height_scale
            } else {
                0.0
            };
            positions.push([x, h, z]);
            normals.push(normal.to_array());
            uvs.push([x * TERRAIN_TEXTURE_SCALE, z * TERRAIN_TEXTURE_SCALE]);
            colors.push(surface_weights(height01));
        }
    }

    build_grid_mesh(
        positions,
        normals,
        uvs,
        vec![[1.0, 0.0]; n * n],
        colors,
        res,
    )
}

fn build_grid_mesh(
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    climate_uvs: Vec<[f32; 2]>,
    colors: Vec<[f32; 4]>,
    resolution: usize,
) -> Mesh {
    let side = resolution + 1;
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, climate_uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(grid_indices(resolution, side));
    mesh
}

// Two up-facing (+Y) triangles per quad; use the smallest index type that
// addresses every vertex to reduce terrain mesh payload and upload bandwidth.
fn grid_indices(resolution: usize, side: usize) -> Indices {
    let vertex_count = side * side;
    if vertex_count <= usize::from(u16::MAX) + 1 {
        let mut indices = Vec::with_capacity(resolution * resolution * 6);
        for iz in 0..resolution {
            for ix in 0..resolution {
                let a = (iz * side + ix) as u16;
                let b = a + 1;
                let c = a + side as u16;
                let d = c + 1;
                indices.extend_from_slice(&[a, c, b, b, c, d]);
            }
        }
        Indices::U16(indices)
    } else {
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
        Indices::U32(indices)
    }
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
        assert!(matches!(idx, Indices::U16(_)));
        assert_eq!(idx.len(), 4 * 4 * 6);
        assert_eq!(attr_row2(&mesh, Mesh::ATTRIBUTE_UV_0, 0), [-1.75, -1.75]);
        assert_eq!(attr_row2(&mesh, Mesh::ATTRIBUTE_UV_0, 24), [1.75, 1.75]);
        assert_eq!(
            attr_row4(&mesh, Mesh::ATTRIBUTE_COLOR, 0),
            surface_weights(0.2)
        );
        assert_eq!(attr_row2(&mesh, Mesh::ATTRIBUTE_UV_1, 0), [1.0, 0.0]);
        // Every index points at a real vertex.
        for i in idx.iter() {
            assert!(i < 25, "index {} out of range", i);
        }
    }

    #[test]
    fn square_grid_reuses_height_samples_for_normals() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingSource(AtomicUsize);
        impl HeightSource for CountingSource {
            fn height(&self, x: f32, z: f32) -> f32 {
                self.0.fetch_add(1, Ordering::Relaxed);
                (x.sin() * z.cos() + 1.0) * 2.5
            }
        }

        let source = CountingSource(AtomicUsize::new(0));
        let config = TerrainConfig {
            size: Vec2::splat(100.0),
            chunks: UVec2::ONE,
            resolution: 64,
            ..TerrainConfig::default()
        };
        let mesh = build_terrain_mesh(&config, &source);
        let side = config.resolution as usize + 1;
        assert_eq!(source.0.load(Ordering::Relaxed), side * side + side * 4);

        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        let normals = mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .unwrap()
            .as_float3()
            .unwrap();
        let epsilon = config.size.x / config.resolution as f32;
        for index in [0, side / 2, side * (side / 2) + side / 2, side * side - 1] {
            let point = positions[index];
            let expected = sample_normal(&source, point[0], point[2], epsilon).to_array();
            for axis in 0..3 {
                assert!((normals[index][axis] - expected[axis]).abs() < 1e-6);
            }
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
        let src = NoiseHeightSource {
            height_scale: 5.0,
            seed: 42,
            octaves: 3,
        };
        let mesh = build_terrain_mesh(&config, &src);
        let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        for p in positions.as_float3().unwrap().iter() {
            let expected = src.height(p[0], p[2]);
            assert!((p[1] - expected).abs() < 1e-5);
        }
    }

    #[test]
    fn terrain_height_blends_sand_dirt_grass_and_rock() {
        let assert_weights = |height, expected: [f32; 4]| {
            let actual = surface_weights(height);
            for (actual, expected) in actual.into_iter().zip(expected) {
                assert!((actual - expected).abs() < 1e-5);
            }
        };
        assert_weights(-1.0, [1.0, 0.0, 0.0, 0.0]);
        assert_weights(0.0, [1.0, 0.0, 0.0, 0.0]);
        assert_weights(0.24, [0.0, 0.5, 0.5, 0.0]);
        assert_weights(0.5, [0.0, 0.0, 1.0, 0.0]);
        assert_weights(0.78, [0.0, 0.0, 0.5, 0.5]);
        assert_weights(1.0, [0.0, 0.0, 0.0, 1.0]);
        for height in (0..=100).map(|step| step as f32 / 100.0) {
            let weights = surface_weights(height);
            assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-6);
            assert!(weights.iter().all(|weight| (0.0..=1.0).contains(weight)));
        }
    }

    // A wild resolution can't blow up allocation (clamped, still valid).
    #[test]
    fn wild_resolution_is_clamped() {
        let mut config = flat_config();
        config.resolution = 100_000;
        let mesh = build_terrain_mesh(&config, &FlatHeightSource { height: 0.0 });
        let pos = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        assert_eq!(pos.len(), (MAX_RESOLUTION as usize + 1).pow(2));
        assert!(matches!(mesh.indices(), Some(Indices::U32(_))));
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

    fn attr_row2(mesh: &Mesh, attr: MeshVertexAttribute, vert: usize) -> [f32; 2] {
        match mesh.attribute(attr).unwrap() {
            VertexAttributeValues::Float32x2(rows) => rows[vert],
            other => panic!("expected Float32x2 attribute, got {:?}", other),
        }
    }

    fn attr_row4(mesh: &Mesh, attr: MeshVertexAttribute, vert: usize) -> [f32; 4] {
        match mesh.attribute(attr).unwrap() {
            VertexAttributeValues::Float32x4(rows) => rows[vert],
            other => panic!("expected Float32x4 attribute, got {:?}", other),
        }
    }

    // Neighbouring chunk tiles share positions, normals, and texture UVs,
    // so the tiled surface has no visible seam.
    #[test]
    fn neighbour_chunks_share_seamless_edges() {
        use super::super::height_source::NoiseHeightSource;
        let config = chunked_config();
        let src = NoiseHeightSource {
            height_scale: 5.0,
            seed: 42,
            octaves: 3,
        };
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
                        row,
                        attr,
                        pa,
                        pb
                    );
                }
            }
            let west_uv = attr_row2(&west, Mesh::ATTRIBUTE_UV_0, a);
            let east_uv = attr_row2(&east, Mesh::ATTRIBUTE_UV_0, b);
            assert_eq!(west_uv, east_uv, "texture UVs differ at seam row {}", row);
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
                    col,
                    pa,
                    pb
                );
            }
        }
    }

    // Chunk tiles cover the footprint exactly: origins step by one chunk
    // size, and the far tile's far edge lands on the footprint edge.
    #[test]
    fn chunk_tiling_covers_footprint() {
        let config = chunked_config();
        assert_eq!(chunk_count(&config), UVec2::new(2, 2));
        assert_eq!(chunk_size(&config), Vec2::new(5.0, 5.0));
        assert_eq!(
            chunk_origin(&config, IVec2::new(0, 0)),
            Vec2::new(-5.0, -5.0)
        );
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
        assert_eq!(
            mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap().len(),
            5 * 5
        );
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
            let west_uv = attr_row2(&west_mesh, Mesh::ATTRIBUTE_UV_0, west_edge);
            let east_uv = attr_row2(&east_mesh, Mesh::ATTRIBUTE_UV_0, east_edge);
            assert_eq!(west_uv[0] - east_uv[0], 350.0);
        }
    }

    #[test]
    fn persistent_chunk_climate_and_surface_weights_are_smooth_and_bounded() {
        use crate::generated_world::GeneratedWorld;
        use crate::world_chunks::{ChunkCoord, WorldChunk};
        use std::collections::BTreeMap;

        let world = GeneratedWorld::parse(include_str!("../../../data/world3d.xml")).unwrap();
        let west_coord = ChunkCoord::new(4, -2);
        let east_coord = ChunkCoord::new(5, -2);
        let west = WorldChunk::blank(west_coord, 2).unwrap();
        let east = WorldChunk::blank(east_coord, 2).unwrap();
        let chunks = BTreeMap::from([(west_coord, west.clone()), (east_coord, east.clone())]);
        let west_mesh =
            build_world_chunk_mesh_with_climate(&west, &chunks, world.height_range(), Some(&world))
                .unwrap();
        let east_mesh =
            build_world_chunk_mesh_with_climate(&east, &chunks, world.height_range(), Some(&world))
                .unwrap();
        let side = west.resolution as usize + 1;
        for row in 0..side {
            let west_edge = row * side + side - 1;
            let east_edge = row * side;
            assert_eq!(
                attr_row2(&west_mesh, Mesh::ATTRIBUTE_UV_1, west_edge),
                attr_row2(&east_mesh, Mesh::ATTRIBUTE_UV_1, east_edge)
            );
        }

        let plains = world_surface_weights(0.25, 1.0);
        assert!(plains[2] > plains[3]);
        let summit = world_surface_weights(0.95, 1.0);
        assert!(summit[3] > 0.9);
        for height in (0..=100).map(|step| step as f32 / 100.0) {
            let weights = world_surface_weights(height, 0.85);
            assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-6);
            assert!(weights.iter().all(|weight| (0.0..=1.0).contains(weight)));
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
        assert_eq!(positions.as_float3().unwrap()[0], [-500.0, 1.0, -500.0]);
        assert_eq!(positions.as_float3().unwrap()[8], [500.0, 9.0, 500.0]);
    }

    #[test]
    fn persistent_chunk_mesh_caps_render_resolution() {
        use crate::world_chunks::{ChunkCoord, WorldChunk};

        let resolution = MAX_WORLD_MESH_RESOLUTION + 1;
        let chunk = WorldChunk {
            coord: ChunkCoord::new(0, 0),
            resolution,
            heights: vec![2.0; (resolution as usize + 1).pow(2)],
            density: None,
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
        assert!(matches!(mesh.indices(), Some(Indices::U16(_))));
    }
}
