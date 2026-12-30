//! Legacy sampled density fields and Surface Nets mesh extraction.
//!
//! Kept for legacy callers and tests; live terrain and map saves use heights.
//! Positive values are solid and negative values are empty.

#[cfg(test)]
use std::borrow::Cow;
#[cfg(test)]
use std::collections::BTreeMap;
use std::ops::Range;

use bevy::prelude::*;
use bevy::render::mesh::{Indices, PrimitiveTopology};

use super::height_source::HeightSource;
use super::{TerrainConfig, chunk_count};
#[cfg(test)]
use crate::world_chunks::ChunkCoord;
use crate::world_chunks::{CHUNK_SIZE_METRES, WorldChunk, WorldChunkNeighborhood};

pub const MAX_DENSITY_SAMPLES: usize = 16_000_000;
const TERRAIN_TEXTURE_SCALE: f32 = 0.35;
const DENSITY_MAGIC: &[u8; 8] = b"MTTDENS1";

/// A regular 3D scalar field. Density is stored x-fastest, then z, then y.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct DensityVolume {
    pub origin: Vec3,
    pub spacing: Vec3,
    pub dimensions: [usize; 3],
    samples: Vec<f32>,
}

impl Default for DensityVolume {
    fn default() -> Self {
        Self {
            origin: Vec3::splat(-1.0),
            spacing: Vec3::ONE,
            dimensions: [2, 4, 2],
            samples: vec![
                2.0, 2.0, 2.0, 2.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0, -1.0, -1.0, -1.0,
            ],
        }
    }
}

