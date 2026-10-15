//! Authored heightmaps: the hand-made half of the map system.
//!
//! A map may ship a height grid (one big heightfield covering the whole
//! footprint, row-major from the min-z row — the same order the mesher
//! walks). When present and well-formed it is authoritative; when missing
//! or corrupt the map falls back to seeded noise with a warning, never a
//! crash. [`GridHeightSource`] samples the grid with bilinear interpolation
//! so authored land shades exactly as smoothly as noise land.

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
        self.grid.sample(x, z)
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
}
