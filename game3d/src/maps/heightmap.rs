//! Authored heightmaps: the hand-made half of the map system.
//!
//! A map may ship a height grid (one big heightfield covering the whole
//! footprint, row-major from the min-z row — the same order the mesher
//! walks). When present and well-formed it is authoritative; when missing
//! or corrupt the map falls back to seeded noise with a warning, never a
//! crash. [`GridHeightSource`] samples the same triangles used by the mesh.

use bevy::prelude::*;

use crate::terrain::HeightSource;

/// Authored height grid: `nx` by `ny` verts, row-major from the min corner
/// (`heights[iz * nx + ix]`), `cell` world units apart, starting at `origin`.
/// Non-square maps (4x9 tiles) just have non-square grids.
#[derive(Clone, Debug)]
pub struct HeightGrid {
    pub origin: Vec2,
    pub cell: f32,
    pub nx: usize,
    pub ny: usize,
    pub heights: Vec<f32>,
}

impl HeightGrid {
    /// Bilinear sample in world coords, clamped to the grid edges (asking
    /// outside the map gives the border height, never garbage).
    pub fn sample(&self, x: f32, z: f32) -> f32 {
        if self.nx == 0 || self.ny == 0 || self.heights.is_empty() {
            return 0.0;
        }
        let gx = ((x - self.origin.x) / self.cell).clamp(0.0, (self.nx - 1) as f32);
        let gz = ((z - self.origin.y) / self.cell).clamp(0.0, (self.ny - 1) as f32);
        let x0 = gx.floor() as usize;
        let z0 = gz.floor() as usize;
        let x1 = (x0 + 1).min(self.nx - 1);
        let z1 = (z0 + 1).min(self.ny - 1);
        let fx = gx - x0 as f32;
        let fz = gz - z0 as f32;
        let at = |ix: usize, iz: usize| self.heights[iz * self.nx + ix];
        (at(x0, z0) * (1.0 - fx) + at(x1, z0) * fx) * (1.0 - fz)
            + (at(x0, z1) * (1.0 - fx) + at(x1, z1) * fx) * fz
    }

    /// Sample the same pair of triangles used by the terrain mesh.
    pub fn sample_surface(&self, x: f32, z: f32) -> f32 {
        if self.nx == 0 || self.ny == 0 || self.heights.is_empty() {
            return 0.0;
        }
        let gx = ((x - self.origin.x) / self.cell).clamp(0.0, (self.nx - 1) as f32);
        let gz = ((z - self.origin.y) / self.cell).clamp(0.0, (self.ny - 1) as f32);
        let x0 = gx.floor() as usize;
        let z0 = gz.floor() as usize;
        let x1 = (x0 + 1).min(self.nx - 1);
        let z1 = (z0 + 1).min(self.ny - 1);
        let fx = gx - x0 as f32;
        let fz = gz - z0 as f32;
        let at = |ix: usize, iz: usize| self.heights[iz * self.nx + ix];
        if fx + fz <= 1.0 {
            at(x0, z0) * (1.0 - fx - fz) + at(x1, z0) * fx + at(x0, z1) * fz
        } else {
            at(x1, z1) * (fx + fz - 1.0) + at(x1, z0) * (1.0 - fz) + at(x0, z1) * (1.0 - fx)
        }
    }
}

/// A [`HeightGrid`] speaking the [`HeightSource`] dialect, so authored land
/// plugs into the mesher, the player ground-clamp, and future physics with
/// zero special-casing.
#[derive(Clone, Debug)]
pub struct GridHeightSource {
    pub grid: HeightGrid,
}

impl HeightSource for GridHeightSource {
    fn height(&self, x: f32, z: f32) -> f32 {
        self.grid.sample_surface(x, z)
    }
}

/// World-editor terrain sculpt operation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrushOp {
    /// Push land up.
    #[default]
    Raise,
    /// Push land down.
    Lower,
    /// Ease land toward the height under the brush centre.
    Flatten,
    /// Ease land toward its local average (melts spikes and steps).
    Smooth,
    /// Add stable, spatially varied detail without runtime randomness.
    Roughen,
}

