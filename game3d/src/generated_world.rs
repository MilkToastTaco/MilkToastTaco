//! Deterministic terrain and climate for the expandable world.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use bevy::prelude::Resource;

use crate::world_chunks::{CHUNK_SIZE_METRES, ChunkCoord, WorldChunk};

const DEFAULT_DEFINITION: &str = include_str!("../../data/world3d.xml");
static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static WORLD_SEED_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
const INITIAL_DEFINITION: &str = DEFAULT_DEFINITION;

#[derive(Clone, Debug)]
pub(crate) struct GeneratedWorld {
    generation_version: u32,
    seed: u32,
    resolution: u32,
    height_scale: f64,
    continent_wavelength: f64,
    mountain_wavelength: f64,
    detail_wavelength: f64,
    biome_wavelength: f64,
    surface_detail_wavelength: f64,
    surface_detail_amplitude: f64,
}

#[derive(Clone, Debug, Default, Resource)]
pub(crate) struct ActiveGeneratedWorld(pub(crate) Option<GeneratedWorld>);

impl GeneratedWorld {
    pub(crate) fn seed(&self) -> u32 {
        self.seed
    }

    pub(crate) fn height_range(&self) -> (f32, f32) {
        (0.0, self.height_scale as f32)
    }

    /// Keep a world's generation parameters with the world, not the player save.
    pub(crate) fn open(directory: &Path) -> Result<Self, String> {
        fs::create_dir_all(directory)
            .map_err(|error| format!("could not create {}: {error}", directory.display()))?;
        let path = directory.join("world.xml");
        match fs::read_to_string(&path) {
            Ok(xml) => {
                let world = Self::parse(&xml)
                    .map_err(|error| format!("invalid {}: {error}", path.display()))?;
                let document = roxmltree::Document::parse(&xml)
                    .map_err(|error| format!("invalid {}: {error}", path.display()))?;
                if matches!(
                    document.root_element().attribute("version"),
                    Some("1" | "2")
                ) {
                    write_atomic(&path, &world.to_xml())?;
                }
                return Ok(world);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(format!("could not read {}: {error}", path.display())),
        }
        let definition_path = crate::maps::find_maps_dir()
            .parent()
            .ok_or_else(|| "could not locate world generation defaults".to_string())?
            .join("world3d.xml");
        let definition = fs::read_to_string(&definition_path)
            .map_err(|error| format!("could not read {}: {error}", definition_path.display()))?;
        let mut world = Self::parse(&definition)
            .map_err(|error| format!("invalid {}: {error}", definition_path.display()))?;
        world.seed = fresh_seed(world.seed)?;
        let personalized_definition = world.to_xml();
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(personalized_definition.as_bytes()) {
                    drop(file);
                    return match fs::remove_file(&path) {
                        Ok(()) => Err(format!("could not write {}: {error}", path.display())),
                        Err(cleanup) => Err(format!(
                            "could not write {}: {error}; could not remove incomplete definition: {cleanup}",
                            path.display()
                        )),
                    };
                }
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("could not create {}: {error}", path.display())),
        }
        let xml = fs::read_to_string(&path)
            .map_err(|error| format!("could not read {}: {error}", path.display()))?;
        Self::parse(&xml).map_err(|error| format!("invalid {}: {error}", path.display()))
    }

    pub(crate) fn parse(xml: &str) -> Result<Self, String> {
        let doc = roxmltree::Document::parse(xml).map_err(|error| error.to_string())?;
        let root = doc.root_element();
        if !root.has_tag_name("world") {
            return Err("unsupported world definition or generation version".into());
        }
        let number = |name| {
            root.attribute(name)
                .ok_or_else(|| format!("missing {name}"))
        };
        let version = number("version")?;
        let seed = number("seed")?.parse().map_err(|_| "invalid seed")?;
        let resolution: u32 = number("resolution")?
            .parse()
            .map_err(|_| "invalid resolution")?;
        if !(1..=128).contains(&resolution) {
            return Err("world generation parameters are out of range".into());
        }
        if version == "1" {
            let old_height_scale: f64 = number("height_scale")?
                .parse()
                .map_err(|_| "invalid height_scale")?;
            let old_wavelength: f64 = number("wavelength")?
                .parse()
                .map_err(|_| "invalid wavelength")?;
            if !old_height_scale.is_finite()
                || !(0.0..=1_000.0).contains(&old_height_scale)
                || !old_wavelength.is_finite()
                || !(100.0..=1_000_000.0).contains(&old_wavelength)
            {
                return Err("world generation parameters are out of range".into());
            }
            let mut defaults = Self::parse(DEFAULT_DEFINITION)?;
            defaults.generation_version = 3;
            defaults.seed = seed;
            defaults.resolution = resolution;
            defaults.surface_detail_wavelength = 0.0;
            defaults.surface_detail_amplitude = 0.0;
            return Ok(defaults);
        }
        if version == "2" {
            let old_height_scale: f64 = number("height_scale")?
                .parse()
                .map_err(|_| "invalid height_scale")?;
            let old_continent_wavelength: f64 = number("continent_wavelength")?
                .parse()
                .map_err(|_| "invalid continent_wavelength")?;
            let old_mountain_wavelength: f64 = number("mountain_wavelength")?
                .parse()
                .map_err(|_| "invalid mountain_wavelength")?;
            let old_detail_wavelength: f64 = number("detail_wavelength")?
                .parse()
                .map_err(|_| "invalid detail_wavelength")?;
            if !old_height_scale.is_finite()
                || !(500.0..=5_000.0).contains(&old_height_scale)
                || !old_continent_wavelength.is_finite()
                || !(20_000.0..=500_000.0).contains(&old_continent_wavelength)
                || !old_mountain_wavelength.is_finite()
                || !(5_000.0..=80_000.0).contains(&old_mountain_wavelength)
                || !old_detail_wavelength.is_finite()
                || !(500.0..=10_000.0).contains(&old_detail_wavelength)
            {
                return Err("world generation parameters are out of range".into());
            }
            let mut defaults = Self::parse(DEFAULT_DEFINITION)?;
            defaults.generation_version = 3;
            defaults.seed = seed;
            defaults.resolution = resolution;
            defaults.surface_detail_wavelength = 0.0;
            defaults.surface_detail_amplitude = 0.0;
            return Ok(defaults);
        }
        if !matches!(version, "3" | "4") {
            return Err("unsupported world definition or generation version".into());
        }

        let height_scale: f64 = number("height_scale")?
            .parse()
            .map_err(|_| "invalid height_scale")?;
        let continent_wavelength: f64 = number("continent_wavelength")?
            .parse()
            .map_err(|_| "invalid continent_wavelength")?;
        let mountain_wavelength: f64 = number("mountain_wavelength")?
            .parse()
            .map_err(|_| "invalid mountain_wavelength")?;
        let detail_wavelength: f64 = number("detail_wavelength")?
            .parse()
            .map_err(|_| "invalid detail_wavelength")?;
        let biome_wavelength: f64 = number("biome_wavelength")?
            .parse()
            .map_err(|_| "invalid biome_wavelength")?;
        let (surface_detail_wavelength, surface_detail_amplitude): (f64, f64) = if version == "4" {
            (
                number("surface_detail_wavelength")?
                    .parse()
                    .map_err(|_| "invalid surface_detail_wavelength")?,
                number("surface_detail_amplitude")?
                    .parse()
                    .map_err(|_| "invalid surface_detail_amplitude")?,
            )
        } else {
            (0.0, 0.0)
        };
        if !height_scale.is_finite()
            || !(500.0..=5_000.0).contains(&height_scale)
            || !continent_wavelength.is_finite()
            || !(20_000.0..=500_000.0).contains(&continent_wavelength)
            || !mountain_wavelength.is_finite()
            || !(5_000.0..=80_000.0).contains(&mountain_wavelength)
            || !detail_wavelength.is_finite()
            || !(500.0..=10_000.0).contains(&detail_wavelength)
            || !biome_wavelength.is_finite()
            || !(4_000.0..=100_000.0).contains(&biome_wavelength)
            || (version == "4"
                && (!surface_detail_wavelength.is_finite()
                    || !(100.0..=2_000.0).contains(&surface_detail_wavelength)
                    || !surface_detail_amplitude.is_finite()
                    || !(0.0..=100.0).contains(&surface_detail_amplitude)))
        {
            return Err("world generation parameters are out of range".into());
        }
        Ok(Self {
            generation_version: if version == "4" { 4 } else { 3 },
            seed,
            resolution,
            height_scale,
            continent_wavelength,
            mountain_wavelength,
            detail_wavelength,
            biome_wavelength,
            surface_detail_wavelength,
            surface_detail_amplitude,
        })
    }

    pub(crate) fn to_xml(&self) -> String {
        if self.generation_version >= 4 {
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<world version=\"4\" seed=\"{}\" resolution=\"{}\" height_scale=\"{}\" continent_wavelength=\"{}\" mountain_wavelength=\"{}\" detail_wavelength=\"{}\" biome_wavelength=\"{}\" surface_detail_wavelength=\"{}\" surface_detail_amplitude=\"{}\" />\n",
                self.seed,
                self.resolution,
                self.height_scale,
                self.continent_wavelength,
                self.mountain_wavelength,
                self.detail_wavelength,
                self.biome_wavelength,
                self.surface_detail_wavelength,
                self.surface_detail_amplitude
            )
        } else {
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<world version=\"3\" seed=\"{}\" resolution=\"{}\" height_scale=\"{}\" continent_wavelength=\"{}\" mountain_wavelength=\"{}\" detail_wavelength=\"{}\" biome_wavelength=\"{}\" />\n",
                self.seed,
                self.resolution,
                self.height_scale,
                self.continent_wavelength,
                self.mountain_wavelength,
                self.detail_wavelength,
                self.biome_wavelength
            )
        }
    }

    /// Persist a new seed and upgrade legacy worlds to the current terrain detail.
    pub(crate) fn reseed_and_save(&self, directory: &Path) -> Result<Self, String> {
        let mut regenerated = self.clone();
        regenerated.seed = fresh_seed(self.seed)?;
        if regenerated.generation_version < 4 {
            let current_defaults = Self::parse(DEFAULT_DEFINITION)?;
            regenerated.generation_version = current_defaults.generation_version;
            regenerated.surface_detail_wavelength = current_defaults.surface_detail_wavelength;
            regenerated.surface_detail_amplitude = current_defaults.surface_detail_amplitude;
        }
        write_atomic(&directory.join("world.xml"), &regenerated.to_xml())?;
        Ok(regenerated)
    }

    pub(crate) fn generate(&self, coord: ChunkCoord) -> Result<WorldChunk, String> {
        let mut chunk = WorldChunk::blank(coord, self.resolution)?;
        let (origin_x, origin_z) = coord.world_origin_metres();
        let side = self.resolution as usize + 1;
        for z in 0..side {
            for x in 0..side {
                let wx = origin_x + x as f64 * CHUNK_SIZE_METRES / self.resolution as f64;
                let wz = origin_z + z as f64 * CHUNK_SIZE_METRES / self.resolution as f64;
                chunk.heights[z * side + x] = self.height(wx, wz) as f32;
            }
        }
        Ok(chunk)
    }

    pub(crate) fn climate(&self, x: f64, z: f64, height: f64) -> [f32; 2] {
        let latitude_cooling = (z.abs() / 5_500_000.0 * 0.45).clamp(0.0, 0.7);
        let temperature = (0.82 - latitude_cooling - height / 3_000.0).clamp(0.0, 1.0);
        let local_moisture = value_noise(
            x / self.biome_wavelength + 0.37,
            z / self.biome_wavelength + 0.61,
            self.seed.wrapping_add(811),
        );
        let regional_moisture = value_noise(
            x / (self.biome_wavelength * 4.0) + 0.23,
            z / (self.biome_wavelength * 4.0) + 0.77,
            self.seed.wrapping_add(919),
        );
        let moisture = (local_moisture * 0.62 + regional_moisture * 0.38).clamp(0.0, 1.0);
        [temperature as f32, moisture as f32]
    }

    /// A seeded regional vegetation layer creates broad forest patches within suitable climates.
    pub(crate) fn forest_cover(&self, x: f64, z: f64) -> f32 {
        let wavelength = (self.biome_wavelength * 0.15).max(500.0);
        value_noise(
            x / wavelength + 0.19,
            z / wavelength + 0.73,
            self.seed.wrapping_add(1_237),
        ) as f32
    }

    pub(crate) fn height(&self, x: f64, z: f64) -> f64 {
        let continent = layered_noise(
            x,
            z,
            self.continent_wavelength,
            3,
            self.seed.wrapping_add(17),
        );
        let region = smoothstep(0.48, 0.68, continent);
        let detail = layered_noise(x, z, self.detail_wavelength, 3, self.seed.wrapping_add(211));

        let warp_x = (value_noise(
            x / (self.continent_wavelength * 0.7),
            z / (self.continent_wavelength * 0.7),
            self.seed.wrapping_add(313),
        ) - 0.5)
            * self.mountain_wavelength
            * 2.0;
        let warp_z = (value_noise(
            x / (self.continent_wavelength * 0.7),
            z / (self.continent_wavelength * 0.7),
            self.seed.wrapping_add(419),
        ) - 0.5)
            * self.mountain_wavelength
            * 2.0;
        let angle = f64::from(self.seed % 10_000) / 10_000.0 * std::f64::consts::TAU;
        let (sin, cos) = angle.sin_cos();
        let warped_x = x + warp_x;
        let warped_z = z + warp_z;
        let range_x = warped_x * cos + warped_z * sin;
        let range_z = -warped_x * sin + warped_z * cos;
        let primary_ridge = ridged_noise(
            range_x / (self.mountain_wavelength * 4.0),
            range_z / self.mountain_wavelength,
            self.seed.wrapping_add(521),
        );
        let cross_ridge = ridged_noise(
            (x + z) / (self.mountain_wavelength * 3.0),
            (z - x) / (self.mountain_wavelength * 1.4),
            self.seed.wrapping_add(631),
        );
        let ridge = (primary_ridge * 0.8 + cross_ridge * 0.2).powf(1.6);
        let mountains = region * ridge * self.height_scale * 0.82;

        let valley_noise = value_noise(
            x / (self.continent_wavelength * 0.42),
            z / (self.continent_wavelength * 0.42),
            self.seed.wrapping_add(743),
        );
        let valley = 1.0 - smoothstep(0.015, 0.11, (valley_noise - 0.5).abs());
        let valley_cut = valley * (18.0 + mountains * 0.075);
        let plains =
            30.0 + continent * self.height_scale * 0.08 + detail * self.height_scale * 0.02;
        // Add subtle seeded hills without changing the existing landform envelope.
        let surface_detail = if self.generation_version >= 4 {
            (layered_noise(
                x,
                z,
                self.surface_detail_wavelength,
                3,
                self.seed.wrapping_add(947),
            ) - 0.5)
                * self.surface_detail_amplitude
        } else {
            0.0
        };

        (plains + mountains - valley_cut + surface_detail).clamp(0.0, self.height_scale)
    }
}

fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    let mut temporary_path;
    let mut file;
    loop {
        let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        temporary_path = path.with_extension(format!("xml.tmp-{}-{sequence}", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
        {
            Ok(created) => {
                file = created;
                break;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "could not create {}: {error}",
                    temporary_path.display()
                ));
            }
        }
    }
    if let Err(error) = file
        .write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let cleanup = fs::remove_file(&temporary_path);
        return match cleanup {
            Ok(()) => Err(format!("could not write {}: {error}", path.display())),
            Err(cleanup) => Err(format!(
                "could not write {}: {error}; could not remove temporary file {}: {cleanup}",
                path.display(),
                temporary_path.display()
            )),
        };
    }
    drop(file);
    if let Err(error) = fs::rename(&temporary_path, path) {
        let cleanup = fs::remove_file(&temporary_path);
        return match cleanup {
            Ok(()) => Err(format!("could not replace {}: {error}", path.display())),
            Err(cleanup) => Err(format!(
                "could not replace {}: {error}; could not remove temporary file {}: {cleanup}",
                path.display(),
                temporary_path.display()
            )),
        };
    }
    Ok(())
}

/// Mix the clock, process ID and previous seed to produce a distinct world seed.
fn fresh_seed(previous: u32) -> Result<u32, String> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("could not read the system clock: {error}"))?
        .as_nanos();
    let mut value = timestamp as u64 ^ (timestamp >> 64) as u64;
    value ^= u64::from(previous).wrapping_mul(0x9e3779b97f4a7c15);
    value ^= u64::from(std::process::id());
    value ^= WORLD_SEED_SEQUENCE
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_mul(0xd6e8feb86659fd93);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
    let seed = (value ^ (value >> 31)) as u32;
    Ok(if seed == previous {
        previous.wrapping_add(1)
    } else {
        seed
    })
}

