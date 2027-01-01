//! Persistent, geographically stable world chunks.
//!
//! This is the data foundation for the planned 1 km world editor. It is
//! intentionally separate from the current map-local demo terrain: each
//! integer coordinate owns a `terrain.bin` height grid and `objects.ron`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use bevy::prelude::Resource;
use serde::{Deserialize, Serialize};

use crate::terrain::density::DensityVolume;

/// One world chunk covers a kilometre in each horizontal direction.
pub const CHUNK_SIZE_METRES: f64 = 1_000.0;
const TERRAIN_MAGIC: &[u8; 8] = b"MTTCHNK1";
const MAX_RESOLUTION: u32 = 1_024;
const SEAM_TOLERANCE_METRES: f32 = 0.0001;
static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Stable integer address for a chunk. Increasing `x` moves east and
/// increasing `z` moves north; negative coordinates use floor semantics.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ChunkCoord {
    pub x: i32,
    pub z: i32,
}

/// Address of a cubic 1 km spatial region; horizontal heightfields currently
/// use `ChunkCoord` until terrain can be stored in independent vertical slices.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ChunkCoord3 {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl ChunkCoord3 {
    pub fn from_world_position(x: f64, y: f64, z: f64) -> Result<Self, String> {
        let horizontal = ChunkCoord::from_world_position(x, z)?;
        let vertical = ChunkCoord::from_world_position(y, 0.0)?;
        Ok(Self {
            x: horizontal.x,
            y: vertical.x,
            z: horizontal.z,
        })
    }
}

impl ChunkCoord {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    /// Convert a projected metre position into its containing chunk.
    pub fn from_world_position(x: f64, z: f64) -> Result<Self, String> {
        fn axis(value: f64) -> Result<i32, String> {
            if !value.is_finite() {
                return Err("world position must be finite".to_string());
            }
            let coord = (value / CHUNK_SIZE_METRES).floor();
            if coord < i32::MIN as f64 || coord > i32::MAX as f64 {
                return Err("world position is outside the chunk coordinate range".to_string());
            }
            Ok(coord as i32)
        }

        Ok(Self::new(axis(x)?, axis(z)?))
    }

    /// Projected-metre origin of this chunk, kept in f64 for world-scale
    /// coordinates that cannot be represented precisely by Bevy's f32 poses.
    pub fn world_origin_metres(self) -> (f64, f64) {
        (
            self.x as f64 * CHUNK_SIZE_METRES,
            self.z as f64 * CHUNK_SIZE_METRES,
        )
    }

    /// Local position within a chunk, in the half-open interval [0, 1000).
    pub fn local_position(x: f64, z: f64) -> Result<(f64, f64), String> {
        if !x.is_finite() || !z.is_finite() {
            return Err("world position must be finite".to_string());
        }
        Ok((
            x.rem_euclid(CHUNK_SIZE_METRES),
            z.rem_euclid(CHUNK_SIZE_METRES),
        ))
    }
}

/// One placed object in chunk-local metre coordinates.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ChunkObject {
    pub id: String,
    pub kind: String,
    pub x: f32,
    pub z: f32,
    pub yaw: f32,
    pub scale: f32,
}

/// The complete editable data for one world chunk.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldChunk {
    pub coord: ChunkCoord,
    /// Number of terrain quads per side; the height grid has resolution + 1
    /// samples per side so adjacent chunks can share their border vertices.
    pub resolution: u32,
    /// Row-major from the south-west corner: `heights[iz * side + ix]`.
    pub heights: Vec<f32>,
    /// Legacy volumetric data, not used by the heightmap runtime or saved.
    pub density: Option<DensityVolume>,
    pub objects: Vec<ChunkObject>,
}

impl WorldChunk {
    /// Create a flat chunk with empty object content.
    pub fn blank(coord: ChunkCoord, resolution: u32) -> Result<Self, String> {
        validate_resolution(resolution)?;
        let side = resolution as usize + 1;
        Ok(Self {
            coord,
            resolution,
            heights: vec![0.0; side * side],
            density: None,
            objects: Vec::new(),
        })
    }

