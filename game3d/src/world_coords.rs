//! Permanent geographic-to-world coordinate mapping for the Australian world.
//!
//! Geographic input is GDA2020 latitude/longitude. World X/Z are the
//! easting/northing metres from GDA2020 / Australian Albers (EPSG:9473).
//! The CRS axis origin is permanent: no map, save, or session may translate it.

use crate::world_chunks::{ChunkCoord, CHUNK_SIZE_METRES};

/// EPSG identifier for GDA2020 / Australian Albers.
pub const WORLD_CRS_EPSG: u16 = 9_473;
/// Permanent world-origin easting in the selected projected CRS.
pub const WORLD_ORIGIN_EASTING_METRES: f64 = 0.0;
/// Permanent world-origin northing in the selected projected CRS.
pub const WORLD_ORIGIN_NORTHING_METRES: f64 = 0.0;

const GRS80_SEMI_MAJOR_METRES: f64 = 6_378_137.0;
const GRS80_INVERSE_FLATTENING: f64 = 298.257_222_101;
const FALSE_ORIGIN_LATITUDE_DEGREES: f64 = 0.0;
const FALSE_ORIGIN_LONGITUDE_DEGREES: f64 = 132.0;
const FIRST_STANDARD_PARALLEL_DEGREES: f64 = -18.0;
const SECOND_STANDARD_PARALLEL_DEGREES: f64 = -36.0;

/// A GDA2020 geographic position. Latitude is positive north; longitude is
/// positive east, both in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GeographicCoordinate {
    pub latitude_degrees: f64,
    pub longitude_degrees: f64,
}

impl GeographicCoordinate {
    /// Validate a geographic position before it enters the world mapping.
    pub fn new(latitude_degrees: f64, longitude_degrees: f64) -> Result<Self, String> {
        if !latitude_degrees.is_finite()
            || !longitude_degrees.is_finite()
            || !(-90.0..=90.0).contains(&latitude_degrees)
            || !(-180.0..=180.0).contains(&longitude_degrees)
        {
            return Err(
                "latitude/longitude must be finite and within geographic bounds".to_string(),
            );
        }
        Ok(Self {
            latitude_degrees,
            longitude_degrees,
        })
    }

    /// Project this GDA2020 coordinate to the permanent world grid.
    pub fn to_world(self) -> Result<WorldCoordinate, String> {
        project_gda2020_to_australian_albers(self)
    }
}

/// Position in the permanent projected world grid, in metres.
///
/// World X is easting and world Z is northing. These are absolute CRS
/// coordinates, not offsets from a player, map, or loaded chunk.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldCoordinate {
    pub easting_metres: f64,
    pub northing_metres: f64,
}

impl WorldCoordinate {
    pub fn new(easting_metres: f64, northing_metres: f64) -> Result<Self, String> {
        if !easting_metres.is_finite() || !northing_metres.is_finite() {
            return Err("projected world coordinates must be finite".to_string());
        }
        Ok(Self {
            easting_metres,
            northing_metres,
        })
    }

    /// Find the 1 km chunk containing this position. Exact grid boundaries
    /// belong to the chunk on the east/north side of that boundary.
    pub fn chunk_coord(self) -> Result<ChunkCoord, String> {
        ChunkCoord::from_world_position(self.easting_metres, self.northing_metres)
    }

    /// Position inside the containing chunk, in `[0, 1000)` metres per axis.
    pub fn chunk_local_position(self) -> Result<(f64, f64), String> {
        ChunkCoord::local_position(self.easting_metres, self.northing_metres)
    }

    /// Reconstruct the absolute world coordinate for a chunk-local position.
    pub fn from_chunk_local(
        coord: ChunkCoord,
        local_easting_metres: f64,
        local_northing_metres: f64,
    ) -> Result<Self, String> {
        if !local_easting_metres.is_finite()
            || !local_northing_metres.is_finite()
            || !(0.0..CHUNK_SIZE_METRES).contains(&local_easting_metres)
            || !(0.0..CHUNK_SIZE_METRES).contains(&local_northing_metres)
        {
            return Err("chunk-local coordinates must be finite and in [0, 1000)".to_string());
        }
        let (origin_easting, origin_northing) = coord.world_origin_metres();
        Self::new(
            origin_easting + local_easting_metres,
            origin_northing + local_northing_metres,
        )
    }
}

