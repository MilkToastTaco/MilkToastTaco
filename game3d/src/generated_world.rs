//! Deterministic baseline terrain for the experimental expandable world.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

use crate::world_chunks::{ChunkCoord, WorldChunk, CHUNK_SIZE_METRES};

#[cfg(test)]
const INITIAL_DEFINITION: &str = include_str!("../../data/world3d.xml");

#[derive(Clone, Debug)]
pub(crate) struct GeneratedWorld {
    seed: u32,
    resolution: u32,
    height_scale: f64,
    wavelength: f64,
}

impl GeneratedWorld {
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
                return Self::parse(&xml)
                    .map_err(|error| format!("invalid {}: {error}", path.display()))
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
        Self::parse(&definition)
            .map_err(|error| format!("invalid {}: {error}", definition_path.display()))?;
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(definition.as_bytes()) {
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

    fn parse(xml: &str) -> Result<Self, String> {
        let doc = roxmltree::Document::parse(xml).map_err(|error| error.to_string())?;
        let root = doc.root_element();
        if !root.has_tag_name("world") || root.attribute("version") != Some("1") {
            return Err("unsupported world definition or generation version".into());
        }
        let number = |name| {
            root.attribute(name)
                .ok_or_else(|| format!("missing {name}"))
        };
        let seed = number("seed")?.parse().map_err(|_| "invalid seed")?;
        let resolution: u32 = number("resolution")?
            .parse()
            .map_err(|_| "invalid resolution")?;
        let height_scale: f64 = number("height_scale")?
            .parse()
            .map_err(|_| "invalid height_scale")?;
        let wavelength: f64 = number("wavelength")?
            .parse()
            .map_err(|_| "invalid wavelength")?;
        if !(1..=128).contains(&resolution)
            || !height_scale.is_finite()
            || !(0.0..=1000.0).contains(&height_scale)
            || !wavelength.is_finite()
            || !(100.0..=1_000_000.0).contains(&wavelength)
        {
            return Err("world generation parameters are out of range".into());
        }
        Ok(Self {
            seed,
            resolution,
            height_scale,
            wavelength,
        })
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

    fn height(&self, x: f64, z: f64) -> f64 {
        let mut height = 0.0;
        let mut weight = 0.5;
        let mut sum = 0.0;
        for octave in 0..4 {
            let frequency = (1_u32 << octave) as f64 / self.wavelength;
            height += value_noise(
                x * frequency,
                z * frequency,
                self.seed.wrapping_add(octave * 101),
            ) * weight;
            sum += weight;
            weight *= 0.5;
        }
        height / sum * self.height_scale
    }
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
    fn rejects_unknown_generation_versions_and_invalid_values() {
        assert!(GeneratedWorld::parse(
            &INITIAL_DEFINITION.replace("version=\"1\"", "version=\"2\"")
        )
        .is_err());
        assert!(GeneratedWorld::parse(
            &INITIAL_DEFINITION.replace("resolution=\"64\"", "resolution=\"0\"")
        )
        .is_err());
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
}