    /// Validate the complete chunk before it is saved.
    pub fn validate(&self) -> Result<(), String> {
        self.validate_terrain_shape()?;
        if self.heights.iter().any(|height| !height.is_finite()) {
            return Err(format!(
                "chunk ({}, {}) contains a non-finite terrain height",
                self.coord.x, self.coord.z
            ));
        }
        if let Some(density) = &self.density {
            let render_resolution = self.resolution.min(128) as usize;
            let spacing = (CHUNK_SIZE_METRES / render_resolution as f64) as f32;
            if density.dimensions[0] != render_resolution + 3
                || density.dimensions[2] != render_resolution + 3
                || (density.spacing.x - spacing).abs() > 1e-3
                || (density.spacing.z - spacing).abs() > 1e-3
                || (density.origin.x + 500.0 + spacing).abs() > 1e-2
                || (density.origin.z + 500.0 + spacing).abs() > 1e-2
            {
                return Err(format!(
                    "chunk ({}, {}) density field does not match its terrain grid",
                    self.coord.x, self.coord.z
                ));
            }
        }
        for object in &self.objects {
            if object.id.trim().is_empty()
                || object.kind.trim().is_empty()
                || !object.x.is_finite()
                || !object.z.is_finite()
                || !(0.0..CHUNK_SIZE_METRES as f32).contains(&object.x)
                || !(0.0..CHUNK_SIZE_METRES as f32).contains(&object.z)
                || !object.yaw.is_finite()
                || !object.scale.is_finite()
                || object.scale <= 0.0
            {
                return Err(format!(
                    "chunk ({}, {}) contains an invalid object '{}'",
                    self.coord.x, self.coord.z, object.id
                ));
            }
        }
        Ok(())
    }

    /// Bilinearly sample terrain using chunk-local metre coordinates.
    pub fn sample_height(&self, x: f64, z: f64) -> Result<f32, String> {
        self.validate_terrain_shape()?;
        if !x.is_finite() || !z.is_finite() {
            return Err("chunk-local position must be finite".to_string());
        }
        let max = CHUNK_SIZE_METRES;
        let gx = (x.clamp(0.0, max) / max * self.resolution as f64) as f32;
        let gz = (z.clamp(0.0, max) / max * self.resolution as f64) as f32;
        let x0 = gx.floor() as usize;
        let z0 = gz.floor() as usize;
        let x1 = (x0 + 1).min(self.resolution as usize);
        let z1 = (z0 + 1).min(self.resolution as usize);
        let fx = gx - x0 as f32;
        let fz = gz - z0 as f32;
        let side = self.resolution as usize + 1;
        let at = |ix: usize, iz: usize| self.heights[iz * side + ix];
        let corners = [at(x0, z0), at(x1, z0), at(x0, z1), at(x1, z1)];
        if corners.iter().any(|height| !height.is_finite()) {
            return Err("terrain sample uses a non-finite height".to_string());
        }
        Ok((corners[0] * (1.0 - fx) + corners[1] * fx) * (1.0 - fz)
            + (corners[2] * (1.0 - fx) + corners[3] * fx) * fz)
    }

    /// Sample the triangles of the rendered mesh, including its resolution cap.
    pub(crate) fn sample_render_surface(&self, x: f64, z: f64) -> Result<f32, String> {
        self.validate_terrain_shape()?;
        if !x.is_finite() || !z.is_finite() {
            return Err("chunk-local position must be finite".to_string());
        }
        let resolution = self
            .resolution
            .min(crate::terrain::mesh::MAX_WORLD_MESH_RESOLUTION);
        let gx = x.clamp(0.0, CHUNK_SIZE_METRES) / CHUNK_SIZE_METRES * f64::from(resolution);
        let gz = z.clamp(0.0, CHUNK_SIZE_METRES) / CHUNK_SIZE_METRES * f64::from(resolution);
        let x0 = gx.floor();
        let z0 = gz.floor();
        let x1 = (x0 + 1.0).min(f64::from(resolution));
        let z1 = (z0 + 1.0).min(f64::from(resolution));
        let fx = (gx - x0) as f32;
        let fz = (gz - z0) as f32;
        let spacing = CHUNK_SIZE_METRES / f64::from(resolution);
        let a = self.sample_height(x0 * spacing, z0 * spacing)?;
        let b = self.sample_height(x1 * spacing, z0 * spacing)?;
        let c = self.sample_height(x0 * spacing, z1 * spacing)?;
        let d = self.sample_height(x1 * spacing, z1 * spacing)?;
        Ok(if fx + fz <= 1.0 {
            a * (1.0 - fx - fz) + b * fx + c * fz
        } else {
            d * (fx + fz - 1.0) + b * (1.0 - fz) + c * (1.0 - fx)
        })
    }