impl DensityVolume {
    /// Validate and create a density field from row-major voxel samples.
    pub fn new(
        origin: Vec3,
        spacing: Vec3,
        dimensions: [usize; 3],
        samples: Vec<f32>,
    ) -> Result<Self, String> {
        if !origin.is_finite()
            || !spacing.is_finite()
            || spacing.min_element() <= 0.0
            || dimensions.iter().any(|dimension| *dimension < 2)
        {
            return Err("density volume has invalid origin, spacing, or dimensions".to_string());
        }
        let expected = dimensions
            .iter()
            .try_fold(1usize, |total, dimension| total.checked_mul(*dimension))
            .ok_or_else(|| "density volume dimensions overflow".to_string())?;
        if expected > MAX_DENSITY_SAMPLES {
            return Err(format!(
                "density volume has {expected} samples; limit is {MAX_DENSITY_SAMPLES}"
            ));
        }
        if samples.len() != expected {
            return Err(format!(
                "density volume has {} samples; expected {expected}",
                samples.len()
            ));
        }
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err("density volume contains a non-finite sample".to_string());
        }
        Ok(Self {
            origin,
            spacing,
            dimensions,
            samples,
        })
    }

    /// Decode a versioned density file. The validated constructor enforces
    /// bounds and rejects malformed or non-finite persisted data.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        const HEADER_SIZE: usize = 8 + 6 * 4 + 3 * 4;
        if bytes.len() < HEADER_SIZE || &bytes[..8] != DENSITY_MAGIC {
            return Err("density file has an unknown or incomplete header".to_string());
        }
        let mut offset = 8;
        let mut read_f32 = || {
            let value = f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
            offset += 4;
            value
        };
        let origin = Vec3::new(read_f32(), read_f32(), read_f32());
        let spacing = Vec3::new(read_f32(), read_f32(), read_f32());
        let mut dimensions = [0usize; 3];
        for dimension in &mut dimensions {
            *dimension = u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
            offset += 4;
        }
        let count = dimensions
            .iter()
            .try_fold(1usize, |total, dimension| total.checked_mul(*dimension))
            .ok_or_else(|| "density dimensions overflow".to_string())?;
        if count > MAX_DENSITY_SAMPLES {
            return Err(format!(
                "density file contains {count} samples; limit is {MAX_DENSITY_SAMPLES}"
            ));
        }
        let expected =
            offset
                .checked_add(count.checked_mul(4).ok_or_else(|| {
                    "density file sample count overflows its byte length".to_string()
                })?)
                .ok_or_else(|| "density file length overflows".to_string())?;
        if bytes.len() != expected {
            return Err(format!(
                "density file has {} bytes; expected {expected}",
                bytes.len()
            ));
        }
        let samples = bytes[offset..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|raw| f32::from_le_bytes(*raw))
            .collect();
        Self::new(origin, spacing, dimensions, samples)
    }

    /// Encode exact field bounds, spacing, dimensions, and samples.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(44 + self.samples.len() * 4);
        bytes.extend_from_slice(DENSITY_MAGIC);
        for value in self
            .origin
            .to_array()
            .into_iter()
            .chain(self.spacing.to_array())
        {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for dimension in self.dimensions {
            bytes.extend_from_slice(&(dimension as u32).to_le_bytes());
        }
        for sample in &self.samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    /// Number of stored lattice samples.
    pub fn sample_count(&self) -> usize {
        self.samples.len()
    }

    /// Restore a set of changed samples, used by the editor's stroke undo.
    pub fn sample_position(&self, index: usize) -> Option<Vec3> {
        let [nx, _, nz] = self.dimensions;
        if index >= self.samples.len() {
            return None;
        }
        let x = index % nx;
        let z = (index / nx) % nz;
        let y = index / (nx * nz);
        Some(
            self.origin
                + Vec3::new(
                    x as f32 * self.spacing.x,
                    y as f32 * self.spacing.y,
                    z as f32 * self.spacing.z,
                ),
        )
    }

    /// Restore samples by world position so undo remains valid if a stroke
    /// caused the vertical field to grow.
    pub fn restore_samples(&mut self, values: &[(Vec3, f32)]) {
        let [nx, ny, nz] = self.dimensions;
        for (position, value) in values {
            let grid = (*position - self.origin) / self.spacing;
            let x = grid.x.round();
            let y = grid.y.round();
            let z = grid.z.round();
            if x < 0.0 || y < 0.0 || z < 0.0 || x >= nx as f32 || y >= ny as f32 || z >= nz as f32 {
                continue;
            }
            let index = self.sample_index(x as usize, y as usize, z as usize);
            self.samples[index] = *value;
        }
    }

    /// Shift complete vertical columns, preserving any caves or overhangs.
    /// Returned values contain the samples' pre-edit world positions.
    pub fn offset_columns(
        &mut self,
        offsets: &[(usize, usize, f32)],
    ) -> Result<Vec<(Vec3, f32)>, String> {
        let [nx, ny, nz] = self.dimensions;
        let top = self.origin.y + (ny - 1) as f32 * self.spacing.y;
        let mut min_y = self.origin.y;
        let mut max_y = top;
        for &(x, z, delta) in offsets {
            if x >= nx || z >= nz || !delta.is_finite() || delta == 0.0 {
                continue;
            }
            let bottom_density = self.get(x, 0, z) + delta;
            let top_density = self.get(x, ny - 1, z) + delta;
            if bottom_density <= 0.0 {
                min_y = min_y.min(self.origin.y + bottom_density - self.spacing.y);
            }
            if top_density > 0.0 {
                max_y = max_y.max(top + top_density + self.spacing.y);
            }
        }
        self.ensure_vertical_range(min_y, max_y)?;
        let [nx, ny, nz] = self.dimensions;
        let mut changed = Vec::new();
        for (x, z, delta) in offsets {
            if *x >= nx || *z >= nz || !delta.is_finite() || *delta == 0.0 {
                continue;
            }
            for y in 0..ny {
                let index = self.sample_index(*x, y, *z);
                let Some(position) = self.sample_position(index) else {
                    continue;
                };
                changed.push((position, self.samples[index]));
                self.samples[index] += delta;
            }
        }
        Ok(changed)
    }

    /// Push or carve a spherical brush into the live scalar field. Returned
    /// values are the pre-edit samples needed for a compact undo record.
    pub fn apply_spherical_brush(
        &mut self,
        center: Vec3,
        radius: f32,
        strength: f32,
        dt: f32,
        add: bool,
    ) -> Result<Vec<(Vec3, f32)>, String> {
        if !center.is_finite() || !radius.is_finite() || !strength.is_finite() || !dt.is_finite() {
            return Err("density brush has non-finite parameters".to_string());
        }
        if radius <= 0.0 || strength <= 0.0 || dt <= 0.0 {
            return Ok(Vec::new());
        }
        self.ensure_vertical_range(center.y - radius, center.y + radius)?;
        let [nx, ny, nz] = self.dimensions;
        let grid_center = (center - self.origin) / self.spacing;
        let grid_radius = radius / self.spacing;
        let min_x = (grid_center.x - grid_radius.x).floor().max(0.0) as usize;
        let max_x = (grid_center.x + grid_radius.x).ceil().min((nx - 1) as f32) as usize;
        let min_y = (grid_center.y - grid_radius.y).floor().max(0.0) as usize;
        let max_y = (grid_center.y + grid_radius.y).ceil().min((ny - 1) as f32) as usize;
        let min_z = (grid_center.z - grid_radius.z).floor().max(0.0) as usize;
        let max_z = (grid_center.z + grid_radius.z).ceil().min((nz - 1) as f32) as usize;
        let radius_squared = radius * radius;
        let mut changed = Vec::new();
        for y in min_y..=max_y {
            for z in min_z..=max_z {
                for x in min_x..=max_x {
                    let position = self.origin
                        + Vec3::new(
                            x as f32 * self.spacing.x,
                            y as f32 * self.spacing.y,
                            z as f32 * self.spacing.z,
                        );
                    let distance_squared = position.distance_squared(center);
                    if distance_squared >= radius_squared {
                        continue;
                    }
                    let falloff = 1.0 - distance_squared / radius_squared;
                    let index = self.sample_index(x, y, z);
                    let previous = self.samples[index];
                    let delta = strength * dt * falloff;
                    self.samples[index] = if add {
                        previous + delta
                    } else {
                        previous - delta
                    };
                    changed.push((position, previous));
                }
            }
        }
        Ok(changed)
    }

    fn ensure_vertical_range(&mut self, min_y: f32, max_y: f32) -> Result<(), String> {
        let old_dimensions = self.dimensions;
        let old_bottom = self.origin.y;
        let old_top = old_bottom + (old_dimensions[1] - 1) as f32 * self.spacing.y;
        let prepend = ((old_bottom - min_y) / self.spacing.y).ceil().max(0.0) as usize;
        let append = ((max_y - old_top) / self.spacing.y).ceil().max(0.0) as usize;
        if prepend == 0 && append == 0 {
            return Ok(());
        }
        let new_height = old_dimensions[1]
            .checked_add(prepend)
            .and_then(|height| height.checked_add(append))
            .ok_or_else(|| "expanded density height overflows".to_string())?;
        let dimensions = [old_dimensions[0], new_height, old_dimensions[2]];
        let count = dimensions
            .iter()
            .try_fold(1usize, |total, dimension| total.checked_mul(*dimension))
            .ok_or_else(|| "expanded density dimensions overflow".to_string())?;
        if count > MAX_DENSITY_SAMPLES {
            return Err(format!(
                "expanded density volume needs {count} samples; limit is {MAX_DENSITY_SAMPLES}"
            ));
        }
        let mut samples = vec![0.0; count];
        let old_top_layer = old_dimensions[1] - 1;
        let layer_size = old_dimensions[0] * old_dimensions[2];
        for y in 0..new_height {
            let old_y = y as isize - prepend as isize;
            if old_y >= 0 && (old_y as usize) <= old_top_layer {
                let source = old_y as usize * layer_size;
                let dest = y * layer_size;
                samples[dest..dest + layer_size]
                    .copy_from_slice(&self.samples[source..source + layer_size]);
                continue;
            }
            for z in 0..old_dimensions[2] {
                for x in 0..old_dimensions[0] {
                    let value = if old_y < 0 {
                        self.get(x, 0, z) + (-old_y as f32) * self.spacing.y
                    } else {
                        self.get(x, old_top_layer, z)
                            - (old_y as usize - old_top_layer) as f32 * self.spacing.y
                    };
                    samples[(y * dimensions[2] + z) * dimensions[0] + x] = value;
                }
            }
        }
        self.origin.y -= prepend as f32 * self.spacing.y;
        self.dimensions = dimensions;
        self.samples = samples;
        Ok(())
    }

    /// Convert a height source to a bounded density field. The vertical
    /// sample spacing follows the horizontal grid and includes one empty
    /// and one solid layer beyond the source's surface range.
    pub fn from_height_source(
        config: &TerrainConfig,
        source: &dyn HeightSource,
    ) -> Result<Self, String> {
        let chunks = chunk_count(config);
        let resolution = config.resolution.clamp(1, 256) as usize;
        let cells_x = (chunks.x as usize)
            .checked_mul(resolution)
            .ok_or_else(|| "terrain width overflows density dimensions".to_string())?;
        let cells_z = (chunks.y as usize)
            .checked_mul(resolution)
            .ok_or_else(|| "terrain depth overflows density dimensions".to_string())?;
        let width = config.size.x;
        let depth = config.size.y;
        if !width.is_finite() || !depth.is_finite() || width <= 0.0 || depth <= 0.0 {
            return Err("terrain footprint must have finite positive dimensions".to_string());
        }
        let spacing_x = width / cells_x as f32;
        let spacing_z = depth / cells_z as f32;
        let spacing_y = spacing_x.min(spacing_z);
        if !spacing_x.is_finite() || !spacing_z.is_finite() || spacing_x <= 0.0 || spacing_z <= 0.0
        {
            return Err("terrain resolution produces invalid horizontal spacing".to_string());
        }
        let origin_x = -width * 0.5;
        let origin_z = -depth * 0.5;
        let samples_x = cells_x
            .checked_add(3)
            .ok_or_else(|| "terrain width overflows density dimensions".to_string())?;
        let samples_z = cells_z
            .checked_add(3)
            .ok_or_else(|| "terrain depth overflows density dimensions".to_string())?;
        let horizontal_samples = samples_x
            .checked_mul(samples_z)
            .ok_or_else(|| "terrain area overflows density dimensions".to_string())?;
        if horizontal_samples > MAX_DENSITY_SAMPLES {
            return Err(format!(
                "terrain needs {horizontal_samples} horizontal density samples; limit is {MAX_DENSITY_SAMPLES}"
            ));
        }
        let mut heights = Vec::with_capacity(horizontal_samples);
        let mut min_height = f32::INFINITY;
        let mut max_height = f32::NEG_INFINITY;
        for iz in 0..samples_z {
            let z = origin_z + (iz as f32 - 1.0) * spacing_z;
            for ix in 0..samples_x {
                let x = origin_x + (ix as f32 - 1.0) * spacing_x;
                let height = source.height(x, z);
                if !height.is_finite() {
                    return Err("height source returned a non-finite value".to_string());
                }
                min_height = min_height.min(height);
                max_height = max_height.max(height);
                heights.push(height);
            }
        }
        if !min_height.is_finite() || !max_height.is_finite() {
            return Err("height source produced an invalid terrain range".to_string());
        }
        let min_y = (min_height / spacing_y).floor() * spacing_y - spacing_y;
        let max_y = (max_height / spacing_y).ceil() * spacing_y + spacing_y;
        let cells_y_float = ((max_y - min_y) / spacing_y).ceil().max(2.0);
        if !min_y.is_finite()
            || !max_y.is_finite()
            || !cells_y_float.is_finite()
            || cells_y_float > MAX_DENSITY_SAMPLES as f32
        {
            return Err("height range exceeds the supported density volume".to_string());
        }
        let cells_y = cells_y_float as usize;
        let dimensions = [samples_x, cells_y + 1, samples_z];
        let sample_count = dimensions
            .iter()
            .try_fold(1usize, |total, dimension| total.checked_mul(*dimension))
            .ok_or_else(|| "density volume dimensions overflow".to_string())?;
        if sample_count > MAX_DENSITY_SAMPLES {
            return Err(format!(
                "terrain needs {sample_count} density samples; limit is {MAX_DENSITY_SAMPLES}"
            ));
        }
        let mut samples = Vec::with_capacity(sample_count);
        for iy in 0..=cells_y {
            let y = min_y + iy as f32 * spacing_y;
            for iz in 0..samples_z {
                let row = iz * samples_x;
                for ix in 0..samples_x {
                    samples.push(heights[row + ix] - y);
                }
            }
        }
        Self::new(
            Vec3::new(origin_x - spacing_x, min_y, origin_z - spacing_z),
            Vec3::new(spacing_x, spacing_y, spacing_z),
            dimensions,
            samples,
        )
    }

    /// Build a padded chunk volume from a height sampler. `origin` and
    /// `dimensions` describe the actual sampled bounds; callers include
    /// one horizontal sample beyond the chunk so boundary faces can use
    /// the same density values as their neighbour.
    pub fn from_height_sampler(
        origin: Vec3,
        spacing: Vec3,
        dimensions: [usize; 3],
        mut height_at: impl FnMut(f32, f32) -> Result<f32, String>,
    ) -> Result<Self, String> {
        if dimensions.iter().any(|dimension| *dimension < 2)
            || !origin.is_finite()
            || !spacing.is_finite()
            || spacing.min_element() <= 0.0
        {
            return Err("density volume has invalid origin, spacing, or dimensions".to_string());
        }
        let count = dimensions
            .iter()
            .try_fold(1usize, |total, dimension| total.checked_mul(*dimension))
            .ok_or_else(|| "density volume dimensions overflow".to_string())?;
        if count > MAX_DENSITY_SAMPLES {
            return Err(format!(
                "density volume has {count} samples; limit is {MAX_DENSITY_SAMPLES}"
            ));
        }
        let mut heights = Vec::with_capacity(dimensions[0] * dimensions[2]);
        for z in 0..dimensions[2] {
            for x in 0..dimensions[0] {
                let wx = origin.x + x as f32 * spacing.x;
                let wz = origin.z + z as f32 * spacing.z;
                let height = height_at(wx, wz)?;
                if !height.is_finite() {
                    return Err("height sampler returned a non-finite value".to_string());
                }
                heights.push(height);
            }
        }
        let mut samples = Vec::with_capacity(count);
        for y in 0..dimensions[1] {
            let wy = origin.y + y as f32 * spacing.y;
            for z in 0..dimensions[2] {
                let row = z * dimensions[0];
                for x in 0..dimensions[0] {
                    samples.push(heights[row + x] - wy);
                }
            }
        }
        Self::new(origin, spacing, dimensions, samples)
    }

    /// Sample one lattice point.
    pub fn get(&self, x: usize, y: usize, z: usize) -> f32 {
        self.samples[self.sample_index(x, y, z)]
    }

    /// Refresh density columns after a height-source edit. Returns true if
    /// the new surface has reached the vertical volume boundary.
    pub fn update_height_region(
        &mut self,
        source: &dyn HeightSource,
        x_cells: Range<usize>,
        z_cells: Range<usize>,
    ) -> Result<bool, String> {
        let [nx, ny, nz] = self.dimensions;
        let x_end = x_cells.end.min(nx);
        let z_end = z_cells.end.min(nz);
        let mut needs_rebuild = false;
        for z in z_cells.start.min(nz)..z_end {
            for x in x_cells.start.min(nx)..x_end {
                let wx = self.origin.x + x as f32 * self.spacing.x;
                let wz = self.origin.z + z as f32 * self.spacing.z;
                let height = source.height(wx, wz);
                if !height.is_finite() {
                    return Err("height source returned a non-finite value".to_string());
                }
                let bottom = self.origin.y;
                let top = bottom + (ny - 1) as f32 * self.spacing.y;
                needs_rebuild |=
                    height <= bottom + self.spacing.y || height >= top - self.spacing.y;
                for y in 0..ny {
                    let density = height - (bottom + y as f32 * self.spacing.y);
                    let index = self.sample_index(x, y, z);
                    self.samples[index] = density;
                }
            }
        }
        Ok(needs_rebuild)
    }

    /// Interpolated density at a world-space position; positions outside
    /// the volume clamp to the nearest sample.
    pub fn sample(&self, position: Vec3) -> f32 {
        let [nx, ny, nz] = self.dimensions;
        let grid = (position - self.origin) / self.spacing;
        let gx = grid.x.clamp(0.0, (nx - 1) as f32);
        let gy = grid.y.clamp(0.0, (ny - 1) as f32);
        let gz = grid.z.clamp(0.0, (nz - 1) as f32);
        let x0 = gx.floor() as usize;
        let y0 = gy.floor() as usize;
        let z0 = gz.floor() as usize;
        let x1 = (x0 + 1).min(nx - 1);
        let y1 = (y0 + 1).min(ny - 1);
        let z1 = (z0 + 1).min(nz - 1);
        let tx = gx - x0 as f32;
        let ty = gy - y0 as f32;
        let tz = gz - z0 as f32;
        let lower = lerp(
            lerp(self.get(x0, y0, z0), self.get(x1, y0, z0), tx),
            lerp(self.get(x0, y0, z1), self.get(x1, y0, z1), tx),
            tz,
        );
        let upper = lerp(
            lerp(self.get(x0, y1, z0), self.get(x1, y1, z0), tx),
            lerp(self.get(x0, y1, z1), self.get(x1, y1, z1), tx),
            tz,
        );
        lerp(lower, upper, ty)
    }

    /// Height of the highest density surface at world-space x/z.
    pub fn surface_height(&self, x: f32, z: f32) -> Option<f32> {
        let [nx, ny, nz] = self.dimensions;
        let gx = ((x - self.origin.x) / self.spacing.x).clamp(0.0, (nx - 1) as f32);
        let gz = ((z - self.origin.z) / self.spacing.z).clamp(0.0, (nz - 1) as f32);
        let x0 = gx.floor() as usize;
        let z0 = gz.floor() as usize;
        let x1 = (x0 + 1).min(nx - 1);
        let z1 = (z0 + 1).min(nz - 1);
        let tx = gx - x0 as f32;
        let tz = gz - z0 as f32;
        let layer = |y| {
            lerp(
                lerp(self.get(x0, y, z0), self.get(x1, y, z0), tx),
                lerp(self.get(x0, y, z1), self.get(x1, y, z1), tx),
                tz,
            )
        };
        let mut upper = layer(ny - 1);
        for y in (0..ny - 1).rev() {
            let lower = layer(y);
            if (lower > 0.0) != (upper > 0.0) {
                let t = (lower / (lower - upper)).clamp(0.0, 1.0);
                return Some(self.origin.y + (y as f32 + t) * self.spacing.y);
            }
            upper = lower;
        }
        None
    }

    fn sample_index(&self, x: usize, y: usize, z: usize) -> usize {
        (y * self.dimensions[2] + z) * self.dimensions[0] + x
    }

    fn gradient(&self, position: Vec3) -> Vec3 {
        let half_step = self.spacing * 0.5;
        Vec3::new(
            self.sample(position + Vec3::X * half_step.x)
                - self.sample(position - Vec3::X * half_step.x),
            self.sample(position + Vec3::Y * half_step.y)
                - self.sample(position - Vec3::Y * half_step.y),
            self.sample(position + Vec3::Z * half_step.z)
                - self.sample(position - Vec3::Z * half_step.z),
        )
    }
}