impl HeightGrid {
    /// Dab a sculpt brush: cells inside `radius` of `center` move with a
    /// smooth falloff (full at the middle, zero at the rim). `rate` is
    /// height units per second at the centre (callers scale by frame dt).
    /// Flatten targets the live centre height; smooth blends toward the
    /// 3x3 neighbourhood average read from the pre-dab grid. Roughen adds
    /// a deterministic per-vertex noise field, so the same stroke always
    /// produces the same detail. Pure grid math — tests pin it.
    pub fn apply_brush(&mut self, center: Vec2, radius: f32, rate: f32, dt: f32, op: BrushOp) {
        let radius = radius.max(0.0);
        if radius <= 0.0 || dt <= 0.0 || rate <= 0.0 {
            return;
        }
        if self.nx == 0 || self.ny == 0 || self.heights.is_empty() {
            return;
        }
        // Cell range overlapped by the brush disc, clamped to the grid.
        let min_ix = ((center.x - radius - self.origin.x) / self.cell)
            .floor()
            .max(0.0) as usize;
        let max_ix = ((center.x + radius - self.origin.x) / self.cell)
            .ceil()
            .min((self.nx - 1) as f32) as usize;
        let min_iz = ((center.y - radius - self.origin.y) / self.cell)
            .floor()
            .max(0.0) as usize;
        let max_iz = ((center.y + radius - self.origin.y) / self.cell)
            .ceil()
            .min((self.ny - 1) as f32) as usize;
        if min_ix > max_ix || min_iz > max_iz {
            return;
        }
        // Smooth reads neighbours, so it works off a pre-dab snapshot of
        // the touched region (cheap: one small Vec per dab).
        let snapshot = if op == BrushOp::Smooth {
            Some(self.heights.clone())
        } else {
            None
        };
        let target = self.sample_surface(center.x, center.y);
        let at = |heights: &[f32], ix: usize, iz: usize| heights[iz * self.nx + ix];
        for iz in min_iz..=max_iz {
            for ix in min_ix..=max_ix {
                let wx = self.origin.x + ix as f32 * self.cell;
                let wz = self.origin.y + iz as f32 * self.cell;
                let dist = Vec2::new(wx - center.x, wz - center.y).length();
                if dist > radius {
                    continue;
                }
                // Smooth falloff: 1 at centre, 0 at rim.
                let t = 1.0 - (dist / radius).powi(2);
                let idx = iz * self.nx + ix;
                match op {
                    BrushOp::Raise => self.heights[idx] += rate * dt * t,
                    BrushOp::Lower => self.heights[idx] -= rate * dt * t,
                    BrushOp::Flatten => {
                        let h = self.heights[idx];
                        self.heights[idx] = h + (target - h) * (rate * dt * t).min(1.0);
                    }
                    BrushOp::Smooth => {
                        let before = snapshot.as_ref().unwrap();
                        let mut sum = 0.0;
                        let mut count = 0;
                        for dz in -1..=1 {
                            for dx in -1..=1 {
                                let nx = ix as isize + dx;
                                let nz = iz as isize + dz;
                                if nx >= 0
                                    && nz >= 0
                                    && (nx as usize) < self.nx
                                    && (nz as usize) < self.ny
                                {
                                    sum += at(before, nx as usize, nz as usize);
                                    count += 1;
                                }
                            }
                        }
                        let h = self.heights[idx];
                        let avg = sum / count as f32;
                        self.heights[idx] = h + (avg - h) * (rate * dt * t).min(1.0);
                    }
                    BrushOp::Roughen => {
                        self.heights[idx] += roughen_noise(ix, iz) * rate * 0.25 * dt * t;
                    }
                }
            }
        }
    }
}

// Stable integer hash gives each grid vertex a repeatable noise value; no
// RNG state means reloads and replays of the same sculpt stroke agree.
fn roughen_noise(ix: usize, iz: usize) -> f32 {
    let mut hash =
        (ix as u32).wrapping_mul(0x9E37_79B9) ^ (iz as u32).wrapping_mul(0x85EB_CA6B) ^ 0xA511_E9B3;
    hash ^= hash >> 16;
    hash = hash.wrapping_mul(0x7FEB_352D);
    hash ^= hash >> 15;
    hash = hash.wrapping_mul(0x846C_A68B);
    hash ^= hash >> 16;
    (hash as f32 / u32::MAX as f32) * 2.0 - 1.0
}