    fn validate_terrain_shape(&self) -> Result<(), String> {
        validate_resolution(self.resolution)?;
        let side = self.resolution as usize + 1;
        let expected = side * side;
        if self.heights.len() != expected {
            return Err(format!(
                "chunk ({}, {}) has {} heights; expected {} for resolution {}",
                self.coord.x,
                self.coord.z,
                self.heights.len(),
                expected,
                self.resolution
            ));
        }
        Ok(())
    }

    /// Check that a directly adjacent chunk has matching shared heights.
    pub fn validate_shared_edge(&self, neighbor: &Self, edge: ChunkEdge) -> Result<(), String> {
        self.validate()?;
        neighbor.validate()?;
        let expected_coord = match edge {
            ChunkEdge::East => self
                .coord
                .x
                .checked_add(1)
                .map(|x| ChunkCoord::new(x, self.coord.z)),
            ChunkEdge::West => self
                .coord
                .x
                .checked_sub(1)
                .map(|x| ChunkCoord::new(x, self.coord.z)),
            ChunkEdge::North => self
                .coord
                .z
                .checked_add(1)
                .map(|z| ChunkCoord::new(self.coord.x, z)),
            ChunkEdge::South => self
                .coord
                .z
                .checked_sub(1)
                .map(|z| ChunkCoord::new(self.coord.x, z)),
        }
        .ok_or_else(|| "neighbour coordinate is outside the chunk grid range".to_string())?;
        if neighbor.coord != expected_coord {
            return Err(format!(
                "chunk ({}, {}) is not the {:?} neighbour of ({}, {})",
                neighbor.coord.x, neighbor.coord.z, edge, self.coord.x, self.coord.z
            ));
        }
        if self.resolution != neighbor.resolution {
            return Err(format!(
                "neighbouring chunks have different resolutions ({} and {})",
                self.resolution, neighbor.resolution
            ));
        }

        let side = self.resolution as usize + 1;
        for i in 0..side {
            let (left, right) = match edge {
                ChunkEdge::East => (
                    self.heights[i * side + side - 1],
                    neighbor.heights[i * side],
                ),
                ChunkEdge::West => (
                    self.heights[i * side],
                    neighbor.heights[i * side + side - 1],
                ),
                ChunkEdge::North => (self.heights[(side - 1) * side + i], neighbor.heights[i]),
                ChunkEdge::South => (self.heights[i], neighbor.heights[(side - 1) * side + i]),
            };
            if (left - right).abs() > SEAM_TOLERANCE_METRES {
                return Err(format!(
                    "terrain seam differs at border sample {} ({} m vs {} m)",
                    i, left, right
                ));
            }
        }
        Ok(())
    }
}

/// Direction from one chunk to its adjacent neighbour.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChunkEdge {
    East,
    West,
    North,
    South,
}

/// Filesystem access for a world folder containing `chunks/<x>_<z>/`.
#[derive(Clone, Debug)]
pub struct WorldChunkStore {
    world_dir: PathBuf,
}

impl WorldChunkStore {
    pub fn new(world_dir: impl Into<PathBuf>) -> Self {
        Self {
            world_dir: world_dir.into(),
        }
    }

    /// Folder that contains the chunk's `terrain.bin` and `objects.ron`.
    pub fn chunk_dir(&self, coord: ChunkCoord) -> PathBuf {
        self.world_dir
            .join("chunks")
            .join(format!("{}_{}", coord.x, coord.z))
    }

