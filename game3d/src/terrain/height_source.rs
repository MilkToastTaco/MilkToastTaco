//! Height sources: the "what shape is the land?" half of the terrain system.
//!
//! Everything here is pure (no Bevy) so height math stays unit-testable
//! without opening a window. The [`HeightSource`] trait is the seam the
//! future 3D-density / marching-cubes approach will plug into: a new
//! source (or a whole new mesher beside `mesh.rs`) can be added without
//! touching the existing ones.
//!
//! Current approach: heightmap (one height per x/z point). Smooth shading
//! in the mesher makes the grid read as smooth rolling land instead of
//! blocky steps — the simple stepping stone toward smooth voxels.

/// Anything that can answer "how high is the land at (x, z)?" in world
/// units. Implement this to add new terrain shapes (noises, islands,
/// hand-painted maps, ...); the mesher only ever talks to this trait.
/// `Send + Sync` so sources can live in shared resources (one active
/// source sampled by terrain, player, and future physics alike).
pub trait HeightSource: Send + Sync {
    fn height(&self, x: f32, z: f32) -> f32;
}

/// Flat land at one fixed height. Useful as a neutral default, for tests,
/// and as the "off switch" when something else owns the landscape.
#[derive(Clone, Copy, Debug)]
pub struct FlatHeightSource {
    /// World-space height of the whole plane.
    pub height: f32,
}

impl HeightSource for FlatHeightSource {
    fn height(&self, _x: f32, _z: f32) -> f32 {
        self.height
    }
}

/// Rolling-hill land from seeded fractal value noise. Deterministic: the
/// same `(x, z, seed)` always gives the same height, so worlds are
/// reproducible and `T` (new seed) in the demo always shows fresh land.
#[derive(Clone, Copy, Debug)]
pub struct NoiseHeightSource {
    /// World-space amplitude: heights land roughly in `0..=height_scale`.
    pub height_scale: f32,
    /// Random seed — change it for a whole new landscape.
    pub seed: u32,
    /// Fractal detail layers (more = bumpier, slower). Sensible: 1..=8.
    pub octaves: u32,
}

impl HeightSource for NoiseHeightSource {
    fn height(&self, x: f32, z: f32) -> f32 {
        // fbm() is 0..=1-ish; scale it into world height. Clamp keeps one
        // rogue octave sum from poking through the sky or the floor.
        (fbm(x * 0.06, z * 0.06, self.octaves(), self.seed) * self.height_scale)
            .clamp(0.0, self.height_scale.max(0.0))
    }
}

impl NoiseHeightSource {
    // Garbage in, rolling hills out: clamp octaves to a sane range so a
    // wild config value can't hang mesh generation.
    fn octaves(&self) -> u32 {
        self.octaves.clamp(1, 8)
    }
}

// Deterministic 0..=1 hash of one integer lattice point. Plain integer
// math (no floats until the final divide), so it is stable across
// platforms — the same seed makes the same world everywhere.
fn hash2(x: i32, z: i32, seed: u32) -> f32 {
    let mut h = seed
        .wrapping_add((x as u32).wrapping_mul(374761393))
        .wrapping_add((z as u32).wrapping_mul(668265263));
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^= h >> 16;
    (h as f32) / (u32::MAX as f32)
}

// Softerstep fade so lattice corners blend without visible grid creases.
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

// Smooth value noise in 0..=1: hash the four surrounding lattice points
// and blend. `x`/`z` are in noise space (caller pre-scales world coords).
fn value_noise(x: f32, z: f32, seed: u32) -> f32 {
    let x0 = x.floor() as i32;
    let z0 = z.floor() as i32;
    let fx = fade(x - x0 as f32);
    let fz = fade(z - z0 as f32);
    let a = hash2(x0, z0, seed);
    let b = hash2(x0 + 1, z0, seed);
    let c = hash2(x0, z0 + 1, seed);
    let d = hash2(x0 + 1, z0 + 1, seed);
    // Bilinear blend of the four corners.
    (a * (1.0 - fx) + b * fx) * (1.0 - fz) + (c * (1.0 - fx) + d * fx) * fz
}

// Fractal Brownian motion: stack octaves of value noise (each double the
// frequency, half the amplitude) for hills-on-hills. Normalised back to
// roughly 0..=1 by the amplitude sum.
fn fbm(x: f32, z: f32, octaves: u32, seed: u32) -> f32 {
    let mut total = 0.0;
    let mut amplitude = 0.5;
    let mut frequency = 1.0;
    let mut norm = 0.0;
    for i in 0..octaves.clamp(1, 8) {
        total += value_noise(x * frequency, z * frequency, seed.wrapping_add(i * 101)) * amplitude;
        norm += amplitude;
        amplitude *= 0.5;
        frequency *= 2.0;
    }
    total / norm
}

#[cfg(test)]
mod tests {
    use super::*;

    // Same input, same output — worlds must be reproducible.
    #[test]
    fn noise_is_deterministic() {
        let src = NoiseHeightSource { height_scale: 4.0, seed: 1337, octaves: 4 };
        assert_eq!(src.height(1.5, -2.5), src.height(1.5, -2.5));
    }

    // Different seeds grow different land.
    #[test]
    fn different_seeds_differ() {
        let a = NoiseHeightSource { height_scale: 4.0, seed: 1, octaves: 4 };
        let b = NoiseHeightSource { height_scale: 4.0, seed: 2, octaves: 4 };
        // Sample a few points; at least one must differ.
        let diff = [(0.0, 0.0), (3.1, 7.7), (-5.0, 2.2), (9.9, -9.9)]
            .iter()
            .any(|(x, z)| (a.height(*x, *z) - b.height(*x, *z)).abs() > 1e-4);
        assert!(diff, "different seeds should grow different land");
    }

    // Heights stay inside the configured 0..=scale band.
    #[test]
    fn heights_stay_in_band() {
        let src = NoiseHeightSource { height_scale: 4.0, seed: 7, octaves: 5 };
        for i in 0..200 {
            let h = src.height(i as f32 * 0.37, i as f32 * -0.53);
            assert!((0.0..=4.0).contains(&h), "height {} out of band", h);
        }
    }

    // Flat source is flat (mesher test baseline).
    #[test]
    fn flat_is_flat() {
        let src = FlatHeightSource { height: 2.5 };
        assert_eq!(src.height(0.0, 0.0), 2.5);
        assert_eq!(src.height(999.0, -999.0), 2.5);
    }

    // Hash covers the full 0..=1 range (not stuck in a corner).
    #[test]
    fn hash_covers_unit_range() {
        let mut min = 1.0f32;
        let mut max = 0.0f32;
        for i in 0..500 {
            let h = hash2(i, i * 31, 99);
            min = min.min(h);
            max = max.max(h);
        }
        assert!(min < 0.1, "hash min {} too high", min);
        assert!(max > 0.9, "hash max {} too low", max);
    }
}