/// Build one map tile's Surface Nets mesh from the shared density field.
pub fn build_density_chunk_mesh(
    config: &TerrainConfig,
    volume: &DensityVolume,
    coord: IVec2,
) -> Result<Mesh, String> {
    let count = chunk_count(config);
    if coord.x < 0 || coord.y < 0 || coord.x >= count.x as i32 || coord.y >= count.y as i32 {
        return Err(format!(
            "terrain chunk ({}, {}) is outside the configured grid",
            coord.x, coord.y
        ));
    }
    let resolution = config.resolution.clamp(1, 256) as usize;
    let expected = [
        count.x as usize * resolution + 3,
        volume.dimensions[1],
        count.y as usize * resolution + 3,
    ];
    if volume.dimensions != expected {
        return Err(format!(
            "density volume dimensions {:?} do not match terrain grid {:?}",
            volume.dimensions, expected
        ));
    }
    let x0 = coord.x as usize * resolution + 1;
    let z0 = coord.y as usize * resolution + 1;
    build_surface_nets_mesh(
        volume,
        x0..x0 + resolution,
        z0..z0 + resolution,
        (0.0, config.height_scale),
    )
}

/// Copy a tile and its meshing/normal-sampling halo for background extraction without
/// cloning the entire editable map volume.
pub fn snapshot_density_chunk(
    config: &TerrainConfig,
    volume: &DensityVolume,
    coord: IVec2,
) -> Result<(DensityVolume, Range<usize>, Range<usize>), String> {
    let count = chunk_count(config);
    if coord.x < 0 || coord.y < 0 || coord.x >= count.x as i32 || coord.y >= count.y as i32 {
        return Err(format!(
            "terrain chunk ({}, {}) is outside the configured grid",
            coord.x, coord.y
        ));
    }
    let resolution = config.resolution.clamp(1, 256) as usize;
    let [nx, ny, nz] = volume.dimensions;
    if nx != count.x as usize * resolution + 3 || nz != count.y as usize * resolution + 3 {
        return Err("density volume dimensions do not match terrain grid".to_string());
    }
    let owned_x = coord.x as usize * resolution + 1;
    let owned_z = coord.y as usize * resolution + 1;
    let x0 = owned_x.saturating_sub(2);
    let z0 = owned_z.saturating_sub(2);
    let width = (owned_x + resolution + 3).min(nx) - x0;
    let depth = (owned_z + resolution + 3).min(nz) - z0;
    let mut samples = Vec::with_capacity(width * ny * depth);
    for y in 0..ny {
        for z in z0..z0 + depth {
            let start = volume.sample_index(x0, y, z);
            samples.extend_from_slice(&volume.samples[start..start + width]);
        }
    }
    let snapshot = DensityVolume {
        origin: volume.origin
            + Vec3::new(
                x0 as f32 * volume.spacing.x,
                0.0,
                z0 as f32 * volume.spacing.z,
            ),
        spacing: volume.spacing,
        dimensions: [width, ny, depth],
        samples,
    };
    let local_x = owned_x - x0;
    let local_z = owned_z - z0;
    Ok((
        snapshot,
        local_x..local_x + resolution,
        local_z..local_z + resolution,
    ))
}

