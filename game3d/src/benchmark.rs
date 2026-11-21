//! Lightweight startup measurements for terrain loading and mesh preparation.

use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::render::mesh::Indices;

#[derive(Default)]
pub(crate) struct TerrainBenchmark {
    chunks: usize,
    triangles: usize,
    mesh_bytes: usize,
    mesh_time: Duration,
    asset_time: Duration,
}

impl TerrainBenchmark {
    /// Record the CPU mesh payload, not allocator overhead or GPU memory.
    pub(crate) fn add_mesh(&mut self, label: &str, mesh: &Mesh, elapsed: Duration) {
        let indices = mesh.indices();
        let count = indices.map_or(mesh.count_vertices(), Indices::len);
        let index_bytes = match indices {
            Some(Indices::U16(values)) => values.len() * size_of::<u16>(),
            Some(Indices::U32(values)) => values.len() * size_of::<u32>(),
            None => 0,
        };
        // Terrain meshes use position, normal, UV and color attributes.
        let bytes = mesh.count_vertices() * (3 + 3 + 2 + 4) * size_of::<f32>() + index_bytes;
        self.mesh_bytes += bytes;
        self.triangles += count / 3;
        self.chunks += 1;
        self.mesh_time += elapsed;
        crate::logging::debug(
            "benchmark",
            &format!(
                "{label}: {} triangles, estimated mesh payload {bytes} bytes, meshing {:.2} ms",
                count / 3,
                elapsed.as_secs_f64() * 1000.0
            ),
        );
    }

    pub(crate) fn add_asset_time(&mut self, start: Instant) {
        self.asset_time += start.elapsed();
    }

    pub(crate) fn report(&self, source: &str) {
        crate::logging::note(
            "benchmark",
            &format!(
                "{source}: {} chunks, {} triangles, estimated mesh payload {} bytes (average {} bytes/chunk), meshing {:.2} ms, CPU asset registration {:.2} ms; GPU upload not measured",
                self.chunks,
                self.triangles,
                self.mesh_bytes,
                self.mesh_bytes.checked_div(self.chunks).unwrap_or(0),
                self.mesh_time.as_secs_f64() * 1000.0,
                self.asset_time.as_secs_f64() * 1000.0,
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_mesh_statistics_count_indexed_triangles_and_bytes() {
        let mesh = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        let mut stats = TerrainBenchmark::default();
        stats.add_mesh("test", &mesh, Duration::from_millis(5));
        assert_eq!(stats.chunks, 1);
        assert_eq!(stats.triangles, 12);
        assert!(stats.mesh_bytes > 0);
        assert_eq!(stats.mesh_time, Duration::from_millis(5));
    }
}