/// Project a GDA2020 coordinate using the EPSG:9473 Albers Equal Area
/// parameters and GRS 1980 ellipsoid. Returns absolute easting/northing
/// metres; the false origin is `(0, 0)`.
pub fn project_gda2020_to_australian_albers(
    coordinate: GeographicCoordinate,
) -> Result<WorldCoordinate, String> {
    let coordinate =
        GeographicCoordinate::new(coordinate.latitude_degrees, coordinate.longitude_degrees)?;
    let flattening = 1.0 / GRS80_INVERSE_FLATTENING;
    let eccentricity_squared = flattening * (2.0 - flattening);
    let eccentricity = eccentricity_squared.sqrt();
    let phi = coordinate.latitude_degrees.to_radians();
    let phi_0 = FALSE_ORIGIN_LATITUDE_DEGREES.to_radians();
    let phi_1 = FIRST_STANDARD_PARALLEL_DEGREES.to_radians();
    let phi_2 = SECOND_STANDARD_PARALLEL_DEGREES.to_radians();
    let lambda = coordinate.longitude_degrees.to_radians();
    let lambda_0 = FALSE_ORIGIN_LONGITUDE_DEGREES.to_radians();

    let m = |latitude: f64| {
        latitude.cos() / (1.0 - eccentricity_squared * latitude.sin().powi(2)).sqrt()
    };
    let q = |latitude: f64| {
        let sin_phi = latitude.sin();
        (1.0 - eccentricity_squared)
            * (sin_phi / (1.0 - eccentricity_squared * sin_phi * sin_phi)
                - ((1.0 - eccentricity * sin_phi) / (1.0 + eccentricity * sin_phi)).ln()
                    / (2.0 * eccentricity))
    };

    let m1 = m(phi_1);
    let m2 = m(phi_2);
    let q0 = q(phi_0);
    let q1 = q(phi_1);
    let q2 = q(phi_2);
    let n = (m1 * m1 - m2 * m2) / (q2 - q1);
    let c = m1 * m1 + n * q1;
    let radicand = c - n * q(phi);
    if !radicand.is_finite() || radicand < 0.0 || n == 0.0 {
        return Err("latitude is outside the Australian Albers projection domain".to_string());
    }
    let rho = GRS80_SEMI_MAJOR_METRES * radicand.sqrt() / n;
    let rho_0 = GRS80_SEMI_MAJOR_METRES * (c - n * q0).sqrt() / n;
    let theta = n * (lambda - lambda_0);
    let easting = rho * theta.sin();
    let northing = rho_0 - rho * theta.cos();
    WorldCoordinate::new(easting, northing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_geographic_inputs() {
        assert!(GeographicCoordinate::new(-35.0, 149.0).is_ok());
        assert!(GeographicCoordinate::new(90.1, 0.0).is_err());
        assert!(GeographicCoordinate::new(0.0, 180.1).is_err());
        assert!(GeographicCoordinate::new(f64::NAN, 0.0).is_err());
    }

    #[test]
    fn australian_albers_has_expected_axes_and_scale() {
        let origin = GeographicCoordinate::new(0.0, 132.0)
            .unwrap()
            .to_world()
            .unwrap();
        assert!(origin.easting_metres.abs() < 1e-8);
        assert!(origin.northing_metres.abs() < 1e-8);

        let central_meridian = GeographicCoordinate::new(-27.0, 132.0)
            .unwrap()
            .to_world()
            .unwrap();
        assert!(central_meridian.easting_metres.abs() < 1e-8);
        assert!(central_meridian.northing_metres < 0.0);

        let east = GeographicCoordinate::new(-27.0, 133.0)
            .unwrap()
            .to_world()
            .unwrap();
        assert!(east.easting_metres > central_meridian.easting_metres);
        assert!((east.easting_metres - central_meridian.easting_metres).abs() > 90_000.0);
        assert!(east.northing_metres.is_finite());
    }

    #[test]
    fn geographic_positions_map_to_stable_chunks() {
        let perth = GeographicCoordinate::new(-31.9505, 115.8605)
            .unwrap()
            .to_world()
            .unwrap();
        let chunk = perth.chunk_coord().unwrap();
        assert!(chunk.x < 0);
        assert!(chunk.z < 0);
        let local = perth.chunk_local_position().unwrap();
        assert!((0.0..CHUNK_SIZE_METRES).contains(&local.0));
        assert!((0.0..CHUNK_SIZE_METRES).contains(&local.1));

        let reconstructed = WorldCoordinate::from_chunk_local(chunk, local.0, local.1).unwrap();
        assert!((reconstructed.easting_metres - perth.easting_metres).abs() < 1e-9);
        assert!((reconstructed.northing_metres - perth.northing_metres).abs() < 1e-9);
    }

    #[test]
    fn chunk_boundaries_and_negative_positions_are_unambiguous() {
        let cases = [
            (0.0, 0),
            (999.999, 0),
            (1_000.0, 1),
            (-0.001, -1),
            (-1_000.0, -1),
            (-1_000.001, -2),
        ];
        for (position, expected) in cases {
            let world = WorldCoordinate::new(position, position).unwrap();
            let coord = world.chunk_coord().unwrap();
            assert_eq!(coord, ChunkCoord::new(expected, expected));
            let (local_x, local_z) = world.chunk_local_position().unwrap();
            assert!((0.0..CHUNK_SIZE_METRES).contains(&local_x));
            assert!((0.0..CHUNK_SIZE_METRES).contains(&local_z));
        }
    }
}