/// Render a stored density volume directly, or convert an existing
/// height-only chunk before extracting its owned Surface Nets faces.
pub fn build_world_chunk_mesh(
    chunk: &WorldChunk,
    neighborhood: &WorldChunkNeighborhood,
    height_range: (f32, f32),
) -> Result<Mesh, String> {
    chunk.validate()?;
    if !height_range.0.is_finite() || !height_range.1.is_finite() || height_range.0 > height_range.1
    {
        return Err("persistent terrain height range is invalid".to_string());
    }
    let resolution = chunk.resolution.min(128) as usize;
    if let Some(volume) = &chunk.density {
        let spacing = (CHUNK_SIZE_METRES / resolution as f64) as f32;
        if volume.dimensions[0] != resolution + 3
            || volume.dimensions[2] != resolution + 3
            || (volume.spacing.x - spacing).abs() > 1e-3
            || (volume.spacing.z - spacing).abs() > 1e-3
            || (volume.origin.x + 500.0 + spacing).abs() > 1e-2
            || (volume.origin.z + 500.0 + spacing).abs() > 1e-2
        {
            return Err("persistent density field does not match its chunk grid".to_string());
        }
        return build_surface_nets_mesh(volume, 1..resolution + 1, 1..resolution + 1, height_range);
    }
    let volume = bake_world_chunk_density(chunk, neighborhood, height_range)?;
    build_surface_nets_mesh(&volume, 1..resolution + 1, 1..resolution + 1, height_range)
}

/// A common vertical grid and source fields for a loaded world neighborhood.
/// Persisted fields are never changed; shared samples are reconciled for rendering.
#[cfg(test)]
pub(crate) struct WorldDensityFields<'a> {
    sources: BTreeMap<ChunkCoord, Cow<'a, DensityVolume>>,
    resolution: usize,
    origin_y: f32,
    spacing_y: f32,
    height_samples: usize,
}

#[cfg(test)]
impl<'a> WorldDensityFields<'a> {
    pub(crate) fn new(
        neighborhood: &'a WorldChunkNeighborhood,
        height_range: (f32, f32),
    ) -> Result<Self, String> {
        let resolution = neighborhood
            .chunks
            .values()
            .next()
            .ok_or_else(|| "cannot prepare an empty neighborhood".to_string())?
            .resolution
            .min(128) as usize;
        let mut sources = BTreeMap::new();
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut spacing_y = f32::INFINITY;
        for (coord, chunk) in &neighborhood.chunks {
            chunk.validate()?;
            if chunk.resolution.min(128) as usize != resolution {
                return Err("world density chunks have incompatible horizontal resolutions".into());
            }
            let volume = match &chunk.density {
                Some(volume) => Cow::Borrowed(volume),
                None => Cow::Owned(bake_world_chunk_density(chunk, neighborhood, height_range)?),
            };
            min_y = min_y.min(volume.origin.y);
            max_y =
                max_y.max(volume.origin.y + volume.spacing.y * (volume.dimensions[1] - 1) as f32);
            spacing_y = spacing_y.min(volume.spacing.y);
            sources.insert(*coord, volume);
        }
        let origin_y = (min_y / spacing_y).floor() * spacing_y;
        let height_intervals = ((max_y - origin_y) / spacing_y).ceil();
        let side = resolution + 3;
        let max_height = MAX_DENSITY_SAMPLES / (side * side);
        if !origin_y.is_finite()
            || !height_intervals.is_finite()
            || height_intervals < 1.0
            || height_intervals >= max_height as f32
        {
            return Err("world density vertical grids require too many shared samples".into());
        }
        Ok(Self {
            sources,
            resolution,
            origin_y,
            spacing_y,
            height_samples: height_intervals as usize + 1,
        })
    }

    /// Build a render-only field with matching border and halo samples.
    pub(crate) fn chunk(&self, coord: ChunkCoord) -> Result<DensityVolume, String> {
        let source = self
            .sources
            .get(&coord)
            .ok_or_else(|| format!("missing world density chunk ({}, {})", coord.x, coord.z))?;
        let resolution = self.resolution as i64;
        let side = self.resolution + 3;
        let mut columns = Vec::with_capacity(side * side);
        for z in 0..side {
            for x in 0..side {
                let gx = coord.x as i64 * resolution + x as i64 - 1;
                let gz = coord.z as i64 * resolution + z as i64 - 1;
                let base_x = gx.div_euclid(resolution);
                let base_z = gz.div_euclid(resolution);
                let mut interior = Vec::new();
                let mut halo = Vec::new();
                for cz in base_z - 2..=base_z + 1 {
                    for cx in base_x - 2..=base_x + 1 {
                        let (Ok(cx), Ok(cz)) = (i32::try_from(cx), i32::try_from(cz)) else {
                            continue;
                        };
                        let Some(field) = self.sources.get(&ChunkCoord::new(cx, cz)) else {
                            continue;
                        };
                        let ix = gx - cx as i64 * resolution + 1;
                        let iz = gz - cz as i64 * resolution + 1;
                        if ix < 0 || iz < 0 || ix >= side as i64 || iz >= side as i64 {
                            continue;
                        }
                        let entry = (field.as_ref(), ix as usize, iz as usize);
                        if (1..=resolution + 1).contains(&ix) && (1..=resolution + 1).contains(&iz)
                        {
                            interior.push(entry);
                        } else {
                            halo.push(entry);
                        }
                    }
                }
                if interior.is_empty() {
                    // Use the same deterministic halo owner when only padding exists.
                    interior.extend(halo.into_iter().take(1));
                }
                if interior.is_empty() {
                    return Err(format!(
                        "missing density samples for world chunk ({}, {})",
                        coord.x, coord.z
                    ));
                }
                columns.push(interior);
            }
        }
        let mut samples = Vec::with_capacity(side * side * self.height_samples);
        let mut conflicts = 0usize;
        for y in 0..self.height_samples {
            let world_y = self.origin_y + y as f32 * self.spacing_y;
            for candidates in &columns {
                let mut sum = 0.0f64;
                let mut minimum = f32::INFINITY;
                let mut maximum = f32::NEG_INFINITY;
                for (field, x, z) in candidates {
                    let position = Vec3::new(
                        field.origin.x + *x as f32 * field.spacing.x,
                        world_y,
                        field.origin.z + *z as f32 * field.spacing.z,
                    );
                    let value = field.sample(position);
                    sum += value as f64;
                    minimum = minimum.min(value);
                    maximum = maximum.max(value);
                }
                if maximum - minimum > 0.0001 {
                    conflicts += 1;
                }
                samples.push((sum / candidates.len() as f64) as f32);
            }
        }
        if conflicts > 0 {
            crate::logging::warning(
                "world",
                &format!(
                    "Averaged {conflicts} differing shared density samples for rendering chunk ({}, {}); saved fields are unchanged",
                    coord.x, coord.z
                ),
            );
        }
        DensityVolume::new(
            Vec3::new(source.origin.x, self.origin_y, source.origin.z),
            Vec3::new(source.spacing.x, self.spacing_y, source.spacing.z),
            [side, self.height_samples, side],
            samples,
        )
    }
}

