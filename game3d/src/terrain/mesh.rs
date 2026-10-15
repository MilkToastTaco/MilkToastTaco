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

// Landscape paint bands (sRGB): sand at the shore, grass mid-land, rock
// on the steeps/highs, snow on the peaks. Blended, not stepped, so the
// land doesn't stripe.
const SAND: [f32; 3] = [0.76, 0.70, 0.50];
const GRASS: [f32; 3] = [0.29, 0.60, 0.23];
const ROCK: [f32; 3] = [0.45, 0.43, 0.40];
const SNOW: [f32; 3] = [0.92, 0.93, 0.96];

// Blend two sRGB triplets by t (0 = a, 1 = b).
fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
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
    if h < 0.25 {
        blend(SAND, GRASS, h / 0.25)
    } else if h < 0.55 {
        blend(GRASS, ROCK, (h - 0.25) / 0.30)
    } else if h < 0.8 {
        blend(ROCK, SNOW, (h - 0.55) / 0.25)
    } else {
        SNOW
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

/// Build the terrain mesh for `config`, sampling `source`.
///
/// Grid is centred on the origin, y-up, `resolution` quads per side
/// (clamped to [`MIN_RESOLUTION`]..=[`MAX_RESOLUTION`] so a wild config
/// can't allocate the moon). Vertex colours carry the landscape paint
/// (Bevy's PBR multiplies them over the material automatically) with
/// steeper slopes darkened for extra relief.
pub fn build_terrain_mesh(config: &TerrainConfig, source: &dyn HeightSource) -> Mesh {
    let res = config.resolution.clamp(MIN_RESOLUTION, MAX_RESOLUTION) as usize;
    let n = res + 1; // verts per side
    let cell_x = config.size.x / res as f32;
    let cell_z = config.size.y / res as f32;

    let mut positions = Vec::with_capacity(n * n);
    let mut normals = Vec::with_capacity(n * n);
    let mut uvs = Vec::with_capacity(n * n);
    let mut colors = Vec::with_capacity(n * n);

    for iz in 0..n {
        for ix in 0..n {
            // World-space sample point, grid centred on the origin.
            let x = -config.size.x * 0.5 + ix as f32 * cell_x;
            let z = -config.size.y * 0.5 + iz as f32 * cell_z;
            let h = source.height(x, z);
            let normal = sample_normal(source, x, z, cell_x.min(cell_z));
            // Normalised height for paint (guard a zero-scale config).
            let h01 = if config.height_scale > 0.0 {
                (h / config.height_scale).clamp(0.0, 1.0)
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

    // Palette pins: valleys sandy, peaks snowy, mids grassy-ish.
    #[test]
    fn palette_pins_to_height() {
        let sand = color_for_height(0.0);
        let grass = color_for_height(0.4);
        let snow = color_for_height(1.0);
        assert!(sand[0] > sand[2], "valley should be sandy, got {:?}", sand);
        assert!(grass[1] > grass[0], "midland should be green, got {:?}", grass);
        assert!(snow[0] > 0.9 && snow[1] > 0.9, "peak should be snowy, got {:?}", snow);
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
}