    /// Create an unclaimed chunk without overwriting existing world data.
    pub fn create_chunk(&self, coord: ChunkCoord, resolution: u32) -> Result<WorldChunk, String> {
        let chunk = WorldChunk::blank(coord, resolution)?;
        let parent = self.world_dir.join("chunks");
        fs::create_dir_all(&parent)
            .map_err(|error| format!("could not create {}: {}", parent.display(), error))?;
        let dir = self.chunk_dir(coord);
        if dir.exists() {
            return Err(format!("chunk ({}, {}) already exists", coord.x, coord.z));
        }

        let stage = parent.join(format!(
            ".{}_{}.stage-{}-{}",
            coord.x,
            coord.z,
            std::process::id(),
            TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&stage).map_err(|error| format!("could not stage chunk data: {}", error))?;
        let result = write_chunk_files(&stage, &chunk).and_then(|()| {
            fs::rename(&stage, &dir)
                .map_err(|error| format!("could not publish chunk directory: {}", error))
        });
        if let Err(error) = result {
            if let Err(cleanup) = fs::remove_dir_all(&stage) {
                return Err(format!("{}; staging cleanup failed: {}", error, cleanup));
            }
            return Err(error);
        }
        Ok(chunk)
    }

    /// Load a chunk, returning `Ok(None)` only when its folder does not exist.
    pub fn load_chunk(&self, coord: ChunkCoord) -> Result<Option<WorldChunk>, String> {
        let dir = self.chunk_dir(coord);
        match fs::metadata(&dir) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(format!("{} is not a chunk directory", dir.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("could not inspect {}: {}", dir.display(), error)),
        }

        let terrain_path = dir.join("terrain.bin");
        let terrain = read_terrain_file(&terrain_path)?;
        let (resolution, heights) = decode_terrain(&terrain)?;
        let density_path = dir.join("density.bin");
        if density_path.exists() {
            crate::logging::warning(
                "world",
                &format!(
                    "{} is legacy volumetric terrain and will be ignored",
                    density_path.display()
                ),
            );
        }
        let objects_path = dir.join("objects.ron");
        let objects_text = fs::read_to_string(&objects_path)
            .map_err(|error| format!("could not read {}: {}", objects_path.display(), error))?;
        let objects: Vec<ChunkObject> = ron::from_str(&objects_text)
            .map_err(|error| format!("could not parse {}: {}", objects_path.display(), error))?;
        let chunk = WorldChunk {
            coord,
            resolution,
            heights,
            density: None,
            objects,
        };
        chunk.validate()?;
        Ok(Some(chunk))
    }

    /// Save a chunk's heightmap and objects. Legacy density files are left untouched.
    pub fn save_chunk(&self, chunk: &WorldChunk) -> Result<(), String> {
        chunk.validate()?;
        let dir = self.chunk_dir(chunk.coord);
        fs::create_dir_all(&dir)
            .map_err(|error| format!("could not create {}: {}", dir.display(), error))?;
        if chunk.density.is_some() {
            crate::logging::warning(
                "world",
                "Ignoring legacy volumetric terrain when saving a world chunk",
            );
        }
        write_chunk_files(&dir, chunk)
    }

    /// Move saved chunks aside so a failed world-definition write can restore them.
    pub(crate) fn stage_chunks_for_reset(&self) -> Result<Option<PathBuf>, String> {
        let chunks = self.world_dir.join("chunks");
        match fs::symlink_metadata(&chunks) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(format!("could not inspect {}: {error}", chunks.display()));
            }
        }

        loop {
            let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let backup = self
                .world_dir
                .join(format!(".chunks-reset-{}-{sequence}", std::process::id()));
            match fs::rename(&chunks, &backup) {
                Ok(()) => return Ok(Some(backup)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!("could not stage saved chunks for reset: {error}"));
                }
            }
        }
    }

    /// Restore the staged chunks after a reset could not be committed.
    pub(crate) fn restore_staged_chunks(&self, backup: Option<&Path>) -> Result<(), String> {
        let Some(backup) = backup else {
            return Ok(());
        };
        let chunks = self.world_dir.join("chunks");
        fs::rename(backup, &chunks).map_err(|error| {
            format!(
                "could not restore saved chunks from {}: {error}",
                backup.display()
            )
        })
    }

    /// Permanently remove the old chunks once the new seed has been saved.
    pub(crate) fn discard_staged_chunks(&self, backup: Option<&Path>) -> Result<(), String> {
        let Some(backup) = backup else {
            return Ok(());
        };
        let metadata = match fs::symlink_metadata(backup) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(format!(
                    "could not inspect staged chunks at {}: {error}",
                    backup.display()
                ));
            }
        };
        let result = if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() {
            fs::remove_dir_all(backup)
        } else {
            fs::remove_file(backup)
        };
        result.map_err(|error| {
            format!(
                "could not remove staged chunks at {}: {error}",
                backup.display()
            )
        })
    }

    /// Load the square neighbourhood around `center`. Missing chunks are
    /// expected and skipped; corrupt files warn and do not block good chunks.
    /// All loaded chunks use the same resolution so shared borders have the
    /// same vertex spacing. Inconsistent shared heights are averaged in
    /// memory across shared vertices to prevent visible cracks.
    pub fn load_neighborhood(
        &self,
        center: ChunkCoord,
        radius: u32,
    ) -> Result<WorldChunkNeighborhood, String> {
        if radius > MAX_NEIGHBORHOOD_RADIUS {
            return Err(format!(
                "chunk neighborhood radius must not exceed {}",
                MAX_NEIGHBORHOOD_RADIUS
            ));
        }
        let mut chunks = std::collections::BTreeMap::new();
        let mut warnings = Vec::new();
        let radius = radius as i64;
        for z_offset in -radius..=radius {
            for x_offset in -radius..=radius {
                let Some(x) = (center.x as i64)
                    .checked_add(x_offset)
                    .and_then(|value| i32::try_from(value).ok())
                else {
                    continue;
                };
                let Some(z) = (center.z as i64)
                    .checked_add(z_offset)
                    .and_then(|value| i32::try_from(value).ok())
                else {
                    continue;
                };
                let coord = ChunkCoord::new(x, z);
                match self.load_chunk(coord) {
                    Ok(Some(chunk)) => {
                        chunks.insert(coord, chunk);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        warnings.push(format!("skipping chunk ({}, {}): {}", x, z, error))
                    }
                }
            }
        }

        let resolution = chunks.values().next().map(|chunk| chunk.resolution);
        if let Some(resolution) = resolution {
            chunks.retain(|coord, chunk| {
                if chunk.resolution == resolution {
                    true
                } else {
                    warnings.push(format!(
                        "skipping chunk ({}, {}): resolution {} differs from loaded neighborhood resolution {}",
                        coord.x, coord.z, chunk.resolution, resolution
                    ));
                    false
                }
            });
        }
        let reconciled_edges = reconcile_shared_vertices(&mut chunks);
        if reconciled_edges > 0 {
            warnings.push(format!(
                "reconciled {} shared terrain vertices whose saved heights differed",
                reconciled_edges
            ));
        }
        Ok(WorldChunkNeighborhood {
            center,
            radius: radius as u32,
            chunks,
            warnings,
        })
    }
}