/// Convert legacy height storage into a reusable, padded density field.
/// Neighbour samples are used at the edge so migrated chunks align exactly.
pub fn bake_world_chunk_density(
    chunk: &WorldChunk,
    neighborhood: &WorldChunkNeighborhood,
    height_range: (f32, f32),
) -> Result<DensityVolume, String> {
    chunk.validate()?;
    if !height_range.0.is_finite() || !height_range.1.is_finite() || height_range.0 > height_range.1
    {
        return Err("persistent terrain height range is invalid".to_string());
    }
    let resolution = chunk.resolution.min(128) as usize;
    let spacing = (CHUNK_SIZE_METRES / resolution as f64) as f32;
    let vertical_spacing = spacing.max((height_range.1 - height_range.0).abs() / 64.0);
    let min_y = (height_range.0 / vertical_spacing).floor() * vertical_spacing - vertical_spacing;
    let max_y = (height_range.1 / vertical_spacing).ceil() * vertical_spacing + vertical_spacing;
    let vertical_cells_float = ((max_y - min_y) / vertical_spacing).ceil().max(2.0);
    if !vertical_spacing.is_finite()
        || !min_y.is_finite()
        || !max_y.is_finite()
        || !vertical_cells_float.is_finite()
        || vertical_cells_float > MAX_DENSITY_SAMPLES as f32
    {
        return Err("persistent terrain height range exceeds density limits".to_string());
    }
    let vertical_cells = vertical_cells_float as usize;
    let dimensions = [resolution + 3, vertical_cells + 1, resolution + 3];
    let chunk_x = (chunk.coord.x as i64 - neighborhood.center.x as i64) as f32 * 1000.0;
    let chunk_z = (chunk.coord.z as i64 - neighborhood.center.z as i64) as f32 * 1000.0;
    let origin = Vec3::new(-500.0 - spacing, min_y, -500.0 - spacing);
    let volume = DensityVolume::from_height_sampler(
        origin,
        Vec3::new(spacing, vertical_spacing, spacing),
        dimensions,
        |local_x, local_z| {
            let render_x = chunk_x + local_x;
            let render_z = chunk_z + local_z;
            if let Some(height) = neighborhood.sample_render_height(render_x, render_z) {
                return Ok(height);
            }
            chunk.sample_height(
                (local_x as f64 + 500.0).clamp(0.0, CHUNK_SIZE_METRES),
                (local_z as f64 + 500.0).clamp(0.0, CHUNK_SIZE_METRES),
            )
        },
    )?;
    Ok(volume)
}