fn layered_noise(x: f64, z: f64, wavelength: f64, octaves: u32, seed: u32) -> f64 {
    let mut value = 0.0;
    let mut weight = 0.5;
    let mut total_weight = 0.0;
    for octave in 0..octaves {
        let frequency = (1_u32 << octave) as f64 / wavelength;
        value += value_noise(
            x * frequency,
            z * frequency,
            seed.wrapping_add(octave * 101),
        ) * weight;
        total_weight += weight;
        weight *= 0.5;
    }
    value / total_weight
}

fn ridged_noise(x: f64, z: f64, seed: u32) -> f64 {
    1.0 - (2.0 * value_noise(x, z, seed) - 1.0).abs()
}

fn smoothstep(low: f64, high: f64, value: f64) -> f64 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn value_noise(x: f64, z: f64, seed: u32) -> f64 {
    let ix = x.floor() as i64;
    let iz = z.floor() as i64;
    let smooth = |t: f64| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let fx = smooth(x - ix as f64);
    let fz = smooth(z - iz as f64);
    let hash = |x: i64, z: i64| {
        let mut h = (x as u64).wrapping_mul(0x9e3779b185ebca87)
            ^ (z as u64).wrapping_mul(0xc2b2ae3d27d4eb4f)
            ^ u64::from(seed);
        h ^= h >> 30;
        h = h.wrapping_mul(0xbf58476d1ce4e5b9);
        h ^= h >> 27;
        h = h.wrapping_mul(0x94d049bb133111eb);
        ((h ^ (h >> 31)) >> 11) as f64 / ((1_u64 << 53) - 1) as f64
    };
    let a = hash(ix, iz) * (1.0 - fx) + hash(ix + 1, iz) * fx;
    let b = hash(ix, iz + 1) * (1.0 - fx) + hash(ix + 1, iz + 1) * fx;
    a * (1.0 - fz) + b * fz
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_neighbors_share_edges_and_regenerate_identically() {
        let world = GeneratedWorld::parse(INITIAL_DEFINITION).unwrap();
        for x in [-1, 0, 100_000] {
            let west = world.generate(ChunkCoord::new(x, -2)).unwrap();
            let east = world.generate(ChunkCoord::new(x + 1, -2)).unwrap();
            let north = world.generate(ChunkCoord::new(x, -1)).unwrap();
            assert_eq!(west, world.generate(west.coord).unwrap());
            let side = west.resolution as usize + 1;
            for z in 0..side {
                assert_eq!(west.heights[z * side + side - 1], east.heights[z * side]);
            }
            for x in 0..side {
                assert_eq!(west.heights[(side - 1) * side + x], north.heights[x]);
            }
        }
    }

    #[test]
    fn migrates_version_one_without_changing_seed_or_resolution() {
        let old = r#"<world version="1" seed="42" resolution="32" height_scale="120" wavelength="4000" />"#;
        let migrated = GeneratedWorld::parse(old).unwrap();
        assert_eq!(migrated.seed, 42);
        assert_eq!(migrated.resolution, 32);
        assert_eq!(migrated.height_scale, 1_800.0);
        assert_eq!(
            GeneratedWorld::parse(&migrated.to_xml()).unwrap().seed,
            migrated.seed
        );
    }

    #[test]
    fn migrates_version_two_without_changing_seed_or_resolution() {
        let old = r#"<world version="2" seed="57" resolution="48" height_scale="2200" continent_wavelength="120000" mountain_wavelength="18000" detail_wavelength="2500" />"#;
        let migrated = GeneratedWorld::parse(old).unwrap();
        assert_eq!(migrated.seed, 57);
        assert_eq!(migrated.resolution, 48);
        assert_eq!(migrated.height_scale, 1_800.0);
        assert_eq!(migrated.biome_wavelength, 12_000.0);
    }

    #[test]
    fn reseeding_persists_a_new_seed_and_preserves_generation_settings() {
        let directory = std::env::temp_dir().join(format!(
            "mtt-world-reseed-{}-{}",
            std::process::id(),
            TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let original = GeneratedWorld::parse(INITIAL_DEFINITION).unwrap();
        let regenerated = original.reseed_and_save(&directory).unwrap();
        let saved = GeneratedWorld::open(&directory).unwrap();

        assert_ne!(regenerated.seed, original.seed);
        assert_eq!(saved.seed, regenerated.seed);
        assert_eq!(regenerated.resolution, original.resolution);
        assert_eq!(regenerated.height_scale, original.height_scale);
        assert_eq!(
            regenerated.continent_wavelength,
            original.continent_wavelength
        );
        assert_eq!(
            regenerated.mountain_wavelength,
            original.mountain_wavelength
        );
        assert_eq!(regenerated.detail_wavelength, original.detail_wavelength);
        assert_eq!(regenerated.biome_wavelength, original.biome_wavelength);
        assert_eq!(
            regenerated.surface_detail_wavelength,
            original.surface_detail_wavelength
        );
        assert_eq!(
            regenerated.surface_detail_amplitude,
            original.surface_detail_amplitude
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn new_surface_detail_adds_local_relief_without_exceeding_its_amplitude() {
        let detailed = GeneratedWorld::parse(INITIAL_DEFINITION).unwrap();
        let mut smooth = detailed.clone();
        smooth.surface_detail_amplitude = 0.0;
        let mut minimum_change = f64::INFINITY;
        let mut maximum_change = f64::NEG_INFINITY;
        for z in (0..=2_000).step_by(50) {
            for x in (0..=2_000).step_by(50) {
                let change = detailed.height(f64::from(x), f64::from(z))
                    - smooth.height(f64::from(x), f64::from(z));
                minimum_change = minimum_change.min(change);
                maximum_change = maximum_change.max(change);
            }
        }

        assert!(
            maximum_change - minimum_change > 12.0,
            "surface variation was too subtle: {minimum_change}..{maximum_change}"
        );
        assert!(minimum_change >= -detailed.surface_detail_amplitude / 2.0);
        assert!(maximum_change <= detailed.surface_detail_amplitude / 2.0);
    }

    #[test]
    fn legacy_worlds_keep_their_terrain_until_explicit_regeneration() {
        let legacy_definition = INITIAL_DEFINITION
            .replace("version=\"4\"", "version=\"3\"")
            .replace(
                " surface_detail_wavelength=\"420\" surface_detail_amplitude=\"36\"",
                "",
            );
        let legacy = GeneratedWorld::parse(&legacy_definition).unwrap();
        assert_eq!(legacy.generation_version, 3);
        assert_eq!(legacy.surface_detail_amplitude, 0.0);
        let same_version = GeneratedWorld::parse(&legacy.to_xml()).unwrap();
        assert_eq!(
            legacy.height(1_234.0, -5_678.0),
            same_version.height(1_234.0, -5_678.0)
        );

        let directory = std::env::temp_dir().join(format!(
            "mtt-world-detail-upgrade-{}-{}",
            std::process::id(),
            TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let regenerated = legacy.reseed_and_save(&directory).unwrap();
        assert_eq!(regenerated.generation_version, 4);
        assert_eq!(regenerated.surface_detail_wavelength, 420.0);
        assert_eq!(regenerated.surface_detail_amplitude, 36.0);
        assert_eq!(
            GeneratedWorld::open(&directory).unwrap().generation_version,
            4
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn new_worlds_get_distinct_persistent_seeds_and_terrain() {
        let root = std::env::temp_dir().join(format!(
            "mtt-new-worlds-{}-{}",
            std::process::id(),
            TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let first_directory = root.join("first");
        let second_directory = root.join("second");
        let first = GeneratedWorld::open(&first_directory).unwrap();
        let second = GeneratedWorld::open(&second_directory).unwrap();

        assert_ne!(first.seed, second.seed);
        assert_ne!(
            first.generate(ChunkCoord::new(0, 0)).unwrap().heights,
            second.generate(ChunkCoord::new(0, 0)).unwrap().heights
        );
        assert_eq!(
            GeneratedWorld::open(&first_directory).unwrap().seed,
            first.seed
        );
        assert_eq!(
            GeneratedWorld::open(&second_directory).unwrap().seed,
            second.seed
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_unknown_generation_versions_and_invalid_values() {
        assert!(
            GeneratedWorld::parse(&INITIAL_DEFINITION.replace("version=\"4\"", "version=\"5\""))
                .is_err()
        );
        assert!(
            GeneratedWorld::parse(
                &INITIAL_DEFINITION.replace("resolution=\"64\"", "resolution=\"0\"")
            )
            .is_err()
        );
        assert!(
            GeneratedWorld::parse(
                &INITIAL_DEFINITION
                    .replace("mountain_wavelength=\"10000\"", "mountain_wavelength=\"1\"")
            )
            .is_err()
        );
        assert!(
            GeneratedWorld::parse(&INITIAL_DEFINITION.replace(
                "surface_detail_amplitude=\"36\"",
                "surface_detail_amplitude=\"101\""
            ))
            .is_err()
        );
    }

    #[test]
    fn changing_the_seed_changes_the_generated_landscape() {
        let original = GeneratedWorld::parse(INITIAL_DEFINITION).unwrap();
        let other =
            GeneratedWorld::parse(&INITIAL_DEFINITION.replace("seed=\"1337\"", "seed=\"42\""))
                .unwrap();
        let coord = ChunkCoord::new(-7, 12);
        assert_ne!(
            original.generate(coord).unwrap().heights,
            other.generate(coord).unwrap().heights
        );
    }

    #[test]
    fn version_four_has_regional_relief_and_climate_transitions() {
        let world = GeneratedWorld::parse(INITIAL_DEFINITION).unwrap();
        let mut heights = Vec::new();
        for z in -12..=12 {
            for x in -12..=12 {
                heights.push(world.height(f64::from(x) * 4_000.0, f64::from(z) * 4_000.0));
            }
        }
        let minimum = heights.iter().copied().fold(f64::INFINITY, f64::min);
        let maximum = heights.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!(maximum - minimum > 300.0);
        assert!(minimum < 400.0);
        assert!(maximum > 800.0, "observed maximum: {maximum}");
        let mut nearby_heights = Vec::new();
        for z in -4..=4 {
            for x in -4..=4 {
                nearby_heights.push(world.height(f64::from(x) * 1_000.0, f64::from(z) * 1_000.0));
            }
        }
        let nearby_minimum = nearby_heights.iter().copied().fold(f64::INFINITY, f64::min);
        let nearby_maximum = nearby_heights
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            nearby_maximum - nearby_minimum > 50.0,
            "nearby relief was only {} m",
            nearby_maximum - nearby_minimum
        );

        let warm = world.climate(0.0, 0.0, 100.0);
        let cold = world.climate(0.0, 4_500_000.0, 100.0);
        let nearby_biome = world.climate(0.0, 5_000.0, 100.0);
        assert!(warm[0] > cold[0]);
        assert!((0.0..=1.0).contains(&warm[1]));
        assert!((warm[1] - nearby_biome[1]).abs() > 0.08);
    }

    #[test]
    fn forest_cover_is_seeded_and_varies_across_regions() {
        let world = GeneratedWorld::parse(INITIAL_DEFINITION).unwrap();
        let same_place = world.forest_cover(1_234.0, -5_678.0);
        assert_eq!(same_place, world.forest_cover(1_234.0, -5_678.0));

        let mut cover = Vec::new();
        for z in (-8..=8).step_by(2) {
            for x in (-8..=8).step_by(2) {
                cover.push(world.forest_cover(f64::from(x) * 1_000.0, f64::from(z) * 1_000.0));
            }
        }
        let minimum = cover.iter().copied().fold(f32::INFINITY, f32::min);
        let maximum = cover.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(maximum - minimum > 0.35);
    }

    #[test]
    fn version_one_world_definition_is_rewritten_on_open() {
        let directory = std::env::temp_dir().join(format!(
            "mtt-world-v1-migration-{}-{}",
            std::process::id(),
            TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("world.xml");
        fs::write(
            &path,
            r#"<world version="1" seed="42" resolution="32" height_scale="120" wavelength="4000" />"#,
        )
        .unwrap();
        let migrated = GeneratedWorld::open(&directory).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert_eq!(migrated.seed, 42);
        assert!(saved.contains("version=\"3\""));
        assert!(saved.contains("seed=\"42\""));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn version_two_world_definition_is_rewritten_on_open() {
        let directory = std::env::temp_dir().join(format!(
            "mtt-world-v3-migration-{}-{}",
            std::process::id(),
            TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("world.xml");
        fs::write(
            &path,
            r#"<world version="2" seed="57" resolution="48" height_scale="2200" continent_wavelength="120000" mountain_wavelength="18000" detail_wavelength="2500" />"#,
        )
        .unwrap();
        let migrated = GeneratedWorld::open(&directory).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert_eq!(migrated.seed, 57);
        assert!(saved.contains("version=\"3\""));
        assert!(saved.contains("seed=\"57\""));
        fs::remove_dir_all(directory).unwrap();
    }
}