/// Maximum number of chunks loaded outward from the centre on each axis.
pub const MAX_NEIGHBORHOOD_RADIUS: u32 = 15;

/// Loaded terrain area centered on one chunk. Meshes use the centre chunk's
/// midpoint as local render origin to keep Bevy f32 transforms precise.
#[derive(Clone, Debug, Resource)]
pub struct WorldChunkNeighborhood {
    pub center: ChunkCoord,
    pub radius: u32,
    pub chunks: std::collections::BTreeMap<ChunkCoord, WorldChunk>,
    pub warnings: Vec<String>,
}

impl WorldChunkNeighborhood {
    /// Terrain height at a local render-space position relative to the
    /// centre chunk midpoint. Returns `None` when that chunk is not loaded.
    pub fn sample_render_height(&self, x: f32, z: f32) -> Option<f32> {
        if !x.is_finite() || !z.is_finite() {
            return None;
        }
        let (center_x, center_z) = self.center.world_origin_metres();
        let world_x = center_x + CHUNK_SIZE_METRES * 0.5 + x as f64;
        let world_z = center_z + CHUNK_SIZE_METRES * 0.5 + z as f64;
        let coord = ChunkCoord::from_world_position(world_x, world_z).ok()?;
        let chunk = self.chunks.get(&coord)?;
        let local = ChunkCoord::local_position(world_x, world_z).ok()?;
        chunk.sample_render_surface(local.0, local.1).ok()
    }

    /// Whether a local render-space point is inside the loaded area.
    pub fn contains_render_position(&self, x: f32, z: f32) -> bool {
        if !x.is_finite() || !z.is_finite() {
            return false;
        }
        let (origin_x, origin_z) = self.center.world_origin_metres();
        ChunkCoord::from_world_position(
            origin_x + CHUNK_SIZE_METRES * 0.5 + f64::from(x),
            origin_z + CHUNK_SIZE_METRES * 0.5 + f64::from(z),
        )
        .is_ok_and(|coord| self.chunks.contains_key(&coord))
    }
}