/// Extract the Surface Nets mesh for a rectangle of x/z cells. Cell ranges
/// let adjacent render chunks share the same density samples without
/// emitting duplicate faces.
pub fn build_surface_nets_mesh(
    volume: &DensityVolume,
    x_cells: Range<usize>,
    z_cells: Range<usize>,
    height_range: (f32, f32),
) -> Result<Mesh, String> {
    let [nx, ny, nz] = volume.dimensions;
    if x_cells.start > x_cells.end
        || z_cells.start > z_cells.end
        || x_cells.end > nx - 1
        || z_cells.end > nz - 1
    {
        return Err("Surface Nets cell range is outside the density volume".to_string());
    }
    let cell_x0 = x_cells.start.saturating_sub(1);
    let cell_x1 = (x_cells.end + 1).min(nx - 1);
    let cell_z0 = z_cells.start.saturating_sub(1);
    let cell_z1 = (z_cells.end + 1).min(nz - 1);
    let cells_y = ny - 1;
    let local_x = cell_x1 - cell_x0;
    let local_z = cell_z1 - cell_z0;
    let mut cell_vertices = vec![None; local_x * cells_y * local_z];
    let mut positions = Vec::<[f32; 3]>::new();
    let mut normals = Vec::<[f32; 3]>::new();
    let mut uvs = Vec::<[f32; 2]>::new();
    let mut colors = Vec::<[f32; 4]>::new();

    let cell_slot =
        |x: usize, y: usize, z: usize| ((y * local_z + (z - cell_z0)) * local_x) + (x - cell_x0);
    for z in cell_z0..cell_z1 {
        for y in 0..cells_y {
            for x in cell_x0..cell_x1 {
                let corners = [
                    (x, y, z),
                    (x + 1, y, z),
                    (x, y + 1, z),
                    (x + 1, y + 1, z),
                    (x, y, z + 1),
                    (x + 1, y, z + 1),
                    (x, y + 1, z + 1),
                    (x + 1, y + 1, z + 1),
                ];
                let values = corners.map(|(cx, cy, cz)| volume.get(cx, cy, cz));
                let first_solid = values[0] > 0.0;
                if values[1..]
                    .iter()
                    .all(|value| (*value > 0.0) == first_solid)
                {
                    continue;
                }
                let edges = [
                    (0, 1),
                    (2, 3),
                    (4, 5),
                    (6, 7),
                    (0, 2),
                    (1, 3),
                    (4, 6),
                    (5, 7),
                    (0, 4),
                    (1, 5),
                    (2, 6),
                    (3, 7),
                ];
                let mut sum = Vec3::ZERO;
                let mut crossings = 0;
                for (a, b) in edges {
                    let da = values[a];
                    let db = values[b];
                    if (da > 0.0) == (db > 0.0) {
                        continue;
                    }
                    let t = (da / (da - db)).clamp(0.0, 1.0);
                    let pa = volume.origin
                        + Vec3::new(
                            corners[a].0 as f32 * volume.spacing.x,
                            corners[a].1 as f32 * volume.spacing.y,
                            corners[a].2 as f32 * volume.spacing.z,
                        );
                    let pb = volume.origin
                        + Vec3::new(
                            corners[b].0 as f32 * volume.spacing.x,
                            corners[b].1 as f32 * volume.spacing.y,
                            corners[b].2 as f32 * volume.spacing.z,
                        );
                    sum += pa.lerp(pb, t);
                    crossings += 1;
                }
                if crossings == 0 {
                    continue;
                }
                let position = sum / crossings as f32;
                let mut normal = -volume.gradient(position).normalize_or_zero();
                if normal == Vec3::ZERO {
                    normal = Vec3::Y;
                }
                let index = positions.len() as u32;
                positions.push(position.to_array());
                normals.push(normal.to_array());
                uvs.push([
                    position.x * TERRAIN_TEXTURE_SCALE,
                    position.z * TERRAIN_TEXTURE_SCALE,
                ]);
                let height_span = (height_range.1 - height_range.0).abs().max(f32::EPSILON);
                let normalized_height = (position.y - height_range.0) / height_span;
                colors.push(surface_weights(normalized_height));
                cell_vertices[cell_slot(x, y, z)] = Some(index);
            }
        }
    }

    let mut indices = Vec::new();
    let mut emit = |start_density: f32, cells: [(usize, usize, usize); 4]| {
        let vertices = cells.map(|(x, y, z)| {
            if x < cell_x0 || x >= cell_x1 || z < cell_z0 || z >= cell_z1 || y >= cells_y {
                None
            } else {
                cell_vertices[cell_slot(x, y, z)]
            }
        });
        let [Some(a), Some(b), Some(c), Some(d)] = vertices else {
            return;
        };
        let mut quad = [a, b, c, d];
        if start_density <= 0.0 {
            quad.reverse();
        }
        indices.extend_from_slice(&[quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]]);
    };

    // Faces around x-directed edges. The minimum adjacent z-cell owns the
    // face, so neighbouring chunks never emit the same quad.
    for x in x_cells.clone() {
        for z in (z_cells.start + 1)..=z_cells.end.min(nz - 1) {
            for y in 1..ny - 1 {
                let a = volume.get(x, y, z);
                let b = volume.get(x + 1, y, z);
                if (a > 0.0) != (b > 0.0) {
                    emit(
                        a,
                        [(x, y - 1, z - 1), (x, y, z - 1), (x, y, z), (x, y - 1, z)],
                    );
                }
            }
        }
    }
    // Faces around y-directed edges.
    for x in (x_cells.start + 1)..=x_cells.end.min(nx - 1) {
        for z in (z_cells.start + 1)..=z_cells.end.min(nz - 1) {
            for y in 0..ny - 1 {
                let a = volume.get(x, y, z);
                let b = volume.get(x, y + 1, z);
                if (a > 0.0) != (b > 0.0) {
                    emit(
                        a,
                        [(x - 1, y, z - 1), (x - 1, y, z), (x, y, z), (x, y, z - 1)],
                    );
                }
            }
        }
    }
    // Faces around z-directed edges.
    for x in (x_cells.start + 1)..=x_cells.end.min(nx - 1) {
        for z in z_cells.clone() {
            for y in 1..ny - 1 {
                let a = volume.get(x, y, z);
                let b = volume.get(x, y, z + 1);
                if (a > 0.0) != (b > 0.0) {
                    emit(
                        a,
                        [(x - 1, y - 1, z), (x, y - 1, z), (x, y, z), (x - 1, y, z)],
                    );
                }
            }
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    );
    let vertex_count = positions.len();
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, vec![[1.0, 0.0]; vertex_count]);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    Ok(mesh)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::FlatHeightSource;

    fn plane_volume() -> DensityVolume {
        let dimensions = [5, 5, 5];
        let mut samples = Vec::new();
        for y in 0..dimensions[1] {
            for _z in 0..dimensions[2] {
                for _x in 0..dimensions[0] {
                    samples.push(2.0 - y as f32);
                }
            }
        }
        DensityVolume::new(Vec3::ZERO, Vec3::ONE, dimensions, samples).unwrap()
    }

    #[test]
    fn volume_checks_shape_and_finite_values() {
        assert!(DensityVolume::new(Vec3::ZERO, Vec3::ONE, [2, 2, 2], vec![0.0; 7]).is_err());
        assert!(DensityVolume::new(Vec3::ZERO, Vec3::ZERO, [2, 2, 2], vec![0.0; 8]).is_err());
        assert!(DensityVolume::new(Vec3::ZERO, Vec3::ONE, [2, 2, 2], vec![f32::NAN; 8]).is_err());
    }

    #[test]
    fn density_fields_roundtrip_exactly() {
        let volume = plane_volume();
        assert_eq!(
            DensityVolume::from_bytes(&volume.to_bytes()).unwrap(),
            volume
        );
        assert!(DensityVolume::from_bytes(b"bad density").is_err());
    }

    #[test]
    fn spherical_brush_carves_3d_and_restores_by_position() {
        let mut volume = plane_volume();
        let center = Vec3::new(2.0, 2.0, 2.0);
        let before = volume.sample(center);
        let changed = volume
            .apply_spherical_brush(center, 1.5, 2.0, 1.0, false)
            .unwrap();
        assert!(volume.sample(center) < before);
        assert!(!changed.is_empty());
        volume.restore_samples(&changed);
        assert_eq!(volume.sample(center), before);
    }

    #[test]
    fn height_source_becomes_a_signed_density_field() {
        let config = TerrainConfig {
            size: Vec2::splat(4.0),
            chunks: UVec2::ONE,
            resolution: 4,
            height_scale: 2.0,
            ..TerrainConfig::default()
        };
        let volume =
            DensityVolume::from_height_source(&config, &FlatHeightSource { height: 1.0 }).unwrap();
        let center_x = 2;
        let center_z = 2;
        assert!(volume.get(center_x, 0, center_z) > 0.0);
        assert!(volume.get(center_x, volume.dimensions[1] - 1, center_z) < 0.0);
        assert!(volume.sample(Vec3::new(0.0, 1.0, 0.0)).abs() < 1e-5);
        assert_eq!(volume.surface_height(0.0, 0.0), Some(1.0));
    }

    #[test]
    fn surface_nets_builds_upward_plane() {
        let volume = plane_volume();
        let mesh = build_surface_nets_mesh(&volume, 0..4, 0..4, (0.0, 4.0)).unwrap();
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        assert!(!positions.is_empty());
        assert!(
            positions
                .iter()
                .all(|position| (position[1] - 2.0).abs() < 1e-5)
        );
        let indices = mesh.indices().unwrap();
        assert!(!indices.is_empty());
        let triangle_indices = indices.iter().collect::<Vec<_>>();
        let (triangles, remainder) = triangle_indices.as_chunks::<3>();
        assert!(remainder.is_empty());
        for triangle in triangles {
            let a = Vec3::from_array(positions[triangle[0]]);
            let b = Vec3::from_array(positions[triangle[1]]);
            let c = Vec3::from_array(positions[triangle[2]]);
            assert!((b - a).cross(c - a).y > 0.0, "top face should point up");
        }
    }

    #[test]
    fn adjacent_regions_emit_a_seamless_shared_surface() {
        let volume = plane_volume();
        let left = build_surface_nets_mesh(&volume, 0..2, 0..4, (0.0, 4.0)).unwrap();
        let right = build_surface_nets_mesh(&volume, 2..4, 0..4, (0.0, 4.0)).unwrap();
        let left_indices = left.indices().unwrap();
        let right_indices = right.indices().unwrap();
        assert_eq!(left_indices.len() + right_indices.len(), 3 * 3 * 6);
        let left_positions = left.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        let right_positions = right.attribute(Mesh::ATTRIBUTE_POSITION).unwrap();
        let left_shared = left_positions
            .as_float3()
            .unwrap()
            .iter()
            .any(|p| p[0] == 2.5);
        let right_shared = right_positions
            .as_float3()
            .unwrap()
            .iter()
            .any(|p| p[0] == 2.5);
        assert!(left_shared && right_shared);
    }

    #[test]
    fn map_chunk_meshes_cover_the_same_surface_as_one_mesh() {
        let config = TerrainConfig {
            size: Vec2::new(4.0, 2.0),
            chunks: UVec2::new(2, 1),
            resolution: 2,
            height_scale: 2.0,
            ..TerrainConfig::default()
        };
        let volume =
            DensityVolume::from_height_source(&config, &FlatHeightSource { height: 1.0 }).unwrap();
        let whole = build_surface_nets_mesh(&volume, 1..5, 1..3, (0.0, 2.0)).unwrap();
        let left = build_density_chunk_mesh(&config, &volume, IVec2::new(0, 0)).unwrap();
        let right = build_density_chunk_mesh(&config, &volume, IVec2::new(1, 0)).unwrap();
        assert_eq!(
            left.indices().unwrap().len() + right.indices().unwrap().len(),
            whole.indices().unwrap().len()
        );
    }

    #[test]
    fn edited_chunk_edges_and_corners_match_a_single_mesh_after_reload() {
        use std::collections::BTreeMap;

        fn triangles(mesh: &Mesh) -> BTreeMap<[[i32; 6]; 3], usize> {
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
            let indices = mesh.indices().unwrap().iter().collect::<Vec<_>>();
            let mut result = BTreeMap::new();
            let (triangles, remainder) = indices.as_chunks::<3>();
            assert!(remainder.is_empty());
            for triangle in triangles {
                let mut vertices = [[0; 6]; 3];
                for (vertex, index) in vertices.iter_mut().zip(triangle) {
                    for axis in 0..3 {
                        vertex[axis] = (positions[*index][axis] * 10000.0).round() as i32;
                        vertex[axis + 3] = (normals[*index][axis] * 10000.0).round() as i32;
                    }
                }
                vertices.sort();
                *result.entry(vertices).or_default() += 1;
            }
            result
        }

        let config = TerrainConfig {
            size: Vec2::splat(8.0),
            chunks: UVec2::splat(2),
            resolution: 8,
            height_scale: 2.0,
            ..TerrainConfig::default()
        };
        let mut volume =
            DensityVolume::from_height_source(&config, &FlatHeightSource { height: 1.0 }).unwrap();
        volume
            .apply_spherical_brush(Vec3::new(0.0, 1.0, -2.0), 1.0, 2.0, 1.0, false)
            .unwrap();
        volume
            .apply_spherical_brush(Vec3::new(0.0, 1.0, 0.0), 1.2, 1.0, 1.0, true)
            .unwrap();
        let volume = DensityVolume::from_bytes(&volume.to_bytes()).unwrap();
        let whole = build_surface_nets_mesh(&volume, 1..17, 1..17, (0.0, 2.0)).unwrap();
        let mut tiled = BTreeMap::new();
        for x in 0..2 {
            for z in 0..2 {
                let chunk = build_density_chunk_mesh(&config, &volume, IVec2::new(x, z)).unwrap();
                for (triangle, count) in triangles(&chunk) {
                    *tiled.entry(triangle).or_default() += count;
                }
            }
        }
        assert_eq!(tiled, triangles(&whole));
    }

    #[test]
    fn tile_snapshot_preserves_mesh_at_shared_edges() {
        let config = TerrainConfig {
            size: Vec2::new(8.3, 4.7),
            chunks: UVec2::new(2, 1),
            resolution: 8,
            height_scale: 2.0,
            ..TerrainConfig::default()
        };
        let mut volume =
            DensityVolume::from_height_source(&config, &FlatHeightSource { height: 1.0 }).unwrap();
        volume
            .apply_spherical_brush(Vec3::new(0.0, 1.0, 0.0), 1.0, 2.0, 1.0, false)
            .unwrap();
        for coord in [IVec2::ZERO, IVec2::new(1, 0)] {
            let original = build_density_chunk_mesh(&config, &volume, coord).unwrap();
            let (snapshot, x, z) = snapshot_density_chunk(&config, &volume, coord).unwrap();
            let copied =
                build_surface_nets_mesh(&snapshot, x, z, (0.0, config.height_scale)).unwrap();
            assert_eq!(original.indices(), copied.indices());
            for attribute in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_NORMAL] {
                let a = original.attribute(attribute).unwrap().as_float3().unwrap();
                let b = copied.attribute(attribute).unwrap().as_float3().unwrap();
                assert_eq!(a.len(), b.len());
                for (a, b) in a.iter().zip(b) {
                    assert!(
                        Vec3::from_array(*a).distance(Vec3::from_array(*b)) < 1e-5,
                        "snapshot differs: {a:?} vs {b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn column_edits_expand_only_when_surface_reaches_a_boundary() {
        let mut volume = plane_volume();
        let original_height = volume.dimensions[1];
        for _ in 0..10 {
            volume.offset_columns(&[(2, 2, 0.1)]).unwrap();
        }
        assert_eq!(volume.dimensions[1], original_height);
        assert!((volume.surface_height(2.0, 2.0).unwrap() - 3.0).abs() < 1e-4);
        volume.offset_columns(&[(2, 2, 3.0)]).unwrap();
        assert!(volume.dimensions[1] > original_height);
        assert!((volume.surface_height(2.0, 2.0).unwrap() - 6.0).abs() < 1e-4);
        volume.offset_columns(&[(2, 2, -10.0)]).unwrap();
        assert!((volume.surface_height(2.0, 2.0).unwrap() + 4.0).abs() < 1e-4);
    }

    #[test]
    fn surface_projection_matches_interpolated_samples_with_caves() {
        let mut volume = plane_volume();
        volume
            .apply_spherical_brush(Vec3::new(2.0, 2.0, 2.0), 1.5, 3.0, 1.0, false)
            .unwrap();
        for (x, z) in [(0.3, 0.7), (1.3, 2.8), (2.0, 2.0), (5.0, -1.0)] {
            let expected = (0..volume.dimensions[1] - 1).rev().find_map(|y| {
                let lower_y = volume.origin.y + y as f32 * volume.spacing.y;
                let lower = volume.sample(Vec3::new(x, lower_y, z));
                let upper = volume.sample(Vec3::new(x, lower_y + volume.spacing.y, z));
                ((lower > 0.0) != (upper > 0.0))
                    .then(|| lower_y + lower / (lower - upper) * volume.spacing.y)
            });
            let actual = volume.surface_height(x, z);
            assert_eq!(actual.is_some(), expected.is_some());
            if let (Some(actual), Some(expected)) = (actual, expected) {
                assert!((actual - expected).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn persistent_height_chunk_renders_through_surface_nets() {
        let coord = crate::world_chunks::ChunkCoord::new(0, 0);
        let chunk = WorldChunk::blank(coord, 4).unwrap();
        let neighborhood = WorldChunkNeighborhood {
            center: coord,
            radius: 0,
            chunks: [(coord, chunk.clone())].into_iter().collect(),
            warnings: Vec::new(),
        };
        let mesh = build_world_chunk_mesh(&chunk, &neighborhood, (0.0, 0.0)).unwrap();
        assert!(!mesh.indices().unwrap().is_empty());
        let normals = mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .unwrap()
            .as_float3()
            .unwrap();
        assert!(normals.iter().all(|normal| normal[1] > 0.99));
    }

    #[test]
    fn persistent_chunk_mesh_uses_saved_density_instead_of_legacy_heights() {
        let coord = crate::world_chunks::ChunkCoord::new(0, 0);
        let mut chunk = WorldChunk::blank(coord, 2).unwrap();
        let mut samples = Vec::new();
        for y in 0..4 {
            for _z in 0..5 {
                for _x in 0..5 {
                    samples.push(10.0 - y as f32 * 10.0);
                }
            }
        }
        chunk.density = Some(
            DensityVolume::new(
                Vec3::new(-1_000.0, 0.0, -1_000.0),
                Vec3::new(500.0, 10.0, 500.0),
                [5, 4, 5],
                samples,
            )
            .unwrap(),
        );
        let neighborhood = WorldChunkNeighborhood {
            center: coord,
            radius: 0,
            chunks: [(coord, chunk.clone())].into_iter().collect(),
            warnings: Vec::new(),
        };
        let mesh = build_world_chunk_mesh(&chunk, &neighborhood, (0.0, 20.0)).unwrap();
        let positions = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        assert!(
            positions
                .iter()
                .all(|position| (position[1] - 10.0).abs() < 1e-4)
        );
    }

    #[test]
    fn persistent_neighbor_chunks_share_density_surface_vertices() {
        let west_coord = crate::world_chunks::ChunkCoord::new(0, 0);
        let east_coord = crate::world_chunks::ChunkCoord::new(1, 0);
        let west = WorldChunk::blank(west_coord, 4).unwrap();
        let east = WorldChunk::blank(east_coord, 4).unwrap();
        let neighborhood = WorldChunkNeighborhood {
            center: west_coord,
            radius: 1,
            chunks: [(west_coord, west.clone()), (east_coord, east.clone())]
                .into_iter()
                .collect(),
            warnings: Vec::new(),
        };
        let west_mesh = build_world_chunk_mesh(&west, &neighborhood, (0.0, 0.0)).unwrap();
        let east_mesh = build_world_chunk_mesh(&east, &neighborhood, (0.0, 0.0)).unwrap();
        let west_positions = west_mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        let east_positions = east_mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap();
        let west_normals = west_mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .unwrap()
            .as_float3()
            .unwrap();
        let east_normals = east_mesh
            .attribute(Mesh::ATTRIBUTE_NORMAL)
            .unwrap()
            .as_float3()
            .unwrap();
        let west_shared = west_positions
            .iter()
            .position(|position| (position[0] - 625.0).abs() < 1e-4);
        let east_shared = east_positions
            .iter()
            .position(|position| (position[0] + 375.0).abs() < 1e-4);
        let (Some(west_shared), Some(east_shared)) = (west_shared, east_shared) else {
            panic!("neighbor meshes should include their shared halo cell");
        };
        assert_eq!(
            west_positions[west_shared][1],
            east_positions[east_shared][1]
        );
        assert_eq!(west_normals[west_shared], east_normals[east_shared]);
    }

    #[test]
    fn persistent_density_fields_share_edges_and_corners_without_changing_saved_data() {
        let mut chunks = BTreeMap::new();
        for z in 0..2 {
            for x in 0..2 {
                let coord = ChunkCoord::new(x, z);
                let mut chunk = WorldChunk::blank(coord, 4).unwrap();
                let spacing_y = if (x + z) % 2 == 0 { 1.0 } else { 2.0 };
                let origin_y = if spacing_y == 1.0 { -2.0 } else { -1.0 };
                let height_samples = if spacing_y == 1.0 { 7 } else { 4 };
                let mut values = Vec::new();
                for y in 0..height_samples {
                    for iz in 0..7 {
                        for ix in 0..7 {
                            let height = 0.3 * x as f32
                                + 0.4 * z as f32
                                + ix as f32 * 0.02
                                + iz as f32 * 0.03;
                            values.push(height - (origin_y + y as f32 * spacing_y));
                        }
                    }
                }
                chunk.density = Some(
                    DensityVolume::new(
                        Vec3::new(-750.0, origin_y, -750.0),
                        Vec3::new(250.0, spacing_y, 250.0),
                        [7, height_samples, 7],
                        values,
                    )
                    .unwrap(),
                );
                chunks.insert(coord, chunk);
            }
        }
        chunks
            .get_mut(&ChunkCoord::new(0, 0))
            .unwrap()
            .density
            .as_mut()
            .unwrap()
            .offset_columns(&[(5, 3, 0.6)])
            .unwrap();
        let neighborhood = WorldChunkNeighborhood {
            center: ChunkCoord::new(0, 0),
            radius: 1,
            chunks,
            warnings: Vec::new(),
        };
        let saved = neighborhood.chunks.clone();
        let fields = WorldDensityFields::new(&neighborhood, (0.0, 1.0)).unwrap();
        let sw = fields.chunk(ChunkCoord::new(0, 0)).unwrap();
        let se = fields.chunk(ChunkCoord::new(1, 0)).unwrap();
        let nw = fields.chunk(ChunkCoord::new(0, 1)).unwrap();
        let ne = fields.chunk(ChunkCoord::new(1, 1)).unwrap();
        for y in 0..sw.dimensions[1] {
            for i in 0..7 {
                for offset in 0..3 {
                    assert_eq!(sw.get(4 + offset, y, i), se.get(offset, y, i));
                    assert_eq!(sw.get(i, y, 4 + offset), nw.get(i, y, offset));
                    assert_eq!(nw.get(4 + offset, y, i), ne.get(offset, y, i));
                    assert_eq!(se.get(i, y, 4 + offset), ne.get(i, y, offset));
                }
            }
        }
        let west_mesh = build_surface_nets_mesh(&sw, 1..5, 1..5, (0.0, 1.0)).unwrap();
        let east_mesh = build_surface_nets_mesh(&se, 1..5, 1..5, (0.0, 1.0)).unwrap();
        fn positions(mesh: &Mesh) -> &[[f32; 3]] {
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap()
                .as_float3()
                .unwrap()
        }
        fn normals(mesh: &Mesh) -> &[[f32; 3]] {
            mesh.attribute(Mesh::ATTRIBUTE_NORMAL)
                .unwrap()
                .as_float3()
                .unwrap()
        }
        let mut matched = 0;
        for (index, position) in positions(&west_mesh).iter().enumerate() {
            if !(375.0..=625.0).contains(&position[0]) || !(-375.0..=375.0).contains(&position[2]) {
                continue;
            }
            let match_index = positions(&east_mesh)
                .iter()
                .position(|other| {
                    (Vec3::from_array(*other) + Vec3::X * 1000.0 - Vec3::from_array(*position))
                        .length()
                        < 0.001
                })
                .expect("shared mesh vertex must match");
            assert!(
                (Vec3::from_array(normals(&west_mesh)[index])
                    - Vec3::from_array(normals(&east_mesh)[match_index]))
                .length()
                    < 0.001
            );
            matched += 1;
        }
        assert!(matched > 0);
        assert_eq!(neighborhood.chunks, saved);

        let mut sparse = neighborhood.clone();
        sparse.chunks.remove(&ChunkCoord::new(1, 1));
        sparse
            .chunks
            .get_mut(&ChunkCoord::new(1, 0))
            .unwrap()
            .density = None;
        let fields = WorldDensityFields::new(&sparse, (0.0, 1.0)).unwrap();
        let sw = fields.chunk(ChunkCoord::new(0, 0)).unwrap();
        let se = fields.chunk(ChunkCoord::new(1, 0)).unwrap();
        let nw = fields.chunk(ChunkCoord::new(0, 1)).unwrap();
        for y in 0..sw.dimensions[1] {
            for i in 0..7 {
                for offset in 0..3 {
                    assert_eq!(sw.get(4 + offset, y, i), se.get(offset, y, i));
                    assert_eq!(sw.get(i, y, 4 + offset), nw.get(i, y, offset));
                }
            }
        }
    }

    #[test]
    fn persistent_density_rejects_an_oversized_common_vertical_grid() {
        let west = ChunkCoord::new(0, 0);
        let east = ChunkCoord::new(1, 0);
        let mut a = WorldChunk::blank(west, 4).unwrap();
        let mut b = WorldChunk::blank(east, 4).unwrap();
        for (chunk, y) in [(&mut a, 0.0), (&mut b, 1_000_000.0)] {
            chunk.density = Some(
                DensityVolume::new(
                    Vec3::new(-750.0, y, -750.0),
                    Vec3::new(250.0, 1.0, 250.0),
                    [7, 2, 7],
                    vec![1.0; 98],
                )
                .unwrap(),
            );
        }
        let neighborhood = WorldChunkNeighborhood {
            center: west,
            radius: 1,
            chunks: [(west, a), (east, b)].into_iter().collect(),
            warnings: Vec::new(),
        };
        assert!(WorldDensityFields::new(&neighborhood, (0.0, 1.0)).is_err());
    }

    #[test]
    fn height_region_updates_only_selected_density_columns() {
        let config = TerrainConfig {
            size: Vec2::splat(4.0),
            chunks: UVec2::ONE,
            resolution: 4,
            height_scale: 2.0,
            ..TerrainConfig::default()
        };
        let mut volume =
            DensityVolume::from_height_source(&config, &FlatHeightSource { height: 1.0 }).unwrap();
        let old_neighbor = volume.get(3, 0, 2);
        volume
            .update_height_region(&FlatHeightSource { height: 2.0 }, 1..2, 1..2)
            .unwrap();
        assert_eq!(volume.get(1, 0, 1), old_neighbor + 1.0);
        assert_eq!(volume.get(3, 0, 2), old_neighbor);
    }
}
