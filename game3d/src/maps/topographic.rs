//! Reusable topographic raster generation from any terrain height sampler.

/// A north-up, circular terrain-height snapshot suitable for map displays.
#[derive(Clone, Debug, PartialEq)]
pub struct TopographicMap {
    center_xz: [f32; 2],
    radius_metres: f32,
    resolution: usize,
    heights: Vec<Option<f32>>,
    min_height: Option<f32>,
    max_height: Option<f32>,
}

impl TopographicMap {
    /// Sample a circular area, with the top row representing positive world Z.
    pub fn generate(
        center_xz: [f32; 2],
        radius_metres: f32,
        resolution: usize,
        mut sample_height: impl FnMut(f32, f32) -> Option<f32>,
    ) -> Result<Self, String> {
        if center_xz.iter().any(|coordinate| !coordinate.is_finite()) {
            return Err("topographic map centre must be finite".to_string());
        }
        if !radius_metres.is_finite() || radius_metres <= 0.0 {
            return Err("topographic map radius must be positive and finite".to_string());
        }
        if !(2..=512).contains(&resolution) {
            return Err("topographic map resolution must be between 2 and 512".to_string());
        }

        let mut heights = vec![None; resolution * resolution];
        let mut min_height = None::<f32>;
        let mut max_height = None::<f32>;
        let last = (resolution - 1) as f32;

        for y in 0..resolution {
            let dz = (0.5 - y as f32 / last) * radius_metres * 2.0;
            for x in 0..resolution {
                let dx = (x as f32 / last - 0.5) * radius_metres * 2.0;
                if dx.mul_add(dx, dz * dz) > radius_metres * radius_metres {
                    continue;
                }

                let height = sample_height(center_xz[0] + dx, center_xz[1] + dz)
                    .filter(|height| height.is_finite());
                if let Some(height) = height {
                    min_height = Some(min_height.map_or(height, |minimum| minimum.min(height)));
                    max_height = Some(max_height.map_or(height, |maximum| maximum.max(height)));
                }
                heights[y * resolution + x] = height;
            }
        }

        Ok(Self {
            center_xz,
            radius_metres,
            resolution,
            heights,
            min_height,
            max_height,
        })
    }

    pub fn center_xz(&self) -> [f32; 2] {
        self.center_xz
    }

    pub fn radius_metres(&self) -> f32 {
        self.radius_metres
    }

    pub fn resolution(&self) -> usize {
        self.resolution
    }

    pub fn height_at(&self, x: usize, y: usize) -> Option<f32> {
        (x < self.resolution && y < self.resolution)
            .then(|| self.heights[y * self.resolution + x])
            .flatten()
    }

    pub fn height_range(&self) -> Option<(f32, f32)> {
        self.min_height.zip(self.max_height)
    }

    /// Convert elevations to a shaded palette with contour lines and a
    /// transparent circular edge for direct use by a minimap texture.
    pub fn rgba_pixels(&self) -> Vec<[u8; 4]> {
        self.rgba_pixels_with_height_range(self.height_range())
    }

    /// Render with a stable world elevation range instead of stretching
    /// colours to fit only the currently sampled area.
    pub fn rgba_pixels_with_height_range(&self, height_range: Option<(f32, f32)>) -> Vec<[u8; 4]> {
        let height_range = height_range
            .filter(|(minimum, maximum)| {
                minimum.is_finite() && maximum.is_finite() && maximum > minimum
            })
            .or_else(|| self.height_range());
        let span = height_range
            .map(|(minimum, maximum)| maximum - minimum)
            .unwrap_or(0.0);
        let contour_interval = (span / 12.0).clamp(2.0, 12.0);
        let spacing = self.radius_metres * 2.0 / (self.resolution - 1) as f32;
        let mut pixels = Vec::with_capacity(self.heights.len());

        for y in 0..self.resolution {
            for x in 0..self.resolution {
                let Some(height) = self.height_at(x, y) else {
                    pixels.push([0, 0, 0, 0]);
                    continue;
                };

                let left = self.neighbour_height(x as isize - 1, y as isize, height);
                let right = self.neighbour_height(x as isize + 1, y as isize, height);
                let up = self.neighbour_height(x as isize, y as isize - 1, height);
                let down = self.neighbour_height(x as isize, y as isize + 1, height);
                let relief = ((left - right) + (up - down)) / spacing.max(0.001);
                let shade = (0.94 + relief * 0.08).clamp(0.68, 1.12);
                let normalized = height_range.map_or(0.5, |(minimum, maximum)| {
                    let span = maximum - minimum;
                    if span <= f32::EPSILON {
                        0.5
                    } else {
                        ((height - minimum) / span).clamp(0.0, 1.0)
                    }
                });
                let mut color = elevation_color(normalized);
                let contour_phase = height.rem_euclid(contour_interval);
                let local_minimum = left.min(right).min(up).min(down);
                let local_maximum = left.max(right).max(up).max(down);
                let local_relief = local_maximum - local_minimum;
                let contour_band = (contour_interval * 0.055).min(local_relief * 0.45);
                let on_contour = local_relief > 0.01
                    && contour_phase.min(contour_interval - contour_phase) <= contour_band;
                if on_contour {
                    let contour_index = (height / contour_interval).round() as i32;
                    let factor = if contour_index.rem_euclid(5) == 0 {
                        0.38
                    } else {
                        0.62
                    };
                    color = color.map(|channel| (channel as f32 * factor) as u8);
                } else {
                    color = color.map(|channel| (channel as f32 * shade) as u8);
                }
                pixels.push([color[0], color[1], color[2], 255]);
            }
        }

        pixels
    }

