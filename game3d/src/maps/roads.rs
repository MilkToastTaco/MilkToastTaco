//! Map road splines. Points are horizontal; the rendered terrain supplies height.

use bevy::prelude::*;

pub const MAX_ROADS: usize = 256;
pub const MAX_ROAD_POINTS: usize = 1024;
pub const DEFAULT_ROAD_WIDTH: f32 = 6.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Road {
    pub width: f32,
    pub points: Vec<Vec2>,
}

impl Default for Road {
    fn default() -> Self {
        Self {
            width: DEFAULT_ROAD_WIDTH,
            points: Vec::new(),
        }
    }
}

pub fn serialize_roads(roads: &[Road]) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<roads>\n");
    for road in roads {
        out.push_str(&format!("    <road width=\"{}\">\n", road.width));
        for point in &road.points {
            out.push_str(&format!(
                "        <point x=\"{}\" z=\"{}\" />\n",
                point.x, point.y
            ));
        }
        out.push_str("    </road>\n");
    }
    out.push_str("</roads>\n");
    out
}

pub fn parse_roads_xml(text: &str) -> (Vec<Road>, Vec<String>) {
    let mut roads = Vec::new();
    let mut warnings = Vec::new();
    let doc = match roxmltree::Document::parse(text) {
        Ok(doc) => doc,
        Err(error) => return (roads, vec![format!("invalid roads XML: {error}")]),
    };
    let root = doc.root_element();
    if root.tag_name().name() != "roads" {
        return (roads, vec!["expected <roads> root".to_string()]);
    }
    for node in root.children().filter(|n| n.has_tag_name("road")) {
        if roads.len() >= MAX_ROADS {
            warnings.push(format!("road limit of {MAX_ROADS} reached"));
            break;
        }
        let width = node
            .attribute("width")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite() && (1.0..=50.0).contains(v));
        let Some(width) = width else {
            warnings.push("road skipped: width must be between 1 and 50".to_string());
            continue;
        };
        let mut road = Road {
            width,
            points: Vec::new(),
        };
        for point in node.children().filter(|n| n.has_tag_name("point")) {
            if road.points.len() >= MAX_ROAD_POINTS {
                warnings.push(format!("road point limit of {MAX_ROAD_POINTS} reached"));
                break;
            }
            let coord = |key| {
                point
                    .attribute(key)
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|v| v.is_finite() && v.abs() <= 1_000_000.0)
            };
            match (coord("x"), coord("z")) {
                (Some(x), Some(z)) => road.points.push(Vec2::new(x, z)),
                _ => warnings.push("road point skipped: invalid coordinates".to_string()),
            }
        }
        roads.push(road);
    }
    (roads, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roads_round_trip_and_skip_bad_entries() {
        let roads = vec![Road {
            width: 7.5,
            points: vec![Vec2::new(-1.25, 2.0), Vec2::new(4.0, 9.0)],
        }];
        assert_eq!(
            parse_roads_xml(&serialize_roads(&roads)),
            (roads, Vec::new())
        );
        let (roads, warnings) = parse_roads_xml(
            "<roads><road width='6'><point x='NaN' z='0'/><point x='1' z='2'/></road><road width='0'/></roads>",
        );
        assert_eq!(roads[0].points, vec![Vec2::new(1.0, 2.0)]);
        assert_eq!(warnings.len(), 2);
    }
}