pub(crate) fn reconcile_shared_vertices(
    chunks: &mut std::collections::BTreeMap<ChunkCoord, WorldChunk>,
) -> usize {
    let mut shared: std::collections::BTreeMap<(i64, i64), (f64, usize)> =
        std::collections::BTreeMap::new();
    for chunk in chunks.values() {
        let resolution = chunk.resolution as i64;
        let base_x = chunk.coord.x as i64 * resolution;
        let base_z = chunk.coord.z as i64 * resolution;
        let side = chunk.resolution as usize + 1;
        for iz in 0..side {
            for ix in 0..side {
                if ix != 0 && ix != side - 1 && iz != 0 && iz != side - 1 {
                    continue;
                }
                let key = (base_x + ix as i64, base_z + iz as i64);
                let entry = shared.entry(key).or_insert((0.0, 0));
                entry.0 += chunk.heights[iz * side + ix] as f64;
                entry.1 += 1;
            }
        }
    }

    let mut adjusted = 0;
    for chunk in chunks.values_mut() {
        let resolution = chunk.resolution as i64;
        let base_x = chunk.coord.x as i64 * resolution;
        let base_z = chunk.coord.z as i64 * resolution;
        let side = chunk.resolution as usize + 1;
        for iz in 0..side {
            for ix in 0..side {
                if ix != 0 && ix != side - 1 && iz != 0 && iz != side - 1 {
                    continue;
                }
                let key = (base_x + ix as i64, base_z + iz as i64);
                let Some((sum, count)) = shared.get(&key) else {
                    continue;
                };
                if *count > 1 {
                    let idx = iz * side + ix;
                    let average = (*sum / *count as f64) as f32;
                    if (chunk.heights[idx] - average).abs() > SEAM_TOLERANCE_METRES {
                        adjusted += 1;
                    }
                    chunk.heights[idx] = average;
                }
            }
        }
    }
    adjusted
}

fn validate_resolution(resolution: u32) -> Result<(), String> {
    if resolution == 0 || resolution > MAX_RESOLUTION {
        return Err(format!(
            "chunk resolution must be between 1 and {} quads",
            MAX_RESOLUTION
        ));
    }
    Ok(())
}

fn write_chunk_files(dir: &Path, chunk: &WorldChunk) -> Result<(), String> {
    let terrain_path = dir.join("terrain.bin");
    atomic_write(&terrain_path, &encode_terrain(chunk))
        .map_err(|error| format!("could not write {}: {}", terrain_path.display(), error))?;
    let objects_path = dir.join("objects.ron");
    let objects = ron::ser::to_string_pretty(&chunk.objects, ron::ser::PrettyConfig::default())
        .map_err(|error| format!("could not encode chunk objects: {}", error))?;
    atomic_write(&objects_path, objects.as_bytes())
        .map_err(|error| format!("could not write {}: {}", objects_path.display(), error))
}

fn encode_terrain(chunk: &WorldChunk) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(12 + chunk.heights.len() * 4);
    bytes.extend_from_slice(TERRAIN_MAGIC);
    bytes.extend_from_slice(&chunk.resolution.to_le_bytes());
    for height in &chunk.heights {
        bytes.extend_from_slice(&height.to_le_bytes());
    }
    bytes
}

fn decode_terrain(bytes: &[u8]) -> Result<(u32, Vec<f32>), String> {
    if bytes.len() < 12 || &bytes[..8] != TERRAIN_MAGIC {
        return Err("terrain.bin has an unknown or incomplete header".to_string());
    }
    let resolution = u32::from_le_bytes(
        bytes[8..12]
            .try_into()
            .map_err(|_| "terrain.bin has an incomplete resolution".to_string())?,
    );
    validate_resolution(resolution)?;
    let side = resolution as usize + 1;
    let count = side * side;
    let expected_len = 12 + count * 4;
    if bytes.len() != expected_len {
        return Err(format!(
            "terrain.bin has {} bytes; expected {} for resolution {}",
            bytes.len(),
            expected_len,
            resolution
        ));
    }
    let heights = bytes[12..]
        .chunks(4)
        .map(|row| -> Result<f32, String> {
            let raw = row
                .try_into()
                .map_err(|_| "terrain.bin has an incomplete height value".to_string())?;
            Ok(f32::from_le_bytes(raw))
        })
        .collect::<Result<Vec<_>, String>>()?;
    if heights.iter().any(|height| !height.is_finite()) {
        return Err("terrain.bin contains a non-finite height".to_string());
    }
    Ok((resolution, heights))
}