    fn neighbour_height(&self, x: isize, y: isize, fallback: f32) -> f32 {
        if x < 0 || y < 0 {
            return fallback;
        }
        self.height_at(x as usize, y as usize).unwrap_or(fallback)
    }
}

fn elevation_color(height: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 6] = [
        (0.0, [40, 88, 64]),
        (0.25, [60, 120, 71]),
        (0.5, [112, 145, 83]),
        (0.72, [159, 157, 111]),
        (0.88, [160, 146, 132]),
        (1.0, [218, 216, 199]),
    ];

    for pair in STOPS.windows(2) {
        let (start, from) = pair[0];
        let (end, to) = pair[1];
        if height <= end {
            let blend = ((height - start) / (end - start)).clamp(0.0, 1.0);
            return std::array::from_fn(|channel| {
                (from[channel] as f32 + (to[channel] as f32 - from[channel] as f32) * blend).round()
                    as u8
            });
        }
    }
    STOPS[STOPS.len() - 1].1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_north_up_and_keeps_world_coordinates() {
        let map = TopographicMap::generate([10.0, 20.0], 10.0, 5, |x, z| Some(x + z))
            .expect("valid map settings");

        assert_eq!(map.height_at(2, 2), Some(30.0));
        assert_eq!(map.height_at(2, 0), Some(40.0));
        assert_eq!(map.height_at(0, 0), None);
        assert_eq!(map.center_xz(), [10.0, 20.0]);
        assert_eq!(map.height_range(), Some((20.0, 40.0)));
    }

    #[test]
    fn circular_edge_is_transparent_and_missing_terrain_stays_empty() {
        let map = TopographicMap::generate([0.0, 0.0], 10.0, 9, |x, z| {
            (x.abs() <= 5.0 && z.abs() <= 5.0).then_some(x + z)
        })
        .expect("valid map settings");
        let pixels = map.rgba_pixels();

        assert_eq!(pixels.len(), 81);
        assert_eq!(map.height_at(0, 0), None);
        assert_eq!(pixels[0][3], 0);
        assert_eq!(pixels[4 * 9 + 4][3], 255);
        assert_eq!(map.height_at(1, 4), None);
    }

    #[test]
    fn flat_terrain_does_not_render_contour_lines() {
        let map = TopographicMap::generate([0.0, 0.0], 10.0, 9, |_, _| Some(0.0))
            .expect("valid map settings");
        let visible_colors = map
            .rgba_pixels()
            .into_iter()
            .filter(|pixel| pixel[3] > 0)
            .collect::<Vec<_>>();

        assert!(!visible_colors.is_empty());
        assert!(
            visible_colors
                .iter()
                .all(|color| *color == visible_colors[0])
        );
    }

    #[test]
    fn fixed_height_range_keeps_same_altitude_colour_across_areas() {
        let lower_area = TopographicMap::generate([0.0, 0.0], 10.0, 9, |x, z| {
            if x.abs() <= 2.5 && z.abs() <= 2.5 {
                Some(25.0)
            } else if x < 0.0 {
                Some(0.0)
            } else {
                Some(50.0)
            }
        })
        .expect("valid lower map");
        let higher_area = TopographicMap::generate([0.0, 0.0], 10.0, 9, |x, z| {
            if x.abs() <= 2.5 && z.abs() <= 2.5 {
                Some(25.0)
            } else if x < 0.0 {
                Some(100.0)
            } else {
                Some(200.0)
            }
        })
        .expect("valid higher map");

        let lower_color = lower_area.rgba_pixels_with_height_range(Some((0.0, 200.0)))[40];
        let higher_color = higher_area.rgba_pixels_with_height_range(Some((0.0, 200.0)))[40];
        assert_eq!(lower_color, higher_color);
        assert_ne!(lower_area.rgba_pixels()[40], higher_area.rgba_pixels()[40]);
        assert_ne!(
            lower_area.rgba_pixels_with_height_range(Some((0.0, 200.0)))[40],
            higher_area.rgba_pixels_with_height_range(Some((0.0, 400.0)))[40]
        );
    }

    #[test]
    fn rejects_invalid_generation_settings() {
        assert!(TopographicMap::generate([f32::NAN, 0.0], 10.0, 16, |_, _| None).is_err());
        assert!(TopographicMap::generate([0.0, 0.0], 0.0, 16, |_, _| None).is_err());
        assert!(TopographicMap::generate([0.0, 0.0], 10.0, 1, |_, _| None).is_err());
    }
}