/// Bake any [`HeightSource`] (usually noise) into an editable [`HeightGrid`]
/// over `total` footprint from `origin`, `nx` by `ny` verts. This is how a
/// procedural map becomes sculptable the moment the editor opens.
pub fn bake_grid(
    origin: Vec2,
    total: Vec2,
    nx: usize,
    ny: usize,
    source: &dyn HeightSource,
) -> HeightGrid {
    let nx = nx.max(2);
    let ny = ny.max(2);
    let cell = total.x / (nx - 1) as f32;
    let mut heights = Vec::with_capacity(nx * ny);
    for iz in 0..ny {
        for ix in 0..nx {
            heights.push(source.height(origin.x + ix as f32 * cell, origin.y + iz as f32 * cell));
        }
    }
    HeightGrid {
        origin,
        cell,
        nx,
        ny,
        heights,
    }
}

/// Parse a heights CSV: one row per line, comma-separated finite floats,
/// every row the same length. Returns rows (caller checks the size against
/// the map's chunk grid). Lenient about whitespace/blank lines, strict
/// about ragged or non-numeric data (an `Err` string says what broke).
pub fn parse_heights_csv(text: &str) -> Result<Vec<Vec<f32>>, String> {
    let mut rows: Vec<Vec<f32>> = Vec::new();
    for (line_no, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut row = Vec::new();
        for cell in line.split(',') {
            let cell = cell.trim();
            if cell.is_empty() {
                continue;
            }
            match cell.parse::<f32>() {
                Ok(v) if v.is_finite() => row.push(v),
                _ => {
                    return Err(format!(
                        "heights.csv line {}: {:?} is not a number",
                        line_no + 1,
                        cell
                    ));
                }
            }
        }
        if row.is_empty() {
            continue;
        }
        if let Some(first) = rows.first() {
            if first.len() != row.len() {
                return Err(format!(
                    "heights.csv line {}: ragged row ({} values, expected {})",
                    line_no + 1,
                    row.len(),
                    first.len()
                ));
            }
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Err("heights.csv has no data rows".to_string());
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_sampling_matches_both_mesh_triangles() {
        let grid = HeightGrid {
            origin: Vec2::ZERO,
            cell: 1.0,
            nx: 2,
            ny: 2,
            heights: vec![0.0, 0.0, 0.0, 4.0],
        };
        assert_eq!(grid.sample_surface(0.25, 0.25), 0.0);
        assert_eq!(grid.sample_surface(0.75, 0.75), 2.0);
        assert_eq!(grid.sample(0.25, 0.25), 0.25);
    }

    // Clean CSV parses to rows.
    #[test]
    fn parses_clean_csv() {
        let rows = parse_heights_csv("1, 2.5\n3,4\n").unwrap();
        assert_eq!(rows, vec![vec![1.0, 2.5], vec![3.0, 4.0]]);
    }

    // Ragged rows and garbage cells explain themselves.
    #[test]
    fn rejects_ragged_and_garbage() {
        assert!(parse_heights_csv("1,2\n3\n").is_err());
        assert!(parse_heights_csv("1,banana\n").is_err());
        assert!(parse_heights_csv("1,inf\n").is_err());
        assert!(parse_heights_csv("\n  \n").is_err());
    }

    // Bilinear middle of a 2x2 grid is the average of the corners.
    #[test]
    fn bilinear_hits_corners_and_middle() {
        let grid = HeightGrid {
            origin: Vec2::ZERO,
            cell: 1.0,
            nx: 2,
            ny: 2,
            heights: vec![0.0, 2.0, 4.0, 6.0],
        };
        assert_eq!(grid.sample(0.0, 0.0), 0.0);
        assert_eq!(grid.sample(1.0, 0.0), 2.0);
        assert_eq!(grid.sample(0.0, 1.0), 4.0);
        assert_eq!(grid.sample(1.0, 1.0), 6.0);
        assert!((grid.sample(0.5, 0.5) - 3.0).abs() < 1e-6);
    }

    // Sampling outside clamps to the border (never garbage, never panic).
    #[test]
    fn outside_clamps_to_border() {
        let grid = HeightGrid {
            origin: Vec2::ZERO,
            cell: 1.0,
            nx: 2,
            ny: 2,
            heights: vec![1.0, 2.0, 3.0, 4.0],
        };
        assert_eq!(grid.sample(-99.0, -99.0), 1.0);
        assert_eq!(grid.sample(99.0, 99.0), 4.0);
    }

    fn flat_grid() -> HeightGrid {
        HeightGrid {
            origin: Vec2::new(-2.0, -2.0),
            cell: 1.0,
            nx: 5,
            ny: 5,
            heights: vec![1.0; 25],
        }
    }

    // Raise bumps the middle, fades to the rim, spares the outside.
    #[test]
    fn raise_bumps_middle() {
        let mut grid = flat_grid();
        grid.apply_brush(Vec2::ZERO, 1.5, 2.0, 0.5, BrushOp::Raise);
        // Centre cell (0,0) sits at index (2,2).
        assert!((grid.heights[2 * 5 + 2] - 2.0).abs() < 1e-5);
        // Corner cells are outside the 1.5 disc — untouched.
        assert_eq!(grid.heights[0], 1.0);
        assert_eq!(grid.heights[24], 1.0);
    }

    // Lower digs; zero/negative rates and radii are safe no-ops.
    #[test]
    fn lower_digs_and_guards_hold() {
        let mut grid = flat_grid();
        grid.apply_brush(Vec2::ZERO, 1.5, 2.0, 0.5, BrushOp::Lower);
        assert!(grid.heights[2 * 5 + 2] < 1.0);
        let before = grid.heights.clone();
        grid.apply_brush(Vec2::ZERO, 0.0, 2.0, 0.5, BrushOp::Raise);
        grid.apply_brush(Vec2::ZERO, 1.5, 0.0, 0.5, BrushOp::Raise);
        grid.apply_brush(Vec2::new(99.0, 99.0), 1.5, 2.0, 0.5, BrushOp::Raise);
        assert_eq!(grid.heights, before);
    }

    // Flatten pulls a slope toward the centre height (variance shrinks).
    #[test]
    fn flatten_levels_toward_centre() {
        let mut grid = HeightGrid {
            origin: Vec2::new(-2.0, -2.0),
            cell: 1.0,
            nx: 5,
            ny: 5,
            heights: (0..25).map(|i| i as f32).collect(),
        };
        let variance = |h: &[f32]| {
            let mean = h.iter().sum::<f32>() / h.len() as f32;
            h.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / h.len() as f32
        };
        let before = variance(&grid.heights);
        grid.apply_brush(Vec2::ZERO, 10.0, 5.0, 1.0, BrushOp::Flatten);
        assert!(variance(&grid.heights) < before);
    }

    // Smooth melts a spike without touching flat neighbours much.
    #[test]
    fn smooth_melts_spikes() {
        let mut grid = flat_grid();
        grid.heights[2 * 5 + 2] = 9.0;
        grid.apply_brush(Vec2::ZERO, 1.5, 5.0, 1.0, BrushOp::Smooth);
        assert!(grid.heights[2 * 5 + 2] < 9.0);
        assert!(grid.heights[2 * 5 + 2] > 1.0);
    }

    // Roughening is deterministic, varies nearby vertices, and respects the
    // brush boundary so repeated strokes are reproducible and undoable.
    #[test]
    fn roughen_is_deterministic_and_local() {
        let mut first = flat_grid();
        let mut second = flat_grid();
        first.apply_brush(Vec2::ZERO, 1.5, 2.0, 1.0, BrushOp::Roughen);
        second.apply_brush(Vec2::ZERO, 1.5, 2.0, 1.0, BrushOp::Roughen);
        assert_eq!(first.heights, second.heights);
        assert_eq!(first.heights[0], 1.0);
        assert!(first.heights[2 * 5 + 2] != first.heights[2 * 5 + 1]);
        assert!(first.heights.iter().all(|height| height.is_finite()));
    }

    // Baking samples the source across the whole footprint.
    #[test]
    fn bake_covers_footprint() {
        use crate::terrain::height_source::FlatHeightSource;
        let grid = bake_grid(
            Vec2::new(-5.0, -5.0),
            Vec2::new(10.0, 10.0),
            3,
            3,
            &FlatHeightSource { height: 2.5 },
        );
        assert_eq!((grid.nx, grid.ny), (3, 3));
        assert!(grid.heights.iter().all(|h| (*h - 2.5).abs() < 1e-6));
        assert!((grid.sample(-5.0, -5.0) - 2.5).abs() < 1e-6);
        assert!((grid.sample(5.0, 5.0) - 2.5).abs() < 1e-6);
    }
}