fn read_terrain_file(path: &Path) -> Result<Vec<u8>, String> {
    let max_size = 12 + ((MAX_RESOLUTION as usize + 1).pow(2) * 4);
    let mut file = File::open(path)
        .map_err(|error| format!("could not read {}: {}", path.display(), error))?;
    let size = file
        .metadata()
        .map_err(|error| format!("could not inspect {}: {}", path.display(), error))?
        .len();
    if size > max_size as u64 {
        return Err(format!(
            "{} is too large to be a valid chunk terrain file",
            path.display()
        ));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.read_to_end(&mut bytes)
        .map_err(|error| format!("could not read {}: {}", path.display(), error))?;
    Ok(bytes)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp_path = path.with_file_name(format!(
        "{}.tmp-{}-{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let write_result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(temp_path);
    }
    write_result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_chunk_coordinates_floor_on_all_axes() {
        assert_eq!(
            ChunkCoord3::from_world_position(-0.1, -1000.0, 1000.0).unwrap(),
            ChunkCoord3 { x: -1, y: -1, z: 1 }
        );
        assert!(ChunkCoord3::from_world_position(0.0, f64::NAN, 0.0).is_err());
    }

    fn test_world_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "mtt-world-chunks-{}-{}",
            std::process::id(),
            TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn coordinate_mapping_uses_floor_for_negative_positions() {
        assert_eq!(
            ChunkCoord::from_world_position(412_999.0, -872_001.0).unwrap(),
            ChunkCoord::new(412, -873)
        );
        assert_eq!(
            ChunkCoord::from_world_position(-0.1, 1_000.0).unwrap(),
            ChunkCoord::new(-1, 1)
        );
        assert_eq!(
            ChunkCoord::local_position(-0.1, 1_000.0).unwrap(),
            (999.9, 0.0)
        );
        assert!(ChunkCoord::from_world_position(f64::NAN, 0.0).is_err());
    }

    #[test]
    fn store_creates_independent_chunk_files_and_roundtrips() {
        let root = test_world_dir();
        let store = WorldChunkStore::new(&root);
        let coord = ChunkCoord::new(412, -873);
        assert!(store.load_chunk(coord).unwrap().is_none());
        let mut chunk = store.create_chunk(coord, 2).unwrap();
        assert!(store.create_chunk(coord, 2).is_err());
        chunk.heights = vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        chunk.objects.push(ChunkObject {
            id: "tree-1".to_string(),
            kind: "tree".to_string(),
            x: 25.0,
            z: 900.0,
            yaw: 0.25,
            scale: 1.5,
        });
        store.save_chunk(&chunk).unwrap();
        assert_eq!(store.load_chunk(coord).unwrap(), Some(chunk));
        assert!(store.chunk_dir(coord).join("terrain.bin").is_file());
        assert!(!store.chunk_dir(coord).join("density.bin").exists());
        assert!(store.chunk_dir(coord).join("objects.ron").is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn staged_chunk_reset_can_restore_or_discard_saved_world_data() {
        let root = test_world_dir();
        let store = WorldChunkStore::new(&root);
        let coord = ChunkCoord::new(0, 0);
        let chunk = WorldChunk::blank(coord, 2).unwrap();
        store.save_chunk(&chunk).unwrap();

        let backup = store.stage_chunks_for_reset().unwrap().unwrap();
        assert!(store.load_chunk(coord).unwrap().is_none());
        store.restore_staged_chunks(Some(&backup)).unwrap();
        assert_eq!(store.load_chunk(coord).unwrap(), Some(chunk.clone()));

        let backup = store.stage_chunks_for_reset().unwrap().unwrap();
        assert!(store.load_chunk(coord).unwrap().is_none());
        store.discard_staged_chunks(Some(&backup)).unwrap();
        assert!(!backup.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_density_is_ignored_and_preserved() {
        let root = test_world_dir();
        let store = WorldChunkStore::new(&root);
        let coord = ChunkCoord::new(1, -1);
        let chunk = WorldChunk::blank(coord, 2).unwrap();
        store.save_chunk(&chunk).unwrap();
        let legacy = store.chunk_dir(coord).join("density.bin");
        fs::write(&legacy, b"old volumetric data").unwrap();
        let loaded = store.load_chunk(coord).unwrap().unwrap();
        assert!(loaded.density.is_none());
        store.save_chunk(&loaded).unwrap();
        assert_eq!(fs::read(&legacy).unwrap(), b"old volumetric data");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resolution_and_corrupt_files_are_rejected_without_panicking() {
        assert!(WorldChunk::blank(ChunkCoord::new(0, 0), 0).is_err());
        assert!(WorldChunk::blank(ChunkCoord::new(0, 0), MAX_RESOLUTION + 1).is_err());

        let root = test_world_dir();
        let store = WorldChunkStore::new(&root);
        let coord = ChunkCoord::new(0, 0);
        store.create_chunk(coord, 2).unwrap();
        fs::write(store.chunk_dir(coord).join("terrain.bin"), b"broken").unwrap();
        assert!(store.load_chunk(coord).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn samples_grid_and_detects_neighbor_seams() {
        let mut west = WorldChunk::blank(ChunkCoord::new(4, -2), 2).unwrap();
        let mut east = WorldChunk::blank(ChunkCoord::new(5, -2), 2).unwrap();
        west.heights = vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        east.heights = vec![2.0, 8.0, 9.0, 5.0, 10.0, 11.0, 8.0, 12.0, 13.0];
        assert_eq!(west.sample_height(500.0, 500.0).unwrap(), 4.0);
        assert!(west.validate_shared_edge(&east, ChunkEdge::East).is_ok());
        east.heights[3] = 5.25;
        assert!(west.validate_shared_edge(&east, ChunkEdge::East).is_err());
        assert!(west.validate_shared_edge(&east, ChunkEdge::North).is_err());
    }

    #[test]
    fn reconciliation_averages_shared_corners_without_touching_interiors() {
        let mut chunks = std::collections::BTreeMap::new();
        for (coord, height) in [
            (ChunkCoord::new(0, 0), 1.0),
            (ChunkCoord::new(1, 0), 3.0),
            (ChunkCoord::new(0, 1), 5.0),
            (ChunkCoord::new(1, 1), 7.0),
        ] {
            let mut chunk = WorldChunk::blank(coord, 2).unwrap();
            chunk.heights.fill(height);
            chunks.insert(coord, chunk);
        }

        assert!(reconcile_shared_vertices(&mut chunks) > 0);
        assert_eq!(chunks[&ChunkCoord::new(0, 0)].heights[8], 4.0);
        assert_eq!(chunks[&ChunkCoord::new(1, 0)].heights[6], 4.0);
        assert_eq!(chunks[&ChunkCoord::new(0, 1)].heights[2], 4.0);
        assert_eq!(chunks[&ChunkCoord::new(1, 1)].heights[0], 4.0);
        assert_eq!(chunks[&ChunkCoord::new(0, 0)].heights[4], 1.0);
    }

    #[test]
    fn world_render_sampling_matches_downsampled_mesh_triangles() {
        let mut chunk = WorldChunk::blank(ChunkCoord::new(0, 0), 256).unwrap();
        let side = chunk.resolution as usize + 1;
        chunk.heights[2 * side + 2] = 4.0;
        let spacing = CHUNK_SIZE_METRES / 128.0;
        assert!(
            (chunk
                .sample_render_surface(spacing * 0.25, spacing * 0.25)
                .unwrap())
            .abs()
                < 1e-6
        );
        assert!(
            (chunk
                .sample_render_surface(spacing * 0.75, spacing * 0.75)
                .unwrap()
                - 2.0)
                .abs()
                < 1e-6
        );
    }

    #[test]
    fn neighborhood_loads_adjacent_chunks_and_reconciles_shared_edges() {
        let root = test_world_dir();
        let store = WorldChunkStore::new(&root);
        let center_coord = ChunkCoord::new(0, 0);
        let east_coord = ChunkCoord::new(1, 0);
        let mut center = WorldChunk::blank(center_coord, 2).unwrap();
        let mut east = WorldChunk::blank(east_coord, 2).unwrap();
        center.heights = vec![0.0, 1.0, 2.0, 0.0, 1.0, 2.0, 0.0, 1.0, 2.0];
        east.heights = vec![8.0, 9.0, 10.0, 8.0, 9.0, 10.0, 8.0, 9.0, 10.0];
        store.save_chunk(&center).unwrap();
        store.save_chunk(&east).unwrap();

        let neighborhood = store.load_neighborhood(center_coord, 1).unwrap();
        assert_eq!(neighborhood.chunks.len(), 2);
        assert!(!neighborhood.warnings.is_empty());
        let loaded_center = &neighborhood.chunks[&center_coord];
        let loaded_east = &neighborhood.chunks[&east_coord];
        assert!(
            loaded_center
                .validate_shared_edge(loaded_east, ChunkEdge::East)
                .is_ok()
        );
        assert_eq!(neighborhood.sample_render_height(0.0, 0.0), Some(1.0));
        assert!(neighborhood.sample_render_height(501.0, 0.0).is_some());
        assert!(neighborhood.sample_render_height(-501.0, 0.0).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn neighborhood_skips_chunks_with_incompatible_resolution() {
        let root = test_world_dir();
        let store = WorldChunkStore::new(&root);
        let center = ChunkCoord::new(0, 0);
        store.create_chunk(center, 2).unwrap();
        store.create_chunk(ChunkCoord::new(1, 0), 4).unwrap();

        let neighborhood = store.load_neighborhood(center, 1).unwrap();
        assert_eq!(neighborhood.chunks.len(), 1);
        assert_eq!(neighborhood.chunks[&center].resolution, 2);
        assert_eq!(neighborhood.warnings.len(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
